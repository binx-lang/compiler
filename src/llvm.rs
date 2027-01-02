//! LLVM back end for compute-only functions.
//!
//! A function qualifies when it only computes: Int, Bool, List[Int] and
//! List[Bool] values; arithmetic, comparisons, `if`, `match` on Int/Bool,
//! `while`, `for`; list indexing, `len` and `push`; and calls only to other
//! such functions. Those functions are written out as LLVM IR here and
//! optimized by the system's clang (the same optimizer C and Rust use). The
//! rest of the program, with everything to do with processes, strings,
//! structs and I/O, stays on BinX's own back end (codegen.rs).
//!
//! Safety is kept exactly: overflow, division by zero, Int.MIN / -1 and
//! list bounds are checked with explicit branches to a panic, and nothing is
//! left to LLVM's undefined behaviour. Unchecked builds (`--unchecked`, user
//! code only) use plain wrapping arithmetic and unchecked indexes (with
//! `--like-c`, C's no-overflow rule instead of wrapping), but
//! division stays checked and is written so that it can never be undefined.
//!
//! Lists: list parameters are borrowed (the BinX function that calls the
//! LLVM code owns them; see codegen.rs). Lists a compute function creates
//! are registered with the process (`bx_cref_*` in runtime/sched.c) until
//! the function returns, so a crash in the middle releases them too. To
//! keep that simple, a list variable is only ever created fresh (a literal,
//! or the result of another compute function), never copied from another
//! variable, and not declared inside a loop; so it is never shared, and
//! writing to it needs no copy-on-write check.
//!
//! Where the code runs: LLVM keeps pointers into its stack, so its stack
//! can't be moved the way process stacks grow. Compiled BinX code calls a
//! compute function through `_bx_compute_call` (runtime/switch.s), which
//! runs it on a large, fixed "compute stack" of the process. To stay
//! preemptible, loops check every few thousand turns whether the process's
//! time slice is over (and recursive functions check on entry, which also
//! catches runaway recursion); `_bx_compute_slow` then yields. x27 and x28
//! are reserved: x28 holds the current worker, which changes when a
//! process moves to another thread, so LLVM code must never save and
//! restore it.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type};
use crate::diag::{SourceMap, Span};

/// The `math` module's C functions (runtime/float.c) and the C library
/// function each wraps: compute functions call the library directly.
const MATH_EXTERNS: &[(&str, &str, usize)] = &[
    ("_bx_math_sin", "sin", 1),
    ("_bx_math_cos", "cos", 1),
    ("_bx_math_tan", "tan", 1),
    ("_bx_math_asin", "asin", 1),
    ("_bx_math_acos", "acos", 1),
    ("_bx_math_atan", "atan", 1),
    ("_bx_math_atan2", "atan2", 2),
    ("_bx_math_exp", "exp", 1),
    ("_bx_math_ln", "log", 1),
    ("_bx_math_log10", "log10", 1),
    ("_bx_math_log2", "log2", 1),
    ("_bx_math_pow", "pow", 2),
];

/// The `math` module's functions on bits, as LLVM writes them: each line makes
/// `%N`, from `%A` and `%B` (the arguments) or from the lines before it. The
/// last is the result, an Int or (`true`) a Float.
const BIT_EXTERNS: &[(&str, &[&str], bool)] = &[
    (
        "_bx_math_mul_high",
        &[
            "sext i64 %A to i128",
            "sext i64 %B to i128",
            "mul i128 %0, %1",
            "lshr i128 %2, 64",
            "trunc i128 %3 to i64",
        ],
        false,
    ),
    (
        "_bx_math_umul_high",
        &[
            "zext i64 %A to i128",
            "zext i64 %B to i128",
            "mul i128 %0, %1",
            "lshr i128 %2, 64",
            "trunc i128 %3 to i64",
        ],
        false,
    ),
    (
        "_bx_math_clz",
        &["call i64 @llvm.ctlz.i64(i64 %A, i1 false)"],
        false,
    ),
    (
        "_bx_math_ctz",
        &["call i64 @llvm.cttz.i64(i64 %A, i1 false)"],
        false,
    ),
    (
        "_bx_math_ones",
        &["call i64 @llvm.ctpop.i64(i64 %A)"],
        false,
    ),
    (
        "_bx_math_rotl",
        &["call i64 @llvm.fshl.i64(i64 %A, i64 %A, i64 %B)"],
        false,
    ),
    (
        "_bx_math_rotl32",
        &[
            "trunc i64 %A to i32",
            "trunc i64 %B to i32",
            "call i32 @llvm.fshl.i32(i32 %0, i32 %0, i32 %1)",
            "zext i32 %2 to i64",
        ],
        false,
    ),
    ("_bx_math_float_bits", &["bitcast double %A to i64"], false),
    (
        // A signalling NaN becomes the ordinary one (runtime/float.c).
        "_bx_math_float_from_bits",
        &[
            "bitcast i64 %A to double",
            "fcmp uno double %0, %0",
            "or i64 %A, 2251799813685248",
            "select i1 %1, i64 %2, i64 %A",
            "bitcast i64 %3 to double",
        ],
        true,
    ),
];

fn bit_extern(sym: &str) -> Option<&'static (&'static str, &'static [&'static str], bool)> {
    BIT_EXTERNS.iter().find(|m| m.0 == sym)
}

fn math_extern(sym: &str) -> Option<&'static (&'static str, &'static str, usize)> {
    MATH_EXTERNS.iter().find(|m| m.0 == sym)
}

/// Loop turns between preemption checks.
const CHUNK: i64 = 4096;
/// Loops of at most this many turns (starting at 0 or more) skip the
/// time-slice check: see `for_loop`.
const SHORT: i64 = 64;
/// At most this many nested loops get the short copy (see `for_loop`).
const MAX_DUPS: usize = 3;
/// A `for` with at least this many levels of loops inside it checks the time
/// slice at every turn, instead of running in chunks: see `for_loop`.
const DEEP: usize = 3;

/// What a compute function's parameter, result or variable holds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Int,
    Bool,
    /// A Float: a `double` in the code, its bit pattern (i64) across calls.
    Float,
    List(Item),
    /// A String: borrowed and only read (`s.len()`, `s.byte(i)`).
    Str,
    /// A Decimal: its coefficient and scale (`{ i128, i64 }`), nothing
    /// allocated; BinX's own form (an inline word or a heap object) only
    /// at the edges. Only in outlined loops (see `signature`).
    Dec,
}

/// What a list holds. Float items are 8 bytes, like Int items.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Int,
    Bool,
    /// An Int kept as one byte.
    Byte,
    Float,
}

impl K {
    fn of_type(t: &Type) -> Option<K> {
        match t {
            Type::Int => Some(K::Int),
            Type::Bool => Some(K::Bool),
            Type::Float => Some(K::Float),
            Type::Decimal => Some(K::Dec),
            Type::List(i) if **i == Type::Int => Some(K::List(Item::Int)),
            Type::List(i) if **i == Type::Bool => Some(K::List(Item::Bool)),
            Type::List(i) if **i == Type::Byte => Some(K::List(Item::Byte)),
            Type::List(i) if **i == Type::Float => Some(K::List(Item::Float)),
            Type::Str | Type::Bytes => Some(K::Str),
            _ => None,
        }
    }

    fn of_te(t: &TypeExpr) -> Option<K> {
        match t {
            TypeExpr::List(i, _) if i.plain() == Some(Type::Byte) => Some(K::List(Item::Byte)),
            TypeExpr::List(i, _) => match K::of_te(i)? {
                K::Int => Some(K::List(Item::Int)),
                K::Bool => Some(K::List(Item::Bool)),
                K::Float => Some(K::List(Item::Float)),
                K::List(_) | K::Str | K::Dec => None,
            },
            // (One byte alone is an Int.)
            _ => match t.plain()? {
                Type::Byte => Some(K::Int),
                t => K::of_type(&t),
            },
        }
    }

    /// The type in LLVM's calling convention (Bools travel as i64 0/1,
    /// Floats as their bits: compiled BinX code passes everything in
    /// general registers).
    fn abi(self) -> &'static str {
        match self {
            K::List(_) | K::Str => "ptr",
            _ => "i64",
        }
    }

    /// The type of a local variable's slot.
    fn slot(self) -> &'static str {
        match self {
            K::Int => "i64",
            K::Bool => "i1",
            K::Float => "double",
            K::Dec => "{ i128, i64 }",
            K::List(_) | K::Str => "ptr",
        }
    }
}

/// A function small enough to inline wherever it's called: at most 24
/// statements, and not calling itself.
fn small_helper(f: &Func, chk: &Checked) -> bool {
    fn count(b: &Block, chk: &Checked, me: &str, n: &mut usize, recursive: &mut bool) {
        for st in b {
            *n += 1;
            let mut exprs: Vec<&Expr> = Vec::new();
            match &st.kind {
                StmtKind::Let { value, .. } => exprs.push(value),
                StmtKind::Assign { target, value } => {
                    exprs.push(target);
                    exprs.push(value);
                }
                StmtKind::Expr(e) | StmtKind::Spawn(e) | StmtKind::Return(Some(e)) => exprs.push(e),
                StmtKind::While { cond, body } => {
                    exprs.push(cond);
                    count(body, chk, me, n, recursive);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::Range(a, b) => {
                            exprs.push(a);
                            exprs.push(b);
                        }
                        ForIter::List(l) => exprs.push(l),
                    }
                    count(body, chk, me, n, recursive);
                }
                _ => {}
            }
            for e in exprs {
                walk(e, chk, me, n, recursive);
            }
        }
    }
    fn walk(e: &Expr, chk: &Checked, me: &str, n: &mut usize, recursive: &mut bool) {
        if let Some(Callee::Func { sym, .. }) = &chk.callees[e.id] {
            if sym == me {
                *recursive = true;
            }
        }
        let cell = std::cell::RefCell::new((n, recursive));
        crate::ast::each_child(
            e,
            &mut |x| {
                let mut c = cell.borrow_mut();
                let (n, r) = &mut *c;
                walk(x, chk, me, n, r)
            },
            &mut |b| {
                let mut c = cell.borrow_mut();
                let (n, r) = &mut *c;
                count(b, chk, me, n, r)
            },
        );
    }
    let me = func_sym(f);
    let (mut n, mut recursive) = (0, false);
    count(&f.body, chk, &me, &mut n, &mut recursive);
    n <= 24 && !recursive
}

/// A small function without loops or calls: `fn low(n: Int) -> Int { n & 127 }`.
/// Code LLVM compiles has it inlined. For the rest, BinX's own code for it
/// takes less time than going to LLVM's, which runs on a stack of its own.
pub fn leaf(f: &Func, chk: &Checked) -> bool {
    let mut calls = false;
    crate::codegen::for_each_expr(&f.body, &mut |e| calls |= calls_any(e, chk));
    !calls && !has_loop(&f.body) && small_helper(f, chk)
}

/// Does `e` call a function of the program, or of the runtime?
fn calls_any(e: &Expr, chk: &Checked) -> bool {
    // (A constant is a read of its place, not a call.)
    if matches!(&chk.callees[e.id], Some(Callee::Func { sym, .. }) if !crate::consts::is_hidden(sym))
    {
        return true;
    }
    let found = std::cell::Cell::new(false);
    crate::ast::each_child(
        e,
        &mut |x| found.set(found.get() || calls_any(x, chk)),
        &mut |b| {
            crate::codegen::for_each_expr(b, &mut |x| {
                found.set(found.get() || calls_any(x, chk));
            })
        },
    );
    found.get()
}

/// The attributes of a small helper, until `inline_small` decides.
const SMALL: usize = 9;

/// Small helpers are inlined where they're called (`#1`), but not without
/// end: one that calls one that calls one... would hold the code of all of
/// them, and so would each of the others. (A chain of 1,000 took over a
/// minute to build.) A helper that would bring in more than 8 levels, or more
/// than 5,000 lines of LLVM code, is left to LLVM's own judgement (`#0`). So is the
/// biggest one of a function into which all of them together would bring more than
/// 20,000: a loop is written more than once, fast and with its checks, and what is
/// called in it is there as many times. (40 lines of BinX took over two minutes.)
fn inline_small(funcs: &str) -> String {
    const LEVELS: usize = 8;
    const LINES: usize = 5_000;
    const IN_ALL: usize = 20_000;
    struct F<'a> {
        lines: usize,
        calls: Vec<&'a str>,
        small: bool,
    }
    let mark = format!(" #{SMALL} {{");
    let mut all: HashMap<&str, F> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for l in funcs.lines() {
        let called = || {
            let at = l.find('@')? + 1;
            Some(&l[at..at + l[at..].find('(')?])
        };
        if l.starts_with("define ") {
            let Some(name) = called() else { continue };
            let small = l.ends_with(&mark);
            all.insert(
                name,
                F {
                    lines: 0,
                    calls: Vec::new(),
                    small,
                },
            );
            order.push(name);
        } else if let Some(f) = order.last().and_then(|n| all.get_mut(n)) {
            f.lines += 1;
            if l.contains("call ") {
                f.calls.extend(called());
            }
        }
    }
    // What calling each one brings in: levels and lines, (0, 0) when it isn't
    // inlined. Those a function calls come first; a stack of our own, since a
    // chain can be long.
    let mut brings: HashMap<&str, (usize, usize)> = HashMap::new();
    for start in &order {
        let mut todo = vec![(*start, false)];
        while let Some((name, ready)) = todo.pop() {
            if !ready {
                if brings.contains_key(name) {
                    continue;
                }
                // Until it's known, for helpers that call each other.
                brings.insert(name, (0, 0));
                todo.push((name, true));
                todo.extend(
                    all[name]
                        .calls
                        .iter()
                        .filter(|c| all.get(**c).is_some_and(|f| f.small))
                        .map(|c| (*c, false)),
                );
                continue;
            }
            let f = &all[name];
            while let Some(big) = too_much(&f.calls, &brings, IN_ALL) {
                brings.insert(big, (0, 0));
            }
            let (mut levels, mut lines) = (0, f.lines);
            for c in &f.calls {
                let (l, n) = brings.get(c).copied().unwrap_or((0, 0));
                levels = levels.max(l);
                lines += n;
            }
            if f.small && levels < LEVELS && lines <= LINES {
                brings.insert(name, (levels + 1, lines));
            }
        }
    }
    let mut out = String::with_capacity(funcs.len());
    let mut at = order.iter();
    for l in funcs.split_inclusive('\n') {
        if l.starts_with("define ") && l.contains('@') {
            let inlined = at.next().is_some_and(|n| brings[n].0 > 0);
            out.push_str(&l.replace(&mark, if inlined { " #1 {" } else { " #0 {" }));
        } else {
            out.push_str(l);
        }
    }
    out
}

/// The called helper that brings the most lines, all its places together, when they all
/// bring more than `most`.
fn too_much<'a>(
    calls: &[&'a str],
    brings: &HashMap<&str, (usize, usize)>,
    most: usize,
) -> Option<&'a str> {
    let mut each: HashMap<&'a str, usize> = HashMap::new();
    for c in calls {
        *each.entry(c).or_default() += brings.get(c).map_or(0, |b| b.1);
    }
    if each.values().sum::<usize>() <= most {
        return None;
    }
    // By name too, so that the same program always gives the same code.
    each.into_iter()
        .max_by_key(|(name, n)| (*n, *name))
        .map(|(name, _)| name)
}

fn func_sym(f: &Func) -> String {
    symbol(&f.module, &f.name, f.is_extern)
}

/// The LLVM name of a compute function: `_bx_foo` -> `bxl_foo`.
pub fn llvm_name(sym: &str) -> String {
    // Once: a module can be named `_bx_shop`.
    format!("bxl_{}", sym.strip_prefix("_bx_").unwrap_or(sym))
}

// ---------------------------------------------------------------- which functions

/// How a variable may be used in compute code.
#[derive(Clone, Copy, PartialEq)]
enum Var {
    Scalar,
    /// A list parameter: borrowed, read only.
    ParamList,
    /// A list this function created and owns.
    LocalList,
    /// A list it borrows and may write items of (not push to): an outlined
    /// loop's list, made unique by the code that calls it.
    ParamListMut,
    /// A String parameter: borrowed, read only.
    ParamStr,
}

/// Can a function body be compiled by LLVM? Collects the functions it calls.
struct Scan<'a> {
    chk: &'a Checked,
    calls: Vec<String>,
    /// Where each of `calls` is made.
    places: Vec<Span>,
    scopes: Vec<HashMap<String, Var>>,
    loop_depth: usize,
    ret: Option<K>,
    /// Functions known to return a list (fresh, owned by the caller).
    list_fns: &'a HashSet<String>,
    /// The first thing refused, for `binx profile`. The scan goes from the
    /// outside in and stops at once, so it's the innermost piece of code.
    refused: Option<Span>,
}

impl Scan<'_> {
    fn var(&self, name: &str) -> Option<Var> {
        // Tables are there in every function (tables.rs).
        if crate::tables::is_list(name) {
            return Some(Var::ParamList);
        }
        if crate::tables::is_text(name) {
            return Some(Var::ParamStr);
        }
        self.scopes.iter().rev().find_map(|s| s.get(name)).copied()
    }

    fn kind(&self, e: &Expr) -> Option<K> {
        K::of_type(&self.chk.types[e.id])
    }

    fn scalar(&self, e: &Expr) -> bool {
        matches!(self.kind(e), Some(K::Int | K::Bool | K::Float | K::Dec))
    }

    /// A list variable that can be read: `xs` in `xs[i]`, `xs.len()`.
    fn list_var(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Var(n) => matches!(
                self.var(n),
                Some(Var::ParamList | Var::LocalList | Var::ParamListMut)
            ),
            _ => false,
        }
    }

    /// A String parameter, which can be read: `s.len()`, `s.byte(i)`.
    fn str_var(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Var(n) if self.var(n) == Some(Var::ParamStr))
    }

    fn local_list(&self, e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Var(n) if self.var(n) == Some(Var::LocalList) => Some(n.clone()),
            _ => None,
        }
    }

    /// A new list this function will own: a literal of Ints or Bools, or
    /// the result of a compute function that returns one.
    fn fresh_list(&mut self, e: &Expr) -> bool {
        if self.chk.wrap[e.id]
            || self.chk.okwrap[e.id].is_some()
            || !matches!(self.chk.types[e.id], Type::List(_))
        {
            return false;
        }
        match &e.kind {
            ExprKind::List(items) => items.iter().all(|i| self.scalar(i) && self.expr(i)),
            ExprKind::Method { args, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::ListFilled)) =>
            {
                args.iter()
                    .all(|a| self.scalar(&a.value) && self.expr(&a.value))
            }
            ExprKind::Call { args, .. } => self.call(e, None, args, true),
            ExprKind::Method { recv, args, .. } => self.call(e, Some(recv), args, true),
            _ => false,
        }
    }

    fn block(&mut self, b: &Block) -> bool {
        self.scopes.push(HashMap::new());
        let ok = b.iter().enumerate().all(|(i, s)| {
            // A list-returning function ends with the list it returns.
            if i + 1 == b.len() && self.scopes.len() == 2 && matches!(self.ret, Some(K::List(_))) {
                if let StmtKind::Expr(e) = &s.kind {
                    return self.returned(e);
                }
            }
            self.stmt(s)
        });
        self.scopes.pop();
        ok
    }

    /// The value of `return` (or the function's last expression).
    fn returned(&mut self, e: &Expr) -> bool {
        match self.ret {
            Some(K::List(_)) => self.local_list(e).is_some() || self.fresh_list(e),
            _ => self.scalar(e) && self.expr(e),
        }
    }

    fn stmt(&mut self, s: &Stmt) -> bool {
        let ok = self.takes_stmt(s);
        if !ok {
            self.refused.get_or_insert(s.span);
        }
        ok
    }

    fn takes_stmt(&mut self, s: &Stmt) -> bool {
        match &s.kind {
            StmtKind::Let {
                name, value, ty, ..
            } => {
                let declared = ty.as_ref().and_then(K::of_te).or_else(|| self.kind(value));
                let v = match declared {
                    Some(K::Int | K::Bool | K::Float | K::Dec) => {
                        if !(self.scalar(value) && self.expr(value)) {
                            return false;
                        }
                        Var::Scalar
                    }
                    Some(K::List(_)) => {
                        if self.loop_depth > 0 || !self.fresh_list(value) {
                            return false;
                        }
                        Var::LocalList
                    }
                    Some(K::Str) | None => return false,
                };
                self.scopes.last_mut().unwrap().insert(name.clone(), v);
                true
            }
            StmtKind::Assign { target, value } => {
                let ok_target = match &target.kind {
                    ExprKind::Var(n) => self.var(n) == Some(Var::Scalar),
                    ExprKind::Index { base, index } => {
                        (self.local_list(base).is_some()
                            || matches!(&base.kind, ExprKind::Var(n) if self.var(n) == Some(Var::ParamListMut)))
                            && self.scalar(index)
                            && self.expr(index)
                    }
                    _ => false,
                };
                ok_target && self.scalar(value) && self.expr(value)
            }
            StmtKind::While { cond, body } => {
                if !self.expr(cond) {
                    return false;
                }
                self.loop_depth += 1;
                let ok = self.block(body);
                self.loop_depth -= 1;
                ok
            }
            StmtKind::For {
                var, iter, body, ..
            } => {
                let ok = match iter {
                    ForIter::Range(a, b) => self.expr(a) && self.expr(b),
                    // Reading a list the loop doesn't change.
                    ForIter::List(l) => {
                        self.list_var(l)
                            && matches!(self.chk.types[l.id], Type::List(_))
                            && match &l.kind {
                                ExprKind::Var(n) => !mutates(body, n),
                                _ => false,
                            }
                    }
                };
                if !ok {
                    return false;
                }
                self.scopes
                    .push(HashMap::from([(var.clone(), Var::Scalar)]));
                self.loop_depth += 1;
                let ok = self.block(body);
                self.loop_depth -= 1;
                self.scopes.pop();
                ok
            }
            StmtKind::Spawn(_) => false,
            StmtKind::Break | StmtKind::Continue => true,
            StmtKind::Return(v) => match v {
                None => self.ret.is_none(),
                Some(v) => self.returned(v),
            },
            StmtKind::Expr(e) => match &e.kind {
                // `xs.push(v)` on a list this function owns.
                ExprKind::Method { recv, args, .. }
                    if matches!(self.chk.callees[e.id], Some(Callee::Push)) =>
                {
                    self.local_list(recv).is_some()
                        && args.len() == 1
                        && self.scalar(&args[0].value)
                        && self.expr(&args[0].value)
                }
                _ => self.expr(e),
            },
        }
    }

    fn expr(&mut self, e: &Expr) -> bool {
        let ok = self.takes(e);
        if !ok {
            self.refused.get_or_insert(e.span);
        }
        ok
    }

    fn takes(&mut self, e: &Expr) -> bool {
        // A value changed on its way (boxed, wrapped as a result...) is
        // left to the native back end.
        if self.chk.wrap[e.id]
            || self.chk.okwrap[e.id].is_some()
            || self.chk.json[e.id].is_some()
            || self.chk.fnrefs[e.id].is_some()
        {
            return false;
        }
        if !matches!(
            self.chk.types[e.id],
            Type::Int | Type::Bool | Type::Float | Type::Decimal | Type::Unit | Type::Never
        ) {
            return false;
        }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Float(_) | ExprKind::Decimal(_) => {
                true
            }
            ExprKind::Var(n) => self.var(n) == Some(Var::Scalar),
            ExprKind::Unary(_, x) => self.scalar(x) && self.expr(x),
            ExprKind::Binary(_, l, r) => {
                self.scalar(l) && self.scalar(r) && self.expr(l) && self.expr(r)
            }
            ExprKind::Index { base, index } => {
                self.list_var(base) && self.scalar(index) && self.expr(index)
            }
            ExprKind::Method { recv, args, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::Len)) =>
            {
                args.is_empty() && (self.list_var(recv) || self.str_var(recv))
            }
            // The error of a read outside a record read in place.
            ExprKind::Method { recv, args, .. } if oob(self.chk, e).is_some() => {
                self.str_var(recv)
                    && args
                        .iter()
                        .all(|a| self.scalar(&a.value) && self.expr(&a.value))
            }
            // `b.int32_be(at)` and the others, on a Bytes variable.
            ExprKind::Method { recv, args, .. } if fixed(self.chk, e).is_some() => {
                self.str_var(recv) && self.scalar(&args[0].value) && self.expr(&args[0].value)
            }
            // `s.byte(i)` on a String parameter.
            ExprKind::Method { recv, args, .. } if is_byte(self.chk, e) => {
                self.str_var(recv) && self.scalar(&args[0].value) && self.expr(&args[0].value)
            }
            // Decimal arithmetic: `x.round(2)`, `n.to_decimal()`, ...
            ExprKind::Method { recv, args, .. } if dec_op(self.chk, e).is_some() => {
                self.scalar(recv)
                    && self.expr(recv)
                    && args
                        .iter()
                        .all(|a| self.kind(&a.value) == Some(K::Int) && self.expr(&a.value))
            }
            // Number methods LLVM has as instructions: `n.to_float()`, `x.sqrt()`, ...
            ExprKind::Method { recv, args, .. } if float_op(self.chk, e).is_some() => {
                self.scalar(recv)
                    && self.expr(recv)
                    && args
                        .iter()
                        .all(|a| self.scalar(&a.value) && self.expr(&a.value))
            }
            // `panic("a fixed message")`, and so `assert(cond, "message")`.
            ExprKind::Call { args, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::Panic)) =>
            {
                matches!(args[0].value.kind, ExprKind::Str(_))
            }
            ExprKind::Call { args, .. } => self.call(e, None, args, false),
            ExprKind::Method { recv, args, .. } => self.call(e, Some(recv), args, false),
            ExprKind::If { cond, then, els } => {
                self.expr(cond) && self.block(then) && els.as_ref().is_none_or(|b| self.block(b))
            }
            // `x.to_int() ?? 0` on a Float: no optional is made.
            ExprKind::Coalesce(l, r) => self.float_to_int(l) && self.scalar(e) && self.expr(r),
            // `match x.to_int() { some(n) -> ...  none -> ... }`, the same.
            ExprKind::Match { scrut, arms } if to_int_of(self.chk, scrut).is_some() => {
                self.float_to_int(scrut)
                    && arms.iter().all(|a| {
                        self.scopes.push(HashMap::new());
                        if let Pattern::Some(n) = &a.pat {
                            let names = self.scopes.last_mut().unwrap();
                            names.insert(n.clone(), Var::Scalar);
                        }
                        let ok = self.block(&a.body);
                        self.scopes.pop();
                        ok
                    })
            }
            ExprKind::Match { scrut, arms } => {
                self.scalar(scrut)
                    && self.kind(scrut) != Some(K::Dec)
                    && self.expr(scrut)
                    && arms.iter().all(|a| {
                        matches!(
                            a.pat,
                            Pattern::Int(_) | Pattern::Bool(_) | Pattern::Wildcard
                        ) && self.block(&a.body)
                    })
            }
            _ => false,
        }
    }

    /// `x.to_int()` on a Float that can be computed here, used as it is.
    fn float_to_int(&mut self, e: &Expr) -> bool {
        match to_int_of(self.chk, e) {
            Some(x) => !self.chk.wrap[e.id] && self.expr(x),
            None => false,
        }
    }

    /// A call to another compute function. `list_result`: the call makes
    /// a list (only allowed where it is stored or returned).
    fn call(&mut self, e: &Expr, recv: Option<&Expr>, args: &[Arg], list_result: bool) -> bool {
        if let Some(Callee::Func { sym, ext: true, .. }) = &self.chk.callees[e.id] {
            // The math module's C functions: plain calls into the C library.
            return !list_result
                && (math_extern(sym).is_some() || bit_extern(sym).is_some())
                && args
                    .iter()
                    .all(|a| a.name.is_none() && self.scalar(&a.value) && self.expr(&a.value));
        }
        let Some(Callee::Func {
            sym,
            ext: false,
            ufcs,
        }) = &self.chk.callees[e.id]
        else {
            return false;
        };
        if list_result != self.list_fns.contains(sym) {
            return false;
        }
        // A Decimal isn't passed to another function: it would need BinX's
        // own form, which may allocate.
        let arg_ok = |s: &mut Self, a: &Expr| {
            (s.scalar(a) && s.kind(a) != Some(K::Dec) && s.expr(a)) || s.list_var(a) || s.str_var(a)
        };
        if let (Some(r), true) = (recv, *ufcs) {
            if !arg_ok(self, r) {
                return false;
            }
        }
        self.calls.push(sym.clone());
        self.places.push(e.span);
        args.iter()
            .all(|a| a.name.is_none() && arg_ok(self, &a.value))
    }
}

/// Is `e` a call of `b.int32_be(at)` or another fixed-width read? Its
/// (width in bytes, big-endian, signed).
fn fixed(chk: &Checked, e: &Expr) -> Option<(usize, bool, bool)> {
    match chk.callees[e.id].as_ref()? {
        Callee::BytesMethod(i) => crate::interp::fixed_read(crate::check::BYTES_METHODS[*i].name),
        _ => None,
    }
}

/// A read outside a record read in place (records.rs): `Some(true)` for
/// `$oob_byte`, `Some(false)` for `$oob_read`.
fn oob(chk: &Checked, e: &Expr) -> Option<bool> {
    match chk.callees[e.id].as_ref()? {
        Callee::BytesMethod(i) => match crate::check::BYTES_METHODS[*i].name {
            "$oob_byte" => Some(true),
            "$oob_read" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// The smallest and largest value a fixed-width read can give.
fn fixed_range(chk: &Checked, e: &Expr) -> Option<(i64, i64)> {
    let (w, _, signed) = fixed(chk, e)?;
    if w == 8 {
        return None;
    }
    let bits = 8 * w as u32;
    Some(if signed {
        (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
    } else {
        (0, (1i64 << bits) - 1)
    })
}

/// Is `e` a call of `s.byte(i)`?
fn is_byte(chk: &Checked, e: &Expr) -> bool {
    chk.callees[e.id]
        .as_ref()
        .is_some_and(crate::check::is_byte_method)
}

/// A loop over fixed-size records in a Bytes or String, the way Rust's
/// `chunks_exact` walks them:
///
/// ```text
/// while at + size <= b.len() {    # b isn't changed in the loop
///   ... b.byte(at + 22), b.int32_be(at + 18), f(b, at + 10) ...
///   at += size                     # the last statement, at's only change
/// }
/// ```
///
/// While `0 <= at` and `at + size <= b.len()`, a read at `at + c` of `w`
/// bytes is inside the record when `c + w <= size`, and no `at + c` with
/// `c <= size` can overflow. `while_stmt` tests that once before the loop.
struct Record {
    at: String,
    buf: String,
    size: Expr,
    /// Index expressions of reads, with the record bytes they need (c + w).
    reads: Vec<(usize, i64)>,
    /// `at + c` additions (`c >= 0`), with their `c`: no overflow check.
    adds: Vec<(usize, i64)>,
}

fn record_loop(chk: &Checked, cond: &Expr, body: &Block) -> Option<Record> {
    let ExprKind::Binary(BinOp::Le, sum, len) = &cond.kind else {
        return None;
    };
    let ExprKind::Binary(BinOp::Add, at_e, size) = &sum.kind else {
        return None;
    };
    let ExprKind::Var(at) = &at_e.kind else {
        return None;
    };
    let ExprKind::Method { recv, .. } = &len.kind else {
        return None;
    };
    if !matches!(chk.callees[len.id], Some(Callee::Len)) {
        return None;
    }
    let ExprKind::Var(buf) = &recv.kind else {
        return None;
    };
    let same_size = |e: &Expr| match (&e.kind, &size.kind) {
        (ExprKind::Int(a), ExprKind::Int(b)) => a == b,
        (ExprKind::Var(a), ExprKind::Var(b)) => a == b,
        _ => false,
    };
    match &size.kind {
        ExprKind::Int(k) if *k > 0 => {}
        ExprKind::Var(n) if changes(body, n) == 0 && n != at && n != buf => {}
        _ => return None,
    }
    if buf == at || changes(body, buf) != 0 || changes(body, at) != 1 {
        return None;
    }
    // The last statement: `at += size`.
    let (last, rest) = body.split_last()?;
    let StmtKind::Assign { target, value } = &last.kind else {
        return None;
    };
    if !matches!(&target.kind, ExprKind::Var(n) if n == at) {
        return None;
    }
    let ExprKind::Binary(BinOp::Add, l, r) = &value.kind else {
        return None;
    };
    if !matches!(&l.kind, ExprKind::Var(n) if n == at) || !same_size(r) {
        return None;
    }
    let mut rec = Record {
        at: at.clone(),
        buf: buf.clone(),
        size: (**size).clone(),
        reads: Vec::new(),
        adds: vec![(sum.id, 0), (value.id, 0)],
    };
    // `at` or `at + c`, with c.
    let offset = |e: &Expr| -> Option<(Option<usize>, i64)> {
        match &e.kind {
            ExprKind::Var(n) if n == at => Some((None, 0)),
            ExprKind::Binary(BinOp::Add, l, r) => match (&l.kind, &r.kind) {
                (ExprKind::Var(n), ExprKind::Int(c)) if n == at && *c >= 0 => {
                    Some((Some(e.id), *c))
                }
                _ => None,
            },
            _ => None,
        }
    };
    // Every expression in the body before `at += size`, at any depth.
    type Visit<'v> = std::cell::RefCell<&'v mut dyn FnMut(&Expr)>;
    fn walk(e: &Expr, f: &Visit) {
        (f.borrow_mut())(e);
        crate::ast::each_child(e, &mut |x| walk(x, f), &mut |b| walk_block(b, f));
    }
    fn walk_block(b: &[Stmt], f: &Visit) {
        for s in b {
            match &s.kind {
                StmtKind::Expr(e) | StmtKind::Let { value: e, .. } | StmtKind::Return(Some(e)) => {
                    walk(e, f)
                }
                StmtKind::Assign { target, value } => {
                    walk(target, f);
                    walk(value, f)
                }
                StmtKind::While { cond, body } => {
                    walk(cond, f);
                    walk_block(body, f)
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        crate::ast::ForIter::Range(a, b) => {
                            walk(a, f);
                            walk(b, f)
                        }
                        crate::ast::ForIter::List(x) => walk(x, f),
                    }
                    walk_block(body, f)
                }
                _ => {}
            }
        }
    }
    let mut visit = |e: &Expr| {
        if let Some((Some(id), c)) = offset(e) {
            rec.adds.push((id, c));
        }
        if let ExprKind::Method { recv, args, .. } = &e.kind {
            if !matches!(&recv.kind, ExprKind::Var(n) if n == buf) || args.len() != 1 {
                return;
            }
            let w = if is_byte(chk, e) {
                1
            } else if let Some((w, _, _)) = fixed(chk, e) {
                w as i64
            } else {
                return;
            };
            if let Some((_, c)) = offset(&args[0].value) {
                rec.reads.push((args[0].value.id, c + w));
            }
        }
    };
    walk_block(rest, &std::cell::RefCell::new(&mut visit));
    Some(rec)
}

/// Does `body` change list `name` anywhere, at any depth: a push, an item
/// assigned, or another list put in it? (`len` is the only method that
/// leaves it as it is.)
fn mutates(body: &Block, name: &str) -> bool {
    fn in_expr(e: &Expr, name: &str) -> bool {
        if let ExprKind::Method { recv, name: m, .. } = &e.kind {
            if m != "len" && matches!(&recv.kind, ExprKind::Var(n) if n == name) {
                return true;
            }
        }
        let found = std::cell::Cell::new(false);
        crate::ast::each_child(
            e,
            &mut |x| found.set(found.get() || in_expr(x, name)),
            &mut |b| found.set(found.get() || mutates(b, name)),
        );
        found.get()
    }
    /// The variable an assignment changes: `xs`, `xs[i]`.
    fn root(e: &Expr) -> Option<&str> {
        match &e.kind {
            ExprKind::Var(n) => Some(n),
            ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => root(base),
            _ => None,
        }
    }
    body.iter().any(|s| match &s.kind {
        StmtKind::Assign { target, value } => {
            root(target) == Some(name) || in_expr(target, name) || in_expr(value, name)
        }
        StmtKind::While { cond, body } => in_expr(cond, name) || mutates(body, name),
        StmtKind::For { iter, body, .. } => {
            (match iter {
                ForIter::Range(a, b) => in_expr(a, name) || in_expr(b, name),
                ForIter::List(x) => in_expr(x, name),
            }) || mutates(body, name)
        }
        StmtKind::Spawn(e)
        | StmtKind::Expr(e)
        | StmtKind::Let { value: e, .. }
        | StmtKind::Return(Some(e)) => in_expr(e, name),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    })
}

/// A function's parameters and result, if LLVM can take it at all.
fn signature(f: &Func) -> Option<(Vec<K>, Option<K>)> {
    if f.is_extern || (f.module.is_empty() && f.name == "main") {
        return None;
    }
    let params = f
        .params
        .iter()
        .map(|p| K::of_te(&p.ty))
        .collect::<Option<Vec<_>>>()?;
    let ret = match &f.ret {
        None => None,
        Some(t) => Some(K::of_te(t)?),
    };
    // Decimals cross only an outlined loop's environment (src/codegen.rs
    // releases what they replace); a function's result is never one.
    if ret == Some(K::Dec) || (params.contains(&K::Dec) && !f.name.contains("$loop")) {
        return None;
    }
    Some((params, ret))
}

fn scan<'a>(f: &Func, chk: &'a Checked, list_fns: &'a HashSet<String>) -> Option<Vec<String>> {
    let (calls, _) = scan_with(f, chk, list_fns, &HashSet::new()).ok()?;
    Some(calls)
}

/// The most statements a function (or loop) can have and still go through
/// LLVM. Measured on one function of arithmetic statements: 12,000 compile
/// in about a second and 24,000 in about five, but 70,000 took over ten
/// minutes, as clang's optimizer slows down faster than the code grows.
/// Bigger code is machine-written (tables, generated parsers) and goes
/// through BinX's own back end, whose time grows with the size.
const MAX_LLVM_STMTS: usize = 10_000;

/// `scan`, where the list parameters named in `muts` may have items written:
/// the functions it calls and where, or the code that LLVM can't take.
fn scan_with<'a>(
    f: &Func,
    chk: &'a Checked,
    list_fns: &'a HashSet<String>,
    muts: &HashSet<String>,
) -> Result<(Vec<String>, Vec<Span>), Span> {
    if stmt_count(&f.body) > MAX_LLVM_STMTS {
        return Err(f.name_span);
    }
    let (params, ret) = signature(f).ok_or(f.name_span)?;
    let mut top = HashMap::new();
    for (p, k) in f.params.iter().zip(&params) {
        top.insert(
            p.name.clone(),
            match k {
                K::List(_) if muts.contains(&p.name) => Var::ParamListMut,
                K::List(_) => Var::ParamList,
                K::Str => Var::ParamStr,
                _ => Var::Scalar,
            },
        );
    }
    let mut s = Scan {
        chk,
        calls: Vec::new(),
        places: Vec::new(),
        scopes: vec![top],
        loop_depth: 0,
        ret,
        list_fns,
        refused: None,
    };
    if s.block(&f.body) {
        Ok((s.calls, s.places))
    } else {
        Err(s.refused.unwrap_or(f.name_span))
    }
}

/// The functions LLVM compiles, by symbol.
///
/// One exception, measured: in checked code, a recursive function without
/// loops (like fib) stays on BinX's own back end. Its overflow checks stop
/// LLVM from turning the recursion into a loop, and the own back end's
/// leaner calls are then about 10% faster.
pub fn compute_functions(
    prog: &Program,
    chk: &Checked,
    unchecked: bool,
    std_modules: &[&str],
) -> HashSet<String> {
    let list_fns: HashSet<String> = prog
        .funcs
        .iter()
        .filter(|f| matches!(signature(f), Some((_, Some(K::List(_))))))
        .map(func_sym)
        .collect();
    let mut cand: HashMap<String, Vec<String>> = HashMap::new();
    for f in &prog.funcs {
        if let Some(calls) = scan(f, chk, &list_fns) {
            cand.insert(func_sym(f), calls);
        }
    }
    drop_unresolved(&mut cand);
    let set: HashSet<String> = cand.keys().cloned().collect();
    let rec = recursive(prog, chk, &set);
    for f in &prog.funcs {
        let sym = func_sym(f);
        let std = std_modules.contains(&f.module.as_str());
        let checked = f.keeps_check("overflow", unchecked, std);
        if checked && rec.contains(&sym) && !has_loop(&f.body) {
            cand.remove(&sym);
        }
    }
    drop_unresolved(&mut cand);
    cand.into_keys().collect()
}

/// The loops LLVM compiles on their own, in functions it doesn't compile
/// whole (src/outline.rs).
pub fn outlines(
    prog: &Program,
    chk: &Checked,
    compute: &HashSet<String>,
) -> crate::outline::Outlines {
    let list_fns: HashSet<String> = prog
        .funcs
        .iter()
        .filter(|f| matches!(signature(f), Some((_, Some(K::List(_))))))
        .map(func_sym)
        .collect();
    crate::outline::find(prog, chk, compute, &|f, muts| {
        let (calls, places) = scan_with(f, chk, &list_fns, muts)?;
        match calls.iter().position(|c| !compute.contains(c)) {
            Some(i) => Err(places[i]),
            None => Ok(()),
        }
    })
}

/// Does a block contain a `while` or `for` loop?
fn has_loop(b: &Block) -> bool {
    fn expr(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::If { then, els, .. } => {
                has_loop(then) || els.as_ref().is_some_and(|b| has_loop(b))
            }
            ExprKind::Match { arms, .. } => arms.iter().any(|a| has_loop(&a.body)),
            _ => false,
        }
    }
    b.iter().any(|s| match &s.kind {
        StmtKind::While { .. } | StmtKind::For { .. } => true,
        StmtKind::Let { value: e, .. } | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => expr(e),
        StmtKind::Assign { value, .. } => expr(value),
        _ => false,
    })
}

/// How large LLVM may make a loop by the copies asked for here, in its own
/// instructions (clang's `-pragma-unroll-threshold`; its default is 16384,
/// which still takes seconds when such loops nest through calls).
pub const UNROLL_SIZE: usize = 4096;

/// Above this many statements (counted inside `if` and `match` too), a
/// time-sliced loop isn't asked to unroll: the copies would cost more in
/// code size than they save.
const UNROLL_STMTS: usize = 16;

/// Statements in a block, counting those inside `if` and `match` arms.
fn stmt_count(b: &Block) -> usize {
    fn expr(e: &Expr) -> usize {
        match &e.kind {
            ExprKind::If { then, els, .. } => stmt_count(then) + els.as_ref().map_or(0, stmt_count),
            ExprKind::Match { arms, .. } => arms.iter().map(|a| stmt_count(&a.body)).sum(),
            _ => 0,
        }
    }
    b.iter()
        .map(|s| {
            1 + match &s.kind {
                StmtKind::While { body, .. } | StmtKind::For { body, .. } => stmt_count(body),
                StmtKind::Let { value: e, .. } | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    expr(e)
                }
                StmtKind::Assign { value, .. } => expr(value),
                _ => 0,
            }
        })
        .sum()
}

/// Is a short loop, written to take `turns`, copied once for each of them? Not with two levels
/// of loops inside. With one: 24 x 60 x 60 turns took LLVM 12 seconds, and the program ran
/// slower for it; 16 x 16 and 8 x 32 take it one, and run up to a third faster.
fn copied_whole(turns: Option<i64>, body: &Block) -> bool {
    let inside = written_turns(body);
    match (loop_depth(body), turns) {
        (0, _) => true,
        (1, None) => inside == 0,
        (1, Some(n)) => n <= 16 && n.saturating_mul(inside) <= 256,
        _ => false,
    }
}

/// The most turns that a loop right inside `b` is written to take, `for k in 0..60`. 0 when no
/// bound is a number.
fn written_turns(b: &Block) -> i64 {
    let turns = |s: &Stmt| match &s.kind {
        StmtKind::For {
            iter: ForIter::Range(from, to),
            ..
        } => match (&from.kind, &to.kind) {
            (ExprKind::Int(from), ExprKind::Int(to)) => to.saturating_sub(*from),
            _ => 0,
        },
        _ => 0,
    };
    b.iter().map(turns).max().unwrap_or(0)
}

/// How deeply loops nest inside a block: 0 with no loop, 1 with loops that
/// have no loop inside, and so on.
fn loop_depth(b: &Block) -> usize {
    fn expr(e: &Expr) -> usize {
        match &e.kind {
            ExprKind::If { then, els, .. } => {
                loop_depth(then).max(els.as_ref().map_or(0, |b| loop_depth(b)))
            }
            ExprKind::Match { arms, .. } => {
                arms.iter().map(|a| loop_depth(&a.body)).max().unwrap_or(0)
            }
            _ => 0,
        }
    }
    b.iter()
        .map(|s| match &s.kind {
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => 1 + loop_depth(body),
            StmtKind::Let { value: e, .. } | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                expr(e)
            }
            StmtKind::Assign { value, .. } => expr(value),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

/// The `+ 1` of every `xs[i] += 1` (or `xs[i]++`, or `xs[i] = xs[j] + 1`)
/// on a tally list of `f`: a variable declared once, as
/// `var xs = List.filled(n, c)` with `0 <= c <= 2^32`, whose items are
/// otherwise only read. Each item then only grows by 1 at a time from at
/// most 2^32, and reaching 2^63 would take more than 2^62 additions: over a
/// century at one per nanosecond, on one core (a list belongs to one
/// process). So its overflow check can't fail and isn't emitted, as with
/// k-mer counts in a histogram (`counts[kmer] += 1`), which C and Rust
/// leave unchecked too.
///
/// Conservative: a name declared more than once (another `let`, a `for`
/// variable, a parameter, a pattern), assigned as a whole, assigned any
/// other way, or given to a method other than `len` (one that could change
/// it in place, like `push`) is never a tally list.
fn tally_ids(f: &Func, chk: &Checked) -> Vec<usize> {
    #[derive(Default)]
    struct St {
        decls: HashMap<String, usize>,
        good: HashSet<String>,
        bad: HashSet<String>,
        ids: Vec<(String, usize)>,
    }
    fn decl(st: &mut St, n: &str) {
        *st.decls.entry(n.to_string()).or_default() += 1;
    }
    fn item_of(e: &Expr) -> Option<&str> {
        match &e.kind {
            ExprKind::Index { base, .. } => match &base.kind {
                ExprKind::Var(n) => Some(n),
                _ => None,
            },
            _ => None,
        }
    }
    fn one(e: &Expr) -> bool {
        matches!(e.kind, ExprKind::Int(1))
    }
    /// `n` if `v` is `n[..] + 1` or `1 + n[..]`.
    fn plus_one(v: &Expr) -> Option<&str> {
        match &v.kind {
            ExprKind::Binary(BinOp::Add, l, r) if one(r) => item_of(l),
            ExprKind::Binary(BinOp::Add, l, r) if one(l) => item_of(r),
            _ => None,
        }
    }
    fn root(e: &Expr) -> Option<&str> {
        match &e.kind {
            ExprKind::Var(n) => Some(n),
            ExprKind::Index { base, .. } | ExprKind::Field { base, .. } => root(base),
            _ => None,
        }
    }
    fn expr(st: &mut St, chk: &Checked, e: &Expr) {
        match &e.kind {
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    a.pat.binds().iter().for_each(|n| decl(st, n));
                }
            }
            ExprKind::Method { recv, name, .. }
                if name != "len" && !matches!(chk.callees[e.id], Some(Callee::ListFilled)) =>
            {
                if let Some(n) = root(recv) {
                    st.bad.insert(n.to_string());
                }
            }
            _ => {}
        }
        let cell = std::cell::RefCell::new(st);
        crate::ast::each_child(e, &mut |x| expr(&mut cell.borrow_mut(), chk, x), &mut |b| {
            block(&mut cell.borrow_mut(), chk, b)
        });
    }
    fn block(st: &mut St, chk: &Checked, b: &Block) {
        for s in b {
            match &s.kind {
                StmtKind::Let {
                    name,
                    mutable,
                    value,
                    ..
                } => {
                    decl(st, name);
                    if let ExprKind::Method { args, .. } = &value.kind {
                        let filled = matches!(chk.callees[value.id], Some(Callee::ListFilled));
                        let small = args.get(1).is_some_and(
                            |a| matches!(a.value.kind, ExprKind::Int(c) if (0..=1 << 32).contains(&c)),
                        );
                        if *mutable && filled && small {
                            st.good.insert(name.clone());
                        }
                    }
                    expr(st, chk, value);
                }
                StmtKind::Assign { target, value } => {
                    if let Some(n) = root(target) {
                        let ok = item_of(target) == Some(n) && plus_one(value) == Some(n);
                        if ok {
                            st.ids.push((n.to_string(), value.id));
                        } else {
                            st.bad.insert(n.to_string());
                        }
                    }
                    expr(st, chk, target);
                    expr(st, chk, value);
                }
                StmtKind::While { cond, body } => {
                    expr(st, chk, cond);
                    block(st, chk, body);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    decl(st, var);
                    match iter {
                        ForIter::Range(a, z) => {
                            expr(st, chk, a);
                            expr(st, chk, z);
                        }
                        ForIter::List(x) => expr(st, chk, x),
                    }
                    block(st, chk, body);
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    expr(st, chk, e)
                }
                _ => {}
            }
        }
    }
    let mut st = St::default();
    for p in &f.params {
        decl(&mut st, &p.name);
    }
    block(&mut st, chk, &f.body);
    st.ids
        .into_iter()
        .filter(|(n, _)| st.good.contains(n) && st.decls.get(n) == Some(&1) && !st.bad.contains(n))
        .map(|(_, id)| id)
        .collect()
}

/// Drops functions that call something LLVM doesn't compile, until stable.
fn drop_unresolved(cand: &mut HashMap<String, Vec<String>>) {
    loop {
        let bad: Vec<String> = cand
            .iter()
            .filter(|(_, calls)| calls.iter().any(|c| !cand.contains_key(c)))
            .map(|(k, _)| k.clone())
            .collect();
        if bad.is_empty() {
            break;
        }
        for b in bad {
            cand.remove(&b);
        }
    }
}

/// Functions on a call cycle (they need a stack check on entry).
fn recursive(prog: &Program, chk: &Checked, set: &HashSet<String>) -> HashSet<String> {
    let list_fns: HashSet<String> = set
        .iter()
        .filter(|s| {
            prog.funcs
                .iter()
                .any(|f| &func_sym(f) == *s && matches!(signature(f), Some((_, Some(K::List(_))))))
        })
        .cloned()
        .collect();
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    for f in prog.funcs.iter().filter(|f| set.contains(&func_sym(f))) {
        graph.insert(func_sym(f), scan(f, chk, &list_fns).unwrap_or_default());
    }
    let mut out = HashSet::new();
    for start in graph.keys() {
        let mut seen = HashSet::new();
        let mut stack: Vec<&String> = graph[start].iter().collect();
        while let Some(n) = stack.pop() {
            if n == start {
                out.insert(start.clone());
                break;
            }
            if seen.insert(n.clone()) {
                if let Some(next) = graph.get(n) {
                    stack.extend(next.iter());
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- IR

pub struct Options<'a> {
    pub unchecked: bool,
    pub preempt: bool,
    /// `--like-c`: unchecked arithmetic follows C's rule that signed
    /// overflow never happens (`nsw`), instead of wrapping.
    pub c_overflow: bool,
    pub std_modules: &'a [&'a str],
    /// The long texts that BinX's own code has in it (`tables::label`).
    pub kept: HashSet<String>,
    /// All of it in one file, for people who read or change it.
    pub one_piece: bool,
}

impl Options<'_> {
    /// Does an overflow stop the program in this function? The standard
    /// library and `@checked` always check; `--unchecked` and
    /// `@unchecked(overflow)` don't.
    fn checks(&self, f: &Func) -> bool {
        let std = self.std_modules.contains(&f.module.as_str());
        f.keeps_check("overflow", self.unchecked, std)
    }
}

/// Parameters that get the same whole-number literal at every call, as
/// (function symbol, parameter index) -> value. Compute functions use the
/// value itself, so LLVM can fold it in, as C and Rust do once they inline:
/// `count(reads, 8)` turns a `% size` into a bit mask. A function called
/// with named arguments, as a method or through a function value keeps
/// all its parameters.
fn constant_params(prog: &Program, chk: &Checked, lists: bool) -> HashMap<(String, usize), i64> {
    type Lets = HashMap<String, i64>;
    fn literal(e: &Expr, lets: &Lets) -> Option<i64> {
        match &e.kind {
            ExprKind::Int(v) => Some(*v),
            ExprKind::List(items) => Some(-1 - items.len() as i64), // a length, told apart below
            ExprKind::Var(n) => lets.get(n).copied(),
            ExprKind::Unary(UnOp::Neg, x) => match x.kind {
                ExprKind::Int(v) => v.checked_neg(),
                _ => None,
            },
            _ => None,
        }
    }
    type Seen = HashMap<(String, usize), Option<i64>>;
    fn walk(
        e: &Expr,
        chk: &Checked,
        lets: &Lets,
        st: &std::cell::RefCell<(Seen, HashSet<String>)>,
    ) {
        {
            let (seen, opaque) = &mut *st.borrow_mut();
            if let Some(sym) = &chk.fnrefs[e.id] {
                opaque.insert(sym.clone());
            }
            match (&e.kind, &chk.callees[e.id]) {
                (
                    ExprKind::Call { args, .. },
                    Some(Callee::Func {
                        sym, ext: false, ..
                    }),
                ) => {
                    if args.iter().any(|a| a.name.is_some()) {
                        opaque.insert(sym.clone());
                    }
                    for (i, a) in args.iter().enumerate() {
                        let v = literal(&a.value, lets);
                        seen.entry((sym.clone(), i))
                            .and_modify(|old| {
                                if *old != v {
                                    *old = None
                                }
                            })
                            .or_insert(v);
                    }
                }
                (ExprKind::Method { .. }, Some(Callee::Func { sym, .. })) => {
                    opaque.insert(sym.clone());
                }
                _ => {}
            }
        }
        crate::ast::each_child(e, &mut |x| walk(x, chk, lets, st), &mut |b| {
            crate::codegen::for_each_expr(b, &mut |x| walk(x, chk, lets, st))
        });
    }
    let st = std::cell::RefCell::new((HashMap::new(), HashSet::new()));
    for f in &prog.funcs {
        let lets = literal_lets(f);
        crate::codegen::for_each_expr(&f.body, &mut |e| walk(e, chk, &lets, &st));
    }
    let (seen, opaque) = st.into_inner();
    // Whole numbers are kept as they are; list lengths L as -1 - L, so the
    // two can't be confused. `lists` picks which kind is returned.
    let is_len = |sym: &str, i: usize| {
        prog.funcs
            .iter()
            .find(|f| func_sym(f) == sym)
            .and_then(|f| f.params.get(i))
            .is_some_and(|p| matches!(p.ty, crate::ast::TypeExpr::List(..)))
    };
    seen.into_iter()
        .filter_map(|((sym, i), v)| Some(((sym, i), v?)))
        .filter(|((sym, _), _)| !opaque.contains(sym))
        .filter_map(|((sym, i), v)| {
            let len = is_len(&sym, i);
            match (lists, len) {
                (false, false) => Some(((sym, i), v)),
                (true, true) if v < 0 => Some(((sym, i), -1 - v)),
                _ => None,
            }
        })
        .collect()
}

/// The bits each whole-number parameter can need (see `value_bits`), from
/// every call in the program: `is_prime(n)` called only inside
/// `for n in 0..3000000` gets `n < 2^22`. Functions that can be called in
/// ways not written as calls (passed as values, methods, named arguments)
/// get 64. Bits only grow, from 0, until no call needs more.
fn param_bits(prog: &Program, chk: &Checked, opt: &Options) -> HashMap<(String, usize), u32> {
    fn calls(e: &Expr, chk: &Checked, out: &mut Vec<Expr>, opaque: &mut HashSet<String>) {
        if let Some(sym) = &chk.fnrefs[e.id] {
            opaque.insert(sym.clone());
        }
        match (&e.kind, &chk.callees[e.id]) {
            (
                ExprKind::Call { args, .. },
                Some(Callee::Func {
                    sym, ext: false, ..
                }),
            ) => {
                if args.iter().any(|a| a.name.is_some()) {
                    opaque.insert(sym.clone());
                } else {
                    out.push(e.clone());
                }
            }
            (ExprKind::Method { .. }, Some(Callee::Func { sym, .. })) => {
                opaque.insert(sym.clone());
            }
            _ => {}
        }
        let (o, op) = (
            std::cell::RefCell::new(Vec::new()),
            std::cell::RefCell::new(HashSet::new()),
        );
        crate::ast::each_child(
            e,
            &mut |x| calls(x, chk, &mut o.borrow_mut(), &mut op.borrow_mut()),
            &mut |b| {
                crate::codegen::for_each_expr(b, &mut |x| {
                    calls(x, chk, &mut o.borrow_mut(), &mut op.borrow_mut())
                })
            },
        );
        out.extend(o.into_inner());
        opaque.extend(op.into_inner());
    }
    let mut opaque = HashSet::new();
    let mut sites: Vec<(&Func, Vec<Expr>)> = Vec::new();
    for f in &prog.funcs {
        let mut out = Vec::new();
        crate::codegen::for_each_expr(&f.body, &mut |e| calls(e, chk, &mut out, &mut opaque));
        sites.push((f, out));
    }
    let mut bits: HashMap<(String, usize), u32> = HashMap::new();
    for f in &prog.funcs {
        let sym = func_sym(f);
        let int_only = !opaque.contains(&sym) && !f.is_extern;
        for (i, p) in f.params.iter().enumerate() {
            let int = p.ty.plain() == Some(Type::Int);
            bits.insert((sym.clone(), i), if int && int_only { 0 } else { 64 });
        }
    }
    // Each round either grows some parameter's bits or ends; a parameter
    // grows at most 64 times. The limit only guards against a mistake.
    for _ in 0..64 * bits.len() + 2 {
        let mut changed = false;
        for (f, calls) in &sites {
            let proofs = opt.checks(f); // else it may wrap: see `func`
            let env = value_bits(f, &bits, proofs);
            for c in calls {
                let (ExprKind::Call { args, .. }, Some(Callee::Func { sym, .. })) =
                    (&c.kind, &chk.callees[c.id])
                else {
                    continue;
                };
                for (i, a) in args.iter().enumerate() {
                    let b = expr_bits(&a.value, &env, proofs);
                    if let Some(cur) = bits.get_mut(&(sym.clone(), i)) {
                        if b > *cur {
                            *cur = b;
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            return bits;
        }
    }
    bits.values_mut().for_each(|b| *b = 64);
    bits
}

/// A list index in a loop body that `range_loop` can prove in bounds:
/// `list[var]`, `list[var + offset]` or `list[offset + var]`.
struct SafeIndex {
    list: String,
    /// `list` is a String and the index is that of `list.byte(index)`.
    string: bool,
    /// The index expression, with the loop's own `let`s it may use
    /// (`let c = 6 * j` ... `s[c + 3]`), and the ids of its `+ - *`.
    index: Expr,
    lets: HashMap<String, Expr>,
    ops: Vec<usize>,
    /// Whether it changes with the loop variable (else one end is enough).
    moves: bool,
    /// The index as `base + offset` (offset a number written in the code),
    /// and the base written out with the lets substituted: indexes with
    /// the same base are tested together, at their smallest and largest
    /// offsets (`s[b]` ... `s[b + 5]`: two comparisons, not twelve).
    base: Expr,
    offset: i64,
    key: String,
    /// A guard of a read in place (records.rs), not a read: its `if` id
    /// and the read's width. `list` is then the variable holding the
    /// record's size, which the index plus `width - 1` must stay below.
    guard: Option<(usize, i64)>,
}

/// Does `e` read a variable for which `is` says true?
fn reads_any(e: &Expr, is: &dyn Fn(&str) -> bool) -> bool {
    if let ExprKind::Var(n) = &e.kind {
        return is(n);
    }
    let found = std::cell::Cell::new(false);
    crate::ast::each_child(
        e,
        &mut |x| found.set(found.get() || reads_any(x, is)),
        // Code in blocks (an `if` as a value) is never part of an index.
        &mut |_| found.set(true),
    );
    found.get()
}

/// The indexes of `body` (the body of `for var in a..b`) that `range_loop`
/// can check once before the loop. None when the body has a loop inside
/// (keeping the copy small). The list must not be pushed to or assigned in
/// the body, so its length can't change, and the offset must use only
/// literals and variables the body doesn't declare or assign, with `+`,
/// `-` and `*`.
fn safe_indexes(chk: &Checked, var: &str, body: &Block) -> Vec<SafeIndex> {
    /// (list, index, how many lets come before it, a String's byte, a guard)
    type Candidate = (String, Expr, usize, bool, Option<(usize, i64)>);
    #[derive(Default)]
    struct Scan {
        changed: HashSet<String>,
        pushed: HashSet<String>,
        loops: bool,
        /// (list, index, how many of `lets` come before it, a String's
        /// byte, a guard's `if` and width)
        indexes: Vec<Candidate>,
        /// `let`s directly in the loop body (not in an `if` inside it), in order.
        lets: Vec<(String, Expr)>,
        /// How often each name is bound anywhere in the body.
        bound: HashMap<String, usize>,
        depth: usize,
    }
    type St = std::cell::RefCell<Scan>;
    fn block(b: &Block, chk: &Checked, st: &St) {
        for s in b {
            match &s.kind {
                StmtKind::Let {
                    name,
                    value,
                    mutable,
                    ..
                } => {
                    expr(value, chk, st);
                    let mut sc = st.borrow_mut();
                    sc.changed.insert(name.clone());
                    *sc.bound.entry(name.clone()).or_insert(0) += 1;
                    if sc.depth == 0 && !*mutable {
                        sc.lets.push((name.clone(), value.clone()));
                    }
                }
                StmtKind::Assign { target, value } => {
                    if let ExprKind::Var(n) = &target.kind {
                        st.borrow_mut().changed.insert(n.clone());
                    }
                    expr(target, chk, st);
                    expr(value, chk, st);
                }
                StmtKind::While { .. } | StmtKind::For { .. } => st.borrow_mut().loops = true,
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    expr(e, chk, st)
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    fn expr(e: &Expr, chk: &Checked, st: &St) {
        match &e.kind {
            ExprKind::Index { base, index } => {
                if let ExprKind::Var(n) = &base.kind {
                    let mut sc = st.borrow_mut();
                    let seen = sc.lets.len();
                    sc.indexes
                        .push((n.clone(), (**index).clone(), seen, false, None));
                }
            }
            ExprKind::Method { recv, args, .. } if is_byte(chk, e) => {
                if let ExprKind::Var(n) = &recv.kind {
                    let mut sc = st.borrow_mut();
                    let seen = sc.lets.len();
                    sc.indexes
                        .push((n.clone(), args[0].value.clone(), seen, true, None));
                }
            }
            ExprKind::Method { recv, .. } if matches!(chk.callees[e.id], Some(Callee::Push)) => {
                if let ExprKind::Var(n) = &recv.kind {
                    st.borrow_mut().pushed.insert(n.clone());
                }
            }
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    for n in a.pat.binds() {
                        let mut sc = st.borrow_mut();
                        sc.changed.insert(n.clone());
                        *sc.bound.entry(n.clone()).or_insert(0) += 1;
                    }
                }
            }
            // `if i >= 0 and i <= size - w { ... }`: a read in place's guard.
            ExprKind::If { cond, .. } if chk.guards.contains_key(&e.id) => {
                if let ExprKind::Binary(BinOp::And, lo, _) = &cond.kind {
                    if let ExprKind::Binary(BinOp::Ge, i, _) = &lo.kind {
                        let g = &chk.guards[&e.id];
                        let mut sc = st.borrow_mut();
                        let seen = sc.lets.len();
                        sc.indexes.push((
                            g.size.clone(),
                            (**i).clone(),
                            seen,
                            false,
                            Some((e.id, g.width)),
                        ));
                    }
                }
            }
            _ => {}
        }
        crate::ast::each_child(e, &mut |x| expr(x, chk, st), &mut |b| {
            st.borrow_mut().depth += 1;
            block(b, chk, st);
            st.borrow_mut().depth -= 1;
        });
    }
    /// Whether `e` is a whole-number expression that changes with `var`
    /// along a straight line (`6 * j + b + 3`): built from the loop
    /// variable, numbers, names the loop doesn't change and the loop's own
    /// `let`s of the same kind, with `+`, `-`, and `*` where at most one
    /// side depends on `var`. Then every part of it moves steadily with
    /// `var`, so its smallest and largest values are at the first and last
    /// pass. Collects the ids of its `+ - *` in `ops`.
    fn affine(
        e: &Expr,
        var: &str,
        changed: &HashSet<String>,
        lets: &HashMap<String, Expr>,
        ops: &mut Vec<usize>,
        depth: usize,
    ) -> Option<bool> {
        if depth > 16 {
            return None;
        }
        match &e.kind {
            ExprKind::Int(_) => Some(false),
            ExprKind::Var(n) if n == var => Some(true),
            ExprKind::Var(n) => match lets.get(n) {
                Some(v) => affine(v, var, changed, lets, ops, depth + 1),
                None if !changed.contains(n) => Some(false),
                None => None,
            },
            ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), l, r) => {
                let a = affine(l, var, changed, lets, ops, depth + 1)?;
                let b = affine(r, var, changed, lets, ops, depth + 1)?;
                if *op == BinOp::Mul && a && b {
                    return None;
                }
                ops.push(e.id);
                Some(a || b)
            }
            _ => None,
        }
    }
    let st: St = Default::default();
    block(body, chk, &st);
    let sc = st.into_inner();
    if sc.loops || sc.changed.contains(var) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (list, index, seen, string, guard) in sc.indexes {
        if sc.pushed.contains(&list) || sc.changed.contains(&list) || list == var {
            continue;
        }
        // The loop's own lets this index can see: bound once, with `let`. One
        // that uses a name from outside that the loop declares later
        // (`let a = i + k` and then `let k = 0`) can't be written out: the
        // name means something else by then.
        let mut lets: HashMap<String, Expr> = HashMap::new();
        for (n, v) in &sc.lets[..seen] {
            let later = |x: &str| sc.bound.contains_key(x) && !lets.contains_key(x);
            if sc.bound.get(n) == Some(&1) && !reads_any(v, &later) {
                lets.insert(n.clone(), v.clone());
            }
        }
        let mut ops = Vec::new();
        let Some(moves) = affine(&index, var, &sc.changed, &lets, &mut ops, 0) else {
            continue;
        };
        let (base, offset) = match &index.kind {
            ExprKind::Binary(BinOp::Add, l, r) if matches!(r.kind, ExprKind::Int(_)) => {
                let ExprKind::Int(k) = r.kind else {
                    unreachable!()
                };
                ((**l).clone(), k)
            }
            ExprKind::Binary(BinOp::Add, l, r) if matches!(l.kind, ExprKind::Int(_)) => {
                let ExprKind::Int(k) = l.kind else {
                    unreachable!()
                };
                ((**r).clone(), k)
            }
            ExprKind::Binary(BinOp::Sub, l, r) if matches!(r.kind, ExprKind::Int(k) if k != i64::MIN) =>
            {
                let ExprKind::Int(k) = r.kind else {
                    unreachable!()
                };
                ((**l).clone(), -k)
            }
            _ => (index.clone(), 0),
        };
        let dot = match guard {
            Some((_, w)) => format!("$guard{w}"),
            None if string => ".byte".into(),
            None => String::new(),
        };
        let key = format!("{list}{dot}[{}]", index_key(&base, &lets, 0));
        out.push(SafeIndex {
            list,
            string,
            index,
            lets,
            ops,
            moves,
            base,
            offset,
            key,
            guard,
        });
    }
    out
}

/// A list index in a loop body whose largest value is known from its
/// shape: `xs[s.byte(i)]` (at most 255), `xs[v & 1023]`. If the list is
/// at least that long (tested once before the loop), the index is always
/// in bounds. Only lists the body doesn't push to or assign.
struct BoundedIndex {
    list: String,
    /// Values the index is at most (each 0 or more), all tested.
    max: Vec<Bound>,
    /// The index expression's id.
    id: usize,
}

/// A value an index can't exceed: a number, or a variable's value when the
/// loop starts (a `mask` set before it, or the index variable itself).
#[derive(Clone)]
enum Bound {
    Num(i64),
    Name(String),
}

/// A variable the body changes only by a step of known range, at most once
/// per pass in each place (`n++`, `t += s.byte(i) - 33`), or sets to a
/// number (`n = 0`). Over P passes it stays within its first value (or a
/// number it is set to) plus P times the steps' total range: tested once
/// before the loop, then its additions need no overflow check.
struct Counter {
    name: String,
    /// The smallest and largest total change in one pass.
    lo: i64,
    hi: i64,
    /// The numbers it is set to.
    resets: Vec<i64>,
    /// Ids of the additions that no longer need a check.
    ids: Vec<usize>,
}

/// The smallest and largest value of a step, if known from its shape.
fn step_range(chk: &Checked, e: &Expr, ids: &mut Vec<usize>) -> Option<(i64, i64)> {
    const LIM: i64 = 1 << 32;
    match &e.kind {
        // (The smallest Int has no positive twin: `abs` gives it back.)
        ExprKind::Int(k) if (-LIM..=LIM).contains(k) => Some((*k, *k)),
        ExprKind::Method { .. } if is_byte(chk, e) => Some((0, 255)),
        ExprKind::Method { .. } if fixed_range(chk, e).is_some() => fixed_range(chk, e),
        ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), l, r) => {
            let (a, b) = step_range(chk, l, ids)?;
            let (c, d) = step_range(chk, r, ids)?;
            ids.push(e.id);
            if *op == BinOp::Add {
                Some((a + c, b + d))
            } else {
                Some((a - d, b - c))
            }
        }
        _ => None,
    }
}

/// The bounded indexes and the counters of the body of a range loop over
/// `var` (none when the body has a loop inside, or changes `var`).
fn loop_facts(chk: &Checked, var: &str, body: &Block) -> (Vec<BoundedIndex>, Vec<Counter>) {
    #[derive(Default)]
    struct Scan {
        /// Names declared in the body.
        declared: HashSet<String>,
        /// Lists pushed to or assigned.
        resized: HashSet<String>,
        loops: bool,
        indexes: Vec<(String, Vec<Bound>, usize)>,
        /// (list, index variable, index id): resolved with `masked`.
        var_indexes: Vec<(String, String, usize)>,
        /// Variables the body only sets to `x & m`: the bounds `m`.
        masked: HashMap<String, Vec<Bound>>,
        unmasked: HashSet<String>,
        counters: Vec<Counter>,
        /// Variables assigned in any other way.
        other: HashSet<String>,
    }
    type St = std::cell::RefCell<Scan>;
    fn max_of(chk: &Checked, e: &Expr) -> Option<Bound> {
        match &e.kind {
            ExprKind::Method { .. } if is_byte(chk, e) => Some(Bound::Num(255)),
            ExprKind::Binary(BinOp::BitAnd, l, r) => match (&l.kind, &r.kind) {
                (_, ExprKind::Int(k)) | (ExprKind::Int(k), _) if *k >= 0 => Some(Bound::Num(*k)),
                (_, ExprKind::Var(m)) => Some(Bound::Name(m.clone())),
                _ => None,
            },
            _ => None,
        }
    }
    fn block(b: &Block, chk: &Checked, st: &St) {
        for s in b {
            match &s.kind {
                StmtKind::Let { name, value, .. } => {
                    expr(value, chk, st);
                    st.borrow_mut().declared.insert(name.clone());
                }
                StmtKind::Assign { target, value } => {
                    expr(target, chk, st);
                    expr(value, chk, st);
                    let ExprKind::Var(n) = &target.kind else {
                        continue;
                    };
                    let mut sc = st.borrow_mut();
                    sc.resized.insert(n.clone());
                    if chk.types[target.id] != Type::Int {
                        continue;
                    }
                    match &value.kind {
                        ExprKind::Binary(BinOp::BitAnd, ..) => match max_of(chk, value) {
                            Some(b) => sc.masked.entry(n.clone()).or_default().push(b),
                            None => {
                                sc.unmasked.insert(n.clone());
                            }
                        },
                        _ => {
                            sc.unmasked.insert(n.clone());
                        }
                    }
                    let step = match &value.kind {
                        ExprKind::Int(r) => Some((None, Some(*r), Vec::new())),
                        ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), l, r) if matches!(&l.kind, ExprKind::Var(m) if m == n) =>
                        {
                            let mut ids = Vec::new();
                            step_range(chk, r, &mut ids).map(|(a, b)| {
                                ids.push(value.id);
                                let range = if *op == BinOp::Add { (a, b) } else { (-b, -a) };
                                (Some(range), None, ids)
                            })
                        }
                        _ => None,
                    };
                    match step {
                        None => {
                            sc.other.insert(n.clone());
                        }
                        Some((range, reset, ids)) => {
                            let c = match sc.counters.iter().position(|c| &c.name == n) {
                                Some(i) => &mut sc.counters[i],
                                None => {
                                    sc.counters.push(Counter {
                                        name: n.clone(),
                                        lo: 0,
                                        hi: 0,
                                        resets: Vec::new(),
                                        ids: Vec::new(),
                                    });
                                    sc.counters.last_mut().unwrap()
                                }
                            };
                            if let Some((a, b)) = range {
                                c.lo += a.min(0);
                                c.hi += b.max(0);
                            }
                            c.resets.extend(reset);
                            c.ids.extend(ids);
                        }
                    }
                }
                StmtKind::While { .. } | StmtKind::For { .. } => st.borrow_mut().loops = true,
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    expr(e, chk, st)
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    fn expr(e: &Expr, chk: &Checked, st: &St) {
        match &e.kind {
            ExprKind::Index { base, index } => {
                if let ExprKind::Var(n) = &base.kind {
                    match (max_of(chk, index), &index.kind) {
                        (Some(m), _) => {
                            st.borrow_mut().indexes.push((n.clone(), vec![m], index.id))
                        }
                        (None, ExprKind::Var(x)) => {
                            st.borrow_mut()
                                .var_indexes
                                .push((n.clone(), x.clone(), index.id))
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Method { recv, .. } if matches!(chk.callees[e.id], Some(Callee::Push)) => {
                if let ExprKind::Var(n) = &recv.kind {
                    st.borrow_mut().resized.insert(n.clone());
                }
            }
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    for n in a.pat.binds() {
                        st.borrow_mut().declared.insert(n.clone());
                    }
                }
            }
            _ => {}
        }
        crate::ast::each_child(e, &mut |x| expr(x, chk, st), &mut |b| block(b, chk, st));
    }
    let st: St = Default::default();
    block(body, chk, &st);
    let sc = st.into_inner();
    if sc.loops || sc.resized.contains(var) {
        return (Vec::new(), Vec::new());
    }
    // A bound must be a number, or a name the loop doesn't change.
    let fixed = |b: &Bound| match b {
        Bound::Num(_) => true,
        Bound::Name(m) => !sc.resized.contains(m) && !sc.declared.contains(m) && m != var,
    };
    let mut all = sc.indexes;
    all.retain(|(_, max, _)| max.iter().all(fixed));
    for (list, x, id) in sc.var_indexes {
        // `xs[k]`, where the loop only sets `k = ... & mask`: k is at most
        // its first value or `mask`.
        if let (Some(ms), false) = (sc.masked.get(&x), sc.unmasked.contains(&x)) {
            if !sc.declared.contains(&x) && x != var && ms.iter().all(fixed) {
                // The loop changes `x`, but its first value is what counts.
                let mut max = ms.clone();
                max.push(Bound::Name(x.clone()));
                all.push((list, max, id));
            }
        }
    }
    let indexes = all
        .into_iter()
        .filter(|(l, _, _)| !sc.resized.contains(l) && !sc.declared.contains(l) && l != var)
        .map(|(list, max, id)| BoundedIndex { list, max, id })
        .collect();
    let counters = sc
        .counters
        .into_iter()
        .filter(|c| !sc.other.contains(&c.name) && !sc.declared.contains(&c.name) && c.name != var)
        .filter(|c| !c.ids.is_empty())
        .collect();
    (indexes, counters)
}

/// An index expression written out (for `affine` expressions only), with
/// the loop's lets substituted.
fn index_key(e: &Expr, lets: &HashMap<String, Expr>, depth: usize) -> String {
    match &e.kind {
        ExprKind::Int(v) => v.to_string(),
        ExprKind::Var(n) => match lets.get(n) {
            Some(v) if depth < 16 => index_key(v, lets, depth + 1),
            _ => n.clone(),
        },
        ExprKind::Binary(op, l, r) => {
            let o = op.symbol();
            format!(
                "({} {o} {})",
                index_key(l, lets, depth + 1),
                index_key(r, lets, depth + 1)
            )
        }
        _ => "?".into(),
    }
}

/// The LLVM operation for a number method call `e`, if it has one:
/// (name, is an intrinsic `@llvm.NAME.f64`).
/// A Decimal method compiled inline (`x.round(2)`, `n.to_decimal()`):
/// its name, and for rounding the mode runtime/decimal.c uses (0 half up,
/// 1 half even, 2 down, 3 floor, 4 ceil).
fn dec_op(chk: &Checked, e: &Expr) -> Option<(&'static str, i64)> {
    match chk.callees[e.id].as_ref()? {
        Callee::DecMethod(i) => Some(match crate::check::DEC_METHODS[*i].name {
            "round" => ("round", 0),
            "round_even" => ("round", 1),
            "trunc" => ("round", 2),
            "floor" => ("round", 3),
            "ceil" => ("round", 4),
            "abs" => ("abs", 0),
            "places" => ("places", 0),
            _ => return None,
        }),
        Callee::IntMethod(i) if crate::check::INT_METHODS[*i].name == "to_decimal" => {
            Some(("to_decimal", 0))
        }
        _ => None,
    }
}

/// The message of a Decimal result that needs more than 38 digits.
const DEC_OVERFLOW: &str = "Decimal overflow: the result needs more than 38 digits";
/// 10^38 - 1, the largest Decimal coefficient, and twice it.
const DEC_MAX: &str = "99999999999999999999999999999999999999";
const DEC_MAX2: &str = "199999999999999999999999999999999999998";

fn float_op(chk: &Checked, e: &Expr) -> Option<(&'static str, bool)> {
    let m = match chk.callees[e.id] {
        Some(Callee::IntMethod(i)) => crate::check::INT_METHODS[i].name,
        Some(Callee::FloatMethod(i)) => crate::check::FLOAT_METHODS[i].name,
        _ => return None,
    };
    Some(match m {
        "to_float" => ("sitofp", false),
        "is_nan" => ("isnan", false),
        "abs" => ("fabs", true),
        "sqrt" => ("sqrt", true),
        "floor" => ("floor", true),
        "ceil" => ("ceil", true),
        "round" => ("round", true),
        "trunc" => ("trunc", true),
        "min" => ("minnum", true),
        "max" => ("maxnum", true),
        "multiply_add" => ("fma", true),
        _ => return None, // to_int (an optional: `to_int_of`), fixed (a String)
    })
}

/// The Float `x` of `x.to_int()`: an optional, which only `??` and `match`
/// take apart in compute functions.
fn to_int_of<'a>(chk: &Checked, e: &'a Expr) -> Option<&'a Expr> {
    match (&e.kind, &chk.callees[e.id]) {
        (ExprKind::Method { recv, .. }, Some(Callee::FloatMethod(i)))
            if crate::check::FLOAT_METHODS[*i].name == "to_int" =>
        {
            Some(recv)
        }
        _ => None,
    }
}

/// An innermost loop body (no loop inside it) that multiplies whole
/// numbers, other than by a power of two (a shift): see `for_loop`.
/// (Float multiplies vectorize well; only 64-bit Int multiplies don't.)
fn scalar_multiplies(chk: &Checked, body: &Block) -> bool {
    fn expr(chk: &Checked, e: &Expr, found: &std::cell::Cell<(bool, bool)>) {
        if let (ExprKind::Binary(BinOp::Mul, l, r), Type::Int) = (&e.kind, &chk.types[e.id]) {
            let shift = |x: &Expr| matches!(x.kind, ExprKind::Int(v) if v > 0 && (v as u64).is_power_of_two());
            if !shift(l) && !shift(r) {
                found.set((true, found.get().1));
            }
        }
        crate::ast::each_child(e, &mut |x| expr(chk, x, found), &mut |b| {
            block(chk, b, found)
        });
    }
    fn block(chk: &Checked, b: &Block, found: &std::cell::Cell<(bool, bool)>) {
        for s in b {
            if matches!(s.kind, StmtKind::While { .. } | StmtKind::For { .. }) {
                found.set((found.get().0, true));
            }
        }
        crate::codegen::for_each_expr(b, &mut |e| expr(chk, e, found));
    }
    // (multiplies, has a loop inside)
    let found = std::cell::Cell::new((false, false));
    block(chk, body, &found);
    let (mul, inner) = found.get();
    mul && !inner
}

/// Names a function binds exactly once, with `let` (not `var`) to a
/// whole-number literal: `let n = 600` makes `matmul(a, b, n)` a call with
/// a constant, as if it said `matmul(a, b, 600)`.
fn literal_lets(f: &Func) -> HashMap<String, i64> {
    // How often each name is bound (parameters, let, var, for, patterns),
    // and the literal of each `let name = literal`.
    type St = std::cell::RefCell<(HashMap<String, usize>, HashMap<String, i64>)>;
    fn bind(st: &St, n: &str) {
        *st.borrow_mut().0.entry(n.to_string()).or_insert(0) += 1;
    }
    fn expr(e: &Expr, st: &St) {
        if let ExprKind::Match { arms, .. } = &e.kind {
            for a in arms {
                for n in a.pat.binds() {
                    bind(st, n);
                }
            }
        }
        crate::ast::each_child(e, &mut |x| expr(x, st), &mut |b| block(b, st));
    }
    fn block(b: &Block, st: &St) {
        for s in b {
            match &s.kind {
                StmtKind::Let {
                    name,
                    mutable,
                    value,
                    ..
                } => {
                    bind(st, name);
                    let lit = match &value.kind {
                        ExprKind::Int(v) => Some(*v),
                        ExprKind::List(items) => Some(-1 - items.len() as i64),
                        ExprKind::Unary(UnOp::Neg, x) => match x.kind {
                            ExprKind::Int(v) => v.checked_neg(),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let (false, Some(v)) = (*mutable, lit) {
                        st.borrow_mut().1.insert(name.clone(), v);
                    }
                    expr(value, st);
                }
                StmtKind::Assign { target, value } => {
                    expr(target, st);
                    expr(value, st);
                }
                StmtKind::While { cond, body } => {
                    expr(cond, st);
                    block(body, st);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    bind(st, var);
                    match iter {
                        ForIter::Range(a, z) => {
                            expr(a, st);
                            expr(z, st);
                        }
                        ForIter::List(x) => expr(x, st),
                    }
                    block(body, st);
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => expr(e, st),
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    let st: St = std::cell::RefCell::new((HashMap::new(), HashMap::new()));
    for p in &f.params {
        bind(&st, &p.name);
    }
    block(&f.body, &st);
    let (counts, lits) = st.into_inner();
    lits.into_iter()
        .filter(|(n, _)| counts.get(n) == Some(&1))
        .collect()
}

/// Range analysis for `/` and `%`: for each variable of a function, the
/// most bits its whole-number value can need. 0 to 63 means it is never
/// negative (63: never negative, size unknown); 64 means it may be negative.
/// It is the union over everything assigned to the variable, so it holds
/// everywhere in the function. When both sides of `/` or `%` are never
/// negative, the division can be unsigned, and LLVM turns `% 65536` into a
/// mask: the fact newer LLVMs (Rust's) work out alone, which Apple's
/// doesn't. With checks on, overflow stops the program, so adding or
/// multiplying values that are never negative keeps them so; with
/// `--unchecked` the bit counts must prove that nothing can wrap.
fn value_bits(
    f: &Func,
    params: &HashMap<(String, usize), u32>,
    checked: bool,
) -> HashMap<String, u32> {
    enum Src {
        Expr(Expr),
        Range(Expr, Expr),
        Bits(u32),
        /// `v = v + step` in a `while` whose condition bounds `v` (see
        /// `loop_bounds`): `v` is below the bound when the step is added.
        Step {
            v: String,
            step: Expr,
            bound: Expr,
            square: bool,
        },
    }
    type Out = std::cell::RefCell<Vec<(String, Src)>>;
    fn walk_e(e: &Expr, out: &Out) {
        if let ExprKind::Match { arms, .. } = &e.kind {
            for a in arms {
                for n in a.pat.binds() {
                    out.borrow_mut().push((n.clone(), Src::Bits(64)));
                }
            }
        }
        crate::ast::each_child(e, &mut |x| walk_e(x, out), &mut |b| collect(b, out, &[]));
    }
    /// `bounds`: the variables the enclosing `while`'s condition bounds, if
    /// `b` is its body.
    fn collect(b: &Block, out: &Out, bounds: &[(String, Expr, bool)]) {
        for s in b {
            match &s.kind {
                StmtKind::Let { name, value, .. } => out
                    .borrow_mut()
                    .push((name.clone(), Src::Expr(value.clone()))),
                StmtKind::Assign { target, value } => {
                    if let ExprKind::Var(n) = &target.kind {
                        let src = match loop_step(n, value, b, bounds) {
                            Some((step, bound, square)) => Src::Step {
                                v: n.clone(),
                                step,
                                bound,
                                square,
                            },
                            None => Src::Expr(value.clone()),
                        };
                        out.borrow_mut().push((n.clone(), src));
                    }
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    let src = match iter {
                        ForIter::Range(a, z) => Src::Range(a.clone(), z.clone()),
                        ForIter::List(_) => Src::Bits(64),
                    };
                    out.borrow_mut().push((var.clone(), src));
                    collect(body, out, &[]);
                }
                StmtKind::While { cond, body } => collect(body, out, &loop_bounds(cond)),
                _ => {}
            }
        }
        // The expressions of these statements (blocks inside them included).
        let mut exprs: Vec<&Expr> = Vec::new();
        for s in b {
            match &s.kind {
                StmtKind::Let { value, .. } => exprs.push(value),
                StmtKind::Assign { target, value } => {
                    exprs.push(target);
                    exprs.push(value);
                }
                StmtKind::While { cond, .. } => exprs.push(cond),
                StmtKind::For { iter, .. } => match iter {
                    ForIter::Range(a, z) => {
                        exprs.push(a);
                        exprs.push(z);
                    }
                    ForIter::List(x) => exprs.push(x),
                },
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => exprs.push(e),
                _ => {}
            }
        }
        for e in exprs {
            walk_e(e, out);
        }
    }
    let out: Out = std::cell::RefCell::new(Vec::new());
    let sym = func_sym(f);
    for (i, p) in f.params.iter().enumerate() {
        let bits = params.get(&(sym.clone(), i)).copied().unwrap_or(64);
        out.borrow_mut().push((p.name.clone(), Src::Bits(bits)));
    }
    collect(&f.body, &out, &[]);
    let srcs = out.into_inner();
    let mut env: HashMap<String, u32> = srcs.iter().map(|(n, _)| (n.clone(), 0)).collect();
    // Bits only grow and stop at 64, so this ends.
    loop {
        let mut changed = false;
        for (n, s) in &srcs {
            let b = match s {
                Src::Bits(b) => *b,
                Src::Expr(e) => expr_bits(e, &env, checked),
                Src::Range(a, z) => {
                    let ba = expr_bits(a, &env, checked);
                    if ba < 64 {
                        ba.max(expr_bits(z, &env, checked).min(63))
                    } else {
                        64
                    }
                }
                Src::Step {
                    v,
                    step,
                    bound,
                    square,
                } => {
                    // `v` is never negative (its other values aren't, and
                    // the step isn't) and below the bound: `v < 2^b`, or
                    // `v < 2^ceil(b/2)` when `v * v` is. Adding the step
                    // takes one more bit than the larger of the two.
                    let (bv, bs, bb) = (
                        env[v],
                        expr_bits(step, &env, checked),
                        expr_bits(bound, &env, checked),
                    );
                    // (A square that wraps can be below any bound.)
                    if bv < 64 && bs < 64 && bb < 64 && (checked || !square) {
                        let below = if *square { bb.div_ceil(2) } else { bb };
                        below.max(bs) + 1
                    } else {
                        64
                    }
                }
            };
            let cur = env.get_mut(n).unwrap();
            if b > *cur {
                *cur = b;
                changed = true;
            }
        }
        if !changed {
            return env;
        }
    }
}

/// The variables a `while` condition bounds from above, with the bound and
/// whether it bounds the variable's square: `v < e`, `v <= e`, `e > v`,
/// `e >= v`, `v * v <= e` (and `<`), and any of these joined by `&&`.
fn loop_bounds(cond: &Expr) -> Vec<(String, Expr, bool)> {
    let mut out = Vec::new();
    let (l, r) = match &cond.kind {
        ExprKind::Binary(BinOp::And, l, r) => {
            out.extend(loop_bounds(l));
            out.extend(loop_bounds(r));
            return out;
        }
        ExprKind::Binary(BinOp::Lt | BinOp::Le, l, r) => (l, r),
        ExprKind::Binary(BinOp::Gt | BinOp::Ge, l, r) => (r, l),
        _ => return out,
    };
    match &l.kind {
        ExprKind::Var(v) => out.push((v.clone(), (**r).clone(), false)),
        ExprKind::Binary(BinOp::Mul, a, b) => {
            if let (ExprKind::Var(x), ExprKind::Var(y)) = (&a.kind, &b.kind) {
                if x == y {
                    out.push((x.clone(), (**r).clone(), true));
                }
            }
        }
        _ => {}
    }
    out
}

/// `v = v + step` (or `step + v`) as a statement of a `while` body whose
/// condition bounds `v`, when it is the body's only change to `v` and the
/// step and bound don't use `v`: `v` then still has the value the condition
/// tested. Gives the step, the bound and whether it bounds `v * v`.
fn loop_step(
    v: &str,
    value: &Expr,
    body: &Block,
    bounds: &[(String, Expr, bool)],
) -> Option<(Expr, Expr, bool)> {
    let (bound, square) = bounds
        .iter()
        .find(|(n, ..)| n == v)
        .map(|(_, e, sq)| (e, *sq))?;
    let ExprKind::Binary(BinOp::Add, l, r) = &value.kind else {
        return None;
    };
    let step = match (&l.kind, &r.kind) {
        (ExprKind::Var(n), _) if n == v => r,
        (_, ExprKind::Var(n)) if n == v => l,
        _ => return None,
    };
    if uses(step, v) || uses(bound, v) || changes(body, v) != 1 {
        return None;
    }
    Some(((**step).clone(), bound.clone(), square))
}

/// Whether an expression reads the variable `v` anywhere inside it.
fn uses(e: &Expr, v: &str) -> bool {
    let found = std::cell::Cell::new(matches!(&e.kind, ExprKind::Var(n) if n == v));
    crate::ast::each_child(e, &mut |x| found.set(found.get() | uses(x, v)), &mut |b| {
        crate::codegen::for_each_expr(b, &mut |x| found.set(found.get() | uses(x, v)))
    });
    found.get()
}

/// How many statements in a block, at any depth, assign or declare `v`.
pub(crate) fn changes(b: &Block, v: &str) -> usize {
    let mut n = 0;
    for s in b {
        n += match &s.kind {
            StmtKind::Let { name, .. } => (name == v) as usize,
            StmtKind::Assign { target, .. } => {
                matches!(&target.kind, ExprKind::Var(x) if x == v) as usize
            }
            StmtKind::For { var, body, .. } => (var == v) as usize + changes(body, v),
            StmtKind::While { body, .. } => changes(body, v),
            _ => 0,
        };
    }
    // Blocks inside the statements' expressions (`if`, `match`).
    fn in_expr(e: &Expr, v: &str, n: &std::cell::Cell<usize>) {
        if let ExprKind::Match { arms, .. } = &e.kind {
            for a in arms {
                if a.pat.binds().iter().any(|x| x == v) {
                    n.set(n.get() + 1);
                }
            }
        }
        crate::ast::each_child(e, &mut |x| in_expr(x, v, n), &mut |b| {
            n.set(n.get() + changes(b, v))
        });
    }
    let cell = std::cell::Cell::new(n);
    crate::codegen::for_each_expr(b, &mut |e| in_expr(e, v, &cell));
    cell.get()
}

/// The bits an expression's value can need (see `value_bits`).
fn expr_bits(e: &Expr, env: &HashMap<String, u32>, checked: bool) -> u32 {
    let fit = |b: u32| {
        if b <= 63 {
            b
        } else if checked {
            63
        } else {
            64
        }
    };
    match &e.kind {
        ExprKind::Int(v) => {
            if *v < 0 {
                64
            } else {
                64 - v.leading_zeros()
            }
        }
        ExprKind::Var(n) => env.get(n).copied().unwrap_or(64),
        ExprKind::Binary(op, l, r) => {
            let (a, b) = (expr_bits(l, env, checked), expr_bits(r, env, checked));
            // `x & mask`: never negative and never above the mask, whatever x
            // is (so `counts[kmer & 0xFFFF]` needs a smaller range check).
            if *op == BinOp::BitAnd && (a < 64 || b < 64) {
                return a.min(b);
            }
            // Shifts don't check overflow: only a known-small result fits.
            if let (BinOp::Shl | BinOp::Shr, ExprKind::Int(c)) = (op, &r.kind) {
                let c = *c as u32;
                return match op {
                    _ if a >= 64 => 64,
                    BinOp::Shr => a.saturating_sub(c),
                    _ if a + c <= 63 => a + c,
                    _ => 64,
                };
            }
            if a >= 64 {
                return 64;
            }
            // A remainder takes the dividend's sign and is smaller than both
            // sides: below c for a literal c, so `% 2147483648` fits 31 bits.
            if *op == BinOp::Rem {
                return match r.kind {
                    ExprKind::Int(c) if c > 0 => a.min(64 - (c - 1).leading_zeros()),
                    _ if b < 64 => a.min(b),
                    _ => a,
                };
            }
            if b >= 64 {
                return 64;
            }
            match op {
                BinOp::Add => fit(a.max(b) + 1),
                BinOp::Mul => fit(a + b),
                BinOp::Div => a,
                // Neither side has bits above its own: nor does the result.
                BinOp::BitOr | BinOp::BitXor => a.max(b),
                _ => 64,
            }
        }
        _ => 64,
    }
}

/// LLVM IR for the compute functions of `prog`: one file, or several for a
/// large program (see `pieces`).
pub fn generate(
    prog: &Program,
    chk: &Checked,
    sm: &SourceMap,
    set: &HashSet<String>,
    outl: &crate::outline::Outlines,
    tables: Option<&HashMap<String, crate::tables::Table>>,
    opt: &Options,
) -> Vec<String> {
    let rec = recursive(prog, chk, set);
    let consts = constant_params(prog, chk, false);
    let pbits = param_bits(prog, chk, opt);
    let list_lens = constant_params(prog, chk, true);
    // Taken from the whole functions, so it covers their outlined loops
    // too (an outlined loop's expressions keep their ids).
    let tally: HashSet<usize> = prog.funcs.iter().flat_map(|f| tally_ids(f, chk)).collect();
    let mut sigs: HashMap<String, Option<K>> = HashMap::new();
    for f in &prog.funcs {
        if let Some((_, r)) = signature(f) {
            sigs.insert(func_sym(f), r);
        }
    }
    let whole = prog.funcs.iter().filter(|f| set.contains(&func_sym(f)));
    let all: Vec<&Func> = whole.chain(outl.funcs.iter()).collect();
    let make = |f: &Func, globals: &mut Globals| -> String {
        // An outlined loop takes its variables through an environment.
        let env = outl
            .env_of(&func_sym(f))
            .map(|o| o.caps.iter().map(|c| c.written).collect());
        let std = opt.std_modules.contains(&f.module.as_str());
        // `@unchecked(overflow)` / `@unchecked(bounds)` turn off one kind
        // of check in this function only.
        let checks = opt.checks(f);
        let bounds = f.keeps_check("bounds", opt.unchecked, std);
        let mut g = Fg {
            chk,
            sm,
            sigs: &sigs,
            globals,
            checks,
            bounds,
            preempt: opt.preempt,
            c_overflow: opt.c_overflow,
            body: String::new(),
            allocas: String::new(),
            traps: String::new(),
            n: 0,
            terminated: false,
            scopes: Vec::new(),
            loops: Vec::new(),
            ret: None,
            mark: None,
            shadows: HashMap::new(),
            safe: HashSet::new(),
            fits: HashSet::new(),
            record_facts: None,
            tally: &tally,
            loaded: HashMap::new(),
            alias: Vec::new(),
            alias_domain: None,
            short_loop: false,
            str_lens: HashMap::new(),
            dups: 0,
            consts: &consts,
            pbits: &pbits,
            list_lens: &list_lens,
            tables,
            bits: HashMap::new(),
            proofs: true,
            env,
        };
        g.func(f, rec.contains(&func_sym(f)))
    };
    let new = || Globals {
        kept: opt.kept.clone(),
        ..Globals::default()
    };
    let mut globals = new();
    let texts: Vec<String> = all.iter().map(|f| make(f, &mut globals)).collect();
    let text = inline_small(&texts.concat());
    let parts = if opt.one_piece {
        Vec::new()
    } else {
        pieces(&all, &texts)
    };
    if parts.len() < 2 {
        return vec![module(&globals, &text)];
    }

    // Each piece is made again, with the texts and marks that are its own: so
    // it's the same as long as its functions are, whatever else the program has.
    let known: HashMap<&str, usize> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| (defined(t), i))
        .collect();
    let heads: Vec<&str> = text.lines().filter(|l| l.starts_with("define ")).collect();
    let inlined = |i: usize| heads[i].ends_with(" #1 {");
    parts
        .iter()
        .map(|own| {
            let mut globals = new();
            let mut body = String::new();
            let mut here: HashSet<usize> = own.iter().copied().collect();
            let mut todo: Vec<(usize, bool)> = own.iter().rev().map(|i| (*i, true)).collect();
            let mut others = std::collections::BTreeSet::new();
            while let Some((i, mine)) = todo.pop() {
                let made = make(all[i], &mut globals);
                let (_, rest) = made.split_once('\n').unwrap_or_default();
                // A helper of another piece that is inlined here: LLVM gets its
                // code to do so, and leaves the function itself to that piece.
                let head = if mine {
                    heads[i].to_string()
                } else {
                    heads[i].replacen("define ", "define available_externally ", 1)
                };
                let _ = write!(body, "{head}\n{rest}");
                for name in called(rest) {
                    let Some(&k) = known.get(name) else { continue };
                    if here.contains(&k) {
                        continue;
                    }
                    if inlined(k) {
                        here.insert(k);
                        todo.push((k, false));
                    } else {
                        others.insert(k);
                    }
                }
            }
            for k in others {
                body.push_str(&declared(heads[k]));
            }
            module(&globals, &body)
        })
        .collect()
}

/// A program with fewer lines of LLVM code than this is compiled in one
/// piece: that takes a second or two, and LLVM sees all of it at once.
const ONE_PIECE: usize = 20_000;

/// The least that is worth a piece of its own, and the most that one has
/// (functions aren't cut). LLVM takes a second for 10,000 to 15,000 lines.
const LEAST: usize = 2_000;
const MOST: usize = 12_000;

/// Which functions are compiled together, by their numbers. Each package is
/// apart, in several pieces when it's large: what isn't changed isn't
/// compiled again (src/units.rs). The program and small packages are one.
fn pieces(all: &[&Func], texts: &[String]) -> Vec<Vec<usize>> {
    let lines: Vec<usize> = texts.iter().map(|t| t.lines().count()).collect();
    if lines.iter().sum::<usize>() < ONE_PIECE {
        return Vec::new();
    }
    let mut packages: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, f) in all.iter().enumerate() {
        let name = f.module.split('$').next().unwrap_or("");
        match packages.iter_mut().find(|p| p.0 == name) {
            Some(p) => p.1.push(i),
            None => packages.push((name, vec![i])),
        }
    }
    let size = |of: &[usize]| of.iter().map(|i| lines[*i]).sum::<usize>();
    let (large, small): (Vec<_>, Vec<_>) = packages
        .into_iter()
        .map(|p| p.1)
        .partition(|p| size(p) >= LEAST);
    let mut out = Vec::new();
    for group in large.into_iter().chain([small.concat()]) {
        let mut piece = Vec::new();
        for i in group {
            if !piece.is_empty() && size(&piece) + lines[i] > MOST {
                out.push(std::mem::take(&mut piece));
            }
            piece.push(i);
        }
        if !piece.is_empty() {
            out.push(piece);
        }
    }
    out
}

/// The name of the function that `text` defines.
fn defined(text: &str) -> &str {
    called(text).next().unwrap_or("")
}

/// The compute functions named in `text`.
fn called(text: &str) -> impl Iterator<Item = &str> {
    text.split("@bxl_").skip(1).scan(text, |text, rest| {
        let n = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && !"_$.".contains(c))
            .unwrap_or(rest.len());
        let at = rest.as_ptr() as usize - text.as_ptr() as usize;
        Some(&text[at - "bxl_".len()..at + n])
    })
}

/// `define i64 @f(i64 %p0, ptr %p1) #0 {` as what another piece says of it.
fn declared(head: &str) -> String {
    let (what, _) = head.rsplit_once(" #").unwrap_or((head, ""));
    let mut out = String::from("declare ");
    let mut name = false;
    for c in what.trim_start_matches("define ").chars() {
        match c {
            '%' => {
                name = true;
                out.pop();
            }
            ',' | ')' => {
                name = false;
                out.push(c);
            }
            _ if name => {}
            _ => out.push(c),
        }
    }
    out + " nounwind\n"
}

/// The attributes of a function's version for processors with FMA: those of
/// `#0` to `#3`, as `#10` to `#13`.
const FUSED: &str = "attributes #10 = { nounwind \"frame-pointer\"=\"non-leaf\" #WITH }\n\
     attributes #11 = { nounwind alwaysinline \"frame-pointer\"=\"non-leaf\" #WITH }\n\
     attributes #12 = { nounwind noinline \"frame-pointer\"=\"non-leaf\" #WITH }\n\
     attributes #13 = { nounwind cold noinline \"frame-pointer\"=\"non-leaf\" #WITH }\n";

/// For Intel and AMD: a function with a `multiply_add` twice, and one with its
/// name that chooses. Not every such processor has the instruction (FMA, since
/// 2013), and without it each one is a call that takes a hundred times longer.
///
/// `@f.fused` may use it, and `@f.steps` calls C's `fma`: both round once, so
/// they give the same. A function that gets one of these inlined is there twice
/// too, for its loops.
fn two_ways(funcs: &str) -> String {
    struct F<'a> {
        name: &'a str,
        head: &'a str,
        rest: &'a str,
    }
    let mut all: Vec<F> = Vec::new();
    let mut before = "";
    let mut left = funcs;
    while let Some(at) = left.find("define ") {
        if all.is_empty() {
            before = &left[..at];
        }
        let text = &left[at..];
        let end = text.find("\n}\n").map_or(text.len(), |i| i + 3);
        let (head, rest) = text[..end].split_once('\n').unwrap_or((text, ""));
        let name = head.split('@').nth(1).and_then(|n| n.split('(').next());
        all.push(F {
            name: name.unwrap_or_default(),
            head,
            rest,
        });
        left = &text[end..];
    }
    let mut twice: HashSet<&str> = all
        .iter()
        .filter(|f| f.rest.contains("@llvm.fma.f64("))
        .map(|f| f.name)
        .collect();
    if twice.is_empty() {
        return funcs.to_string();
    }
    let inlined: HashSet<&str> = all
        .iter()
        .filter(|f| f.head.ends_with(" #1 {"))
        .map(|f| f.name)
        .collect();
    loop {
        let more: Vec<&str> = all
            .iter()
            .filter(|f| !twice.contains(f.name))
            .filter(|f| called(f.rest).any(|n| twice.contains(n) && inlined.contains(n)))
            .map(|f| f.name)
            .collect();
        if more.is_empty() {
            break;
        }
        twice.extend(more);
    }

    let mut out = String::from(before);
    for f in &all {
        if !twice.contains(f.name) {
            let _ = write!(out, "{}\n{}\n", f.head, f.rest);
            continue;
        }
        let (what, attrs) = f.head.rsplit_once(" #").expect("attributes");
        let attrs = attrs.trim_end_matches(" {");
        let plain = what.replacen("available_externally ", "", 1);
        for (end, group) in [
            (".fused", format!("1{attrs}")),
            (".steps", attrs.to_string()),
        ] {
            let own = plain.replacen("define ", "define internal ", 1).replacen(
                f.name,
                &format!("{}{end}", f.name),
                1,
            );
            let _ = writeln!(out, "{own} #{group} {{");
            // Those it calls are chosen already.
            let mut from = 0;
            for name in called(f.rest) {
                if !twice.contains(name) {
                    continue;
                }
                let to = name.as_ptr() as usize - f.rest.as_ptr() as usize + name.len();
                out.push_str(&f.rest[from..to]);
                out.push_str(end);
                from = to;
            }
            let _ = writeln!(out, "{}", &f.rest[from..]);
        }
        // `define double @f(double %p0, ptr noalias %p1)`: it passes them on.
        let (ret, args) = plain
            .trim_start_matches("define ")
            .split_once(&format!(" @{}(", f.name))
            .expect("a function");
        let given = args.trim_end_matches(')');
        let choose = |end: &str, t: &str| {
            format!(
                "  {t} = tail call {ret} @{}{end}({given})\n  ret {ret} {t}\n",
                f.name
            )
        };
        let _ = write!(
            out,
            "{what} #{} {{\nentry:\n  %has = load i8, ptr @bx_has_fma, !invariant.load !{{}}\n  \
             %yes = icmp ne i8 %has, 0\n  br i1 %yes, label %fused, label %steps\nfused:\n{}steps:\n{}}}\n\n",
            if attrs == "1" { "1" } else { "0" },
            choose(".fused", "%a"),
            choose(".steps", "%b"),
        );
    }
    out.push_str(left);
    out
}

/// For ARM: the sign of a Float changed in a way that LLVM can't join with a
/// `multiply_add` before it. It makes one `fnmadd` of `-(x * y + z)`, and that
/// counts `(-x * y) - z`: 0.0 where the sum is 0, and not -0.0 (then 1 divided
/// by it is the wrong infinity). A bit that LLVM doesn't know keeps the two
/// apart, and a loop may still do several items at once.
fn signs_kept(funcs: &str) -> String {
    // (`x * -1.0` and `x / -1.0` too: LLVM makes an `fneg` of them by itself.)
    fn changed(line: &str) -> Option<(&str, &str)> {
        let (t, what) = line.trim().split_once(" = ")?;
        if let Some(x) = what.strip_prefix("fneg double ") {
            return Some((t, x));
        }
        let (times, both) = match what.strip_prefix("fmul double ") {
            Some(both) => (true, both),
            None => (false, what.strip_prefix("fdiv double ")?),
        };
        let less = |x: &str| x.parse::<f64>() == Ok(-1.0) || x == "0xBFF0000000000000";
        match both.split_once(", ")? {
            (x, y) if less(y) => Some((t, x)),
            (y, x) if times && less(y) => Some((t, x)),
            _ => None,
        }
    }
    if !funcs.contains("@llvm.fma.f64(") || !funcs.lines().any(|l| changed(l).is_some()) {
        return funcs.to_string();
    }
    let mut out = String::from("@bx_sign_bit = external global i64\n\n");
    for line in funcs.split_inclusive('\n') {
        let Some((t, x)) = changed(line) else {
            out.push_str(line);
            continue;
        };
        let _ = write!(
            out,
            "  {t}.n = bitcast double {x} to i64\n  \
             {t}.s = load i64, ptr @bx_sign_bit, !invariant.load !{{}}\n  \
             {t}.x = xor i64 {t}.n, {t}.s\n  \
             {t} = bitcast i64 {t}.x to double\n"
        );
    }
    out
}

/// A whole file of LLVM code around these functions.
fn module(globals: &Globals, funcs: &str) -> String {
    let mut out = String::new();
    out.push_str("; Generated by the BinX compiler: compute-only functions, for LLVM.\n\n");
    out.push_str(&globals.text);
    // Decimal: 10^k, and the largest coefficient that can take k more
    // decimal places and still have at most 38 digits (runtime/decimal.c).
    let pow10: Vec<u128> = (0..39).map(|k| 10u128.pow(k)).collect();
    let fits: Vec<String> = pow10
        .iter()
        .map(|p| format!("i128 {}", (pow10[38] - 1) / p))
        .collect();
    let _ = writeln!(
        out,
        "@bx_pow10 = internal unnamed_addr constant [39 x i128] [{}], align 16\n\
         @bx_dec_fits = internal unnamed_addr constant [39 x i128] [{}], align 16\n",
        pow10
            .iter()
            .map(|p| format!("i128 {p}"))
            .collect::<Vec<_>>()
            .join(", "),
        fits.join(", ")
    );
    out.push_str(
        "declare void @bx_compute_slow() #4\n\
         declare i64 @bx_dec_pack(i128, i64) nounwind\n\
         declare i128 @bx_dec_coef_of(i64) nounwind readonly\n\
         declare i64 @bx_dec_scale_of(i64) nounwind readonly\n\
         declare i64 @bx_dec_sum_v(i128, i64, i128, i64, i64, ptr) nounwind\n\
         declare i64 @bx_dec_mul_v(i128, i64, i128, i64, ptr) nounwind\n\
         declare i64 @bx_dec_div_v(i128, i64, i128, i64, ptr) nounwind\n\
         declare i64 @bx_dec_cmp_v(i128, i64, i128, i64) nounwind readnone\n\
         declare i64 @bx_dec_round_v(i128, i64, i64, i64, ptr) nounwind\n\
         declare i128 @llvm.abs.i128(i128, i1)\n\
         declare i64 @llvm.smax.i64(i64, i64)\n\
         declare i64 @llvm.smin.i64(i64, i64)\n\
         declare void @bx_compute_panic(ptr, ptr) noreturn cold nounwind\n\
         declare void @bx_compute_panic_bounds(ptr, i64, i64) noreturn cold nounwind\n\
         declare void @bx_compute_panic_not_a_byte(ptr, i64) noreturn cold nounwind\n\
         declare void @bx_compute_panic_byte_bounds(ptr, i64, i64) noreturn cold nounwind\n\
         declare void @llvm.assume(i1)\n\
         declare void @bx_compute_panic_read_bounds(ptr, i64, i64, i64) noreturn cold nounwind\n\
         declare i16 @llvm.bswap.i16(i16)\n\
         declare i32 @llvm.bswap.i32(i32)\n\
         declare i64 @llvm.bswap.i64(i64)\n\
         declare i64 @llvm.ctlz.i64(i64, i1)\n\
         declare i64 @llvm.cttz.i64(i64, i1)\n\
         declare i64 @llvm.ctpop.i64(i64)\n\
         declare i64 @llvm.fshl.i64(i64, i64, i64)\n\
         declare i32 @llvm.fshl.i32(i32, i32, i32)\n\
         declare i64 @bx_cref_mark() nounwind\n\
         declare ptr @bx_cref_list(i64, i64) nounwind\n\
         declare ptr @bx_cref_filled(i64, i64, i64) nounwind\n\
         declare void @bx_cref_keep(ptr) nounwind\n\
         declare void @bx_cref_drop(i64, ptr) nounwind\n\
         declare i64 @bx_list_push(ptr, i64, i64) nounwind\n\
         declare void @bx_list_reserve(ptr, i64, i64) nounwind\n\
         declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)\n\
         declare { i64, i1 } @llvm.ssub.with.overflow.i64(i64, i64)\n\
         declare { i64, i1 } @llvm.smul.with.overflow.i64(i64, i64)\n\
         declare i64 @llvm.umin.i64(i64, i64)\n\
         declare double @llvm.fabs.f64(double)\n\
         declare double @llvm.sqrt.f64(double)\n\
         declare double @llvm.floor.f64(double)\n\
         declare double @llvm.ceil.f64(double)\n\
         declare double @llvm.round.f64(double)\n\
         declare double @llvm.trunc.f64(double)\n\
         declare double @llvm.minnum.f64(double, double)\n\
         declare double @llvm.maxnum.f64(double, double)\n\
         declare double @llvm.fma.f64(double, double, double)\n\
         declare double @sin(double) nounwind\n\
         declare double @cos(double) nounwind\n\
         declare double @tan(double) nounwind\n\
         declare double @asin(double) nounwind\n\
         declare double @acos(double) nounwind\n\
         declare double @atan(double) nounwind\n\
         declare double @atan2(double, double) nounwind\n\
         declare double @exp(double) nounwind\n\
         declare double @log(double) nounwind\n\
         declare double @log10(double) nounwind\n\
         declare double @log2(double) nounwind\n\
         declare double @pow(double, double) nounwind nobuiltin\n\n",
    );
    if crate::target::x86_64() {
        out.push_str("@bx_has_fma = external global i8\n\n");
        out.push_str(&two_ways(funcs));
    } else {
        out.push_str(&signs_kept(funcs));
    }
    // On ARM x27/x28 reserved (see the top of this file); frame records kept, so
    // a panic can walk back into the process's stack. TBAA: a list's
    // header (length, capacity, items pointer) never aliases its items, so
    // LLVM may keep the length and items pointer in registers in a loop
    // that writes items.
    out.push_str(
        &"attributes #0 = { nounwind \"frame-pointer\"=\"non-leaf\" #FEATURES }\n\
         attributes #1 = { nounwind alwaysinline \"frame-pointer\"=\"non-leaf\" #FEATURES }\n\
         attributes #2 = { nounwind noinline \"frame-pointer\"=\"non-leaf\" #FEATURES }\n\
         attributes #3 = { nounwind cold noinline \"frame-pointer\"=\"non-leaf\" #FEATURES }\n\
         attributes #4 = { nounwind memory(inaccessiblemem: readwrite) }\n\
         #FUSED\
         !0 = !{!\"branch_weights\", i32 1, i32 1048576}\n\
         !1 = !{!\"binx\"}\n\
         !2 = !{!\"list header\", !1, i64 0}\n\
         !3 = !{!2, !2, i64 0}\n\
         !4 = !{!\"Int item\", !1, i64 0}\n\
         !5 = !{!4, !4, i64 0}\n\
         !6 = !{!\"Bool item\", !1, i64 0}\n\
         !7 = !{!6, !6, i64 0}\n\
         !8 = !{!\"llvm.loop.vectorize.width\", i32 1}\n\
         !9 = !{!\"llvm.loop.interleave.count\", i32 4}\n\
         !10 = !{!\"Float item\", !1, i64 0}\n\
         !11 = !{!10, !10, i64 0}\n\
         !12 = !{!\"llvm.loop.unroll.enable\"}\n\
         !13 = !{!\"String byte\", !1, i64 0}\n\
         !14 = !{!13, !13, i64 0}\n\
         !15 = !{!\"llvm.loop.unroll.count\", i32 8}\n\
         !16 = !{!\"llvm.loop.unroll.runtime.disable\"}\n"
            .replace(
                "#FEATURES",
                // ARM: x27 (sp during C calls) and x28 (the worker) stay ours.
                if crate::target::x86_64() {
                    ""
                } else {
                    "\"target-features\"=\"+reserve-x27,+reserve-x28\""
                },
            )
            .replace(
                "#FUSED",
                &if crate::target::x86_64() {
                    FUSED.replace("#WITH", "\"target-features\"=\"+avx,+avx2,+fma\"")
                } else {
                    String::new()
                },
            ),
    );
    out.push_str(&globals.meta);
    out
}

#[derive(Default)]
struct Globals {
    text: String,
    strings: HashMap<String, String>,
    /// The long texts that the rest of the program holds (`tables::label`).
    kept: HashSet<String>,
    /// Per-loop metadata (see `Fg::for_loop`), numbered from 100.
    meta: String,
    next_meta: usize,
}

impl Globals {
    /// A constant C string; returns its global name.
    fn cstr(&mut self, s: &str) -> String {
        if let Some(n) = self.strings.get(s) {
            return n.clone();
        }
        let name = format!("@.s{}", self.strings.len());
        let mut esc = String::new();
        for b in s.bytes() {
            if b.is_ascii_graphic() && b != b'"' && b != b'\\' || b == b' ' {
                esc.push(b as char);
            } else {
                let _ = write!(esc, "\\{b:02X}");
            }
        }
        let _ = writeln!(
            self.text,
            "{name} = private unnamed_addr constant [{} x i8] c\"{esc}\\00\"",
            s.len() + 1
        );
        self.strings.insert(s.to_string(), name.clone());
        name
    }

    /// A constant table, laid out as the runtime does (BxList and BxStr in
    /// runtime/bx.h) and never counted; returns its global name.
    fn table(&mut self, name: &str, t: &crate::tables::Table) -> String {
        use crate::tables::Table;
        if let Some(n) = self.strings.get(name) {
            return n.clone();
        }
        // A long text that BinX's own code holds: what's in it helps here, and
        // it isn't written into the program again.
        let kept = match t {
            Table::Text(s) => crate::tables::label(s).filter(|n| self.kept.contains(n)),
            _ => None,
        };
        let (global, how) = match kept {
            Some(n) => (format!("@{n}"), "available_externally hidden constant"),
            None => {
                let own = format!("@.{}", name.trim_start_matches('$'));
                (own, "private unnamed_addr constant")
            }
        };
        let bytes = |b: &[u8]| -> String { b.iter().map(|b| format!("\\{b:02X}")).collect() };
        let (n, items) = match t {
            Table::Text(s) => {
                let _ = writeln!(
                    self.text,
                    "{global} = {how} {{ i64, ptr, i64, [{} x i8] }} \
                     {{ i64 -1, ptr null, i64 {}, [{0} x i8] c\"{}\\00\" }}, align 8",
                    s.len() + 1,
                    s.len(),
                    bytes(s.as_bytes())
                );
                self.strings.insert(name.to_string(), global.clone());
                return global;
            }
            Table::Ints(w) | Table::Floats(w) => {
                let w: Vec<String> = w.iter().map(|n| format!("i64 {n}")).collect();
                (w.len(), format!("[{} x i64] [{}]", w.len(), w.join(", ")))
            }
            Table::Bools(b) | Table::Bytes(b) => {
                (b.len(), format!("[{} x i8] c\"{}\"", b.len(), bytes(b)))
            }
        };
        let _ = writeln!(
            self.text,
            "{global}.items = private unnamed_addr constant {items}, align 8\n\
             {global} = private unnamed_addr constant {{ i64, ptr, i64, i64, ptr }} \
             {{ i64 -1, ptr null, i64 {n}, i64 {n}, ptr {global}.items }}, align 8"
        );
        self.strings.insert(name.to_string(), global.clone());
        global
    }
}

/// A value in the generated code: its LLVM operand and what it holds.
#[derive(Clone)]
struct V(String, Option<K>);

impl V {
    fn none() -> V {
        V(String::new(), None)
    }
}

struct Fg<'a> {
    chk: &'a Checked,
    /// Parameters with the same literal at every call (see `constant_params`).
    consts: &'a HashMap<(String, usize), i64>,
    /// The bits each whole-number parameter can need (`param_bits`).
    pbits: &'a HashMap<(String, usize), u32>,
    /// List parameters that get a list of the same length at every call
    /// (a list literal, or a `let` bound to one): a parameter can't be
    /// changed, so its length is known throughout the function.
    list_lens: &'a HashMap<(String, usize), i64>,
    /// The program's constant tables, by name (tables.rs).
    tables: Option<&'a HashMap<String, crate::tables::Table>>,
    /// The current function's variables: bits their values can need (see `value_bits`).
    bits: HashMap<String, u32>,
    /// Whether `bits` may count on nothing overflowing (not in an
    /// `@unchecked(overflow)` function).
    proofs: bool,
    sm: &'a SourceMap,
    sigs: &'a HashMap<String, Option<K>>,
    globals: &'a mut Globals,
    /// Index and byte-position checks (`@unchecked(bounds)` turns them off).
    bounds: bool,
    checks: bool,
    preempt: bool,
    c_overflow: bool,
    body: String,
    allocas: String,
    traps: String,
    n: usize,
    /// The current block already ends in a branch or return.
    terminated: bool,
    /// name -> (alloca, kind)
    scopes: Vec<HashMap<String, (String, K)>>,
    /// (continue target, break target)
    loops: Vec<(String, String)>,
    ret: Option<K>,
    /// The process's list registry depth on entry, if the function owns lists.
    mark: Option<String>,
    /// For each list variable (by its alloca): copies of its header (length,
    /// capacity, items pointer) in allocas that LLVM keeps in registers. Only
    /// this function's own pushes change a list's header while it runs (list
    /// parameters are read-only, and a list it owns is never shared), so the
    /// copies stay right; a push updates them.
    shadows: HashMap<String, [String; 3]>,
    /// Index expressions (by id) proven in bounds for the loop being
    /// emitted: no bounds check, and no overflow check on their `+`. See
    /// `range_loop`.
    safe: HashSet<usize>,
    /// Additions that can't overflow in the loop being emitted.
    fits: HashSet<usize>,
    /// Set by `while_stmt` for the next `while_loop`: (at, buffer, size).
    record_facts: Option<(String, String, String)>,
    /// The `+ 1` of tally lists' `xs[i] += 1`: no overflow check. See
    /// `tally_ids`.
    tally: &'a HashSet<usize>,
    /// Loaded list pointers (SSA names) -> the variable they came from.
    loaded: HashMap<String, String>,
    /// Alias scopes, one per list variable (by its alloca): (alloca, scope
    /// metadata number, the `!{scope}` list for its reads). See `alias_md`.
    alias: Vec<(String, usize, usize)>,
    /// This function's alias domain, once it has a scope.
    alias_domain: Option<usize>,
    /// For each String variable (by its alloca): an alloca with its length,
    /// read once (a String never changes).
    str_lens: HashMap<String, String>,
    /// An outlined loop's function (src/outline.rs): for each parameter,
    /// whether to store it back into the environment at the end.
    env: Option<Vec<bool>>,
    /// The loop being emitted is the copy for at most SHORT turns.
    short_loop: bool,
    /// How many loops around the one being emitted were emitted twice.
    dups: usize,
}

impl Fg<'_> {
    /// No overflow check on this `+ - *`, and as an index no bounds check:
    /// proven for the loop being emitted, or by construction (records.rs).
    fn is_safe(&self, id: &usize) -> bool {
        self.safe.contains(id) || self.chk.proven.contains(id)
    }

    /// No overflow check on this `+ - *`. As an index it's checked all the same: `at + 1`
    /// can't overflow in a loop over the records of `b`, and says nothing of another list.
    fn fits(&self, id: &usize) -> bool {
        self.fits.contains(id) || self.is_safe(id)
    }

    fn tmp(&mut self) -> String {
        self.n += 1;
        format!("%t{}", self.n)
    }

    fn label(&mut self, what: &str) -> String {
        self.n += 1;
        format!("{what}{}", self.n)
    }

    fn ins(&mut self, s: impl AsRef<str>) {
        if self.terminated {
            // Code after a return/break: unreachable, but must be in a block.
            let l = self.label("dead");
            self.start(&l);
        }
        let _ = writeln!(self.body, "  {}", s.as_ref());
    }

    fn term(&mut self, s: impl AsRef<str>) {
        self.ins(s);
        self.terminated = true;
    }

    fn br(&mut self, l: &str) {
        if !self.terminated {
            self.term(format!("br label %{l}"));
        }
    }

    fn start(&mut self, l: &str) {
        if !self.terminated {
            let _ = writeln!(self.body, "  br label %{l}");
        }
        let _ = writeln!(self.body, "{l}:");
        self.terminated = false;
    }

    fn alloca(&mut self, k: K) -> String {
        let a = self.tmp();
        let _ = writeln!(self.allocas, "  {a} = alloca {}", k.slot());
        a
    }

    fn kind(&self, e: &Expr) -> Option<K> {
        K::of_type(&self.chk.types[e.id])
    }

    fn lookup(&self, name: &str) -> (String, K) {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .cloned()
            .expect("checked variable")
    }

    fn load_var(&mut self, name: &str) -> V {
        let (a, k) = self.lookup(name);
        let t = self.tmp();
        self.ins(format!("{t} = load {}, ptr {a}", k.slot()));
        if self.shadows.contains_key(&a) {
            self.loaded.insert(t.clone(), a);
        }
        V(t, Some(k))
    }

    /// Starts keeping header copies for list variable `var` (an alloca)
    /// holding list `ptr`.
    fn shadow_init(&mut self, var: &str, ptr: &str) {
        let sh = [
            self.alloca(K::Int),
            self.alloca(K::Int),
            self.alloca(K::List(Item::Int)),
        ];
        self.shadows.insert(var.to_string(), sh);
        self.shadow_reload(var, ptr);
    }

    /// Copies list `ptr`'s header into the copies of variable `var`.
    fn shadow_reload(&mut self, var: &str, ptr: &str) {
        let sh = self.shadows[var].clone();
        let l = V(ptr.to_string(), None);
        for (slot, (off, ty)) in sh.iter().zip([(16, "i64"), (24, "i64"), (32, "ptr")]) {
            let v = self.raw_header(&l, off, ty);
            self.ins(format!("store {ty} {v}, ptr {slot}"));
        }
    }

    fn store_var(&mut self, a: &str, k: K, v: &V) {
        if !self.terminated {
            self.ins(format!("store {} {}, ptr {a}", k.slot(), v.0));
        }
    }

    /// A panic block for `msg` at source offset `at`; returns its label.
    fn trap(&mut self, msg: &str, at: usize) -> String {
        let l = self.label("trap");
        let m = self.globals.cstr(msg);
        let loc = self.globals.cstr(&self.sm.runtime_loc(at, msg));
        let _ = writeln!(
            self.traps,
            "{l}:\n  call void @bx_compute_panic(ptr {m}, ptr {loc})\n  unreachable"
        );
        l
    }

    /// Branches to a panic if `cond` (i1) holds.
    fn check(&mut self, cond: &str, msg: &str, at: usize) {
        let t = self.trap(msg, at);
        let ok = self.label("ok");
        self.term(format!("br i1 {cond}, label %{t}, label %{ok}, !prof !0"));
        self.start(&ok);
    }

    /// Yields if the time slice is over; on function entry it also catches
    /// stack overflow (the limit check is the same one).
    fn yield_check(&mut self) {
        let f = self.tmp();
        self.ins(format!(
            "{f} = call i64 asm sideeffect \"{}\", \"=r,~{{cc}}\"() #4",
            if crate::target::x86_64() {
                // The worker from the thread (x86 has no register to spare
                // for it); sbb gives -1 when sp is below its limit.
                "movq %fs:bx_tls_worker@tpoff, $0\\0A\\09cmpq ($0), %rsp\\0A\\09sbbq $0, $0"
            } else {
                "ldr $0, [x28]\\0A\\09cmp sp, $0\\0A\\09cset $0, lo"
            }
        ));
        let c = self.tmp();
        self.ins(format!("{c} = icmp ne i64 {f}, 0"));
        let slow = self.label("slow");
        let go = self.label("go");
        self.term(format!("br i1 {c}, label %{slow}, label %{go}, !prof !0"));
        self.start(&slow);
        // Pausing for other processes can't change this function's data:
        // processes share nothing, so no other one writes it meanwhile
        // (`#4`: only the scheduler's own memory). LLVM can then keep
        // values loaded before the check, like a Bytes' length, across it.
        self.ins("call void @bx_compute_slow() #4");
        self.start(&go);
    }

    fn func(&mut self, f: &Func, recursive: bool) -> String {
        let (params, ret) = signature(f).expect("compute function");
        self.ret = ret;
        // Without the checks a number may wrap around (a hash), and the docs
        // promise that it does: so there only what can't wrap is known to
        // be small.
        self.proofs = self.checks;
        self.bits = value_bits(f, self.pbits, self.proofs);
        self.scopes.push(HashMap::new());
        let sig: Vec<String> = if self.env.is_some() {
            vec!["ptr %env".to_string()]
        } else {
            params
                .iter()
                .enumerate()
                .map(|(i, k)| format!("{} %p{i}", k.abi()))
                .collect()
        };
        // The environment: one 16-byte cell per parameter, the first
        // parameter's last (src/codegen.rs pushes them in order).
        let n = params.len();
        let cell = |i: usize| 2 * (n - 1 - i);
        if recursive {
            self.yield_check();
        }
        if owns_lists(self.chk, &f.body) {
            let m = self.tmp();
            self.ins(format!("{m} = call i64 @bx_cref_mark()"));
            self.mark = Some(m);
        }
        for (i, (p, k)) in f.params.iter().zip(&params).enumerate() {
            let a = self.alloca(*k);
            let v = match self.consts.get(&(func_sym(f), i)) {
                Some(c) if *k == K::Int => V(c.to_string(), Some(K::Int)),
                _ if self.env.is_some() => {
                    let (p, x) = (self.tmp(), self.tmp());
                    self.ins(format!(
                        "{p} = getelementptr i64, ptr %env, i64 {}",
                        cell(i)
                    ));
                    self.ins(format!("{x} = load {}, ptr {p}", k.abi()));
                    self.from_abi(&x, *k)
                }
                _ => self.from_abi(&format!("%p{i}"), *k),
            };
            self.store_var(&a, *k, &v);
            if *k == K::Str {
                let la = self.alloca(K::Int);
                let len = self.raw_header(&v, 16, "i64");
                self.ins(format!("store i64 {len}, ptr {la}"));
                self.str_lens.insert(a.clone(), la);
            }
            if matches!(k, K::List(_)) {
                self.shadow_init(&a, &v.0);
                if let Some(n) = self.list_lens.get(&(func_sym(f), i)).copied() {
                    // The length is known: every read of it in this
                    // function is that number, so loops over the list get
                    // a known number of passes (unrolled, as for Rust's
                    // [T; N]) and index checks against it fold away. A
                    // parameter can't change, so its copy is never reloaded.
                    let slot = self.shadows[&a][0].clone();
                    self.ins(format!("store i64 {n}, ptr {slot}"));
                }
            }
            self.scopes[0].insert(p.name.clone(), (a, *k));
        }
        // The constant tables it reads: like parameters that are always the
        // same.
        for name in crate::tables::used(&f.body) {
            let table = &self.tables.expect("named by tables.rs")[&name];
            let k = match table {
                crate::tables::Table::Text(_) => K::Str,
                crate::tables::Table::Ints(_) => K::List(Item::Int),
                crate::tables::Table::Floats(_) => K::List(Item::Float),
                crate::tables::Table::Bools(_) => K::List(Item::Bool),
                crate::tables::Table::Bytes(_) => K::List(Item::Byte),
            };
            let v = V(self.globals.table(&name, table), Some(k));
            let a = self.alloca(k);
            self.store_var(&a, k, &v);
            if k == K::Str {
                let la = self.alloca(K::Int);
                let len = self.raw_header(&v, 16, "i64");
                self.ins(format!("store i64 {len}, ptr {la}"));
                self.str_lens.insert(a.clone(), la);
            } else {
                self.shadow_init(&a, &v.0);
            }
            self.scopes[0].insert(name, (a, k));
        }
        let v = self.block(&f.body, ret.is_some());
        if let (Some(env), false) = (self.env.clone(), self.terminated) {
            // The variables the loop changed go back to the code around it.
            for (i, (p, k)) in f.params.iter().zip(&params).enumerate() {
                if env[i] {
                    let v = self.load_var(&p.name);
                    let x = self.to_abi(&v, *k);
                    let c = self.tmp();
                    self.ins(format!(
                        "{c} = getelementptr i64, ptr %env, i64 {}",
                        cell(i)
                    ));
                    self.ins(format!("store {} {x}, ptr {c}", k.abi()));
                }
            }
        }
        // A body whose last statement never finishes (an `if` whose branches
        // all `return`) leaves an empty block with no value: it can't be
        // reached, and the `unreachable` below closes it.
        if !self.terminated && (ret.is_none() || v.1.is_some()) {
            self.ret_value(if ret.is_some() { Some(v) } else { None });
        }
        if !self.terminated {
            self.term("unreachable");
        }
        // Each list's writes don't touch any other list variable's memory.
        for (_, s, _) in self.alias.clone() {
            let others: Vec<String> = self
                .alias
                .iter()
                .filter(|(_, o, _)| *o != s)
                .map(|(_, o, _)| format!("!{o}"))
                .collect();
            let mark = format!(", !noalias !NOALIAS{s}#");
            if others.is_empty() {
                self.body = self.body.replace(&mark, "");
            } else {
                let n = self.md(|_| format!("!{{{}}}", others.join(", ")));
                self.body = self.body.replace(&mark, &format!(", !noalias !{n}"));
            }
        }
        let mut out = String::new();
        let ret_ty = ret.map_or("i64", K::abi);
        // Small helpers (a packed-decimal decoder, say) are inlined where
        // they're called, so a loop calling one runs as one piece of code;
        // their checks often fold away there, since the caller's values are
        // known. LLVM wouldn't on its own: with their checks they look too big.
        // Your settings win: `@inline`, `@noinline`, `@cold`.
        let attrs = if f.attr("noinline").is_some() {
            2
        } else if f.attr("cold").is_some() {
            3
        } else if f.attr("inline").is_some() {
            1
        } else if small_helper(f, self.chk) {
            SMALL
        } else {
            0
        };
        let _ = writeln!(
            out,
            "define {ret_ty} @{}({}) #{attrs} {{",
            llvm_name(&func_sym(f)),
            sig.join(", ")
        );
        out.push_str("entry:\n");
        out.push_str(&self.allocas);
        out.push_str("  br label %body\nbody:\n");
        out.push_str(&self.body);
        out.push_str(&self.traps);
        out.push_str("}\n\n");
        out
    }

    /// Returns `v` (or nothing), first releasing the lists this function owns.
    fn ret_value(&mut self, v: Option<V>) {
        let keep = match &v {
            Some(V(x, Some(K::List(_)))) => x.clone(),
            _ => "null".to_string(),
        };
        if let Some(m) = self.mark.clone() {
            self.ins(format!("call void @bx_cref_drop(i64 {m}, ptr {keep})"));
        }
        match v {
            Some(v) => {
                let k = v.1.expect("value");
                let r = self.to_abi(&v, k);
                self.term(format!("ret {} {r}", k.abi()));
            }
            None => self.term("ret i64 0"),
        }
    }

    fn to_abi(&mut self, v: &V, k: K) -> String {
        match k {
            K::Bool => {
                let t = self.tmp();
                self.ins(format!("{t} = zext i1 {} to i64", v.0));
                t
            }
            K::Float => {
                let t = self.tmp();
                self.ins(format!("{t} = bitcast double {} to i64", v.0));
                t
            }
            K::Dec => {
                // BinX's own form, owned (src/codegen.rs releases the old one).
                let (c, sc) = self.dec_parts(v);
                let t = self.tmp();
                self.ins(format!(
                    "{t} = call i64 @bx_dec_pack(i128 {c}, i64 {sc}) nounwind"
                ));
                t
            }
            _ => v.0.clone(),
        }
    }

    fn from_abi(&mut self, x: &str, k: K) -> V {
        match k {
            K::Bool => {
                let t = self.tmp();
                self.ins(format!("{t} = trunc i64 {x} to i1"));
                V(t, Some(k))
            }
            K::Float => {
                let t = self.tmp();
                self.ins(format!("{t} = bitcast i64 {x} to double"));
                V(t, Some(k))
            }
            K::Dec => {
                let (c, sc) = (self.tmp(), self.tmp());
                self.ins(format!(
                    "{c} = call i128 @bx_dec_coef_of(i64 {x}) nounwind readonly"
                ));
                self.ins(format!(
                    "{sc} = call i64 @bx_dec_scale_of(i64 {x}) nounwind readonly"
                ));
                self.dec_make(&c, &sc)
            }
            _ => V(x.to_string(), Some(k)),
        }
    }

    /// Statements of a block; with `want`, the value of the last one.
    fn block(&mut self, b: &Block, want: bool) -> V {
        self.scopes.push(HashMap::new());
        let mut v = V::none();
        for (i, s) in b.iter().enumerate() {
            let last = i + 1 == b.len();
            match &s.kind {
                StmtKind::Expr(e) if last && want => v = self.value(e),
                _ => self.stmt(s),
            }
        }
        self.scopes.pop();
        v
    }

    /// An expression whose value is kept: like `expr`, but a list
    /// variable or a fresh list is allowed (returned or stored).
    fn value(&mut self, e: &Expr) -> V {
        match (&e.kind, self.kind(e)) {
            (ExprKind::Var(n), Some(K::List(_))) => self.load_var(n),
            // `[]` has no item type of its own: it is the function's result.
            (ExprKind::List(items), k) => {
                self.list_literal(items, k.or(self.ret).expect("list type"))
            }
            (ExprKind::Method { args, .. }, Some(k @ K::List(_)))
                if matches!(self.chk.callees[e.id], Some(Callee::ListFilled)) =>
            {
                self.list_filled(args, k)
            }
            _ => self.expr(e),
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let {
                name, value, ty, ..
            } => {
                let k = ty
                    .as_ref()
                    .and_then(K::of_te)
                    .or_else(|| self.kind(value))
                    .expect("checked by Scan");
                let v = match (&value.kind, k) {
                    (ExprKind::List(items), K::List(_)) => self.list_literal(items, k),
                    (ExprKind::Method { args, .. }, K::List(_))
                        if matches!(self.chk.callees[value.id], Some(Callee::ListFilled)) =>
                    {
                        self.list_filled(args, k)
                    }
                    (_, K::List(_)) => {
                        // A list made by another compute function: ours now.
                        let v = self.expr(value);
                        if !self.terminated {
                            self.ins(format!("call void @bx_cref_keep(ptr {})", v.0));
                        }
                        v
                    }
                    _ => self.expr(value),
                };
                let a = self.alloca(k);
                self.store_var(&a, k, &v);
                if matches!(k, K::List(_)) {
                    self.shadow_init(&a, &v.0);
                }
                self.scopes.last_mut().unwrap().insert(name.clone(), (a, k));
            }
            StmtKind::Assign { target, value } => match &target.kind {
                ExprKind::Var(name) => {
                    let v = self.expr(value);
                    let (a, k) = self.lookup(name);
                    self.store_var(&a, k, &v);
                }
                ExprKind::Index { base, index } => {
                    let ExprKind::Var(list) = &base.kind else {
                        unreachable!("checked by Scan")
                    };
                    let l = self.load_var(list);
                    let i = self.expr(index);
                    let v = self.expr(value);
                    if !self.terminated {
                        let p = self.index_ptr(&l, &i.0, index);
                        self.store_item(&l, &p, &v);
                    }
                }
                _ => unreachable!("checked by Scan"),
            },
            StmtKind::While { cond, body } => self.while_stmt(cond, body),
            StmtKind::For {
                var, iter, body, ..
            } => match iter {
                ForIter::Range(a, b) => {
                    let start = self.expr(a);
                    let end = self.expr(b);
                    if !self.terminated {
                        for (list, kind) in crate::codegen::pushed_once(self.chk, body) {
                            // One allocation for every item the loop adds.
                            let lv = self.load_var(&list);
                            let n = self.tmp();
                            self.ins(format!("{n} = sub i64 {}, {}", end.0, start.0));
                            self.ins(format!(
                                "call void @bx_list_reserve(ptr {}, i64 {n}, i64 {kind})",
                                lv.0
                            ));
                            if let Some(v) = self.loaded.get(&lv.0).cloned() {
                                self.shadow_reload(&v, &lv.0);
                            }
                        }
                        self.range_loop(var, &start.0, &end.0, body);
                    }
                }
                ForIter::List(l) => {
                    let ExprKind::Var(n) = &l.kind else {
                        unreachable!("checked by Scan")
                    };
                    let lv = self.load_var(n);
                    let len = self.list_len(&lv);
                    self.for_loop(var, "0", &len, Some(lv), body);
                }
            },
            StmtKind::Spawn(_) => unreachable!("checked by Scan"),
            StmtKind::Break => {
                let l = self.loops.last().expect("checked").1.clone();
                self.br(&l);
            }
            StmtKind::Continue => {
                let l = self.loops.last().expect("checked").0.clone();
                self.br(&l);
            }
            StmtKind::Return(v) => {
                let v = v.as_ref().map(|e| self.value(e));
                if !self.terminated {
                    self.ret_value(v);
                }
            }
            StmtKind::Expr(e) => match &e.kind {
                ExprKind::Method { recv, args, .. }
                    if matches!(self.chk.callees[e.id], Some(Callee::Push)) =>
                {
                    let ExprKind::Var(n) = &recv.kind else {
                        unreachable!("checked by Scan")
                    };
                    let l = self.load_var(n);
                    let v = self.expr(&args[0].value);
                    if !self.terminated {
                        self.push(&l, &v);
                    }
                }
                _ => {
                    self.expr(e);
                }
            },
        }
    }

    // ------------------------------------------------------------ lists

    fn is_bool_list(l: &V) -> bool {
        l.1 == Some(K::List(Item::Bool))
    }

    /// Bools and Bytes: one byte per item.
    fn byte_sized(k: Option<K>) -> bool {
        matches!(k, Some(K::List(Item::Bool | Item::Byte)))
    }

    fn is_float_list(l: &V) -> bool {
        l.1 == Some(K::List(Item::Float))
    }

    /// A header field of list `l`: from the variable's copies when it was
    /// loaded from a variable.
    fn header(&mut self, l: &V, off: u8, ty: &str) -> String {
        if let Some(var) = self.loaded.get(&l.0) {
            let slot = self.shadows[var][match off {
                16 => 0,
                24 => 1,
                _ => 2,
            }]
            .clone();
            let t = self.tmp();
            self.ins(format!("{t} = load {ty}, ptr {slot}"));
            return t;
        }
        self.raw_header(l, off, ty)
    }

    fn raw_header(&mut self, l: &V, off: u8, ty: &str) -> String {
        let (p, t) = (self.tmp(), self.tmp());
        self.ins(format!(
            "{p} = getelementptr inbounds i8, ptr {}, i64 {off}",
            l.0
        ));
        self.ins(format!("{t} = load {ty}, ptr {p}, !tbaa !3"));
        t
    }

    fn list_len(&mut self, l: &V) -> String {
        self.header(l, 16, "i64")
    }

    /// The address of item `i` of list `l`, after the bounds check.
    /// The length of String variable `n` (read once, on entry).
    fn str_len(&mut self, n: &str) -> String {
        let (a, _) = self.lookup(n);
        let la = self.str_lens[&a].clone();
        let t = self.tmp();
        self.ins(format!("{t} = load i64, ptr {la}"));
        t
    }

    fn item_ptr(&mut self, l: &V, i: &str, at: usize) -> String {
        if self.bounds {
            let len = self.list_len(l);
            let bad = self.tmp();
            self.ins(format!("{bad} = icmp uge i64 {i}, {len}"));
            // The failure path passes the index and length, for the message.
            let t = self.label("trap");
            let loc = self
                .globals
                .cstr(&self.sm.runtime_loc(at, "list index out of bounds"));
            let _ = writeln!(
                self.traps,
                "{t}:\n  call void @bx_compute_panic_bounds(ptr {loc}, i64 {i}, i64 {len})\n  unreachable"
            );
            let ok = self.label("ok");
            self.term(format!("br i1 {bad}, label %{t}, label %{ok}, !prof !0"));
            self.start(&ok);
        }
        let items = self.header(l, 32, "ptr");
        let p = self.tmp();
        let ty = if Self::byte_sized(l.1) { "i8" } else { "i64" };
        self.ins(format!(
            "{p} = getelementptr inbounds {ty}, ptr {items}, i64 {i}"
        ));
        p
    }

    /// A new module metadata node; returns its number.
    fn md(&mut self, text: impl FnOnce(usize) -> String) -> usize {
        let n = 100 + self.globals.next_meta;
        self.globals.next_meta += 1;
        let t = text(n);
        let _ = writeln!(self.globals.meta, "!{n} = {t}");
        n
    }

    /// The alias scope of the list variable `l` was loaded from: (scope,
    /// `!{scope}`). Every list a compute function writes is one it created
    /// (never a copy of another variable, a parameter or another function's
    /// argument; see the top of this file), so it is a separate block of
    /// memory from every other list variable for as long as the function
    /// runs. Its writes are marked `!noalias` with every other variable's
    /// scope, and reads with their own scope, so LLVM may keep values read
    /// from other lists in registers across those writes, as it does for
    /// Rust's `&mut` and `&` slices. (LLVM gives each inlined copy of a
    /// function its own copy of these scopes.)
    fn alias_md(&mut self, l: &V) -> Option<(usize, usize)> {
        let var = self.loaded.get(&l.0)?.clone();
        if let Some(&(_, s, set)) = self.alias.iter().find(|(a, _, _)| *a == var) {
            return Some((s, set));
        }
        let d = match self.alias_domain {
            Some(d) => d,
            None => {
                let d = self.md(|n| format!("distinct !{{!{n}, !\"binx lists\"}}"));
                self.alias_domain = Some(d);
                d
            }
        };
        let s = self.md(|n| format!("distinct !{{!{n}, !{d}}}"));
        let set = self.md(|_| format!("!{{!{s}}}"));
        self.alias.push((var, s, set));
        Some((s, set))
    }

    fn load_item(&mut self, l: &V, p: &str) -> V {
        let t = self.tmp();
        let md = match self.alias_md(l) {
            Some((_, set)) => format!(", !alias.scope !{set}"),
            None => String::new(),
        };
        if Self::is_float_list(l) {
            self.ins(format!("{t} = load double, ptr {p}, !tbaa !11{md}"));
            return V(t, Some(K::Float));
        }
        if Self::is_bool_list(l) {
            let b = self.tmp();
            self.ins(format!("{t} = load i8, ptr {p}, !tbaa !7{md}"));
            self.ins(format!("{b} = icmp ne i8 {t}, 0"));
            V(b, Some(K::Bool))
        } else if Self::byte_sized(l.1) {
            let b = self.tmp();
            self.ins(format!("{t} = load i8, ptr {p}, !tbaa !7{md}"));
            self.ins(format!("{b} = zext i8 {t} to i64"));
            V(b, Some(K::Int))
        } else {
            self.ins(format!("{t} = load i64, ptr {p}, !tbaa !5{md}"));
            V(t, Some(K::Int))
        }
    }

    fn store_item(&mut self, l: &V, p: &str, v: &V) {
        // Which other scopes this write can't touch is only known once the
        // whole function is emitted: `func` fills in the placeholder.
        let md = match self.alias_md(l) {
            Some((s, set)) => format!(", !alias.scope !{set}, !noalias !NOALIAS{s}#"),
            None => String::new(),
        };
        if Self::is_float_list(l) {
            self.ins(format!("store double {}, ptr {p}, !tbaa !11{md}", v.0));
            return;
        }
        if Self::is_bool_list(l) {
            let b = self.tmp();
            self.ins(format!("{b} = zext i1 {} to i8", v.0));
            self.ins(format!("store i8 {b}, ptr {p}, !tbaa !7{md}"));
        } else if Self::byte_sized(l.1) {
            let b = self.tmp();
            self.ins(format!("{b} = trunc i64 {} to i8", v.0));
            self.ins(format!("store i8 {b}, ptr {p}, !tbaa !7{md}"));
        } else {
            self.ins(format!("store i64 {}, ptr {p}, !tbaa !5{md}", v.0));
        }
    }

    /// `List.filled(count, value)`: made and filled by the runtime in one
    /// go, and registered with the process like a literal.
    fn list_filled(&mut self, args: &[Arg], k: K) -> V {
        let n = self.expr(&args[0].value);
        let v = self.expr(&args[1].value);
        if self.terminated {
            return V("null".into(), Some(k));
        }
        let (bits, kind) = match k {
            K::List(Item::Bool) => {
                let t = self.tmp();
                self.ins(format!("{t} = zext i1 {} to i64", v.0));
                (t, 2)
            }
            K::List(Item::Float) => {
                let t = self.tmp();
                self.ins(format!("{t} = bitcast double {} to i64", v.0));
                (t, 0)
            }
            K::List(Item::Byte) => (v.0, 2),
            _ => (v.0, 0),
        };
        let l = self.tmp();
        self.ins(format!(
            "{l} = call ptr @bx_cref_filled(i64 {}, i64 {bits}, i64 {kind})",
            n.0
        ));
        V(l, Some(k))
    }

    /// A new list from `[a, b, ...]`, registered with the process.
    fn list_literal(&mut self, items: &[Expr], k: K) -> V {
        let vals: Vec<V> = items.iter().map(|e| self.expr(e)).collect();
        if self.terminated {
            return V("null".into(), Some(k));
        }
        let kind = if Self::byte_sized(Some(k)) { 2 } else { 0 };
        let l = self.tmp();
        self.ins(format!(
            "{l} = call ptr @bx_cref_list(i64 {kind}, i64 {})",
            vals.len()
        ));
        let lv = V(l, Some(k));
        if !vals.is_empty() {
            let items_p = self.header(&lv, 32, "ptr");
            for (i, v) in vals.iter().enumerate() {
                let p = self.tmp();
                let ty = if Self::byte_sized(Some(k)) {
                    "i8"
                } else {
                    "i64"
                };
                self.ins(format!(
                    "{p} = getelementptr inbounds {ty}, ptr {items_p}, i64 {i}"
                ));
                self.store_item(&lv, &p, v);
            }
        }
        lv
    }

    /// `l.push(v)` on a list this function owns (so it isn't shared): in
    /// place while there is room, else through the runtime.
    fn push(&mut self, l: &V, v: &V) {
        let len = self.list_len(l);
        let cap = self.header(l, 24, "i64");
        let room = self.tmp();
        self.ins(format!("{room} = icmp slt i64 {len}, {cap}"));
        let (fast, slow, done) = (
            self.label("pfast"),
            self.label("pslow"),
            self.label("pdone"),
        );
        self.term(format!("br i1 {room}, label %{fast}, label %{slow}"));
        self.start(&fast);
        let items = self.header(l, 32, "ptr");
        let p = self.tmp();
        let ty = if Self::byte_sized(l.1) { "i8" } else { "i64" };
        self.ins(format!(
            "{p} = getelementptr inbounds {ty}, ptr {items}, i64 {len}"
        ));
        self.store_item(l, &p, v);
        let (n1, lp) = (self.tmp(), self.tmp());
        self.ins(format!("{n1} = add nsw i64 {len}, 1"));
        self.ins(format!(
            "{lp} = getelementptr inbounds i8, ptr {}, i64 16",
            l.0
        ));
        self.ins(format!("store i64 {n1}, ptr {lp}, !tbaa !3"));
        let var = self.loaded.get(&l.0).cloned();
        if let Some(var) = &var {
            let len_slot = self.shadows[var][0].clone();
            self.ins(format!("store i64 {n1}, ptr {len_slot}"));
        }
        self.br(&done);
        self.start(&slow);
        let x = match v.1 {
            Some(k @ (K::Bool | K::Float)) => self.to_abi(v, k),
            _ => v.0.clone(),
        };
        let kind = if Self::byte_sized(l.1) { 2 } else { 0 };
        let r = self.tmp();
        self.ins(format!(
            "{r} = call i64 @bx_list_push(ptr {}, i64 {x}, i64 {kind})",
            l.0
        ));
        if let Some(var) = &var {
            // The list grew: new capacity and items pointer.
            self.shadow_reload(var, &l.0);
        }
        self.start(&done);
    }

    // ------------------------------------------------------------ loops

    /// A `while` loop; over fixed-size records (`record_loop`), one test
    /// before it (`0 <= at <= b.len()`, and the size covers every read)
    /// picks a copy with no bounds checks on the record's reads and no
    /// overflow checks on `at + c`. If the test fails, the normal loop runs,
    /// so a bad read stops the program at the same pass and line as always.
    fn while_stmt(&mut self, cond: &Expr, body: &Block) {
        let Some(rec) = record_loop(self.chk, cond, body).filter(|_| self.bounds || self.checks)
        else {
            return self.while_loop(cond, body);
        };
        if self.lookup(&rec.buf).1 != K::Str || self.lookup(&rec.at).1 != K::Int {
            return self.while_loop(cond, body);
        }
        let need = rec
            .reads
            .iter()
            .map(|r| r.1)
            .chain(rec.adds.iter().map(|a| a.1))
            .max()
            .unwrap_or(0)
            .max(1);
        let (size, _) = self.quiet(&rec.size);
        let at = self.load_var(&rec.at).0;
        let len = self.str_len(&rec.buf);
        let (a, b, c, d, e) = (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
        // A size up to 2^32 and `at <= len` keep `at + size` from overflowing.
        self.ins(format!("{a} = icmp sge i64 {size}, {need}"));
        self.ins(format!("{b} = icmp ule i64 {size}, 4294967296"));
        self.ins(format!("{c} = icmp sge i64 {at}, 0"));
        self.ins(format!("{d} = icmp sle i64 {at}, {len}"));
        self.ins(format!("{e} = and i1 {a}, {b}"));
        let (f, g) = (self.tmp(), self.tmp());
        self.ins(format!("{f} = and i1 {c}, {d}"));
        self.ins(format!("{g} = and i1 {e}, {f}"));
        let (fast, slow, join) = (
            self.label("rfast"),
            self.label("rslow"),
            self.label("rjoin"),
        );
        self.term(format!("br i1 {g}, label %{fast}, label %{slow}"));
        self.start(&fast);
        let mut ids: HashSet<usize> = self.safe.clone();
        if self.bounds {
            ids.extend(rec.reads.iter().map(|r| r.0));
        }
        let mut adds = self.fits.clone();
        adds.extend(rec.adds.iter().map(|a| a.0));
        let outer = std::mem::replace(&mut self.safe, ids);
        let outer_adds = std::mem::replace(&mut self.fits, adds);
        self.record_facts = Some((rec.at.clone(), rec.buf.clone(), size.clone()));
        self.while_loop(cond, body);
        self.record_facts = None;
        self.safe = outer;
        self.fits = outer_adds;
        self.br(&join);
        self.start(&slow);
        self.while_loop(cond, body);
        self.br(&join);
        self.start(&join);
    }

    fn while_loop(&mut self, cond: &Expr, body: &Block) {
        let facts = self.record_facts.take();
        let budget = if self.preempt {
            let a = self.alloca(K::Int);
            self.ins(format!("store i64 {CHUNK}, ptr {a}"));
            Some(a)
        } else {
            None
        };
        let head = self.label("while");
        let latch = self.label("wnext");
        let end = self.label("wend");
        let body_l = self.label("wbody");
        self.start(&head);
        let c = self.expr(cond);
        self.term(format!("br i1 {}, label %{body_l}, label %{end}", c.0));
        self.start(&body_l);
        if let Some((at, buf, size)) = facts {
            // What the test before the loop and the loop's condition
            // establish, for LLVM to use in functions inlined here
            // (`cobol.packed(b, at + 10, 8)`): `0 <= at`, `at + size <= len`.
            let x = self.load_var(&at).0;
            let len = self.str_len(&buf);
            let (p, q, r) = (self.tmp(), self.tmp(), self.tmp());
            self.ins(format!("{p} = icmp sge i64 {x}, 0"));
            self.ins(format!("call void @llvm.assume(i1 {p})"));
            // No buffer comes near 2^62 bytes: `at + c` can't overflow.
            let u = self.tmp();
            self.ins(format!("{u} = icmp ult i64 {x}, 4611686018427387904"));
            self.ins(format!("call void @llvm.assume(i1 {u})"));
            self.ins(format!("{q} = add nuw nsw i64 {x}, {size}"));
            self.ins(format!("{r} = icmp ule i64 {q}, {len}"));
            self.ins(format!("call void @llvm.assume(i1 {r})"));
        }
        self.loops.push((latch.clone(), end.clone()));
        self.block(body, false);
        self.loops.pop();
        self.start(&latch);
        if let Some(a) = budget {
            // Every CHUNK turns: has the time slice run out?
            let (x, y, z) = (self.tmp(), self.tmp(), self.tmp());
            self.ins(format!("{x} = load i64, ptr {a}"));
            self.ins(format!("{y} = sub i64 {x}, 1"));
            self.ins(format!("store i64 {y}, ptr {a}"));
            self.ins(format!("{z} = icmp eq i64 {y}, 0"));
            let chk = self.label("wchk");
            self.term(format!("br i1 {z}, label %{chk}, label %{head}, !prof !0"));
            self.start(&chk);
            self.ins(format!("store i64 {CHUNK}, ptr {a}"));
            self.yield_check();
        }
        self.br(&head);
        self.start(&end);
    }

    /// `for var in start..end` (end evaluated once), or over the items of
    /// list `over` (indexes 0..end). With preemption, it runs in chunks of
    /// at most CHUNK turns with a check between them, so the inner loop
    /// stays free of anything that would stop LLVM optimizing it.
    /// The address of `list[index]`: no bounds check when `index` was
    /// proven in bounds before the loop (`range_loop`).
    fn index_ptr(&mut self, l: &V, i: &str, index: &Expr) -> String {
        if self.is_safe(&index.id) {
            let items = self.header(l, 32, "ptr");
            let p = self.tmp();
            let ty = if Self::byte_sized(l.1) { "i8" } else { "i64" };
            self.ins(format!(
                "{p} = getelementptr inbounds {ty}, ptr {items}, i64 {i}"
            ));
            p
        } else {
            self.item_ptr(l, i, index.span.start)
        }
    }

    /// `for var in start..end`. When the body reads or writes lists at
    /// `var + x` (`x` unchanged by the loop, the list never resized in it),
    /// one test before the loop checks that every pass stays in bounds:
    /// `start + x >= 0` and `end + x <= len`. If it holds, the loop runs a
    /// copy without those bounds checks (and without the overflow check on
    /// `var + x`); if not, the normal loop runs, so a bad index still stops
    /// the program at the same pass and line. Rust gets this only when LLVM
    /// can prove it; BinX knows a list can't change length behind the
    /// loop's back.
    fn range_loop(&mut self, var: &str, start: &str, end: &str, body: &Block) {
        // Index proofs remove bounds checks; loop facts remove overflow
        // checks. Each is only worth it while that kind of check is on.
        let cands = if self.bounds {
            // Reads already proven by construction (records.rs) need no test.
            let mut c = safe_indexes(self.chk, var, body);
            c.retain(|c| !self.chk.proven.contains(&c.index.id));
            c
        } else {
            Vec::new()
        };
        let (bounded, counters) = if self.checks {
            loop_facts(self.chk, var, body)
        } else {
            (Vec::new(), Vec::new())
        };
        if cands.is_empty() && bounded.is_empty() && counters.is_empty() {
            self.for_loop(var, start, end, None, body);
            return;
        }
        // The test, with no trap of its own: overflow anywhere means "no".
        let mut ok = "true".to_string();
        let and = |me: &mut Self, ok: &mut String, b: &str| {
            let t = me.tmp();
            me.ins(format!("{t} = and i1 {ok}, {b}"));
            *ok = t;
        };
        // The last pass: end - 1 (no overflow when end > start).
        let last = self.tmp();
        self.ins(format!("{last} = sub i64 {end}, 1"));
        let nonempty = self.tmp();
        self.ins(format!("{nonempty} = icmp slt i64 {start}, {end}"));
        and(self, &mut ok, &nonempty);
        let mut ids = HashSet::new();
        // One group per list and base: (first index, smallest and largest offset).
        let mut groups: Vec<(&SafeIndex, i64, i64)> = Vec::new();
        for c in &cands {
            ids.insert(c.index.id);
            ids.extend(c.ops.iter().copied());
            if let Some((gid, _)) = c.guard {
                ids.insert(gid);
                ids.extend(self.chk.guards[&gid].ops.iter().copied());
            }
            match groups.iter_mut().find(|g| g.0.key == c.key) {
                Some(g) => {
                    g.1 = g.1.min(c.offset);
                    g.2 = g.2.max(c.offset);
                }
                None => groups.push((c, c.offset, c.offset)),
            }
        }
        for (c, lo, hi) in groups {
            // A guard: the index plus `width - 1` stays below the size.
            let hi = hi + c.guard.map_or(0, |(_, w)| w - 1);
            let len = if c.guard.is_some() {
                self.load_var(&c.list).0
            } else if c.string {
                self.str_len(&c.list)
            } else {
                let lv = self.load_var(&c.list);
                self.list_len(&lv)
            };
            // The index changes steadily with the loop variable, so it is
            // in bounds on every pass if it is on the first and the last,
            // and no part of it overflows in between if none does at either.
            let ends: &[&str] = if c.moves { &[start, &last] } else { &[start] };
            for &at in ends {
                let (v, vok) = self.quiet_at(&c.base, var, at, &c.lets);
                and(self, &mut ok, &vok);
                let (a, aok) = self.quiet_op("sadd", &v, &lo.to_string(), "true", "true");
                let (b, bok) = self.quiet_op("sadd", &v, &hi.to_string(), "true", "true");
                and(self, &mut ok, &aok);
                and(self, &mut ok, &bok);
                let (ge, lt) = (self.tmp(), self.tmp());
                self.ins(format!("{ge} = icmp sge i64 {a}, 0"));
                self.ins(format!("{lt} = icmp slt i64 {b}, {len}"));
                and(self, &mut ok, &ge);
                and(self, &mut ok, &lt);
            }
        }
        // Indexes with a known largest value: the list is long enough.
        for b in &bounded {
            let lv = self.load_var(&b.list);
            let len = self.list_len(&lv);
            for m in &b.max {
                let v = match m {
                    Bound::Num(k) => k.to_string(),
                    Bound::Name(n) => self.load_var(n).0,
                };
                let (ge, lt) = (self.tmp(), self.tmp());
                self.ins(format!("{ge} = icmp sge i64 {v}, 0"));
                self.ins(format!("{lt} = icmp slt i64 {v}, {len}"));
                and(self, &mut ok, &ge);
                and(self, &mut ok, &lt);
            }
            ids.insert(b.id);
        }
        // Counters: after any number of passes up to end - start, each stays
        // between its first value (or a number it is set to) plus that many
        // times its smallest and largest change per pass.
        if !counters.is_empty() {
            // (A range can be longer than an Int holds.)
            let (passes, fits) = self.quiet_op("ssub", end, start, "true", "true");
            and(self, &mut ok, &fits);
            for c in &counters {
                let (lo, lok) = self.quiet_op("smul", &passes, &c.lo.to_string(), "true", "true");
                let (hi, hok) = self.quiet_op("smul", &passes, &c.hi.to_string(), "true", "true");
                and(self, &mut ok, &lok);
                and(self, &mut ok, &hok);
                let first = self.load_var(&c.name).0;
                let starts: Vec<String> = std::iter::once(first)
                    .chain(c.resets.iter().map(|r| r.to_string()))
                    .collect();
                for x in starts {
                    let (_, a) = self.quiet_op("sadd", &x, &lo, "true", "true");
                    let (_, b) = self.quiet_op("sadd", &x, &hi, "true", "true");
                    and(self, &mut ok, &a);
                    and(self, &mut ok, &b);
                }
                ids.extend(c.ids.iter().copied());
            }
        }
        let (fast, slow, join) = (self.label("fast"), self.label("slow"), self.label("joined"));
        self.term(format!("br i1 {ok}, label %{fast}, label %{slow}"));
        self.start(&fast);
        let outer = std::mem::replace(&mut self.safe, ids);
        self.for_loop(var, start, end, None, body);
        self.safe = outer;
        self.br(&join);
        self.start(&slow);
        self.for_loop(var, start, end, None, body);
        self.br(&join);
        self.start(&join);
    }

    /// Evaluates an index (see `affine` in `safe_indexes`) as it is on the
    /// pass where `var` is `at`, without trapping: (value, "no overflow").
    fn quiet_at(
        &mut self,
        e: &Expr,
        var: &str,
        at: &str,
        lets: &HashMap<String, Expr>,
    ) -> (String, String) {
        match &e.kind {
            ExprKind::Var(n) if n == var => (at.to_string(), "true".into()),
            ExprKind::Var(n) if lets.contains_key(n) => self.quiet_at(&lets[n], var, at, lets),
            ExprKind::Binary(op, l, r) => {
                let (a, aok) = self.quiet_at(l, var, at, lets);
                let (b, bok) = self.quiet_at(r, var, at, lets);
                let intr = match op {
                    BinOp::Add => "sadd",
                    BinOp::Sub => "ssub",
                    _ => "smul",
                };
                self.quiet_op(intr, &a, &b, &aok, &bok)
            }
            _ => self.quiet(e),
        }
    }

    /// Evaluates a loop-invariant whole-number expression (numbers, names
    /// and `+ - *`) without trapping: (value, "no overflow" bit).
    fn quiet(&mut self, e: &Expr) -> (String, String) {
        match &e.kind {
            ExprKind::Int(v) => (v.to_string(), "true".into()),
            ExprKind::Var(n) => (self.load_var(n).0, "true".into()),
            ExprKind::Unary(UnOp::Neg, x) => {
                let (a, aok) = self.quiet(x);
                self.quiet_op("ssub", "0", &a, &aok, "true")
            }
            ExprKind::Binary(op, l, r) => {
                let (a, aok) = self.quiet(l);
                let (b, bok) = self.quiet(r);
                let intr = match op {
                    BinOp::Add => "sadd",
                    BinOp::Sub => "ssub",
                    _ => "smul",
                };
                self.quiet_op(intr, &a, &b, &aok, &bok)
            }
            _ => unreachable!("checked by invariant"),
        }
    }

    fn quiet_op(&mut self, intr: &str, a: &str, b: &str, aok: &str, bok: &str) -> (String, String) {
        let (r, v, o, no, both, ok) = (
            self.tmp(),
            self.tmp(),
            self.tmp(),
            self.tmp(),
            self.tmp(),
            self.tmp(),
        );
        self.ins(format!(
            "{r} = call {{ i64, i1 }} @llvm.{intr}.with.overflow.i64(i64 {a}, i64 {b})"
        ));
        self.ins(format!("{v} = extractvalue {{ i64, i1 }} {r}, 0"));
        self.ins(format!("{o} = extractvalue {{ i64, i1 }} {r}, 1"));
        self.ins(format!("{no} = xor i1 {o}, true"));
        self.ins(format!("{both} = and i1 {aok}, {bok}"));
        self.ins(format!("{ok} = and i1 {both}, {no}"));
        (v, ok)
    }

    fn for_loop(&mut self, var: &str, start: &str, endv: &str, over: Option<V>, body: &Block) {
        if loop_depth(body) >= DEEP {
            // The outer loops of a deep nest. Running in chunks makes each one
            // two loops for LLVM, whose time grows much faster than the depth
            // (300 levels: 2.2 s, or 0.4 s without). The chunks keep a check
            // out of the innermost loops, where the time goes; out here a check
            // at every turn costs nothing next to the loops inside. (Not every
            // CHUNK turns: the loops inside may be too short to check, and
            // other processes waited 300 ms.)
            self.for_loop_impl(var, start, endv, over, body, false);
            return;
        }
        if self.dups >= MAX_DUPS {
            // Each level doubles the copies of the loops inside it: past a
            // few levels, only the time-sliced copy.
            self.for_loop_impl(var, start, endv, over, body, self.preempt);
            return;
        }
        // A loop of at most SHORT turns starting at 0 or more (the 5
        // planets, the 3 coordinates) runs a copy without the time-slice
        // check: it finishes at once, and the check (an instruction LLVM
        // can't move) wraps the loop in chunks, which hides its number of
        // turns from LLVM and stops it being unrolled. When that number is
        // known, LLVM keeps only the copy that runs. Loops inside either
        // copy keep their own checks, so no process can hold its thread.
        let (nonneg, span, small, short) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.ins(format!("{nonneg} = icmp sge i64 {start}, 0"));
        // With start >= 0 this can only wrap to a large number (and then
        // the loop doesn't run at all), which takes the checked copy.
        self.ins(format!("{span} = sub i64 {endv}, {start}"));
        self.ins(format!("{small} = icmp sle i64 {span}, {SHORT}"));
        self.ins(format!("{short} = and i1 {nonneg}, {small}"));
        let (plain, sliced, done) = (
            self.label("fshort"),
            self.label("flong"),
            self.label("fdone"),
        );
        self.term(format!("br i1 {short}, label %{plain}, label %{sliced}"));
        self.dups += 1;
        self.start(&plain);
        self.short_loop = true;
        self.for_loop_impl(var, start, endv, over.clone(), body, false);
        self.br(&done);
        self.start(&sliced);
        // Without preemption (`--no-preempt`) the long copy has no checks
        // either, but the short copy still helps: it lets LLVM unroll.
        self.for_loop_impl(var, start, endv, over, body, self.preempt);
        self.br(&done);
        self.dups -= 1;
        self.start(&done);
    }

    fn for_loop_impl(
        &mut self,
        var: &str,
        start: &str,
        endv: &str,
        over: Option<V>,
        body: &Block,
        chunked: bool,
    ) {
        let short = std::mem::take(&mut self.short_loop);
        // As far as it's written: `0..16`.
        let turns = match (start.parse::<i64>(), endv.parse::<i64>()) {
            (Ok(a), Ok(b)) => Some(b.saturating_sub(a)),
            _ => None,
        };
        let end = self.tmp();
        self.ins(format!("{end} = add i64 {endv}, 0"));
        let i = self.alloca(K::Int);
        self.ins(format!("store i64 {start}, ptr {i}"));
        let item = over.as_ref().map(|l| {
            let k = if Self::is_bool_list(l) {
                K::Bool
            } else if Self::is_float_list(l) {
                K::Float
            } else {
                K::Int
            };
            (self.alloca(k), k)
        });
        let exit = self.label("fend");
        let latch = self.label("fnext");
        let head = self.label("for");
        let body_l = self.label("fbody");
        let chunk_end = if chunked {
            // outer: while i < end { ce = i + min(end - i, CHUNK); inner; check }
            let outer = self.label("fouter");
            let after = self.label("fchk");
            let ce = self.alloca(K::Int);
            self.start(&outer);
            let (iv, c) = (self.tmp(), self.tmp());
            self.ins(format!("{iv} = load i64, ptr {i}"));
            self.ins(format!("{c} = icmp slt i64 {iv}, {end}"));
            let setup = self.label("fsetup");
            self.term(format!("br i1 {c}, label %{setup}, label %{exit}"));
            self.start(&setup);
            let (rem, step, e2) = (self.tmp(), self.tmp(), self.tmp());
            self.ins(format!("{rem} = sub i64 {end}, {iv}"));
            self.ins(format!(
                "{step} = call i64 @llvm.umin.i64(i64 {rem}, i64 {CHUNK})"
            ));
            self.ins(format!("{e2} = add nsw i64 {iv}, {step}"));
            self.ins(format!("store i64 {e2}, ptr {ce}"));
            Some((outer, after, ce))
        } else {
            None
        };
        self.start(&head);
        let (iv, c) = (self.tmp(), self.tmp());
        self.ins(format!("{iv} = load i64, ptr {i}"));
        match &chunk_end {
            Some((_, after, ce)) => {
                let cev = self.tmp();
                self.ins(format!("{cev} = load i64, ptr {ce}"));
                self.ins(format!("{c} = icmp slt i64 {iv}, {cev}"));
                self.term(format!("br i1 {c}, label %{body_l}, label %{after}"));
            }
            None => {
                self.ins(format!("{c} = icmp slt i64 {iv}, {end}"));
                self.term(format!("br i1 {c}, label %{body_l}, label %{exit}"));
            }
        }
        self.start(&body_l);
        let binding = match (&over, &item) {
            (Some(l), Some((a, k))) => {
                // The list isn't changed by the loop (checked by Scan): no
                // bounds check needed, i < its length.
                let items = self.header(l, 32, "ptr");
                let p = self.tmp();
                let ty = if Self::byte_sized(l.1) { "i8" } else { "i64" };
                self.ins(format!(
                    "{p} = getelementptr inbounds {ty}, ptr {items}, i64 {iv}"
                ));
                let v = self.load_item(l, &p);
                self.store_var(a, *k, &v);
                (a.clone(), *k)
            }
            _ => (i.clone(), K::Int),
        };
        self.scopes
            .push(HashMap::from([(var.to_string(), binding)]));
        self.loops.push((latch.clone(), exit.clone()));
        self.block(body, false);
        self.loops.pop();
        self.scopes.pop();
        self.start(&latch);
        let (x, y) = (self.tmp(), self.tmp());
        self.ins(format!("{x} = load i64, ptr {i}"));
        // i < end <= Int.MAX: adding 1 can't overflow.
        self.ins(format!("{y} = add nsw i64 {x}, 1"));
        self.ins(format!("store i64 {y}, ptr {i}"));
        if self.preempt && loop_depth(body) >= DEEP {
            self.yield_check();
        }
        if !self.terminated && scalar_multiplies(self.chk, body) {
            // ARM's vector unit has no 64-bit integer multiply, and LLVM's
            // cost model often vectorizes such loops anyway, moving every
            // value out to multiply it, which is slower than plain code.
            // Ask for what Rust's newer LLVM picks: no vectors, four
            // passes interleaved (paired loads and stores). Matmul: 0.74 s
            // -> 0.71 s, tying Rust and C.
            let m = format!("!{}", 100 + self.globals.next_meta);
            self.globals.next_meta += 1;
            let _ = writeln!(self.globals.meta, "{m} = distinct !{{{m}, !8, !9}}");
            self.term(format!("br label %{head}, !llvm.loop {m}"));
        } else if short && !self.terminated && copied_whole(turns, body) {
            // At most SHORT turns: when LLVM knows how many (the 5 planets),
            // copy the body that many times, as Rust does for a fixed-size
            // array. Each copy then has known offsets, so values stay in
            // registers. If the count isn't known, this changes nothing.
            // Planets: 1.0 s -> 0.65 s (Rust 0.76 s), from the hint on both
            // the `i` loop and the `j` loop inside it. Not for a loop with
            // loops two levels deep inside: LLVM also unrolls when it only
            // knows the bound (SHORT), and over four nested loops that took
            // its GVN pass 20 s for the Game of Life's `step`. And only up
            // to UNROLL_SIZE: `enable` heeds it, `full` copied 33 turns of
            // a `while` of 16, in a function called from a loop of 30, and
            // GVN and jump threading took a minute over them.
            let m = format!("!{}", 100 + self.globals.next_meta);
            self.globals.next_meta += 1;
            let _ = writeln!(self.globals.meta, "{m} = distinct !{{{m}, !12, !16}}");
            self.term(format!("br label %{head}, !llvm.loop {m}"));
        } else if !short
            && !self.terminated
            && loop_depth(body) == 0
            && stmt_count(body) <= UNROLL_STMTS
        {
            // The copy for more than SHORT turns. Time-sliced, it's cut
            // into chunks of CHUNK turns, which hides the number of turns
            // from LLVM's own choice to unroll; with `--no-preempt` LLVM
            // sees the count but still leaves a branchy body alone. So ask:
            // a small innermost body runs 8 turns per pass, as C's compiler
            // does for the same loop. FASTQ k-mers (150-letter reads, always
            // this copy): 5.75 G -> 5.28 G instructions, 3.51 G -> 3.45 G
            // cycles, tying C. The check between chunks stays: a long loop
            // still lets other processes run.
            let m = format!("!{}", 100 + self.globals.next_meta);
            self.globals.next_meta += 1;
            let _ = writeln!(self.globals.meta, "{m} = distinct !{{{m}, !15}}");
            self.term(format!("br label %{head}, !llvm.loop {m}"));
        } else {
            self.br(&head);
        }
        if let Some((outer, after, _)) = chunk_end {
            self.terminated = true;
            let _ = writeln!(self.body, "{after}:");
            self.terminated = false;
            self.yield_check();
            self.br(&outer);
        }
        self.start(&exit);
    }

    // ------------------------------------------------------------ expressions

    fn expr(&mut self, e: &Expr) -> V {
        let v = self.expr_inner(e);
        if self.chk.to_byte[e.id] && !self.terminated {
            // Stored in a List[Byte].
            let bad = self.tmp();
            self.ins(format!("{bad} = icmp ugt i64 {}, 255", v.0));
            let t = self.label("notbyte");
            let loc = self
                .globals
                .cstr(&self.sm.runtime_loc(e.span.start, "doesn't fit in a byte"));
            let _ = writeln!(
                self.traps,
                "{t}:\n  call void @bx_compute_panic_not_a_byte(ptr {loc}, i64 {})\n  unreachable",
                v.0
            );
            let ok = self.label("ok");
            self.term(format!("br i1 {bad}, label %{t}, label %{ok}, !prof !0"));
            self.start(&ok);
        }
        v
    }

    fn expr_inner(&mut self, e: &Expr) -> V {
        if self.terminated {
            // Unreachable code still has to produce well-formed IR.
            let l = self.label("dead");
            self.start(&l);
        }
        match &e.kind {
            ExprKind::Int(v) => V(v.to_string(), Some(K::Int)),
            // The exact bits, in LLVM's hexadecimal double notation.
            ExprKind::Float(bits) => V(format!("0x{bits:016X}"), Some(K::Float)),
            ExprKind::Decimal(d) => {
                let (c, sc) = (d.coef.to_string(), d.scale.to_string());
                self.dec_make(&c, &sc)
            }
            ExprKind::Bool(b) => V(b.to_string(), Some(K::Bool)),
            ExprKind::Var(n) => self.load_var(n),
            ExprKind::Unary(UnOp::Not, x) => {
                let v = self.expr(x);
                let t = self.tmp();
                self.ins(format!("{t} = xor i1 {}, true", v.0));
                V(t, Some(K::Bool))
            }
            ExprKind::Unary(UnOp::BitNot, x) => {
                let v = self.expr(x);
                let t = self.tmp();
                self.ins(format!("{t} = xor i64 {}, -1", v.0));
                V(t, Some(K::Int))
            }
            ExprKind::Unary(UnOp::Neg, x) => {
                let v = self.expr(x);
                if v.1 == Some(K::Dec) {
                    // |c| < 10^38: its negation fits.
                    let (c, sc) = self.dec_parts(&v);
                    let t = self.tmp();
                    self.ins(format!("{t} = sub nsw i128 0, {c}"));
                    return self.dec_make(&t, &sc);
                }
                if v.1 == Some(K::Float) {
                    let t = self.tmp();
                    self.ins(format!("{t} = fneg double {}", v.0));
                    return V(t, Some(K::Float));
                }
                V(
                    self.arith("sub", "ssub", "0", &v.0, e.span.start),
                    Some(K::Int),
                )
            }
            ExprKind::Binary(op, l, r) => self.binary(*op, l, r, e),
            ExprKind::Index { base, index } => {
                let ExprKind::Var(n) = &base.kind else {
                    unreachable!("checked by Scan")
                };
                let l = self.load_var(n);
                let i = self.expr(index);
                if self.terminated {
                    return V("0".into(), self.kind(e));
                }
                let p = self.index_ptr(&l, &i.0, index);
                self.load_item(&l, &p)
            }
            ExprKind::Method { recv, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::Len)) =>
            {
                let ExprKind::Var(n) = &recv.kind else {
                    unreachable!("checked by Scan")
                };
                if self.lookup(n).1 == K::Str {
                    return V(self.str_len(n), Some(K::Int));
                }
                let l = self.load_var(n);
                V(self.list_len(&l), Some(K::Int))
            }
            ExprKind::Method { recv, args, .. } if fixed(self.chk, e).is_some() => {
                let (w, big, signed) = fixed(self.chk, e).unwrap();
                let ExprKind::Var(n) = &recv.kind else {
                    unreachable!("checked by Scan")
                };
                let i = self.expr(&args[0].value);
                if self.terminated {
                    return V::none();
                }
                if self.bounds && !self.is_safe(&args[0].value.id) {
                    // Bad when `at` is past the end, or fewer than `w` bytes
                    // are left after it (no overflow either way).
                    let len = self.str_len(n);
                    let (past, left, short, bad) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                    self.ins(format!("{past} = icmp ugt i64 {}, {len}", i.0));
                    self.ins(format!("{left} = sub i64 {len}, {}", i.0));
                    self.ins(format!("{short} = icmp ult i64 {left}, {w}"));
                    self.ins(format!("{bad} = or i1 {past}, {short}"));
                    let t = self.label("trap");
                    let loc = self.globals.cstr(&self.sm.runtime_loc(
                        args[0].value.span.start,
                        "byte index out of bounds: reading",
                    ));
                    let _ = writeln!(
                        self.traps,
                        "{t}:\n  call void @bx_compute_panic_read_bounds(ptr {loc}, i64 {}, i64 {w}, i64 {len})\n  unreachable",
                        i.0
                    );
                    let ok = self.label("ok");
                    self.term(format!("br i1 {bad}, label %{t}, label %{ok}, !prof !0"));
                    self.start(&ok);
                }
                let sp = self.load_var(n);
                let ty = format!("i{}", 8 * w);
                let (p, b, x) = (self.tmp(), self.tmp(), self.tmp());
                self.ins(format!(
                    "{p} = getelementptr inbounds i8, ptr {}, i64 {}",
                    sp.0, i.0
                ));
                self.ins(format!("{b} = getelementptr inbounds i8, ptr {p}, i64 24"));
                self.ins(format!("{x} = load {ty}, ptr {b}, align 1, !tbaa !14"));
                // The processor is little-endian: a big-endian number has its
                // bytes swapped (one instruction).
                let v = if big {
                    let y = self.tmp();
                    self.ins(format!("{y} = call {ty} @llvm.bswap.{ty}({ty} {x})"));
                    y
                } else {
                    x
                };
                if w == 8 {
                    return V(v, Some(K::Int));
                }
                let r = self.tmp();
                let ext = if signed { "sext" } else { "zext" };
                self.ins(format!("{r} = {ext} {ty} {v} to i64"));
                V(r, Some(K::Int))
            }
            ExprKind::Method { recv, args, .. } if is_byte(self.chk, e) => {
                let ExprKind::Var(n) = &recv.kind else {
                    unreachable!("checked by Scan")
                };
                let i = self.expr(&args[0].value);
                if self.terminated {
                    return V::none();
                }
                if self.bounds && !self.is_safe(&args[0].value.id) {
                    let len = self.str_len(n);
                    let bad = self.tmp();
                    self.ins(format!("{bad} = icmp uge i64 {}, {len}", i.0));
                    let t = self.label("trap");
                    let loc = self.globals.cstr(
                        &self
                            .sm
                            .runtime_loc(args[0].value.span.start, "byte index out of bounds"),
                    );
                    let _ = writeln!(
                        self.traps,
                        "{t}:\n  call void @bx_compute_panic_byte_bounds(ptr {loc}, i64 {}, i64 {len})\n  unreachable",
                        i.0
                    );
                    let ok = self.label("ok");
                    self.term(format!("br i1 {bad}, label %{t}, label %{ok}, !prof !0"));
                    self.start(&ok);
                }
                let sp = self.load_var(n);
                let (p, b, x) = (self.tmp(), self.tmp(), self.tmp());
                // The bytes start after the header (reference count,
                // descriptor, length): 24 bytes in.
                self.ins(format!(
                    "{p} = getelementptr inbounds i8, ptr {}, i64 {}",
                    sp.0, i.0
                ));
                self.ins(format!("{b} = getelementptr inbounds i8, ptr {p}, i64 24"));
                self.ins(format!("{x} = load i8, ptr {b}, !tbaa !14"));
                let r = self.tmp();
                self.ins(format!("{r} = zext i8 {x} to i64"));
                V(r, Some(K::Int))
            }
            ExprKind::Method { recv, args, .. } if dec_op(self.chk, e).is_some() => {
                let (name, mode) = dec_op(self.chk, e).unwrap();
                let x = self.expr(recv);
                let arg = args.first().map(|a| self.expr(&a.value));
                self.dec_method(name, mode, &x, arg.as_ref(), e.span.start)
            }
            ExprKind::Method { recv, args, .. } if float_op(self.chk, e).is_some() => {
                let (op, intrinsic) = float_op(self.chk, e).unwrap();
                let x = self.expr(recv);
                let mut ops = vec![format!("double {}", x.0)];
                for a in args {
                    let v = self.expr(&a.value);
                    ops.push(format!("double {}", v.0));
                }
                let t = self.tmp();
                match op {
                    "sitofp" => {
                        self.ins(format!("{t} = sitofp i64 {} to double", x.0));
                        V(t, Some(K::Float))
                    }
                    "isnan" => {
                        self.ins(format!("{t} = fcmp uno double {}, {}", x.0, x.0));
                        V(t, Some(K::Bool))
                    }
                    _ => {
                        debug_assert!(intrinsic);
                        self.ins(format!(
                            "{t} = call double @llvm.{op}.f64({})",
                            ops.join(", ")
                        ));
                        V(t, Some(K::Float))
                    }
                }
            }
            // A read outside a record read in place: the error a copy of
            // the record would give (records.rs).
            ExprKind::Method { args, .. } if oob(self.chk, e).is_some() => {
                let byte = oob(self.chk, e) == Some(true);
                let mut vals = Vec::new();
                for a in args {
                    let v = self.expr(&a.value);
                    if self.terminated {
                        return V::none();
                    }
                    vals.push(v.0);
                }
                let t = self.label("trap");
                let (what, call) = if byte {
                    (
                        "byte index out of bounds",
                        format!(
                            "bx_compute_panic_byte_bounds(ptr LOC, i64 {}, i64 {})",
                            vals[0], vals[1]
                        ),
                    )
                } else {
                    (
                        "byte index out of bounds: reading",
                        format!(
                            "bx_compute_panic_read_bounds(ptr LOC, i64 {}, i64 {}, i64 {})",
                            vals[0], vals[1], vals[2]
                        ),
                    )
                };
                let loc = self
                    .globals
                    .cstr(&self.sm.runtime_loc(args[0].value.span.start, what));
                let _ = writeln!(
                    self.traps,
                    "{t}:\n  call void @{}\n  unreachable",
                    call.replace("LOC", &loc)
                );
                self.br(&t);
                V(String::new(), None)
            }
            ExprKind::Call { args, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::Panic)) =>
            {
                let ExprKind::Str(msg) = &args[0].value.kind else {
                    unreachable!("checked by Scan")
                };
                let t = self.trap(msg, e.span.start);
                self.br(&t);
                V(String::new(), None)
            }
            ExprKind::Call { args, .. } => self.call(e, None, args),
            ExprKind::Method { recv, args, .. } => self.call(e, Some(recv), args),
            // A guard proven before the loop: just the read.
            ExprKind::If { cond, then, els }
                if self.safe.contains(&e.id) && self.chk.guards.contains_key(&e.id) =>
            {
                let yes = Expr {
                    id: cond.id,
                    kind: ExprKind::Bool(true),
                    span: cond.span,
                };
                self.if_expr(e, &yes, then, els.as_ref())
            }
            ExprKind::If { cond, then, els } => self.if_expr(e, cond, then, els.as_ref()),
            ExprKind::Match { scrut, arms } => match to_int_of(self.chk, scrut) {
                Some(x) => self.match_to_int(e, x, arms),
                None => self.match_expr(e, scrut, arms),
            },
            ExprKind::Coalesce(l, r) => {
                let x = to_int_of(self.chk, l).expect("checked by Scan");
                let slot = self.result_slot(e);
                let (n, none) = self.float_to_int(x);
                self.store_result(&slot, n);
                let end = self.label("coal");
                self.br(&end);
                self.terminated = true;
                self.start(&none);
                let v = self.expr(r);
                self.store_result(&slot, v);
                self.start(&end);
                self.load_result(slot)
            }
            _ => unreachable!("checked by Scan"),
        }
    }

    /// `a op b` with an overflow check (or plain wrapping when unchecked).
    /// `if cond { n += k }` (or `n++`, `n -= k`), with no `else`: done as
    /// `n += cond ? k : 0`, without a branch. On data the processor can't
    /// guess (bases of DNA, say) a branch here costs more than the add.
    /// Adding 0 never overflows, so the overflow check is the same.
    fn counted_if(&mut self, cond: &Expr, then: &Block, els: Option<&Block>) -> Option<V> {
        if els.is_some() || then.len() != 1 {
            return None;
        }
        let StmtKind::Assign { target, value } = &then[0].kind else {
            return None;
        };
        let ExprKind::Var(n) = &target.kind else {
            return None;
        };
        let ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), l, r) = &value.kind else {
            return None;
        };
        let (ExprKind::Var(m), ExprKind::Int(k)) = (&l.kind, &r.kind) else {
            return None;
        };
        if m != n || self.lookup(n).1 != K::Int {
            return None;
        }
        let c = self.expr(cond);
        if self.terminated {
            return Some(V::none());
        }
        let (a, _) = self.lookup(n);
        let old = self.load_var(n);
        let d = self.tmp();
        self.ins(format!("{d} = select i1 {}, i64 {k}, i64 0", c.0));
        let (plain, intr) = if *op == BinOp::Add {
            ("add", "sadd")
        } else {
            ("sub", "ssub")
        };
        let t = if self.fits(&value.id) {
            // A counter proven not to overflow (`range_loop`).
            let t = self.tmp();
            self.ins(format!("{t} = {plain} nsw i64 {}, {d}", old.0));
            t
        } else {
            self.arith(plain, intr, &old.0, &d, value.span.start)
        };
        self.store_var(&a, K::Int, &V(t, Some(K::Int)));
        Some(V::none())
    }

    // ------------------------------------------------------------ Decimal

    fn dec_make(&mut self, c: &str, sc: &str) -> V {
        let (a, b) = (self.tmp(), self.tmp());
        self.ins(format!(
            "{a} = insertvalue {{ i128, i64 }} undef, i128 {c}, 0"
        ));
        self.ins(format!(
            "{b} = insertvalue {{ i128, i64 }} {a}, i64 {sc}, 1"
        ));
        V(b, Some(K::Dec))
    }

    fn dec_parts(&mut self, v: &V) -> (String, String) {
        let (c, sc) = (self.tmp(), self.tmp());
        self.ins(format!("{c} = extractvalue {{ i128, i64 }} {}, 0", v.0));
        self.ins(format!("{sc} = extractvalue {{ i128, i64 }} {}, 1", v.0));
        (c, sc)
    }

    /// `table[k]`: a 10^k or "fits" constant (see `generate`).
    fn dec_table(&mut self, table: &str, k: &str) -> String {
        let (p, x) = (self.tmp(), self.tmp());
        self.ins(format!(
            "{p} = getelementptr inbounds [39 x i128], ptr @{table}, i64 0, i64 {k}"
        ));
        self.ins(format!("{x} = load i128, ptr {p}, align 16"));
        x
    }

    /// `|c| < 10^38`.
    fn dec_in_range(&mut self, c: &str) -> String {
        let (t, ok) = (self.tmp(), self.tmp());
        self.ins(format!("{t} = add i128 {c}, {DEC_MAX}"));
        self.ins(format!("{ok} = icmp ule i128 {t}, {DEC_MAX2}"));
        ok
    }

    /// Both coefficients at the larger scale, as runtime/decimal.c's
    /// `align`: (a, b, scale, whether they fit in 38 digits). When they
    /// don't, a and b are meaningless.
    fn dec_align(
        &mut self,
        c1: &str,
        s1: &str,
        c2: &str,
        s2: &str,
    ) -> (String, String, String, String) {
        let sc = self.tmp();
        self.ins(format!(
            "{sc} = call i64 @llvm.smax.i64(i64 {s1}, i64 {s2})"
        ));
        let mut out = Vec::new();
        let mut oks = Vec::new();
        for (c, s0) in [(c1, s1), (c2, s2)] {
            let k = self.tmp();
            self.ins(format!("{k} = sub i64 {sc}, {s0}"));
            let f = self.dec_table("bx_pow10", &k);
            let lim = self.dec_table("bx_dec_fits", &k);
            let (m, ok, a) = (self.tmp(), self.tmp(), self.tmp());
            self.ins(format!(
                "{m} = call i128 @llvm.abs.i128(i128 {c}, i1 false)"
            ));
            self.ins(format!("{ok} = icmp ule i128 {m}, {lim}"));
            self.ins(format!("{a} = mul i128 {c}, {f}"));
            out.push(a);
            oks.push(ok);
        }
        let fits = self.tmp();
        self.ins(format!("{fits} = and i1 {}, {}", oks[0], oks[1]));
        (out[0].clone(), out[1].clone(), sc, fits)
    }

    /// Calls `f` (bx_dec_mul_v, bx_dec_div_v, ...) with a result cell;
    /// returns (its status, the cell).
    fn dec_call(&mut self, f: &str, args: &str) -> (String, String) {
        let cell = self.alloca(K::Dec);
        let rc = self.tmp();
        self.ins(format!("{rc} = call i64 @{f}({args}, ptr {cell}) nounwind"));
        (rc, cell)
    }

    fn dec_binary(&mut self, op: BinOp, lv: &V, rv: &V, at: usize) -> V {
        let (c1, s1) = self.dec_parts(lv);
        let (c2, s2) = self.dec_parts(rv);
        match op {
            BinOp::Add | BinOp::Sub => {
                // Both within 38 digits at the common scale, and the result
                // too: here. Else by the runtime, in 256 bits.
                let (a, b, sc, fits) = self.dec_align(&c1, &s1, &c2, &s2);
                let r = self.tmp();
                let ins = if op == BinOp::Add { "add" } else { "sub" };
                self.ins(format!("{r} = {ins} i128 {a}, {b}"));
                let inr = self.dec_in_range(&r);
                let (ok, wide) = (self.tmp(), self.tmp());
                self.ins(format!("{ok} = and i1 {fits}, {inr}"));
                self.ins(format!("{wide} = xor i1 {ok}, true"));
                // The scale is the larger one either way, so only the digits
                // come from two places: the next operation still knows it.
                let (sl, done) = (self.label("dsumslow"), self.label("dsumdone"));
                let res = self.tmp();
                let _ = writeln!(self.allocas, "  {res} = alloca i128");
                self.ins(format!("store i128 {r}, ptr {res}"));
                self.term(format!(
                    "br i1 {wide}, label %{sl}, label %{done}, !prof !0"
                ));
                self.start(&sl);
                let minus = (op == BinOp::Sub) as u8;
                let (rc, cell) = self.dec_call(
                    "bx_dec_sum_v",
                    &format!("i128 {c1}, i64 {s1}, i128 {c2}, i64 {s2}, i64 {minus}"),
                );
                let bad = self.tmp();
                self.ins(format!("{bad} = icmp eq i64 {rc}, 0"));
                self.check(&bad, DEC_OVERFLOW, at);
                let x = self.tmp();
                self.ins(format!("{x} = load i128, ptr {cell}"));
                self.ins(format!("store i128 {x}, ptr {res}"));
                self.br(&done);
                self.start(&done);
                let t = self.tmp();
                self.ins(format!("{t} = load i128, ptr {res}"));
                self.dec_make(&t, &sc)
            }
            BinOp::Mul => {
                // Both under 2^63: the product is exact in 128 bits. Else,
                // or past 38 digits, the runtime (which drops trailing zeros
                // while that makes it fit).
                let sc = self.tmp();
                self.ins(format!("{sc} = add i64 {s1}, {s2}"));
                let mut small = Vec::new();
                for c in [&c1, &c2] {
                    let (t, x, ok) = (self.tmp(), self.tmp(), self.tmp());
                    self.ins(format!("{t} = trunc i128 {c} to i64"));
                    self.ins(format!("{x} = sext i64 {t} to i128"));
                    self.ins(format!("{ok} = icmp eq i128 {x}, {c}"));
                    small.push(ok);
                }
                let p = self.tmp();
                self.ins(format!("{p} = mul i128 {c1}, {c2}"));
                let inr = self.dec_in_range(&p);
                let (sok, f1, f2, fast) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.ins(format!("{sok} = icmp sle i64 {sc}, 38"));
                self.ins(format!("{f1} = and i1 {}, {}", small[0], small[1]));
                self.ins(format!("{f2} = and i1 {f1}, {sok}"));
                self.ins(format!("{fast} = and i1 {f2}, {inr}"));
                let res = self.alloca(K::Dec);
                let (fl, sl, done) = (
                    self.label("dmul"),
                    self.label("dmulslow"),
                    self.label("dmuldone"),
                );
                self.term(format!("br i1 {fast}, label %{fl}, label %{sl}"));
                self.start(&fl);
                let v = self.dec_make(&p, &sc);
                self.ins(format!("store {{ i128, i64 }} {}, ptr {res}", v.0));
                self.br(&done);
                self.start(&sl);
                let (rc, cell) = self.dec_call(
                    "bx_dec_mul_v",
                    &format!("i128 {c1}, i64 {s1}, i128 {c2}, i64 {s2}"),
                );
                let bad = self.tmp();
                self.ins(format!("{bad} = icmp eq i64 {rc}, 0"));
                self.check(&bad, DEC_OVERFLOW, at);
                let x = self.tmp();
                self.ins(format!("{x} = load {{ i128, i64 }}, ptr {cell}"));
                self.ins(format!("store {{ i128, i64 }} {x}, ptr {res}"));
                self.br(&done);
                self.start(&done);
                let t = self.tmp();
                self.ins(format!("{t} = load {{ i128, i64 }}, ptr {res}"));
                V(t, Some(K::Dec))
            }
            BinOp::Div => {
                let (rc, cell) = self.dec_call(
                    "bx_dec_div_v",
                    &format!("i128 {c1}, i64 {s1}, i128 {c2}, i64 {s2}"),
                );
                let (z, bad) = (self.tmp(), self.tmp());
                self.ins(format!("{z} = icmp eq i64 {rc}, 2"));
                self.check(&z, "division by zero", at);
                self.ins(format!("{bad} = icmp eq i64 {rc}, 0"));
                self.check(&bad, DEC_OVERFLOW, at);
                let x = self.tmp();
                self.ins(format!("{x} = load {{ i128, i64 }}, ptr {cell}"));
                V(x, Some(K::Dec))
            }
            _ => {
                // Compared at a common scale; when that needs more than 38
                // digits, by the runtime (in 256 bits).
                let pred = match op {
                    BinOp::Eq => "eq",
                    BinOp::Ne => "ne",
                    BinOp::Lt => "slt",
                    BinOp::Le => "sle",
                    BinOp::Gt => "sgt",
                    _ => "sge",
                };
                let (a, b, _, fits) = self.dec_align(&c1, &s1, &c2, &s2);
                let res = self.alloca(K::Bool);
                let (fl, sl, done) = (
                    self.label("dcmp"),
                    self.label("dcmpslow"),
                    self.label("dcmpdone"),
                );
                self.term(format!("br i1 {fits}, label %{fl}, label %{sl}"));
                self.start(&fl);
                let t = self.tmp();
                self.ins(format!("{t} = icmp {pred} i128 {a}, {b}"));
                self.ins(format!("store i1 {t}, ptr {res}"));
                self.br(&done);
                self.start(&sl);
                let (c, t2) = (self.tmp(), self.tmp());
                self.ins(format!(
                    "{c} = call i64 @bx_dec_cmp_v(i128 {c1}, i64 {s1}, i128 {c2}, i64 {s2}) nounwind"
                ));
                self.ins(format!("{t2} = icmp {pred} i64 {c}, 0"));
                self.ins(format!("store i1 {t2}, ptr {res}"));
                self.br(&done);
                self.start(&done);
                let r = self.tmp();
                self.ins(format!("{r} = load i1, ptr {res}"));
                V(r, Some(K::Bool))
            }
        }
    }

    fn dec_method(&mut self, name: &str, mode: i64, x: &V, arg: Option<&V>, at: usize) -> V {
        if name == "to_decimal" {
            let c = self.tmp();
            self.ins(format!("{c} = sext i64 {} to i128", x.0));
            return self.dec_make(&c, "0");
        }
        let (c, sc) = self.dec_parts(x);
        match name {
            "places" => V(sc, Some(K::Int)),
            "abs" => {
                let m = self.tmp();
                self.ins(format!(
                    "{m} = call i128 @llvm.abs.i128(i128 {c}, i1 false)"
                ));
                self.dec_make(&m, &sc)
            }
            _ => {
                // Rounding to `places` decimals, 0 to 38 (runtime/decimal.c's
                // `round_to`, inline when the numbers fit in 64 bits).
                let p = arg.expect("places").0.clone();
                let (p0, pc) = (self.tmp(), self.tmp());
                self.ins(format!("{p0} = call i64 @llvm.smax.i64(i64 {p}, i64 0)"));
                self.ins(format!("{pc} = call i64 @llvm.smin.i64(i64 {p0}, i64 38)"));
                let res = self.alloca(K::Dec);
                let (pad, cut, fast, slow, done) = (
                    self.label("dpad"),
                    self.label("dcut"),
                    self.label("dround"),
                    self.label("droundslow"),
                    self.label("droundone"),
                );
                let ge = self.tmp();
                self.ins(format!("{ge} = icmp sge i64 {pc}, {sc}"));
                self.term(format!("br i1 {ge}, label %{pad}, label %{cut}"));
                // More places: padded with zeros.
                self.start(&pad);
                let k = self.tmp();
                self.ins(format!("{k} = sub i64 {pc}, {sc}"));
                let lim = self.dec_table("bx_dec_fits", &k);
                let f = self.dec_table("bx_pow10", &k);
                let (m, bad, r) = (self.tmp(), self.tmp(), self.tmp());
                self.ins(format!(
                    "{m} = call i128 @llvm.abs.i128(i128 {c}, i1 false)"
                ));
                self.ins(format!("{bad} = icmp ugt i128 {m}, {lim}"));
                self.check(&bad, DEC_OVERFLOW, at);
                self.ins(format!("{r} = mul nsw i128 {c}, {f}"));
                let v = self.dec_make(&r, &pc);
                self.ins(format!("store {{ i128, i64 }} {}, ptr {res}", v.0));
                self.br(&done);
                // Fewer: divided by 10^k, then rounded by the mode.
                self.start(&cut);
                let k = self.tmp();
                self.ins(format!("{k} = sub i64 {sc}, {pc}"));
                let f = self.dec_table("bx_pow10", &k);
                let (m, s1, s2, small) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.ins(format!(
                    "{m} = call i128 @llvm.abs.i128(i128 {c}, i1 false)"
                ));
                self.ins(format!("{s1} = icmp ult i128 {m}, 18446744073709551616"));
                self.ins(format!("{s2} = icmp ult i128 {f}, 18446744073709551616"));
                self.ins(format!("{small} = and i1 {s1}, {s2}"));
                self.term(format!("br i1 {small}, label %{fast}, label %{slow}"));
                self.start(&fast);
                let (m64, f64, q, r, half, neg, nz) = (
                    self.tmp(),
                    self.tmp(),
                    self.tmp(),
                    self.tmp(),
                    self.tmp(),
                    self.tmp(),
                    self.tmp(),
                );
                self.ins(format!("{m64} = trunc i128 {m} to i64"));
                self.ins(format!("{f64} = trunc i128 {f} to i64"));
                self.ins(format!("{q} = udiv i64 {m64}, {f64}"));
                self.ins(format!("{r} = urem i64 {m64}, {f64}"));
                self.ins(format!("{half} = sub i64 {f64}, {r}"));
                self.ins(format!("{neg} = icmp slt i128 {c}, 0"));
                self.ins(format!("{nz} = icmp ne i64 {r}, 0"));
                let up = self.tmp();
                match mode {
                    // r >= f - r: r * 2 >= f without overflowing.
                    0 => self.ins(format!("{up} = icmp uge i64 {r}, {half}")),
                    1 => {
                        let (gt, eq, odd, tie) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                        self.ins(format!("{gt} = icmp ugt i64 {r}, {half}"));
                        self.ins(format!("{eq} = icmp eq i64 {r}, {half}"));
                        self.ins(format!("{odd} = trunc i64 {q} to i1"));
                        self.ins(format!("{tie} = and i1 {eq}, {odd}"));
                        self.ins(format!("{up} = or i1 {gt}, {tie}"));
                    }
                    2 => self.ins(format!("{up} = and i1 false, false")),
                    3 => self.ins(format!("{up} = and i1 {neg}, {nz}")),
                    _ => {
                        let pos = self.tmp();
                        self.ins(format!("{pos} = xor i1 {neg}, true"));
                        self.ins(format!("{up} = and i1 {pos}, {nz}"));
                    }
                }
                let (u, q2, qw, mq, out) =
                    (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.ins(format!("{u} = zext i1 {up} to i64"));
                self.ins(format!("{q2} = add nuw i64 {q}, {u}"));
                self.ins(format!("{qw} = zext i64 {q2} to i128"));
                self.ins(format!("{mq} = sub nsw i128 0, {qw}"));
                self.ins(format!("{out} = select i1 {neg}, i128 {mq}, i128 {qw}"));
                let v = self.dec_make(&out, &pc);
                self.ins(format!("store {{ i128, i64 }} {}, ptr {res}", v.0));
                self.br(&done);
                self.start(&slow);
                let (rc, cell) = self.dec_call(
                    "bx_dec_round_v",
                    &format!("i128 {c}, i64 {sc}, i64 {pc}, i64 {mode}"),
                );
                let bad = self.tmp();
                self.ins(format!("{bad} = icmp eq i64 {rc}, 0"));
                self.check(&bad, DEC_OVERFLOW, at);
                let x = self.tmp();
                self.ins(format!("{x} = load {{ i128, i64 }}, ptr {cell}"));
                self.ins(format!("store {{ i128, i64 }} {x}, ptr {res}"));
                self.br(&done);
                self.start(&done);
                let t = self.tmp();
                self.ins(format!("{t} = load {{ i128, i64 }}, ptr {res}"));
                V(t, Some(K::Dec))
            }
        }
    }

    fn arith(&mut self, plain: &str, intr: &str, a: &str, b: &str, at: usize) -> String {
        let t = self.tmp();
        if !self.checks {
            // `--like-c`: as in C, the optimizer may assume no overflow
            // (better addressing and loop analysis); else it wraps.
            let nsw = if self.c_overflow { " nsw" } else { "" };
            self.ins(format!("{t} = {plain}{nsw} i64 {a}, {b}"));
            return t;
        }
        let r = self.tmp();
        self.ins(format!(
            "{r} = call {{ i64, i1 }} @llvm.{intr}.with.overflow.i64(i64 {a}, i64 {b})"
        ));
        let o = self.tmp();
        self.ins(format!("{o} = extractvalue {{ i64, i1 }} {r}, 1"));
        self.check(&o, "integer overflow", at);
        // The result is only used after the check, where it is known not
        // to have wrapped: say so (`nsw`), so LLVM can reason about it as
        // it does for C's signed math. That lets it tell `s[6 * j + 3]`
        // from `s[6 * i + 3]` and keep values in registers. LLVM folds this
        // and the intrinsic into one instruction.
        self.ins(format!("{t} = extractvalue {{ i64, i1 }} {r}, 0"));
        t
    }

    fn binary(&mut self, op: BinOp, l: &Expr, r: &Expr, e: &Expr) -> V {
        if matches!(op, BinOp::And | BinOp::Or) {
            // Short-circuit.
            let res = self.alloca(K::Bool);
            let lv = self.expr(l);
            self.ins(format!("store i1 {}, ptr {res}", lv.0));
            let rhs = self.label("rhs");
            let done = self.label("sc");
            if op == BinOp::And {
                self.term(format!("br i1 {}, label %{rhs}, label %{done}", lv.0));
            } else {
                self.term(format!("br i1 {}, label %{done}, label %{rhs}", lv.0));
            }
            self.start(&rhs);
            let rv = self.expr(r);
            if !self.terminated {
                self.ins(format!("store i1 {}, ptr {res}", rv.0));
            }
            self.start(&done);
            let t = self.tmp();
            self.ins(format!("{t} = load i1, ptr {res}"));
            return V(t, Some(K::Bool));
        }
        let lv = self.expr(l);
        let rv = self.expr(r);
        let (a, b) = (lv.0.clone(), rv.0.clone());
        if lv.1 == Some(K::Dec) {
            return self.dec_binary(op, &lv, &rv, e.span.start);
        }
        if lv.1 == Some(K::Float) {
            // IEEE 754, no fast-math flags: the same results, bit for bit,
            // as the native back end and the interpreter.
            let t = self.tmp();
            let (ins, k) = match op {
                BinOp::Add => ("fadd double", K::Float),
                BinOp::Sub => ("fsub double", K::Float),
                BinOp::Mul => ("fmul double", K::Float),
                BinOp::Div => ("fdiv double", K::Float),
                BinOp::Eq => ("fcmp oeq double", K::Bool),
                BinOp::Ne => ("fcmp une double", K::Bool),
                BinOp::Lt => ("fcmp olt double", K::Bool),
                BinOp::Le => ("fcmp ole double", K::Bool),
                BinOp::Gt => ("fcmp ogt double", K::Bool),
                BinOp::Ge => ("fcmp oge double", K::Bool),
                _ => unreachable!("checked: no % on Float"),
            };
            self.ins(format!("{t} = {ins} {a}, {b}"));
            return V(t, Some(k));
        }
        let at = e.span.start;
        let int = |s: String| V(s, Some(K::Int));
        match op {
            // `+%`, `-%`, `*%`: wrap around, so no check and no `nsw`.
            BinOp::WrapAdd | BinOp::WrapSub | BinOp::WrapMul => {
                let t = self.tmp();
                let ins = match op {
                    BinOp::WrapAdd => "add",
                    BinOp::WrapSub => "sub",
                    _ => "mul",
                };
                self.ins(format!("{t} = {ins} i64 {a}, {b}"));
                int(t)
            }
            BinOp::Add if self.tally.contains(&e.id) => {
                // A tally list's `+ 1`: see `tally_ids`.
                let t = self.tmp();
                self.ins(format!("{t} = add i64 {a}, {b}"));
                int(t)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul if self.fits(&e.id) => {
                // Part of an index proven in bounds before the loop: can't overflow.
                let t = self.tmp();
                let ins = match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    _ => "mul",
                };
                self.ins(format!("{t} = {ins} nsw i64 {a}, {b}"));
                int(t)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul if self.cannot_overflow(op, l, r) => {
                // Both sides are known small and not negative (`value_bits`),
                // so the result fits: no check needed.
                let t = self.tmp();
                let ins = match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    _ => "mul",
                };
                self.ins(format!("{t} = {ins} nsw i64 {a}, {b}"));
                int(t)
            }
            BinOp::Add => int(self.arith("add", "sadd", &a, &b, at)),
            BinOp::Sub => int(self.arith("sub", "ssub", &a, &b, at)),
            BinOp::Mul => int(self.arith("mul", "smul", &a, &b, at)),
            BinOp::Div | BinOp::Rem
                if expr_bits(l, &self.bits, self.proofs) < 64
                    && expr_bits(r, &self.bits, self.proofs) < 64 =>
            {
                int(self.divide_unsigned(op, &a, &b, at))
            }
            BinOp::Div | BinOp::Rem => int(self.divide(op, &a, &b, at)),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cc = match op {
                    BinOp::Eq => "eq",
                    BinOp::Ne => "ne",
                    BinOp::Lt => "slt",
                    BinOp::Le => "sle",
                    BinOp::Gt => "sgt",
                    _ => "sge",
                };
                let ty = if lv.1 == Some(K::Bool) { "i1" } else { "i64" };
                let t = self.tmp();
                self.ins(format!("{t} = icmp {cc} {ty} {a}, {b}"));
                V(t, Some(K::Bool))
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                let ins = match op {
                    BinOp::BitAnd => "and",
                    BinOp::BitOr => "or",
                    _ => "xor",
                };
                let t = self.tmp();
                self.ins(format!("{t} = {ins} i64 {a}, {b}"));
                int(t)
            }
            BinOp::Shl | BinOp::Shr => {
                let ins = if op == BinOp::Shl { "shl" } else { "ashr" };
                // A shift by 64 or more is undefined in LLVM: a constant was
                // checked to be 0 to 63; otherwise it's checked here, or
                // masked as the processor does when unchecked.
                let n = if matches!(r.kind, ExprKind::Int(_)) {
                    b
                } else if self.checks {
                    let bad = self.tmp();
                    self.ins(format!("{bad} = icmp ugt i64 {b}, 63"));
                    self.check(&bad, "shift out of range", at);
                    b
                } else {
                    let m = self.tmp();
                    self.ins(format!("{m} = and i64 {b}, 63"));
                    m
                };
                let t = self.tmp();
                self.ins(format!("{t} = {ins} i64 {a}, {n}"));
                int(t)
            }
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }

    /// Whether `l op r` can't overflow, by the bits both sides can need:
    /// a sum needs one more than the larger, a product their total, and a
    /// difference of two values that aren't negative always fits.
    fn cannot_overflow(&self, op: BinOp, l: &Expr, r: &Expr) -> bool {
        let (a, b) = (
            expr_bits(l, &self.bits, self.proofs),
            expr_bits(r, &self.bits, self.proofs),
        );
        a < 64
            && b < 64
            && match op {
                BinOp::Add => a.max(b) < 63,
                BinOp::Mul => a + b <= 63,
                _ => true,
            }
    }

    /// Division and remainder of two values known never to be negative
    /// (see `value_bits`): unsigned, which LLVM turns into shifts and masks
    /// for powers of two. Only a zero divisor needs checking.
    fn divide_unsigned(&mut self, op: BinOp, a: &str, b: &str, at: usize) -> String {
        let z = self.tmp();
        self.ins(format!("{z} = icmp eq i64 {b}, 0"));
        self.check(&z, "division by zero", at);
        let q = self.tmp();
        let ins = if op == BinOp::Rem { "urem" } else { "udiv" };
        self.ins(format!("{q} = {ins} i64 {a}, {b}"));
        q
    }

    /// Division and remainder, never undefined in LLVM: a zero divisor
    /// panics, and a divisor of -1 is replaced by 1 before the hardware
    /// divide (Int.MIN / -1 is undefined in LLVM). Int.MIN / -1 panics when
    /// checked and wraps when not; x % -1 is 0, as in BinX's own back end.
    fn divide(&mut self, op: BinOp, a: &str, b: &str, at: usize) -> String {
        let z = self.tmp();
        self.ins(format!("{z} = icmp eq i64 {b}, 0"));
        self.check(&z, "division by zero", at);
        let m1 = self.tmp();
        self.ins(format!("{m1} = icmp eq i64 {b}, -1"));
        if op == BinOp::Div && self.checks {
            let (amin, both) = (self.tmp(), self.tmp());
            self.ins(format!("{amin} = icmp eq i64 {a}, -9223372036854775808"));
            self.ins(format!("{both} = and i1 {m1}, {amin}"));
            self.check(&both, "integer overflow", at);
        }
        let d = self.tmp();
        self.ins(format!("{d} = select i1 {m1}, i64 1, i64 {b}"));
        let q = self.tmp();
        if op == BinOp::Rem {
            // a % 1 == 0 == a % -1
            self.ins(format!("{q} = srem i64 {a}, {d}"));
            return q;
        }
        self.ins(format!("{q} = sdiv i64 {a}, {d}"));
        // a / -1 = -a (wrapping; Int.MIN already panicked when checked).
        let (neg, t) = (self.tmp(), self.tmp());
        self.ins(format!("{neg} = sub i64 0, {a}"));
        self.ins(format!("{t} = select i1 {m1}, i64 {neg}, i64 {q}"));
        t
    }

    fn call(&mut self, e: &Expr, recv: Option<&Expr>, args: &[Arg]) -> V {
        let Some(Callee::Func { sym, ufcs, ext }) = &self.chk.callees[e.id] else {
            unreachable!("checked by Scan")
        };
        if let Some((_, lines, float)) = bit_extern(sym) {
            let mut names: Vec<(String, String)> = Vec::new();
            for (a, name) in args.iter().zip(["%A", "%B"]) {
                names.push((name.to_string(), self.expr(&a.value).0));
            }
            let mut last = String::new();
            for (i, line) in lines.iter().enumerate() {
                let line = names
                    .iter()
                    .fold(line.to_string(), |l, (n, v)| l.replace(n, v));
                last = self.tmp();
                self.ins(format!("{last} = {line}"));
                names.push((format!("%{i}"), last.clone()));
            }
            return V(last, Some(if *float { K::Float } else { K::Int }));
        }
        if *ext {
            let (_, libm, _) = math_extern(sym).expect("checked by Scan");
            let vals: Vec<String> = args
                .iter()
                .map(|a| format!("double {}", self.expr(&a.value).0))
                .collect();
            let t = self.tmp();
            self.ins(format!(
                "{t} = call double @{libm}({}) nounwind",
                vals.join(", ")
            ));
            return V(t, Some(K::Float));
        }
        let mut vals = Vec::new();
        let receiver = recv.filter(|_| *ufcs);
        for a in receiver.into_iter().chain(args.iter().map(|a| &a.value)) {
            // Lists are passed borrowed.
            let v = self.value(a);
            let k = v.1.expect("argument value");
            let x = self.to_abi(&v, k);
            vals.push(format!("{} {x}", k.abi()));
        }
        let ret = self.sigs[sym];
        let t = self.tmp();
        let ty = ret.map_or("i64", K::abi);
        self.ins(format!(
            "{t} = call {ty} @{}({})",
            llvm_name(sym),
            vals.join(", ")
        ));
        match ret {
            Some(k) => self.from_abi(&t, k),
            None => V::none(),
        }
    }

    /// Where an `if` or `match` stores its value, if it has one.
    fn result_slot(&mut self, e: &Expr) -> Option<(String, K)> {
        match self.kind(e) {
            Some(k @ (K::Int | K::Bool | K::Float | K::Dec)) => Some((self.alloca(k), k)),
            _ => None,
        }
    }

    fn store_result(&mut self, slot: &Option<(String, K)>, v: V) {
        if let (Some((a, k)), false) = (slot, self.terminated) {
            if v.1.is_some() {
                self.ins(format!("store {} {}, ptr {a}", k.slot(), v.0));
            }
        }
    }

    fn load_result(&mut self, slot: Option<(String, K)>) -> V {
        match slot {
            Some((a, k)) => {
                let t = self.tmp();
                self.ins(format!("{t} = load {}, ptr {a}", k.slot()));
                V(t, Some(k))
            }
            None => V::none(),
        }
    }

    fn if_expr(&mut self, e: &Expr, cond: &Expr, then: &Block, els: Option<&Block>) -> V {
        if let Some(v) = self.counted_if(cond, then, els) {
            return v;
        }
        let slot = self.result_slot(e);
        let c = self.expr(cond);
        let (tl, el, end) = (self.label("then"), self.label("else"), self.label("endif"));
        self.term(format!("br i1 {}, label %{tl}, label %{el}", c.0));
        self.start(&tl);
        let v = self.block(then, slot.is_some());
        self.store_result(&slot, v);
        self.br(&end);
        self.terminated = true;
        self.start(&el);
        if let Some(b) = els {
            let v = self.block(b, slot.is_some());
            self.store_result(&slot, v);
        }
        self.start(&end);
        self.load_result(slot)
    }

    /// `x.to_int()`, toward zero: goes on with the Int, or at the label it
    /// gives when `x` has none (NaN, an infinity, or outside Int's range:
    /// the test of runtime/float.c's bx_float_to_int).
    fn float_to_int(&mut self, x: &Expr) -> (V, String) {
        let v = self.expr(x).0;
        let (lo, hi, ok, n) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        let (some, none) = (self.label("some"), self.label("none"));
        // -2^63 and 2^63, the first number too large.
        self.ins(format!("{lo} = fcmp oge double {v}, 0xC3E0000000000000"));
        self.ins(format!("{hi} = fcmp olt double {v}, 0x43E0000000000000"));
        self.ins(format!("{ok} = and i1 {lo}, {hi}"));
        self.term(format!("br i1 {ok}, label %{some}, label %{none}"));
        self.start(&some);
        self.ins(format!("{n} = fptosi double {v} to i64"));
        (V(n, Some(K::Int)), none)
    }

    /// `match x.to_int() { some(n) -> ...  none -> ... }`: the first arm
    /// that takes a number, and the first that takes none.
    fn match_to_int(&mut self, e: &Expr, x: &Expr, arms: &[Arm]) -> V {
        let slot = self.result_slot(e);
        let (n, none) = self.float_to_int(x);
        let end = self.label("mend");
        let takes = |some: bool| {
            arms.iter().find(|a| match a.pat {
                Pattern::Wildcard => true,
                Pattern::Some(_) => some,
                _ => !some,
            })
        };

        let arm = takes(true).expect("checked: every value has an arm");
        self.scopes.push(HashMap::new());
        if let Pattern::Some(name) = &arm.pat {
            let a = self.alloca(K::Int);
            self.store_var(&a, K::Int, &n);
            let names = self.scopes.last_mut().unwrap();
            names.insert(name.clone(), (a, K::Int));
        }
        let v = self.block(&arm.body, slot.is_some());
        self.scopes.pop();
        self.store_result(&slot, v);
        self.br(&end);
        self.terminated = true;

        self.start(&none);
        let arm = takes(false).expect("checked: every value has an arm");
        let v = self.block(&arm.body, slot.is_some());
        self.store_result(&slot, v);
        self.start(&end);
        self.load_result(slot)
    }

    fn match_expr(&mut self, e: &Expr, scrut: &Expr, arms: &[Arm]) -> V {
        let slot = self.result_slot(e);
        let sv = self.expr(scrut);
        let ty = if sv.1 == Some(K::Bool) { "i1" } else { "i64" };
        let s = sv.0.clone();
        let end = self.label("mend");
        for arm in arms {
            let body = self.label("arm");
            let next = self.label("next");
            let pat = match &arm.pat {
                Pattern::Int(v) => Some(v.to_string()),
                Pattern::Bool(b) => Some(b.to_string()),
                Pattern::Wildcard => None,
                _ => unreachable!("checked by Scan"),
            };
            match pat {
                Some(p) => {
                    let c = self.tmp();
                    self.ins(format!("{c} = icmp eq {ty} {s}, {p}"));
                    self.term(format!("br i1 {c}, label %{body}, label %{next}"));
                }
                None => self.term(format!("br label %{body}")),
            }
            self.start(&body);
            let v = self.block(&arm.body, slot.is_some());
            self.store_result(&slot, v);
            self.br(&end);
            self.terminated = true;
            self.start(&next);
        }
        // The checker made sure every value has an arm.
        self.term("unreachable");
        self.start(&end);
        self.load_result(slot)
    }
}

/// Does the function create lists it must release: any list literal, or
/// a list variable (which holds a literal or another compute function's
/// result)? Then it records the registry depth on entry.
fn owns_lists(chk: &Checked, b: &Block) -> bool {
    fn expr(chk: &Checked, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::List(_) => true,
            ExprKind::Unary(_, x) => expr(chk, x),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) => expr(chk, l) || expr(chk, r),
            ExprKind::Index { index, .. } => expr(chk, index),
            ExprKind::Call { args, .. } => args.iter().any(|a| expr(chk, &a.value)),
            ExprKind::Method { recv, args, .. } => {
                matches!(chk.callees[e.id], Some(Callee::ListFilled))
                    || expr(chk, recv)
                    || args.iter().any(|a| expr(chk, &a.value))
            }
            ExprKind::If { cond, then, els } => {
                expr(chk, cond)
                    || owns_lists(chk, then)
                    || els.as_ref().is_some_and(|b| owns_lists(chk, b))
            }
            ExprKind::Match { scrut, arms } => {
                expr(chk, scrut) || arms.iter().any(|a| owns_lists(chk, &a.body))
            }
            _ => false,
        }
    }
    b.iter().any(|s| match &s.kind {
        StmtKind::Let { value, ty, .. } => {
            matches!(ty, Some(TypeExpr::List(..)))
                || matches!(chk.types[value.id], Type::List(_))
                || expr(chk, value)
        }
        StmtKind::Assign { target, value } => expr(chk, target) || expr(chk, value),
        StmtKind::While { cond, body } => expr(chk, cond) || owns_lists(chk, body),
        StmtKind::For { iter, body, .. } => {
            let it = match iter {
                ForIter::Range(a, z) => expr(chk, a) || expr(chk, z),
                ForIter::List(l) => expr(chk, l),
            };
            it || owns_lists(chk, body)
        }
        StmtKind::Return(Some(e)) | StmtKind::Expr(e) => expr(chk, e),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    /// Which functions of `src` have at least one tally `+ 1` (see
    /// `tally_ids`), by name.
    fn tallied(src: &str) -> Vec<String> {
        let l = crate::frontend::load("t.bx", src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        let mut v: Vec<String> = l
            .prog
            .funcs
            .iter()
            .filter(|f| !super::tally_ids(f, &l.checked).is_empty())
            .map(|f| f.name.clone())
            .collect();
        v.sort();
        v
    }

    fn with(body: &str) -> String {
        format!("fn f(xs: List[Int]) -> Int {{\n{body}\n}}\n\nfn main() {{\n  print(f([1, 2, 3]))\n}}\n")
    }

    #[test]
    fn a_sign_changed_after_a_multiply_add_stays_apart() {
        let sum = "  %t1 = call double @llvm.fma.f64(double %a, double %b, double %c)\n";
        let minus = "  %t2 = fneg double %t1\n  ret double %t2\n";
        let out = super::signs_kept(&format!("{sum}{minus}"));
        assert!(!out.contains("fneg"), "{out}");
        assert!(
            out.contains("  %t2.n = bitcast double %t1 to i64\n"),
            "{out}"
        );
        assert!(
            out.contains("  %t2 = bitcast i64 %t2.x to double\n  ret double %t2\n"),
            "{out}"
        );
        // `x * -1.0` and `x / -1.0` are the same for LLVM, and `-1.0 / x` isn't.
        for (line, kept) in [
            ("fmul double %t1, -1.0", true),
            ("fmul double 0xBFF0000000000000, %t1", true),
            ("fdiv double %t1, -1.0", true),
            ("fdiv double -1.0, %t1", false),
            ("fmul double %t1, -2.0", false),
        ] {
            let out = super::signs_kept(&format!("{sum}  %t2 = {line}\n"));
            assert_eq!(
                out.contains("  %t2.n = bitcast double %t1 to i64\n"),
                kept,
                "{out}"
            );
            assert_eq!(out.contains(line), !kept, "{out}");
        }
        assert_eq!(super::signs_kept(minus), minus);
        assert_eq!(super::signs_kept(sum), sum);
    }

    #[test]
    fn a_function_with_a_multiply_add_is_there_twice() {
        let funcs = "\
define double @bxl_step(double %p0, ptr noalias %p1) #1 {
entry:
  %t0 = call double @llvm.fma.f64(double %p0, double 1.0, double 2.0)
  ret double %t0
}

define available_externally double @bxl_far(double %p0) #1 {
entry:
  %t0 = call double @llvm.fma.f64(double %p0, double 1.0, double 2.0)
  ret double %t0
}

define i64 @bxl_loop(i64 %p0) #0 {
entry:
  %t0 = call double @bxl_step(double 1.0, ptr null)
  %t1 = call double @bxl_stepped(double 1.0)
  ret i64 0
}

define double @bxl_stepped(double %p0) #2 {
entry:
  ret double %p0
}

declare i64 @bxl_other(i64)
";
        let out = super::two_ways(funcs);
        let has = |line: &str| assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        has("define internal double @bxl_step.fused(double %p0, ptr noalias %p1) #11 {");
        has("define internal double @bxl_step.steps(double %p0, ptr noalias %p1) #1 {");
        has("define double @bxl_step(double %p0, ptr noalias %p1) #1 {");
        has("  %a = tail call double @bxl_step.fused(double %p0, ptr noalias %p1)");
        // Another piece has the function itself; what it calls is here.
        has("define internal double @bxl_far.fused(double %p0) #11 {");
        has("define available_externally double @bxl_far(double %p0) #1 {");
        // One that gets it inlined is there twice too, and has chosen already.
        has("define internal i64 @bxl_loop.fused(i64 %p0) #10 {");
        has("  %t0 = call double @bxl_step.fused(double 1.0, ptr null)");
        has("  %t0 = call double @bxl_step.steps(double 1.0, ptr null)");
        has("  %t1 = call double @bxl_stepped(double 1.0)");
        assert!(!out.contains("bxl_stepped.") && out.contains("declare i64 @bxl_other(i64)"));

        // Without one, nothing changes.
        let none = "define i64 @bxl_a() #0 {\nentry:\n  ret i64 0\n}\n\n";
        assert_eq!(super::two_ways(none), none);
    }

    #[test]
    fn tally_lists() {
        // Each way of adding 1, and reads of every kind.
        let ok = with(
            "  var c = List.filled(8, 0)
  for x in xs {
    c[x] += 1
    c[x]++
    c[x] = c[x + 1] + 1
    c[x] = 1 + c[x]
  }
  var t = c.len()
  for v in c {
    t += v
  }
  t + c[0]",
        );
        assert_eq!(tallied(&ok), ["f"]);
        // A start up to 2^32 is fine.
        assert_eq!(
            tallied(&with(
                "  var c = List.filled(8, 4294967296)\n  c[xs[0]] += 1\n  c[0]"
            )),
            ["f"]
        );
    }

    #[test]
    fn not_tally_lists() {
        for body in [
            // Starts too high, or isn't `List.filled` of a literal.
            "  var c = List.filled(8, 4294967297)\n  c[xs[0]] += 1\n  c[0]",
            "  var c = List.filled(8, xs[0])\n  c[xs[0]] += 1\n  c[0]",
            "  var c = xs\n  c[0] += 1\n  c[0]",
            // An item set to a value of its own.
            "  var c = List.filled(8, 0)\n  c[1] = 5\n  c[xs[0]] += 1\n  c[0]",
            // Grows by more than 1, or goes down.
            "  var c = List.filled(8, 0)\n  c[xs[0]] += 2\n  c[0]",
            "  var c = List.filled(8, 0)\n  c[xs[0]] += 1\n  c[1] -= 1\n  c[0]",
            "  var c = List.filled(8, 0)\n  c[xs[0]] = c[1] + xs[0]\n  c[0]",
            // Assigned as a whole, or changed by a method.
            "  var c = List.filled(8, 0)\n  c[xs[0]] += 1\n  c = xs\n  c[0]",
            "  var c = List.filled(8, 0)\n  c[xs[0]] += 1\n  c.push(9223372036854775807)\n  c[0]",
            // Another variable of the same name: not the same list.
            "  var c = List.filled(8, 0)\n  for c in xs {\n    print(\"{c}\")\n  }\n  c[0] += 1\n  c[0]",
        ] {
            assert!(tallied(&with(body)).is_empty(), "taken as a tally list:\n{body}");
        }
        // A parameter: its items come from the caller.
        let src = "fn f(c: List[Int]) -> Int {\n  var d = c\n  d[0] += 1\n  d[0]\n}\n\nfn main() {\n  print(f([1]))\n}\n";
        assert!(tallied(src).is_empty());
    }
}

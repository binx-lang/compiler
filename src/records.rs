//! `for rec in b.records(size) { ... }`, read in place.
//!
//! `b.records(size)` means a list of `size`-byte `Bytes`, one per whole
//! record (`bx_bytes_records`). Built as written, a loop over it copies every
//! record. This pass rewrites the loop, after the program has been checked,
//! into ordinary BinX that reads the buffer where it is, as Rust's
//! `chunks_exact` does:
//!
//! ```text
//! let $rb = b                     # the buffer, once
//! let $rs = size
//! let $rn = if $rs < 1 { $rb.records($rs).len() } else { $rb.len() / $rs }
//! for $ri in 0..$rn {
//!   let $ra = $ri * $rs           # where this record starts
//!   ... body, with `rec` replaced ...
//! }
//! ```
//!
//! The record (`$rb`, `$ra`, `$rs`: buffer, start, size) is a *view*. In the
//! body, `rec.byte(i)` (and every fixed-width read) becomes
//!
//! ```text
//! if i >= 0 and i <= $rs - 1 { $rb.byte($ra + i) } else { $rb.$oob_byte(i, $rs) }
//! ```
//!
//! and `rec.len()` becomes `$rs`. A function that `rec` is passed to, like
//! `cobol.packed(rec, 10, 8)`, gets a copy that takes the view instead (its
//! parameter becomes three), made the same way. The `else` branch only runs
//! when the read is outside the record: `$oob_byte` (`$oob_read` for the
//! wider reads) stops the program with exactly the error, at exactly the
//! place, that a copy of the record would give: nothing a program can see
//! changes.
//!
//! When `rec` is used any other way (printed, stored, sliced, passed to C),
//! the loop instead starts each record with `let rec = $rb.slice($ra, $ra +
//! $rs)`, a real copy, and leaves the body alone.
//!
//! Proven by construction, and listed in `proven` for the back ends: with
//! `0 <= $ri < $rn = len / $rs`, a record ends inside the buffer
//! (`$ra + $rs <= len`), so `$ri * $rs`, `$ra + $rs` and, under the guard,
//! `$ra + i` can't overflow and `$rb.byte($ra + i)` is in bounds. A view is
//! only ever made by such a loop and passed on unchanged, so the same holds
//! inside the copied functions.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{Callee, Checked, Type, ViewGuard, BYTES_METHODS};
use crate::diag::Span;

/// Rewrites every `for rec in b.records(n)` loop. Returns the expressions
/// proven safe (no overflow or bounds check needed), or `None` when the
/// program has no such loop (then nothing changed).
pub fn lower(
    prog: &mut Program,
    checked: &Checked,
    next_id: &mut usize,
) -> Option<(HashSet<usize>, HashMap<usize, ViewGuard>)> {
    let mut l = Lower {
        checked,
        next_id: *next_id,
        proven: HashSet::new(),
        guards: HashMap::new(),
        count: 0,
        orig: prog.funcs.clone(),
        syms: HashMap::new(),
        can: HashMap::new(),
        found: Vec::new(),
        made: HashMap::new(),
        new_funcs: Vec::new(),
        changed: false,
        consts: HashMap::new(),
    };
    for (i, f) in prog.funcs.iter().enumerate() {
        if !f.is_extern {
            l.syms
                .insert(crate::check::symbol(&f.module, &f.name, false), i);
        }
    }
    for f in prog.funcs.iter_mut() {
        l.consts = consts(f);
        l.block(&mut f.body);
    }
    if !l.changed {
        return None;
    }
    prog.funcs.append(&mut l.new_funcs);
    *next_id = l.next_id;
    Some((l.proven, l.guards))
}

/// The name to show for function `name` in messages, as its author would say it: a copy
/// that takes a view (`packed$r3`) is the function it was made from, a function without a
/// name (`main$closure1`) the one it's written in, and a method (`Order$total`) is
/// `Order.total`. Empty for what the compiler wrote itself (`$list0`, a `filter`): then
/// whoever called it is named.
pub fn shown_name(name: &str) -> String {
    let name = match name.rsplit_once("$r") {
        Some((base, k)) if !k.is_empty() && k.bytes().all(|c| c.is_ascii_digit()) => base,
        _ => name,
    };
    let name = name.split("$closure").next().unwrap_or(name);
    if name.starts_with('$') {
        return String::new();
    }
    name.replace('$', ".")
}

/// A record seen in place: the names of its buffer, start and size.
#[derive(Clone)]
struct View {
    buf: String,
    at: String,
    size: String,
}

struct Lower<'a> {
    checked: &'a Checked,
    next_id: usize,
    proven: HashSet<usize>,
    guards: HashMap<usize, ViewGuard>,
    /// Numbers the names this pass makes.
    count: usize,
    /// The functions as checked (their expression ids are the checker's).
    orig: Vec<Func>,
    /// Function symbol -> index in `orig`.
    syms: HashMap<String, usize>,
    /// (function, parameter) -> can that `Bytes` parameter take a view?
    can: HashMap<(usize, usize), bool>,
    /// Those that can, in the order they were found.
    found: Vec<(usize, usize)>,
    /// (function, parameter) -> the name of its copy that takes a view.
    made: HashMap<(usize, usize), String>,
    new_funcs: Vec<Func>,
    changed: bool,
    /// In the function being lowered: names that are always one number
    /// (`let size = 100`, declared once).
    consts: HashMap<String, i64>,
}

/// The names in `f` that are always the same number: an immutable `let`
/// of a number literal, the only thing in `f` with that name.
fn consts(f: &Func) -> HashMap<String, i64> {
    // Every name bound anywhere in the function, counted once per binding;
    // a name bound exactly once, by `let` to a whole number, is a constant.
    // Each block is visited once (no copies), so nesting costs nothing extra.
    type Seen = HashMap<String, (usize, Option<i64>)>;
    let mut seen: Seen = HashMap::new();
    for p in &f.params {
        seen.insert(p.name.clone(), (1, None));
    }
    fn name(seen: &mut Seen, n: &str, v: Option<i64>) {
        let e = seen.entry(n.to_string()).or_insert((0, None));
        e.0 += 1;
        e.1 = v;
    }
    fn block(b: &Block, seen: &mut Seen) {
        for s in b {
            match &s.kind {
                StmtKind::Let {
                    name: n,
                    mutable,
                    value,
                    ..
                } => {
                    match value.kind {
                        ExprKind::Int(v) if !mutable => name(seen, n, Some(v)),
                        _ => name(seen, n, None),
                    }
                    expr(value, seen);
                }
                StmtKind::Spawn(value) | StmtKind::Expr(value) => expr(value, seen),
                StmtKind::Return(v) => {
                    if let Some(v) = v {
                        expr(v, seen);
                    }
                }
                StmtKind::Assign { target, value } => {
                    expr(target, seen);
                    expr(value, seen);
                }
                StmtKind::While { cond, body } => {
                    expr(cond, seen);
                    block(body, seen);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    name(seen, var, None);
                    match iter {
                        ForIter::List(x) => expr(x, seen),
                        ForIter::Range(a, b) => {
                            expr(a, seen);
                            expr(b, seen);
                        }
                    }
                    block(body, seen);
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    fn expr(e: &Expr, seen: &mut Seen) {
        match &e.kind {
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        expr(x, seen);
                    }
                }
            }
            ExprKind::List(items) => items.iter().for_each(|x| expr(x, seen)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    expr(k, seen);
                    expr(v, seen);
                }
            }
            ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) => expr(x, seen),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                expr(l, seen);
                expr(r, seen);
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|a| expr(&a.value, seen)),
            ExprKind::Method { recv, args, .. } => {
                expr(recv, seen);
                args.iter().for_each(|a| expr(&a.value, seen));
            }
            ExprKind::Field { base, .. } => expr(base, seen),
            ExprKind::Index { base, index } => {
                expr(base, seen);
                expr(index, seen);
            }
            ExprKind::If { cond, then, els } => {
                expr(cond, seen);
                block(then, seen);
                if let Some(b) = els {
                    block(b, seen);
                }
            }
            ExprKind::Match { scrut, arms } => {
                expr(scrut, seen);
                for a in arms {
                    for n in a.pat.binds() {
                        name(seen, n, None);
                    }
                    block(&a.body, seen);
                }
            }
            ExprKind::Catch {
                value, bind, body, ..
            } => {
                expr(value, seen);
                if let Some((n, _)) = bind {
                    name(seen, n, None);
                }
                block(body, seen);
            }
            _ => {}
        }
    }
    block(&f.body, &mut seen);
    seen.into_iter()
        .filter_map(|(n, (count, v))| (count == 1).then_some(v).flatten().map(|v| (n, v)))
        .collect()
}

/// The fixed-width reads (`byte`, `int32_be`, ...): (width).
fn read_width(name: &str) -> Option<usize> {
    if name == "byte" {
        return Some(1);
    }
    crate::interp::fixed_read(name).map(|(w, _, _)| w)
}

fn mentions(e: &Expr, name: &str) -> bool {
    let mut found = false;
    let mut c = e.clone();
    walk_mut(&mut c, &mut |x| {
        if matches!(&x.kind, ExprKind::Var(v) if v == name) {
            found = true;
        }
    });
    found
}

impl Lower<'_> {
    fn node(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.next_id;
        self.next_id += 1;
        Expr { id, kind, span }
    }

    fn var(&mut self, name: &str, span: Span) -> Expr {
        self.node(ExprKind::Var(name.to_string()), span)
    }

    fn int(&mut self, n: i64, span: Span) -> Expr {
        self.node(ExprKind::Int(n), span)
    }

    fn bin(&mut self, op: BinOp, a: Expr, b: Expr, span: Span) -> Expr {
        self.node(ExprKind::Binary(op, Box::new(a), Box::new(b)), span)
    }

    /// `a op b`, proven not to overflow.
    fn safe_bin(&mut self, op: BinOp, a: Expr, b: Expr, span: Span) -> Expr {
        let e = self.bin(op, a, b, span);
        self.proven.insert(e.id);
        e
    }

    fn method(&mut self, recv: Expr, name: &str, args: Vec<Expr>, span: Span) -> Expr {
        let args = args
            .into_iter()
            .map(|value| Arg { name: None, value })
            .collect();
        self.node(
            ExprKind::Method {
                recv: Box::new(recv),
                name: name.to_string(),
                name_span: span,
                args,
            },
            span,
        )
    }

    fn stmt(kind: StmtKind, span: Span) -> Stmt {
        Stmt { kind, span }
    }

    fn let_(&mut self, name: &str, value: Expr, span: Span) -> Stmt {
        Self::stmt(
            StmtKind::Let {
                name: name.to_string(),
                name_span: span,
                mutable: false,
                ty: None,
                value,
            },
            span,
        )
    }

    /// A copy of `e` with new ids (it is checked again).
    fn fresh(&mut self, e: &Expr) -> Expr {
        let mut c = e.clone();
        let mut renumber = |x: &mut Expr| {
            x.id = self.next_id;
            self.next_id += 1;
        };
        walk_mut(&mut c, &mut renumber);
        c
    }

    /// An index that can be evaluated twice: numbers, variables, lengths
    /// and arithmetic.
    fn pure(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Var(_) => true,
            ExprKind::Unary(_, x) => self.pure(x),
            ExprKind::Binary(_, a, b) => self.pure(a) && self.pure(b),
            ExprKind::Method { recv, args, .. } => {
                args.is_empty()
                    && matches!(recv.kind, ExprKind::Var(_))
                    && matches!(self.callee(e.id), Some(Callee::Len))
            }
            _ => false,
        }
    }

    fn callee(&self, id: usize) -> Option<&Callee> {
        self.checked.callees.get(id).and_then(|c| c.as_ref())
    }

    /// Is `e` a `b.records(n)` on a `Bytes`?
    fn is_records(&self, e: &Expr) -> bool {
        let ExprKind::Method {
            recv, name, args, ..
        } = &e.kind
        else {
            return false;
        };
        name == "records"
            && args.len() == 1
            && matches!(self.checked.types.get(recv.id), Some(Type::Bytes))
            && matches!(self.callee(e.id), Some(Callee::BytesMethod(i)) if BYTES_METHODS[*i].name == "records")
    }

    // ------------------------------------------------------------ finding loops

    fn block(&mut self, b: &mut Block) {
        let mut out = Vec::with_capacity(b.len());
        for mut s in std::mem::take(b) {
            let is_loop = matches!(&s.kind, StmtKind::For { iter: ForIter::List(x), .. } if self.is_records(x));
            if is_loop {
                let StmtKind::For {
                    var,
                    var_span,
                    iter: ForIter::List(x),
                    body,
                } = s.kind
                else {
                    unreachable!()
                };
                out.extend(self.records_loop(var, var_span, x, body, s.span));
                continue;
            }
            self.stmt_blocks(&mut s);
            out.push(s);
        }
        *b = out;
    }

    /// Lowers the loops inside one statement's blocks.
    fn stmt_blocks(&mut self, s: &mut Stmt) {
        let (xs, bs) = stmt_children_mut(s);
        for x in xs {
            self.expr_blocks(x);
        }
        for b in bs {
            self.block(b);
        }
    }

    /// Lowers the loops inside the blocks of `if` and `match` expressions.
    fn expr_blocks(&mut self, e: &mut Expr) {
        let (xs, bs) = children_mut(e);
        for x in xs {
            self.expr_blocks(x);
        }
        for b in bs {
            self.block(b);
        }
    }

    // ------------------------------------------------------------- the loop

    fn records_loop(
        &mut self,
        var: String,
        var_span: Span,
        x: Expr,
        mut body: Block,
        span: Span,
    ) -> Vec<Stmt> {
        self.changed = true;
        let k = self.count;
        self.count += 1;
        let ExprKind::Method { recv, mut args, .. } = x.kind else {
            unreachable!()
        };
        let at_span = x.span;
        let v = View {
            buf: format!("$rb{k}"),
            at: format!("$ra{k}"),
            size: format!("$rs{k}"),
        };
        let (n, i) = (format!("$rn{k}"), format!("$ri{k}"));
        let mut out = Vec::new();
        out.push(self.let_(&v.buf, *recv, at_span));
        let size = args.remove(0).value;
        let size_span = size.span;
        // A size that is always the same number goes into the loop as that
        // number, so every check against it is decided when compiling.
        let known = match &size.kind {
            ExprKind::Int(n) => Some(*n),
            ExprKind::Var(name) => self.consts.get(name).copied(),
            _ => None,
        }
        .filter(|&n| n >= 1);
        if known.is_none() {
            out.push(self.let_(&v.size, size, at_span));
        }
        // The count; a size under 1 stops the program as `records` does.
        // A bad size stops the program at the size, as `records` does.
        let (s1, s2, b1, b2) = (
            self.var(&v.size, size_span),
            self.var(&v.size, size_span),
            self.var(&v.buf, at_span),
            self.var(&v.buf, at_span),
        );
        let count = if let Some(k) = known {
            let s3 = self.int(k, at_span);
            let len = self.method(b2, "len", vec![], at_span);
            self.safe_bin(BinOp::Div, len, s3, at_span)
        } else {
            let one = self.int(1, at_span);
            let cond = self.bin(BinOp::Lt, s1, one, at_span);
            let recs = self.method(b1, "records", vec![s2], at_span);
            let bad = self.method(recs, "len", vec![], at_span);
            let s3 = self.var(&v.size, at_span);
            let len = self.method(b2, "len", vec![], at_span);
            let div = self.safe_bin(BinOp::Div, len, s3, at_span);
            self.node(
                ExprKind::If {
                    cond: Box::new(cond),
                    then: vec![Self::stmt(StmtKind::Expr(bad), at_span)],
                    els: Some(vec![Self::stmt(StmtKind::Expr(div), at_span)]),
                },
                at_span,
            )
        };
        out.push(self.let_(&n, count, at_span));

        // The body: `rec` read in place when every use allows it.
        let mut inner = Vec::new();
        if let Some(k) = known {
            let n = self.int(k, at_span);
            inner.push(self.let_(&v.size, n, at_span));
        }
        let (ri, rs) = (self.var(&i, at_span), self.var(&v.size, at_span));
        let start = self.safe_bin(BinOp::Mul, ri, rs, at_span);
        inner.push(self.let_(&v.at, start, at_span));
        if var == "_" {
            // Nothing reads the record.
        } else if self.block_ok(&body, &var) {
            self.subst_block(&mut body, &var, &v);
        } else {
            let copy = self.copy_of(&v, var_span);
            if declares(&body, &var) {
                body = vec![inner_block(body, &mut |kind, span| self.node(kind, span))];
            }
            inner.push(Self::stmt(
                StmtKind::Let {
                    name: var.clone(),
                    name_span: var_span,
                    mutable: false,
                    ty: None,
                    value: copy,
                },
                var_span,
            ));
        }
        // Loops inside the body (theirs too).
        self.block(&mut body);
        inner.extend(body);
        let (zero, end) = (self.int(0, at_span), self.var(&n, at_span));
        out.push(Self::stmt(
            StmtKind::For {
                var: i,
                var_span,
                iter: ForIter::Range(zero, end),
                body: inner,
            },
            span,
        ));
        out
    }

    /// `buf.slice(at, at + size)`: the record, copied.
    fn copy_of(&mut self, v: &View, span: Span) -> Expr {
        let (b, a1, a2, s) = (
            self.var(&v.buf, span),
            self.var(&v.at, span),
            self.var(&v.at, span),
            self.var(&v.size, span),
        );
        let end = self.safe_bin(BinOp::Add, a2, s, span);
        self.method(b, "slice", vec![a1, end], span)
    }

    // ----------------------------------------------- can `name` be a view?

    /// Every use of `name` in `b` is a read, `len`, or a call that can take
    /// a view, and nothing else in `b` is named `name`.
    fn block_ok(&mut self, b: &Block, name: &str) -> bool {
        b.iter().all(|s| self.stmt_ok(s, name))
    }

    fn stmt_ok(&mut self, s: &Stmt, name: &str) -> bool {
        match &s.kind {
            StmtKind::Let { name: n, value, .. } => n != name && self.expr_ok(value, name),
            StmtKind::Assign { target, value } => {
                !mentions(target, name) && self.expr_ok(target, name) && self.expr_ok(value, name)
            }
            StmtKind::While { cond, body } => self.expr_ok(cond, name) && self.block_ok(body, name),
            StmtKind::For {
                var, iter, body, ..
            } => {
                let it = match iter {
                    ForIter::List(x) => self.expr_ok(x, name),
                    ForIter::Range(a, b) => self.expr_ok(a, name) && self.expr_ok(b, name),
                };
                var != name && it && self.block_ok(body, name)
            }
            // A spawned call gets its own copy of every argument.
            StmtKind::Spawn(x) => !mentions(x, name),
            StmtKind::Return(Some(x)) | StmtKind::Expr(x) => self.expr_ok(x, name),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => true,
        }
    }

    fn expr_ok(&mut self, e: &Expr, name: &str) -> bool {
        match &e.kind {
            ExprKind::Var(v) => v != name,
            ExprKind::Method {
                recv,
                name: m,
                args,
                ..
            } if matches!(&recv.kind, ExprKind::Var(v) if v == name) => {
                match self.callee(e.id) {
                    Some(Callee::Len) => true,
                    Some(Callee::BytesMethod(_)) if read_width(m).is_some() => {
                        // `rec.len()` may be in the index: it's the size.
                        args.len() == 1
                            && self.pure(&args[0].value)
                            && self.expr_ok(&args[0].value, name)
                    }
                    _ => false,
                }
            }
            ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => {
                if let ExprKind::Method { recv, .. } = &e.kind {
                    if !self.expr_ok(recv, name) {
                        return false;
                    }
                }
                let passed: Vec<usize> = (0..args.len())
                    .filter(|&k| matches!(&args[k].value.kind, ExprKind::Var(v) if v == name))
                    .collect();
                let others = (0..args.len())
                    .filter(|k| !passed.contains(k))
                    .all(|k| self.expr_ok(&args[k].value, name));
                if !others {
                    return false;
                }
                match passed.as_slice() {
                    [] => true,
                    [k] => self.view_param(e, *k).is_some(),
                    _ => false,
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Decimal(_)
            | ExprKind::BigInt
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None => true,
            ExprKind::Interp(parts) => parts.iter().all(|p| match p {
                InterpPart::Lit(_) => true,
                InterpPart::Expr(x) => self.expr_ok(x, name),
            }),
            ExprKind::List(items) => items.iter().all(|x| self.expr_ok(x, name)),
            ExprKind::Map(entries) => entries
                .iter()
                .all(|(a, b)| self.expr_ok(a, name) && self.expr_ok(b, name)),
            ExprKind::Spawn(_) | ExprKind::Closure { .. } => false,
            ExprKind::CodeAddr(_) => true,
            ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::AsFunc(x, _) => {
                self.expr_ok(x, name)
            }
            ExprKind::Binary(_, a, b) | ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
                self.expr_ok(a, name) && self.expr_ok(b, name)
            }
            ExprKind::Field { base, .. } => self.expr_ok(base, name),
            ExprKind::Index { base, index } => {
                self.expr_ok(base, name) && self.expr_ok(index, name)
            }
            ExprKind::If { cond, then, els } => {
                self.expr_ok(cond, name)
                    && self.block_ok(then, name)
                    && els.as_ref().is_none_or(|b| self.block_ok(b, name))
            }
            // Rewritten into a `match` before this runs.
            ExprKind::Catch { .. } => false,
            ExprKind::Match { scrut, arms } => {
                self.expr_ok(scrut, name)
                    && arms.iter().all(|a| {
                        !a.pat.binds().iter().any(|n| n == name) && self.block_ok(&a.body, name)
                    })
            }
        }
    }

    /// The function and parameter a call passes its argument `k` to, if
    /// that parameter can take a view.
    fn view_param(&mut self, call: &Expr, k: usize) -> Option<(usize, usize)> {
        let Some(Callee::Func {
            sym,
            ext: false,
            ufcs: false,
        }) = self.callee(call.id)
        else {
            return None;
        };
        let &fi = self.syms.get(sym)?;
        if self.checked.wrap.get(match &call.kind {
            ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => args[k].value.id,
            _ => return None,
        }) == Some(&true)
        {
            return None;
        }
        self.can_take(fi, k).then_some((fi, k))
    }

    fn can_take(&mut self, fi: usize, pi: usize) -> bool {
        if let Some(&ok) = self.can.get(&(fi, pi)) {
            return ok;
        }
        let f = &self.orig[fi];
        // The view's three parameters take the place of one, and a function has
        // at most eight.
        let shape = !f.is_extern
            && f.params.len() + 2 <= 8
            && matches!(f.params.get(pi), Some(p) if p.ty.plain() == Some(Type::Bytes));
        if !shape {
            self.can.insert((fi, pi), false);
            return false;
        }
        // Recursion: assume yes while looking.
        self.can.insert((fi, pi), true);
        let since = self.found.len();
        let (body, name) = (f.body.clone(), f.params[pi].name.clone());
        let others = f
            .params
            .iter()
            .enumerate()
            .all(|(j, p)| j == pi || p.name != name);
        let ok = others && self.block_ok(&body, &name);
        self.can.insert((fi, pi), ok);
        if ok {
            self.found.push((fi, pi));
        } else {
            // What was found since may rest on that wrong guess: look again
            // when somebody asks.
            for f in self.found.split_off(since) {
                self.can.remove(&f);
            }
        }
        ok
    }

    /// The copy of function `fi` whose parameter `pi` takes a view; made
    /// the first time it is asked for.
    fn view_func(&mut self, fi: usize, pi: usize) -> String {
        if let Some(n) = self.made.get(&(fi, pi)) {
            return n.clone();
        }
        let k = self.count;
        self.count += 1;
        let mut f = self.orig[fi].clone();
        let name = format!("{}$r{k}", f.name);
        self.made.insert((fi, pi), name.clone());
        let p = f.params.remove(pi);
        let v = View {
            buf: format!("{}$b", p.name),
            at: format!("{}$a", p.name),
            size: format!("{}$s", p.name),
        };
        let ty = |t: &str| TypeExpr::Named(t.to_string(), p.span);
        let ps = [
            (&v.buf, ty("Bytes")),
            (&v.at, ty("Int")),
            (&v.size, ty("Int")),
        ];
        for (j, (n, t)) in ps.into_iter().enumerate() {
            f.params.insert(
                pi + j,
                Param {
                    name: n.clone(),
                    span: p.span,
                    ty: t,
                },
            );
        }
        // Substitute while the ids are still the checker's, then renumber.
        self.subst_block(&mut f.body, &p.name, &v);
        self.renumber(&mut f.body);
        f.name = name.clone();
        self.new_funcs.push(f);
        name
    }

    /// New ids for a copied body, carrying over what is proven.
    fn renumber(&mut self, b: &mut Block) {
        let mut map: HashMap<usize, usize> = HashMap::new();
        let next = &mut self.next_id;
        walk_block_mut(b, &mut |x: &mut Expr| {
            map.insert(x.id, *next);
            x.id = *next;
            *next += 1;
        });
        for (old, new) in &map {
            if self.proven.remove(old) {
                self.proven.insert(*new);
            }
            if let Some(mut g) = self.guards.remove(old) {
                for op in &mut g.ops {
                    *op = map.get(op).copied().unwrap_or(*op);
                }
                self.guards.insert(*new, g);
            }
        }
    }

    // ------------------------------------------------------- substitution

    fn subst_block(&mut self, b: &mut Block, name: &str, v: &View) {
        for s in b {
            match &mut s.kind {
                StmtKind::Let { value, .. } | StmtKind::Expr(value) => self.subst(value, name, v),
                StmtKind::Return(Some(x)) => self.subst(x, name, v),
                StmtKind::Assign { target, value } => {
                    self.subst(target, name, v);
                    self.subst(value, name, v);
                }
                StmtKind::While { cond, body } => {
                    self.subst(cond, name, v);
                    self.subst_block(body, name, v);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::List(x) => self.subst(x, name, v),
                        ForIter::Range(a, b) => {
                            self.subst(a, name, v);
                            self.subst(b, name, v);
                        }
                    }
                    self.subst_block(body, name, v);
                }
                StmtKind::Spawn(_)
                | StmtKind::Return(None)
                | StmtKind::Break
                | StmtKind::Continue => {}
            }
        }
    }

    fn subst(&mut self, e: &mut Expr, name: &str, v: &View) {
        let on_rec = matches!(&e.kind, ExprKind::Method { recv, .. } if matches!(&recv.kind, ExprKind::Var(n) if n == name));
        if on_rec {
            let ExprKind::Method { name: m, args, .. } = &e.kind else {
                unreachable!()
            };
            let sp = e.span;
            *e = match self.callee(e.id) {
                Some(Callee::Len) => self.var(&v.size, sp),
                _ => {
                    let w = read_width(m).expect("checked by block_ok") as i64;
                    let (m, mut i) = (m.clone(), args[0].value.clone());
                    self.subst(&mut i, name, v);
                    self.view_read(&m, w, &i, v, sp)
                }
            };
            return;
        }
        // A call that passes the record on: to the copy that takes a view.
        let passes = match &e.kind {
            ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => args
                .iter()
                .position(|a| matches!(&a.value.kind, ExprKind::Var(n) if n == name)),
            _ => None,
        };
        if let Some(k) = passes {
            let (fi, pi) = self.view_param(e, k).expect("checked by block_ok");
            let fname = self.view_func(fi, pi);
            let sp = e.span;
            let three = [
                self.var(&v.buf, sp),
                self.var(&v.at, sp),
                self.var(&v.size, sp),
            ];
            let id = self.next_id;
            self.next_id += 1;
            e.id = id;
            match &mut e.kind {
                ExprKind::Call { name: n, args, .. } | ExprKind::Method { name: n, args, .. } => {
                    *n = fname;
                    args.remove(k);
                    for (j, value) in three.into_iter().enumerate() {
                        args.insert(k + j, Arg { name: None, value });
                    }
                }
                _ => unreachable!(),
            }
        }
        // Into the sub-expressions (and blocks).
        match &mut e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Decimal(_)
            | ExprKind::BigInt
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_) => {}
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.subst(x, name, v);
                    }
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|x| self.subst(x, name, v)),
            ExprKind::Map(entries) => {
                for (a, b) in entries {
                    self.subst(a, name, v);
                    self.subst(b, name, v);
                }
            }
            ExprKind::Unary(_, x)
            | ExprKind::Try(x)
            | ExprKind::Spawn(x)
            | ExprKind::AsFunc(x, _) => self.subst(x, name, v),
            // Closures are functions by now (closures::lower runs first).
            ExprKind::Closure { .. } | ExprKind::CodeAddr(_) => {}
            ExprKind::Binary(_, a, b) | ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
                self.subst(a, name, v);
                self.subst(b, name, v);
            }
            ExprKind::Call { args, .. } => args
                .iter_mut()
                .for_each(|a| self.subst(&mut a.value, name, v)),
            ExprKind::Method { recv, args, .. } => {
                self.subst(recv, name, v);
                args.iter_mut()
                    .for_each(|a| self.subst(&mut a.value, name, v));
            }
            ExprKind::Field { base, .. } => self.subst(base, name, v),
            ExprKind::Index { base, index } => {
                self.subst(base, name, v);
                self.subst(index, name, v);
            }
            ExprKind::If { cond, then, els } => {
                self.subst(cond, name, v);
                self.subst_block(then, name, v);
                if let Some(b) = els {
                    self.subst_block(b, name, v);
                }
            }
            ExprKind::Match { scrut, arms } => {
                self.subst(scrut, name, v);
                for a in arms {
                    self.subst_block(&mut a.body, name, v);
                }
            }
            ExprKind::Catch { value, body, .. } => {
                self.subst(value, name, v);
                self.subst_block(body, name, v);
            }
        }
    }

    /// `rec.m(i)`, `w` bytes wide, read in place:
    /// `if i >= 0 and i <= size - w { buf.m(at + i) } else { buf.$oob_read(i, w, size) }`.
    fn view_read(&mut self, m: &str, w: i64, i: &Expr, v: &View, sp: Span) -> Expr {
        let (i1, i2, i3, i4) = (self.fresh(i), self.fresh(i), self.fresh(i), self.fresh(i));
        let zero = self.int(0, sp);
        let lo = self.bin(BinOp::Ge, i1, zero, sp);
        let (s, wn) = (self.var(&v.size, sp), self.int(w, sp));
        let room = self.safe_bin(BinOp::Sub, s, wn, sp);
        let hi = self.bin(BinOp::Le, i2, room, sp);
        let cond = self.bin(BinOp::And, lo, hi, sp);
        let (b, a) = (self.var(&v.buf, sp), self.var(&v.at, sp));
        let pos = self.safe_bin(BinOp::Add, a, i3, sp);
        let fast = self.method(b, m, vec![pos], sp);
        // Outside the record: the error a copy of it would give, pointing
        // at the index, as a read's error does.
        let (b2, s2) = (self.var(&v.buf, sp), self.var(&v.size, sp));
        let isp = i4.span;
        let exact = if w == 1 {
            self.method(b2, "$oob_byte", vec![i4, s2], isp)
        } else {
            let wn = self.int(w, isp);
            self.method(b2, "$oob_read", vec![i4, wn, s2], isp)
        };
        let guard = self.node(
            ExprKind::If {
                cond: Box::new(cond),
                then: vec![Self::stmt(StmtKind::Expr(fast), sp)],
                els: Some(vec![Self::stmt(StmtKind::Expr(exact), sp)]),
            },
            sp,
        );
        let mut ops = Vec::new();
        if let ExprKind::If { cond, then, els } = &guard.kind {
            let mut copies: Vec<Expr> = Vec::new();
            if let ExprKind::Binary(_, _, hi) = &cond.kind {
                if let ExprKind::Binary(_, i2, _) = &hi.kind {
                    copies.push((**i2).clone());
                }
            }
            for b in [then, els.as_ref().unwrap()] {
                if let Some(Stmt {
                    kind: StmtKind::Expr(x),
                    ..
                }) = b.first()
                {
                    if let ExprKind::Method { args, .. } = &x.kind {
                        copies.push(args[0].value.clone());
                    }
                }
            }
            for mut c in copies {
                walk_mut(&mut c, &mut |x| {
                    if matches!(
                        x.kind,
                        ExprKind::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul, ..)
                    ) {
                        ops.push(x.id);
                    }
                });
            }
        }
        self.guards.insert(
            guard.id,
            ViewGuard {
                size: v.size.clone(),
                width: w,
                ops,
            },
        );
        guard
    }
}

// ------------------------------------------------------------------ walkers

/// The expressions and blocks directly inside `e`.
fn children_mut(e: &mut Expr) -> (Vec<&mut Expr>, Vec<&mut Block>) {
    let (mut xs, mut bs): (Vec<&mut Expr>, Vec<&mut Block>) = (Vec::new(), Vec::new());
    match &mut e.kind {
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    xs.push(x);
                }
            }
        }
        ExprKind::List(items) => xs.extend(items.iter_mut()),
        ExprKind::Map(entries) => {
            for (a, b) in entries {
                xs.push(a);
                xs.push(b);
            }
        }
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) | ExprKind::AsFunc(x, _) => {
            xs.push(x)
        }
        ExprKind::Closure { body, .. } => bs.push(body),
        ExprKind::CodeAddr(_) => {}
        ExprKind::Binary(_, a, b) | ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
            xs.push(a);
            xs.push(b);
        }
        ExprKind::Call { args, .. } => xs.extend(args.iter_mut().map(|a| &mut a.value)),
        ExprKind::Method { recv, args, .. } => {
            xs.push(recv);
            xs.extend(args.iter_mut().map(|a| &mut a.value));
        }
        ExprKind::Field { base, .. } => xs.push(base),
        ExprKind::Index { base, index } => {
            xs.push(base);
            xs.push(index);
        }
        ExprKind::If { cond, then, els } => {
            xs.push(cond);
            bs.push(then);
            if let Some(b) = els {
                bs.push(b);
            }
        }
        ExprKind::Match { scrut, arms } => {
            xs.push(scrut);
            for a in arms {
                bs.push(&mut a.body);
            }
        }
        ExprKind::Catch { value, body, .. } => {
            xs.push(value);
            bs.push(body);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Decimal(_)
        | ExprKind::BigInt
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None
        | ExprKind::Var(_) => {}
    }
    (xs, bs)
}

/// The expressions and blocks directly inside statement `s`.
fn stmt_children_mut(s: &mut Stmt) -> (Vec<&mut Expr>, Vec<&mut Block>) {
    match &mut s.kind {
        StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
            (vec![value], vec![])
        }
        StmtKind::Return(Some(v)) => (vec![v], vec![]),
        StmtKind::Assign { target, value } => (vec![target, value], vec![]),
        StmtKind::While { cond, body } => (vec![cond], vec![body]),
        StmtKind::For { iter, body, .. } => match iter {
            ForIter::List(x) => (vec![x], vec![body]),
            ForIter::Range(a, b) => (vec![a, b], vec![body]),
        },
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => (vec![], vec![]),
    }
}

/// Calls `f` on `e` and on every expression inside it, blocks included.
fn walk_mut(e: &mut Expr, f: &mut impl FnMut(&mut Expr)) {
    f(e);
    let (xs, bs) = children_mut(e);
    for x in xs {
        walk_mut(x, f);
    }
    for b in bs {
        walk_block_mut(b, f);
    }
}

fn walk_block_mut(b: &mut Block, f: &mut impl FnMut(&mut Expr)) {
    for s in b {
        let (xs, bs) = stmt_children_mut(s);
        for x in xs {
            walk_mut(x, f);
        }
        for b in bs {
            walk_block_mut(b, f);
        }
    }
}

//! Loop outlining: a loop of a function that stays on BinX's own back end
//! (it reads files, prints, builds strings...) is compiled by LLVM on its
//! own when the loop itself only computes: numbers, items of lists, bytes
//! of strings. Such a loop is usually where the time goes (parsing the
//! lines a function reads, say), and LLVM's code for it is what C's or
//! Rust's would be.
//!
//! The loop becomes a function of its own whose parameters are the
//! variables it uses from around it (src/llvm.rs compiles it, taking them
//! through an "environment" on the stack). The code calling it
//! (src/codegen.rs) stores them there, calls it, and loads back the
//! variables it changed. The lists it writes into are made unshared first,
//! so it can write in place; it can't push to them, so they can't move.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{symbol, Checked, Type};
use crate::diag::Span;

/// How a variable from around the loop is passed to it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CapKind {
    /// An Int, Float or Bool: its value, and back if the loop changes it.
    Scalar,
    /// A Decimal: the same; the value that comes back is a new one, so the
    /// one it replaces is released.
    Dec,
    /// A list the loop only reads.
    List,
    /// A list the loop writes items of: made unshared before the call.
    ListMut,
    /// A String or Bytes the loop reads (`s.len()`, `s.byte(i)`).
    Str,
}

#[derive(Clone, Debug)]
pub struct Cap {
    pub name: String,
    pub kind: CapKind,
    /// The loop assigns it (scalars only).
    pub written: bool,
}

/// One outlined loop.
#[derive(Clone, Debug)]
pub struct Outline {
    /// The symbol of the function made of it.
    pub sym: String,
    pub caps: Vec<Cap>,
}

/// Which loop of a function: where it starts isn't enough, as the body of
/// `for f in Self.fields` is there once per field, all from the same place.
pub type LoopId = (usize, usize);

pub fn loop_id(s: &Stmt) -> Option<LoopId> {
    let first = match &s.kind {
        StmtKind::While { cond, .. } => cond,
        StmtKind::For {
            iter: ForIter::List(e),
            ..
        }
        | StmtKind::For {
            iter: ForIter::Range(e, _),
            ..
        } => e,
        _ => return None,
    };
    Some((s.span.start, first.id))
}

#[derive(Default)]
pub struct Outlines {
    /// By (the function's symbol, which loop: `loop_id`).
    pub loops: HashMap<(String, LoopId), Outline>,
    /// The functions made of them, for LLVM.
    pub funcs: Vec<Func>,
    /// The innermost loops that stay on BinX's own back end.
    pub left: Vec<Left>,
}

/// A loop LLVM can't take, for `binx profile`.
pub struct Left {
    /// The symbol of the function it's in, and its module.
    pub sym: String,
    pub module: String,
    /// The loop.
    pub at: Span,
    /// The first code in it that LLVM can't take.
    pub why: Span,
}

impl Outlines {
    /// The written flags of an outlined function's parameters, by its symbol.
    pub fn env_of(&self, sym: &str) -> Option<&Outline> {
        self.loops.values().find(|o| o.sym == sym)
    }
}

/// Finds the loops to outline in the functions LLVM doesn't compile.
/// `eligible(f, muts)` says whether LLVM can compile function `f`, whose
/// list parameters named in `muts` it may write into, or what stops it.
pub fn find(
    prog: &Program,
    chk: &Checked,
    compute: &HashSet<String>,
    eligible: &dyn Fn(&Func, &HashSet<String>) -> Result<(), Span>,
) -> Outlines {
    let mut out = Outlines::default();
    for f in &prog.funcs {
        let sym = symbol(&f.module, &f.name, f.is_extern);
        // (A hidden function's loops all have the place of the line that
        // needed it, and loops are told apart by their place.)
        if f.is_extern || compute.contains(&sym) || crate::lists::is_hidden(&f.name) {
            continue;
        }
        let mut n = 0;
        let consts = constants(f);
        walk_block(&f.body, f, &sym, chk, &consts, eligible, &mut n, &mut out);
    }
    out
}

/// Tries the loops of `b`, outermost first: a loop that can't be outlined
/// may still hold one that can.
#[allow(clippy::too_many_arguments)]
fn walk_block(
    b: &Block,
    f: &Func,
    sym: &str,
    chk: &Checked,
    consts: &HashMap<String, Expr>,
    eligible: &dyn Fn(&Func, &HashSet<String>) -> Result<(), Span>,
    n: &mut usize,
    out: &mut Outlines,
) {
    for (i, s) in b.iter().enumerate() {
        match &s.kind {
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => {
                let owned = owned_counter(b, i, chk);
                let made = try_loop(s, f, chk, consts, owned, *n).and_then(|(func, caps)| {
                    let muts: HashSet<String> = caps
                        .iter()
                        .filter(|c| c.kind == CapKind::ListMut)
                        .map(|c| c.name.clone())
                        .collect();
                    eligible(&func, &muts).map(|()| (func, caps))
                });
                match made {
                    Ok((func, caps)) => {
                        let fsym = symbol(&func.module, &func.name, false);
                        let which = loop_id(s).expect("it's a loop");
                        out.loops
                            .insert((sym.to_string(), which), Outline { sym: fsym, caps });
                        out.funcs.push(func);
                        *n += 1;
                    }
                    Err(why) => {
                        let before = (out.funcs.len(), out.left.len());
                        walk_block(body, f, sym, chk, consts, eligible, n, out);
                        // A loop around others: theirs say more.
                        if before == (out.funcs.len(), out.left.len()) {
                            out.left.push(Left {
                                sym: sym.to_string(),
                                module: f.module.clone(),
                                at: s.span,
                                why,
                            });
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        // Loops inside `if` and `match` blocks.
        let mut blocks: Vec<&Block> = Vec::new();
        match &s.kind {
            StmtKind::Let { value, .. } => expr_blocks(value, &mut blocks),
            StmtKind::Assign { target, value } => {
                expr_blocks(target, &mut blocks);
                expr_blocks(value, &mut blocks);
            }
            StmtKind::Expr(e) | StmtKind::Spawn(e) | StmtKind::Return(Some(e)) => {
                expr_blocks(e, &mut blocks)
            }
            _ => {}
        }
        for b in blocks {
            walk_block(b, f, sym, chk, consts, eligible, n, out);
        }
    }
}

/// The blocks of the `if`s and `match`es in an expression.
fn expr_blocks<'a>(e: &'a Expr, out: &mut Vec<&'a Block>) {
    match &e.kind {
        ExprKind::If { cond, then, els } => {
            expr_blocks(cond, out);
            out.push(then);
            if let Some(b) = els {
                out.push(b);
            }
        }
        ExprKind::Match { scrut, arms } => {
            expr_blocks(scrut, out);
            out.extend(arms.iter().map(|a| &a.body));
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    expr_blocks(x, out);
                }
            }
        }
        ExprKind::List(items) => items.iter().for_each(|x| expr_blocks(x, out)),
        ExprKind::Map(entries) => entries.iter().for_each(|(k, v)| {
            expr_blocks(k, out);
            expr_blocks(v, out);
        }),
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) => expr_blocks(x, out),
        ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
            expr_blocks(l, out);
            expr_blocks(r, out);
        }
        ExprKind::Call { args, .. } => args.iter().for_each(|a| expr_blocks(&a.value, out)),
        ExprKind::Method { recv, args, .. } => {
            expr_blocks(recv, out);
            args.iter().for_each(|a| expr_blocks(&a.value, out));
        }
        ExprKind::Field { base, .. } => expr_blocks(base, out),
        ExprKind::Index { base, index } => {
            expr_blocks(base, out);
            expr_blocks(index, out);
        }
        _ => {}
    }
}

/// The function a loop statement would become, and what it takes, if the
/// loop's shape allows it (LLVM's own check comes after); else what doesn't.
fn try_loop(
    s: &Stmt,
    f: &Func,
    chk: &Checked,
    consts: &HashMap<String, Expr>,
    owned: Option<(&str, &Expr)>,
    n: usize,
) -> Result<(Func, Vec<Cap>), Span> {
    let mut fv = Free::default();
    fv.stmt(s, chk);
    if let Some(why) = fv.bad {
        return Err(why);
    }
    let mut caps = Vec::new();
    let mut params = Vec::new();
    // Constants the loop reads are declared again inside it rather than
    // passed: LLVM then sees `100`, not a number it gets at run time, and
    // can unroll, fold offsets and drop checks the way it would in C.
    let mut body = Vec::new();
    for (name, ty, used) in &fv.order {
        let assigned = fv.assigned.contains(name);
        // A counter set just before the loop and not used after it: the
        // lifted loop starts it itself, so LLVM sees where it begins (`at`
        // from 0, never negative) instead of a number passed in.
        if let (Type::Int, Some((o, v))) = (ty, owned) {
            if o == name {
                body.push(Stmt {
                    kind: StmtKind::Let {
                        name: name.clone(),
                        name_span: s.span,
                        mutable: true,
                        ty: None,
                        value: v.clone(),
                    },
                    span: s.span,
                });
                continue;
            }
        }
        if let (Type::Int, false, Some(v)) = (ty, assigned, consts.get(name)) {
            body.push(Stmt {
                kind: StmtKind::Let {
                    name: name.clone(),
                    name_span: s.span,
                    mutable: false,
                    ty: None,
                    // The `let`'s own number: the checker knows its type.
                    value: v.clone(),
                },
                span: s.span,
            });
            continue;
        }
        let (kind, te) = match ty {
            Type::Int | Type::Float | Type::Bool => {
                let t = match ty {
                    Type::Int => "Int",
                    Type::Float => "Float",
                    _ => "Bool",
                };
                (CapKind::Scalar, TypeExpr::Named(t.into(), s.span))
            }
            Type::Decimal => (CapKind::Dec, TypeExpr::Named("Decimal".into(), s.span)),
            Type::List(item)
                if matches!(**item, Type::Int | Type::Float | Type::Bool | Type::Byte) =>
            {
                if assigned {
                    return Err(*used);
                }
                let t = match **item {
                    Type::Int => "Int",
                    Type::Float => "Float",
                    Type::Byte => "Byte",
                    _ => "Bool",
                };
                let kind = if fv.items_written.contains(name) {
                    CapKind::ListMut
                } else {
                    CapKind::List
                };
                (
                    kind,
                    TypeExpr::List(Box::new(TypeExpr::Named(t.into(), s.span)), s.span),
                )
            }
            Type::Str if !assigned => (CapKind::Str, TypeExpr::Named("String".into(), s.span)),
            // Bytes are a String inside: passed the same way.
            Type::Bytes if !assigned => (CapKind::Str, TypeExpr::Named("Bytes".into(), s.span)),
            _ => return Err(*used),
        };
        caps.push(Cap {
            name: name.clone(),
            kind,
            written: assigned && matches!(kind, CapKind::Scalar | CapKind::Dec),
        });
        params.push(Param {
            name: name.clone(),
            span: s.span,
            ty: te,
        });
    }
    let func = Func {
        attrs: f.attrs.clone(),
        module: f.module.clone(),
        is_extern: false,
        // `$` can't appear in a BinX name: no clash with the program's own.
        name: format!("{}$loop{n}", f.name),
        name_span: s.span,
        params,
        ret: None,
        body: {
            body.push(s.clone());
            body
        },
        // The loop's own function, whatever it came from.
        method: None,
        private: false,
        generics: Vec::new(),
    };
    Ok((func, caps))
}

/// `var name = <number>` right before the loop at `b[i]`, when nothing
/// after the loop in `b` uses `name`: (name, the number).
fn owned_counter<'b>(b: &'b Block, i: usize, chk: &Checked) -> Option<(&'b str, &'b Expr)> {
    let prev = b.get(i.checked_sub(1)?)?;
    let StmtKind::Let {
        name,
        mutable: true,
        value,
        ..
    } = &prev.kind
    else {
        return None;
    };
    if !matches!(value.kind, ExprKind::Int(_)) {
        return None;
    }
    for later in &b[i + 1..] {
        let mut fv = Free::default();
        fv.stmt(later, chk);
        if fv.order.iter().any(|(n, ..)| n == name) || fv.bad.is_some() {
            return None;
        }
    }
    Some((name.as_str(), value))
}

/// The `let` names of `f` set to a plain number (`let size = 100`) and
/// declared nowhere else in it (no other `let`, parameter, `for` variable
/// or `match` binding of that name), so each use means that number.
fn constants(f: &Func) -> HashMap<String, Expr> {
    fn stmts(b: &Block, decl: &mut HashMap<String, usize>, val: &mut HashMap<String, Expr>) {
        for s in b {
            let mut exprs: Vec<&Expr> = Vec::new();
            match &s.kind {
                StmtKind::Let {
                    name,
                    mutable,
                    value,
                    ..
                } => {
                    *decl.entry(name.clone()).or_default() += 1;
                    if let (false, ExprKind::Int(_)) = (mutable, &value.kind) {
                        val.insert(name.clone(), value.clone());
                    }
                    exprs.push(value);
                }
                StmtKind::Assign { target, value } => exprs.extend([target, value]),
                StmtKind::While { cond, body } => {
                    exprs.push(cond);
                    stmts(body, decl, val);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    *decl.entry(var.clone()).or_default() += 1;
                    match iter {
                        ForIter::List(e) => exprs.push(e),
                        ForIter::Range(a, b) => exprs.extend([a, b]),
                    }
                    stmts(body, decl, val);
                }
                StmtKind::Expr(e) | StmtKind::Spawn(e) | StmtKind::Return(Some(e)) => exprs.push(e),
                _ => {}
            }
            for e in exprs {
                expr(e, decl, val);
            }
        }
    }
    fn expr(e: &Expr, decl: &mut HashMap<String, usize>, val: &mut HashMap<String, Expr>) {
        if let ExprKind::Match { arms, .. } = &e.kind {
            for a in arms {
                for n in a.pat.binds() {
                    *decl.entry(n.clone()).or_default() += 1;
                }
            }
        }
        // (`t += match o { some(k) -> ... }`: one further inside has names of its own too.)
        let st = std::cell::RefCell::new((decl, val));
        crate::ast::each_child(
            e,
            &mut |x| {
                let (decl, val) = &mut *st.borrow_mut();
                expr(x, decl, val)
            },
            &mut |b| {
                let (decl, val) = &mut *st.borrow_mut();
                stmts(b, decl, val)
            },
        );
    }
    let mut decl: HashMap<String, usize> = HashMap::new();
    let mut val = HashMap::new();
    for p in &f.params {
        *decl.entry(p.name.clone()).or_default() += 1;
    }
    stmts(&f.body, &mut decl, &mut val);
    val.retain(|n, _| decl.get(n) == Some(&1));
    val
}

/// The variables a loop uses from outside it, in the order it first uses them.
#[derive(Default)]
struct Free {
    /// (With where it first does.)
    order: Vec<(String, Type, Span)>,
    assigned: HashSet<String>,
    items_written: HashSet<String>,
    /// Names declared inside the loop, by scope.
    inner: Vec<HashSet<String>>,
    /// Something rules the loop out (`return`, a `spawn`...).
    bad: Option<Span>,
}

impl Free {
    fn declared(&self, n: &str) -> bool {
        self.inner.iter().any(|s| s.contains(n))
    }

    fn used(&mut self, n: &str, ty: &Type, at: Span) {
        // A constant table is there in the loop's own function (tables.rs).
        if crate::tables::is_table(n) {
            return;
        }
        if !self.declared(n) && !self.order.iter().any(|(m, ..)| m == n) {
            self.order.push((n.to_string(), ty.clone(), at));
        }
    }

    fn refuse(&mut self, at: Span) {
        self.bad.get_or_insert(at);
    }

    fn block(&mut self, b: &Block, chk: &Checked) {
        self.inner.push(HashSet::new());
        for s in b {
            self.stmt(s, chk);
        }
        self.inner.pop();
    }

    fn stmt(&mut self, s: &Stmt, chk: &Checked) {
        match &s.kind {
            StmtKind::Let { name, value, .. } => {
                self.expr(value, chk);
                // Always inside the loop's body, so inside a block's scope.
                if let Some(sc) = self.inner.last_mut() {
                    sc.insert(name.clone());
                }
            }
            StmtKind::Assign { target, value } => {
                self.expr(value, chk);
                match &target.kind {
                    ExprKind::Var(n) => {
                        self.used(n, &chk.types[target.id], target.span);
                        if !self.declared(n) {
                            self.assigned.insert(n.clone());
                        }
                    }
                    ExprKind::Index { base, index } => {
                        self.expr(index, chk);
                        match &base.kind {
                            ExprKind::Var(n) => {
                                self.used(n, &chk.types[base.id], base.span);
                                if !self.declared(n) {
                                    self.items_written.insert(n.clone());
                                }
                            }
                            _ => self.refuse(target.span),
                        }
                    }
                    _ => self.refuse(target.span),
                }
            }
            StmtKind::While { cond, body } => {
                self.expr(cond, chk);
                self.block(body, chk);
            }
            StmtKind::For {
                var, iter, body, ..
            } => {
                match iter {
                    ForIter::Range(a, b) => {
                        self.expr(a, chk);
                        self.expr(b, chk);
                    }
                    ForIter::List(l) => self.expr(l, chk),
                }
                self.inner.push(HashSet::from([var.clone()]));
                self.block(body, chk);
                self.inner.pop();
            }
            StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Expr(e) => self.expr(e, chk),
            // The loop's function would return, not the function around it.
            StmtKind::Return(_) | StmtKind::Spawn(_) => self.refuse(s.span),
        }
    }

    fn expr(&mut self, e: &Expr, chk: &Checked) {
        if let ExprKind::Var(n) = &e.kind {
            self.used(n, &chk.types[e.id], e.span);
            return;
        }
        // `module.f(args)`: the module's name isn't a variable.
        if let (
            ExprKind::Method { args, .. },
            Some(crate::check::Callee::Func { ufcs: false, .. }),
        ) = (&e.kind, &chk.callees[e.id])
        {
            for a in args {
                self.expr(&a.value, chk);
            }
            return;
        }
        // `match x { some(n) -> ... }`: n is the arm's own.
        if let ExprKind::Match { scrut, arms } = &e.kind {
            self.expr(scrut, chk);
            for a in arms {
                self.inner.push(a.pat.binds().iter().cloned().collect());
                self.block(&a.body, chk);
                self.inner.pop();
            }
            return;
        }
        let me = std::cell::RefCell::new(self);
        crate::ast::each_child(e, &mut |x| me.borrow_mut().expr(x, chk), &mut |b| {
            me.borrow_mut().block(b, chk)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loops of `src` LLVM takes, as (function, its variables).
    fn outlined(src: &str) -> Vec<(String, Vec<Cap>)> {
        let l = crate::frontend::load("t.bx", src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        let compute = crate::llvm::compute_functions(&l.prog, &l.checked, false, &[]);
        let o = crate::llvm::outlines(&l.prog, &l.checked, &compute);
        let mut v: Vec<(String, Vec<Cap>)> = o
            .funcs
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    o.env_of(&crate::check::symbol(&f.module, &f.name, false))
                        .unwrap()
                        .caps
                        .clone(),
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    fn kinds(caps: &[Cap]) -> Vec<(&str, CapKind, bool)> {
        caps.iter()
            .map(|c| (c.name.as_str(), c.kind, c.written))
            .collect()
    }

    /// Each kind of variable: changed numbers come back, lists the loop
    /// writes into are made unshared, strings and other lists are read.
    #[test]
    fn variables_and_how_they_are_passed() {
        let src = "fn f(s: String, xs: List[Int]) {\n  var n = 0\n  var ys = List.filled(4, 0)\n  let k = 3\n  for i in 0..s.len() {\n    let b = s.byte(i)\n    ys[b % 4] += xs[0] + k\n    n++\n  }\n  print(\"{n} {ys[0]}\")\n}\n\nfn main() {\n  f(\"abc\", [1])\n}\n";
        let o = outlined(src);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(o[0].0, "f$loop0");
        assert_eq!(
            kinds(&o[0].1),
            vec![
                ("s", CapKind::Str, false),
                ("ys", CapKind::ListMut, false),
                ("xs", CapKind::List, false),
                ("n", CapKind::Scalar, true),
            ]
        );
    }

    /// `let k = 3` is declared again inside the loop, not passed: LLVM sees
    /// the number. A name declared twice (here `k` in an `if`, or `var w`)
    /// is passed, since the loop can't tell which one it means.
    #[test]
    fn constants_are_copied_in() {
        let one = "fn f(s: String) {\n  let k = 3\n  var n = 0\n  for i in 0..s.len() {\n    n += s.byte(i) * k\n  }\n  print(n)\n}\n\nfn main() {\n  f(\"ab\")\n}\n";
        let o = outlined(one);
        assert_eq!(
            kinds(&o[0].1),
            vec![("s", CapKind::Str, false), ("n", CapKind::Scalar, true)]
        );
        let two = "fn f(s: String, b: Bool) {\n  let k = 3\n  var w = 2\n  if b {\n    let k = 4\n    print(k)\n  }\n  var n = 0\n  for i in 0..s.len() {\n    n += s.byte(i) * k * w\n  }\n  print(n)\n}\n\nfn main() {\n  f(\"ab\", true)\n}\n";
        let o = outlined(two);
        assert_eq!(
            kinds(&o[0].1),
            vec![
                ("s", CapKind::Str, false),
                ("n", CapKind::Scalar, true),
                ("k", CapKind::Scalar, false),
                ("w", CapKind::Scalar, false),
            ]
        );
    }

    /// What keeps a loop on BinX's own back end: a `return` (it would leave
    /// the loop's function, not the one around it), a push (the list could
    /// move), a print, and a loop in a function LLVM compiles whole.
    #[test]
    fn loops_that_stay() {
        let src = "fn ret(xs: List[Int]) -> Int {\n  for x in xs {\n    if x > 2 {\n      return x\n    }\n  }\n  print(\"none\")\n  0\n}\n\nfn grow(n: Int) {\n  var xs = [0]\n  for i in 0..n {\n    xs.push(i)\n  }\n  print(xs.len())\n}\n\nfn talk(n: Int) {\n  for i in 0..n {\n    print(i)\n  }\n}\n\nfn whole(n: Int) -> Int {\n  var t = 0\n  for i in 0..n {\n    t += i\n  }\n  t\n}\n\nfn main() {\n  print(ret([1, 5]))\n  grow(3)\n  talk(2)\n  print(whole(4))\n}\n";
        assert!(outlined(src).is_empty(), "{:?}", outlined(src));
    }

    /// Bytes are read like a String, and may be handed to another compute
    /// function; a module's name (`math.sin`) isn't a variable.
    #[test]
    fn bytes_and_module_calls() {
        let src = "import math\n\nfn word(b: Bytes, at: Int) -> Int {\n  (b.byte(at) << 8) | b.byte(at + 1)\n}\n\nfn f(b: Bytes) {\n  var t = 0\n  var r = 0.0\n  var at = 0\n  while at + 2 <= b.len() {\n    t += word(b, at)\n    r += math.sin(t.to_float())\n    at += 2\n  }\n  print(\"{t} {r}\")\n}\n\nfn main() {\n  f(\"abcd\".to_bytes())\n}\n";
        let o = outlined(src);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(
            kinds(&o[0].1),
            // `at` starts at 0 just before the loop and isn't used after
            // it: the loop owns it.
            vec![
                ("b", CapKind::Str, false),
                ("t", CapKind::Scalar, true),
                ("r", CapKind::Scalar, true),
            ]
        );
    }

    /// A Float made an Int (`x.to_int()`, with `??` or `match`) doesn't keep
    /// a loop back, and the name an arm gives the Int is the arm's own.
    #[test]
    fn floats_made_ints() {
        let src = "fn f(xs: List[Float], d: Int) {\n  var t = 0\n  for x in xs {\n    t += x.to_int() ?? d\n    match (x * 2.0).to_int() {\n      some(k) -> { t += k }\n      none -> { t++ }\n    }\n  }\n  print(t)\n}\n\nfn main() {\n  f([1.5], 2)\n}\n";
        let o = outlined(src);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(
            kinds(&o[0].1),
            vec![
                ("xs", CapKind::List, false),
                ("t", CapKind::Scalar, true),
                ("d", CapKind::Scalar, false),
            ]
        );
    }

    /// A counter used after its loop stays the program's: it's passed in
    /// and written back.
    #[test]
    fn counter_used_after_the_loop() {
        let src = "fn f(b: Bytes) {\n  var t = 0\n  var at = 0\n  while at + 2 <= b.len() {\n    t += b.byte(at)\n    at += 2\n  }\n  print(\"{t} {at}\")\n}\n\nfn main() {\n  f(\"abcd\".to_bytes())\n}\n";
        let o = outlined(src);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(
            kinds(&o[0].1),
            vec![
                ("at", CapKind::Scalar, true),
                ("b", CapKind::Str, false),
                ("t", CapKind::Scalar, true),
            ]
        );
    }

    /// A loop that can't go may hold one that can; a loop inside an `if`
    /// is found too.
    #[test]
    fn inner_loops_and_loops_in_ifs() {
        let src = "fn f(n: Int) {\n  var t = 0\n  for i in 0..n {\n    print(i)\n    for j in 0..n {\n      t += j\n    }\n  }\n  if n > 1 {\n    while t > 100 {\n      t = t / 2\n    }\n  }\n  print(t)\n}\n\nfn main() {\n  f(3)\n}\n";
        let o = outlined(src);
        let names: Vec<&str> = o.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["f$loop0", "f$loop1"]);
        assert_eq!(
            kinds(&o[0].1),
            vec![("n", CapKind::Scalar, false), ("t", CapKind::Scalar, true)]
        );
    }
}

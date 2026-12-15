//! Which variables get the callee-saved registers.
//!
//! The native back end gives a variable a register when it's declared, if
//! one is free. Handing them out first come, first served fills them with
//! the variables declared at the top of a function (counters, totals) and
//! leaves the ones used in its innermost loop on the stack, where every use
//! is a load or a store. This pass scores each variable by where it's used
//! (a use inside a loop counts 8 times as much as one outside it, and so on
//! for each loop around it) and says, for each declaration, how many hotter
//! variables are declared later while it's still in scope: that many
//! registers are left for them.

use crate::ast::*;
use crate::codegen::each_child;
use std::collections::HashMap;

/// A declaration: its key (where its name starts), its name, and its score.
struct Decl {
    key: usize,
    heat: u64,
    /// Indexes (into the list of declarations) of those made later in its scope.
    inside: Vec<usize>,
}

/// For each `let` and `for` variable, keyed by where its name starts: how
/// many hotter variables are declared later in its scope.
pub fn reserve(body: &Block) -> HashMap<usize, usize> {
    let mut decls: Vec<Decl> = Vec::new();
    collect(body, 0, &mut decls, &mut Vec::new());
    let mut out = HashMap::new();
    for d in &decls {
        let hotter = d.inside.iter().filter(|&&i| decls[i].heat > d.heat).count();
        if hotter > 0 {
            out.insert(d.key, hotter);
        }
    }
    out
}

/// What a use at loop depth `depth` is worth.
fn weight(depth: u32) -> u64 {
    8u64.pow(depth.min(6))
}

/// Records the declarations of `b` (at loop depth `depth`) and their scores.
/// `open`: the declarations whose scope this block is inside.
fn collect(b: &Block, depth: u32, decls: &mut Vec<Decl>, open: &mut Vec<usize>) {
    let mark = open.len();
    for (i, s) in b.iter().enumerate() {
        match &s.kind {
            StmtKind::Let {
                name,
                name_span,
                value,
                ..
            } => {
                exprs(value, depth, decls, open);
                let rest = &b[i + 1..];
                let heat = heat_in(rest, name, depth);
                add(decls, open, name_span.start, heat);
            }
            StmtKind::For {
                var,
                var_span,
                iter,
                body,
            } => {
                match iter {
                    ForIter::Range(a, z) => {
                        exprs(a, depth, decls, open);
                        exprs(z, depth, decls, open);
                    }
                    ForIter::List(x) => exprs(x, depth, decls, open),
                }
                let heat = heat_in(body, var, depth + 1) + weight(depth + 1);
                let at = open.len();
                add(decls, open, var_span.start, heat);
                collect(body, depth + 1, decls, open);
                open.truncate(at);
            }
            StmtKind::While { cond, body } => {
                exprs(cond, depth + 1, decls, open);
                collect(body, depth + 1, decls, open);
            }
            StmtKind::Assign { target, value } => {
                exprs(target, depth, decls, open);
                exprs(value, depth, decls, open);
            }
            StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                exprs(e, depth, decls, open)
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    open.truncate(mark);
}

/// A new declaration, inside the scope of every open one.
fn add(decls: &mut Vec<Decl>, open: &mut Vec<usize>, key: usize, heat: u64) {
    let idx = decls.len();
    for &o in open.iter() {
        decls[o].inside.push(idx);
    }
    decls.push(Decl {
        key,
        heat,
        inside: Vec::new(),
    });
    open.push(idx);
}

/// The blocks inside an expression (`if`, `match`) can declare variables too.
fn exprs(e: &Expr, depth: u32, decls: &mut Vec<Decl>, open: &mut Vec<usize>) {
    // each_child calls one closure at a time, so the two never borrow at once.
    let st = std::cell::RefCell::new((decls, open));
    each_child(
        e,
        &mut |x| {
            let (d, o) = &mut *st.borrow_mut();
            exprs(x, depth, d, o)
        },
        &mut |b| {
            let (d, o) = &mut *st.borrow_mut();
            collect(b, depth, d, o)
        },
    );
}

/// The score of `name` in these statements: each use, weighted by its loop depth.
fn heat_in(b: &[Stmt], name: &str, depth: u32) -> u64 {
    b.iter().map(|s| heat_stmt(s, name, depth)).sum()
}

fn heat_stmt(s: &Stmt, name: &str, depth: u32) -> u64 {
    match &s.kind {
        StmtKind::Let { value, .. } => heat_expr(value, name, depth),
        StmtKind::Assign { target, value } => {
            heat_expr(target, name, depth) + heat_expr(value, name, depth)
        }
        StmtKind::While { cond, body } => {
            heat_expr(cond, name, depth + 1) + heat_in(body, name, depth + 1)
        }
        StmtKind::For { iter, body, .. } => {
            let i = match iter {
                ForIter::Range(a, z) => heat_expr(a, name, depth) + heat_expr(z, name, depth),
                ForIter::List(x) => heat_expr(x, name, depth),
            };
            i + heat_in(body, name, depth + 1)
        }
        StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
            heat_expr(e, name, depth)
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => 0,
    }
}

fn heat_expr(e: &Expr, name: &str, depth: u32) -> u64 {
    let total = std::cell::Cell::new(match &e.kind {
        ExprKind::Var(n) if n == name => weight(depth),
        _ => 0,
    });
    each_child(
        e,
        &mut |x| total.set(total.get() + heat_expr(x, name, depth)),
        &mut |b| total.set(total.get() + heat_in(b, name, depth)),
    );
    total.get()
}

#[cfg(test)]
mod tests {
    use super::reserve;

    fn parse(src: &str) -> crate::ast::Block {
        let toks = crate::lexer::lex(src, 0).unwrap();
        let (m, _) = crate::parser::parse(toks, 0, "main", false).unwrap();
        m.funcs[0].body.clone()
    }

    /// Counters used once per pass leave the registers to the inner loop's variables.
    #[test]
    fn inner_loop_variables_come_first() {
        let src = "fn f(n: Int) -> Int {\n  var total = 0\n  var count = 0\n  for i in 0..n {\n    count += 1\n    var acc = 0\n    for j in 0..n {\n      acc += j\n    }\n    total += acc\n  }\n  total + count\n}\n";
        let body = parse(src);
        let r = reserve(&body);
        let at = |s: &str| src.find(s).unwrap();
        // `total` and `count` (used once per outer pass) wait for `acc` and `j`.
        assert!(r.get(&at("total = 0")).copied().unwrap_or(0) >= 2, "{r:?}");
        assert!(r.get(&at("count = 0")).copied().unwrap_or(0) >= 2, "{r:?}");
        // Nothing hotter comes after the inner loop's own variable.
        assert_eq!(r.get(&at("j in")), None, "{r:?}");
    }
}

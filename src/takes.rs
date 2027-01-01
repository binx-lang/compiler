//! Which entries are taken out of their Map or list, and which fields out of
//! their value, as they're put back.
//!
//!   var lines = by_city[city] ?? []
//!   lines.push(order)
//!   by_city[city] = lines
//!
//! This is how a value inside a Map is changed. Read as usual, the Map would
//! still hold the old list beside `lines`, and `push` would copy all of it,
//! each time. But nobody sees what the Map holds until the last line, which
//! replaces it. So the first line can take the value itself, and leave the
//! entry empty meanwhile. The same for a field:
//!
//!   var lines = self.lines
//!   lines[i] = order
//!   self.lines = lines
//!
//! And on one line, `by_city[city] = sorted(by_city[city] ?? [])`: the function
//! gets the value itself. (`x = f(x)`, without a key: check::handed_over.)
//!
//! It only has to be right when it says "taken"; when it isn't sure, it says
//! nothing, and the value is copied as always. So the two lines are in the
//! same block, and between them:
//!
//! - the variable the Map is in isn't named at all, nor declared again (but
//!   its other fields may be used, when what's taken is in a field);
//! - nothing leaves the block: no `return`, `break`, `continue`, and no
//!   failure passed up. (A crash ends the process, and the Map with it.)
//! - the key can't change: it's written out, or a variable (or a field of
//!   one) that isn't assigned or declared again.

use std::collections::HashSet;

use crate::ast::*;
use crate::check::{Callee, Checked, Type};

/// The reads of an entry in `f` (by expression) that take it.
pub fn taken(chk: &Checked, f: &Func) -> HashSet<usize> {
    let mut out = HashSet::new();
    block(chk, &f.body, &mut out);
    out
}

fn block(chk: &Checked, b: &Block, out: &mut HashSet<usize>) {
    for (i, s) in b.iter().enumerate() {
        if let StmtKind::Let { name, value, .. } = &s.kind {
            if let Some(id) = entry(chk, name, value, &b[i + 1..]) {
                out.insert(id);
            }
        }
        if let StmtKind::Assign { target, value } = &s.kind {
            out.extend(argument(chk, target, value));
        }
        let cell = std::cell::RefCell::new(&mut *out);
        each_part(
            s,
            &mut |e| inside(chk, e, &mut cell.borrow_mut()),
            &mut |b| block(chk, b, &mut cell.borrow_mut()),
        );
    }
}

/// The blocks inside an expression.
fn inside(chk: &Checked, e: &Expr, out: &mut HashSet<usize>) {
    let cell = std::cell::RefCell::new(out);
    each_child(
        e,
        &mut |x| inside(chk, x, &mut cell.borrow_mut()),
        &mut |b| block(chk, b, &mut cell.borrow_mut()),
    );
}

/// The expressions and the blocks of a statement.
fn each_part(s: &Stmt, f: &mut dyn FnMut(&Expr), g: &mut dyn FnMut(&Block)) {
    match &s.kind {
        StmtKind::Let { value: e, .. }
        | StmtKind::Expr(e)
        | StmtKind::Spawn(e)
        | StmtKind::Return(Some(e)) => f(e),
        StmtKind::Assign { target, value } => {
            f(target);
            f(value);
        }
        StmtKind::While { cond, body } => {
            f(cond);
            g(body);
        }
        StmtKind::For { iter, body, .. } => {
            match iter {
                ForIter::List(x) => f(x),
                ForIter::Range(a, z) => {
                    f(a);
                    f(z);
                }
            }
            g(body);
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
    }
}

/// `var name = value` reads an entry that one of the lines `after` puts back:
/// the expression that reads it.
fn entry(chk: &Checked, name: &str, value: &Expr, after: &[Stmt]) -> Option<usize> {
    let mut keys = Vec::new();
    let (read, look) = big_entry(chk, value, &mut keys)?;
    if name == look.root || look.keys.contains(&name) {
        return None;
    }
    // A computed key of the target stands in a `let` before the line (the parser's
    // hoist_indexes).
    let mut lets: Vec<(&str, &Expr)> = Vec::new();
    for s in after {
        if let StmtKind::Let { name, value, .. } = &s.kind {
            if name.starts_with("_$ix") {
                lets.push((name, value));
            }
        }
        if let StmtKind::Assign { target, value } = &s.kind {
            if same(target, read, &lets) {
                return look.quiet(value).then_some(read.id);
            }
        }
        if !look.quiet_stmt(s) {
            return None;
        }
    }
    None
}

/// `target = f(target, ...)`: the argument that reads the entry it replaces.
fn argument(chk: &Checked, target: &Expr, value: &Expr) -> Option<usize> {
    if !matches!(chk.callees[value.id], Some(Callee::Func { .. })) {
        return None;
    }
    let (recv, args) = match &value.kind {
        ExprKind::Call { args, .. } => (None, args),
        ExprKind::Method { recv, args, .. } => (Some(&**recv), args),
        _ => return None,
    };
    let args = || args.iter().map(|a| &a.value);
    for a in args() {
        let mut keys = Vec::new();
        let Some((read, look)) = big_entry(chk, a, &mut keys) else {
            continue;
        };
        if matches!(read.kind, ExprKind::Index { .. })
            && same(target, read, &[])
            && chk.json[a.id].is_none()
            && recv
                .into_iter()
                .chain(args())
                .all(|x| std::ptr::eq(x, a) || look.quiet(x))
        {
            return Some(read.id);
        }
    }
    None
}

/// `value` reads an entry, or a field, that a change would copy: the
/// expression that reads it, and what may not be touched while it's out.
fn big_entry<'e, 'k>(
    chk: &Checked,
    value: &'e Expr,
    keys: &'k mut Vec<&'e str>,
) -> Option<(&'e Expr, Look<'k>)>
where
    'e: 'k,
{
    let (read, other) = match &value.kind {
        ExprKind::Coalesce(l, r) => (&**l, Some(&**r)),
        _ => (value, None),
    };
    let item = match &read.kind {
        ExprKind::Index { base, .. } => match &chk.types[base.id] {
            Type::Map(_, v) if other.is_some() => &**v,
            Type::List(v) if other.is_none() => &**v,
            _ => return None,
        },
        ExprKind::Field { .. } if other.is_none() => &chk.types[read.id],
        _ => return None,
    };
    // What a change copies. (Not an optional: empty is how it says `none`.)
    let big = matches!(item, Type::List(_) | Type::Map(..) | Type::Struct(_));
    if !big || chk.wrap[read.id] {
        return None;
    }
    let place = as_place(read)?;
    for s in &place.steps {
        if let Step::Index { index, .. } = s {
            key(index, keys)?;
        }
    }
    let look = Look {
        root: place.root,
        keys,
        field: match place.steps.first() {
            Some(Step::Field { name, .. }) => Some(name),
            _ => None,
        },
    };
    if other.is_some_and(|r| !look.quiet(r)) {
        return None;
    }
    Some((read, look))
}

/// A key that gives the same each time it's read: the variables it's made of.
fn key<'e>(e: &'e Expr, vars: &mut Vec<&'e str>) -> Option<()> {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Str(_) => {}
        ExprKind::Var(n) => vars.push(n),
        ExprKind::Field { base, .. } => key(base, vars)?,
        // `out["k{i % 2}"]`, `rows[y * width + x]`: made of those, and of nothing else.
        ExprKind::Binary(_, a, b) => {
            key(a, vars)?;
            key(b, vars)?;
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    key(x, vars)?;
                }
            }
        }
        _ => return None,
    }
    Some(())
}

/// The same place, written twice. `lets`: what the names in `a` stand for.
fn same(a: &Expr, b: &Expr, lets: &[(&str, &Expr)]) -> bool {
    if let ExprKind::Var(n) = &a.kind {
        if let Some((_, value)) = lets.iter().find(|(name, _)| name == n) {
            return same(value, b, lets);
        }
    }
    match (&a.kind, &b.kind) {
        (ExprKind::Int(a), ExprKind::Int(b)) => a == b,
        (ExprKind::Str(a), ExprKind::Str(b)) => a == b,
        (ExprKind::Var(a), ExprKind::Var(b)) => a == b,
        (
            ExprKind::Field {
                base: a, name: x, ..
            },
            ExprKind::Field {
                base: b, name: y, ..
            },
        ) => x == y && same(a, b, lets),
        (ExprKind::Index { base: a, index: x }, ExprKind::Index { base: b, index: y }) => {
            same(a, b, lets) && same(x, y, lets)
        }
        (ExprKind::Binary(o, a, x), ExprKind::Binary(p, b, y)) => {
            o == p && same(a, b, lets) && same(x, y, lets)
        }
        (ExprKind::Interp(a), ExprKind::Interp(b)) => {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| match (a, b) {
                    (InterpPart::Lit(a), InterpPart::Lit(b)) => a == b,
                    (InterpPart::Expr(a), InterpPart::Expr(b)) => same(a, b, lets),
                    _ => false,
                })
        }
        _ => false,
    }
}

struct Look<'a> {
    root: &'a str,
    keys: &'a [&'a str],
    /// The field of `root` that the entry is in, or is.
    field: Option<&'a str>,
}

impl Look<'_> {
    fn declares(&self, n: &str) -> bool {
        n == self.root || self.keys.contains(&n)
    }

    /// `root.other`, when the entry is in another field of `root`.
    fn beside(&self, e: &Expr) -> bool {
        match (&e.kind, self.field) {
            (ExprKind::Field { base, name, .. }, Some(field)) => {
                name != field && matches!(&base.kind, ExprKind::Var(n) if n == self.root)
            }
            _ => false,
        }
    }

    /// Runs to its end, and has nothing to do with the entry or its key.
    fn quiet(&self, e: &Expr) -> bool {
        if self.beside(e) {
            return true;
        }
        match &e.kind {
            ExprKind::Var(n) if n == self.root => return false,
            // A function in a variable, or one that changes it.
            ExprKind::Call { name, .. } if name == self.root => return false,
            ExprKind::Try(_) => return false,
            ExprKind::Match { arms, .. } => {
                if arms
                    .iter()
                    .flat_map(|a| a.pat.binds())
                    .any(|n| self.declares(n))
                {
                    return false;
                }
            }
            ExprKind::Closure { params, .. } => {
                if params.iter().any(|p| self.declares(&p.name)) {
                    return false;
                }
            }
            _ => {}
        }
        let ok = std::cell::Cell::new(true);
        each_child(e, &mut |x| ok.set(ok.get() && self.quiet(x)), &mut |b| {
            ok.set(ok.get() && b.iter().all(|s| self.quiet_stmt(s)))
        });
        ok.get()
    }

    fn quiet_stmt(&self, s: &Stmt) -> bool {
        let fine = match &s.kind {
            StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue => false,
            StmtKind::Let { name, .. } => !self.declares(name),
            StmtKind::For { var, .. } => !self.declares(var),
            StmtKind::Assign { target, .. } => {
                // (A key may be in another field: it can't change.)
                as_place(target).is_some_and(|p| {
                    !self.declares(p.root)
                        || self.keys.is_empty()
                            && matches!(
                                (p.steps.first(), self.field),
                                (Some(Step::Field { name, .. }), Some(field)) if *name != field
                            )
                })
            }
            _ => true,
        };
        let ok = std::cell::Cell::new(fine);
        each_part(s, &mut |e| ok.set(ok.get() && self.quiet(e)), &mut |b| {
            ok.set(ok.get() && b.iter().all(|s| self.quiet_stmt(s)))
        });
        ok.get()
    }
}

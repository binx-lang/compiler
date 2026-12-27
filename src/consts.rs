//! Constants: `let NAME = value` written outside functions.
//!
//! A constant's value must be known when the program compiles: number,
//! text and true/false literals, lists and maps of them, arithmetic and
//! comparisons on them, text with `{...}` parts made of them, and other
//! constants. No calls: `let STARTED = time.now()` is an error, since that
//! is only known while the program runs.
//!
//! How it works: each constant becomes a hidden function `NAME$let()` that
//! returns its value (`$` can't appear in a BinX name, so it never clashes),
//! and the checker turns each use of `NAME` (or `module.NAME`) into a call
//! of it, after checking the name isn't a local variable. Once everything is
//! checked, `inline` puts a number, a text or true/false in place of the
//! call, so a constant costs what its value costs; lists, maps and the rest
//! stay calls.
//!
//! The rules that keep one name with one meaning:
//! - a constant's name can't also be a function or type of its module, or
//!   another constant's;
//! - no local variable, parameter or loop variable can reuse it (checked by
//!   the checker, where scopes are known);
//! - constants can't refer to each other in a circle.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type};
use crate::diag::{Diag, Span};

/// The hidden function holding constant `name`.
pub fn hidden(name: &str) -> String {
    format!("{name}$let")
}

/// Is `name` (a function's name) a constant's hidden function?
pub fn is_hidden(name: &str) -> bool {
    name.ends_with("$let")
}

/// Puts simple constants' values where they're used (see the top of this
/// file). For the program as it's compiled only, after every check: errors
/// and editors still see the constant's name.
pub fn inline(prog: &mut Program, chk: &Checked) {
    let bodies: HashMap<String, &Expr> = prog
        .funcs
        .iter()
        .filter(|f| is_hidden(&f.name))
        .filter_map(|f| match f.body.last().map(|s| &s.kind) {
            Some(StmtKind::Expr(e)) => Some((symbol(&f.module, &f.name, false), e)),
            _ => None,
        })
        .collect();
    let values: HashMap<String, (ExprKind, Type)> = bodies
        .iter()
        .filter_map(|(sym, e)| {
            Some((
                sym.clone(),
                (value(e, &bodies, chk)?, chk.types[e.id].clone()),
            ))
        })
        .collect();
    let called = |e: &Expr| match chk.callees.get(e.id) {
        Some(Some(Callee::Func { sym, .. })) => values.get(sym),
        _ => None,
    };
    // Shifting by a number written outside 0 to 63 doesn't compile, and the
    // back ends count on it: such a constant stays a call, whose value is
    // checked as the program runs.
    let mut keep = HashSet::new();
    each_expr_mut(prog, &mut |e| {
        if let ExprKind::Binary(BinOp::Shl | BinOp::Shr, _, by) = &e.kind {
            if matches!(called(by), Some((ExprKind::Int(k), _)) if !(0..=63).contains(k)) {
                keep.insert(by.id);
            }
        }
        // (`let LIMIT: Int? = 5` holds an optional, not a number.)
        if let Some((v, _)) = called(e).filter(|(_, ty)| *ty == chk.types[e.id]) {
            if !keep.contains(&e.id) {
                e.kind = v.clone();
            }
        }
    });
}

/// A constant's value as a literal, if it's simple: numbers, text without
/// parts, true/false, and Int arithmetic that can't fail.
fn value(e: &Expr, bodies: &HashMap<String, &Expr>, chk: &Checked) -> Option<ExprKind> {
    let int = |e: &Expr| match value(e, bodies, chk) {
        Some(ExprKind::Int(v)) => Some(v),
        _ => None,
    };
    let v = match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Decimal(_) => e.kind.clone(),
        ExprKind::Unary(UnOp::Neg, x) => match value(x, bodies, chk)? {
            ExprKind::Int(v) => ExprKind::Int(v.checked_neg()?),
            ExprKind::Float(bits) => ExprKind::Float((-f64::from_bits(bits)).to_bits()),
            _ => return None,
        },
        ExprKind::Binary(op, l, r) => {
            let (l, r) = (int(l)?, int(r)?);
            ExprKind::Int(match op {
                BinOp::Add => l.checked_add(r)?,
                BinOp::Sub => l.checked_sub(r)?,
                BinOp::Mul => l.checked_mul(r)?,
                BinOp::Div => l.checked_div(r)?,
                BinOp::Rem => l.checked_rem(r)?,
                _ => return None,
            })
        }
        ExprKind::Call { .. } | ExprKind::Method { .. } => match chk.callees.get(e.id) {
            Some(Some(Callee::Func { sym, .. })) => value(bodies.get(sym)?, bodies, chk)?,
            _ => return None,
        },
        _ => return None,
    };
    // The smallest Int has no positive twin, which the back ends look at.
    (!matches!(v, ExprKind::Int(i64::MIN))).then_some(v)
}

/// Checks the program's constants and adds their hidden functions.
pub fn prepare(prog: &mut Program) -> Result<(), Diag> {
    if prog.consts.is_empty() {
        return Ok(());
    }

    // Names: unique per module, and not a function's or a type's.
    let mut seen: HashMap<(String, String), Span> = HashMap::new();
    for c in &prog.consts {
        if let Some(first) = seen.insert((c.module.clone(), c.name.clone()), c.span) {
            let _ = first;
            return Err(
                Diag::new(format!("constant `{}` is defined twice", c.name), c.span)
                    .help("each name means one thing in a file: rename one of them"),
            );
        }
        if prog
            .funcs
            .iter()
            .any(|f| f.module == c.module && f.method.is_none() && f.name == c.name)
        {
            return Err(Diag::new(format!("`{}` is already the name of a function", c.name), c.span)
                .help("each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)"));
        }
        if prog
            .types
            .iter()
            .any(|t| t.module == c.module && t.name == c.name)
        {
            return Err(Diag::new(format!("`{}` is already the name of a type", c.name), c.span)
                .help("each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)"));
        }
    }

    // Values: fixed when compiling, and no circles.
    let names: HashSet<(String, String)> = seen.keys().cloned().collect();
    let mut refs: HashMap<(String, String), Vec<((String, String), Span)>> = HashMap::new();
    for c in &prog.consts {
        let mut uses = Vec::new();
        fixed(
            &c.value,
            &c.module,
            &names,
            &prog.imports,
            &prog.aliases,
            &mut uses,
        )?;
        refs.insert((c.module.clone(), c.name.clone()), uses);
    }
    for c in &prog.consts {
        let start = (c.module.clone(), c.name.clone());
        let mut path = vec![c.name.clone()];
        circle(&start, &start, &refs, &mut path, &mut HashSet::new()).map_err(|chain| {
            Diag::new(
                format!("constant `{}` is defined through itself", c.name),
                c.span,
            )
            .help(format!("{}: give one of them a value of its own", chain))
        })?;
    }

    // The hidden functions.
    let mut types: HashMap<(String, String), TypeExpr> = HashMap::new();
    for c in &prog.consts {
        let ty = match &c.ty {
            Some(t) => t.clone(),
            None => infer(&c.value, &c.module, prog, &mut types, &mut HashSet::new())?,
        };
        types.insert((c.module.clone(), c.name.clone()), ty);
    }
    let mut funcs = Vec::new();
    for c in &prog.consts {
        let ty = types[&(c.module.clone(), c.name.clone())].clone();
        funcs.push(Func {
            module: c.module.clone(),
            is_extern: false,
            name: hidden(&c.name),
            name_span: c.span,
            params: Vec::new(),
            ret: Some(ty),
            body: vec![Stmt {
                kind: StmtKind::Expr(c.value.clone()),
                span: c.value.span,
            }],
            attrs: vec![Attr {
                name: "inline".into(),
                args: Vec::new(),
                span: c.span,
            }],
            method: None,
            private: false,
            generics: Vec::new(),
        });
    }
    prog.funcs.extend(funcs);
    Ok(())
}

/// Checks `e` is known when compiling, collecting the constants it uses.
fn fixed(
    e: &Expr,
    module: &str,
    names: &HashSet<(String, String)>,
    imports: &HashMap<String, Vec<String>>,
    aliases: &HashMap<String, HashMap<String, String>>,
    uses: &mut Vec<((String, String), Span)>,
) -> Result<(), Diag> {
    let not_fixed = |what: &str| {
        Diag::new(format!("a constant's value must be known when the program compiles, and {what} isn't"), e.span)
            .help("constants hold numbers, text, true/false, lists and maps of them, and arithmetic on them. For a value computed while the program runs, use a function, or `let` inside one")
    };
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::BigInt
        | ExprKind::Decimal(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_) => Ok(()),
        ExprKind::Var(n) => {
            let key = (module.to_string(), n.clone());
            if names.contains(&key) {
                uses.push((key, e.span));
                Ok(())
            } else {
                Err(Diag::new(format!("`{n}` isn't a constant"), e.span)
                    .help("a constant can use other constants (`let B = A * 2`), not variables or functions"))
            }
        }
        ExprKind::Field { base, name, .. } => {
            if let ExprKind::Var(m) = &base.kind {
                let target = imports.get(module).filter(|l| l.contains(m)).map(|_| {
                    aliases
                        .get(module)
                        .and_then(|a| a.get(m))
                        .cloned()
                        .unwrap_or_else(|| m.clone())
                });
                if let Some(t) = target {
                    let key = (t, name.clone());
                    if names.contains(&key) {
                        uses.push((key, e.span));
                        return Ok(());
                    }
                }
            }
            Err(not_fixed("a field"))
        }
        ExprKind::Unary(_, x) => fixed(x, module, names, imports, aliases, uses),
        ExprKind::Binary(_, l, r) => {
            fixed(l, module, names, imports, aliases, uses)?;
            fixed(r, module, names, imports, aliases, uses)
        }
        ExprKind::List(items) => items
            .iter()
            .try_for_each(|x| fixed(x, module, names, imports, aliases, uses)),
        ExprKind::Map(entries) => entries.iter().try_for_each(|(k, v)| {
            fixed(k, module, names, imports, aliases, uses)?;
            fixed(v, module, names, imports, aliases, uses)
        }),
        ExprKind::Interp(parts) => parts.iter().try_for_each(|p| match p {
            InterpPart::Expr(x) => fixed(x, module, names, imports, aliases, uses),
            _ => Ok(()),
        }),
        ExprKind::Call { name, .. } => Err(not_fixed(&format!("calling `{name}`"))),
        ExprKind::Method { name, .. } => Err(not_fixed(&format!("calling `{name}`"))),
        _ => Err(not_fixed("this")),
    }
}

/// Follows constant `at`'s references; `Err(chain)` when one leads back to `start`.
fn circle(
    start: &(String, String),
    at: &(String, String),
    refs: &HashMap<(String, String), Vec<((String, String), Span)>>,
    path: &mut Vec<String>,
    done: &mut HashSet<(String, String)>,
) -> Result<(), String> {
    for (next, _) in refs.get(at).into_iter().flatten() {
        path.push(next.1.clone());
        if next == start {
            return Err(path.join(" uses "));
        }
        if done.insert(next.clone()) {
            circle(start, next, refs, path, done)?;
        }
        path.pop();
    }
    Ok(())
}

/// The type of a constant written without one, from its value.
fn infer(
    e: &Expr,
    module: &str,
    prog: &Program,
    known: &mut HashMap<(String, String), TypeExpr>,
    busy: &mut HashSet<(String, String)>,
) -> Result<TypeExpr, Diag> {
    let named = |n: &str| TypeExpr::Named(n.into(), e.span);
    let write_it = |what: &str| {
        Diag::new(
            format!("can't tell the type of this constant from {what}"),
            e.span,
        )
        .help(if what.contains("map") {
            "write its type: `let SCORES: Map[String, Int] = {}`"
        } else if what.contains("list") {
            "write its type: `let NAMES: List[String] = []`"
        } else {
            "write its type: `let NAME: Decimal = 9.99`, `let NAMES: List[String] = []`"
        })
    };
    Ok(match &e.kind {
        ExprKind::Int(_) => named("Int"),
        ExprKind::Float(_) => named("Float"),
        ExprKind::Decimal(_) => named("Decimal"),
        ExprKind::BigInt => return Err(write_it("a number this large (only a Decimal holds it)")),
        ExprKind::Bool(_) => named("Bool"),
        ExprKind::Str(_) | ExprKind::Interp(_) => named("String"),
        ExprKind::Var(_) | ExprKind::Field { .. } => {
            let key = match &e.kind {
                ExprKind::Var(n) => (module.to_string(), n.clone()),
                ExprKind::Field { base, name, .. } => {
                    let m = match &base.kind {
                        ExprKind::Var(m) => m.clone(),
                        _ => return Err(write_it("this")),
                    };
                    let target = prog
                        .aliases
                        .get(module)
                        .and_then(|a| a.get(&m))
                        .cloned()
                        .unwrap_or(m);
                    (target, name.clone())
                }
                _ => unreachable!(),
            };
            if let Some(t) = known.get(&key) {
                return Ok(t.clone());
            }
            let c = prog
                .consts
                .iter()
                .find(|c| c.module == key.0 && c.name == key.1);
            let Some(c) = c else {
                return Err(write_it("this"));
            };
            if !busy.insert(key.clone()) {
                return Err(write_it("this"));
            }
            let t = match &c.ty {
                Some(t) => t.clone(),
                None => infer(&c.value, &c.module, prog, known, busy)?,
            };
            known.insert(key, t.clone());
            t
        }
        ExprKind::Unary(UnOp::Not, _) => named("Bool"),
        ExprKind::Unary(_, x) => infer(x, module, prog, known, busy)?,
        ExprKind::Binary(op, l, r) => {
            if matches!(
                op,
                BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
                    | BinOp::And
                    | BinOp::Or
            ) {
                named("Bool")
            } else {
                let lt = infer(l, module, prog, known, busy)?;
                // Int with Float is the checker's to report; the left side decides here.
                let _ = r;
                lt
            }
        }
        ExprKind::List(items) => match items.first() {
            Some(x) => TypeExpr::List(Box::new(infer(x, module, prog, known, busy)?), e.span),
            None => return Err(write_it("an empty list")),
        },
        ExprKind::Map(entries) => match entries.first() {
            Some((k, v)) => TypeExpr::Map(
                Box::new(infer(k, module, prog, known, busy)?),
                Box::new(infer(v, module, prog, known, busy)?),
                e.span,
            ),
            None => return Err(write_it("an empty map")),
        },
        _ => return Err(write_it("this")),
    })
}

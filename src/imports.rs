//! What an `import` line may say, beyond `import stats`:
//!
//! - `import math as m`: the module is called `m` in this file (and only
//!   `m`: `math.` isn't there). The loaders record it in
//!   `Program::aliases`, as they do for a package's own modules.
//! - `import stats.{average, median}`: those names also work without
//!   `stats.` in this file. `named` turns each use into `stats.average`
//!   before checking, so the rest of the compiler sees one spelling.
//!
//! The rules keep one name, one meaning: a name listed in braces can't
//! also be a function, type, constant or variable of the file, two lines
//! can't bring the same name, and nothing changes what a call means
//! later. Without braces, a function from another file is always
//! `module.name`, so a new function in a package can never take over a
//! call of yours.

use std::collections::{HashMap, HashSet};

use crate::ast::{Expr, ExprKind, Import, Program, TypeExpr};
use crate::diag::{Diag, Span};
use crate::stdlib::STD;

/// Checks one `import` line against the ones above it in the same file.
pub fn once(import: &Import, so_far: &[String]) -> Result<(), Diag> {
    let m = &import.module;
    if let Some((a, span)) = &import.alias {
        if a == m {
            return Err(Diag::new(
                format!("`import {m} as {m}` gives `{m}` the name it already has"),
                *span,
            )
            .help(format!("write `import {m}`")));
        }
        if STD.iter().any(|(n, _)| n == a) {
            return Err(Diag::new(format!("`{a}` is the name of a standard module"), *span).help(
                format!("pick another name for `{m}`, so `{a}.` always means the standard `{a}` (docs/stdlib.md)"),
            ));
        }
    }
    let written = import.written();
    if so_far.iter().any(|w| w == written) {
        let span = import.alias.as_ref().map_or(import.span, |(_, s)| *s);
        return Err(Diag::new(format!("`{written}` is imported twice"), span)
            .help("each module is imported once per file: remove one of the two lines"));
    }
    let mut seen = HashSet::new();
    for (n, span) in &import.names {
        if !seen.insert(n) {
            return Err(Diag::new(format!("`{n}` is listed twice"), *span)
                .help(format!("remove one of them: `import {m}.{{{n}}}`")));
        }
    }
    Ok(())
}

/// `module` is already in the file, as `other`.
pub fn twice(module: &str, other: &str, span: Span) -> Diag {
    if module == other {
        Diag::new(format!("`{module}` is imported twice"), span)
            .help("each module is imported once per file: remove one of the two lines")
    } else {
        Diag::new(format!("`{module}` is already imported as `{other}`"), span).help(format!(
            "one name per module in a file: remove this line and write `{other}.` there"
        ))
    }
}

/// The built-in functions and words a listed name can't hide.
const BUILT_IN: &[&str] = &[
    "print",
    "channel",
    "channel_named",
    "panic",
    "error",
    "NotFound",
    "Invalid",
    "Unauthorized",
    "Forbidden",
    "Conflict",
    "Unavailable",
    "Failed",
    "assert",
    "assert_eq",
    "dump",
    "dd",
    "some",
    "none",
    "ok",
    "err",
    "self",
    "main",
    "Error",
    "Failure",
    "Int",
    "Float",
    "Decimal",
    "Bool",
    "String",
    "Bytes",
    "List",
    "Map",
    "Channel",
    "Process",
    "Json",
];

/// Resolves `import stats.{average}`: checks each listed name and turns
/// its uses in the file into `stats.average`.
pub fn named(prog: &mut Program, next_id: &mut usize) -> Result<(), Diag> {
    if prog.named.is_empty() {
        return Ok(());
    }
    let mut modules: Vec<String> = prog.named.keys().cloned().collect();
    modules.sort();
    for module in modules {
        let listed = prog.named[&module].clone();
        let mut names: HashMap<String, String> = HashMap::new();
        for (name, written, span) in &listed {
            let global = prog
                .aliases
                .get(&module)
                .and_then(|a| a.get(written))
                .cloned()
                .unwrap_or_else(|| written.clone());
            if let Some(other) = names.get(name) {
                return Err(Diag::new(
                    format!("`{name}` is imported from both `{other}` and `{written}`"),
                    *span,
                )
                .help(format!(
                    "take it from one of them, and write the other as `{written}.{name}`"
                )));
            }
            if BUILT_IN.contains(&name.as_str()) {
                return Err(Diag::new(format!("`{name}` is built into BinX"), *span).help(format!(
                    "a listed name can't hide it: remove `{name}` from the braces and write `{written}.{name}`"
                )));
            }
            if let Some(what) = declared(prog, &module, name) {
                return Err(Diag::new(format!("`{name}` is both imported from `{written}` and {what} of this file"), *span)
                    .help(format!("each name means one thing in a file: remove `{name}` from the braces and write `{written}.{name}`, or rename yours")));
            }
            if declared(prog, &global, name).is_none() {
                return Err(not_in(prog, &global, written, name, *span));
            }
            // Once it's known to be in the module, so the advice holds.
            if prog.imports.get(&module).is_some_and(|i| i.contains(name)) {
                return Err(Diag::new(
                    format!("`{name}` is the name of a module imported here"),
                    *span,
                )
                .help(format!("write `{written}.{name}`")));
            }
            let tests_it = module.is_empty() && prog.open_privates.contains(&global);
            if !tests_it
                && prog.funcs.iter().any(|f| {
                    f.module == global && f.method.is_none() && f.name == *name && f.private
                })
            {
                return Err(
                    Diag::new(format!("`{name}` is private to the `{written}` module"), *span)
                        .help(format!("it's a step inside `{written}`, which may change without notice: use the functions `{written}` offers (its docs list them)")),
                );
            }
            names.insert(name.clone(), written.clone());
        }
        let used = rewrite(prog, &module, &names, next_id);
        for (name, _, span) in &listed {
            if !used.contains(name) {
                prog.named_unused
                    .push((module.clone(), name.clone(), *span));
            }
        }
    }
    Ok(())
}

/// What `name` is in `module`, if it's declared there: "a function", ...
fn declared(prog: &Program, module: &str, name: &str) -> Option<&'static str> {
    if prog
        .funcs
        .iter()
        .any(|f| f.module == module && f.method.is_none() && f.name == name)
    {
        return Some("a function");
    }
    if prog
        .types
        .iter()
        .any(|t| t.module == module && t.name == name)
    {
        return Some("a type");
    }
    if prog
        .consts
        .iter()
        .any(|c| c.module == module && c.name == name)
    {
        return Some("a constant");
    }
    None
}

/// `name` isn't something `written` offers.
fn not_in(prog: &Program, global: &str, written: &str, name: &str, span: Span) -> Diag {
    let offered = prog
        .funcs
        .iter()
        .filter(|f| f.module == global && f.method.is_none() && !f.is_extern && !f.private)
        .map(|f| f.name.as_str())
        .chain(
            prog.types
                .iter()
                .filter(|t| t.module == global)
                .map(|t| t.name.as_str()),
        )
        .chain(
            prog.consts
                .iter()
                .filter(|c| c.module == global)
                .map(|c| c.name.as_str()),
        )
        .filter(|n| !n.contains('$'));
    let case = prog.types.iter().find(|t| {
        t.module == global
            && t.cases
                .as_ref()
                .is_some_and(|cs| cs.iter().any(|c| c.name == name))
    });
    let d = Diag::new(format!("`{written}` has no `{name}`"), span);
    if let Some(t) = case {
        return d.help(format!(
            "`{name}` is a case of `{}`: import the type (`import {written}.{{{}}}`); its cases are written `{written}.{name}`",
            t.name, t.name
        ));
    }
    let mut best: Option<(usize, &str)> = None;
    for n in offered {
        let d = distance(name, n);
        // At most 2 edits, and a third of the name: `json` isn't `sin`.
        if d <= 2 && d * 3 <= name.chars().count() && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, n));
        }
    }
    match best {
        Some((_, n)) => d.help(format!("did you mean `{n}`?")),
        None => d.help(format!(
            "functions, types and constants of `{written}` can be listed; methods are called on a value"
        )),
    }
}

/// Levenshtein distance.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + (ca != *cb) as usize).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Every use of a listed name in `module`'s code becomes `module.name`.
/// Returns the names it found used.
fn rewrite(
    prog: &mut Program,
    module: &str,
    names: &HashMap<String, String>,
    next_id: &mut usize,
) -> HashSet<String> {
    let used = std::cell::RefCell::new(HashSet::new());
    let mut fresh = |kind: ExprKind, span: Span| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let mut fix = |e: &mut Expr| match &mut e.kind {
        ExprKind::Call {
            name,
            name_span,
            args,
        } if names.contains_key(name.as_str()) => {
            used.borrow_mut().insert(name.clone());
            // Zero-width: written by the compiler, not in the source, so
            // the editor finds the name under the cursor, not this.
            let at = Span::new(name_span.start, name_span.start);
            let recv = fresh(ExprKind::Var(names[name.as_str()].clone()), at);
            e.kind = ExprKind::Method {
                recv: Box::new(recv),
                name: std::mem::take(name),
                name_span: *name_span,
                args: std::mem::take(args),
            };
        }
        ExprKind::Var(name) if names.contains_key(name.as_str()) => {
            used.borrow_mut().insert(name.clone());
            let at = Span::new(e.span.start, e.span.start);
            let base = fresh(ExprKind::Var(names[name.as_str()].clone()), at);
            e.kind = ExprKind::Field {
                base: Box::new(base),
                name: std::mem::take(name),
                name_span: e.span,
            };
        }
        ExprKind::Closure { params, ret, .. } => {
            for p in params.iter_mut().filter_map(|p| p.ty.as_mut()) {
                ty(p, names, &used);
            }
            if let Some(r) = ret {
                ty(r, names, &used);
            }
        }
        _ => {}
    };
    for f in prog.funcs.iter_mut().filter(|f| f.module == module) {
        for p in &mut f.params {
            ty(&mut p.ty, names, &used);
        }
        if let Some(r) = &mut f.ret {
            ty(r, names, &used);
        }
        crate::ast::each_expr_in_mut(&mut f.body, &mut fix);
        crate::ast::each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let crate::ast::StmtKind::Let { ty: Some(t), .. } = &mut s.kind {
                    ty(t, names, &used);
                }
            }
        });
    }
    for c in prog.consts.iter_mut().filter(|c| c.module == module) {
        if let Some(t) = &mut c.ty {
            ty(t, names, &used);
        }
        fix_expr(&mut c.value, &mut fix);
    }
    for t in prog.types.iter_mut().filter(|t| t.module == module) {
        for fd in &mut t.fields {
            ty(&mut fd.ty, names, &used);
        }
        for c in t.cases.iter_mut().flatten() {
            for fd in &mut c.fields {
                ty(&mut fd.ty, names, &used);
            }
        }
    }
    used.into_inner()
}

/// Runs `fix` on `e` and everything inside it.
fn fix_expr(e: &mut Expr, fix: &mut impl FnMut(&mut Expr)) {
    let mut b = vec![crate::ast::Stmt {
        kind: crate::ast::StmtKind::Expr(std::mem::replace(
            e,
            Expr {
                id: e.id,
                kind: ExprKind::None,
                span: e.span,
            },
        )),
        span: e.span,
    }];
    crate::ast::each_expr_in_mut(&mut b, fix);
    if let Some(crate::ast::Stmt {
        kind: crate::ast::StmtKind::Expr(x),
        ..
    }) = b.pop()
    {
        *e = x;
    }
}

/// A type written as a listed name becomes `module.Type`.
fn ty(
    t: &mut TypeExpr,
    names: &HashMap<String, String>,
    used: &std::cell::RefCell<HashSet<String>>,
) {
    match t {
        TypeExpr::Named(n, _) => {
            if let Some(m) = names.get(n.as_str()) {
                used.borrow_mut().insert(n.clone());
                *n = format!("{m}.{n}");
            }
        }
        TypeExpr::List(x, _)
        | TypeExpr::Chan(x, _)
        | TypeExpr::Received(x, _)
        | TypeExpr::Opt(x, _) => ty(x, names, used),
        TypeExpr::Map(k, v, _) => {
            ty(k, names, used);
            ty(v, names, used);
        }
        TypeExpr::Res(x, _) => {
            if let Some(x) = x {
                ty(x, names, used);
            }
        }
        TypeExpr::Fn(ps, r, _) => {
            for p in ps {
                ty(p, names, used);
            }
            if let Some(r) = r {
                ty(r, names, used);
            }
        }
        TypeExpr::Known(..) => {}
    }
}

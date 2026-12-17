//! What an editor asks about a program: the type under the cursor (hover),
//! where a name is declared (go to definition), and what can be written
//! here (completion). Answered from the compiler's own parse and type
//! check (`Loaded`), so the editor and `binx check` always agree.
//!
//! Offsets are the source map's (each file starts at its `base`).

use std::collections::HashSet;

use crate::ast::{
    Arm, Block, Expr, ExprKind, ForIter, Func, InterpPart, Pattern, StmtKind, TypeExpr,
};
use crate::check::{self, Callee, Checked, Type};
use crate::diag::Span;
use crate::Loaded;

/// A type as BinX code writes it.
pub fn type_name(c: &Checked, t: &Type) -> String {
    match t {
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "Bool".into(),
        Type::Str => "String".into(),
        Type::Bytes => "Bytes".into(),
        Type::Unit => "no value".into(),
        Type::Never => "unknown".into(),
        Type::Struct(i) => c.structs[*i].name.clone(),
        Type::Enum(i) => c.enums[*i].name.clone(),
        Type::List(x) => format!("List[{}]", type_name(c, x)),
        Type::Map(k, v) => format!("Map[{}, {}]", type_name(c, k), type_name(c, v)),
        Type::Chan(x) => format!("Channel[{}]", type_name(c, x)),
        Type::Opt(x) if **x == Type::Never => "none".into(),
        Type::Opt(x) => format!("{}?", type_name(c, x)),
        Type::Func(ps, r) => {
            let ps: Vec<String> = ps.iter().map(|p| type_name(c, p)).collect();
            match **r {
                Type::Unit => format!("fn({})", ps.join(", ")),
                _ => format!("fn({}) -> {}", ps.join(", "), type_name(c, r)),
            }
        }
        Type::Json => "Json".into(),
    }
}

fn contains(s: Span, at: usize) -> bool {
    s.start <= at && at <= s.end
}

/// Every expression of a block, outermost first.
pub fn each_expr<'a>(b: &'a Block, f: &mut dyn FnMut(&'a Expr)) {
    for s in b {
        match &s.kind {
            StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
                expr(value, f)
            }
            StmtKind::Return(v) => {
                if let Some(v) = v {
                    expr(v, f)
                }
            }
            StmtKind::Assign { target, value } => {
                expr(target, f);
                expr(value, f);
            }
            StmtKind::While { cond, body } => {
                expr(cond, f);
                each_expr(body, f);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::List(x) => expr(x, f),
                    ForIter::Range(a, b) => {
                        expr(a, f);
                        expr(b, f);
                    }
                }
                each_expr(body, f);
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    fn expr<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
        f(e);
        match &e.kind {
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        expr(x, f);
                    }
                }
            }
            ExprKind::List(items) => items.iter().for_each(|x| expr(x, f)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    expr(k, f);
                    expr(v, f);
                }
            }
            ExprKind::Unary(_, x) | ExprKind::Try(x) => expr(x, f),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                expr(l, f);
                expr(r, f);
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|a| expr(&a.value, f)),
            ExprKind::Method { recv, args, .. } => {
                expr(recv, f);
                args.iter().for_each(|a| expr(&a.value, f));
            }
            ExprKind::Field { base, .. } => expr(base, f),
            ExprKind::Index { base, index } => {
                expr(base, f);
                expr(index, f);
            }
            ExprKind::If { cond, then, els } => {
                expr(cond, f);
                each_expr(then, f);
                if let Some(b) = els {
                    each_expr(b, f);
                }
            }
            ExprKind::Match { scrut, arms } => {
                expr(scrut, f);
                for a in arms {
                    each_expr(&a.body, f);
                }
            }
            _ => {}
        }
    }
}

/// The function whose text holds `at`, if any (of your code: not the
/// standard library's).
fn func_at(l: &Loaded, at: usize) -> Option<&Func> {
    let file = l.sm.file_at(at);
    let end = file.base + file.text.len();
    l.prog.funcs.iter().find(|f| {
        f.name_span.start >= file.base && f.name_span.start <= end && {
            let last = f.body.last().map_or(f.name_span.end, |s| s.span.end);
            // The closing brace comes after the last statement: allow the rest
            // of that line and the next.
            let close = file.text[(last - file.base).min(file.text.len())..]
                .find('}')
                .map_or(last, |p| last + p + 1);
            contains(Span::new(f.name_span.start, close), at)
        }
    })
}

/// The innermost expression holding `at`.
fn expr_at(l: &Loaded, at: usize) -> Option<&Expr> {
    let f = func_at(l, at)?;
    let mut best: Option<&Expr> = None;
    each_expr(&f.body, &mut |e| {
        if contains(e.span, at)
            && best.is_none_or(|b| e.span.end - e.span.start <= b.span.end - b.span.start)
        {
            best = Some(e);
        }
    });
    best
}

/// A name in scope: a parameter, `let`/`var`, `for` variable or a name a
/// `match` case binds.
#[derive(Clone, Debug)]
pub struct Binding {
    pub name: String,
    pub span: Span,
    /// `name: Type`, or `let name: Type`.
    pub detail: String,
    pub ty: Option<Type>,
}

/// The names in scope at `at` inside `f`, innermost last.
fn scope_at(l: &Loaded, f: &Func, at: usize) -> Vec<Binding> {
    let mut st: Vec<Binding> = f
        .params
        .iter()
        .map(|p| Binding {
            name: p.name.clone(),
            span: p.span,
            detail: format!("{}: {}", p.name, l.sm.text(p.ty.span())),
            ty: None,
        })
        .collect();
    block(l, &f.body, at, &mut st);
    st
}

/// Walks `b` up to `at`, keeping the names declared before it. Returns
/// whether `at` is inside `b` (then the names stay in scope).
fn block(l: &Loaded, b: &Block, at: usize, st: &mut Vec<Binding>) -> bool {
    let mark = st.len();
    for s in b {
        if s.span.start > at {
            return true;
        }
        let inside = contains(s.span, at);
        match &s.kind {
            StmtKind::Let {
                name,
                name_span,
                mutable,
                ty,
                value,
            } => {
                if inside && !contains(*name_span, at) && expr_blocks(l, value, at, st) {
                    return true;
                }
                let t = l.checked.types.get(value.id).cloned();
                let shown = match ty {
                    Some(te) => l.sm.text(te.span()).to_string(),
                    None => t.as_ref().map_or("?".into(), |t| type_name(&l.checked, t)),
                };
                let kw = if *mutable { "var" } else { "let" };
                st.push(Binding {
                    name: name.clone(),
                    span: *name_span,
                    detail: format!("{kw} {name}: {shown}"),
                    ty: t,
                });
            }
            StmtKind::For {
                var,
                var_span,
                iter,
                body,
            } => {
                if inside {
                    let in_iter = match iter {
                        ForIter::List(x) => expr_blocks(l, x, at, st),
                        ForIter::Range(a, z) => {
                            expr_blocks(l, a, at, st) || expr_blocks(l, z, at, st)
                        }
                    };
                    if in_iter {
                        return true;
                    }
                    let t = match iter {
                        ForIter::Range(..) => Some(Type::Int),
                        ForIter::List(x) => match l.checked.types.get(x.id) {
                            Some(Type::List(t)) | Some(Type::Chan(t)) => Some((**t).clone()),
                            _ => None,
                        },
                    };
                    st.push(Binding {
                        name: var.clone(),
                        span: *var_span,
                        detail: format!(
                            "{var}: {}",
                            t.as_ref().map_or("?".into(), |t| type_name(&l.checked, t))
                        ),
                        ty: t,
                    });
                    block(l, body, at, st);
                    return true;
                }
            }
            StmtKind::While { cond, body } => {
                if inside {
                    if !expr_blocks(l, cond, at, st) {
                        block(l, body, at, st);
                    }
                    return true;
                }
            }
            StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                if inside {
                    expr_blocks(l, e, at, st);
                    return true;
                }
            }
            StmtKind::Assign { target, value } => {
                if inside {
                    if !expr_blocks(l, target, at, st) {
                        expr_blocks(l, value, at, st);
                    }
                    return true;
                }
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    // `at` is after this block: its names are out of scope.
    let after = b.last().is_some_and(|s| at > s.span.end);
    if after {
        st.truncate(mark);
    }
    !after
}

/// Goes into the blocks of `e` (if, match) that hold `at`. Returns
/// whether one did.
fn expr_blocks(l: &Loaded, e: &Expr, at: usize, st: &mut Vec<Binding>) -> bool {
    if !contains(e.span, at) {
        return false;
    }
    match &e.kind {
        ExprKind::If { cond, then, els } => {
            if expr_blocks(l, cond, at, st) {
                return true;
            }
            if block_holds(then, at) {
                return block(l, then, at, st);
            }
            if let Some(b) = els {
                if block_holds(b, at) {
                    return block(l, b, at, st);
                }
            }
            false
        }
        ExprKind::Match { scrut, arms } => {
            if expr_blocks(l, scrut, at, st) {
                return true;
            }
            for a in arms {
                if contains(a.pat_span, at) || block_holds(&a.body, at) {
                    bind_pattern(l, scrut, a, st);
                    return block(l, &a.body, at, st);
                }
            }
            false
        }
        ExprKind::Call { args, .. } => args.iter().any(|a| expr_blocks(l, &a.value, at, st)),
        ExprKind::Method { recv, args, .. } => {
            expr_blocks(l, recv, at, st) || args.iter().any(|a| expr_blocks(l, &a.value, at, st))
        }
        ExprKind::Binary(_, a, b) | ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
            expr_blocks(l, a, at, st) || expr_blocks(l, b, at, st)
        }
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Field { base: x, .. } => {
            expr_blocks(l, x, at, st)
        }
        _ => false,
    }
}

/// Whether `at` falls in a block: from its first statement to the end of
/// its last (the braces around it count too, roughly).
fn block_holds(b: &Block, at: usize) -> bool {
    match (b.first(), b.last()) {
        (Some(f), Some(z)) => f.span.start.saturating_sub(64) <= at && at <= z.span.end + 1,
        _ => false,
    }
}

/// The names a `match` case binds: `some(user)`, `Circle(r)`, `ok(v)`.
fn bind_pattern(l: &Loaded, scrut: &Expr, a: &Arm, st: &mut Vec<Binding>) {
    let t = l.checked.types.get(scrut.id);
    let mut add = |name: &str, ty: Option<Type>| {
        if name == "_" {
            return;
        }
        st.push(Binding {
            name: name.to_string(),
            span: a.pat_span,
            detail: format!(
                "{name}: {}",
                ty.as_ref().map_or("?".into(), |t| type_name(&l.checked, t))
            ),
            ty,
        });
    };
    match &a.pat {
        Pattern::Some(n) => add(
            n,
            match t {
                Some(Type::Opt(x)) => Some((**x).clone()),
                _ => None,
            },
        ),
        Pattern::Case(case, names) => {
            let fields = match t {
                Some(Type::Enum(eid)) => l.checked.enums[*eid]
                    .cases
                    .iter()
                    .map(|&sid| &l.checked.structs[sid])
                    .find(|s| s.name == *case || s.name.ends_with(&format!(".{case}")))
                    .map(|s| s.fields.clone()),
                _ => None,
            }
            .unwrap_or_default();
            for (i, n) in names.iter().enumerate() {
                add(n, fields.get(i).map(|(_, t)| t.clone()));
            }
        }
        _ => {}
    }
}

/// The function a callee resolves to.
fn callee_func<'a>(l: &'a Loaded, c: &Callee) -> Option<&'a Func> {
    match c {
        Callee::Func { sym, .. } => l
            .prog
            .funcs
            .iter()
            .find(|f| check::symbol(&f.module, &f.name, f.is_extern) == *sym),
        _ => None,
    }
}

/// `fn name(a: Int) -> Int`, as written.
fn signature(l: &Loaded, f: &Func) -> String {
    let ps: Vec<String> = f
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, l.sm.text(p.ty.span())))
        .collect();
    let ret = f
        .ret
        .as_ref()
        .map_or(String::new(), |r| format!(" -> {}", l.sm.text(r.span())));
    let module = if f.module.is_empty() || f.module.contains('$') {
        String::new()
    } else {
        format!("{}.", f.module)
    };
    format!("fn {module}{}({}){ret}", f.name, ps.join(", "))
}

/// The `#` comment lines right above `span`'s line: its documentation.
fn doc_above(l: &Loaded, span: Span) -> String {
    let file = l.sm.file_at(span.start);
    let local = span.start - file.base;
    let line_start = file.text[..local].rfind('\n').map_or(0, |p| p + 1);
    let mut lines = Vec::new();
    for line in file.text[..line_start].lines().rev() {
        let t = line.trim();
        if let Some(c) = t.strip_prefix('#') {
            lines.push(c.trim().to_string());
        } else if t.starts_with('@') {
            continue;
        } else {
            break;
        }
    }
    lines.reverse();
    lines.join("\n")
}

fn with_doc(code: String, doc: String) -> String {
    if doc.is_empty() {
        format!("```binx\n{code}\n```")
    } else {
        format!("```binx\n{code}\n```\n\n{doc}")
    }
}

fn type_decl<'a>(l: &'a Loaded, name: &str) -> Option<&'a crate::ast::TypeDecl> {
    l.prog
        .types
        .iter()
        .find(|t| check::qualify(&t.module, &t.name) == name || t.name == name)
}

/// The declaration a struct or enum case (by `Checked::structs` index) comes from.
fn struct_decl(l: &Loaded, sid: usize) -> Option<Span> {
    let s = &l.checked.structs[sid];
    let short = s.name.rsplit('.').next().unwrap_or(&s.name);
    match s.case_of {
        Some((eid, _)) => {
            let e = &l.checked.enums[eid];
            type_decl(l, &e.name)?
                .cases
                .as_ref()?
                .iter()
                .find(|c| c.name == short)
                .map(|c| c.span)
        }
        None => type_decl(l, &s.name).map(|t| t.name_span),
    }
}

/// What to show when hovering `at`: (the span it's about, Markdown).
pub fn hover(l: &Loaded, at: usize) -> Option<(Span, String)> {
    // Declarations: a function's or type's name, a parameter.
    for f in &l.prog.funcs {
        if contains(f.name_span, at) {
            return Some((
                f.name_span,
                with_doc(signature(l, f), doc_above(l, f.name_span)),
            ));
        }
        for p in &f.params {
            if contains(p.span, at) {
                return Some((
                    p.span,
                    with_doc(
                        format!("{}: {}", p.name, l.sm.text(p.ty.span())),
                        String::new(),
                    ),
                ));
            }
        }
    }
    for t in &l.prog.types {
        if contains(t.name_span, at) {
            return Some((
                t.name_span,
                with_doc(type_text(l, t), doc_above(l, t.name_span)),
            ));
        }
    }
    if let Some(f) = func_at(l, at) {
        // A `let`, `var` or `for` name.
        let st = scope_at(l, f, at);
        if let Some(b) = st
            .iter()
            .rev()
            .find(|b| contains(b.span, at) && b.span.end - b.span.start == b.name.len())
        {
            return Some((b.span, with_doc(b.detail.clone(), String::new())));
        }
    }
    let e = expr_at(l, at)?;
    let ty = |e: &Expr| l.checked.types.get(e.id).map(|t| type_name(&l.checked, t));
    match &e.kind {
        ExprKind::Call { name_span, .. } | ExprKind::Method { name_span, .. }
            if contains(*name_span, at) =>
        {
            match l.checked.callees.get(e.id).and_then(|c| c.as_ref()) {
                Some(c @ Callee::Func { .. }) => {
                    let f = callee_func(l, c)?;
                    Some((
                        *name_span,
                        with_doc(signature(l, f), doc_above(l, f.name_span)),
                    ))
                }
                Some(Callee::Ctor(sid)) => {
                    let s = &l.checked.structs[*sid];
                    let fields: Vec<String> = s
                        .fields
                        .iter()
                        .map(|(n, t)| format!("{n}: {}", type_name(&l.checked, t)))
                        .collect();
                    Some((
                        *name_span,
                        with_doc(format!("{}({})", s.name, fields.join(", ")), String::new()),
                    ))
                }
                _ => Some((*name_span, with_doc(ty(e)?, String::new()))),
            }
        }
        ExprKind::Field {
            name, name_span, ..
        } if contains(*name_span, at) => Some((
            *name_span,
            with_doc(format!("{name}: {}", ty(e)?), String::new()),
        )),
        ExprKind::Var(name) => Some((
            e.span,
            with_doc(format!("{name}: {}", ty(e)?), String::new()),
        )),
        _ => Some((e.span, with_doc(ty(e)?, String::new()))),
    }
}

/// `type User { name: String ... }`, as declared.
fn type_text(l: &Loaded, t: &crate::ast::TypeDecl) -> String {
    let field = |f: &crate::ast::FieldDecl| format!("  {}: {}", f.name, l.sm.text(f.ty.span()));
    match &t.cases {
        None => {
            let fs: Vec<String> = t.fields.iter().map(field).collect();
            format!("type {} {{\n{}\n}}", t.name, fs.join("\n"))
        }
        Some(cases) => {
            let cs: Vec<String> = cases
                .iter()
                .map(|c| {
                    if c.fields.is_empty() {
                        format!("  {}", c.name)
                    } else {
                        let fs: Vec<String> = c
                            .fields
                            .iter()
                            .map(|f| format!("{}: {}", f.name, l.sm.text(f.ty.span())))
                            .collect();
                        format!("  {}({})", c.name, fs.join(", "))
                    }
                })
                .collect();
            format!("enum {} {{\n{}\n}}", t.name, cs.join("\n"))
        }
    }
}

/// Where the name at `at` is declared.
pub fn definition(l: &Loaded, at: usize) -> Option<Span> {
    // On a declaration already: itself (editors then show its uses).
    for f in &l.prog.funcs {
        if contains(f.name_span, at) {
            return Some(f.name_span);
        }
    }
    for t in &l.prog.types {
        if contains(t.name_span, at) {
            return Some(t.name_span);
        }
    }
    if let Some(f) = func_at(l, at) {
        if let Some(p) = f.params.iter().find(|p| contains(p.span, at)) {
            return Some(p.span);
        }
        if let Some(b) = scope_at(l, f, at)
            .into_iter()
            .rev()
            .find(|b| contains(b.span, at) && b.span.end - b.span.start == b.name.len())
        {
            return Some(b.span);
        }
    }
    // A type written in a declaration: `user: User`, `-> Shape`.
    if let Some(span) = type_ref_at(l, at) {
        return Some(span);
    }
    let e = expr_at(l, at)?;
    let f = func_at(l, at)?;
    match &e.kind {
        ExprKind::Var(name) => {
            let st = scope_at(l, f, e.span.start);
            if let Some(b) = st.iter().rev().find(|b| &b.name == name) {
                return Some(b.span);
            }
            // A function used as a value, or a case without fields.
            if let Some(Some(sym)) = l.checked.fnrefs.get(e.id) {
                return l
                    .prog
                    .funcs
                    .iter()
                    .find(|g| check::symbol(&g.module, &g.name, g.is_extern) == *sym)
                    .map(|g| g.name_span);
            }
            match l.checked.types.get(e.id) {
                Some(Type::Enum(eid)) => {
                    let decl = type_decl(l, &l.checked.enums[*eid].name)?;
                    decl.cases
                        .as_ref()?
                        .iter()
                        .find(|c| &c.name == name)
                        .map(|c| c.span)
                }
                _ => None,
            }
        }
        ExprKind::Call { name_span, .. } | ExprKind::Method { name_span, .. }
            if contains(*name_span, at) =>
        {
            match l.checked.callees.get(e.id).and_then(|c| c.as_ref())? {
                c @ Callee::Func { .. } => callee_func(l, c).map(|g| g.name_span),
                Callee::Ctor(sid) => struct_decl(l, *sid),
                _ => None,
            }
        }
        ExprKind::Method { recv, .. } | ExprKind::Field { base: recv, .. }
            if contains(recv.span, at) =>
        {
            None
        }
        ExprKind::Field {
            base,
            name,
            name_span,
        } if contains(*name_span, at) => {
            let sid = match l.checked.types.get(base.id)? {
                Type::Struct(sid) => *sid,
                _ => return None,
            };
            let s = &l.checked.structs[sid];
            let decl = type_decl(l, &s.name)?;
            let fields = match (&decl.cases, s.case_of) {
                (Some(cases), Some(_)) => {
                    let short = s.name.rsplit('.').next().unwrap_or(&s.name);
                    &cases.iter().find(|c| c.name == short)?.fields
                }
                _ => &decl.fields,
            };
            fields.iter().find(|f| &f.name == name).map(|f| f.span)
        }
        _ => None,
    }
}

/// A type name written in a declaration, and the type it names.
fn type_ref_at(l: &Loaded, at: usize) -> Option<Span> {
    fn find(t: &TypeExpr, at: usize) -> Option<&str> {
        match t {
            TypeExpr::Named(n, s) => contains(*s, at).then_some(n.as_str()),
            TypeExpr::List(x, _) | TypeExpr::Chan(x, _) | TypeExpr::Opt(x, _) => find(x, at),
            TypeExpr::Res(x, _) => x.as_ref().and_then(|x| find(x, at)),
            TypeExpr::Map(k, v, _) => find(k, at).or_else(|| find(v, at)),
            TypeExpr::Fn(ps, r, _) => ps
                .iter()
                .find_map(|p| find(p, at))
                .or_else(|| r.as_ref().and_then(|r| find(r, at))),
        }
    }
    let mut exprs: Vec<&TypeExpr> = Vec::new();
    for f in &l.prog.funcs {
        exprs.extend(f.params.iter().map(|p| &p.ty));
        exprs.extend(f.ret.iter());
        let mut lets = Vec::new();
        fn lets_of<'a>(b: &'a Block, out: &mut Vec<&'a TypeExpr>) {
            for s in b {
                if let StmtKind::Let { ty: Some(t), .. } = &s.kind {
                    out.push(t);
                }
            }
        }
        lets_of(&f.body, &mut lets);
        exprs.extend(lets);
    }
    for t in &l.prog.types {
        exprs.extend(t.fields.iter().map(|f| &f.ty));
        if let Some(cases) = &t.cases {
            for c in cases {
                exprs.extend(c.fields.iter().map(|f| &f.ty));
            }
        }
    }
    let name = exprs.iter().find_map(|t| find(t, at))?;
    // `shapes.Shape` or `Shape`, from the module it's written in.
    let module = l
        .prog
        .funcs
        .iter()
        .find(|f| {
            f.params.iter().any(|p| contains(p.ty.span(), at))
                || f.ret.as_ref().is_some_and(|r| contains(r.span(), at))
        })
        .map(|f| f.module.clone())
        .unwrap_or_default();
    let (m, n) = match name.split_once('.') {
        Some((m, n)) => (m.to_string(), n),
        None => (module, name),
    };
    l.prog
        .types
        .iter()
        .find(|t| t.name == n && (t.module == m || m.is_empty()))
        .map(|t| t.name_span)
}

/// One completion.
#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
    /// LSP CompletionItemKind: 2 method, 3 function, 5 field, 6 variable,
    /// 9 module, 14 keyword, 20 enum case, 22 struct.
    pub kind: u32,
    pub detail: String,
}

pub const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "type", "enum", "if", "else", "while", "for", "in", "match", "return",
    "break", "continue", "and", "or", "not", "true", "false", "none", "import", "spawn",
];

const BUILTINS: &[(&str, &str)] = &[
    ("print", "print(value)"),
    ("channel", "channel() -> Channel[T]"),
    ("panic", "panic(message: String)"),
    ("error", "error(message: String) -> Error"),
    ("assert", "assert(condition: Bool)"),
    ("assert_eq", "assert_eq(got, want)"),
    ("dump", "dump(values...)"),
    ("dd", "dd(values...)"),
];

/// What can be written at `at`, in the module of the file there. `recv`:
/// the name before a `.` being typed (`user.` or `http.`), if any.
pub fn completions(l: &Loaded, at: usize, recv: Option<&str>) -> Vec<Item> {
    let mut out = Vec::new();
    let module = func_at(l, at)
        .map(|f| f.module.clone())
        .unwrap_or_else(|| module_of_file(l, at));
    let f = func_at(l, at);
    let scope = f.map(|f| scope_at(l, f, at)).unwrap_or_default();
    if let Some(r) = recv {
        // `http.`: the module's functions and types.
        let imports = l.prog.imports.get(&module).cloned().unwrap_or_default();
        if imports.iter().any(|i| i == r) && !scope.iter().any(|b| b.name == r) {
            let real = l
                .prog
                .aliases
                .get(&module)
                .and_then(|a| a.get(r))
                .cloned()
                .unwrap_or_else(|| r.to_string());
            for g in &l.prog.funcs {
                if g.module == real && !g.is_extern && !g.name.starts_with('_') {
                    out.push(Item {
                        label: g.name.clone(),
                        kind: 3,
                        detail: signature(l, g),
                    });
                }
            }
            for t in &l.prog.types {
                if t.module == real {
                    out.push(Item {
                        label: t.name.clone(),
                        kind: 22,
                        detail: format!("type {}", t.name),
                    });
                }
            }
            return out;
        }
        // `user.`: the value's fields and methods.
        let ty = scope
            .iter()
            .rev()
            .find(|b| b.name == r)
            .and_then(|b| b.ty.clone())
            .or_else(|| {
                let st = f?;
                let p = st.params.iter().find(|p| p.name == r)?;
                named_type(l, l.sm.text(p.ty.span()))
            });
        if let Some(t) = ty {
            members(l, &t, &mut out);
        }
        return out;
    }
    let mut seen = HashSet::new();
    for b in scope.iter().rev() {
        if seen.insert(b.name.clone()) {
            out.push(Item {
                label: b.name.clone(),
                kind: 6,
                detail: b.detail.clone(),
            });
        }
    }
    for g in &l.prog.funcs {
        if g.module == module && seen.insert(g.name.clone()) {
            out.push(Item {
                label: g.name.clone(),
                kind: 3,
                detail: signature(l, g),
            });
        }
    }
    for t in &l.prog.types {
        if t.module == module && seen.insert(t.name.clone()) {
            out.push(Item {
                label: t.name.clone(),
                kind: 22,
                detail: format!("type {}", t.name),
            });
            for c in t.cases.iter().flatten() {
                out.push(Item {
                    label: c.name.clone(),
                    kind: 20,
                    detail: format!("{}.{}", t.name, c.name),
                });
            }
        }
    }
    for m in l.prog.imports.get(&module).into_iter().flatten() {
        out.push(Item {
            label: m.clone(),
            kind: 9,
            detail: format!("import {m}"),
        });
    }
    for (b, d) in BUILTINS {
        out.push(Item {
            label: b.to_string(),
            kind: 3,
            detail: d.to_string(),
        });
    }
    for k in KEYWORDS {
        out.push(Item {
            label: k.to_string(),
            kind: 14,
            detail: String::new(),
        });
    }
    out
}

/// A type named in code (`User`, `List[Int]` not handled): its Type.
fn named_type(l: &Loaded, name: &str) -> Option<Type> {
    match name {
        "Int" => Some(Type::Int),
        "Float" => Some(Type::Float),
        "Decimal" => Some(Type::Decimal),
        "String" => Some(Type::Str),
        "Bytes" => Some(Type::Bytes),
        "Bool" => Some(Type::Bool),
        _ => l
            .checked
            .structs
            .iter()
            .position(|s| s.name == name && s.case_of.is_none())
            .map(Type::Struct),
    }
}

/// Fields and methods of a value of type `t`.
fn members(l: &Loaded, t: &Type, out: &mut Vec<Item>) {
    let c = &l.checked;
    let method = |out: &mut Vec<Item>, name: &str, detail: String| {
        out.push(Item {
            label: name.to_string(),
            kind: 2,
            detail,
        });
    };
    match t {
        Type::Struct(sid) => {
            for (n, ft) in &c.structs[*sid].fields {
                out.push(Item {
                    label: n.clone(),
                    kind: 5,
                    detail: format!("{n}: {}", type_name(c, ft)),
                });
            }
        }
        Type::List(x) => {
            method(out, "len", "len() -> Int".into());
            method(out, "push", format!("push(item: {})", type_name(c, x)));
            if **x == Type::Str {
                method(out, "join", "join(separator: String) -> String".into());
            }
        }
        Type::Map(k, v) => {
            method(out, "len", "len() -> Int".into());
            method(out, "has", format!("has(key: {}) -> Bool", type_name(c, k)));
            method(
                out,
                "remove",
                format!("remove(key: {}) -> Bool", type_name(c, k)),
            );
            method(out, "keys", format!("keys() -> List[{}]", type_name(c, k)));
            method(
                out,
                "values",
                format!("values() -> List[{}]", type_name(c, v)),
            );
        }
        Type::Chan(x) => {
            method(out, "send", format!("send(value: {})", type_name(c, x)));
            method(out, "receive", format!("receive() -> {}?", type_name(c, x)));
            method(out, "close", "close()".into());
        }
        _ => {}
    }
    if matches!(t, Type::Str | Type::Bytes) {
        method(out, "len", "len() -> Int".into());
    }
    for m in check::builtin_table(t) {
        method(out, m.name, format!("{}(...)", m.name));
    }
    // Functions of a module whose first parameter is this type: `conn.write(x)`.
    let tn = type_name(c, t);
    let short = tn.rsplit('.').next().unwrap_or(&tn).to_string();
    for g in &l.prog.funcs {
        if g.is_extern || g.name.starts_with('_') {
            continue;
        }
        if let Some(p) = g.params.first() {
            let pt = l.sm.text(p.ty.span());
            if pt == tn || (pt == short && tn.starts_with(&format!("{}.", g.module))) {
                out.push(Item {
                    label: g.name.clone(),
                    kind: 2,
                    detail: signature(l, g),
                });
            }
        }
    }
}

/// The module a file holds: its functions' (or "" for the root file).
fn module_of_file(l: &Loaded, at: usize) -> String {
    let file = l.sm.file_at(at);
    let end = file.base + file.text.len();
    l.prog
        .funcs
        .iter()
        .find(|f| f.name_span.start >= file.base && f.name_span.start <= end)
        .map(|f| f.module.clone())
        .unwrap_or_default()
}

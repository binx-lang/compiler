//! What an editor asks about a program: the type under the cursor (hover),
//! where a name is declared (go to definition), and what can be written
//! here (completion). Answered from the compiler's own parse and type
//! check (`Loaded`), so the editor and `binx check` always agree.
//!
//! Offsets are the source map's (each file starts at its `base`).

use std::collections::HashSet;

use crate::ast::Program;
use crate::ast::{Arm, Block, Expr, ExprKind, ForIter, Func, Pattern, StmtKind, TypeExpr};
use crate::check::{self, Callee, Checked, Type};
use crate::diag::{SourceMap, Span};
use crate::generics;
use crate::lexer::{IPart, Tok, Token};

/// A checked program, as the editor tools read it: the language server
/// (`binx lsp`) and the playground each make one from their own loaded
/// program, so both give exactly the same answers.
pub struct Loaded<'p> {
    pub sm: &'p SourceMap,
    pub prog: &'p Program,
    pub checked: &'p Checked,
    pub failures: &'p [crate::failures::FnReport],
}

/// A type as BinX code writes it.
pub fn type_name(c: &Checked, t: &Type) -> String {
    match t {
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "Bool".into(),
        Type::Str => "String".into(),
        Type::Bytes => "Bytes".into(),
        Type::Byte => "Byte".into(),
        Type::Unit => "no value".into(),
        Type::Never => "unknown".into(),
        Type::Struct(i) => c.structs[*i].name.clone(),
        Type::Enum(i) => c.enums[*i].name.clone(),
        Type::List(x) => format!("List[{}]", type_name(c, x)),
        Type::Map(k, v) => format!("Map[{}, {}]", type_name(c, k), type_name(c, v)),
        Type::Chan(x) => format!("Channel[{}]", type_name(c, x)),
        Type::Proc => "Process".into(),
        Type::Opt(x) if **x == Type::Never => "none".into(),
        Type::Opt(x) => format!("{}?", crate::ast::grouped(type_name(c, x))),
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

pub use crate::ast::each_expr;

/// The function whose text holds `at`, if any (of your code: not the
/// standard library's).
fn func_at<'p>(l: &Loaded<'p>, at: usize) -> Option<&'p Func> {
    let file = l.sm.file_at(at);
    let end = file.base + file.text.len();
    // (An enum's hidden functions have its name's place: enums.rs.)
    let written = |f: &&Func| !crate::enums::is_hidden(&f.name) && !is_closure(f);
    let holds = |f: &&Func| {
        f.name_span.start >= file.base && f.name_span.start <= end && {
            // The last in the file, not in the list: a `var fn` ends with a
            // statement nobody wrote, whose place is the function's name.
            let ends = f.body.iter().map(|s| s.span.end);
            let last = ends.fold(f.name_span.end, usize::max);
            // The closing brace comes after the last statement: allow the rest
            // of that line and the next.
            let close = file.text[(last - file.base).min(file.text.len())..]
                .find('}')
                .map_or(last, |p| last + p + 1);
            contains(Span::new(f.name_span.start, close), at)
        }
    };
    // An interface's function without a body seems to go on until the next `}`:
    // of several, the last that begins. And a body in an interface is kept apart
    // once a type has its own (interfaces.rs).
    let all = l.prog.funcs.iter().filter(written).filter(holds);
    all.min_by_key(|f| {
        // (What the compiler writes for `req.validated()` has the call's place, and
        // `main$` is a `main` that can fail, as it was written.)
        let written = f.name.trim_end_matches('$');
        let written = written
            .rsplit(['.', generics::DOT])
            .next()
            .unwrap_or(written);
        let base = written.strip_suffix(crate::interfaces::BASE);
        let own = base.unwrap_or(written) == l.sm.text(f.name_span);
        (!own, std::cmp::Reverse(f.name_span.start), base.is_none())
    })
}

/// Is it a function the compiler made of a closure? Its name's place is the
/// whole closure (closures.rs).
fn is_closure(f: &Func) -> bool {
    f.name.contains("$closure")
}

/// Is the function's name written where it says? One that the compiler makes, for
/// a list's `map`, has the place of the whole calculation.
fn is_named(l: &Loaded, f: &Func) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let text = l.sm.text(f.name_span);
    !text.is_empty() && text.chars().all(word)
}

/// The closures that `at` is in, from the outside in.
fn closures_at<'p>(l: &Loaded<'p>, at: usize) -> Vec<&'p Func> {
    let holds = |f: &&Func| is_closure(f) && contains(f.name_span, at);
    let mut found: Vec<&Func> = l.prog.funcs.iter().filter(holds).collect();
    found.sort_by_key(|f| f.name_span.start);
    // (Generic code has one for each of its types.)
    found.dedup_by_key(|f| (f.name_span.start, f.name_span.end));
    found
}

/// The innermost expression holding `at`.
fn expr_at<'p>(l: &Loaded<'p>, at: usize) -> Option<&'p Expr> {
    let f = func_at(l, at)?;
    let mut best: Option<&Expr> = None;
    for f in std::iter::once(f).chain(closures_at(l, at)) {
        each_expr(&f.body, &mut |e| {
            // Zero-width expressions are the compiler's own (imports.rs), and
            // so is what reads a name from around a closure.
            // (`$answer7` stands where a `var fn` was called, over the call,
            // and `$changed` the value that it changed.)
            let own = matches!(&e.kind, ExprKind::Var(n) if n.starts_with('$'))
                || matches!(&e.kind, ExprKind::Call { name, .. } if name == check::CHANGED);
            if contains(e.span, at)
                && !own
                && !fills_in(e)
                && !reads_from_outside(e)
                && e.span.end > e.span.start
                && best.is_none_or(|b| e.span.end - e.span.start <= b.span.end - b.span.start)
            {
                best = Some(e);
            }
        });
    }
    best
}

/// `Order(1)` has a call for each field it leaves out (defaults.rs), with the
/// whole construction's place.
fn fills_in(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call { name, .. } | ExprKind::Method { name, .. } if name.ends_with("$0default"))
}

/// `$env.rate`, which a closure's function starts with.
fn reads_from_outside(e: &Expr) -> bool {
    let ExprKind::Field { base, .. } = &e.kind else {
        return false;
    };
    matches!(&base.kind, ExprKind::Var(n) if n == "$env")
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
    for c in closures_at(l, at) {
        let own = c.params.iter().filter(|p| !p.name.starts_with('$'));
        st.extend(own.map(|p| {
            let mut ty = None;
            each_expr(&c.body, &mut |e| {
                if ty.is_none() && matches!(&e.kind, ExprKind::Var(n) if *n == p.name) {
                    ty = l.checked.types.get(e.id).cloned();
                }
            });
            Binding {
                name: p.name.clone(),
                span: p.span,
                detail: format!("{}: {}", p.name, copied(l, &p.ty)),
                ty: ty.or_else(|| match &p.ty {
                    TypeExpr::Known(t, _) => Some(t.clone()),
                    _ => None,
                }),
            }
        }));
        block(l, &c.body, at, &mut st);
    }
    // (`$answer7` keeps what a `var fn` gives: nobody wrote it.)
    st.retain(|b| !b.name.starts_with('$'));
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
                    None => t.as_ref().map_or("?".into(), |t| type_name(l.checked, t)),
                };
                let kw = if *mutable { "var" } else { "let" };
                if name.starts_with("_$") || reads_from_outside(value) {
                    // `let _ = x`: nothing to complete or hover. And what a
                    // closure uses from around it is there already.
                    continue;
                }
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
                            t.as_ref().map_or("?".into(), |t| type_name(l.checked, t))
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
                ty.as_ref().map_or("?".into(), |t| type_name(l.checked, t))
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
fn callee_func<'p>(l: &Loaded<'p>, c: &Callee) -> Option<&'p Func> {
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
    // A constant, kept as a hidden function (consts.rs).
    if let Some(name) = f.name.strip_suffix("$0let") {
        let module = if f.module.is_empty() || f.module.contains('$') {
            String::new()
        } else {
            format!("{}.", f.module)
        };
        return format!(
            "let {module}{name}: {}",
            f.ret.as_ref().map_or(String::new(), |r| r.written())
        );
    }
    if let Some(text) = crate::enums::shown(f) {
        return text;
    }
    let method = f.method.as_ref();
    let on_value = f.has_self();
    // Added by a mark (marks.rs): `Self` is the type that has it.
    let marked = method.and_then(|m| m.mark).map(|i| &l.prog.marked[i]);
    // A copy for some types (`sum[Int]`) says those types, not `T`.
    let copy = f.name.contains('[');
    let text = |t: &TypeExpr| {
        if copy {
            return copied(l, t);
        }
        let text = l.sm.text(t.span());
        match marked {
            Some(t) => text.replace("Self", &t.name),
            None => text.to_string(),
        }
    };
    let ps: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            // A method's `self` has no type written.
            if i == 0 && on_value {
                "self".to_string()
            } else {
                format!("{}: {}", p.name, text(&p.ty))
            }
        })
        .collect();
    // A `var fn` returns its changed `self` only inside the compiler.
    let ret = match (&f.ret, method) {
        (_, Some(m)) if m.var && !m.answers => String::new(),
        (Some(r), _) => format!(" -> {}", text(r)),
        (None, _) => String::new(),
    };
    let module = if marked.is_some() || f.module.is_empty() || f.module.contains('$') {
        String::new()
    } else {
        format!("{}.", f.module)
    };
    let head = match method {
        Some(m) if m.private && m.var => "private var fn",
        Some(m) if m.private => "private fn",
        Some(m) if m.var => "var fn",
        _ => "fn",
    };
    let shown = match (marked, method) {
        (Some(t), Some(m)) => format!("{}.{}", t.name, m.name),
        // (`main$` is a `main` that can fail: failures.rs.)
        _ => f.shown().trim_end_matches('$').to_string(),
    };
    let params = letters(l, &f.generics);
    format!("{head} {module}{shown}{params}({}){ret}", ps.join(", "))
}

/// `[T, K: Key]`, as written after a generic type's or function's name.
fn letters(l: &Loaded, params: &[crate::ast::TypeParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let one = |p: &crate::ast::TypeParam| match &p.needs {
        Some(t) => format!("{}: {}", p.name, l.sm.text(t.span())),
        None => p.name.clone(),
    };
    format!(
        "[{}]",
        params.iter().map(one).collect::<Vec<_>>().join(", ")
    )
}

/// A type's name without the marks the compiler puts in it (generics.rs).
fn plain(name: &str) -> String {
    name.replace(generics::ABSOLUTE, "")
        .replace(generics::DOT, ".")
}

/// A type in a copy of generic code, with the types it's for.
fn copied(l: &Loaded, t: &TypeExpr) -> String {
    plain(&t.written_as(&|t| type_name(l.checked, t)))
}

/// Is it a copy of generic code for some types (`Page[Order]`)?
fn is_copy(name: &str) -> bool {
    name.contains('[')
}

/// Every type as written: the generic ones once, not their copies.
pub fn types_written<'p>(l: &Loaded<'p>) -> impl Iterator<Item = &'p crate::ast::TypeDecl> {
    // (What a closure keeps is a type too, and nobody wrote it: closures.rs.)
    let written = |t: &&crate::ast::TypeDecl| !is_copy(&t.name) && !t.name.contains("$closure");
    let own = l.prog.types.iter().filter(written);
    own.chain(l.prog.templates.types.values())
}

/// Every function outside types as written, the same way.
pub fn funcs_written<'p>(l: &Loaded<'p>) -> impl Iterator<Item = &'p Func> {
    let own = l.prog.funcs.iter().filter(|f| !is_copy(&f.name));
    own.chain(l.prog.templates.funcs.values())
}

/// Every function, methods too: `pick[T]` as it's written, used or not, and
/// not its copies (`pick[Int]`). The methods of a generic type are those of
/// the copy that a value has.
pub fn methods_written<'p>(l: &Loaded<'p>) -> impl Iterator<Item = &'p Func> {
    let copy = |f: &&Func| f.method.as_ref().is_some_and(|m| is_copy(&m.name));
    let own = l.prog.funcs.iter().filter(move |f| !copy(f));
    let generic = l.prog.templates.funcs.values();
    own.chain(generic.filter(|f| f.method.is_some()))
}

/// The comments right above `span`'s line: its documentation. `#` and `//`
/// lines, and `/* */` blocks (a ` * ` at the start of their lines is
/// decoration, and dropped), in any mix.
fn doc_above(l: &Loaded, span: Span) -> String {
    let file = l.sm.file_at(span.start);
    let local = span.start - file.base;
    let line_start = file.text[..local].rfind('\n').map_or(0, |p| p + 1);
    let mut lines = Vec::new();
    let mut above = file.text[..line_start].lines().rev();
    while let Some(line) = above.next() {
        let t = line.trim();
        if let Some(c) = t.strip_prefix('#').or_else(|| t.strip_prefix("//")) {
            lines.push(c.trim().to_string());
        } else if let Some(end) = t.strip_suffix("*/") {
            // Read the block upwards, to its `/*`.
            let mut block = Vec::new();
            let mut text = end;
            loop {
                if let Some(start) = text.trim_start().strip_prefix("/*") {
                    block.push(start.trim().to_string());
                    break;
                }
                let t = text.trim();
                block.push(t.strip_prefix('*').unwrap_or(t).trim().to_string());
                match above.next() {
                    Some(l) => text = l,
                    None => break,
                }
            }
            // Blank lines at the block's edges (`/*` alone on its line) go.
            while block.first().is_some_and(|b| b.is_empty()) {
                block.remove(0);
            }
            while block.last().is_some_and(|b| b.is_empty()) {
                block.pop();
            }
            lines.extend(block);
        } else if t.starts_with('@') {
            continue;
        } else {
            break;
        }
    }
    lines.reverse();
    lines.join("\n")
}

/// `doc`, then what function `f` can fail with (from `binx check
/// --failures`): "Can fail with NotFound (line 12), Invalid (from load)."
fn with_failures(l: &Loaded, f: &crate::ast::Func, doc: String) -> String {
    let Some(r) = l
        .failures
        .iter()
        .find(|r| r.module == f.module && r.name == f.name)
    else {
        return doc;
    };
    if r.kinds.is_empty() {
        return doc;
    }
    let kinds: Vec<String> = r
        .kinds
        .iter()
        .map(|(k, o)| match &o.via {
            Some(g) => format!(
                "`{}` (from `{g}`, line {})",
                crate::failures::kind_name(*k),
                o.line
            ),
            None => format!("`{}` (line {})", crate::failures::kind_name(*k), o.line),
        })
        .collect();
    let what = if r.is_main {
        "Stops the program with"
    } else {
        "Can fail with"
    };
    let note = format!("{what} {}.", kinds.join(", "));
    if doc.is_empty() {
        note
    } else {
        format!("{doc}\n\n{note}")
    }
}

fn with_doc(code: String, doc: String) -> String {
    if doc.is_empty() {
        format!("```binx\n{code}\n```")
    } else {
        format!("```binx\n{code}\n```\n\n{doc}")
    }
}

fn type_decl<'p>(l: &Loaded<'p>, name: &str) -> Option<&'p crate::ast::TypeDecl> {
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
    shown_at(l, at).or_else(|| {
        let (word, decl) = named_at(l, at, true)?;
        Some((word, shown_at(l, decl.start)?.1))
    })
}

fn shown_at(l: &Loaded, at: usize) -> Option<(Span, String)> {
    // Declarations: a function's or type's name, a parameter.
    let written = |f: &&Func| !crate::enums::is_hidden(&f.name) && !f.name.ends_with("$0default");
    for c in closures_at(l, at) {
        let own = c.params.iter().filter(|p| !p.name.starts_with('$'));
        if let Some(p) = own.into_iter().find(|p| contains(p.span, at)) {
            let text = format!("{}: {}", p.name, copied(l, &p.ty));
            return Some((p.span, with_doc(text, String::new())));
        }
    }
    let written = |f: &&Func| written(f) && !is_closure(f) && is_named(l, f);
    for f in funcs_written(l).chain(&l.prog.funcs).filter(written) {
        if contains(f.name_span, at) {
            return Some((
                f.name_span,
                with_doc(
                    signature(l, f),
                    with_failures(l, f, doc_above(l, f.name_span)),
                ),
            ));
        }
        // (`$env` is what a closure keeps: nobody wrote it.)
        let params = || f.params.iter().filter(|p| !p.name.starts_with('$'));
        // A type written in the signature: `s: Shape`, `-> Point`.
        let typed = params()
            .map(|p| p.ty.span())
            .chain(f.ret.as_ref().map(|t| t.span()));
        for span in typed {
            if !contains(span, at) {
                continue;
            }
            let text = l.sm.text(span);
            let i = at.saturating_sub(span.start).min(text.len());
            let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let start = text[..i].rfind(|c: char| !is_word(c)).map_or(0, |k| {
                k + text[k..].chars().next().map_or(1, char::len_utf8)
            });
            let end = text[i..]
                .find(|c: char| !is_word(c))
                .map_or(text.len(), |k| i + k);
            let word = &text[start..end];
            let decl = types_written(l)
                .filter(|t| t.name == word)
                .min_by_key(|t| t.module != f.module);
            if let Some(t) = decl {
                let ws = Span::new(span.start + start, span.start + end);
                return Some((ws, with_doc(type_text(l, t), doc_above(l, t.name_span))));
            }
        }
        for p in params() {
            if contains(p.span, at) {
                return Some((
                    p.span,
                    with_doc(format!("{}: {}", p.name, copied(l, &p.ty)), String::new()),
                ));
            }
        }
    }
    for t in types_written(l) {
        if contains(t.name_span, at) {
            return Some((
                t.name_span,
                with_doc(type_text(l, t), doc_above(l, t.name_span)),
            ));
        }
        // (An interface's cases are the compiler's own.)
        let cases = t.cases.iter().flatten().filter(|_| t.interface.is_none());
        if let Some(c) = { cases }.find(|c| contains(c.span, at)) {
            let fields: Vec<String> = c
                .fields
                .iter()
                .map(|f| format!("{}: {}", f.name, copied(l, &f.ty)))
                .collect();
            let text = match fields.is_empty() {
                true => case_text(c),
                false => format!("{}({})", c.name, fields.join(", ")),
            };
            let shown = format!("{}.{text}", plain(&t.name));
            return Some((c.span, with_doc(shown, doc_above(l, c.span))));
        }
        if let Some(f) = t.fields.iter().find(|f| contains(f.span, at)) {
            let of = format!("{}.{}", plain(&t.name), f.name);
            let text = match is_copy(&t.name) {
                true => copied(l, &f.ty),
                false => l.sm.text(f.ty.span()).to_string(),
            };
            return Some((
                f.span,
                with_doc(format!("{of}: {text}"), doc_above(l, f.span)),
            ));
        }
        // `implements Cache`.
        if let Some(i) = t.implements.iter().find(|i| contains(i.span(), at)) {
            let decl = type_named(l, &i.written(), &t.module)?;
            return Some((
                i.span(),
                with_doc(type_text(l, decl), doc_above(l, decl.name_span)),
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
    if let Some((word, decl)) = named_at(l, at, false) {
        // What its own declaration says; a case's is its type's.
        if let Some((_, text)) = shown_at(l, decl.start).filter(|(s, _)| contains(*s, decl.start)) {
            return Some((word, text));
        }
    }
    let e = expr_at(l, at)?;
    if is_made(l, e) {
        // `cities.map(...)` became a function of the compiler's, which has the whole
        // calculation's place: what's written here says more.
        return written_at(l, at);
    }
    let ty = |e: &Expr| l.checked.types.get(e.id).map(|t| type_name(l.checked, t));
    match &e.kind {
        ExprKind::Call { name_span, .. } | ExprKind::Method { name_span, .. }
            if contains(*name_span, at) =>
        {
            match l.checked.callees.get(e.id).and_then(|c| c.as_ref()) {
                Some(c @ Callee::Func { .. }) => {
                    let f = callee_func(l, c)?;
                    Some((
                        *name_span,
                        with_doc(
                            signature(l, f),
                            with_failures(l, f, doc_above(l, f.name_span)),
                        ),
                    ))
                }
                Some(Callee::Ctor(sid)) => {
                    let s = &l.checked.structs[*sid];
                    // A case with a text: `Status.Paid = "paid"`.
                    if let (Some((eid, _)), Some(i)) = (s.case_of, l.checked.text_case(*sid)) {
                        let e = &l.checked.enums[eid];
                        let text = crate::rows::literal(&e.texts[i]);
                        let case = s.name.rsplit('.').next().unwrap_or(&s.name);
                        let shown = format!("{}.{case} = {text}", e.name);
                        return Some((*name_span, with_doc(shown, String::new())));
                    }
                    let fields: Vec<String> = s
                        .fields
                        .iter()
                        .map(|(n, t)| format!("{n}: {}", type_name(l.checked, t)))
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

/// Is this expression one that the compiler made of another (lists.rs, closures.rs)?
fn is_made(l: &Loaded, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call { name, .. } => name.starts_with('$') || name.contains("$closure"),
        ExprKind::Var(name) => name.contains("$closure"),
        _ => l.sm.text(e.span).starts_with("fn("),
    }
}

/// The name written at `at`: a variable around there, or a type.
fn name_at<'p>(l: &Loaded<'p>, at: usize) -> Option<(Span, Named<'p>)> {
    let file = l.sm.file_at(at);
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (before, after) = file.text.split_at_checked(at - file.base)?;
    let from = before.trim_end_matches(part).len();
    let to = file.text.len() - after.trim_start_matches(part).len();
    let word = &file.text[from..to];
    let span = Span::new(file.base + from, file.base + to);
    if word.is_empty() || before[..from].ends_with('.') {
        return None;
    }
    let f = func_at(l, at)?;
    let found = scope_at(l, f, at)
        .into_iter()
        .rev()
        .find(|b| b.name == word);
    if let Some(b) = found {
        return Some((span, Named::Value(b)));
    }
    type_named(l, word, &f.module).map(|t| (span, Named::Type(t)))
}

enum Named<'p> {
    Value(Binding),
    Type(&'p crate::ast::TypeDecl),
}

fn written_at(l: &Loaded, at: usize) -> Option<(Span, String)> {
    let (span, named) = name_at(l, at)?;
    let text = match named {
        Named::Value(b) => with_doc(b.detail, String::new()),
        Named::Type(t) => with_doc(type_text(l, t), doc_above(l, t.name_span)),
    };
    Some((span, text))
}

/// `type User { name: String ... }`, as declared.
fn type_text(l: &Loaded, t: &crate::ast::TypeDecl) -> String {
    let copy = is_copy(&t.name);
    let field = |f: &crate::ast::FieldDecl| match copy {
        true => format!("{}: {}", f.name, copied(l, &f.ty)),
        false => format!("{}: {}", f.name, l.sm.text(f.ty.span())),
    };
    let name = format!("{}{}", plain(&t.name), letters(l, &t.generics));
    if let Some(needed) = &t.interface {
        let own = l
            .prog
            .templates
            .methods
            .get(&check::qualify(&t.module, &t.name));
        let all = own.into_iter().flatten().chain(&l.prog.funcs);
        let its = all.filter(|f| {
            let m = f.method.as_ref();
            f.module == t.module && m.is_some_and(|m| m.owner == t.name && needed.contains(&m.name))
        });
        let fs: Vec<String> = its
            .map(|f| {
                let of = format!("{}.", f.shown().rsplit_once('.').map_or("", |(o, _)| o));
                format!("  {}", signature(l, f).replacen(&of, "", 1))
            })
            .collect();
        return format!("interface {name} {{\n{}\n}}", fs.join("\n"));
    }
    match &t.cases {
        None => {
            let fs: Vec<String> = t.fields.iter().map(|f| format!("  {}", field(f))).collect();
            format!("type {name} {{\n{}\n}}", fs.join("\n"))
        }
        Some(cases) => {
            let cs: Vec<String> = cases
                .iter()
                .map(|c| {
                    if c.fields.is_empty() {
                        format!("  {}", case_text(c))
                    } else {
                        let fs: Vec<String> = c.fields.iter().map(field).collect();
                        format!("  {}({})", c.name, fs.join(", "))
                    }
                })
                .collect();
            format!("enum {name} {{\n{}\n}}", cs.join("\n"))
        }
    }
}

/// `Paid`, or `Paid = "paid"`, as written.
pub fn case_text(c: &crate::ast::CaseDecl) -> String {
    match &c.text {
        Some(t) => format!("{} = {}", c.name, crate::rows::literal(t)),
        None => c.name.clone(),
    }
}

/// Where the name at `at` is declared.
pub fn definition(l: &Loaded, at: usize) -> Option<Span> {
    declared_at(l, at).or_else(|| named_at(l, at, true).map(|(_, decl)| decl))
}

fn declared_at(l: &Loaded, at: usize) -> Option<Span> {
    // On a declaration already: itself (editors then show its uses).
    let written = |f: &&Func| !is_closure(f) && !f.name.ends_with("$0default");
    for f in l.prog.funcs.iter().filter(written) {
        if contains(f.name_span, at) && is_named(l, f) {
            return Some(f.name_span);
        }
    }
    for t in types_written(l) {
        if contains(t.name_span, at) {
            return Some(t.name_span);
        }
        if let Some(f) = t.fields.iter().find(|f| contains(f.span, at)) {
            return Some(f.span);
        }
        if let Some(i) = t.implements.iter().find(|i| contains(i.span(), at)) {
            if let Some(t) = type_named(l, &i.written(), &t.module) {
                return Some(t.name_span);
            }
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
    if let Some((_, decl)) = named_at(l, at, false) {
        return Some(decl);
    }
    let e = expr_at(l, at)?;
    if is_made(l, e) {
        return name_at(l, at).map(|(_, named)| match named {
            Named::Value(b) => b.span,
            Named::Type(t) => t.name_span,
        });
    }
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
                // Inside a text it became its own text: `"{Pending}"`.
                _ => {
                    let cases = types_written(l).filter(|t| t.interface.is_none());
                    let mut cases = cases.flat_map(|t| t.cases.iter().flatten());
                    cases.find(|c| &c.name == name).map(|c| c.span)
                }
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
            field_decl(l, sid, name)
        }
        _ => None,
    }
}

/// Where the field `name` of a type or a case is declared.
fn field_decl(l: &Loaded, sid: usize, name: &str) -> Option<Span> {
    let s = &l.checked.structs[sid];
    let short = s.name.rsplit('.').next().unwrap_or(&s.name);
    let fields = match s.case_of {
        Some((eid, _)) => {
            let decl = type_decl(l, &l.checked.enums[eid].name)?;
            &decl
                .cases
                .as_ref()?
                .iter()
                .find(|c| c.name == short)?
                .fields
        }
        None => &type_decl(l, &s.name)?.fields,
    };
    fields.iter().find(|f| f.name == name).map(|f| f.span)
}

/// The names that are in no expression of their own: in an import's braces, after
/// `extend`, the type in `Room.of(3)`, a case in a `match`, a field's name in
/// `Room(id: 4)`. The word, and where it's declared. With `any`, every other name
/// too, for what the checked program has in another shape (a list's loop).
fn named_at(l: &Loaded, at: usize, any: bool) -> Option<(Span, Span)> {
    let file = l.sm.file_at(at);
    let all = crate::lexer::lex(&file.text, file.base).ok()?;
    let toks = around(&all, at);
    let word = |i: usize| match toks.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(n)) => Some(n.as_str()),
        _ => None,
    };
    let is = |i: Option<usize>, t: &Tok| i.and_then(|i| toks.get(i)).is_some_and(|x| x.tok == *t);
    let i = (0..toks.len()).find(|&i| word(i).is_some() && contains(toks[i].span, at))?;
    let (name, span) = (word(i)?, toks[i].span);

    let imports = crate::imports::written_in(&all);
    if let Some(import) = imports.iter().find(|m| m.names.iter().any(|n| n.1 == span)) {
        return Some((span, brought(l, import, name, &file.path)?));
    }

    // `shops.Room` is one name.
    let before = |n: usize| i.checked_sub(n);
    let module = before(2)
        .filter(|_| is(before(1), &Tok::Dot))
        .and_then(word);
    let first = if module.is_some() {
        before(3)
    } else {
        before(1)
    };
    let extends = first.and_then(word) == Some("extend");
    let capital = name.starts_with(|c: char| c.is_ascii_uppercase());
    if capital && (extends || is(Some(i + 1), &Tok::Dot)) {
        if let Some(decl) = means(l, file.base, module, name) {
            return Some((span, decl));
        }
    }

    let f = func_at(l, at);
    let mut found = None;
    for f in f.into_iter().chain(closures_at(l, at)) {
        each_expr(&f.body, &mut |e| match &e.kind {
            ExprKind::Match { scrut, arms } => {
                let its = |a: &&Arm| {
                    let case =
                        matches!(&a.pat, Pattern::Case(c, _) if c.rsplit('.').next() == Some(name));
                    case && contains(a.pat_span, at)
                };
                if let (Some(_), Some(Type::Enum(eid))) =
                    (arms.iter().find(its), l.checked.types.get(scrut.id))
                {
                    let decl = type_decl(l, &l.checked.enums[*eid].name);
                    let cases = decl.and_then(|d| d.cases.as_ref());
                    found = cases
                        .and_then(|c| c.iter().find(|c| c.name == name))
                        .map(|c| c.span)
                        .or(found);
                }
            }
            ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => {
                let given = |a: &crate::ast::Arg| a.name.as_ref().is_some_and(|n| n.1 == span);
                if let (true, Some(Some(Callee::Ctor(sid)))) =
                    (args.iter().any(given), l.checked.callees.get(e.id))
                {
                    found = field_decl(l, *sid, name).or(found);
                }
            }
            _ => {}
        });
    }
    if let Some(found) = found {
        return Some((span, found));
    }

    if !any || is(before(3), &Tok::Dot) {
        return None;
    }
    // Any other name, `shops.room` too, unless a variable here has it.
    let locals = f.map_or(Vec::new(), |f| scope_at(l, f, at));
    let local = |n: &str| locals.iter().rev().find(|b| b.name == n);
    match module.or(Some(name)).and_then(local) {
        Some(b) if module.is_none() => Some((span, b.span)),
        Some(_) => None,
        None if module.is_none() && is(before(1), &Tok::Dot) => None,
        None => Some((span, means(l, file.base, module, name)?)),
    }
}

/// Where `module.name`, or `name` alone, is declared, as the file that begins at
/// `base` writes it: its own, one that an import lists, or another module's.
fn means(l: &Loaded, base: usize, module: Option<&str>, name: &str) -> Option<Span> {
    let in_file = |s: Span| l.sm.file_at(s.start).base == base;
    let funcs = || l.prog.funcs.iter().filter(|f| in_file(f.name_span));
    let here = match funcs().next() {
        Some(f) => &f.module,
        None => &types_written(l).find(|t| in_file(t.name_span))?.module,
    };
    let listed = l.prog.named.get(here).into_iter().flatten();
    let listed: Vec<&(String, String, Span)> = listed.collect();
    let from = match module {
        Some(m) => Some(m),
        None => listed.iter().find(|n| n.0 == name).map(|n| n.1.as_str()),
    };
    let mut of = match from {
        None => here.clone(),
        Some(m) => match l.prog.aliases.get(here).and_then(|a| a.get(m)) {
            Some(global) => global.clone(),
            None => {
                let lines = l.prog.import_spans.get(here).into_iter().flatten();
                let imported = { lines }.any(|i| i.0 == m) || listed.iter().any(|n| n.1 == m);
                imported.then(|| m.to_string())?
            }
        },
    };
    // What that file offers from another (`export parts.message.{Message}`).
    for _ in 0..8 {
        let mut offers = l.prog.exports.iter();
        match offers.find(|e| e.module == of && e.name == name) {
            Some(e) => of = e.home.clone(),
            None => break,
        }
    }
    let constant = format!("{name}$0let");
    let func = funcs_written(l)
        .filter(|f| f.module == of && f.method.is_none())
        .find(|f| f.name == name || f.name == constant || f.name == format!("{name}$"))
        .map(|f| f.name_span);
    let types = || types_written(l).filter(|t| t.module == of);
    let typed = || types().find(|t| t.name == name).map(|t| t.name_span);
    let case = || {
        let cases = types().filter(|t| t.interface.is_none());
        let mut cases = cases.flat_map(|t| t.cases.iter().flatten());
        cases.find(|c| c.name == name).map(|c| c.span)
    };
    func.or_else(typed).or_else(case)
}

/// The tokens that `at` is among: inside `"{room.id}"`, those of the braces.
fn around(toks: &[Token], at: usize) -> &[Token] {
    for t in toks.iter().filter(|t| contains(t.span, at)) {
        if let Tok::Interp(parts) = &t.tok {
            for p in parts {
                if let IPart::Code(inner) = p {
                    let ends = (inner.first(), inner.last());
                    if let (Some(a), Some(z)) = ends {
                        if contains(Span::new(a.span.start, z.span.end), at) {
                            return around(inner, at);
                        }
                    }
                }
            }
        }
    }
    toks
}

/// Where `name`, in the braces of an import of the file `own`, is declared; for a
/// file of a folder, where that file begins.
fn brought(l: &Loaded, import: &crate::ast::Import, name: &str, own: &str) -> Option<Span> {
    let here = own.rsplit_once('/').map_or("", |(d, _)| d);
    let path = import.path().replace('.', "/");
    // The file whose path ends so, and the nearest of several.
    let file_of = |path: &str| {
        let end = format!("{path}.bx");
        let fits = |p: &str| p == end || p.ends_with(&format!("/{end}"));
        let files = l.sm.files.iter().filter(|f| fits(&f.path));
        files.min_by_key(|f| (f.path != format!("{here}/{end}"), f.path.len()))
    };
    let declared = |base: Option<usize>| {
        let its = |s: Span| base.is_none_or(|b| l.sm.file_at(s.start).base == b);
        let constant = format!("{name}$0let");
        let funcs = funcs_written(l).filter(|f| f.method.is_none() && its(f.name_span));
        let types = types_written(l).filter(|t| t.name == name && its(t.name_span));
        let func = { funcs }.find(|f| f.name == name || f.name == constant);
        func.map(|f| f.name_span)
            .or_else(|| { types }.next().map(|t| t.name_span))
    };
    if let Some(f) = file_of(&path) {
        // Or what the file offers from another (`export parts.message.{Message}`).
        let offered = || l.prog.exports.iter().any(|e| e.name == name);
        let found = declared(Some(f.base));
        return found.or_else(|| offered().then(|| declared(None)).flatten());
    }
    let own_file = |m: &str| file_of(&format!("{path}/{m}"));
    match name.starts_with(|c: char| c.is_uppercase()) {
        true => declared(Some(own_file(&crate::imports::snake(name))?.base)),
        false => own_file(name).map(|f| Span::new(f.base, f.base)),
    }
}

/// A type name written in a declaration, and the type it names.
fn type_ref_at(l: &Loaded, at: usize) -> Option<Span> {
    fn find(t: &TypeExpr, at: usize) -> Option<&str> {
        match t {
            TypeExpr::Named(n, s) => contains(*s, at).then_some(n.as_str()),
            TypeExpr::List(x, _)
            | TypeExpr::Chan(x, _)
            | TypeExpr::Received(x, _)
            | TypeExpr::Opt(x, _) => find(x, at),
            TypeExpr::Res(x, _) => x.as_ref().and_then(|x| find(x, at)),
            TypeExpr::Map(k, v, _) => find(k, at).or_else(|| find(v, at)),
            TypeExpr::Fn(ps, r, _) => ps
                .iter()
                .find_map(|p| find(p, at))
                .or_else(|| r.as_ref().and_then(|r| find(r, at))),
            TypeExpr::App(n, given, s) => given
                .iter()
                .find_map(|t| find(t, at))
                .or_else(|| contains(*s, at).then_some(n.as_str())),
            TypeExpr::Known(..) => None,
        }
    }
    let mut exprs: Vec<&TypeExpr> = Vec::new();
    // (A closure's function has types nobody wrote, over the whole closure.)
    for f in l.prog.funcs.iter().filter(|f| !is_closure(f)) {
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
    for t in l.prog.types.iter().filter(|t| !t.name.contains("$closure")) {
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
    type_named(l, name, &module).map(|t| t.name_span)
}

/// The type a name written in `module` means: `Shape`, `shapes.Shape`,
/// `Page[Order]`.
fn type_named<'p>(l: &Loaded<'p>, name: &str, module: &str) -> Option<&'p crate::ast::TypeDecl> {
    let name = plain(name);
    let base = name.split('[').next().unwrap_or(&name);
    let (m, n) = match base.split_once('.') {
        Some((m, n)) => (m, n),
        None => (module, base),
    };
    types_written(l).find(|t| t.name == n && (t.module == m || m.is_empty()))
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
    "fn",
    "let",
    "var",
    "type",
    "enum",
    "if",
    "else",
    "while",
    "for",
    "in",
    "match",
    "select",
    "return",
    "break",
    "continue",
    "and",
    "or",
    "not",
    "true",
    "false",
    "none",
    "import",
    "spawn",
    "interface",
    "implements",
    "extend",
    "export",
    "private",
];

const BUILTINS: &[(&str, &str)] = &[
    ("print", "print(value)"),
    ("channel", "channel() -> Channel[T]"),
    ("channel_named", "channel_named(name: String) -> Channel[T]"),
    ("panic", "panic(message: String)"),
    ("error", "error(message: String) -> Error  (a Failed)"),
    (
        "NotFound",
        "NotFound(message: String, fields?: Map[String, String]) -> Error  (HTTP 404)",
    ),
    (
        "Invalid",
        "Invalid(message: String, fields?: Map[String, String]) -> Error  (HTTP 422)",
    ),
    (
        "Unauthorized",
        "Unauthorized(message: String) -> Error  (HTTP 401)",
    ),
    (
        "Forbidden",
        "Forbidden(message: String) -> Error  (HTTP 403)",
    ),
    ("Conflict", "Conflict(message: String) -> Error  (HTTP 409)"),
    (
        "Unavailable",
        "Unavailable(message: String) -> Error  (HTTP 503)",
    ),
    ("Failed", "Failed(message: String) -> Error  (HTTP 500)"),
    ("assert", "assert(condition: Bool)"),
    ("assert_eq", "assert_eq(got, want)"),
    ("dump", "dump(values...)"),
    ("dd", "dd(values...)"),
];

/// What can be written at `at`, in the module of the file there. `recv`:
/// what's before a `.` being typed (`user.`, `self.lines.` or `http.`), if
/// anything.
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
            for g in funcs_written(l) {
                // (Names with a `$` are the closures the compiler made functions.)
                let made = g.name.contains('$') && !g.name.ends_with("$0let");
                if g.module == real && !g.is_extern && !g.private && g.method.is_none() && !made {
                    out.push(name_item(l, g));
                }
            }
            if real == "json" {
                // Built into the compiler: the type they fill is where the
                // value goes.
                for name in ["decode", "decode_strict"] {
                    out.push(Item {
                        label: name.into(),
                        kind: 3,
                        detail: format!(
                            "fn {name}(text: String) -> your type!, as in let c: Config = json.{name}(text)"
                        ),
                    });
                }
            }
            for t in types_written(l) {
                if t.module == real && !t.private && !t.name.contains('$') {
                    out.push(type_item(l, t));
                    out.extend(case_items(t));
                }
            }
            // What it offers from other files (exports.rs).
            let through = format!("{}{r}", crate::generics::UNSHOWN);
            let homes = imports.iter().filter(|i| i.ends_with(&through));
            let offered = l.prog.exports.iter().filter(|x| x.module == real);
            let names: Vec<&str> = offered.map(|x| x.name.as_str()).collect();
            for home in homes {
                let Some(home) = l.prog.aliases.get(&module).and_then(|a| a.get(home)) else {
                    continue;
                };
                for g in funcs_written(l) {
                    let name = g.name.strip_suffix("$0let").unwrap_or(&g.name);
                    if g.module == *home && g.method.is_none() && names.contains(&name) {
                        out.push(name_item(l, g));
                    }
                }
                let its = |t: &&crate::ast::TypeDecl| {
                    t.module == *home && names.contains(&t.name.as_str())
                };
                for t in types_written(l).filter(its) {
                    out.push(type_item(l, t));
                    out.extend(case_items(t));
                }
            }
            return out;
        }
        // `Order.`, or `models.Order.`: the type's own functions.
        if !scope.iter().any(|b| b.name == r) {
            let (m, name) = r.rsplit_once('.').unwrap_or(("", r));
            let real = |m: &str| match l.prog.aliases.get(&module).and_then(|a| a.get(m)) {
                Some(g) => g.clone(),
                None => m.to_string(),
            };
            let listed = l.prog.named.get(&module).into_iter().flatten();
            let home = match listed.into_iter().find(|(n, ..)| n == name) {
                Some((_, from, _)) if m.is_empty() => real(from),
                _ if m.is_empty() => module.clone(),
                _ => real(m),
            };
            let inside = f.and_then(|f| f.method.as_ref()).map(|m| m.owner.as_str());
            for g in l.prog.funcs.iter() {
                let Some(t) = g.method.as_ref().filter(|t| t.on_type) else {
                    continue;
                };
                if hidden_by_own(l, g) {
                    continue;
                }
                let its = match t.mark.map(|i| &l.prog.marked[i]) {
                    Some(t) => t.module == home && t.name == name,
                    None => g.module == home && t.owner == name,
                };
                if !its {
                    continue;
                }
                if !t.private || t.mark.is_none() && home == module && inside == Some(name) {
                    out.push(Item {
                        label: t.name.clone(),
                        kind: 3,
                        detail: signature(l, g),
                    });
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        // `user.`: the value's fields and methods; `user.address.`: those
        // of its field.
        let mut path = r.split('.');
        let r = path.next().unwrap_or_default();
        let ty = scope
            .iter()
            .rev()
            .find(|b| b.name == r)
            .and_then(|b| b.ty.clone())
            .or_else(|| {
                let st = f?;
                let p = st.params.iter().find(|p| p.name == r)?;
                // A parameter: its type where the body uses it (any type,
                // `Channel[Int]` too), else the type's name as written.
                let mut used = None;
                crate::ast::each_expr(&st.body, &mut |e| {
                    if used.is_none() && matches!(&e.kind, ExprKind::Var(n) if n == r) {
                        used = l.checked.types.get(e.id).cloned();
                    }
                });
                // A method's `self` has no type written: it's the method's type.
                let written = match (&st.method, p.name == "self") {
                    (Some(m), true) => m.owner.clone(),
                    _ => l.sm.text(p.ty.span()).to_string(),
                };
                used.or_else(|| named_type(l, &written))
            });
        let ty = path.fold(ty, |t, field| match t? {
            Type::Struct(sid) => l.checked.structs[sid]
                .fields
                .iter()
                .find(|(n, _)| n == field)
                .map(|(_, t)| t.clone()),
            _ => None,
        });
        if let Some(t) = ty {
            let inside = f
                .and_then(|st| st.method.as_ref())
                .map(|m| (st_module(f), m.owner.as_str()));
            members(l, &t, inside, &module, &mut out);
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
    for g in funcs_written(l) {
        let made = g.name.contains('$') && !g.name.ends_with("$0let");
        if g.module == module && g.method.is_none() && !made && seen.insert(g.name.clone()) {
            out.push(name_item(l, g));
        }
    }
    for t in types_written(l) {
        if t.module == module && !t.name.contains('$') && seen.insert(t.name.clone()) {
            out.push(type_item(l, t));
            out.extend(case_items(t));
        }
    }
    let real = |m: &str| -> String {
        l.prog
            .aliases
            .get(&module)
            .and_then(|a| a.get(m))
            .cloned()
            .unwrap_or_else(|| m.to_string())
    };
    // (Those the compiler added for itself aren't names of the file.)
    let its = |m: &&String| !m.contains(crate::generics::UNSHOWN) && !m.contains('$');
    for m in l
        .prog
        .imports
        .get(&module)
        .into_iter()
        .flatten()
        .filter(its)
    {
        let g = real(m);
        out.push(Item {
            label: m.clone(),
            kind: 9,
            detail: if g == *m || g.contains('$') {
                format!("import {m}")
            } else {
                format!("import {g} as {m}")
            },
        });
    }
    // `import stats.{average}`: those names, as their module offers them.
    for (name, written, _) in l.prog.named.get(&module).into_iter().flatten() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let g = real(written);
        let konst = format!("{name}$0let");
        let wanted =
            |f: &&Func| f.module == g && f.method.is_none() && (f.name == *name || f.name == konst);
        if let Some(f) = funcs_written(l).find(wanted) {
            out.push(name_item(l, f));
        } else if let Some(t) = types_written(l).find(|t| t.module == g && t.name == *name) {
            let item = type_item(l, t);
            let from = format!(" {written}.");
            out.push(Item {
                detail: item.detail.replacen(' ', &from, 1),
                ..item
            });
            out.extend(case_items(t));
        }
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
            .map(Type::Struct)
            .or_else(|| {
                let enums = &l.checked.enums;
                enums.iter().position(|e| e.name == name).map(Type::Enum)
            }),
    }
}

/// The cases of an enum as completion offers them. (An interface's are the
/// compiler's own, interfaces.rs.)
fn case_items(t: &crate::ast::TypeDecl) -> impl Iterator<Item = Item> + '_ {
    let cases = t.cases.iter().flatten().filter(|_| t.interface.is_none());
    cases.map(|c| Item {
        label: c.name.clone(),
        kind: 20,
        detail: format!("{}.{}", t.name, case_text(c)),
    })
}

/// A type as completion offers it: `type Page[T]`, `interface Cache`.
fn type_item(l: &Loaded, t: &crate::ast::TypeDecl) -> Item {
    let kind = match t.interface {
        Some(_) => "interface",
        None => "type",
    };
    Item {
        label: t.name.clone(),
        kind: 22,
        detail: format!("{kind} {}{}", t.name, letters(l, &t.generics)),
    }
}

/// A function of a module as completion offers it, or a constant (kept
/// as a hidden function, consts.rs) under its own name.
fn name_item(l: &Loaded, g: &Func) -> Item {
    match g.name.strip_suffix("$0let") {
        Some(name) => Item {
            label: name.to_string(),
            kind: 21,
            detail: format!(
                "let {name}: {}",
                g.ret.as_ref().map_or(String::new(), |r| r.written())
            ),
        },
        None => Item {
            label: g.name.clone(),
            kind: 3,
            detail: signature(l, g),
        },
    }
}

/// The module of the function the cursor is in.
fn st_module(f: Option<&Func>) -> &str {
    f.map_or("", |f| f.module.as_str())
}

/// Fields and methods of a value of type `t`; `inside` is the type whose
/// method the cursor is in (module, name): its private methods show there.
fn members(l: &Loaded, t: &Type, inside: Option<(&str, &str)>, here: &str, out: &mut Vec<Item>) {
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
            let ours = c.structs[*sid].module == here;
            let private = c.private_fields.get(sid).filter(|_| !ours);
            for (n, ft) in &c.structs[*sid].fields {
                if private.is_some_and(|names| names.contains(n)) {
                    continue;
                }
                out.push(Item {
                    label: n.clone(),
                    kind: 5,
                    detail: format!("{n}: {}", type_name(c, ft)),
                });
            }
            // The two calls the compiler writes for each type they fill.
            if c.structs[*sid].name == "http.Request" {
                let fills = "let order: NewOrder = req.validated()";
                method(
                    out,
                    "validated",
                    format!("validated() -> your type!, as in {fills}"),
                );
                let fills = "let f: Filters = req.query_values()";
                method(
                    out,
                    "query_values",
                    format!("query_values() -> your type!, as in {fills}"),
                );
            }
        }
        Type::List(x) => {
            method(out, "len", "len() -> Int".into());
            method(out, "push", format!("push(item: {})", type_name(c, x)));
            if **x == Type::Str {
                method(out, "join", "join(separator: String) -> String".into());
            }
            let item = type_name(c, x);
            let list = format!("List[{item}]");
            for t in check::LIST_TOOLS {
                let bytes_only = check::BYTE_TOOLS.contains(&t.name);
                if t.name.starts_with('$') || (bytes_only && **x != Type::Byte) {
                    continue;
                }
                let takes: Vec<&str> = t
                    .params
                    .iter()
                    .map(|p| match p {
                        check::LP::Int | check::LP::Number => "Int",
                        check::LP::Item | check::LP::Keys => item.as_str(),
                        check::LP::Items if **x == Type::Byte => "Bytes or List[Byte]",
                        check::LP::Items => list.as_str(),
                        check::LP::Bytes => "Bytes",
                    })
                    .collect();
                let gives = match t.ret {
                    check::LR::Unit => String::new(),
                    check::LR::Bool => " -> Bool".into(),
                    check::LR::OptInt => " -> Int?".into(),
                    check::LR::Item => format!(" -> {item}"),
                    check::LR::OptItem => format!(" -> {item}?"),
                    check::LR::List => format!(" -> List[{item}]"),
                    check::LR::Bytes => " -> Bytes".into(),
                };
                method(
                    out,
                    t.name,
                    format!("{}({}){gives}", t.name, takes.join(", ")),
                );
            }
            method(out, "sort_by", format!("sort_by(key: fn({item}) -> key)"));
            method(
                out,
                "sort_with",
                format!("sort_with(before: fn({item}, {item}) -> Bool)"),
            );
            method(
                out,
                "map",
                format!("map(change: fn({item}) -> T) -> List[T]"),
            );
            method(
                out,
                "filter",
                format!("filter(keep: fn({item}) -> Bool) -> {list}"),
            );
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
            method(
                out,
                "send_within",
                format!("send_within(value: {}, ms: Int) -> Bool", type_name(c, x)),
            );
            method(out, "receive", format!("receive() -> {}?", type_name(c, x)));
            method(
                out,
                "receive_within",
                format!("receive_within(ms: Int) -> Received[{}]", type_name(c, x)),
            );
            method(out, "close", "close()".into());
        }
        Type::Enum(eid) if c.received_inner.contains_key(eid) => {
            method(
                out,
                "value",
                format!("value() -> {}?", type_name(c, &c.received_inner[eid])),
            );
        }
        _ => {}
    }
    if matches!(t, Type::Str | Type::Bytes) {
        method(out, "len", "len() -> Int".into());
    }
    for m in check::builtin_table(t) {
        if m.name.starts_with('$') {
            continue;
        }
        let mut ps: Vec<String> = m.params.iter().map(|p| type_name(c, &p.ty())).collect();
        if check::takes_from(m.name) {
            ps.push("from: Int = 0".into());
        }
        method(
            out,
            m.name,
            format!(
                "{}({}) -> {}",
                m.name,
                ps.join(", "),
                type_name(c, &m.ret.ty())
            ),
        );
    }
    // The type's own methods (its `private fn`s only inside the type), and
    // for a process the `process` module's functions.
    let owner = match t {
        Type::Struct(sid) if c.structs[*sid].case_of.is_none() => {
            Some((&c.structs[*sid].module, &c.structs[*sid].name))
        }
        Type::Enum(eid) => Some((&c.enums[*eid].module, &c.enums[*eid].name)),
        _ => None,
    };
    for g in methods_written(l) {
        let Some(m) = &g.method else {
            if *t == Type::Proc && g.module == "process" && !g.is_extern && !g.private {
                method(out, &g.name, signature(l, g));
            }
            continue;
        };
        if m.extends {
            continue;
        }
        let Some((tm, tn)) = owner else { continue };
        let short = tn.rsplit('.').next().unwrap_or(tn);
        if &g.module != tm || m.owner != short || m.on_type {
            continue;
        }
        if m.private && inside != Some((tm.as_str(), short)) || hidden_by_own(l, g) {
            continue;
        }
        method(out, &m.name, signature(l, g));
    }
    // What this file, or one it imports, adds with `extend`. What a mark adds
    // is there wherever the type is, and so is a part of the type.
    let seen: Vec<&String> = {
        let aliases = l.prog.aliases.get(here);
        let imports = l.prog.imports.get(here).into_iter().flatten();
        let real = |m| aliases.and_then(|a| a.get(m)).unwrap_or(m);
        imports.map(real).collect()
    };
    for g in methods_written(l).filter(|g| {
        g.module == here
            || g.method.as_ref().is_some_and(|m| m.mark.is_some())
            || seen.contains(&&g.module)
            || c.parts.contains_key(&check::qualify(&g.module, &g.name))
    }) {
        let Some(m) = g.method.as_ref().filter(|m| m.extends && !m.on_type) else {
            continue;
        };
        let key = check::qualify(&g.module, &g.name);
        let added = c.extended.get(&(t.clone(), m.name.clone()));
        // (A mark's own file finds them as the type's.)
        let marked = m.mark.map(|i| &l.prog.marked[i]);
        let its = marked.is_some_and(|x| {
            owner.is_some_and(|(tm, tn)| {
                *tm == x.module && tn.rsplit('.').next() == Some(x.name.as_str())
            })
        });
        if (its || added.is_some_and(|keys| keys.contains(&key)))
            && (!m.private || g.module == here)
        {
            method(out, &m.name, signature(l, g));
        }
    }
}

/// Is `g` one that every enum with a text has (`text`, `from`, `all`), where
/// this enum has its own of that name?
fn hidden_by_own(l: &Loaded, g: &Func) -> bool {
    let its = g.name.strip_suffix("$enum");
    its.is_some_and(|name| {
        let own = |f: &&Func| f.module == g.module && f.name == name;
        l.prog.funcs.iter().any(|f| own(&f))
    })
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

/// Completion while typing at byte `here` of `text`, the file as it is now.
/// `good` is the last version of the file that compiled, with where that
/// file starts in its source map: the names come from it, found at the same
/// place (the same line, the same column) as the cursor now. Nothing
/// compiled yet: the keywords.
pub fn complete_text(good: Option<(&Loaded, &str, usize)>, text: &str, here: usize) -> Completions {
    let mut here = here.min(text.len());
    while !text.is_char_boundary(here) {
        here -= 1;
    }
    let before = &text[..here];
    // Inside text: values for the parameters that take known names
    // (`time.zone("Amer`), and nothing elsewhere.
    let line = &before[before.rfind('\n').map_or(0, |p| p + 1)..];
    if let Some(open) = open_quote(line) {
        let start = here - (line.len() - open - 1);
        let typed = &before[start..];
        return Completions {
            from: start,
            items: text_values(&line[..open], typed),
            first: reach(good, text, start - 1)
                .map(|r| case_texts(&r, &before[..start - 1], typed, start))
                .unwrap_or_default(),
        };
    }
    let from = word_start(before);
    let reach = reach(good, text, here);
    // `http.routes().`: what the call gives, not a name.
    let after_call = reach.as_ref().is_some_and(|r| r.after_call());
    let mut items = match after_call {
        true => Vec::new(),
        false => complete_names(good, text, before),
    };
    let mut first = Vec::new();
    if let Some(r) = reach {
        // `find(1)?.lines.` too: a field of what it gives.
        if after_call || before[..from].ends_with('.') && items.is_empty() {
            if let Some(t) = r.value(from - 1) {
                let inside = r.func.and_then(|st| st.method.as_ref());
                let inside = inside.map(|m| (r.module.as_str(), m.owner.as_str()));
                members(r.l, &t, inside, &r.module, &mut items);
            }
        }
        // What a closure being written takes, and has found so far.
        if !after_call && !before[..from].ends_with('.') {
            for b in r.scope.iter().rev() {
                if !items.iter().any(|i| i.label == b.name) {
                    items.push(Item {
                        label: b.name.clone(),
                        kind: 6,
                        detail: b.detail.clone(),
                    });
                }
            }
        }
        first = expected(&r, before, from);
        items.retain(|i| !(i.kind == 20 && first.iter().any(|f| f.item.label == i.label)));
    }
    Completions { from, items, first }
}

/// What completion offers, and where the text it replaces starts (a byte
/// offset): the word being typed, or the text inside quotes.
pub struct Completions {
    pub from: usize,
    pub items: Vec<Item>,
    /// What's expected there, to be shown before the rest.
    pub first: Vec<First>,
}

/// A suggestion that fits where the cursor is: `inflect.PtBR` for a
/// parameter that takes that enum, `city: ` for a type being made.
pub struct First {
    pub item: Item,
    /// The text to write, and where the one it replaces starts.
    pub text: String,
    pub from: usize,
    /// What it's found by as somebody types: `PtBR`, `inflect.PtBR`.
    pub find: String,
}

/// The names and types of the last version that compiled, with the text up
/// to the cursor (reach.rs).
fn reach<'a, 'p>(
    good: Option<(&'a Loaded<'p>, &str, usize)>,
    text: &str,
    here: usize,
) -> Option<crate::reach::Reach<'a, 'p>> {
    let (l, ..) = good?;
    let before = &text[..here];
    let at = then(good, text, before)?;
    // (A default and an attribute's value are kept in functions nobody wrote.)
    let func = func_at(l, at).filter(|f| !crate::defaults::is_hidden(&f.name));
    let mut r = crate::reach::Reach {
        l,
        code: crate::reach::code_before(before)?,
        module: match func {
            Some(f) => f.module.clone(),
            None => module_of_file(l, at),
        },
        scope: func.map(|f| scope_at(l, f, at)).unwrap_or_default(),
        func,
    };
    r.enter_closures();
    Some(r)
}

/// Inside quotes where an enum with texts is expected, those texts:
/// `inflect.language("` offers `pt-BR`. `before`: the text up to the quote,
/// `from`: where what's inside it starts.
fn case_texts(r: &crate::reach::Reach, before: &str, typed: &str, from: usize) -> Vec<First> {
    let Some(w) = r.wanted(before.len()) else {
        return Vec::new();
    };
    let low = typed.to_lowercase();
    let mut out = Vec::new();
    for (text, detail) in r.texts(&w, before) {
        if !text.to_lowercase().contains(&low) {
            continue;
        }
        // As it's written between quotes: `\"` and `\{` for a quote and a brace.
        let quoted = crate::rows::literal(&text);
        out.push(First {
            text: quoted[1..quoted.len() - 1].to_string(),
            from,
            find: text.clone(),
            item: Item {
                label: text,
                kind: 20,
                detail,
            },
        });
    }
    out
}

/// The cases of the enum that's expected at the cursor, and the fields of
/// the type that's being made there. `word`: where the word being typed
/// starts.
fn expected(r: &crate::reach::Reach, before: &str, word: usize) -> Vec<First> {
    let start = r.typing_from();
    let typed = &before[start..word];
    let mut out = Vec::new();
    if let Some(w) = r.wanted(start) {
        for c in r.cases(&w) {
            // After `inflect.`, only its own.
            if !typed.is_empty() && typed != c.before {
                continue;
            }
            let full = format!("{}{}", c.before, c.name);
            let (label, find) = match (typed.is_empty(), &c.text) {
                (false, _) => (c.name.clone(), c.name),
                // Found by the case's name too.
                (true, Some(text)) => (text.clone(), format!("{} {full} {text}", c.name)),
                (true, None) if c.before.is_empty() => (full, c.name),
                (true, None) => (full.clone(), format!("{} {full}", c.name)),
            };
            out.push(First {
                text: label.clone(),
                from: if typed.is_empty() { start } else { word },
                find,
                item: Item {
                    label,
                    kind: 20,
                    detail: c.detail,
                },
            });
        }
    }
    if let Some(c) = r.calling(start).filter(|c| c.starts && typed.is_empty()) {
        // Those before were given in order, or by name.
        let in_order = c.at - c.used.len().min(c.at);
        for f in r.fields(&c.target).iter().skip(in_order) {
            if c.used.contains(&f.name) || r.closed(&c.target, f) {
                continue;
            }
            let ty = r.l.sm.text(f.ty.span());
            let default = f.default.as_ref();
            let default = default.map_or(String::new(), |d| format!(" = {}", r.l.sm.text(d.span)));
            out.push(First {
                text: format!("{}: ", f.name),
                from: start,
                find: f.name.clone(),
                item: Item {
                    label: format!("{}:", f.name),
                    kind: 5,
                    detail: format!("{}: {ty}{default}", f.name),
                },
            });
        }
    }
    out
}

/// The call the cursor is inside, as an editor shows it: what's called, its
/// parameters, which one is being written, and its documentation.
pub struct CallShown {
    pub text: String,
    pub params: Vec<String>,
    pub at: usize,
    pub doc: String,
}

pub fn call_at(good: Option<(&Loaded, &str, usize)>, text: &str, here: usize) -> Option<CallShown> {
    use crate::reach::Target;
    let mut here = here.min(text.len());
    while !text.is_char_boundary(here) {
        here -= 1;
    }
    // Inside a text the call is the one around it.
    let line = text[..here].rfind('\n').map_or(0, |p| p + 1);
    if let Some(open) = open_quote(&text[line..here]) {
        here = line + open;
    }
    let r = reach(good, text, here)?;
    let l = r.l;
    let c = r.calling(here)?;
    let (shown, params, doc) = match &c.target {
        Target::Func(f) => {
            let its = f.params.iter().skip(f.has_self() as usize);
            let written = |p: &crate::ast::Param| format!("{}: {}", p.name, l.sm.text(p.ty.span()));
            let doc = doc_above(l, f.name_span);
            (signature(l, f), its.map(written).collect(), doc)
        }
        Target::Make(t) | Target::Case(t, _) => {
            let mut params = Vec::new();
            for f in r.fields(&c.target) {
                if r.closed(&c.target, f) {
                    continue;
                }
                let default = f.default.as_ref();
                let default =
                    default.map_or(String::new(), |d| format!(" = {}", l.sm.text(d.span)));
                let ty = l.sm.text(f.ty.span());
                params.push(format!("{}: {ty}{default}", f.name));
            }
            let (name, span) = match (&c.target, &t.cases) {
                (Target::Case(_, i), Some(cases)) => (&cases[*i].name, cases[*i].span),
                _ => (&t.name, t.name_span),
            };
            let shown = format!("{name}({})", params.join(", "));
            (shown, params, doc_above(l, span))
        }
        Target::Known(ps, ret) => {
            let params: Vec<String> = ps.iter().map(|p| type_name(l.checked, p)).collect();
            let gives = match ret {
                Type::Unit => String::new(),
                t => format!(" -> {}", type_name(l.checked, t)),
            };
            (
                format!("({}){gives}", params.join(", ")),
                params,
                String::new(),
            )
        }
    };
    let at = match &c.named {
        Some(n) => {
            let its = |p: &String| p.split(':').next() == Some(n);
            params.iter().position(its).unwrap_or(params.len())
        }
        None => c.at,
    };
    Some(CallShown {
        text: shown,
        params,
        at,
        doc,
    })
}

/// Where the text the cursor is in starts on this line (its opening quote),
/// if it's inside quotes. Inside `{...}` in a string it's code again
/// (`"{ages.` completes `ages`'s methods), strings in there included.
fn open_quote(line: &str) -> Option<usize> {
    // Each open string, with how many `{` deep its code is (0: in the text).
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        let in_text = matches!(open.last(), Some((_, 0)));
        if escaped {
            escaped = false;
        } else if in_text {
            match c {
                '\\' => escaped = true,
                '"' => {
                    open.pop();
                }
                '{' => open.last_mut().unwrap().1 = 1,
                _ => {}
            }
        } else {
            match c {
                '"' => open.push((i, 0)),
                '/' if open.is_empty() && line[i..].starts_with("//") => return None,
                '{' if !open.is_empty() => open.last_mut().unwrap().1 += 1,
                '}' if !open.is_empty() => open.last_mut().unwrap().1 -= 1,
                _ => {}
            }
        }
    }
    match open.last() {
        Some((i, 0)) => Some(*i),
        _ => None,
    }
}

/// Text parameters whose values completion knows: the function (as
/// written after its module's name) and which argument.
const TEXT_PARAMS: &[(&str, &str)] = &[("zone", "time zone name")];

/// The values offered inside quotes: `code` is the line before the opening
/// quote, `typed` what's written inside so far.
fn text_values(code: &str, typed: &str) -> Vec<Item> {
    let code = code.trim_end();
    let Some(call) = code.strip_suffix('(') else {
        return Vec::new();
    };
    let name = call
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .unwrap_or("");
    if !TEXT_PARAMS.iter().any(|(f, _)| *f == name)
        || !call[..call.len() - name.len()].ends_with('.')
    {
        return Vec::new();
    }
    let low = typed.to_lowercase();
    let mut out: Vec<Item> = zone_names()
        .into_iter()
        .filter(|z| {
            z.to_lowercase().starts_with(&low)
                || (low.len() >= 3 && z.to_lowercase().contains(&low))
        })
        .map(|z| Item {
            label: z,
            kind: 12,
            detail: "time zone".into(),
        })
        .collect();
    out.truncate(500);
    out
}

/// The time zones of this computer (its zone files, as `time.zone` reads
/// them), sorted; just "UTC" where there are none (the playground).
pub fn zone_names() -> Vec<String> {
    let mut out = vec!["UTC".to_string()];
    let custom = std::env::var("ZONEINFO").unwrap_or_default();
    for dir in [
        custom.as_str(),
        "/usr/share/zoneinfo",
        "/usr/lib/zoneinfo",
        "/usr/share/lib/zoneinfo",
    ] {
        if dir.is_empty() || !std::path::Path::new(dir).join("UTC").exists() {
            continue;
        }
        fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                // Zone names start with a capital ("posix", "right" and
                // the index files don't); `Etc/GMT+5`-style names stay.
                if !name.starts_with(|c: char| c.is_ascii_uppercase()) || name.contains('.') {
                    continue;
                }
                let full = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let path = e.path();
                if path.is_dir() {
                    walk(&path, &full, out);
                } else if std::fs::read(&path).is_ok_and(|b| b.starts_with(b"TZif")) {
                    out.push(full);
                }
            }
        }
        walk(std::path::Path::new(dir), "", &mut out);
        break;
    }
    out.sort();
    out.dedup();
    out
}

/// Warnings for zone names written in the code (`time.zone("Amrica/X")`)
/// that this computer's zone files don't have: shown by editors before the
/// program runs. Nothing where there are no zone files.
pub fn zone_warnings(l: &Loaded) -> Vec<crate::diag::Diag> {
    let zones = zone_names();
    if zones.len() < 2 {
        return Vec::new();
    }
    let lower: HashSet<String> = zones.iter().map(|z| z.to_lowercase()).collect();
    let mut out = Vec::new();
    for f in &l.prog.funcs {
        if l.sm.file_at(f.name_span.start).path.starts_with("<std>/") {
            continue;
        }
        each_expr(&f.body, &mut |e| {
            // `time.zone(x)` is a call through the module's name.
            let args = match &e.kind {
                ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => args,
                _ => return,
            };
            let Some(g) = l
                .checked
                .callees
                .get(e.id)
                .and_then(|c| c.as_ref())
                .and_then(|c| callee_func(l, c))
            else {
                return;
            };
            if g.module != "time" || g.name != "zone" {
                return;
            }
            let Some(ExprKind::Str(name)) = args.first().map(|a| &a.value.kind) else {
                return;
            };
            let low = name.to_lowercase();
            if matches!(low.as_str(), "utc" | "etc/utc" | "z" | "local") || lower.contains(&low) {
                return;
            }
            // The closest names: fewest letters to change, then the same
            // city in another region (`Europe/Montreal`).
            let last = low.rsplit('/').next().unwrap_or(&low).to_string();
            let mut ranked: Vec<(usize, &String)> = zones
                .iter()
                .map(|z| {
                    let zl = z.to_lowercase();
                    let d = edit_distance(&zl, &low);
                    let same_city = zl.rsplit('/').next() == Some(last.as_str());
                    (if same_city { d.min(1) } else { d }, z)
                })
                .filter(|(d, _)| *d <= 3.max(low.len() / 5))
                .collect();
            ranked.sort();
            let close: Vec<&String> = ranked.into_iter().take(3).map(|(_, z)| z).collect();
            let mut d = crate::diag::Diag::new(
                format!("this computer has no time zone \"{name}\""),
                args[0].value.span,
            );
            d.help = Some(if close.is_empty() {
                "zone names look like \"America/Montreal\" or \"Europe/Paris\"; `time.zone` will fail with NotFound".into()
            } else {
                let c: Vec<String> = close.iter().map(|z| format!("\"{z}\"")).collect();
                format!("did you mean {}?", c.join(" or "))
            });
            out.push(d);
        });
    }
    out
}

/// How many letters to add, remove or change to turn `a` into `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = if ca == b[j] {
                prev
            } else {
                1 + prev.min(row[j]).min(row[j + 1])
            };
            prev = cur;
        }
    }
    row[b.len()]
}

/// Where the word at the end of `before` starts. What's in front of it may be
/// a sign of several bytes (`€`, an emoji).
pub fn word_start(before: &str) -> usize {
    before
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
        .map_or(0, |(i, c)| i + c.len_utf8())
}

/// Names and keywords (not inside text).
fn complete_names(good: Option<(&Loaded, &str, usize)>, text: &str, before: &str) -> Vec<Item> {
    let word = |b: &str| word_start(b);
    let word_start = word(before);
    // What's before the dot: a name, or fields of one (`self.lines`).
    let recv = before[..word_start].strip_suffix('.').map(|b| {
        let mut from = word(b);
        while let Some(more) = b[..from].strip_suffix('.') {
            from = word(more);
        }
        b[from..].to_string()
    });
    let (Some((l, ..)), Some(at)) = (good, then(good, text, before)) else {
        return KEYWORDS
            .iter()
            .map(|k| Item {
                label: k.to_string(),
                kind: 14,
                detail: String::new(),
            })
            .collect();
    };
    completions(l, at, recv.as_deref().filter(|r| !r.is_empty()))
}

/// Where the cursor is in the last text that compiled. On a line that was
/// there already (completing inside it), the same line and column; on a new
/// line, right after the last line above it that hasn't changed, so the
/// names in scope are the ones there.
fn then(good: Option<(&Loaded, &str, usize)>, text: &str, before: &str) -> Option<usize> {
    let (_, old, base) = good?;
    let word_start = word_start(before);
    let line = before[..word_start].matches('\n').count();
    let line_start = before[..word_start].rfind('\n').map_or(0, |p| p + 1);
    let typed = &text[line_start..word_start];
    let new_lines: Vec<&str> = text.split('\n').collect();
    let mut starts = vec![0];
    for (i, c) in old.char_indices() {
        if c == '\n' {
            starts.push(i + 1);
        }
    }
    let old_line = |i: usize| -> &str {
        let a = starts[i];
        let e = starts.get(i + 1).map_or(old.len(), |n| n - 1);
        &old[a..e]
    };
    let same = (0..line.min(starts.len()))
        .take_while(|&i| old_line(i) == new_lines[i])
        .count();
    let at = if same == line && line < starts.len() && old_line(line).starts_with(typed) {
        starts[line] + typed.len()
    } else if same > 0 {
        starts[same - 1] + old_line(same - 1).len()
    } else {
        0
    };
    Some(base + at)
}

#[cfg(test)]
mod tests {

    #[test]
    fn quotes_and_interpolation() {
        assert_eq!(open_quote(r#"time.zone("Amer"#), Some(10));
        assert_eq!(open_quote(r#"print("{ages."#), None);
        assert_eq!(open_quote(r#"print("{ages.len()} and "#), Some(6));
        assert_eq!(open_quote(r#"print("{m["#), None);
        assert_eq!(open_quote(r#"print("{m["Mon"#), Some(10));
        assert_eq!(open_quote(r#"let s = "a \" b"#), Some(8));
        assert_eq!(open_quote(r#"x // "comment"#), None);
        assert_eq!(open_quote(r#"print("done") "#), None);
    }

    use super::*;

    /// The labels offered with the cursor at `|` in `now`, after `good`
    /// compiled.
    fn offered(good: &str, now: &str) -> Vec<String> {
        let Ok(l) = crate::frontend::load("main.bx", good) else {
            panic!("the program should compile")
        };
        let v = Loaded {
            sm: &l.sm,
            prog: &l.prog,
            checked: &l.checked,
            failures: &l.failures,
        };
        let base =
            l.sm.files
                .iter()
                .find(|f| f.path == "main.bx")
                .unwrap()
                .base;
        let at = now.find('|').unwrap();
        let text = now.replace('|', "");
        complete_text(Some((&v, good, base)), &text, at)
            .items
            .into_iter()
            .map(|i| i.label)
            .collect()
    }

    const GOOD: &str = "import time\n\ntype Flight {\n  code: String\n  seats: Int\n}\n\nfn main() {\n  let city = \"Montreal\"\n  let f = Flight(\"YUL-GRU\", 180)\n  let n = 3\n  print(city)\n}\n";

    #[test]
    fn a_new_line_sees_the_names_above_it() {
        let now = GOOD.replace("  print(city)\n}", "  print(city)\n  ci|\n}");
        assert!(offered(GOOD, &now).contains(&"city".to_string()));
        let now = GOOD.replace("  print(city)\n}", "  print(city)\n  city.up|\n}");
        let got = offered(GOOD, &now);
        assert!(got.contains(&"upper".to_string()), "{got:?}");
    }

    #[test]
    fn a_dot_offers_what_the_value_has() {
        for (typed, want) in [
            ("f.", "seats"),
            ("n.", "to_float"),
            ("time.", "zone"),
            ("time.now().", "is_weekend"),
        ] {
            let now = GOOD.replace(
                "  print(city)\n}",
                &format!("  print(city)\n  {typed}|\n}}"),
            );
            let got = offered(GOOD, &now);
            if typed == "time.now()." {
                // A call's result isn't a name: nothing yet, but no crash.
                let _ = got;
                continue;
            }
            assert!(got.contains(&want.to_string()), "{typed}: {got:?}");
            if typed == "n." {
                assert!(!got.contains(&"floor_div".to_string()), "{got:?}");
            }
        }
    }

    #[test]
    fn editing_a_line_that_was_there() {
        let now = GOOD.replace("  print(city)", "  print(ci|ty)");
        assert!(offered(GOOD, &now).contains(&"city".to_string()));
        // Above everything that compiled: the names of the file still come.
        let now = format!("ma|{GOOD}");
        assert!(offered(GOOD, &now).contains(&"main".to_string()));
    }

    #[test]
    fn before_anything_compiled_the_keywords() {
        let got: Vec<String> = complete_text(None, "fn main() {\n  re", 16)
            .items
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert!(got.contains(&"return".to_string()));
    }

    #[test]
    fn zone_names_inside_quotes() {
        let have = std::path::Path::new("/usr/share/zoneinfo/America/Toronto").exists();
        let text = "fn main() {\n  let z = time.zone(\"america/mon";
        let done = complete_text(None, text, text.len());
        assert_eq!(&text[done.from..], "america/mon");
        let labels: Vec<String> = done.items.into_iter().map(|i| i.label).collect();
        if have {
            assert!(
                labels.contains(&"America/Montreal".to_string()),
                "{labels:?}"
            );
            assert!(!labels.contains(&"posix/America/Montreal".to_string()));
        } else {
            assert!(labels.is_empty());
        }
        // Other text gets nothing: not even keywords.
        let text = "fn main() {\n  print(\"re";
        assert!(complete_text(None, text, text.len()).items.is_empty());
        // After the text is closed, names again.
        let text = "fn main() {\n  print(\"a\" + re";
        assert!(!complete_text(None, text, text.len()).items.is_empty());
    }

    #[test]
    fn a_zone_this_computer_lacks_is_a_warning() {
        if !std::path::Path::new("/usr/share/zoneinfo/America/Toronto").exists() {
            return;
        }
        let src = "import time\n\nfn main() {\n  let a = time.zone(\"America/Montreall\")?\n  let b = time.zone(\"america/toronto\")?\n  let c = time.zone(\"UTC\")?\n  print(\"{a.name} {b.name} {c.name}\")\n}\n";
        let src = src.replace("fn main() {", "fn main() -> ! {");
        let Ok(l) = crate::frontend::load("main.bx", &src) else {
            panic!("the program should compile")
        };
        let v = Loaded {
            sm: &l.sm,
            prog: &l.prog,
            checked: &l.checked,
            failures: &l.failures,
        };
        let ws = zone_warnings(&v);
        assert_eq!(
            ws.len(),
            1,
            "{:?}",
            ws.iter().map(|d| &d.msg).collect::<Vec<_>>()
        );
        assert_eq!(
            ws[0].msg,
            "this computer has no time zone \"America/Montreall\""
        );
        assert!(
            ws[0]
                .help
                .as_deref()
                .unwrap_or("")
                .contains("America/Montreal"),
            "{:?}",
            ws[0].help
        );
    }
}

//! `binx check --failures`: what each function can fail with, where each
//! failure comes from, what is handled, and what can stop the program.
//!
//! It reads the program as first checked, before `catch` and failures
//! passed up by themselves are rewritten (`check::lower_failures`), so it
//! sees them as written. Kinds are the built-in `Failure` cases; a failure
//! whose kind can't be known here (a result kept in a variable, a function
//! value) is "some other failure".

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{self, Callee, Checked, Type, FAILURE_KINDS};
use crate::diag::{SourceMap, Span};

/// One bit per kind of `FAILURE_KINDS`, and `UNKNOWN` for "some other".
type Kinds = u16;
const UNKNOWN: Kinds = 1 << 7;
const ALL: Kinds = 0xff;

/// Where a kind comes from in a function: its own line, or a call.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Origin {
    pub line: usize,
    pub span: Span,
    /// The function it passes up from; none when it starts here.
    pub via: Option<String>,
}

/// A failure handled in a function.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Handled {
    pub line: usize,
    /// The kinds handled: names, or "every kind".
    pub kinds: Vec<String>,
    /// `catch`, `??`, `match`, or the function it is given to.
    pub how: String,
    /// The function whose failure it is.
    pub from: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FnReport {
    pub module: String,
    pub name: String,
    pub file: String,
    /// `fn main() -> !`: what reaches it stops the program.
    pub is_main: bool,
    /// Each kind it can fail with (an index into `FAILURE_KINDS`, or 7 for
    /// some other failure), with where it first comes from.
    pub kinds: Vec<(usize, Origin)>,
    pub handled: Vec<Handled>,
}

pub fn kind_name(k: usize) -> String {
    FAILURE_KINDS
        .get(k)
        .map_or("some other failure".to_string(), |n| n.to_string())
}

/// A place in a function where a result's failure goes on to its caller,
/// limited to `mask` (a `catch NotFound` lets every other kind through).
struct Escape<'a> {
    e: &'a Expr,
    mask: Kinds,
}

struct Func<'a> {
    f: &'a crate::ast::Func,
    can_fail: bool,
    escapes: Vec<Escape<'a>>,
    handled: Vec<(&'a Expr, Kinds, String)>,
}

pub fn analyze(prog: &Program, chk: &Checked, sm: &SourceMap) -> Vec<FnReport> {
    let syms: HashMap<String, usize> = prog
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (check::symbol(&f.module, &f.name, f.is_extern), i))
        .collect();
    let auto: HashSet<usize> = chk.auto_try.iter().copied().collect();
    let is_result = |t: &Type| match t {
        // A `T!`, or what `error(...)` and `NotFound(...)` give before
        // they meet one (an enum of the `err` case alone).
        Type::Enum(eid) => {
            let cases = &chk.enums[*eid].cases;
            cases.get(1) == Some(&chk.err_sid) || cases[..] == [chk.err_sid]
        }
        _ => false,
    };

    let mut funcs: Vec<Func> = Vec::new();
    for f in &prog.funcs {
        let can_fail = matches!(f.ret, Some(TypeExpr::Res(..)));
        let mut fu = Func {
            f,
            can_fail,
            escapes: Vec::new(),
            handled: Vec::new(),
        };
        if f.is_extern {
            funcs.push(fu);
            continue;
        }
        // What the function gives back: its last expression (through `if`
        // and `match`) and every `return`.
        let mut tails = HashSet::new();
        check::tails(&f.body, &mut tails);
        let mut returned: Vec<&Expr> = Vec::new();
        stmt_returns(&f.body, &mut returned);
        each_expr(&f.body, &mut |e: &Expr| match &e.kind {
            ExprKind::If { then, els, .. } => {
                stmt_returns(then, &mut returned);
                if let Some(b) = els {
                    stmt_returns(b, &mut returned);
                }
            }
            ExprKind::Match { arms, .. } => arms
                .iter()
                .for_each(|a| stmt_returns(&a.body, &mut returned)),
            ExprKind::Catch { body, .. } => stmt_returns(body, &mut returned),
            _ => {}
        });
        for e in &returned {
            check::branch_tails(e, &mut tails);
        }
        let returned_ids: HashSet<usize> = returned.iter().map(|e| e.id).collect();
        let is_back = |e: &Expr| tails.contains(&e.id) || returned_ids.contains(&e.id);
        // `return e`, for the `e` of a `catch e { ... }` or an `err(e)`:
        // the failure of what was caught goes on.
        let mut caught: HashMap<usize, Escape> = HashMap::new();
        each_expr(&f.body, &mut |e: &Expr| {
            let mut goes_on = |body, name: &str, of, mask| {
                each_expr(body, &mut |x: &Expr| {
                    if matches!(&x.kind, ExprKind::Var(n) if n == name) && is_back(x) {
                        caught.insert(x.id, Escape { e: of, mask });
                    }
                })
            };
            match &e.kind {
                ExprKind::Catch {
                    value,
                    kind,
                    bind: Some((name, _)),
                    body,
                } => {
                    let mask = kind.as_ref().map_or(ALL, |(k, _)| named_bit(k));
                    goes_on(body, name, value, mask);
                }
                ExprKind::Match { scrut, arms } if is_result(&chk.types[scrut.id]) => {
                    for a in arms {
                        if let Some(name) = err_name(&a.pat) {
                            goes_on(&a.body, name, scrut, ALL);
                        }
                    }
                }
                _ => {}
            }
        });
        each_expr(&f.body, &mut |e: &Expr| {
            if auto.contains(&e.id) {
                fu.escapes.push(Escape { e, mask: ALL });
            }
            if is_back(e) && can_fail && !auto.contains(&e.id) {
                let t = &chk.types[e.id];
                if let Some(of) = caught.remove(&e.id) {
                    fu.escapes.push(of);
                } else if is_result(t) || *t == Type::Struct(chk.error_sid) {
                    fu.escapes.push(Escape { e, mask: ALL });
                }
            }
            match &e.kind {
                ExprKind::Try(x) => fu.escapes.push(Escape { e: x, mask: ALL }),
                ExprKind::Catch { value, kind, .. } => match kind {
                    Some((k, _)) => {
                        let bit = named_bit(k);
                        fu.escapes.push(Escape {
                            e: value,
                            mask: ALL & !bit,
                        });
                        fu.handled.push((value, bit, "catch".into()));
                    }
                    None => fu.handled.push((value, ALL, "catch".into())),
                },
                ExprKind::Coalesce(l, _) if is_result(&chk.types[l.id]) => {
                    fu.handled.push((l, ALL, "??".into()))
                }
                ExprKind::Match { scrut, .. } if is_result(&chk.types[scrut.id]) => {
                    fu.handled.push((scrut, ALL, "match".into()))
                }
                // A result given to a function that takes one, like
                // `http.answer(show(req))`: that function handles it.
                ExprKind::Call { name, args, .. } | ExprKind::Method { name, args, .. } => {
                    for a in args {
                        if !auto.contains(&a.value.id) && is_result(&chk.types[a.value.id]) {
                            fu.handled.push((&a.value, ALL, format!("given to {name}")));
                        }
                    }
                }
                _ => {}
            }
        });
        funcs.push(fu);
    }

    // What each expression can fail with: a call gives its function's
    // kinds, `NotFound(...)` its own; anything else can't be known here.
    let source = |e: &Expr, kinds: &[Kinds]| -> (Kinds, Option<usize>) {
        match chk.callees.get(e.id).and_then(|c| c.as_ref()) {
            // An `Error` given back: whoever made it knows its kind.
            c if chk.types[e.id] == Type::Struct(chk.error_sid) => match c {
                Some(Callee::MakeError { kind, .. }) => (kind_bit(chk, *kind), None),
                _ => match &e.kind {
                    ExprKind::If { .. } | ExprKind::Match { .. } => (0, None),
                    _ => (UNKNOWN, None),
                },
            },
            Some(Callee::Func { sym, .. }) => match syms.get(sym) {
                Some(&g) if !prog.funcs[g].is_extern => (kinds[g], Some(g)),
                _ => (UNKNOWN, None),
            },
            Some(Callee::MakeError { kind, .. }) => (kind_bit(chk, *kind), None),
            _ => match &e.kind {
                // Its branches are given back too, and counted there.
                ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Catch { .. } => (0, None),
                _ => (UNKNOWN, None),
            },
        }
    };

    // Each function's kinds, until nothing changes (kinds only grow).
    let mut kinds: Vec<Kinds> = vec![0; funcs.len()];
    loop {
        let mut changed = false;
        for (i, fu) in funcs.iter().enumerate() {
            if !fu.can_fail {
                continue;
            }
            let mut k = kinds[i];
            for esc in &fu.escapes {
                k |= source(esc.e, &kinds).0 & esc.mask;
            }
            if k != kinds[i] {
                kinds[i] = k;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let line = |s: Span| sm.file_line(s.start).1;
    let mut out = Vec::new();
    for (i, fu) in funcs.iter().enumerate() {
        let f = fu.f;
        // (A closure, or code made for a `map`. A method has a `$` in its name too.)
        if f.is_extern || (f.method.is_none() && f.name.contains('$')) {
            continue;
        }
        let mut found: Vec<(usize, Origin)> = Vec::new();
        for esc in &fu.escapes {
            let (k, g) = source(esc.e, &kinds);
            let k = k & esc.mask;
            for bit in 0..8 {
                if k & (1 << bit) != 0 && !found.iter().any(|(b, _)| *b == bit) {
                    found.push((
                        bit,
                        Origin {
                            line: line(esc.e.span),
                            span: esc.e.span,
                            via: g.map(|g| shown_name(&prog.funcs[g], &f.module)),
                        },
                    ));
                }
            }
        }
        found.sort_by_key(|(b, o)| (o.line, *b));
        let handled: Vec<Handled> = fu
            .handled
            .iter()
            .filter_map(|(e, mask, how)| {
                let (k, g) = source(e, &kinds);
                let k = k & mask;
                if k == 0 {
                    return None;
                }
                Some(Handled {
                    line: line(e.span),
                    kinds: (0..8)
                        .filter(|b| k & (1 << b) != 0)
                        .map(kind_name)
                        .collect(),
                    how: how.clone(),
                    from: g.map(|g| shown_name(&prog.funcs[g], &f.module)),
                })
            })
            .collect();
        // Made for a call like `rule.test(5)` (src/held.rs): nobody wrote it.
        if crate::held::made(&f.name) {
            continue;
        }
        let file = sm.file_line(f.name_span.start).0;
        let _ = i;
        out.push(FnReport {
            module: f.module.clone(),
            name: f.shown(),
            file,
            is_main: f.module.is_empty() && f.name == "main" && fu.can_fail,
            kinds: found,
            handled,
        });
    }
    out
}

/// `e`, in the pattern `err(e)`.
fn err_name(p: &Pattern) -> Option<&str> {
    match p {
        Pattern::Case(case, names) if case == "err" => names.first().map(String::as_str),
        _ => None,
    }
}

/// The bit of the kind called `name`.
fn named_bit(name: &str) -> Kinds {
    let at = FAILURE_KINDS.iter().position(|n| *n == name);
    at.map_or(0, |i| 1 << i)
}

/// The bit of a failure's kind, from the case of `Failure` it is.
fn kind_bit(chk: &Checked, kind: usize) -> Kinds {
    1 << chk.structs[kind].case_of.map_or(6, |(_, tag)| tag)
}

/// `find` in its own module, `orders.find` from another.
fn shown_name(f: &crate::ast::Func, from: &str) -> String {
    if crate::held::made(&f.name) {
        return "a function in a value".to_string();
    }
    if f.module == from || f.module.is_empty() {
        f.shown()
    } else {
        format!(
            "{}.{}",
            f.module.rsplit('$').next().unwrap_or(&f.module),
            f.shown()
        )
    }
}

/// The `return` values in `b`, through its loops (not into `if` and
/// `match`, whose blocks are visited on their own).
fn stmt_returns<'a>(b: &'a Block, out: &mut Vec<&'a Expr>) {
    for s in b {
        match &s.kind {
            StmtKind::Return(Some(v)) => out.push(v),
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => stmt_returns(body, out),
            _ => {}
        }
    }
}

/// The report as text: one block per file, then a summary. Only the
/// functions of `modules` (the program's own code) are shown.
pub fn render(reports: &[FnReport], modules: &dyn Fn(&str) -> bool) -> String {
    let mut s = String::new();
    let mine: Vec<&FnReport> = reports.iter().filter(|r| modules(&r.module)).collect();
    let mut files: Vec<&str> = mine.iter().map(|r| r.file.as_str()).collect();
    files.dedup();
    let mut seen_files = HashSet::new();
    let (mut failing, mut handled, mut stops) = (0, 0, Vec::new());
    for file in files {
        if !seen_files.insert(file) {
            continue;
        }
        let here: Vec<&&FnReport> = mine
            .iter()
            .filter(|r| r.file == file && (!r.kinds.is_empty() || !r.handled.is_empty()))
            .collect();
        if here.is_empty() {
            continue;
        }
        s.push_str(&format!("{file}\n"));
        let width = here.iter().map(|r| r.name.len()).max().unwrap_or(0).max(6);
        for r in here {
            let mut first = true;
            let mut row = |what: String, s: &mut String| {
                let name = if first { r.name.as_str() } else { "" };
                first = false;
                s.push_str(&format!("  {name:width$}  {what}\n"));
            };
            // One line per place: the kinds that come from it together.
            let mut places: Vec<(&Origin, Vec<String>)> = Vec::new();
            for (k, o) in &r.kinds {
                match places.iter_mut().find(|(p, _)| *p == o) {
                    Some((_, ks)) => ks.push(kind_name(*k)),
                    None => places.push((o, vec![kind_name(*k)])),
                }
                if r.is_main {
                    stops.push(kind_name(*k));
                }
            }
            let label = if r.is_main {
                "stops the program"
            } else {
                "can fail"
            };
            for (o, ks) in places {
                let from = match &o.via {
                    Some(g) => format!("from {g}, line {}", o.line),
                    None => format!("line {}", o.line),
                };
                row(format!("{label:17}  {}  ({from})", ks.join(", ")), &mut s);
            }
            for h in &r.handled {
                let from = h
                    .from
                    .as_ref()
                    .map_or(String::new(), |g| format!(" from {g}"));
                row(
                    format!(
                        "{:17}  {}  ({}{from}, line {})",
                        "handled",
                        h.kinds.join(", "),
                        h.how,
                        h.line
                    ),
                    &mut s,
                );
            }
            if !r.kinds.is_empty() && !r.is_main {
                failing += 1;
            }
            handled += r.handled.len();
        }
        s.push('\n');
    }
    stops.sort();
    stops.dedup();
    s.push_str(&format!(
        "{failing} function(s) can fail; {handled} place(s) handle a failure; {}\n",
        if stops.is_empty() {
            "nothing can stop the program.".to_string()
        } else {
            format!(
                "{} can stop the program (they reach `fn main() -> !`).",
                stops.join(", ")
            )
        }
    ));
    s
}

/// What `now` can fail with that `before` (the same program at `rev`)
/// couldn't, and the reverse: for code review.
pub fn changes(
    before: &[FnReport],
    now: &[FnReport],
    modules: &dyn Fn(&str) -> bool,
    rev: &str,
) -> String {
    let key = |r: &FnReport| (r.module.clone(), r.name.clone());
    let old: std::collections::HashMap<_, &FnReport> = before.iter().map(|r| (key(r), r)).collect();
    let mut lines = Vec::new();
    for r in now.iter().filter(|r| modules(&r.module)) {
        let had: Vec<usize> = old
            .get(&key(r))
            .map_or(Vec::new(), |o| o.kinds.iter().map(|(k, _)| *k).collect());
        let has: Vec<usize> = r.kinds.iter().map(|(k, _)| *k).collect();
        let verb = if r.is_main {
            "can now stop the program with"
        } else {
            "can now fail with"
        };
        for (k, o) in &r.kinds {
            if !had.contains(k) {
                let from = o.via.as_ref().map_or(format!("line {}", o.line), |g| {
                    format!("from {g}, line {}", o.line)
                });
                lines.push(format!("  {}  {verb} {} ({from})", r.name, kind_name(*k)));
            }
        }
        for k in had.iter().filter(|k| !has.contains(k)) {
            lines.push(format!(
                "  {}  no longer fails with {}",
                r.name,
                kind_name(*k)
            ));
        }
    }
    if lines.is_empty() {
        format!("\nSince {rev}: no new ways to fail.\n")
    } else {
        format!("\nSince {rev}:\n{}\n", lines.join("\n"))
    }
}

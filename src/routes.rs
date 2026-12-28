//! A route whose path has already put a variable in `{slug}`, given to a
//! function that reads `req.param("slug")`:
//!
//! ```text
//! let slug = "hello"
//! http.routes().get("/posts/{slug}", show)     // the path is "/posts/hello"
//! ```
//!
//! In double quotes `{slug}` is the variable, so the route has no part of
//! that name and `show` never gets one. Only that contradiction is refused:
//! `"{prefix}/posts/\{slug}"` puts a value in a path on purpose.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type};
use crate::diag::Diag;

/// What a route's function does, and the functions it calls.
struct Found<'a> {
    name: &'a str,
    /// The functions looked at already.
    seen: HashSet<String>,
    /// `req.param(name)`.
    read: bool,
    /// A path that still has `{name}`: a route inside a `group`.
    kept: bool,
}

struct Look<'a> {
    checked: &'a Checked,
    funcs: HashMap<String, &'a Func>,
}

pub fn check(prog: &Program, checked: &Checked) -> Result<(), Diag> {
    // Most programs have no web routes.
    if !checked.structs.iter().any(|s| s.name == "http.Routes") {
        return Ok(());
    }
    let look = Look {
        checked,
        funcs: prog
            .funcs
            .iter()
            .map(|f| (symbol(&f.module, &f.name, f.is_extern), f))
            .collect(),
    };
    let mut wrong: Vec<Diag> = Vec::new();
    for f in &prog.funcs {
        each_expr(&f.body, &mut |e| wrong.extend(look.route(e)));
    }
    match wrong.into_iter().min_by_key(|d| d.span.start) {
        Some(d) => Err(d),
        None => Ok(()),
    }
}

impl<'a> Look<'a> {
    fn is(&self, e: &Expr, name: &str) -> bool {
        matches!(&self.checked.types[e.id], Type::Struct(s) if self.checked.structs[*s].name == name)
    }

    /// `routes.get("/posts/{slug}", show)`, and `group` and the others.
    fn route(&self, e: &'a Expr) -> Option<Diag> {
        let ExprKind::Method { recv, args, .. } = &e.kind else {
            return None;
        };
        if !self.is(recv, "http.Routes") {
            return None;
        }
        let at = args
            .iter()
            .position(|a| matches!(a.value.kind, ExprKind::Interp(_)))?;
        let ExprKind::Interp(parts) = &args[at].value.kind else {
            return None;
        };
        for p in parts {
            let InterpPart::Expr(x) = p else { continue };
            let ExprKind::Var(name) = &x.kind else {
                continue;
            };
            let mut found = Found {
                name,
                seen: HashSet::new(),
                read: false,
                kept: false,
            };
            // The path too: it may have `\{slug}` as well.
            for a in &args[at..] {
                self.look(&a.value, &mut found);
            }
            if !found.read || found.kept {
                continue;
            }
            return Some(
                Diag::new(
                    format!("this path has no `{{{name}}}` left for `req.param(\"{name}\")`"),
                    x.span,
                )
                .help(format!(
                    "in double quotes, `{{{name}}}` is the value of the variable `{name}`: write the path in single quotes, or `\\{{{name}}}` to keep this one as written"
                )),
            );
        }
        None
    }

    /// This code, with the functions that it names or gives a request to.
    fn look(&self, e: &'a Expr, found: &mut Found) {
        each_inside(e, &mut |e| self.look_here(e, found));
    }

    fn look_here(&self, e: &'a Expr, found: &mut Found) {
        if let Some(sym) = &self.checked.fnrefs[e.id] {
            return self.look_in(sym, found);
        }
        let (recv, args) = match &e.kind {
            ExprKind::Str(text) => return found.path(text),
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Lit(text) = p {
                        found.path(text);
                    }
                }
                return;
            }
            ExprKind::Method { recv, args, .. } => (Some(recv), args),
            ExprKind::Call { args, .. } => (None, args),
            _ => return,
        };
        let Some(Callee::Func { sym, .. }) = &self.checked.callees[e.id] else {
            return;
        };
        let asks = recv.is_some_and(|r| self.is(r, "http.Request"));
        if asks && matches!(&e.kind, ExprKind::Method { name, .. } if name == "param") {
            let first = args.first().map(|a| &a.value.kind);
            found.read |= matches!(first, Some(ExprKind::Str(s)) if s == found.name);
            return;
        }
        // `fn(req) => show_post(db, req)`, or `group("/admin", admin())`.
        let given = asks || args.iter().any(|a| self.is(&a.value, "http.Request"));
        if given || self.is(e, "http.Routes") {
            self.look_in(sym, found);
        }
    }

    /// The same for a whole function, once. The library's own don't count.
    fn look_in(&self, sym: &str, found: &mut Found) {
        let Some(f) = self.funcs.get(sym) else {
            return;
        };
        if f.module != "http" && found.seen.insert(sym.to_string()) {
            each_expr(&f.body, &mut |e| self.look_here(e, found));
        }
    }
}

impl Found<'_> {
    fn path(&mut self, text: &str) {
        let name = self.name;
        self.kept |= text.contains(&format!("{{{name}}}"));
        self.kept |= text.contains(&format!("{{{name}...}}"));
    }
}

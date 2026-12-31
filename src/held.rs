//! Calls of a function that isn't in a variable: `rule.test(5)`, `test`
//! being a field, `checks[0](5)`, `maker()(5)`. `spawn f(5)`, `f` being a
//! variable, is done as they are.
//!
//! The parser reads the ones after `]` or `)` as a method named [`CALL`] of
//! what's before the parentheses. Once checked, each call becomes one to a
//! function made for that type of function, which has it in a parameter:
//!
//!   call$7(rule.test, 5)      fn call$7(f: fn(Int) -> Bool, $0: Int) -> Bool { f($0) }

use crate::ast::*;
use crate::diag::Span;
use crate::generics::ABSOLUTE;
use std::collections::HashMap;

/// The name of the method that `checks[0](5)` calls.
pub const CALL: &str = "$call";

/// Is `name` one of the functions made here? A call writes it with
/// [`ABSOLUTE`] before it, and the function itself has the bare name.
pub fn made(name: &str) -> bool {
    name.strip_prefix(ABSOLUTE)
        .unwrap_or(name)
        .starts_with("call$")
}

/// Rewrites the calls noted in `calls`: the expression, and the type of the
/// function it calls, as a declaration would write it. (The number the
/// checker has for a type won't do: more copies of generic types may come
/// before it in the next check, and it would be another type's.)
pub fn call(prog: &mut Program, calls: &HashMap<usize, TypeExpr>, next_id: &mut usize) {
    if calls.is_empty() {
        return;
    }
    let mut made: HashMap<String, String> = HashMap::new();
    let mut funcs = Vec::new();
    each_expr_mut(prog, &mut |e| {
        let Some(t) = calls.get(&e.id) else { return };
        let span = e.span;
        let mut fresh = |kind: ExprKind, span: Span| {
            *next_id += 1;
            Expr {
                id: *next_id - 1,
                kind,
                span,
            }
        };
        let (value, name_span, args) = match std::mem::replace(&mut e.kind, ExprKind::None) {
            ExprKind::Method {
                recv,
                name,
                name_span,
                args,
            } if name == CALL => (*recv, name_span, args),
            ExprKind::Method {
                recv,
                name,
                name_span,
                args,
            } => {
                let at = recv.span.to(name_span);
                let field = ExprKind::Field {
                    base: recv,
                    name,
                    name_span,
                };
                (fresh(field, at), name_span, args)
            }
            ExprKind::Call {
                name,
                name_span,
                args,
            } => (fresh(ExprKind::Var(name), name_span), name_span, args),
            _ => unreachable!("only calls are noted"),
        };
        let to = made.entry(t.written()).or_insert_with(|| {
            let name = format!("call${next_id}");
            funcs.push(caller(&name, t, span, next_id));
            name
        });
        let first = Arg { name: None, value };
        e.kind = ExprKind::Call {
            name: format!("{ABSOLUTE}{to}"),
            name_span,
            args: std::iter::once(first).chain(args).collect(),
        };
    });
    prog.funcs.append(&mut funcs);
}

/// `fn call$7(f: fn(Int) -> Bool, $0: Int) -> Bool { f($0) }`
fn caller(name: &str, t: &TypeExpr, span: Span, next_id: &mut usize) -> Func {
    let TypeExpr::Fn(takes, gives, _) = t else {
        unreachable!("only functions are called")
    };
    let mut var = |name: String| {
        *next_id += 1;
        Expr {
            id: *next_id - 1,
            kind: ExprKind::Var(name),
            span,
        }
    };
    let param = |name: String, t: &TypeExpr| Param {
        name,
        span,
        ty: t.clone(),
    };
    let args = (0..takes.len()).map(|i| Arg {
        name: None,
        value: var(format!("${i}")),
    });
    let args = args.collect();
    let mut called = var(String::new());
    called.kind = ExprKind::Call {
        name: "f".into(),
        name_span: span,
        args,
    };
    let rest = takes.iter().enumerate();
    Func {
        module: String::new(),
        is_extern: false,
        name: name.to_string(),
        name_span: span,
        params: std::iter::once(param("f".into(), t))
            .chain(rest.map(|(i, t)| param(format!("${i}"), t)))
            .collect(),
        ret: gives.as_deref().cloned(),
        body: vec![Stmt {
            kind: StmtKind::Expr(called),
            span,
        }],
        attrs: Vec::new(),
        method: None,
        private: false,
        generics: Vec::new(),
    }
}

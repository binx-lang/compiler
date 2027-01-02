//! Closures become ordinary functions, after checking.
//!
//! `fn(x: Int) => x * rate` in `main` becomes a function
//! `closure$1(x: Int, $env: closure$1$env) -> Int`, and the closure
//! expression becomes a value of the struct `closure$1$env`: the function's
//! address, then a copy of each variable it uses (`rate`). The function
//! starts by reading those copies back (`let rate = $env.rate`), so its
//! body is the closure's body, unchanged. A closure that uses nothing from
//! outside is just the function.
//!
//! Every function value is an object whose first field is the code: a
//! closure's struct, or an immortal object for a named function
//! (codegen.rs, `Lfnobj`). A call through a value passes the value itself
//! last (`$env`); a named function has no parameter for it and ignores it.
//! So the back ends see only functions, structs and calls, and copying a
//! closure to another process copies what it captured, like any struct.
//!
//! Capturing copies (by value): a closure can't change a variable from
//! outside (check.rs refuses it), so no closure can ever refer to itself,
//! and reference counting frees everything.

use crate::ast::*;
use crate::check::{Adapted, Callee, Checked, ClosureInfo, Filled, Type};
use crate::diag::Span;

/// Rewrites the program's closures and calls through function values.
/// Returns whether anything changed (the program is then checked again).
pub fn lower(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    let mut changed = false;
    // Calls through a value: pass the value last.
    each_expr_mut(prog, &mut |e| {
        if !matches!(chk.callees.get(e.id), Some(Some(Callee::Indirect))) {
            return;
        }
        if let ExprKind::Call {
            name,
            name_span,
            args,
        } = &mut e.kind
        {
            let id = *next_id;
            *next_id += 1;
            args.push(Arg {
                name: Some(("$env".into(), *name_span)),
                value: Expr {
                    id,
                    kind: ExprKind::Var(name.clone()),
                    span: *name_span,
                },
            });
            changed = true;
        }
    });
    changed |= adapt(prog, chk, next_id) | fill(prog, chk, next_id);
    if chk.closures.is_empty() {
        return changed;
    }
    let mut count = 0;
    // A closure's body moves into its function, closures inside it
    // included: those are lowered on the next round.
    loop {
        let mut new_funcs = Vec::new();
        let mut new_types = Vec::new();
        for f in &mut prog.funcs {
            let host = f.name.clone();
            // What's written in a function follows its settings.
            let checks = f.check_attrs();
            each_expr_in_mut(&mut f.body, &mut |e| {
                let ExprKind::Closure { .. } = &e.kind else {
                    return;
                };
                let info = &chk.closures[&e.id];
                count += 1;
                let name = format!("{host}$closure{count}");
                let kind = std::mem::replace(&mut e.kind, ExprKind::None);
                let ExprKind::Closure { params, body, .. } = kind else {
                    unreachable!()
                };
                let (mut func, decl, value) =
                    build(&name, params, body, info, e.span, next_id, chk);
                func.attrs.clone_from(&checks);
                e.kind = value;
                new_funcs.push(func);
                new_types.extend(decl);
            });
        }
        if new_funcs.is_empty() {
            break;
        }
        prog.funcs.append(&mut new_funcs);
        prog.types.append(&mut new_types);
    }
    true
}

/// Puts a function around each value in `chk.adapted`, before the closures:
///
/// - `orders.show` becomes the struct `{ code, orders }`, whose function
///   calls `$env.$value.show(req)`: a closure that copied `orders`.
/// - `home`, a function that can't fail where one that may is wanted, becomes
///   a function that calls it and gives its answer as a success.
/// - Any other value (a variable, a closure) is copied into a struct as
///   `orders` is, and called from there.
fn adapt(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    let mut funcs = Vec::new();
    let mut types = Vec::new();
    // A value stays inside what goes around it, and is met again there.
    let mut done = std::collections::HashSet::new();
    for f in &mut prog.funcs {
        let host = f.name.clone();
        each_expr_in_mut(&mut f.body, &mut |e| {
            let Some(info) = chk.adapted.get(&e.id) else {
                return;
            };
            if !done.insert(e.id) {
                return;
            }
            let name = format!("{host}$value{}", done.len());
            let named = !info.method && chk.fnrefs[e.id].is_some();
            let (func, decl, value) = around(&name, e, info, named, next_id, chk);
            *e = value;
            funcs.push(func);
            types.extend(decl);
        });
    }
    let changed = !funcs.is_empty();
    prog.funcs.append(&mut funcs);
    prog.types.append(&mut types);
    changed
}

/// `req.validated()`, where a `NewOrder` goes, becomes a call to a function
/// of its own:
///
///     fn main$filled1($req: http.Request) -> NewOrder! {
///       let $text = $req.filled_text("{!city s!pallets i}", false)?
///       let $value: NewOrder? = json.decode($text)
///       match $value {
///         some($v) -> $v
///         none -> { json.refused($text, "{!city s!pallets i}", true, false)?  panic(...) }
///       }
///     }
///
/// `let c: Config = json.decode(text)`, where a failure can go up, becomes
/// the same with `$text` as what it takes.
fn fill(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    let mut funcs = Vec::new();
    for f in &mut prog.funcs {
        let host = f.name.clone();
        each_expr_in_mut(&mut f.body, &mut |e| {
            let Some(info) = chk.filled.get(&e.id) else {
                return;
            };
            let ExprKind::Method { recv, args, .. } =
                std::mem::replace(&mut e.kind, ExprKind::None)
            else {
                return;
            };
            let from = match (&info.request, args.into_iter().next()) {
                (None, Some(text)) => text.value,
                _ => *recv,
            };
            let name = format!("{host}$filled{}", funcs.len() + 1);
            funcs.push(filler(&name, info, e.span, next_id, chk));
            e.kind = ExprKind::Call {
                name,
                name_span: e.span,
                args: vec![Arg {
                    name: None,
                    value: from,
                }],
            };
        });
    }
    let changed = !funcs.is_empty();
    prog.funcs.append(&mut funcs);
    changed
}

fn filler(name: &str, info: &Filled, span: Span, next_id: &mut usize, chk: &Checked) -> Func {
    let mut fresh = |kind: ExprKind| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let ty = rewritten(&info.ty, chk, span);
    let mut call = |on: &str, name: &str, args: Vec<ExprKind>| {
        let recv = Box::new(fresh(ExprKind::Var(on.into())));
        let args = args
            .into_iter()
            .map(|k| Arg {
                name: None,
                value: fresh(k),
            })
            .collect();
        fresh(ExprKind::Method {
            recv,
            name: name.into(),
            name_span: span,
            args,
        })
    };
    let shape = || ExprKind::Str(info.shape.clone());
    let text = call(
        "$req",
        "filled_text",
        vec![shape(), ExprKind::Bool(info.query)],
    );
    let decode = if info.strict {
        "decode_strict"
    } else {
        "decode"
    };
    let value = call("$json", decode, vec![ExprKind::Var("$text".into())]);
    let request = info.request.is_some();
    let refused = call(
        "$json",
        "refused",
        vec![
            ExprKind::Var("$text".into()),
            shape(),
            ExprKind::Bool(request),
            ExprKind::Bool(info.strict),
        ],
    );

    let stmt = |kind: StmtKind| Stmt { kind, span };
    let keep = |name: &str, ty: Option<TypeExpr>, value: Expr| {
        stmt(StmtKind::Let {
            name: name.into(),
            name_span: span,
            mutable: false,
            ty,
            value,
        })
    };
    let why = fresh(ExprKind::Str("a value was refused with no reason".into()));
    let stop = fresh(ExprKind::Call {
        name: "panic".into(),
        name_span: span,
        args: vec![Arg {
            name: None,
            value: why,
        }],
    });
    let arm = |pat: Pattern, body: Vec<Stmt>| Arm {
        pat,
        pat_span: span,
        as_next: false,
        body,
    };
    let found = fresh(ExprKind::Var("$v".into()));
    let arms = vec![
        arm(
            Pattern::Some("$v".into()),
            vec![stmt(StmtKind::Expr(found))],
        ),
        arm(
            Pattern::None,
            vec![
                stmt(StmtKind::Expr(fresh(ExprKind::Try(Box::new(refused))))),
                stmt(StmtKind::Expr(stop)),
            ],
        ),
    ];
    let scrut = Box::new(fresh(ExprKind::Var("$value".into())));
    let mut body = vec![
        keep("$text", None, fresh(ExprKind::Try(Box::new(text)))),
        keep(
            "$value",
            Some(TypeExpr::Opt(Box::new(ty.clone()), span)),
            value,
        ),
        stmt(StmtKind::Expr(fresh(ExprKind::Match { scrut, arms }))),
    ];
    if !request {
        body.remove(0);
    }
    Func {
        module: info.module.clone(),
        is_extern: false,
        name: name.to_string(),
        name_span: span,
        params: vec![Param {
            name: if request { "$req" } else { "$text" }.into(),
            span,
            ty: rewritten(info.request.as_ref().unwrap_or(&Type::Str), chk, span),
        }],
        ret: Some(TypeExpr::Res(Some(Box::new(ty)), span)),
        body,
        attrs: Vec::new(),
        method: None,
        private: false,
        generics: Vec::new(),
    }
}

/// The function `name` around the function value `e`, the struct that holds
/// what it needs (nothing for a `named` function), and what stands for `e`.
fn around(
    name: &str,
    e: &mut Expr,
    info: &Adapted,
    named: bool,
    next_id: &mut usize,
    chk: &Checked,
) -> (Func, Option<TypeDecl>, Expr) {
    let span = e.span;
    let mut fresh = |kind: ExprKind| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let known = |t: &Type| rewritten(t, chk, span);
    let held = "$value".to_string();
    let mut params: Vec<Param> = Vec::new();
    let mut args: Vec<Arg> = Vec::new();
    for (i, t) in info.params.iter().enumerate() {
        let p = format!("$p{i}");
        params.push(Param {
            name: p.clone(),
            span,
            ty: known(t),
        });
        args.push(Arg {
            name: None,
            value: fresh(ExprKind::Var(p)),
        });
    }

    let mut body = Vec::new();
    let mut decl = None;
    let (call, value) = if named {
        let call = match &e.kind {
            ExprKind::Field {
                base,
                name,
                name_span,
            } => ExprKind::Method {
                recv: Box::new(Expr {
                    id: fresh(ExprKind::None).id,
                    kind: base.kind.clone(),
                    span: base.span,
                }),
                name: name.clone(),
                name_span: *name_span,
                args,
            },
            ExprKind::Var(f) => ExprKind::Call {
                name: f.clone(),
                name_span: span,
                args,
            },
            _ => unreachable!("a function's name"),
        };
        (call, ExprKind::Var(name.to_string()))
    } else {
        let env = format!("{name}$env");
        // (Where the name is written, for `binx upgrade`.)
        let (method, method_span) = match &e.kind {
            ExprKind::Field {
                name, name_span, ..
            } => (name.clone(), *name_span),
            _ => (String::new(), span),
        };
        let (held_expr, held_type) = match std::mem::replace(&mut e.kind, ExprKind::None) {
            ExprKind::Field { base, .. } if info.method => {
                let t = chk.types[base.id].clone();
                (*base, t)
            }
            kind => (
                Expr {
                    id: e.id,
                    kind,
                    span,
                },
                chk.types[e.id].clone(),
            ),
        };
        let field = |name: &str, ty| FieldDecl {
            name: name.into(),
            span,
            ty,
            sensitive: false,
            private: false,
            default: None,
            marks: Vec::new(),
        };
        decl = Some(TypeDecl {
            module: info.module.clone(),
            name: env.clone(),
            name_span: span,
            fields: vec![
                field("$code", TypeExpr::Named("Int".into(), span)),
                field(&held, known(&held_type)),
            ],
            cases: None,
            sensitive: false,
            private: false,
            is_mark: false,
            marks: Vec::new(),
            generics: Vec::new(),
            of: None,
            implements: Vec::new(),
            interface: None,
        });
        params.push(Param {
            name: "$env".into(),
            span,
            ty: TypeExpr::Named(env.clone(), span),
        });
        let read = ExprKind::Field {
            base: Box::new(fresh(ExprKind::Var("$env".into()))),
            name: held.clone(),
            name_span: span,
        };
        let call = if info.method {
            ExprKind::Method {
                recv: Box::new(fresh(read)),
                name: method,
                name_span: method_span,
                args,
            }
        } else {
            let value = fresh(read);
            body.push(Stmt {
                kind: StmtKind::Let {
                    name: held.clone(),
                    name_span: span,
                    mutable: false,
                    ty: None,
                    value,
                },
                span,
            });
            args.push(Arg {
                name: Some(("$env".into(), span)),
                value: fresh(ExprKind::Var(held.clone())),
            });
            ExprKind::Call {
                name: held,
                name_span: span,
                args,
            }
        };
        let code = fresh(ExprKind::CodeAddr(name.to_string()));
        let made = ExprKind::Call {
            name: env,
            name_span: span,
            args: [code, held_expr]
                .into_iter()
                .map(|value| Arg { name: None, value })
                .collect(),
        };
        let shape = Type::Func(info.params.clone(), Box::new(info.ret.clone()));
        (call, ExprKind::AsFunc(Box::new(fresh(made)), known(&shape)))
    };
    body.push(Stmt {
        kind: StmtKind::Expr(fresh(call)),
        span,
    });
    let func = Func {
        module: info.module.clone(),
        is_extern: false,
        name: name.to_string(),
        name_span: span,
        params,
        ret: (info.ret != Type::Unit).then(|| known(&info.ret)),
        body,
        attrs: Vec::new(),
        method: None,
        private: false,
        generics: Vec::new(),
    };
    (func, decl, fresh(value))
}

/// `t` for the second check. The numbers of `T!` types depend on the order
/// they are first seen in, and `Error`'s comes after every struct's: both
/// change when closures become functions and structs, so those types are
/// written out again. The program's own types keep their numbers (the
/// structs added here go last).
pub(crate) fn rewritten(t: &Type, chk: &Checked, span: Span) -> TypeExpr {
    let again = |t: &Type| Box::new(rewritten(t, chk, span));
    match t {
        Type::List(x) => TypeExpr::List(again(x), span),
        Type::Map(k, v) => TypeExpr::Map(again(k), again(v), span),
        Type::Chan(x) => TypeExpr::Chan(again(x), span),
        Type::Opt(x) => TypeExpr::Opt(again(x), span),
        Type::Func(params, ret) => TypeExpr::Fn(
            params.iter().map(|p| rewritten(p, chk, span)).collect(),
            (**ret != Type::Unit).then(|| again(ret)),
            span,
        ),
        Type::Enum(eid) if chk.received_inner.contains_key(eid) => {
            TypeExpr::Received(again(&chk.received_inner[eid]), span)
        }
        Type::Struct(sid) if *sid == chk.error_sid => TypeExpr::Named("Error".into(), span),
        Type::Enum(eid) if chk.result_inner.contains_key(eid) => {
            let inner = &chk.result_inner[eid];
            TypeExpr::Res((*inner != Type::Unit).then(|| again(inner)), span)
        }
        _ => TypeExpr::Known(t.clone(), span),
    }
}

/// `body`, able to declare again the `names` that the compiler declares just
/// before it (what a closure copied, the error of a `catch Kind(e)`). Its own
/// variables hide those, as in any inner block: it goes in a block of its
/// own then, `match true { _ -> { body } }`.
pub fn hiding(
    body: Block,
    names: &[&str],
    span: Span,
    fresh: &mut impl FnMut(ExprKind) -> Expr,
) -> Block {
    let hides = body
        .iter()
        .any(|s| matches!(&s.kind, StmtKind::Let { name, .. } if names.contains(&name.as_str())));
    if !hides {
        return body;
    }
    let scrut = Box::new(fresh(ExprKind::Bool(true)));
    let arms = vec![Arm {
        pat: Pattern::Wildcard,
        pat_span: span,
        as_next: false,
        body,
    }];
    vec![Stmt {
        kind: StmtKind::Expr(fresh(ExprKind::Match { scrut, arms })),
        span,
    }]
}

/// The function a closure becomes, the struct of what it copies (if it
/// copies anything), and the expression that now stands for the closure.
fn build(
    name: &str,
    params: Vec<ClosureParam>,
    body: Block,
    info: &ClosureInfo,
    span: Span,
    next_id: &mut usize,
    chk: &Checked,
) -> (Func, Option<TypeDecl>, ExprKind) {
    let mut fresh = |kind: ExprKind| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let known = |t: &Type| rewritten(t, chk, span);
    let mut fparams: Vec<Param> = params
        .iter()
        .zip(&info.params)
        .map(|(p, t)| Param {
            name: p.name.clone(),
            span: p.span,
            ty: known(t),
        })
        .collect();
    let mut fbody = Vec::new();
    let mut decl = None;
    let value = if info.captures.is_empty() {
        ExprKind::Var(name.to_string())
    } else {
        let env_type = format!("{name}$env");
        let mut fields = vec![FieldDecl {
            name: "$code".into(),
            span,
            ty: TypeExpr::Named("Int".into(), span),
            sensitive: false,
            private: false,
            default: None,
            marks: Vec::new(),
        }];
        let mut args = vec![Arg {
            name: None,
            value: fresh(ExprKind::CodeAddr(name.to_string())),
        }];
        for (v, t) in &info.captures {
            // A `Json` parameter's text is JSON already, in here too: the
            // `let` says so, and check.rs reads it.
            let is_json = *t == Type::Json;
            let t = if is_json { &Type::Str } else { t };
            // A result stays one: without its type, a closure that can fail
            // would pass the failure up here.
            let is_result = matches!(t, Type::Enum(id) if chk.result_inner.contains_key(id));
            fields.push(FieldDecl {
                name: v.clone(),
                span,
                ty: known(t),
                sensitive: false,
                private: false,
                default: None,
                marks: Vec::new(),
            });
            args.push(Arg {
                name: None,
                value: fresh(ExprKind::Var(v.clone())),
            });
            // `let rate = $env.rate`, first thing in the function.
            let base = fresh(ExprKind::Var("$env".into()));
            let read = fresh(ExprKind::Field {
                base: Box::new(base),
                name: v.clone(),
                name_span: span,
            });
            fbody.push(Stmt {
                kind: StmtKind::Let {
                    name: v.clone(),
                    name_span: span,
                    mutable: false,
                    ty: if is_json {
                        Some(TypeExpr::Named("Json".into(), span))
                    } else {
                        is_result.then(|| known(t))
                    },
                    value: read,
                },
                span,
            });
        }
        fparams.push(Param {
            name: "$env".into(),
            span,
            ty: TypeExpr::Named(env_type.clone(), span),
        });
        decl = Some(TypeDecl {
            module: info.module.clone(),
            name: env_type.clone(),
            name_span: span,
            fields,
            cases: None,
            sensitive: false,
            private: false,
            is_mark: false,
            marks: Vec::new(),
            generics: Vec::new(),
            of: None,
            implements: Vec::new(),
            interface: None,
        });
        let ctor = fresh(ExprKind::Call {
            name: env_type,
            name_span: span,
            args,
        });
        let fty = Type::Func(info.params.clone(), Box::new(info.ret.clone()));
        ExprKind::AsFunc(Box::new(ctor), known(&fty))
    };
    // `db.run("commit")`, last in an `-> !` closure: its value is dropped.
    // Said here, where it's still the body's last line (as
    // `check::lower_failures` does for functions).
    let mut body = body;
    let last = body.last().map(|s| (&s.kind, s.span));
    if let Some((StmtKind::Expr(e), span)) = last {
        if chk.drop_tails.contains(&e.id) {
            body.push(Stmt {
                kind: StmtKind::Return(None),
                span,
            });
        }
    }
    let copied: Vec<&str> = info.captures.iter().map(|(v, _)| v.as_str()).collect();
    fbody.extend(hiding(body, &copied, span, &mut fresh));
    let func = Func {
        module: info.module.clone(),
        is_extern: false,
        name: name.to_string(),
        name_span: span,
        params: fparams,
        ret: (info.ret != Type::Unit).then(|| known(&info.ret)),
        body: fbody,
        attrs: Vec::new(),
        method: None,
        private: false,
        generics: Vec::new(),
    };
    (func, decl, value)
}

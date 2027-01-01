//! Interfaces: `interface Cache { fn get(self, key: String) -> String? }`,
//! and `type FileCache implements Cache { ... }`. A `Cache` is a value of any
//! type that implements it.
//!
//! How it works: BinX compiles a whole program at once, so every type that
//! implements `Cache` is known. The interface becomes an enum with a case for
//! each, `Cache.get` a function that looks at the case and calls that type's
//! own `get`, and a `FileCache` where a `Cache` goes is put in its case:
//!
//!     enum Cache { FileCache(value: FileCache)  redis.Client(value: redis.Client) }
//!
//!     fn Cache$get(self: Cache, key: String) -> String? {
//!       match self {
//!         FileCache($v) -> return FileCache$get($v, key)
//!         redis.Client($v) -> return redis.Client$get($v, key)
//!       }
//!     }
//!
//! So everything that works on an enum works here: a copy for another
//! process, a list of them, a field. A call through the interface costs the
//! choice of a case; on a `FileCache` itself nothing changes, it calls its
//! own function.
//!
//! The checker finds who implements what (`Checker::implementers`), and which
//! values go where an interface is wanted. This makes the rest between two
//! checks, with the copies of generic code (generics.rs).

use std::collections::HashMap;

use crate::ast::*;
use crate::check::qualify;
use crate::diag::Span;
use crate::generics::ABSOLUTE;

/// A type that implements an interface.
#[derive(Clone)]
pub struct Case {
    /// The interface's qualified name.
    pub interface: String,
    /// The case's name: the type's, as messages show it.
    pub name: String,
    pub ty: TypeExpr,
    /// The interface's functions the type has itself.
    pub has: Vec<Has>,
}

#[derive(Clone)]
pub struct Has {
    pub name: String,
    /// The type's function, by its qualified name.
    pub key: String,
    /// A `var fn`: it gives the changed value back.
    pub var: bool,
    /// A `var fn` with an answer (`Method::answers`).
    pub answers: bool,
    /// It returns nothing.
    pub quiet: bool,
}

/// A value put where an interface goes.
#[derive(Clone)]
pub struct Put {
    /// The case it goes in, by its qualified name (`Cache#FileCache`).
    pub case: String,
    pub inside: Inside,
}

/// Where the value is, in what's given.
#[derive(Clone, Copy, PartialEq)]
pub enum Inside {
    Nothing,
    /// A `FileCache?`, where a `Cache?` goes.
    Optional,
    /// A `FileCache!`, where a `Cache!` goes.
    Result,
}

/// The name that a function with a body keeps when a type has its own.
pub const BASE: &str = "$base";

/// Puts each type in the interfaces it implements. True if something changed:
/// the program must be checked again.
pub fn fill(prog: &mut Program, all: &[Case], next_id: &mut usize) -> bool {
    let mut changed = false;
    for i in 0..prog.types.len() {
        let t = &prog.types[i];
        let Some(needs) = t.interface.clone() else {
            continue;
        };
        let (key, module, owner) = (
            qualify(&t.module, &t.name),
            t.module.clone(),
            t.name.clone(),
        );
        let mine: Vec<&Case> = all.iter().filter(|c| c.interface == key).collect();
        let cases = t.cases.iter().flatten().map(|c| &c.name);
        if cases.eq(mine.iter().map(|c| &c.name)) {
            continue;
        }
        changed = true;
        let span = t.name_span;
        let field = |c: &&Case| CaseDecl {
            name: c.name.clone(),
            span,
            fields: vec![FieldDecl {
                name: "value".into(),
                span,
                ty: c.ty.clone(),
                sensitive: false,
                private: false,
                default: None,
                marks: Vec::new(),
            }],
            text: None,
        };
        prog.types[i].cases = Some(mine.iter().map(field).collect());

        // Its functions choose among the types.
        let of_it = |f: &Func| {
            let m = f
                .method
                .as_ref()
                .filter(|m| !m.extends && !m.name.ends_with(BASE));
            f.module == module && m.is_some_and(|m| m.owner == owner)
        };
        let names: Vec<String> = prog.funcs.iter().map(|f| f.name.clone()).collect();
        let mut more = Vec::new();
        for f in prog.funcs.iter_mut().filter(|f| of_it(f)) {
            let name = f.method.as_ref().expect("a method").name.clone();
            let own = |c: &&Case| c.has.iter().find(|h| h.name == name).cloned();
            let own: Vec<(&Case, Has)> = mine.iter().filter_map(|c| Some((*c, own(c)?))).collect();
            let mut rest = None;
            if !needs.contains(&name) {
                if own.is_empty() {
                    continue;
                }
                // Its body, for the types without one of their own.
                let base = format!("{}{BASE}", f.name);
                if !names.contains(&base) {
                    let mut b = f.clone();
                    b.name = base.clone();
                    b.method.as_mut().expect("a method").name = format!("{name}{BASE}");
                    more.push(b);
                }
                rest = Some(qualify(&module, &base));
            }
            f.body = choose(f, &key, &own, rest, next_id);
        }
        prog.funcs.append(&mut more);
    }
    changed
}

/// `match self { FileCache($v) -> return FileCache$get($v, key) ... }`
fn choose(
    f: &Func,
    interface: &str,
    own: &[(&Case, Has)],
    rest: Option<String>,
    next_id: &mut usize,
) -> Block {
    let at = Span::new(f.name_span.start, f.name_span.start);
    let span = f.name_span;
    let mut node = |kind: ExprKind| {
        *next_id += 1;
        Expr {
            id: *next_id - 1,
            kind,
            span,
        }
    };
    let arg = |value: Expr| Arg { name: None, value };
    let stmt = |kind: StmtKind| Stmt { kind, span: at };
    // `KEY($v, key)`
    let mut call = |key: &str, first: &str| {
        let names = f.params[1..].iter().map(|p| p.name.as_str());
        let args = std::iter::once(first).chain(names);
        let args = args.map(|n| arg(node(ExprKind::Var(n.into())))).collect();
        node(ExprKind::Call {
            name: format!("{ABSOLUTE}{key}"),
            name_span: span,
            args,
        })
    };
    let var = f.method.as_ref().is_some_and(|m| m.var);
    let answers = f.method.as_ref().is_some_and(|m| m.answers);
    let mut made: Vec<(Pattern, Expr, bool, Option<String>)> = Vec::new();
    // Of those, the ones that change the value and have an answer.
    let mut both = Vec::new();
    for (c, h) in own {
        let pat = Pattern::Case(c.name.clone(), vec!["$v".into()]);
        let back = (var && h.var).then(|| format!("{ABSOLUTE}{interface}#{}", c.name));
        both.push(h.answers);
        made.push((pat, call(&h.key, "$v"), h.quiet && !h.var, back));
    }
    if let Some(base) = rest {
        let quiet = f.ret.is_none();
        both.push(answers);
        made.push((Pattern::Wildcard, call(&base, "self"), quiet, None));
    }
    let mut arms = Vec::new();
    for ((pat, call, quiet, back), both) in made.into_iter().zip(both) {
        let changed = node(ExprKind::Call {
            name: crate::check::CHANGED.into(),
            name_span: span,
            args: Vec::new(),
        });
        // `self = KEY(self)`, or `self = FileCache(KEY($v))`.
        let mut keep = |value: Expr| {
            let value = match &back {
                Some(name) => node(ExprKind::Call {
                    name: name.clone(),
                    name_span: span,
                    args: vec![arg(value)],
                }),
                None => value,
            };
            let target = node(ExprKind::Var("self".into()));
            stmt(StmtKind::Assign { target, value })
        };
        if both {
            // Its answer, the changed value back in its place, the answer.
            let name = crate::check::ANSWER.to_string();
            let answer = stmt(StmtKind::Let {
                name: name.clone(),
                name_span: span,
                mutable: false,
                ty: None,
                value: call,
            });
            let kept = keep(changed);
            let give = stmt(StmtKind::Return(Some(node(ExprKind::Var(name)))));
            arms.push(Arm {
                pat,
                pat_span: span,
                as_next: false,
                body: vec![answer, kept, give],
            });
            continue;
        }
        if answers && back.is_some() {
            // It can't fail, where the interface lets it: nothing but the
            // changed value.
            let body = vec![keep(call), stmt(StmtKind::Return(None))];
            arms.push(Arm {
                pat,
                pat_span: span,
                as_next: false,
                body,
            });
            continue;
        }
        let body = match (back, quiet) {
            // The changed value, back in its case.
            (Some(name), _) => {
                let kind = ExprKind::Call {
                    name,
                    name_span: span,
                    args: vec![arg(call)],
                };
                vec![stmt(StmtKind::Return(Some(node(kind))))]
            }
            (None, true) => {
                let back = (var && !answers).then(|| node(ExprKind::Var("self".into())));
                vec![stmt(StmtKind::Expr(call)), stmt(StmtKind::Return(back))]
            }
            (None, false) => vec![stmt(StmtKind::Return(Some(call)))],
        };
        arms.push(Arm {
            pat,
            pat_span: span,
            as_next: false,
            body,
        });
    }
    let scrut = Box::new(node(ExprKind::Var("self".into())));
    vec![stmt(StmtKind::Expr(node(ExprKind::Match { scrut, arms })))]
}

/// Puts each value the checker noted in its interface's case.
pub fn put(prog: &mut Program, all: &HashMap<usize, Put>, next_id: &mut usize) {
    if all.is_empty() {
        return;
    }
    // A copy of a generic interface has its cases one check later: a value
    // for one of them waits for it.
    let mut known = std::collections::HashSet::new();
    for t in prog.types.iter().filter(|t| t.interface.is_some()) {
        for c in t.cases.iter().flatten() {
            known.insert(qualify(&t.module, &format!("{}#{}", t.name, c.name)));
        }
    }
    let mut done = std::collections::HashSet::new();
    each_expr_mut(prog, &mut |e| {
        let put = all.get(&e.id).filter(|p| known.contains(&p.case));
        let Some(put) = put.filter(|_| done.insert(e.id)) else {
            return;
        };
        let span = e.span;
        let mut node = |kind: ExprKind| {
            *next_id += 1;
            Expr {
                id: *next_id - 1,
                kind,
                span,
            }
        };
        let value = node(std::mem::replace(&mut e.kind, ExprKind::None));
        let into = |value: Expr| ExprKind::Call {
            name: format!("{ABSOLUTE}{}", put.case),
            name_span: span,
            args: vec![Arg { name: None, value }],
        };
        if put.inside == Inside::Nothing {
            e.kind = into(value);
            return;
        }
        // `match value { some($v) -> Case($v)  none -> none }`, or
        // `match value { ok($v) -> Case($v)  err($e) -> $reraise($e) }`
        let held = node(ExprKind::Var("$v".into()));
        let held = node(into(held));
        let arm = |pat: Pattern, e: Expr| Arm {
            pat,
            pat_span: span,
            as_next: false,
            body: vec![Stmt {
                kind: StmtKind::Expr(e),
                span,
            }],
        };
        let arms = if put.inside == Inside::Optional {
            let none = node(ExprKind::None);
            vec![
                arm(Pattern::Some("$v".into()), held),
                arm(Pattern::None, none),
            ]
        } else {
            let failed = node(ExprKind::Var("$e".into()));
            let again = node(ExprKind::Call {
                name: "$reraise".into(),
                name_span: span,
                args: vec![Arg {
                    name: None,
                    value: failed,
                }],
            });
            vec![
                arm(Pattern::Case("ok".into(), vec!["$v".into()]), held),
                arm(Pattern::Case("err".into(), vec!["$e".into()]), again),
            ]
        };
        e.kind = ExprKind::Match {
            scrut: Box::new(value),
            arms,
        };
    });
}

/// `fn put(self, key: String, value: String) -> !`, as it's written.
pub fn signature(f: &Func) -> String {
    let m = f.method.as_ref().expect("a method");
    let params = f.params.iter().map(|p| match p.name.as_str() {
        "self" => "self".to_string(),
        n => format!("{n}: {}", p.ty.written()),
    });
    let params: Vec<String> = params.collect();
    let ret = match &f.ret {
        Some(t) if !m.var || m.answers => format!(" -> {}", t.written()),
        _ => String::new(),
    };
    let var = if m.var { "var " } else { "" };
    format!("{var}fn {}({}){ret}", m.name, params.join(", "))
}

/// `self` and the arms, in a function that `choose` wrote.
pub fn arms(f: &Func) -> Option<(&Expr, &[Arm])> {
    let [Stmt {
        kind: StmtKind::Expr(e),
        ..
    }] = &f.body[..]
    else {
        return None;
    };
    let ExprKind::Match { scrut, arms } = &e.kind else {
        return None;
    };
    let ours = |a: &Arm| matches!(&a.pat, Pattern::Case(_, n) if *n == ["$v"]);
    arms.first().is_some_and(ours).then_some((scrut, arms))
}

//! Constants: `let NAME = value` written outside functions.
//!
//! A constant's value must be known when the program compiles: number,
//! text and true/false literals, `none`, lists and maps of them, arithmetic and
//! comparisons on them, text with `{...}` parts made of them, other
//! constants, enum cases, and values of your own types made of all these
//! (`let SHOP = Address("Montreal", "H2X")`). No function calls: `let STARTED = time.now()` is an error, since that
//! is only known while the program runs.
//!
//! How it works: each constant becomes a hidden function `NAME$0let()` that
//! returns its value (`$` can't appear in a BinX name, so it never clashes),
//! and the checker turns each use of `NAME` (or `module.NAME`) into a call
//! of it, after checking the name isn't a local variable. Once everything is
//! checked, `inline` puts a number, a text or true/false in place of the
//! call, so a constant costs what its value costs; for lists, maps and the
//! rest it's made at the first use and kept (kept_constant in codegen.rs).
//!
//! The rules that keep one name with one meaning:
//! - a constant's name can't also be a function or type of its module, or
//!   another constant's;
//! - no local variable, parameter or loop variable can reuse it (checked by
//!   the checker, where scopes are known);
//! - constants can't refer to each other in a circle.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{qualify, symbol, Callee, Checked, Type};
use crate::defaults::Names;
use crate::diag::{Diag, Span};
use crate::generics::ABSOLUTE;

/// The hidden function holding constant `name`. (The 0: no method is called `0let`, and
/// one of type `T` called `let` is `T$let`.)
pub fn hidden(name: &str) -> String {
    format!("{name}$0let")
}

/// Is `name` (a function's name) a constant's hidden function?
pub fn is_hidden(name: &str) -> bool {
    name.ends_with("$0let")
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

/// The longest text put together while compiling, in bytes.
const MOST_TEXT: usize = 1 << 20;

/// A constant's value as a literal, if it's simple: numbers, true/false,
/// arithmetic that can't fail, and text, also when it's put together from
/// other constants (`BASE + "/v2"`, `"{BASE}/v2"`).
pub fn value(e: &Expr, bodies: &HashMap<String, &Expr>, chk: &Checked) -> Option<ExprKind> {
    let int = |e: &Expr| match value(e, bodies, chk) {
        Some(ExprKind::Int(v)) => Some(v),
        _ => None,
    };
    let text = |e: &Expr| match value(e, bodies, chk) {
        Some(ExprKind::Str(s)) => Some(s),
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
        ExprKind::Binary(BinOp::Add, l, r) if chk.types[l.id] == Type::Str => {
            let mut all = text(l)?;
            all.push_str(&text(r)?);
            (all.len() <= MOST_TEXT).then_some(ExprKind::Str(all))?
        }
        ExprKind::Interp(parts) => {
            let mut all = String::new();
            for p in parts {
                match p {
                    InterpPart::Lit(s) => all.push_str(s),
                    InterpPart::Expr(x) => match value(x, bodies, chk)? {
                        ExprKind::Str(s) => all.push_str(&s),
                        ExprKind::Int(n) => all.push_str(&n.to_string()),
                        _ => return None,
                    },
                }
            }
            (all.len() <= MOST_TEXT).then_some(ExprKind::Str(all))?
        }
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
        return endless(prog);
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
        let case = |t: &&TypeDecl| t.cases.iter().flatten().any(|x| x.name == c.name);
        let mut here = prog.types.iter().filter(|t| t.module == c.module);
        if let Some(t) = here.find(case) {
            return Err(Diag::new(format!("`{}` is already a case of `{}`", c.name, t.name), c.span)
                .help("each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)"));
        }
    }

    // Values: fixed when compiling.
    let (plain, builders) = crate::defaults::cases_and_types(prog);
    let known = Known {
        consts: seen.keys().cloned().collect(),
        plain,
        builders,
        cases: (prog.types.iter())
            .flat_map(|t| {
                t.cases
                    .iter()
                    .flatten()
                    .map(|c| (t.module.clone(), c.name.clone()))
            })
            .collect(),
        imports: &prog.imports,
        aliases: &prog.aliases,
    };
    for c in &prog.consts {
        known.fixed(&c.value, &c.module)?;
    }

    // The hidden functions.
    // (Their types come after the circles, which would never end there.)
    let first = prog.funcs.len();
    for c in &prog.consts {
        prog.funcs.push(Func {
            module: c.module.clone(),
            is_extern: false,
            name: hidden(&c.name),
            name_span: c.span,
            params: Vec::new(),
            ret: c.ty.clone(),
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
    endless(prog)?;
    let mut types: HashMap<(String, String), TypeExpr> = HashMap::new();
    for (i, c) in prog.consts.iter().enumerate() {
        if c.ty.is_none() {
            let ty = infer(&c.value, &c.module, prog, &mut types)?;
            prog.funcs[first + i].ret = Some(ty.clone());
            types.insert((c.module.clone(), c.name.clone()), ty);
        }
    }
    Ok(())
}

/// What a constant's value may be made of.
struct Known<'a> {
    consts: Names,
    plain: Names,
    builders: Names,
    /// The cases of enums among them.
    cases: Names,
    imports: &'a HashMap<String, Vec<String>>,
    aliases: &'a HashMap<String, HashMap<String, String>>,
}

impl Known<'_> {
    /// Checks `e` is known when compiling.
    fn fixed(&self, e: &Expr, module: &str) -> Result<(), Diag> {
        let not_fixed = |what: &str| {
            Diag::new(format!("a constant's value must be known when the program compiles, and {what} isn't"), e.span)
                .help("constants hold numbers, text, true/false, values of your own types, lists and maps of them, and arithmetic on them. For a value computed while the program runs, use a function, or `let` inside one")
        };
        let has = |names: &Names, m: &str, n: &str| names.contains(&(m.into(), n.into()));
        let target = |m: &str| crate::defaults::module_of(m, module, self.imports, self.aliases);
        let args = |args: &[Arg]| args.iter().try_for_each(|a| self.fixed(&a.value, module));
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None => Ok(()),
            ExprKind::Var(n) => {
                if has(&self.consts, module, n) || has(&self.plain, module, n) {
                    Ok(())
                } else {
                    Err(Diag::new(format!("`{n}` isn't a constant"), e.span)
                        .help("a constant can use other constants (`let B = A * 2`), not variables or functions"))
                }
            }
            ExprKind::Field { base, name, .. } => match &base.kind {
                ExprKind::Var(m)
                    if target(m).is_some_and(|t| {
                        has(&self.consts, &t, name) || has(&self.plain, &t, name)
                    }) =>
                {
                    Ok(())
                }
                _ => Err(not_fixed("a field")),
            },
            ExprKind::Unary(_, x) => self.fixed(x, module),
            ExprKind::Binary(_, l, r) => {
                self.fixed(l, module)?;
                self.fixed(r, module)
            }
            ExprKind::List(items) => items.iter().try_for_each(|x| self.fixed(x, module)),
            ExprKind::Map(entries) => entries.iter().try_for_each(|(k, v)| {
                self.fixed(k, module)?;
                self.fixed(v, module)
            }),
            ExprKind::Interp(parts) => parts.iter().try_for_each(|p| match p {
                InterpPart::Expr(x) => self.fixed(x, module),
                _ => Ok(()),
            }),
            // The default of a field left out (defaults.rs).
            ExprKind::Call { name, .. } | ExprKind::Method { name, .. }
                if crate::defaults::is_hidden(name) =>
            {
                Ok(())
            }
            ExprKind::Call { name, args: a, .. } if has(&self.builders, module, name) => args(a),
            ExprKind::Method {
                recv,
                name,
                args: a,
                ..
            } if matches!(&recv.kind, ExprKind::Var(m)
                if target(m).is_some_and(|t| has(&self.builders, &t, name))) =>
            {
                args(a)
            }
            // A type that isn't here. A function starts with a small letter.
            ExprKind::Call { name, .. } if name.starts_with(char::is_uppercase) => {
                let d = Diag::new(format!("type `{name}` is not defined"), e.span);
                let mut imported = self.imports.get(module).into_iter().flatten();
                let here = self.builders.iter().filter(|(m, _)| m == module);
                Err(match imported.find(|m| has(&self.builders, m, name)) {
                    Some(m) => d.help(crate::check::in_import(name, m, has(&self.cases, m, name))),
                    None => match crate::check::did_you_mean(name, here.map(|(_, n)| n.as_str())) {
                        Some(close) => d.help(format!("did you mean `{close}`?")),
                        None => d.help(format!(
                            "declare it, `type {name} {{ ... }}`, or import the file that has it"
                        )),
                    },
                })
            }
            ExprKind::Call { name, .. } | ExprKind::Method { name, .. } => {
                Err(not_fixed(&format!("calling `{name}`")))
            }
            _ => Err(not_fixed("this")),
        }
    }
}

/// Constants and fields' defaults that lead back to themselves: making one
/// would never end.
fn endless(prog: &Program) -> Result<(), Diag> {
    let mut hidden_ones: HashMap<Name, &Func> = HashMap::new();
    for f in &prog.funcs {
        if is_hidden(&f.name) || crate::defaults::is_hidden(&f.name) {
            hidden_ones.insert((f.module.clone(), f.name.clone()), f);
        }
    }
    // What each one uses, in the order it's written.
    let mut uses: HashMap<&Name, Vec<Name>> = HashMap::new();
    for (key, f) in &hidden_ones {
        let mut found = Vec::new();
        let target =
            |m: &str| crate::defaults::module_of(m, &f.module, &prog.imports, &prog.aliases);
        let mut body = f.body.clone();
        each_expr_in_mut(&mut body, &mut |e| {
            let other = |x: &Expr| match &x.kind {
                ExprKind::Var(m) => target(m),
                _ => None,
            };
            let (module, name) = match &e.kind {
                ExprKind::Var(n) => (Some(f.module.clone()), hidden(n)),
                ExprKind::Field { base, name, .. } => (other(base), hidden(name)),
                ExprKind::Call { name, .. } => (Some(f.module.clone()), name.clone()),
                ExprKind::Method { recv, name, .. } => (other(recv), name.clone()),
                _ => return,
            };
            found.extend(module.map(|m| (m, name)));
        });
        found.retain(|k| hidden_ones.contains_key(k));
        uses.insert(key, found);
    }
    for f in &prog.funcs {
        let start = (f.module.clone(), f.name.clone());
        if !hidden_ones.contains_key(&start) {
            continue;
        }
        let mut path = vec![shown(&start.1)];
        if circle(&start, &start, &uses, &mut path, &mut HashSet::new()) {
            let chain = path.join(" uses ");
            return Err(if is_hidden(&f.name) {
                Diag::new(
                    format!("constant `{}` is defined through itself", path[0]),
                    f.name_span,
                )
                .help(format!("{chain}: give one of them a value of its own"))
            } else {
                Diag::new(
                    format!("the default of `{}` needs itself, without end", path[0]),
                    f.name_span,
                )
                .help(format!(
                    "{chain}: give one of them another default, like `none` or `[]`"
                ))
            });
        }
    }
    Ok(())
}

type Name = (String, String);

/// `MAX$0let` is `MAX`, and `Order$city$0default` is `Order.city`.
fn shown(hidden: &str) -> String {
    let name = hidden
        .trim_end_matches("$0let")
        .trim_end_matches("$0default");
    name.replace('$', ".")
}

/// Follows what `at` uses; true, with the way in `path`, when it leads back
/// to `start`.
fn circle(
    start: &Name,
    at: &Name,
    uses: &HashMap<&Name, Vec<Name>>,
    path: &mut Vec<String>,
    done: &mut HashSet<Name>,
) -> bool {
    for next in uses.get(at).into_iter().flatten() {
        path.push(shown(&next.1));
        if next == start || (done.insert(next.clone()) && circle(start, next, uses, path, done)) {
            return true;
        }
        path.pop();
    }
    false
}

/// The type `t`, written in the file `from`, as the file `to` has to write
/// it: `Order` of shop.bx is another file's `shop.Order`.
fn elsewhere(t: &TypeExpr, from: &str, to: &str, prog: &Program) -> TypeExpr {
    let inner = |t: &TypeExpr| Box::new(elsewhere(t, from, to, prog));
    // The type named `n`, if it's one of the program's own.
    let own = |n: &str| {
        let (module, name) = match n.rsplit_once('.') {
            Some((m, name)) => (
                crate::defaults::module_of(m, from, &prog.imports, &prog.aliases)?,
                name,
            ),
            None => (from.to_string(), n),
        };
        let mut types = prog.types.iter();
        types
            .any(|t| t.module == module && t.name == name)
            .then(|| format!("{ABSOLUTE}{}", qualify(&module, name)))
    };
    match t {
        _ if from == to => t.clone(),
        TypeExpr::List(x, at) => TypeExpr::List(inner(x), *at),
        TypeExpr::Opt(x, at) => TypeExpr::Opt(inner(x), *at),
        TypeExpr::Map(k, v, at) => TypeExpr::Map(inner(k), inner(v), *at),
        TypeExpr::Named(n, at) => TypeExpr::Named(own(n).unwrap_or(n.clone()), *at),
        TypeExpr::App(n, given, at) => TypeExpr::App(
            own(n).unwrap_or(n.clone()),
            given.iter().map(|t| *inner(t)).collect(),
            *at,
        ),
        _ => t.clone(),
    }
}

/// `100 * 0.15` is a Float, as in a function: whole numbers written beside a
/// Float or a Decimal are one too. Anything else is the checker's to report.
fn wider(t: TypeExpr, beside: Option<TypeExpr>) -> TypeExpr {
    let is = |t: &TypeExpr, names: &[&str]| matches!(t, TypeExpr::Named(n, _) if names.contains(&n.as_str()));
    match beside {
        Some(b) if is(&t, &["Int"]) && is(&b, &["Float", "Decimal"]) => b,
        _ => t,
    }
}

/// The type of a constant written without one, from its value.
fn infer(
    e: &Expr,
    module: &str,
    prog: &Program,
    known: &mut HashMap<Name, TypeExpr>,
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
        } else if what.contains("none") {
            "write its type: `let LIMIT: Int? = none`"
        } else if what == "this value" {
            "write its type: `let FIRST: Page[Int] = Page([1, 2])`"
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
        ExprKind::Var(_)
        | ExprKind::Field { .. }
        | ExprKind::Call { .. }
        | ExprKind::Method { .. } => {
            let key = match &e.kind {
                ExprKind::Var(n) | ExprKind::Call { name: n, .. } => {
                    (module.to_string(), n.clone())
                }
                ExprKind::Field { base: m, name, .. } | ExprKind::Method { recv: m, name, .. } => {
                    let target = match &m.kind {
                        ExprKind::Var(m) => {
                            crate::defaults::module_of(m, module, &prog.imports, &prog.aliases)
                        }
                        _ => None,
                    };
                    match target {
                        Some(t) => (t, name.clone()),
                        None => return Err(write_it("this")),
                    }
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
            let t = match c {
                Some(c) => match &c.ty {
                    // (As this file writes it: another one may differ.)
                    Some(t) => return Ok(elsewhere(t, &c.module, module, prog)),
                    None => infer(&c.value, &c.module, prog, known)?,
                },
                // `Order(5)`, `Paid`: the type itself, or the enum of the case.
                None => {
                    let of = prog.types.iter().find(|t| {
                        let cases = t.cases.iter().flatten();
                        t.module == key.0
                            && match &t.cases {
                                Some(_) => cases.into_iter().any(|c| c.name == key.1),
                                None => t.name == key.1,
                            }
                    });
                    match of {
                        Some(t) if t.generics.is_empty() => {
                            named(&format!("{ABSOLUTE}{}", qualify(&t.module, &t.name)))
                        }
                        _ => return Err(write_it("this value")),
                    }
                }
            };
            known.insert(key, t.clone());
            t
        }
        ExprKind::Unary(UnOp::Not, _) => named("Bool"),
        ExprKind::Unary(_, x) => infer(x, module, prog, known)?,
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
                let lt = infer(l, module, prog, known)?;
                wider(lt, infer(r, module, prog, known).ok())
            }
        }
        ExprKind::List(items) => match items.first() {
            Some(x) => {
                let mut item = infer(x, module, prog, known)?;
                for x in &items[1..] {
                    item = wider(item, infer(x, module, prog, known).ok());
                }
                TypeExpr::List(Box::new(item), e.span)
            }
            None => return Err(write_it("an empty list")),
        },
        ExprKind::Map(entries) => match entries.first() {
            Some((k, v)) => TypeExpr::Map(
                Box::new(infer(k, module, prog, known)?),
                Box::new(infer(v, module, prog, known)?),
                e.span,
            ),
            None => return Err(write_it("an empty map")),
        },
        ExprKind::None => return Err(write_it("`none`")),
        _ => return Err(write_it("this")),
    })
}

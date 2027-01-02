//! Default values of fields: `city: String = "Montreal"`.
//!
//! A type built by name can leave out the fields that have a default:
//! `Order(total: 1200)` gives `city` its default. Built in order (without
//! names), the fields at the end can be left out when all of them have a
//! default: `Response(200, "saved")`. The first in order and others by name
//! works too: `Order(5, city: "Laval")`. So a type can get a new field, with a
//! default and at the end, without breaking the code that builds it.
//!
//! A default is a fixed value, the same every time: literals, constants,
//! `none`, lists and maps of them, enum cases and types built from them,
//! arithmetic, and methods on such values (`"".to_bytes()`). Never a call
//! of a function, so building a value runs no hidden code.
//!
//! How it works: each default becomes a hidden function of the type's
//! module, `Order$city$0default()`, checked there like any function (so
//! its names mean what they mean next to the type, and its type must be
//! the field's). Then every construction by name that leaves a defaulted
//! field out gets `city: Order$city$0default()` added (without the name when
//! it's in order), written the way the
//! construction names the type: `shop.Order(...)` calls
//! `shop.Order$city$0default()`. `$` can't appear in a BinX name, so the
//! function never clashes with one. It is `@inline`: a default costs what
//! its value costs.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diag, Span};

/// The hidden function holding a field's default. (The 0: as in consts.rs, no method's
/// name begins with one.)
pub fn hidden(ty: &str, field: &str) -> String {
    format!("{ty}${field}$0default")
}

/// Is `name` (a function's name) a default's hidden function?
pub fn is_hidden(name: &str) -> bool {
    name.ends_with("$0default")
}

/// Adds the hidden functions, and the left-out fields to constructions.
pub fn lower(prog: &mut Program, next_id: &mut usize) -> Result<(), Diag> {
    // (module, type) -> its fields in order, with whether each has a default.
    let mut types: HashMap<(String, String), Vec<(String, bool)>> = HashMap::new();
    for t in &prog.types {
        for c in t.cases.iter().flatten() {
            let fields = c.fields.iter().map(|f| (f.name.clone(), false));
            types.insert((t.module.clone(), c.name.clone()), fields.collect());
        }
        if t.cases.is_some() {
            continue;
        }
        let fields: Vec<(String, bool)> = t
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.default.is_some()))
            .collect();
        types.insert((t.module.clone(), t.name.clone()), fields);
    }

    // What a default may name: the module's constants, types and enum cases.
    let (mut fixed_names, builders) = cases_and_types(prog);
    for c in &prog.consts {
        fixed_names.insert((c.module.clone(), c.name.clone()));
    }
    let scope = Scope {
        fixed: &fixed_names,
        builders: &builders,
        imports: &prog.imports,
        aliases: &prog.aliases,
    };

    // The hidden functions.
    let mut funcs = Vec::new();
    for t in &prog.types {
        for f in &t.fields {
            let Some(value) = &f.default else { continue };
            scope.check(value, &t.module)?;
            // A mark's values are read when the program compiles (marks.rs):
            // this line hardly ever runs, so `--coverage` doesn't count it
            // (it counts what has a place in the file).
            let mut span = value.span;
            if t.is_mark {
                span.end = span.start;
            }
            funcs.push(Func {
                module: t.module.clone(),
                is_extern: false,
                name: hidden(&t.name, &f.name),
                name_span: f.span,
                params: Vec::new(),
                ret: Some(f.ty.clone()),
                body: vec![Stmt {
                    kind: StmtKind::Expr(value.clone()),
                    span,
                }],
                attrs: vec![Attr {
                    name: "inline".into(),
                    args: Vec::new(),
                    span: f.span,
                }],
                method: None,
                private: false,
                generics: Vec::new(),
            });
        }
    }

    // Added first: a default can build a type with defaults of its own.
    prog.funcs.extend(funcs);

    // The left-out fields, added to each construction by name.
    let imports = prog.imports.clone();
    let aliases = prog.aliases.clone();
    let mut consts: Vec<(String, Block)> = Vec::new();
    for c in &prog.consts {
        let kind = StmtKind::Expr(c.value.clone());
        let span = c.value.span;
        consts.push((c.module.clone(), vec![Stmt { kind, span }]));
    }
    let bodies = prog.funcs.iter_mut().map(|f| (&f.module, &mut f.body));
    for (module, body) in bodies.chain(consts.iter_mut().map(|(m, b)| (&*m, b))) {
        each_expr_in_mut(body, &mut |e: &mut Expr| {
            let span = e.span;
            match &mut e.kind {
                ExprKind::Call { name, args, .. } => {
                    if let Some(fields) = types.get(&(module.clone(), name.clone())) {
                        let ty = name.clone();
                        fill(args, fields, &ty, span, next_id, |id, name| Expr {
                            id,
                            kind: ExprKind::Call {
                                name,
                                name_span: span,
                                args: Vec::new(),
                            },
                            span,
                        });
                    }
                }
                ExprKind::Method {
                    recv, name, args, ..
                } => {
                    let ExprKind::Var(written) = &recv.kind else {
                        return;
                    };
                    let Some(target) = module_of(written, module, &imports, &aliases) else {
                        return;
                    };
                    if let Some(fields) = types.get(&(target, name.clone())) {
                        let ty = name.clone();
                        let recv = (**recv).clone();
                        fill(args, fields, &ty, span, next_id, |id, name| Expr {
                            id,
                            kind: ExprKind::Method {
                                // The module's name, as a new expression.
                                recv: Box::new(Expr {
                                    id: id + 1,
                                    kind: recv.kind.clone(),
                                    span: recv.span,
                                }),
                                name,
                                name_span: span,
                                args: Vec::new(),
                            },
                            span,
                        });
                    }
                }
                _ => {}
            }
        });
    }
    for (c, (_, mut body)) in prog.consts.iter_mut().zip(consts) {
        if let Some(StmtKind::Expr(value)) = body.pop().map(|s| s.kind) {
            c.value = value;
        }
    }
    Ok(())
}

/// What a fixed value is made of besides literals, as (module, name): the
/// enum cases without fields, and what builds a value (types, other cases).
pub fn cases_and_types(prog: &Program) -> (Names, Names) {
    let (mut plain, mut builders) = (Names::new(), Names::new());
    for t in &prog.types {
        let Some(cases) = &t.cases else {
            builders.insert((t.module.clone(), t.name.clone()));
            continue;
        };
        for c in cases {
            let names = if c.fields.is_empty() {
                &mut plain
            } else {
                &mut builders
            };
            names.insert((t.module.clone(), c.name.clone()));
        }
    }
    (plain, builders)
}

pub type Names = HashSet<(String, String)>;

/// Adds the default of each defaulted field `args` leaves out: any of them
/// when the construction is by name (or has no values at all), those at the
/// end when it's in order.
fn fill(
    args: &mut Vec<Arg>,
    fields: &[(String, bool)],
    ty: &str,
    span: Span,
    next_id: &mut usize,
    make: impl Fn(usize, String) -> Expr,
) {
    // Some in order, then others by name, `Order(5, city: "Laval")`, as PHP
    // has it: the first ones get their names here.
    if let Some(k) = args.iter().position(|a| a.name.is_some()) {
        if k <= fields.len() && args[k..].iter().all(|a| a.name.is_some()) {
            for (a, (field, _)) in args[..k].iter_mut().zip(fields) {
                a.name = Some((field.clone(), a.value.span));
            }
        }
    }
    if !fields.iter().any(|(_, d)| *d) {
        return;
    }
    if args.iter().any(|a| a.name.is_none()) {
        // In order: only if every field left out has a default. (Names and
        // no names mixed, or too many values: the checker says so.)
        let given = args.len();
        if args.iter().any(|a| a.name.is_some())
            || given >= fields.len()
            || !fields[given..].iter().all(|(_, d)| *d)
        {
            return;
        }
        for (field, _) in &fields[given..] {
            let value = make(*next_id, hidden(ty, field));
            *next_id += 2;
            args.push(Arg { name: None, value });
        }
        return;
    }
    for (field, has_default) in fields {
        if !has_default
            || args
                .iter()
                .any(|a| a.name.as_ref().is_some_and(|(n, _)| n == field))
        {
            continue;
        }
        // Two ids: the call's, and its module name's when it has one.
        let value = make(*next_id, hidden(ty, field));
        *next_id += 2;
        args.push(Arg {
            name: Some((field.clone(), span)),
            value,
        });
    }
}

/// The module `written` names inside `module`, if it's one of its imports.
pub fn module_of(
    written: &str,
    module: &str,
    imports: &HashMap<String, Vec<String>>,
    aliases: &HashMap<String, HashMap<String, String>>,
) -> Option<String> {
    imports
        .get(module)
        .filter(|l| l.iter().any(|m| m == written))?;
    Some(
        aliases
            .get(module)
            .and_then(|a| a.get(written))
            .cloned()
            .unwrap_or_else(|| written.to_string()),
    )
}

struct Scope<'a> {
    fixed: &'a HashSet<(String, String)>,
    builders: &'a HashSet<(String, String)>,
    imports: &'a HashMap<String, Vec<String>>,
    aliases: &'a HashMap<String, HashMap<String, String>>,
}

impl Scope<'_> {
    /// Checks a default is a fixed value, written in `module`.
    fn check(&self, e: &Expr, module: &str) -> Result<(), Diag> {
        let not_fixed = |what: String| {
            Diag::new(format!("a field's default must be a fixed value, and {what} isn't"), e.span)
                .help("a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type")
        };
        let all = |es: &mut dyn Iterator<Item = &Expr>| -> Result<(), Diag> {
            for x in es {
                self.check(x, module)?;
            }
            Ok(())
        };
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None => Ok(()),
            ExprKind::Var(n) => {
                if self.fixed.contains(&(module.to_string(), n.clone())) {
                    Ok(())
                } else if n.starts_with(char::is_uppercase) {
                    // A case or a constant, and there's none of that name.
                    let here = self.fixed.iter().filter(|(m, _)| m == module);
                    let close = crate::check::did_you_mean(n, here.map(|(_, x)| x.as_str()));
                    let d = Diag::new(format!("there's no constant or case `{n}` here"), e.span);
                    Err(match close {
                        Some(c) => d.help(format!("did you mean `{c}`?")),
                        None => d.help("a field's default is a literal, a constant, an enum's case, or a type built from them"),
                    })
                } else {
                    Err(not_fixed(format!("`{n}`")))
                }
            }
            ExprKind::Field { base, name, .. } => {
                if let ExprKind::Var(m) = &base.kind {
                    if let Some(t) = module_of(m, module, self.imports, self.aliases) {
                        if self.fixed.contains(&(t, name.clone())) {
                            return Ok(());
                        }
                        return Err(not_fixed(format!("`{m}.{name}`")));
                    }
                }
                // A field of a fixed value: `ORIGIN.x`.
                self.check(base, module)
            }
            ExprKind::Unary(_, x) => self.check(x, module),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                self.check(l, module)?;
                self.check(r, module)
            }
            ExprKind::List(items) => all(&mut items.iter()),
            ExprKind::Map(entries) => entries.iter().try_for_each(|(k, v)| {
                self.check(k, module)?;
                self.check(v, module)
            }),
            ExprKind::Interp(parts) => parts.iter().try_for_each(|p| match p {
                InterpPart::Expr(x) => self.check(x, module),
                _ => Ok(()),
            }),
            ExprKind::Call { name, args, .. } => {
                if self.builders.contains(&(module.to_string(), name.clone())) {
                    all(&mut args.iter().map(|a| &a.value))
                } else {
                    Err(not_fixed(format!("calling `{name}`")))
                }
            }
            ExprKind::Method {
                recv, name, args, ..
            } => {
                if let ExprKind::Var(m) = &recv.kind {
                    if let Some(t) = module_of(m, module, self.imports, self.aliases) {
                        if self.builders.contains(&(t, name.clone())) {
                            return all(&mut args.iter().map(|a| &a.value));
                        }
                        return Err(not_fixed(format!("calling `{m}.{name}`")));
                    }
                }
                // A method on a fixed value: `"".to_bytes()`.
                self.check(recv, module)?;
                all(&mut args.iter().map(|a| &a.value))
            }
            ExprKind::Index { base, index } => {
                self.check(base, module)?;
                self.check(index, module)
            }
            _ => Err(not_fixed("this".into())),
        }
    }
}

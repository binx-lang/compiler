//! `env.settings(Config)`: a type filled from environment variables.
//!
//! ```text
//! type Config {
//!   database_url: String     // DATABASE_URL, required
//!   port: Int?               // PORT, may be missing
//!   debug: Bool?
//! }
//!
//! let config = env.settings(Config)?            // or env.settings(Config, "APP_")
//! ```
//!
//! Before checking, each call becomes a call to a hidden function written
//! for that type, in BinX, then checked like any code:
//!
//! ```text
//! fn settings$Config(prefix: String) -> Config! {
//!   let text = env.settings_json(prefix, ["database_url", "DATABASE_URL", "String", ...])?
//!   let value: Config? = json.decode(text)
//!   match value { some(v) -> v  none -> error(...) }
//! }
//! ```
//!
//! `env.settings_json` (std/env.bx) reads every variable, converts it, and
//! fails with all the missing or unreadable ones listed at once, so a
//! program stops at start, never later when it first reads a setting.

use std::collections::HashMap;

use crate::ast::{Arg, Expr, ExprKind, Program, TypeExpr};
use crate::diag::{Diag, Span};
use crate::enums::must_be;

/// The name the hidden functions use for `json` (`$` can't be written in
/// BinX, so it can't meet a name of the program).
const JSON: &str = "json$settings";

pub fn lower(prog: &mut Program, next_id: &mut usize) -> Result<(), Diag> {
    // Every `env.settings(T)` call: (function index, the call's id).
    let mut calls: Vec<(String, Expr)> = Vec::new();
    for f in &prog.funcs {
        let env = writes_env(prog, &f.module);
        if env.is_empty() {
            continue;
        }
        crate::ast::each_expr(&f.body, &mut |e| {
            if let ExprKind::Method { recv, name, .. } = &e.kind {
                if name == "settings" && matches!(&recv.kind, ExprKind::Var(v) if env.contains(v)) {
                    calls.push((f.module.clone(), e.clone()));
                }
            }
        });
    }
    if calls.is_empty() {
        return Ok(());
    }

    // One hidden function per (module, type).
    let mut made: HashMap<(String, String), String> = HashMap::new();
    let mut new_funcs = Vec::new();
    let mut replace: HashMap<usize, (String, Vec<Arg>)> = HashMap::new();
    for (module, call) in &calls {
        let ExprKind::Method {
            recv,
            args,
            name_span,
            ..
        } = &call.kind
        else {
            unreachable!()
        };
        let ExprKind::Var(env_name) = &recv.kind else {
            unreachable!()
        };
        let (written, ty_module, ty_name) = settings_type(prog, module, args, *name_span)?;
        let key = (module.clone(), written.clone());
        let fname = match made.get(&key) {
            Some(n) => n.clone(),
            None => {
                let fname = format!("settings${}", written.replace('.', "$"));
                let fields = fields_of(prog, &ty_module, &ty_name, &written, call.span)?;
                let src = source(env_name, &written, &fields);
                let toks = crate::lexer::lex(&src, 0).expect("settings: generated code lexes");
                let (m, n) = crate::parser::parse(toks, *next_id, module, false)
                    .expect("settings: generated code parses");
                *next_id = n;
                for mut f in m.funcs {
                    f.name = fname.clone();
                    f.name_span = call.span;
                    respan(&mut f.body, call.span);
                    new_funcs.push(f);
                }
                made.insert(key, fname.clone());
                fname
            }
        };
        let prefix = args.get(1).cloned().map(|mut a| {
            a.name = None;
            a
        });
        let prefix = prefix.unwrap_or_else(|| {
            let id = *next_id;
            *next_id += 1;
            Arg {
                name: None,
                value: Expr {
                    id,
                    kind: ExprKind::Str(String::new()),
                    span: call.span,
                },
            }
        });
        replace.insert(call.id, (fname, vec![prefix]));
    }

    // The calls become calls to them.
    crate::ast::each_expr_mut(prog, &mut |e| {
        if let Some((fname, args)) = replace.get(&e.id) {
            let span = match &e.kind {
                ExprKind::Method { name_span, .. } => *name_span,
                _ => e.span,
            };
            e.kind = ExprKind::Call {
                name: fname.clone(),
                name_span: span,
                args: args.clone(),
            };
        }
    });
    for (module, _) in &made.keys().cloned().collect::<Vec<_>>() {
        let imports = prog.imports.entry(module.clone()).or_default();
        if !imports.iter().any(|i| i == JSON) {
            imports.push(JSON.to_string());
        }
        prog.aliases
            .entry(module.clone())
            .or_default()
            .insert(JSON.to_string(), "json".to_string());
    }
    prog.funcs.extend(new_funcs);
    Ok(())
}

/// The names `module` calls the standard `env` by.
fn writes_env(prog: &Program, module: &str) -> Vec<String> {
    prog.imports
        .get(module)
        .into_iter()
        .flatten()
        .filter(|w| {
            prog.aliases
                .get(module)
                .and_then(|a| a.get(*w))
                .map_or(w.as_str(), |g| g.as_str())
                == "env"
        })
        .cloned()
        .collect()
}

/// The type `env.settings(T)` names: (as written, its module, its name).
fn settings_type(
    prog: &Program,
    module: &str,
    args: &[Arg],
    span: Span,
) -> Result<(String, String, String), Diag> {
    let usage = || {
        Diag::new("`env.settings` takes the type to fill", span).help(
            "write the type's name: `env.settings(Config)?`, or with a prefix for its variables: `env.settings(Config, \"APP_\")?`",
        )
    };
    if args.is_empty() || args.len() > 2 || args.iter().any(|a| a.name.is_some()) {
        return Err(usage());
    }
    match &args[0].value.kind {
        ExprKind::Var(t) => Ok((t.clone(), module.to_string(), t.clone())),
        ExprKind::Field { base, name, .. } => match &base.kind {
            ExprKind::Var(m) => {
                let target = prog
                    .aliases
                    .get(module)
                    .and_then(|a| a.get(m))
                    .cloned()
                    .unwrap_or_else(|| m.clone());
                Ok((format!("{m}.{name}"), target, name.clone()))
            }
            _ => Err(usage()),
        },
        _ => Err(usage()),
    }
}

/// The fields of the settings type: (name, variable, kind), the kind as
/// `env.settings_json` reads it.
fn fields_of(
    prog: &Program,
    module: &str,
    name: &str,
    written: &str,
    span: Span,
) -> Result<Vec<(String, String, Vec<String>)>, Diag> {
    let Some(t) = prog
        .types
        .iter()
        .find(|t| t.module == module && t.name == name)
    else {
        return Err(Diag::new(format!("`{written}` isn't a type"), span)
            .help("`env.settings` fills a type with fields: `type Config { port: Int }`, then `env.settings(Config)?`"));
    };
    if t.cases.is_some() || t.fields.is_empty() {
        return Err(Diag::new(format!("`{written}` has no fields to fill"), span)
            .help("`env.settings` fills a type with fields, one per variable: `type Config { port: Int }`"));
    }
    let mut out = Vec::new();
    for f in &t.fields {
        let (ty, may) = match &f.ty {
            TypeExpr::Opt(x, _) => (&**x, "?"),
            ty => (ty, ""),
        };
        let may = if f.default.is_some() { "=" } else { may };
        let texts = texts_of(prog, module, ty);
        let kind = match (ty, texts) {
            (TypeExpr::Named(k, _), _) if simple(k) => vec![format!("{k}{may}")],
            // `one of 3`, what to say of another text, then the three.
            (_, Some(texts)) => {
                let mut kind = vec![format!("one of {}{may}", texts.len()), must_be(&texts)];
                kind.extend(texts);
                kind
            }
            _ => {
                let other = &f.ty;
                return Err(Diag::new(
                    format!("`{written}.{}` is a {}, which an environment variable can't hold", f.name, other.written()),
                    span,
                )
                .help("settings are String, Int, Float, Decimal, Bool or an enum whose cases have no fields, or optional (`Int?`) when they may be missing"));
            }
        };
        out.push((f.name.clone(), f.name.to_uppercase(), kind));
    }
    Ok(out)
}

/// The texts of the enum that `ty`, written in `module`, names (enums.rs).
fn texts_of(prog: &Program, module: &str, ty: &TypeExpr) -> Option<Vec<String>> {
    let TypeExpr::Named(name, _) = ty else {
        return None;
    };
    let (home, name) = match name.rsplit_once('.') {
        Some((m, n)) => {
            let global = prog.aliases.get(module).and_then(|a| a.get(m));
            (global.map_or(m, |g| g.as_str()), n)
        }
        None => (module, name.as_str()),
    };
    let its = |t: &&crate::ast::TypeDecl| t.module == home && t.name == name;
    prog.types.iter().find(its)?.texts()
}

fn simple(k: &str) -> bool {
    matches!(k, "String" | "Int" | "Float" | "Decimal" | "Bool")
}

/// The hidden function, as BinX code.
fn source(env: &str, ty: &str, fields: &[(String, String, Vec<String>)]) -> String {
    let list: Vec<String> = fields
        .iter()
        .map(|(n, v, k)| {
            let kind: Vec<String> = k.iter().map(|t| crate::rows::literal(t)).collect();
            format!("\"{n}\", \"{v}\", {}", kind.join(", "))
        })
        .collect();
    format!(
        "fn settings(prefix: String) -> {ty}! {{\n  \
           let text = {env}.settings_json(prefix, [{}])?\n  \
           let value: {ty}? = jsonsettings.decode(text)\n  \
           match value {{\n    \
             some(v) -> v\n    \
             none -> error(\"settings: the variables for `{ty}` couldn't be read\")\n  \
           }}\n\
         }}\n",
        list.join(", ")
    )
}

/// Generated code points at the call that asked for it, for any message,
/// and reaches `json` through its hidden name.
fn respan(b: &mut crate::ast::Block, span: Span) {
    for s in b.iter_mut() {
        s.span = span;
    }
    crate::ast::each_expr_in_mut(b, &mut |e| {
        e.span = span;
        match &mut e.kind {
            ExprKind::Var(v) if v == "jsonsettings" => *v = JSON.to_string(),
            ExprKind::Method { name_span, .. }
            | ExprKind::Call { name_span, .. }
            | ExprKind::Field { name_span, .. } => *name_span = span,
            _ => {}
        }
    });
    crate::ast::each_block_mut(b, true, &mut |blk| {
        for s in blk.iter_mut() {
            s.span = span;
        }
    });
}

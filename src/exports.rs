//! `export parts.message.{Message}`: a file offers a name of one of its
//! project's other files as its own. People write `mail.Message`, whatever
//! file of the package declares it.
//!
//! It's an import (loaded as one: the names work in the file too) that also
//! goes into `Program::exports`. `lower` then rewrites each use from another
//! file, `mail.Message`, to a hidden name of the module that declares it, so
//! nothing after it knows about exports. The hidden name is shown as the file
//! wrote it (`generics::UNSHOWN`), and errors name the type as people reach
//! it (`diag::known_as`).
//!
//! An exported enum brings its cases: `mail.Sent`.

use std::collections::{HashMap, HashSet};

use crate::ast::{
    Block, Expr, ExprKind, ForIter, Import, InterpPart, Mark, Program, StmtKind, TypeExpr,
};
use crate::diag::{Diag, Span};
use crate::generics::UNSHOWN;
use crate::imports::{declared, not_in};
use crate::marks::each_type;

/// `module` offers `name`, which `home` declares (or offers in turn).
#[derive(Clone)]
pub struct Export {
    pub module: String,
    pub name: String,
    pub span: Span,
    /// What the file with the `export` calls `home`.
    pub written: String,
    pub home: String,
}

/// An `export` leads to a file that isn't the project's own.
pub fn not_own(import: &Import, module: &str) -> Diag {
    Diag::new(
        format!("`{module}` isn't a file of this project, so its names can't be exported"),
        import.span,
    )
    .help(format!(
        "`export` offers what your own files declare: use `import {module}` here, and people who need `{module}` import it themselves"
    ))
}

/// `export parts.message`, without saying which names.
pub fn needs_names(import: &Import) -> Diag {
    let path = import.path();
    Diag::new("`export` says which names it offers", import.span).help(format!(
        "list them: `export {path}.{{Message, send}}`; the rest of `{path}` stays inside"
    ))
}

type Name = (String, String);

pub fn lower(prog: &mut Program) -> Result<(), Diag> {
    crate::diag::known_as(Vec::new());
    if prog.exports.is_empty() {
        return Ok(());
    }
    let homes = homes(prog)?;
    crate::diag::known_as(
        homes
            .iter()
            .filter(|((module, _), _)| !module.is_empty())
            .map(|((module, name), home)| {
                let short = module.rsplit('$').next().unwrap_or(module);
                (format!("{home}.{name}"), format!("{short}.{name}"))
            })
            .collect(),
    );

    let mut numbers: Vec<&String> = homes.values().collect();
    numbers.sort();
    numbers.dedup();
    let hidden = |written: &str, home: &String| {
        let n = numbers.binary_search(&home).expect("one of them");
        format!("{UNSHOWN}{n}{UNSHOWN}{written}")
    };
    let mut modules: Vec<String> = prog.imports.keys().cloned().collect();
    modules.sort();
    for module in modules {
        // (what the file writes before the dot, a name) -> the module to
        // write there instead.
        let mut to: HashMap<Name, String> = HashMap::new();
        let mut added: Vec<(String, String)> = Vec::new();
        for written in &prog.imports[&module] {
            let global = prog.aliases.get(&module).and_then(|a| a.get(written));
            let global = global.unwrap_or(written);
            for ((_, name), home) in homes.iter().filter(|((m, _), _)| m == global) {
                let alias = hidden(written, home);
                to.insert((written.clone(), name.clone()), alias.clone());
                added.push((alias, home.clone()));
            }
        }
        if to.is_empty() {
            continue;
        }
        added.sort();
        added.dedup();
        let imports = prog.imports.entry(module.clone()).or_default();
        imports.extend(added.iter().map(|(alias, _)| alias.clone()));
        let aliases = prog.aliases.entry(module.clone()).or_default();
        aliases.extend(added);
        for (name, written, _) in prog.named.get_mut(&module).into_iter().flatten() {
            if let Some(alias) = to.get(&(written.clone(), name.clone())) {
                *written = alias.clone();
            }
        }
        rewrite(prog, &module, &to);
    }
    Ok(())
}

/// Where each exported name is declared, following exports of exports, with
/// the cases of exported enums.
fn homes(prog: &Program) -> Result<HashMap<Name, String>, Diag> {
    let mut direct: HashMap<Name, &Export> = HashMap::new();
    for x in &prog.exports {
        let key = (x.module.clone(), x.name.clone());
        if let Some(other) = direct.insert(key, x) {
            return Err(Diag::new(
                format!(
                    "`{}` is exported from both `{}` and `{}`",
                    x.name, other.written, x.written
                ),
                x.span,
            )
            .help("each name means one thing in a file: export one of the two"));
        }
    }
    let mut homes = HashMap::new();
    for x in &prog.exports {
        let mut at = x;
        let mut seen = HashSet::new();
        // Until a file that declares it.
        while declared(prog, &at.home, &x.name).is_none() {
            let next = direct.get(&(at.home.clone(), x.name.clone()));
            match next.filter(|_| seen.insert(at.home.clone())) {
                Some(next) => at = next,
                None => return Err(not_in(prog, &x.home, &x.written, &x.name, x.span)),
            }
        }
        let home = &at.home;
        let its = |m: &String, n: &String| m == home && *n == x.name;
        let private = prog
            .funcs
            .iter()
            .any(|f| its(&f.module, &f.name) && f.method.is_none() && f.private)
            || prog
                .types
                .iter()
                .any(|t| its(&t.module, &t.name) && t.private);
        if private {
            return Err(Diag::new(
                format!("`{}` is private to the `{}` module", x.name, x.written),
                x.span,
            )
            .help(format!(
                "to offer it, remove `private` in front of `{}` in its file",
                x.name
            )));
        }
        homes.insert((x.module.clone(), x.name.clone()), home.clone());
    }
    for x in &prog.exports {
        let home = homes[&(x.module.clone(), x.name.clone())].clone();
        let of = |t: &&crate::ast::TypeDecl| t.module == home && t.name == x.name;
        let Some(t) = prog.types.iter().find(of) else {
            continue;
        };
        for case in t.cases.iter().flatten().filter(|_| t.interface.is_none()) {
            let mine = prog.types.iter().any(|t| {
                t.module == x.module && t.cases.iter().flatten().any(|c| c.name == case.name)
            });
            let other = homes.insert((x.module.clone(), case.name.clone()), home.clone());
            if mine || other.is_some() || declared(prog, &x.module, &case.name).is_some() {
                return Err(Diag::new(
                    format!(
                        "`{}` has a case `{}`, and this file offers something else with that name",
                        x.name, case.name
                    ),
                    x.span,
                )
                .help("each name means one thing in a file: rename one of the two"));
            }
        }
    }
    Ok(homes)
}

// ================================================================ the uses in one file

/// Every `written.name` of `to` in `module`'s code gets its new module.
fn rewrite(prog: &mut Program, module: &str, to: &HashMap<Name, String>) {
    let mut uses = Uses {
        to,
        locals: Vec::new(),
    };
    for f in prog.funcs.iter_mut().filter(|f| f.module == module) {
        uses.function(f);
    }
    for x in prog.mark_fns.iter_mut().filter(|x| x.module == module) {
        uses.dotted(&mut x.mark);
        x.funcs.iter_mut().for_each(|f| uses.function(f));
    }
    for c in prog.consts.iter_mut().filter(|c| c.module == module) {
        if let Some(t) = &mut c.ty {
            uses.ty(t);
        }
        uses.expr(&mut c.value);
    }
    for x in prog.implements.iter_mut().filter(|x| x.module == module) {
        uses.ty(&mut x.ty);
        uses.ty(&mut x.interface);
    }
    for t in prog.types.iter_mut().filter(|t| t.module == module) {
        uses.marks(&mut t.marks);
        t.implements.iter_mut().for_each(|i| uses.ty(i));
        for needs in t.generics.iter_mut().filter_map(|p| p.needs.as_mut()) {
            uses.ty(needs);
        }
        let of_cases = t.cases.iter_mut().flatten().flat_map(|c| &mut c.fields);
        for field in t.fields.iter_mut().chain(of_cases) {
            uses.marks(&mut field.marks);
            uses.ty(&mut field.ty);
            if let Some(value) = &mut field.default {
                uses.expr(value);
            }
        }
    }
}

struct Uses<'a> {
    to: &'a HashMap<Name, String>,
    /// The variables here: one called `mail` is meant before the module.
    locals: Vec<String>,
}

impl Uses<'_> {
    fn new_home(&self, module: &str, name: &str) -> Option<&String> {
        self.to.get(&(module.to_string(), name.to_string()))
    }

    /// `mail.Message`, in one text.
    fn dotted(&self, written: &mut String) {
        if let Some((module, name)) = written.split_once('.') {
            if let Some(home) = self.new_home(module, name) {
                *written = format!("{home}.{name}");
            }
        }
    }

    fn ty(&self, t: &mut TypeExpr) {
        each_type(t, &|t| {
            if let TypeExpr::Named(n, _) | TypeExpr::App(n, _, _) = t {
                self.dotted(n);
            }
        });
    }

    fn marks(&mut self, marks: &mut [Mark]) {
        for m in marks {
            self.dotted(&mut m.name);
            m.args.iter_mut().for_each(|a| self.expr(&mut a.value));
        }
    }

    fn function(&mut self, f: &mut crate::ast::Func) {
        if let Some(m) = f.method.as_mut().filter(|m| m.extends) {
            self.dotted(&mut m.owner);
        }
        for needs in f.generics.iter_mut().filter_map(|p| p.needs.as_mut()) {
            self.ty(needs);
        }
        for p in &mut f.params {
            self.ty(&mut p.ty);
        }
        if let Some(r) = &mut f.ret {
            self.ty(r);
        }
        self.locals = f.params.iter().map(|p| p.name.clone()).collect();
        self.block(&mut f.body);
        self.locals.clear();
    }

    /// `body`, where these variables are there too.
    fn with(&mut self, names: &[String], body: &mut Block) {
        let before = self.locals.len();
        self.locals.extend_from_slice(names);
        self.block(body);
        self.locals.truncate(before);
    }

    fn block(&mut self, b: &mut Block) {
        let before = self.locals.len();
        for s in b {
            match &mut s.kind {
                StmtKind::Let {
                    name, ty, value, ..
                } => {
                    if let Some(t) = ty {
                        self.ty(t);
                    }
                    self.expr(value);
                    self.locals.push(name.clone());
                }
                StmtKind::Assign { target, value } => {
                    self.expr(target);
                    self.expr(value);
                }
                StmtKind::While { cond, body } => {
                    self.expr(cond);
                    self.block(body);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    match iter {
                        ForIter::List(x) => self.expr(x),
                        ForIter::Range(from, to) => {
                            self.expr(from);
                            self.expr(to);
                        }
                    }
                    self.with(std::slice::from_ref(var), body);
                }
                StmtKind::Spawn(x) | StmtKind::Expr(x) | StmtKind::Return(Some(x)) => self.expr(x),
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        self.locals.truncate(before);
    }

    /// `base.name`, where `base` may be a module.
    fn after_dot(&mut self, base: &mut Expr, name: &str) {
        if let ExprKind::Var(m) = &mut base.kind {
            if !self.locals.contains(m) {
                if let Some(home) = self.new_home(m, name) {
                    *m = home.clone();
                }
            }
            return;
        }
        self.expr(base);
    }

    fn expr(&mut self, e: &mut Expr) {
        match &mut e.kind {
            ExprKind::Method {
                recv, name, args, ..
            } => {
                self.after_dot(recv, name);
                args.iter_mut().for_each(|a| self.expr(&mut a.value));
            }
            ExprKind::Field { base, name, .. } => self.after_dot(base, name),
            ExprKind::Call { args, .. } => {
                args.iter_mut().for_each(|a| self.expr(&mut a.value));
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x);
                    }
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|x| self.expr(x)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.expr(k);
                    self.expr(v);
                }
            }
            ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) => self.expr(x),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                self.expr(l);
                self.expr(r);
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::If { cond, then, els } => {
                self.expr(cond);
                self.block(then);
                if let Some(b) = els {
                    self.block(b);
                }
            }
            ExprKind::Match { scrut, arms } => {
                self.expr(scrut);
                for a in arms {
                    self.with(a.pat.binds(), &mut a.body);
                }
            }
            ExprKind::Catch {
                value, bind, body, ..
            } => {
                self.expr(value);
                let bind: Vec<String> = bind.iter().map(|(n, _)| n.clone()).collect();
                self.with(&bind, body);
            }
            ExprKind::Closure { params, ret, body } => {
                let of_params = params.iter_mut().filter_map(|p| p.ty.as_mut());
                for t in of_params.chain(ret.as_mut()) {
                    self.ty(t);
                }
                let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                self.with(&names, body);
            }
            // Named one by one, so a new kind can't be forgotten here. The
            // last two are written after this ran (closures.rs).
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_)
            | ExprKind::CodeAddr(_)
            | ExprKind::AsFunc(..) => {}
        }
    }
}

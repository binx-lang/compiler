//! Generics: `type Page[T] { items: List[T] }`, `fn first_or[T](items:
//! List[T], fallback: T) -> T`. `T` stands for a type that each use decides.
//!
//! How it works: a generic type or function isn't checked or compiled as it
//! is. It's set aside (`prepare`), and each use asks for a copy with its own
//! types: `Page[Order]`, `first_or[String]`. The checker works out which
//! (from the types written, or from a call's arguments), knows at once what
//! the copy looks like from outside, and goes on. What it asked for is made
//! between two checks (`check`): ordinary BinX, compiled like the rest, so
//! a generic function costs nothing when the program runs.
//!
//! A copy may ask for others: the check is repeated until none does. All
//! the copies one check asks for are made together, so the number of checks
//! is how deep generic code calls generic code, not how much there is.

use std::collections::HashMap;

use crate::ast::*;
use crate::check::{self, qualify, Checked};
use crate::diag::{Diag, Span};
use crate::marks::each_type;

/// The generic types and functions of the program, by qualified name.
#[derive(Default, Clone)]
pub struct Templates {
    pub types: HashMap<String, TypeDecl>,
    pub funcs: HashMap<String, Func>,
    /// A generic type's name -> its methods.
    pub methods: HashMap<String, Vec<Func>>,
}

/// A copy to make: the template's qualified name, and the type each of its
/// parameters stands for.
#[derive(Clone)]
pub struct Wanted {
    pub of: String,
    pub given: Vec<TypeExpr>,
    /// The copy's name, `Page[Order]`.
    pub name: String,
}

/// What a check asks for.
#[derive(Default)]
pub struct Asked {
    pub types: Vec<Wanted>,
    pub funcs: Vec<Wanted>,
    /// Calls of a generic function or type: the expression, and the name of
    /// the copy it calls.
    pub calls: HashMap<usize, String>,
}

/// More copies inside copies than this never end: `f[T]` that calls
/// `f[List[T]]`.
pub const DEEPEST: usize = 24;

/// A dot inside a copy's name (`Page[shop.Order]`): a qualified name is cut
/// at its last `.`, which must stay the one after the module. Shown as `.`.
pub const DOT: char = '\u{2024}';

/// A name that is already qualified, wherever it's written.
pub const ABSOLUTE: char = '\u{1}';

pub fn copy_name(name: &str, given: &[String]) -> String {
    format!("{name}[{}]", given.join(", ")).replace('.', &DOT.to_string())
}

/// Sets the generic declarations aside. Runs before the first check.
pub fn prepare(prog: &mut Program) -> Result<(), Diag> {
    let mut t = Templates::default();
    let (generic, plain) = std::mem::take(&mut prog.types)
        .into_iter()
        .partition(|t| !t.generics.is_empty());
    prog.types = plain;
    let generic: Vec<TypeDecl> = generic;
    for d in generic {
        let key = qualify(&d.module, &d.name);
        let twice = prog
            .types
            .iter()
            .any(|o| o.module == d.module && o.name == d.name);
        if twice || t.types.contains_key(&key) {
            return Err(
                Diag::new(format!("type `{}` is defined twice", d.name), d.name_span)
                    .help("rename one of them"),
            );
        }
        t.methods.insert(key.clone(), Vec::new());
        t.types.insert(key, d);
    }
    for mut f in std::mem::take(&mut prog.funcs) {
        let owner = f.method.as_ref().filter(|m| !m.extends);
        let owner = owner.map(|m| qualify(&f.module, &m.owner));
        if let Some(of) = owner.as_ref().and_then(|o| t.types.get(o)) {
            // `self` in `type Page[T]` is a `Page[T]`.
            for p in f.params.iter_mut().filter(|p| p.name == "self") {
                let own = |p: &TypeParam| TypeExpr::Named(p.name.clone(), p.span);
                let given = of.generics.iter().map(own).collect();
                p.ty = TypeExpr::App(of.name.clone(), given, p.ty.span());
            }
            let all = t.methods.get_mut(&qualify(&of.module, &of.name));
            all.expect("each has a list").push(f);
        } else if f.generics.is_empty() {
            prog.funcs.push(f);
        } else {
            let key = qualify(&f.module, &f.name);
            if t.funcs.contains_key(&key) {
                return Err(Diag::new(
                    format!("function `{}` is defined twice", f.name),
                    f.name_span,
                )
                .help("rename one of them: BinX has no overloading, so each function name is used once per file"));
            }
            t.funcs.insert(key, f);
        }
    }
    prog.templates = std::rc::Rc::new(t);
    Ok(())
}

/// The name of a type standing for a `T` that nothing is known about: what's
/// between two of these isn't shown.
pub const UNSHOWN: char = '\u{2}';

/// Checks generic code as it's written, used or not: in a copy where each
/// `T` is a type of its own, with nothing in it. So a mistake is said once,
/// at its line, in terms of `T`, and not to whoever calls the function.
/// Gives the warnings, and notes the imports it uses.
fn written(prog: &mut Program, next_id: &mut usize) -> Result<Vec<check::Unused>, Diag> {
    let templates = prog.templates.clone();
    if templates.types.is_empty() && templates.funcs.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = prog.clone();
    all.only_generic = true;
    let mut stand_ins = |module: &str, of: &str, params: &[TypeParam]| -> Vec<TypeExpr> {
        let one = |p: &TypeParam| {
            let name = format!("{}{UNSHOWN}{of}{UNSHOWN}", p.name);
            all.types.push(TypeDecl {
                module: module.to_string(),
                name: name.clone(),
                name_span: p.span,
                fields: Vec::new(),
                cases: None,
                sensitive: false,
                private: false,
                is_mark: false,
                marks: Vec::new(),
                generics: Vec::new(),
                of: None,
            });
            TypeExpr::Named(name, p.span)
        };
        params.iter().map(one).collect()
    };
    let mut asked = Asked::default();
    let mut types: Vec<&String> = templates.types.keys().collect();
    let mut funcs: Vec<&String> = templates.funcs.keys().collect();
    types.sort();
    funcs.sort();
    for (keys, wanted, of_types) in [
        (types, &mut asked.types, true),
        (funcs, &mut asked.funcs, false),
    ] {
        for key in keys {
            let (module, name, params) = match of_types {
                true => {
                    let t = &templates.types[key];
                    (&t.module, &t.name, &t.generics)
                }
                false => {
                    let f = &templates.funcs[key];
                    (&f.module, &f.name, &f.generics)
                }
            };
            let given = stand_ins(module, name, params);
            let shown: Vec<String> = given
                .iter()
                .map(|g| qualify(module, &g.written()))
                .collect();
            wanted.push(Wanted {
                of: key.clone(),
                given,
                name: copy_name(name, &shown),
            });
        }
    }
    make(&mut all, &asked, next_id);
    let checked = check::check(&all, *next_id)?;
    prog.used_by_marks.extend(checked.used_imports);
    Ok(checked.unused)
}

/// Checks the program, making the copies its generic code needs.
pub fn check(prog: &mut Program, next_id: &mut usize) -> Result<Checked, Diag> {
    let mut warnings = written(prog, next_id)?;
    loop {
        let mut checked = check::check(prog, *next_id)?;
        let asked = std::mem::take(&mut checked.asked);
        if asked.types.is_empty() && asked.funcs.is_empty() && asked.calls.is_empty() {
            checked.unused.append(&mut warnings);
            return Ok(checked);
        }
        call_copies(prog, &asked.calls);
        make(prog, &asked, next_id);
    }
}

/// Adds the copies asked for to the program.
fn make(prog: &mut Program, asked: &Asked, next_id: &mut usize) {
    let templates = prog.templates.clone();
    {
        for w in &asked.types {
            let t = &templates.types[&w.of];
            let with = Types::new(&t.generics, &w.given);
            let mut d = t.clone();
            d.name = w.name.clone();
            d.generics.clear();
            d.of = Some((w.of.clone(), w.given.clone()));
            let cases = d.cases.iter_mut().flatten().flat_map(|c| &mut c.fields);
            for f in d.fields.iter_mut().chain(cases) {
                with.put(&mut f.ty);
            }
            for m in &templates.methods[&w.of] {
                let mut f = with.function(m, next_id, &mut prog.twins);
                let method = f.method.as_mut().expect("a method");
                method.owner = w.name.clone();
                f.name = format!("{}${}", w.name, method.name);
                prog.funcs.push(f);
            }
            prog.types.push(d);
        }
        for w in &asked.funcs {
            let t = &templates.funcs[&w.of];
            let mut f = Types::new(&t.generics, &w.given).function(t, next_id, &mut prog.twins);
            f.name = w.name.clone();
            f.generics.clear();
            prog.funcs.push(f);
        }
    }
}

/// `first_or(cities, "x")` becomes `first_or[String](cities, "x")`.
fn call_copies(prog: &mut Program, calls: &HashMap<usize, String>) {
    if calls.is_empty() {
        return;
    }
    each_expr_mut(prog, &mut |e| {
        let Some(to) = calls.get(&e.id) else { return };
        match &mut e.kind {
            ExprKind::Call { name, .. } | ExprKind::Method { name, .. } => *name = to.clone(),
            _ => {} // can't happen: only calls are noted
        }
    });
}

/// What each parameter of a template stands for in one copy.
struct Types<'a> {
    names: Vec<(&'a str, &'a TypeExpr)>,
}

impl<'a> Types<'a> {
    fn new(params: &'a [TypeParam], given: &'a [TypeExpr]) -> Self {
        let names = params.iter().map(|p| p.name.as_str()).zip(given).collect();
        Types { names }
    }

    fn put(&self, t: &mut TypeExpr) {
        each_type(t, &|t| {
            let TypeExpr::Named(n, span) = t else { return };
            if let Some((_, given)) = self.names.iter().find(|(p, _)| p == n) {
                *t = at(given, *span);
            }
        });
    }

    /// A copy of `f` with expressions of its own.
    fn function(&self, f: &Func, next_id: &mut usize, twins: &mut HashMap<usize, usize>) -> Func {
        let mut f = f.clone();
        let mut ids: HashMap<usize, usize> = HashMap::new();
        f.params.iter_mut().for_each(|p| self.put(&mut p.ty));
        if let Some(t) = &mut f.ret {
            self.put(t);
        }
        each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let StmtKind::Let { ty: Some(t), .. } = &mut s.kind {
                    self.put(t);
                }
            }
        });
        each_expr_in_mut(&mut f.body, &mut |e| {
            if let ExprKind::Closure { params, ret, .. } = &mut e.kind {
                let given = params.iter_mut().filter_map(|p| p.ty.as_mut());
                given.chain(ret).for_each(|t| self.put(t));
            }
            e.id = *ids.entry(e.id).or_insert_with(|| {
                *next_id += 1;
                *next_id - 1
            });
        });
        for (copy, original) in twins.clone() {
            if let (Some(c), Some(o)) = (ids.get(&copy), ids.get(&original)) {
                twins.insert(*c, *o);
            }
        }
        f
    }
}

/// `t`, said to be written at `span`.
fn at(t: &TypeExpr, span: Span) -> TypeExpr {
    let mut t = t.clone();
    each_type(&mut t, &|t| match t {
        TypeExpr::Named(_, s)
        | TypeExpr::List(_, s)
        | TypeExpr::Map(_, _, s)
        | TypeExpr::Chan(_, s)
        | TypeExpr::Received(_, s)
        | TypeExpr::App(_, _, s)
        | TypeExpr::Opt(_, s)
        | TypeExpr::Res(_, s)
        | TypeExpr::Fn(_, _, s)
        | TypeExpr::Known(_, s) => *s = span,
    });
    t
}

// ================================================================ the checker

impl Templates {
    pub fn has(&self, key: &str) -> bool {
        self.types.contains_key(key) || self.funcs.contains_key(key)
    }
}

/// Whether `ty` names a parameter that nothing has told yet.
pub fn unknown(ty: &TypeExpr, params: &[TypeParam], found: &[Option<check::Type>]) -> bool {
    let any = std::cell::Cell::new(false);
    each_type(&mut ty.clone(), &|t| {
        if let TypeExpr::Named(n, _) = t {
            let of = params.iter().position(|p| p.name == *n);
            if of.is_some_and(|i| found[i].is_none()) {
                any.set(true);
            }
        }
    });
    any.get()
}

/// A qualified name without its module.
pub fn last(key: &str) -> &str {
    key.rsplit('.').next().unwrap_or(key)
}

/// Those of `params` that `ty` names.
pub fn named_in(ty: &TypeExpr, params: &[TypeParam]) -> Vec<TypeParam> {
    let one = |p: &&TypeParam| unknown(ty, std::slice::from_ref(*p), &[None]);
    params.iter().filter(one).cloned().collect()
}

/// A field left out, whose default (defaults.rs) says nothing about a `T`:
/// it takes it from the others.
pub fn is_default(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call { name, .. } | ExprKind::Method { name, .. } if name.ends_with("$default"))
}

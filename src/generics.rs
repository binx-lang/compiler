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

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{self, qualify, Checked};
use crate::defaults::is_hidden;
use crate::diag::{Diag, Span};
use crate::held;
use crate::interfaces::{self, Case, Put};
use crate::marks::each_type;

/// The generic types and functions of the program, by qualified name.
#[derive(Default, Clone)]
pub struct Templates {
    pub types: HashMap<String, TypeDecl>,
    pub funcs: HashMap<String, Func>,
    /// A generic type's name -> its methods, and its fields' defaults
    /// (defaults.rs).
    pub methods: HashMap<String, Vec<Func>>,
    /// A generic enum's case -> the enum, and which of its cases.
    pub cases: HashMap<String, (String, usize)>,
}

/// What a name of generic code is.
#[derive(Clone, Copy)]
pub enum Of<'a> {
    Func(&'a Func),
    Type(&'a TypeDecl),
    Case(&'a TypeDecl, &'a CaseDecl),
    /// `empty` in `Page.empty()`.
    OnType(&'a TypeDecl, &'a Func),
}

impl Templates {
    pub fn is_empty(&self) -> bool {
        self.types.is_empty() && self.funcs.is_empty()
    }
}

impl<'a> Of<'a> {
    pub fn module(self) -> &'a str {
        match self {
            Of::Func(f) => &f.module,
            Of::Type(t) | Of::Case(t, _) | Of::OnType(t, _) => &t.module,
        }
    }

    pub fn params(self) -> &'a [TypeParam] {
        match self {
            Of::Func(f) => &f.generics,
            Of::Type(t) | Of::Case(t, _) | Of::OnType(t, _) => &t.generics,
        }
    }

    /// The values it's given, by name.
    pub fn takes(self) -> Vec<(&'a str, &'a TypeExpr)> {
        let fields = |f: &'a [FieldDecl]| f.iter().map(|f| (f.name.as_str(), &f.ty)).collect();
        match self {
            Of::Func(f) | Of::OnType(_, f) => {
                let params = f.params.iter();
                params.map(|p| (p.name.as_str(), &p.ty)).collect()
            }
            Of::Type(t) => fields(&t.fields),
            Of::Case(_, c) => fields(&c.fields),
        }
    }

    pub fn func(self) -> Option<&'a Func> {
        match self {
            Of::Func(f) | Of::OnType(_, f) => Some(f),
            Of::Type(_) | Of::Case(..) => None,
        }
    }

    /// Whose the types are, as messages say it.
    pub fn name(self) -> String {
        match self {
            Of::Func(f) => f.shown(),
            Of::Type(t) | Of::Case(t, _) | Of::OnType(t, _) => t.name.clone(),
        }
    }

    /// The qualified name of the type.
    pub fn key(self) -> String {
        qualify(self.module(), &self.name())
    }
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
    /// Values that go where an interface is wanted (interfaces.rs).
    pub puts: HashMap<usize, Put>,
    /// `a ?? b` whose `a` can be missing and can have failed, for a `b` that
    /// is neither.
    pub defaults: HashSet<usize>,
    /// An `if` or a `match` that gives a `!`, with a branch that ends with
    /// nothing.
    pub ends: HashSet<usize>,
    /// Calls of a function that isn't in a variable, and its type (held.rs).
    pub held: HashMap<usize, TypeExpr>,
    /// Every type that implements an interface.
    pub cases: Vec<Case>,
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
        for (i, c) in d.cases.iter().flatten().enumerate() {
            t.cases
                .insert(qualify(&d.module, &c.name), (key.clone(), i));
        }
        t.methods.insert(key.clone(), Vec::new());
        t.types.insert(key, d);
    }
    for mut f in std::mem::take(&mut prog.funcs) {
        let owner = match &f.method {
            Some(m) => (!m.extends).then_some(m.owner.as_str()),
            None if is_hidden(&f.name) => f.name.split_once('$').map(|(of, _)| of),
            None => None,
        };
        let owner = owner.map(|o| qualify(&f.module, o));
        if let Some(of) = owner.as_ref().and_then(|o| t.types.get(o)) {
            // `Page[T]` with `fn map[T]`: two different `T`s.
            for p in &f.generics {
                if of.generics.iter().any(|o| o.name == p.name) {
                    return Err(Diag::new(
                        format!("`{}` already stands for a type of `{}`", p.name, of.name),
                        p.span,
                    )
                    .help(format!(
                        "give this one another name, like `U`; or remove it, if it's the `{}` of `{}[{}]`",
                        p.name, of.name, p.name
                    )));
                }
            }
            // `self` in `type Page[T]` is a `Page[T]`.
            // So is what a `var fn` gives back.
            let changed = f.method.as_ref().is_some_and(|m| m.var);
            let me = f.params.iter_mut().filter(|p| p.name == "self");
            for ty in me
                .map(|p| &mut p.ty)
                .chain(f.ret.iter_mut().filter(|_| changed))
            {
                let own = |p: &TypeParam| TypeExpr::Named(p.name.clone(), p.span);
                let given = of.generics.iter().map(own).collect();
                *ty = TypeExpr::App(of.name.clone(), given, ty.span());
            }
            let all = t.methods.get_mut(&qualify(&of.module, &of.name));
            all.expect("each has a list").push(f);
        } else if f.generics.is_empty() {
            prog.funcs.push(f);
        } else {
            let key = qualify(&f.module, &f.name);
            if t.funcs.contains_key(&key) {
                return Err(defined_twice(&f));
            }
            t.funcs.insert(key, f);
        }
    }
    let twice = |f: &&Func| t.funcs.contains_key(&qualify(&f.module, &f.name));
    if let Some(f) = prog.funcs.iter().find(twice) {
        return Err(defined_twice(f));
    }
    prog.templates = std::rc::Rc::new(t);
    Ok(())
}

fn defined_twice(f: &Func) -> Diag {
    Diag::new(
        format!("function `{}` is defined twice", f.name),
        f.name_span,
    )
    .help(
        "rename one of them: BinX has no overloading, so each function name is used once per file",
    )
}

/// What a `T` can be asked to be, besides an interface: `fn sum[T: Number]`.
/// Generic code that asks for one is checked with each of its types.
pub const ABILITIES: &[(&str, &[&str], &str)] = &[
    ("Number", &["Int", "Float", "Decimal"], "calculate with it"),
    (
        "Ordered",
        &["Int", "Float", "Decimal", "String"],
        "compare it with `<`",
    ),
    ("Key", &["Int", "String"], "use it as a Map key"),
];

/// The types that `needs` allows, when it's one of `ABILITIES` and the file
/// has no type of that name.
pub fn ability(
    needs: &Option<TypeExpr>,
    own: impl Fn(&str) -> bool,
) -> Option<(&'static str, &'static [&'static str])> {
    let Some(TypeExpr::Named(n, _)) = needs else {
        return None;
    };
    let found = ABILITIES.iter().find(|(name, ..)| name == n)?;
    (!own(n)).then_some((found.0, found.1))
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
    if templates.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = prog.clone();
    all.only_generic = true;
    let mut asked = Asked::default();
    let mut types: Vec<&String> = templates.types.keys().collect();
    types.sort();
    for key in types {
        let what = Of::Type(&templates.types[key]);
        stand_ins(&mut all, key, what, &mut asked.types);
    }
    make(&mut all, &asked, next_id);
    // Methods with types of their own came with the types above.
    let templates = all.templates.clone();
    let mut asked = Asked::default();
    let mut funcs: Vec<&String> = templates.funcs.keys().collect();
    funcs.sort();
    for key in funcs {
        let what = Of::Func(&templates.funcs[key]);
        stand_ins(&mut all, key, what, &mut asked.funcs);
    }
    make(&mut all, &asked, next_id);
    let checked = check::check(&all, *next_id).map_err(|d| hint(d, prog))?;
    prog.used_by_marks.extend(checked.used_imports);
    Ok(checked.unused)
}

/// Adds the copy of `what` for types that nothing is known about, which are
/// added to the program; or, for a `T: Number`, one for each number.
fn stand_ins(all: &mut Program, key: &str, what: Of, asked: &mut Vec<Wanted>) {
    let module = what.module();
    let same = |m: &str, n: &str, name: &str| m == module && n == name;
    let own = |name: &str| {
        all.types.iter().any(|t| same(&t.module, &t.name, name))
            || all.templates.types.contains_key(&qualify(module, name))
    };
    let allowed = |p: &TypeParam| ability(&p.needs, own).map(|(_, types)| types);
    let allowed: Vec<_> = what.params().iter().map(allowed).collect();
    let rounds = allowed.iter().flatten().map(|a| a.len()).max().unwrap_or(1);
    let name = match what {
        Of::Func(f) => &f.name,
        _ => last(key),
    };
    for round in 0..rounds {
        let mut given = Vec::new();
        let mut shown = Vec::new();
        let mut made = Vec::new();
        for (p, allowed) in what.params().iter().zip(&allowed) {
            if let Some(types) = allowed {
                let one = types[round % types.len()];
                shown.push(one.to_string());
                given.push(TypeExpr::Named(one.into(), p.span));
                continue;
            }
            let name = format!("{}{UNSHOWN}{}{UNSHOWN}", p.name, last(key));
            shown.push(qualify(module, &name));
            given.push(TypeExpr::Named(name.clone(), p.span));
            if round > 0 {
                continue;
            }
            made.push(all.types.len());
            all.types.push(TypeDecl {
                module: module.to_string(),
                name,
                name_span: p.span,
                fields: Vec::new(),
                cases: None,
                sensitive: false,
                private: false,
                is_mark: false,
                marks: Vec::new(),
                generics: Vec::new(),
                of: None,
                // It has what its type must have.
                implements: p.needs.iter().cloned().collect(),
                interface: None,
            });
        }
        // `[T: Visit[T]]`, `[T, S: Store[T]]`: a condition may name them all.
        let with = Types::new(what.params(), &given);
        for i in made {
            all.types[i].implements.iter_mut().for_each(|n| with.put(n));
        }
        asked.push(Wanted {
            of: key.to_string(),
            given,
            name: copy_name(name, &shown),
        });
    }
}

/// A mistake in generic code about a `T` that nothing is asked of: says what
/// to ask.
fn hint(mut d: Diag, prog: &Program) -> Diag {
    let more = std::mem::take(&mut d.more);
    d.more = more.into_iter().map(|m| hint(m, prog)).collect();
    let t = &prog.templates;
    let params = t.types.values().flat_map(|t| &t.generics);
    let methods = t.methods.values().flatten().chain(t.funcs.values());
    let params = params.chain(methods.flat_map(|f| &f.generics));
    let mut free: Vec<&str> = params
        .filter(|p| p.needs.is_none())
        .map(|p| p.name.as_str())
        .collect();
    free.sort();
    free.dedup();
    for p in free {
        let any = |name: &str| {
            let (_, types, what) = ABILITIES.iter().find(|a| a.0 == name).expect("one of them");
            format!(
                "`{p}` can be any type here: to {what}, write `[{p}: {name}]` ({})",
                types.join(", ")
            )
        };
        let has = |text: String| d.msg.contains(&text);
        if has(format!("a Map key can't be {p}")) {
            return d.help(any("Key"));
        }
        if has(format!("cannot be used with {p} and")) || has(format!("and {p}")) {
            let compares = ["`<`", "`<=`", "`>`", "`>=`"];
            let compares = compares.iter().any(|o| d.msg.starts_with(o));
            return d.help(any(if compares { "Ordered" } else { "Number" }));
        }
        if let Some(name) = d.msg.strip_prefix(&format!("{p} has no method `")) {
            let name = name.trim_end_matches('`').to_string();
            let named = |f: &&Func| f.method.as_ref().is_some_and(|m| m.name == name);
            let of = |t: &&TypeDecl| {
                let mine = |f: &&Func| {
                    f.module == t.module && f.method.as_ref().is_some_and(|m| m.owner == t.name)
                };
                t.interface.is_some() && prog.funcs.iter().filter(mine).any(|f| named(&f))
            };
            let help = match prog.types.iter().find(of) {
                Some(i) => format!("`{p}` can be any type here: ask for one that has it, `[{p}: {}]`", i.name),
                None => format!("`{p}` can be any type here: say what it must have, `interface Named {{ fn {name}(self) -> String }}`, then ask for one that does, `[{p}: Named]`"),
            };
            return d.help(help);
        }
        if has(format!("cannot put {p} into")) {
            return d.help(format!("`{p}` can be any type here: `[{p}: Ordered]` has only numbers and text; or ask for an interface with a function that gives the text"));
        }
    }
    d
}

/// Checks the program, making the copies its generic code needs.
pub fn check(prog: &mut Program, next_id: &mut usize) -> Result<Checked, Diag> {
    let mut warnings = match written(prog, next_id) {
        Ok(w) => w,
        Err(mut d) => {
            // The functions that aren't generic, too: every mistake at once.
            if let Err(mut other) = check::check(prog, *next_id) {
                let more = std::mem::take(&mut other.more);
                for o in std::iter::once(other).chain(more) {
                    if o.span != d.span && d.more.iter().all(|m| m.span != o.span) {
                        d.more.push(o);
                    }
                }
            }
            return Err(d);
        }
    };
    loop {
        let mut checked = check::check(prog, *next_id)?;
        let asked = std::mem::take(&mut checked.asked);
        let more = interfaces::fill(prog, &asked.cases, next_id);
        let copies = asked.types.len() + asked.funcs.len() + asked.calls.len();
        if !more
            && copies
                + asked.puts.len()
                + asked.defaults.len()
                + asked.held.len()
                + asked.ends.len()
                == 0
        {
            checked.unused.append(&mut warnings);
            return Ok(checked);
        }
        call_copies(prog, &asked.calls);
        both_missing(prog, &asked.defaults, next_id);
        write_ends(prog, &asked.ends, next_id);
        held::call(prog, &asked.held, next_id);
        interfaces::put(prog, &asked.puts, next_id);
        make(prog, &asked, next_id);
    }
}

/// Adds the copies asked for to the program.
fn make(prog: &mut Program, asked: &Asked, next_id: &mut usize) {
    let templates = prog.templates.clone();
    for w in &asked.types {
        let t = &templates.types[&w.of];
        let with = Types::new(&t.generics, &w.given);
        let mut d = t.clone();
        d.name = w.name.clone();
        d.generics.clear();
        d.of = Some((w.of.clone(), w.given.clone()));
        d.implements.iter_mut().for_each(|i| with.put(i));
        let cases = d.cases.iter_mut().flatten().flat_map(|c| &mut c.fields);
        for f in d.fields.iter_mut().chain(cases) {
            with.put(&mut f.ty);
        }
        for m in &templates.methods[&w.of] {
            let mut f = with.function(m, next_id, &mut prog.twins);
            give_to(&mut f, &w.name);
            if f.generics.is_empty() {
                prog.funcs.push(f);
            } else {
                let own = std::rc::Rc::make_mut(&mut prog.templates);
                own.funcs.insert(qualify(&f.module, &f.name), f);
            }
        }
        prog.types.push(d);
    }
    for w in &asked.funcs {
        let t = &prog.templates.clone().funcs[&w.of];
        let mut f = Types::new(&t.generics, &w.given).function(t, next_id, &mut prog.twins);
        if let Some(m) = &mut f.method {
            m.name = called(t, &w.name).to_string();
        }
        f.name = w.name.clone();
        f.generics.clear();
        prog.funcs.push(f);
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
            ExprKind::Call { name, .. }
            | ExprKind::Method { name, .. }
            | ExprKind::Field { name, .. }
            | ExprKind::Var(name) => *name = to.clone(),
            _ => {} // can't happen: only names are noted
        }
    });
}

/// Gives a last value to the branches that have none, in the `if`s and the
/// `match`es of `all`: `if true {}`, which does nothing and went well.
/// Without it, nothing would say what `err(_) -> {}` gives, beside
/// `ok(_) -> save()`.
fn write_ends(prog: &mut Program, all: &HashSet<usize>, next_id: &mut usize) {
    if all.is_empty() {
        return;
    }
    each_expr_mut(prog, &mut |e| {
        if !all.contains(&e.id) {
            return;
        }
        // No width: not a line that never runs, after a `return`.
        let span = Span::new(e.span.end, e.span.end);
        let branches: Vec<&mut Block> = match &mut e.kind {
            ExprKind::If { then, els, .. } => std::iter::once(then).chain(els).collect(),
            ExprKind::Match { arms, .. } => arms.iter_mut().map(|a| &mut a.body).collect(),
            _ => return,
        };
        for b in branches {
            if check::tail_id(b).is_some() {
                continue;
            }
            let mut node = |kind: ExprKind| {
                *next_id += 1;
                Expr {
                    id: *next_id - 1,
                    kind,
                    span,
                }
            };
            let kind = ExprKind::If {
                cond: Box::new(node(ExprKind::Bool(true))),
                then: Vec::new(),
                els: None,
            };
            b.push(Stmt {
                kind: StmtKind::Expr(node(kind)),
                span,
            });
        }
    });
}

/// `a ?? b` becomes `(a ?? none) ?? b`.
fn both_missing(prog: &mut Program, all: &HashSet<usize>, next_id: &mut usize) {
    if all.is_empty() {
        return;
    }
    each_expr_mut(prog, &mut |e| {
        let ExprKind::Coalesce(l, _) = &mut e.kind else {
            return;
        };
        if !all.contains(&e.id) {
            return;
        }
        let span = l.span;
        let mut node = |kind: ExprKind| {
            *next_id += 1;
            Expr {
                id: *next_id - 1,
                kind,
                span,
            }
        };
        let none = Box::new(node(ExprKind::None));
        let failed = std::mem::replace(&mut l.kind, ExprKind::None);
        let failed = Box::new(Expr {
            id: l.id,
            kind: failed,
            span,
        });
        **l = node(ExprKind::Coalesce(failed, none));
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
        self.types.contains_key(key) || self.funcs.contains_key(key) || self.cases.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<Of<'_>> {
        if let Some(f) = self.funcs.get(key) {
            return Some(Of::Func(f));
        }
        if let Some(t) = self.types.get(key) {
            return Some(Of::Type(t));
        }
        if let Some((of, i)) = self.cases.get(key) {
            let t = &self.types[of];
            return t.cases.as_ref().map(|c| Of::Case(t, &c[*i]));
        }
        // `pages.Page$empty`; a package's module has a `$` too.
        let name = last(key);
        let (owner, name) = name.split_once('$')?;
        let of = &key[..key.len() - name.len() - 1];
        debug_assert!(of.ends_with(owner));
        let named = |f: &&Func| {
            let m = f.method.as_ref();
            m.is_some_and(|m| m.on_type && m.name == name)
        };
        let f = self.methods.get(of)?.iter().find(named)?;
        Some(Of::OnType(&self.types[of], f))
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

/// Is `e` the default of a field left out (defaults.rs)? It says nothing about
/// a `T`: it takes it from the others.
pub fn is_default(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call { name, .. } | ExprKind::Method { name, .. } if is_hidden(name))
}

/// The name of a type's function inside the type: `map` of `Page$map`,
/// `number$default` of `Page$number$default`.
pub fn inner(f: &Func) -> &str {
    match &f.method {
        Some(m) => &m.name,
        None => f.name.split_once('$').map_or(&f.name, |(_, name)| name),
    }
}

/// Makes `f`, a function of a generic type, one of its copy `owner`.
fn give_to(f: &mut Func, owner: &str) {
    f.name = format!("{owner}${}", inner(f));
    if let Some(m) = &mut f.method {
        m.owner = owner.to_string();
    }
}

/// The method `m`, with types of its own, of the copy `owner` of its type: a
/// template itself, by its qualified name.
pub fn method_of(
    m: &Func,
    params: &[TypeParam],
    given: &[TypeExpr],
    owner: &str,
) -> (String, Func) {
    let with = Types::new(params, given);
    let mut f = m.clone();
    f.params.iter_mut().for_each(|p| with.put(&mut p.ty));
    f.ret.iter_mut().for_each(|t| with.put(t));
    give_to(&mut f, owner);
    (qualify(&f.module, &f.name), f)
}

/// What a call writes for the copy `name` of `f`: `map[Int]` for the method
/// `Order$map[Int]`.
pub fn called<'a>(f: &Func, name: &'a str) -> &'a str {
    match &f.method {
        Some(m) => &name[f.name.len() - m.name.len()..],
        None => name,
    }
}

//! Marks: `#[Model(table: "orders")]` above a type, `#[BelongsTo]` above a
//! field, defined by any file or package.
//!
//!   #[Mark]
//!   type Model { table: String = "" }
//!
//!   extend #[Model] {
//!     fn find(id: Int) -> Self! {
//!       db().one("select {Self.columns} from {Self.table} where id = {id}")
//!     }
//!   }
//!
//! A mark is a type whose values are fixed. `extend #[Model]` gives every
//! type with the mark these functions, in which `Self` is the type. A
//! function the type writes itself stays its own.
//!
//! How it works: before anything is checked, each function is copied for
//! each marked type, into the file that wrote it (so its names mean what
//! they mean there), as `extend Order { ... }` would add it, except that it's
//! there wherever the type is. `Self.table`, `Self.columns` and the like
//! become the text they stand for, so the copies are ordinary BinX: checked
//! like the rest, their SQL included, and nothing is left to look up when
//! the program runs. No code of a package runs while compiling.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::generics::ABSOLUTE;

/// What `Self.` offers beside the mark's own values.
const KNOWN: [&str; 4] = ["type_name", "plural", "columns", "fields"];

/// A type with a mark that adds functions, for messages about them.
#[derive(Clone)]
pub struct Marked {
    pub module: String,
    pub name: String,
    /// The mark as the type writes it, and where.
    pub mark: String,
    pub span: Span,
    pub fields: Vec<(String, Span)>,
}

/// A mark's identity: the module that declares it, and its name.
type Id = (String, String);

/// The values of one mark: `table` -> `"orders"`, a String.
type Values = HashMap<String, Value>;

#[derive(Clone)]
struct Value {
    value: Expr,
    /// Its type, as the file that declares the mark writes it.
    ty: TypeExpr,
    module: String,
    /// The texts of its enum: `#[Option(kind: "size")]`.
    texts: Option<Vec<String>>,
}

/// Copies the functions that marks add. Runs after `imports::named`.
pub fn lower(prog: &mut Program, next_id: &mut usize) -> Result<(), Diag> {
    for t in prog.types.iter().filter(|t| t.is_mark) {
        definition(prog, t)?;
    }
    let mut used = HashSet::new();
    let mut fns: HashMap<Id, Vec<usize>> = HashMap::new();
    for (i, x) in prog.mark_fns.iter().enumerate() {
        let id = meant(prog, &x.module, &x.mark, x.span, &mut used)?;
        fns.entry(id).or_default().push(i);
    }

    // Every mark is looked up, also those no function reads.
    let mut made = Vec::new();
    for t in &prog.types {
        if let (Some(m), false) = (t.marks.first(), t.generics.is_empty()) {
            let whole: Vec<&str> = t.generics.iter().map(|p| p.name.as_str()).collect();
            return Err(Diag::new(
                format!(
                    "`#[{}]` can't be on `{}[{}]`, which is many types",
                    m.written,
                    t.name,
                    whole.join(", ")
                ),
                m.span,
            )
            .help("put the mark on a type without `[...]`, and use that one inside this"));
        }
        let mut read = |marks: &[Mark]| -> Result<Vec<(Id, Values)>, Diag> {
            let mut out: Vec<(Id, Values)> = Vec::new();
            for m in marks {
                let id = meant(prog, &t.module, &m.name, m.span, &mut used)?;
                if out.iter().any(|(other, _)| *other == id) {
                    return Err(
                        Diag::new(format!("`#[{}]` is written twice", m.written), m.span)
                            .help("once is enough: remove one"),
                    );
                }
                let values = values(prog, m, declared(prog, &id).expect("it was found"))?;
                out.push((id, values));
            }
            Ok(out)
        };
        let on_type = read(&t.marks)?;
        let mut fields = Vec::new();
        for f in &t.fields {
            fields.push(FieldOf {
                name: f.name.clone(),
                ty: f.ty.clone(),
                column: holds_a_column(prog, &t.module, &f.ty),
                marks: read(&f.marks)?,
            });
        }
        for (m, (id, values)) in t.marks.iter().zip(on_type) {
            let Some(blocks) = fns.get(&id) else { continue };
            made.push((t, m, values, fields.clone(), blocks.clone()));
        }
    }

    // The functions of a mark no type has here (a library checked alone) are
    // never checked: what their file imports may be for them.
    let unused = fns.values().flatten().filter(|i| {
        let given = |made: &(_, _, _, _, Vec<usize>)| made.4.contains(i);
        !made.iter().any(given)
    });
    for &i in unused {
        let module = &prog.mark_fns[i].module;
        for m in prog.imports.get(module).into_iter().flatten() {
            used.insert((module.clone(), m.clone()));
        }
    }

    let mut funcs = Vec::new();
    let mut marked = Vec::new();
    let mut aliases = Vec::new();
    let mut twins = Vec::new();
    let mut left_out = Vec::new();
    let mut holders = Vec::new();
    for (t, m, values, fields, blocks) in made {
        for (field, span) in t.fields.iter().map(|f| (&f.name, f.span)) {
            let clash = blocks.iter().any(|&b| {
                prog.mark_fns[b]
                    .funcs
                    .iter()
                    .any(|f| f.method.as_ref().is_some_and(|m| m.name == *field))
            });
            if clash {
                return Err(Diag::new(
                    format!(
                        "`{}` has a field `{field}`, and `#[{}]` adds a function with that name",
                        t.name, m.written
                    ),
                    span,
                )
                .help("one name can't mean both: rename the field"));
            }
        }
        for &b in &blocks {
            let block = &prog.mark_fns[b];
            // The type, as the block's file reaches it.
            let home = (block.module != t.module).then(|| {
                let to = if t.module.is_empty() {
                    "main"
                } else {
                    &t.module
                };
                format!("mark$${to}")
            });
            if let Some(alias) = &home {
                aliases.push((block.module.clone(), alias.clone(), t.module.clone()));
            }
            for f in &block.funcs {
                let name = &f.method.as_ref().expect("a method").name;
                if writes_itself(prog, t, name) {
                    continue;
                }
                let mut copy = Copy {
                    prog,
                    module: &block.module,
                    of: t,
                    mark: m,
                    home: home.as_deref(),
                    values: &values,
                    fields: &fields,
                    next_id,
                    wrong: None,
                    later: Vec::new(),
                    left_out: &mut left_out,
                    begins: f.name_span.start,
                    twins: &mut twins,
                    holders: &mut holders,
                    cases: HashMap::new(),
                };
                funcs.push(copy.function(f, marked.len())?);
            }
        }
        marked.push(Marked {
            module: t.module.clone(),
            name: t.name.clone(),
            mark: m.written.clone(),
            span: m.span,
            fields: t.fields.iter().map(|f| (f.name.clone(), f.span)).collect(),
        });
    }

    prog.funcs.append(&mut funcs);
    prog.funcs.append(&mut holders);
    prog.marked = marked;
    prog.used_by_marks = used;
    left_out.sort();
    left_out.dedup();
    prog.left_out = left_out;
    prog.twins.extend(twins);
    for (module, name, target) in aliases {
        let imports = prog.imports.entry(module.clone()).or_default();
        if !imports.contains(&name) {
            imports.push(name.clone());
        }
        let aliases = prog.aliases.entry(module).or_default();
        aliases.insert(name, target);
    }
    Ok(())
}

// ================================================================ marks

/// Checks `#[Mark] type Model { ... }`: its values must be fixed ones.
fn definition(prog: &Program, t: &TypeDecl) -> Result<(), Diag> {
    for f in &t.fields {
        let texts = texts_of(prog, &t.module, &f.ty);
        if KNOWN.contains(&f.name.as_str()) {
            return Err(Diag::new(
                format!("a mark's value can't be called `{}`", f.name),
                f.span,
            )
            .help(format!(
                "`Self.{}` is already something of the marked type: pick another name",
                f.name
            )));
        }
        if !simple(&f.ty, texts.is_some()) {
            return Err(Diag::new(
                format!("a mark can't hold a {}", f.ty.written()),
                f.ty.span(),
            )
            .help("its values are fixed when the program compiles: String, Int, Float, Decimal, Bool, an enum whose cases have no fields, a List of them, or optional (`String?`)"));
        }
        if let Some(d) = &f.default {
            fits(d, &f.ty, &f.name, texts.as_deref())?;
        }
    }
    Ok(())
}

fn simple(t: &TypeExpr, is_enum: bool) -> bool {
    match t {
        TypeExpr::Named(n, _) => {
            is_enum || matches!(n.as_str(), "String" | "Int" | "Float" | "Decimal" | "Bool")
        }
        TypeExpr::List(x, _) | TypeExpr::Opt(x, _) => {
            simple(x, is_enum) && !matches!(**x, TypeExpr::Opt(..))
        }
        _ => false,
    }
}

/// The texts of the enum that `ty` is, or that it's a list or an optional of.
fn texts_of(prog: &Program, module: &str, ty: &TypeExpr) -> Option<Vec<String>> {
    match ty {
        TypeExpr::List(x, _) | TypeExpr::Opt(x, _) => texts_of(prog, module, x),
        TypeExpr::Named(n, _) => {
            let id = match n.rsplit_once('.') {
                None => (module.to_string(), n.to_string()),
                Some((m, name)) => {
                    let target = prog.aliases.get(module).and_then(|a| a.get(m));
                    let home = target.cloned().unwrap_or_else(|| m.to_string());
                    (home, name.to_string())
                }
            };
            declared(prog, &id)?.texts()
        }
        _ => None,
    }
}

/// Is `e` a fixed value of type `ty`?
fn fits(e: &Expr, ty: &TypeExpr, field: &str, texts: Option<&[String]>) -> Result<(), Diag> {
    let number = |e: &Expr| match &e.kind {
        ExprKind::Unary(UnOp::Neg, x) => x.kind.clone(),
        k => k.clone(),
    };
    let ok = match ty {
        TypeExpr::Opt(x, _) => {
            return match e.kind {
                ExprKind::None => Ok(()),
                _ => fits(e, x, field, texts),
            }
        }
        TypeExpr::List(x, _) => {
            if let ExprKind::List(items) = &e.kind {
                return items.iter().try_for_each(|i| fits(i, x, field, texts));
            }
            false
        }
        _ if texts.is_some() => {
            let texts = texts.unwrap_or_default();
            match &e.kind {
                ExprKind::Str(s) if !texts.contains(s) => {
                    let name = crate::diag::without_folders(ty.written(), "");
                    return Err(crate::enums::no_such_text(&name, texts, s, e.span));
                }
                ExprKind::Str(_) => true,
                _ => {
                    return Err(Diag::new(
                        format!("`{field}` needs the text of a {} here", ty.written()),
                        e.span,
                    )
                    .help(format!(
                        "write it in quotes: it can be \"{}\"",
                        texts.join("\", \"")
                    )));
                }
            }
        }
        _ => match (ty.written().as_str(), number(e)) {
            ("String", ExprKind::Str(_)) | ("Bool", ExprKind::Bool(_)) => {
                matches!(e.kind, ExprKind::Str(_) | ExprKind::Bool(_))
            }
            ("Int", ExprKind::Int(_)) => true,
            ("Float", ExprKind::Float(_) | ExprKind::Int(_)) => true,
            ("Decimal", ExprKind::Float(_) | ExprKind::Int(_) | ExprKind::BigInt) => true,
            _ => false,
        },
    };
    if ok {
        return Ok(());
    }
    Err(Diag::new(
        format!("`{field}` needs a {} written out here", ty.written()),
        e.span,
    )
    .help("a mark's values are fixed when the program compiles: text without `{...}`, numbers, true or false, `none`, or a list of them"))
}

fn declared<'a>(prog: &'a Program, id: &Id) -> Option<&'a TypeDecl> {
    prog.types
        .iter()
        .find(|t| t.module == id.0 && t.name == id.1)
}

/// The mark that `written` (`Model`, `framework.Model`) means in `module`.
fn meant(
    prog: &Program,
    module: &str,
    written: &str,
    span: Span,
    used: &mut HashSet<(String, String)>,
) -> Result<Id, Diag> {
    let id = match written.rsplit_once('.') {
        None => (module.to_string(), written.to_string()),
        Some((m, name)) => {
            if !prog
                .imports
                .get(module)
                .is_some_and(|l| l.iter().any(|x| x == m))
            {
                return Err(Diag::new(format!("`{m}` isn't imported here"), span)
                    .help(format!("add `import {m}` at the top of the file")));
            }
            // (A mark that `m` exports: the import is written `m`. exports.rs)
            let written = m.rsplit(crate::generics::UNSHOWN).next().unwrap_or(m);
            used.insert((module.to_string(), written.to_string()));
            let target = prog.aliases.get(module).and_then(|a| a.get(m));
            (
                target.cloned().unwrap_or_else(|| m.to_string()),
                name.to_string(),
            )
        }
    };
    let short = written.rsplit('.').next().unwrap_or(written);
    match declared(prog, &id) {
        Some(t) if t.is_mark && t.private && t.module != module => {
            Err(
                Diag::new(format!("`{written}` is private to its file"), span).help(format!(
                    "`private type {short}` is only for the file that declares it"
                )),
            )
        }
        Some(t) if t.is_mark => Ok(id),
        Some(_) => Err(
            Diag::new(format!("`{short}` is a type, but not a mark"), span).help(format!(
                "a type that can be written `#[{short}]` has `#[Mark]` on the line above it"
            )),
        ),
        None => Err(unknown(prog, module, written, span)),
    }
}

fn unknown(prog: &Program, module: &str, written: &str, span: Span) -> Diag {
    let d = Diag::new(format!("BinX has no attribute `#[{written}]`"), span);
    if written.eq_ignore_ascii_case("sensitive") || written == "SensitiveParameter" {
        return d.help("write it `#[Sensitive]`");
    }
    if written.eq_ignore_ascii_case("mark") {
        return d.help("write it `#[Mark]`");
    }
    let marks = || prog.types.iter().filter(|t| t.is_mark && !t.private);
    // One of a file that this one imports, under the name it has there.
    let of = |t: &TypeDecl| {
        prog.imports.get(module)?.iter().find(|m| {
            let target = prog.aliases.get(module).and_then(|a| a.get(*m));
            *target.unwrap_or(m) == t.module
        })
    };
    let short = written.rsplit('.').next().unwrap_or(written);
    for t in marks().filter(|t| t.name == short) {
        if let Some(m) = of(t) {
            return d.help(format!("`{short}` is a mark of `{m}`: write `#[{m}.{short}]`, or list it, `import {m}.{{{short}}}`"));
        }
    }
    let near = marks()
        .filter(|t| t.module == module || of(t).is_some())
        .find(|t| crate::imports::distance(&t.name, short) <= 2);
    match near {
        Some(t) => d.help(format!("did you mean `#[{}]`?", t.name)),
        None => d.help("BinX knows `#[Sensitive]` (hides a value from logs and dumps), on a field or a type, and `#[Tag(name)]` (marks code for `binx tags`). Others are marks that a file or a package declares: a `type` with `#[Mark]` above it"),
    }
}

/// The values of `m`, a use of the mark `t`: those written, and defaults.
fn values(prog: &Program, m: &Mark, t: &TypeDecl) -> Result<Values, Diag> {
    let of = |value: &Expr, field: &FieldDecl| Value {
        value: value.clone(),
        ty: field.ty.clone(),
        module: t.module.clone(),
        texts: texts_of(prog, &t.module, &field.ty),
    };
    let names = || {
        let all: Vec<String> = t.fields.iter().map(|f| format!("`{}`", f.name)).collect();
        match all.is_empty() {
            true => format!("`#[{}]` takes no values", m.written),
            false => format!("`#[{}]` takes {}", m.written, all.join(", ")),
        }
    };
    let mut out = Values::new();
    for (i, a) in m.args.iter().enumerate() {
        let (field, span) = match &a.name {
            Some((n, s)) => (t.fields.iter().find(|f| f.name == *n), *s),
            None if m.args[..i].iter().any(|a| a.name.is_some()) => {
                return Err(Diag::new(
                    "a value without a name comes after one with a name",
                    a.value.span,
                )
                .help(format!("name them all: {}", names())))
            }
            None => (t.fields.get(i), a.value.span),
        };
        let Some(field) = field else {
            let msg = match &a.name {
                Some((n, _)) => format!("`#[{}]` has no `{n}`", m.written),
                None => format!("`#[{}]` has too many values", m.written),
            };
            return Err(Diag::new(msg, span).help(names()));
        };
        let value = of(&a.value, field);
        fits(&a.value, &field.ty, &field.name, value.texts.as_deref())?;
        if out.insert(field.name.clone(), value).is_some() {
            return Err(Diag::new(format!("`{}` is given twice", field.name), span)
                .help("remove one of the two"));
        }
    }
    for f in &t.fields {
        if out.contains_key(&f.name) {
            continue;
        }
        let Some(d) = &f.default else {
            return Err(
                Diag::new(format!("`#[{}]` needs `{}`", m.written, f.name), m.span).help(format!(
                    "write it `#[{}({}: ...)]`: it's a {}",
                    m.written,
                    f.name,
                    f.ty.written()
                )),
            );
        };
        out.insert(f.name.clone(), of(d, f));
    }
    Ok(out)
}

/// A mistake in a function that a mark adds: whose it is.
pub fn said_of(mut d: Diag, m: &Marked) -> Diag {
    let end = |h: &str| if h.ends_with(['.', '?']) { "" } else { "." };
    let help = d.help.take();
    let help = help.map_or(String::new(), |h| format!("{h}{} ", end(&h)));
    d.help(format!(
        "{help}This is what `#[{}]` adds to `{}`",
        m.mark, m.name
    ))
}

// ================================================================ the marked type

#[derive(Clone)]
struct FieldOf {
    name: String,
    ty: TypeExpr,
    column: bool,
    marks: Vec<(Id, Values)>,
}

/// Does the type write the function `name` itself?
fn writes_itself(prog: &Program, t: &TypeDecl, name: &str) -> bool {
    prog.funcs.iter().any(|f| {
        f.module == t.module
            && f.method
                .as_ref()
                .is_some_and(|m| !m.extends && m.owner == t.name && m.name == name)
    })
}

/// Can a database column hold a `ty`? A list, a Map or a type with fields
/// (another model) comes from somewhere else.
fn holds_a_column(prog: &Program, module: &str, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Opt(x, _) => holds_a_column(prog, module, x),
        TypeExpr::Named(n, _) => {
            let (m, name) = match n.rsplit_once('.') {
                None => (module.to_string(), n.as_str()),
                Some((m, name)) => {
                    let target = prog.aliases.get(module).and_then(|a| a.get(m));
                    (target.cloned().unwrap_or_else(|| m.to_string()), name)
                }
            };
            let record = |t: &&TypeDecl| t.module == m && t.name == name && t.cases.is_none();
            m == "time" || !prog.types.iter().any(|t| record(&t))
        }
        _ => false,
    }
}

/// `OrderLine` -> `order_lines`: the table a type's name suggests.
fn plural(name: &str) -> String {
    let mut s = crate::imports::snake(name);
    let vowel = |c: Option<char>| c.is_some_and(|c| "aeiou".contains(c));
    if s.ends_with('y') && !vowel(s.chars().rev().nth(1)) {
        s.pop();
        s + "ies"
    } else if ["s", "x", "z", "ch", "sh"].iter().any(|e| s.ends_with(e)) {
        s + "es"
    } else {
        s + "s"
    }
}

// ================================================================ the copies

struct Copy<'a> {
    prog: &'a Program,
    /// The file with the `extend #[...]`.
    module: &'a str,
    of: &'a TypeDecl,
    mark: &'a Mark,
    /// The type's module as `module` calls it; none when it's the same one.
    home: Option<&'a str>,
    values: &'a Values,
    fields: &'a [FieldOf],
    next_id: &'a mut usize,
    wrong: Option<Diag>,
    /// Wrong unless it's in a branch that this type never takes.
    later: Vec<(usize, Diag)>,
    /// `Program::left_out`, and where this function begins.
    left_out: &'a mut Vec<(String, usize, usize)>,
    begins: usize,
    twins: &'a mut Vec<(usize, usize)>,
    /// Hidden functions with the values that need their type said.
    holders: &'a mut Vec<Func>,
    /// Those that give a case of an enum: its text, and all of the enum's.
    cases: HashMap<String, (String, Vec<String>)>,
}

impl Copy<'_> {
    fn id(&mut self) -> usize {
        *self.next_id += 1;
        *self.next_id - 1
    }

    fn expr(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.id();
        Expr { id, kind, span }
    }

    fn function(&mut self, f: &Func, marked: usize) -> Result<Func, Diag> {
        let mut f = f.clone();
        let owner = match self.home {
            Some(m) => format!("{m}.{}", self.of.name),
            None => self.of.name.clone(),
        };
        let m = f.method.as_mut().expect("a method");
        m.owner = owner.clone();
        m.mark = Some(marked);
        f.name = format!("{}${}", owner.replace('.', "$"), m.name);

        let me = |t: &mut TypeExpr| {
            if let TypeExpr::Named(n, _) = t {
                if n == "Self" {
                    *n = owner.clone();
                }
            }
        };
        for p in &mut f.params {
            each_type(&mut p.ty, &me);
        }
        if let Some(t) = &mut f.ret {
            each_type(t, &me);
        }
        each_expr_in_mut(&mut f.body, &mut |e| {
            if let ExprKind::Closure { params, ret, .. } = &mut e.kind {
                let given = params.iter_mut().filter_map(|p| p.ty.as_mut());
                given.chain(ret).for_each(|t| each_type(t, &me));
            }
        });

        // `for f in Self.fields { ... }`: once for each field.
        each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let StmtKind::Let { ty: Some(t), .. } = &mut s.kind {
                    each_type(t, &me);
                }
            }
            self.unroll(b);
        });
        each_expr_in_mut(&mut f.body, &mut |e| self.known(e));
        while self.fold(&mut f.body) {}

        each_expr_in_mut(&mut f.body, &mut |e| {
            if let Some(d) = self.later.iter().position(|(id, _)| *id == e.id) {
                self.wrong.get_or_insert(self.later.swap_remove(d).1);
            }
        });
        self.renumber(&mut f.body);
        match self.wrong.take() {
            Some(d) => Err(d),
            None => Ok(f),
        }
    }

    /// Gives the expressions of `b` numbers of their own.
    fn renumber(&mut self, b: &mut Block) {
        let mut ids = HashMap::new();
        each_expr_in_mut(b, &mut |e| {
            e.id = *ids.entry(e.id).or_insert_with(|| {
                *self.next_id += 1;
                *self.next_id - 1
            });
        });
        let known = self.prog.twins.iter().map(|(c, o)| (*c, *o));
        let known: Vec<(usize, usize)> = known.chain(self.twins.iter().copied()).collect();
        for (copy, original) in known {
            if let (Some(c), Some(o)) = (ids.get(&copy), ids.get(&original)) {
                self.twins.push((*c, *o));
            }
        }
    }

    // ------------------------------------------------ Self.table, Self.columns

    /// `Self.table` becomes the text it stands for; `Self.find(1)` and
    /// `Self(...)` use the type.
    fn known(&mut self, e: &mut Expr) {
        let span = e.span;
        let at = Span::new(span.start, span.start);
        if let ExprKind::Coalesce(l, other) = &e.kind {
            if let ExprKind::Field { base, name, .. } = &l.kind {
                if is_var(base, "Self") {
                    if let Some(k) = self.or_else(name, other, span) {
                        e.kind = k;
                    }
                }
            }
        }
        match &mut e.kind {
            ExprKind::Field {
                base,
                name,
                name_span,
            } if is_var(base, "Self") => {
                let (name, name_span) = (name.clone(), *name_span);
                if let Some(k) = self.of_type(&name, name_span) {
                    e.kind = k;
                }
            }
            ExprKind::Call {
                name,
                name_span,
                args,
            } if name == "Self" => {
                let (name_span, args) = (*name_span, std::mem::take(args));
                let name = self.of.name.clone();
                e.kind = match self.home {
                    None => ExprKind::Call {
                        name,
                        name_span,
                        args,
                    },
                    Some(m) => ExprKind::Method {
                        recv: Box::new(self.expr(ExprKind::Var(m.to_string()), at)),
                        name,
                        name_span,
                        args,
                    },
                };
            }
            ExprKind::Method { recv, .. } if is_var(recv, "Self") => {
                recv.kind = self.type_name(recv.span);
            }
            ExprKind::Var(n) if n == "Self" => {
                self.wrong.get_or_insert_with(|| {
                    Diag::new("`Self` is a type, not a value", span)
                        .help("inside `extend #[...]`: `Self.columns`, `Self.find(1)`, `Self(...)` to build one, or `self`, the value a method is called on")
                });
            }
            _ => {}
        }
    }

    /// `Order`, or `models.Order` when it's in another file.
    fn type_name(&mut self, span: Span) -> ExprKind {
        let name = self.of.name.clone();
        let at = Span::new(span.start, span.start);
        match self.home {
            None => ExprKind::Var(name),
            Some(m) => ExprKind::Field {
                base: Box::new(self.expr(ExprKind::Var(m.to_string()), at)),
                name,
                name_span: span,
            },
        }
    }

    /// A mark's value where it's read. Text, a Bool and an Int say their
    /// type by themselves. The others (`3` that is an `Int?`, `[]`, `10`
    /// that is a Decimal) are the answer of a hidden function with that type.
    fn typed(&mut self, v: &Value, span: Span) -> ExprKind {
        let Value { value, ty, .. } = v;
        if matches!(ty, TypeExpr::Named(n, _) if matches!(n.as_str(), "String" | "Bool" | "Int")) {
            return value.kind.clone();
        }
        let name = crate::defaults::hidden("mark", &self.id().to_string());
        let mut body = vec![Stmt {
            kind: StmtKind::Expr(value.clone()),
            span: value.span,
        }];
        self.renumber(&mut body);
        // In the mark's own file, where its enums have the names it writes.
        let key = crate::check::qualify(&v.module, &name);
        if let (TypeExpr::Named(..), ExprKind::Str(text), Some(texts)) = (ty, &value.kind, &v.texts)
        {
            self.cases
                .insert(key.clone(), (text.clone(), texts.clone()));
        }
        self.holders.push(Func {
            module: v.module.clone(),
            is_extern: false,
            name: name.clone(),
            name_span: value.span,
            params: Vec::new(),
            ret: Some(ty.clone()),
            body,
            attrs: vec![Attr {
                name: "inline".into(),
                args: Vec::new(),
                span: value.span,
            }],
            method: None,
            private: false,
            generics: Vec::new(),
        });
        ExprKind::Call {
            name: format!("{ABSOLUTE}{key}"),
            name_span: span,
            args: Vec::new(),
        }
    }

    /// `Self.label ?? "x"`: known already.
    fn or_else(&mut self, name: &str, other: &Expr, span: Span) -> Option<ExprKind> {
        let values = self.values;
        let v = values.get(name)?;
        let TypeExpr::Opt(inside, _) = &v.ty else {
            return None;
        };
        let plain = matches!(&**inside, TypeExpr::Named(n, _) if matches!(n.as_str(), "String" | "Bool" | "Int"));
        let value = match v.value.kind {
            // `Self.rate ?? 0.2`: with the mark's type, so that 0.2 is a Decimal too.
            ExprKind::None if v.texts.is_none() && !plain => return None,
            ExprKind::None => other,
            _ => &v.value,
        };
        Some(match (&v.texts, &value.kind) {
            // A case of its enum, whichever of the two it is.
            (Some(texts), ExprKind::Str(s)) if texts.contains(s) => {
                let mut one = v.clone();
                one.value = value.clone();
                one.ty = (**inside).clone();
                self.typed(&one, span)
            }
            _ if !plain && !matches!(v.value.kind, ExprKind::None) => {
                let mut one = v.clone();
                one.ty = (**inside).clone();
                self.typed(&one, span)
            }
            _ => value.kind.clone(),
        })
    }

    /// The text of a mark's enum value: `Self.kind`, once it's looked up.
    fn case_text(&self, e: &Expr) -> Option<&(String, Vec<String>)> {
        match &e.kind {
            ExprKind::Call { name, .. } => self.cases.get(name.strip_prefix(ABSOLUTE)?),
            _ => None,
        }
    }

    /// `Self.kind == "size"`: known already. A text that isn't one of the
    /// enum's stays, for the checker to refuse.
    fn same_case(&self, l: &Expr, r: &Expr) -> Option<bool> {
        match (self.case_text(l), &r.kind, self.case_text(r), &l.kind) {
            (Some((a, all)), ExprKind::Str(b), ..) if all.contains(b) => Some(a == b),
            (.., Some((b, all)), ExprKind::Str(a)) if all.contains(a) => Some(a == b),
            (Some((a, _)), _, Some((b, _)), _) => Some(a == b),
            _ => None,
        }
    }

    fn of_type(&mut self, name: &str, span: Span) -> Option<ExprKind> {
        let values = self.values;
        if let Some(v) = values.get(name) {
            return Some(self.typed(v, span));
        }
        match name {
            "type_name" => return Some(ExprKind::Str(self.of.name.clone())),
            "plural" => return Some(ExprKind::Str(plural(&self.of.name))),
            "columns" => {
                let all = self.fields.iter().filter(|f| f.column);
                let all: Vec<&str> = all.map(|f| f.name.as_str()).collect();
                return Some(ExprKind::Str(all.join(", ")));
            }
            _ => {}
        }
        let mut has: Vec<&str> = self.values.keys().map(|k| k.as_str()).collect();
        has.sort();
        has.extend(KNOWN);
        let d = if name == "fields" {
            Diag::new("`Self.fields` is for a loop", span)
                .help("go through them one by one: `for f in Self.fields { print(f.name) }`")
        } else {
            // A case or a constant of the type is no part of a mark.
            let near = crate::check::did_you_mean(name, has.iter().copied());
            let near = near.map_or(String::new(), |n| format!("did you mean `Self.{n}`? "));
            Diag::new(format!("`Self` has no `{name}`"), span).help(format!(
                "{near}In `extend #[{}]` it has {}, and the type's functions, called like `Self.find(1)`",
                self.mark.written,
                has.iter()
                    .map(|h| format!("`{h}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        };
        self.wrong.get_or_insert(d);
        None
    }

    // ------------------------------------------------ for f in Self.fields

    fn unroll(&mut self, b: &mut Block) {
        let over_fields = |s: &Stmt| {
            matches!(&s.kind, StmtKind::For { iter: ForIter::List(x), .. }
                if matches!(&x.kind, ExprKind::Field { base, name, .. }
                    if name == "fields" && is_var(base, "Self")))
        };
        if !b.iter().any(over_fields) {
            return;
        }
        for s in std::mem::take(b) {
            if !over_fields(&s) {
                b.push(s);
                continue;
            }
            let span = s.span;
            let StmtKind::For { var, body, .. } = s.kind else {
                unreachable!("it's a loop");
            };
            if leaves(&body) {
                self.wrong.get_or_insert(
                    Diag::new("a loop over `Self.fields` can't be left early", span)
                        .help("it's written out once per field when the program compiles: use an `if` inside it instead of `break` or `continue`"),
                );
                return;
            }
            if crate::ast::names_anew(&body, &var) {
                self.wrong.get_or_insert(
                    Diag::new(format!("`{var}` is the field of this loop, and is named again inside it"), span)
                        .help("the loop is written out once per field when the program compiles: give the inner variable another name"),
                );
                return;
            }
            if self.fields.is_empty() {
                note_names(&mut body.clone(), self.begins, self.left_out);
            }
            for i in 0..self.fields.len() {
                // Each round has expressions of its own: a value can be of
                // another type in each.
                let mut body = body.clone();
                self.renumber(&mut body);
                each_expr_in_mut(&mut body, &mut |e| self.of_field(e, &var, i));
                // `if true`: a block, so each round has names of its own.
                let yes = self.expr(ExprKind::Bool(true), span);
                let round = self.expr(
                    ExprKind::If {
                        cond: Box::new(yes),
                        then: body,
                        els: None,
                    },
                    span,
                );
                b.push(Stmt {
                    kind: StmtKind::Expr(round),
                    span,
                });
            }
        }
    }

    /// `f.name`, `f.value`, `f.has(BelongsTo)`, `f.get(BelongsTo).key`.
    fn of_field(&mut self, e: &mut Expr, var: &str, i: usize) {
        let fields = self.fields;
        let field = &fields[i];
        let span = e.span;
        const HAS: &str = "`f.name`, `f.type`, `f.optional`, `f.column` (can a database column hold it?), `f.value` (this field of `self`), `f.has(BelongsTo)` and `f.get(BelongsTo).key`";
        let kind = match &e.kind {
            ExprKind::Field { base, name, .. } if is_var(base, var) => match name.as_str() {
                "name" => ExprKind::Str(field.name.clone()),
                "type" => ExprKind::Str(crate::diag::without_folders(field.ty.written(), "")),
                "optional" => ExprKind::Bool(matches!(field.ty, TypeExpr::Opt(..))),
                "column" => ExprKind::Bool(field.column),
                "value" => ExprKind::Field {
                    base: Box::new(self.expr(ExprKind::Var("self".into()), span)),
                    name: field.name.clone(),
                    name_span: span,
                },
                _ => {
                    self.wrong.get_or_insert(
                        Diag::new(format!("a field has no `{name}`"), span)
                            .help(format!("it has {HAS}")),
                    );
                    return;
                }
            },
            ExprKind::Method {
                recv, name, args, ..
            } if is_var(recv, var) && name == "has" => {
                let Some(id) = self.mark_in(args, span) else {
                    return;
                };
                ExprKind::Bool(field.marks.iter().any(|(m, _)| *m == id))
            }
            // `f.get(BelongsTo).key`
            ExprKind::Field { base, name, .. } => {
                let ExprKind::Method {
                    recv,
                    name: get,
                    args,
                    ..
                } = &base.kind
                else {
                    return;
                };
                if get != "get" || !is_var(recv, var) {
                    return;
                }
                let Some(id) = self.mark_in(args, span) else {
                    return;
                };
                match field.marks.iter().find(|(m, _)| *m == id) {
                    Some((_, values)) => match values.get(name) {
                        Some(v) => self.typed(v, span),
                        None => {
                            self.wrong.get_or_insert(
                                Diag::new(format!("`#[{}]` has no `{name}`", id.1), span)
                                    .help("read one of the values its `type` declares"),
                            );
                            return;
                        }
                    },
                    None => {
                        let d = Diag::new(
                            format!(
                                "the field `{}` of `{}` has no `#[{}]`",
                                field.name, self.of.name, id.1
                            ),
                            span,
                        )
                        .help(format!("ask first: `if {var}.has({}) {{ ... }}`", id.1));
                        let new = self.id();
                        self.later.push((new, d));
                        e.id = new;
                        ExprKind::Str(String::new())
                    }
                }
            }
            ExprKind::Var(n) if n == var => {
                self.wrong.get_or_insert(
                    Diag::new(format!("`{var}` is a field of a type, not a value"), span)
                        .help(format!("read something of it: {HAS}")),
                );
                return;
            }
            _ => return,
        };
        e.kind = kind;
    }

    /// The mark named between parentheses: `f.has(BelongsTo)`.
    fn mark_in(&mut self, args: &[Arg], span: Span) -> Option<Id> {
        let written = match args {
            [a] => match &a.value.kind {
                ExprKind::Var(n) => Some(n.clone()),
                ExprKind::Field { base, name, .. } => match &base.kind {
                    ExprKind::Var(m) => Some(format!("{m}.{name}")),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let found =
            match written {
                Some(w) => meant(
                    self.prog,
                    self.module,
                    &w,
                    args[0].value.span,
                    &mut HashSet::new(),
                ),
                None => Err(Diag::new("this needs the name of a mark", span)
                    .help("like `f.has(BelongsTo)`")),
            };
        match found {
            Ok(id) => Some(id),
            Err(d) => {
                self.wrong.get_or_insert(d);
                None
            }
        }
    }

    // ------------------------------------------------ what's fixed, worked out

    /// Works out what's known already, so the SQL is whole when it's
    /// checked, and a branch this type never takes isn't. True when it
    /// changed something.
    fn fold(&mut self, b: &mut Block) -> bool {
        let mut changed = false;
        each_expr_in_mut(b, &mut |e| {
            let new = match &mut e.kind {
                ExprKind::Interp(parts) => {
                    let before = parts.len();
                    let mut out: Vec<InterpPart> = Vec::new();
                    let mut fixed = false;
                    for p in std::mem::take(parts) {
                        let lit = match p {
                            InterpPart::Lit(s) => s,
                            InterpPart::Expr(x) => match &x.kind {
                                ExprKind::Str(s) if !self.waits(x.id) => {
                                    fixed = true;
                                    s.clone()
                                }
                                _ if self.case_text(&x).is_some() => {
                                    fixed = true;
                                    self.case_text(&x).expect("just looked").0.clone()
                                }
                                _ => {
                                    out.push(InterpPart::Expr(x));
                                    continue;
                                }
                            },
                        };
                        match out.last_mut() {
                            Some(InterpPart::Lit(s)) => s.push_str(&lit),
                            _ => out.push(InterpPart::Lit(lit)),
                        }
                    }
                    changed |= fixed || out.len() != before;
                    match &out[..] {
                        [InterpPart::Lit(s)] => ExprKind::Str(s.clone()),
                        _ => ExprKind::Interp(out),
                    }
                }
                ExprKind::Elvis(l, r) => match &l.kind {
                    ExprKind::Str(s) if s.is_empty() && !self.waits(l.id) => r.kind.clone(),
                    ExprKind::Str(s) if !s.is_empty() => ExprKind::Str(s.clone()),
                    _ => return,
                },
                ExprKind::Unary(UnOp::Not, x) => match x.kind {
                    ExprKind::Bool(v) => ExprKind::Bool(!v),
                    _ => return,
                },
                ExprKind::Binary(op @ (BinOp::Eq | BinOp::Ne), l, r)
                    if self.same_case(l, r).is_some() =>
                {
                    let same = self.same_case(l, r) == Some(true);
                    ExprKind::Bool(same == (*op == BinOp::Eq))
                }
                // `f.has(Label) and f.get(Label).hidden`: the rest isn't asked.
                ExprKind::Binary(BinOp::And, l, _)
                    if matches!(l.kind, ExprKind::Bool(false)) && !self.waits(l.id) =>
                {
                    ExprKind::Bool(false)
                }
                ExprKind::Binary(BinOp::Or, l, _)
                    if matches!(l.kind, ExprKind::Bool(true)) && !self.waits(l.id) =>
                {
                    ExprKind::Bool(true)
                }
                // (A missing mark is told, not compared.)
                ExprKind::Binary(_, l, r) if self.waits(l.id) || self.waits(r.id) => return,
                ExprKind::Binary(op, l, r) => match (&*op, &l.kind, &r.kind) {
                    (BinOp::Eq, ExprKind::Str(a), ExprKind::Str(b)) => ExprKind::Bool(a == b),
                    (BinOp::Ne, ExprKind::Str(a), ExprKind::Str(b)) => ExprKind::Bool(a != b),
                    (BinOp::And, ExprKind::Bool(true), k) => k.clone(),
                    (BinOp::Or, ExprKind::Bool(false), k) => k.clone(),
                    _ => return,
                },
                // Only the branch this type takes is left, as the one arm of
                // a `match`: nothing of the other is checked.
                ExprKind::If { cond, then, els } => match (&cond.kind, els) {
                    (ExprKind::Bool(yes), Some(els)) => {
                        let (body, other) = if *yes { (then, els) } else { (els, then) };
                        note_names(other, self.begins, self.left_out);
                        let body = std::mem::take(body);
                        let scrut = Expr {
                            id: cond.id,
                            kind: ExprKind::Bool(true),
                            span: cond.span,
                        };
                        ExprKind::Match {
                            scrut: Box::new(scrut),
                            arms: vec![Arm {
                                pat: Pattern::Wildcard,
                                pat_span: e.span,
                                as_next: false,
                                body,
                            }],
                        }
                    }
                    (ExprKind::Bool(false), None) if !then.is_empty() => {
                        note_names(then, self.begins, self.left_out);
                        then.clear();
                        changed = true;
                        return;
                    }
                    _ => return,
                },
                _ => return,
            };
            if !matches!(new, ExprKind::Interp(_)) {
                changed = true;
            }
            e.kind = new;
        });
        changed
    }

    /// Is it a value that's wrong, unless its branch goes away?
    fn waits(&self, id: usize) -> bool {
        self.later.iter().any(|(i, _)| *i == id)
    }
}

/// Notes the names read in a part that isn't in this copy.
fn note_names(part: &mut Block, begins: usize, out: &mut Vec<(String, usize, usize)>) {
    each_expr_in_mut(part, &mut |e| {
        if let ExprKind::Var(n) = &e.kind {
            out.push((n.clone(), begins, e.span.start));
        }
    });
}

fn is_var(e: &Expr, name: &str) -> bool {
    matches!(&e.kind, ExprKind::Var(n) if n == name)
}

/// Is there a `break` or a `continue` of this loop in `body`?
fn leaves(body: &Block) -> bool {
    let mut body = body.clone();
    let mut found = false;
    // Those of a loop inside it are its own.
    fn own(b: &mut Block, found: &mut bool) {
        for s in b.iter_mut() {
            match &mut s.kind {
                StmtKind::Break | StmtKind::Continue => *found = true,
                StmtKind::While { body, .. } | StmtKind::For { body, .. } => body.clear(),
                _ => {}
            }
        }
    }
    each_block_mut(&mut body, false, &mut |b| own(b, &mut found));
    found
}

pub fn each_type(t: &mut TypeExpr, f: &impl Fn(&mut TypeExpr)) {
    f(t);
    match t {
        TypeExpr::List(x, _)
        | TypeExpr::Chan(x, _)
        | TypeExpr::Received(x, _)
        | TypeExpr::Opt(x, _)
        | TypeExpr::Res(Some(x), _) => each_type(x, f),
        TypeExpr::Map(k, v, _) => {
            each_type(k, f);
            each_type(v, f);
        }
        TypeExpr::Fn(ps, r, _) => {
            ps.iter_mut().for_each(|p| each_type(p, f));
            if let Some(r) = r {
                each_type(r, f);
            }
        }
        TypeExpr::App(_, given, _) => given.iter_mut().for_each(|t| each_type(t, f)),
        TypeExpr::Named(..) | TypeExpr::Res(None, _) | TypeExpr::Known(..) => {}
    }
}

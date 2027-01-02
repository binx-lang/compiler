//! Database rows that fill a type, and values written inside the SQL.
//!
//!   let users: List[User] = db.query("select id, name from users where city = {city}")
//!
//! A database driver says which of its functions do this, with two settings:
//!
//!   @sql(sql)
//!   @values(params, postgres)
//!   @fills(blocks)
//!   fn query(self, sql: String, params: List[String?]) -> List[Row]! { ... }
//!
//! `@fills(blocks)`: what it gives, a `Row!` or a `List[Row]!`, can fill the
//! type wanted where the call is. Then the method `blocks` is called in its
//! place, with the same values: it gives the same rows as a `List[Block]!`,
//! each block many rows in the form the database sent them, so no `Row` is
//! made for each one. `@values(params, postgres)`: a call may leave
//! out `params`, the last parameter; the `{...}` in the SQL are then values,
//! sent apart from it, with `postgres`'s placeholders. (`mysql` and `sqlite`
//! are the other two. A third name is the method to call instead, for a
//! driver whose values have types: `@values(values, sqlite, query_with)`.)
//!
//! How it works: after the first check, which knows the types, the call
//! becomes one with the placeholders and the list, and a hidden function
//! written here, in BinX, turns its blocks into the type: each column's
//! place is found once, then each row is read by place. The program is
//! checked again, so the back ends see nothing new.
//!
//! What a driver's `Block` must have is `NEEDS`; docs/databases.md explains
//! it.

use std::collections::HashMap;

use crate::ast::*;
use crate::check::{is_time_struct, Checked, Type};
use crate::closures::rewritten;
use crate::diag::Span;
use crate::sql::{Dialect, Hole, Joined, Sent};

/// The SQL in one call of a database driver.
#[derive(Clone, Debug)]
pub struct Query {
    /// The call.
    pub id: usize,
    pub module: String,
    /// In a function that a mark adds: which of `Program::marked`.
    pub mark: Option<usize>,
    pub dialect: Dialect,
    /// The SQL, with a `HOLE` for each `{value}`.
    pub text: String,
    /// Where the text is written, quotes included.
    pub span: Span,
    pub holes: Vec<(Span, Type)>,
}

/// A call whose rows fill a type.
#[derive(Clone, Debug)]
pub struct Filled {
    pub module: String,
    /// The driver's method that gives the rows in blocks, and its result:
    /// `List[Block]!`.
    pub method: String,
    pub got: Type,
    pub many: bool,
    /// What's wanted: `List[User]`, `User`, `User?`, `Int`.
    pub want: Type,
    /// Which of the type's fields have a default value.
    pub defaults: Vec<bool>,
}

/// A call whose values are inside the SQL.
#[derive(Clone, Debug)]
pub struct Valued {
    pub module: String,
    pub dialect: Dialect,
    /// The driver's module, for the functions that make its values.
    pub driver: String,
    /// The method to call, when it's another.
    pub with: Option<String>,
    /// Which argument the SQL is.
    pub sql: usize,
    /// The type of each `{value}`.
    pub holes: Vec<Type>,
    /// The type it's called on, and what it gives.
    pub on: Type,
    pub ret: Type,
}

/// The functions that write a value for the database, which a driver has in
/// the file of its connection, or brings there by name (`import
/// values.{time_text}`): how each is written. The last five are for a driver
/// whose values have types (`sqlite`).
pub const WRITERS: [(&str, &str); 8] = [
    ("time_text", "fn time_text(t: time.Time) -> String"),
    ("bytea", "fn bytea(b: Bytes) -> String"),
    ("array", "fn array(items: List[String?]) -> String"),
    ("text", "fn text(s: String) -> Value"),
    ("integer", "fn integer(n: Int) -> Value"),
    ("real", "fn real(x: Float) -> Value"),
    ("blob", "fn blob(b: Bytes) -> Value"),
    ("null_value", "fn null_value() -> Value"),
];

/// Which of those a value of type `t` needs. `plain` says whether a list of
/// such items goes as a list, and `is_time` whether a type is `time.Time`.
pub fn writers(
    t: &Type,
    dialect: Dialect,
    is_time: &dyn Fn(usize) -> bool,
    plain: &dyn Fn(&Type) -> bool,
) -> Vec<&'static str> {
    let lite = dialect == Dialect::Sqlite;
    let mut out = Vec::new();
    match t {
        Type::Opt(x) => {
            out.extend(writers(x, dialect, is_time, plain));
            if lite {
                out.push("null_value");
            }
        }
        Type::List(x) if plain(x) => {
            let time = matches!(**x, Type::Struct(_));
            match dialect {
                Dialect::Postgres => {
                    out.extend(writers(x, dialect, is_time, plain));
                    out.push("array");
                }
                _ if time => out.push("time_text"),
                _ => {}
            }
            if lite {
                out.push("text");
            }
        }
        Type::Bytes if dialect == Dialect::Postgres => out.push("bytea"),
        Type::Bytes if lite => out.push("blob"),
        Type::Int | Type::Bool if lite => out.push("integer"),
        Type::Float if lite => out.push("real"),
        Type::Bytes => {}
        t => {
            if matches!(t, Type::Struct(sid) if is_time(*sid)) {
                out.push("time_text");
            }
            if lite {
                out.push("text");
            }
        }
    }
    out
}

/// The methods a driver's `Block` needs: name, parameters, result. Those
/// that read take the row (0 is the block's first) and the column.
pub const NEEDS: &[(&str, &[Type], &str)] = &[
    ("size", &[], "Int"),
    ("place", &[Type::Str], "Int"),
    // Where the value of a row and a column is, for the methods below; under
    // 0 when it's empty (NULL).
    ("spot", &[Type::Int, Type::Int], "Int"),
    // How a column can be read without an optional (which takes memory of
    // its own): 1 with int_now, 2 with bool_now, 4 with float_now, added
    // up when there are several; 0 for not at all.
    ("direct", &[Type::Int], "Int"),
    ("int_now", &[Type::Int, Type::Int], "Int"),
    ("bool_now", &[Type::Int, Type::Int], "Bool"),
    ("float_now", &[Type::Int, Type::Int], "Float"),
    ("string_at", &[Type::Int, Type::Int], "String?"),
    ("int_at", &[Type::Int, Type::Int], "Int?"),
    ("float_at", &[Type::Int, Type::Int], "Float?"),
    ("decimal_at", &[Type::Int, Type::Int], "Decimal?"),
    ("bool_at", &[Type::Int, Type::Int], "Bool?"),
    ("bytes_at", &[Type::Int, Type::Int], "Bytes?"),
    ("time_at", &[Type::Int, Type::Int], "time.Time?"),
    ("json_at", &[Type::Int, Type::Int], "String?"),
    ("columns_of", &[], "List[String]"),
    (
        "refused",
        &[Type::Int, Type::Int, Type::Str, Type::Str],
        "!",
    ),
    ("missing", &[Type::Str, Type::Str], "!"),
];

/// What `direct` says of a column whose every value in the block, when it
/// isn't NULL, can be read with `int_now`, `bool_now` or `float_now`: the sum
/// of these numbers.
fn now(t: &Type) -> Option<(&'static str, i64)> {
    match t {
        Type::Int => Some(("int_now", 1)),
        Type::Bool => Some(("bool_now", 2)),
        Type::Float => Some(("float_now", 4)),
        _ => None,
    }
}

/// How a column is read into a type: the method, and what the type is called
/// in messages.
pub fn reader(t: &Type, chk: &dyn Fn(usize) -> bool) -> Option<(&'static str, &'static str)> {
    Some(match t {
        Type::Str => ("string_at", "a String"),
        Type::Int => ("int_at", "an Int"),
        Type::Float => ("float_at", "a Float"),
        Type::Decimal => ("decimal_at", "a Decimal"),
        Type::Bool => ("bool_at", "a Bool"),
        Type::Bytes => ("bytes_at", "Bytes"),
        Type::Struct(sid) if chk(*sid) => ("time_at", "a time.Time"),
        _ => return None,
    })
}

/// How a `{value}` of type `t` goes into the SQL.
pub fn hole(t: &Type, chk: &Checked) -> Hole {
    match t {
        Type::Opt(x) => hole(x, chk),
        Type::Bytes => Hole::Bytes,
        Type::List(x)
            if matches!(&**x, Type::Decimal)
                || matches!(&**x, Type::Opt(y) if **y == Type::Decimal) =>
        {
            Hole::ManyExact
        }
        Type::List(x) if one_value(x, chk) => Hole::Many,
        Type::Decimal => Hole::Exact,
        _ => Hole::One,
    }
}

/// A type whose list goes in `in ({list})`.
fn one_value(t: &Type, chk: &Checked) -> bool {
    match t {
        Type::Str | Type::Int | Type::Float | Type::Decimal | Type::Bool => true,
        Type::Struct(sid) => chk.is_time(*sid),
        // `["Ana", none]`: NULL is in no list, so that one finds nothing.
        Type::Opt(x) => matches!(**x, Type::Str | Type::Int | Type::Float | Type::Bool),
        t => chk.texts(t).is_some(),
    }
}

/// The driver's function `name` (`WRITERS`), or its type `Value`, for `c`.
fn writer(chk: &Checked, v: &Valued, name: &str, c: &mut Code) -> String {
    format!("{}.{name}", c.module(chk.brought_from(&v.driver, name)))
}

/// Rewrites both; true if anything changed.
pub fn lower(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    if chk.rows.is_empty() && chk.valued.is_empty() && chk.joined.is_empty() {
        return false;
    }
    let mut made = Made {
        chk,
        next_id: *next_id,
        names: HashMap::new(),
        funcs: Vec::new(),
        aliases: Vec::new(),
    };
    for f in &mut prog.funcs {
        each_expr_in_mut(&mut f.body, &mut |e| {
            if let Some(v) = chk.valued.get(&e.id) {
                made.values(e, v, chk.rows.get(&e.id));
            }
            if let Some(r) = chk.rows.get(&e.id) {
                made.fill(e, r);
            }
            if let (Some(needs), ExprKind::Interp(parts)) = (chk.joined.get(&e.id), &mut e.kind) {
                join_numbers(parts, needs);
            }
        });
    }
    *next_id = made.next_id;
    prog.funcs.append(&mut made.funcs);
    for (module, name, target) in made.aliases {
        let imports = prog.imports.entry(module.clone()).or_default();
        if !imports.contains(&name) {
            imports.push(name.clone());
        }
        let aliases = prog.aliases.entry(module).or_default();
        aliases.insert(name, target);
    }
    true
}

/// `age > 30 -{n}` is `age > 30 - {n}`, and `values ({price})` is `values ('{price}')`.
fn join_numbers(parts: &mut Vec<InterpPart>, needs: &[Joined]) {
    let mut needs = needs.iter();
    for p in std::mem::take(parts) {
        let need = match p {
            InterpPart::Lit(_) => Joined::AsItIs,
            InterpPart::Expr(_) => *needs.next().unwrap_or(&Joined::AsItIs),
        };
        let (before, after) = match need {
            Joined::AsItIs => (None, None),
            Joined::Apart => (Some(" "), None),
            Joined::Quoted => (Some("'"), Some("'")),
        };
        parts.extend(before.map(|s| InterpPart::Lit(s.into())));
        parts.push(p);
        parts.extend(after.map(|s| InterpPart::Lit(s.into())));
    }
}

struct Made<'a> {
    chk: &'a Checked,
    next_id: usize,
    /// What each hidden function does, and its name.
    names: HashMap<(String, String, Vec<Type>), String>,
    funcs: Vec<Func>,
    /// (module, a name it gets, the module that name means).
    aliases: Vec<(String, String, String)>,
}

/// In the code written here, `Known3` is the type `types[3]`, and `mod2.f()`
/// a function of the module `mods[2]`.
#[derive(Default)]
struct Code {
    text: String,
    types: Vec<Type>,
    mods: Vec<String>,
    /// Names of types with types in them, `Page[Int]`: `_GG0_` in the code.
    generics: Vec<String>,
}

impl Code {
    /// A type's short name, as the code can have it.
    fn short(&mut self, short: &str) -> String {
        if !short.contains('[') {
            return short.to_string();
        }
        let n = self.generics.iter().position(|x| x == short);
        let n = n.unwrap_or_else(|| {
            self.generics.push(short.to_string());
            self.generics.len() - 1
        });
        format!("_GG{n}_")
    }

    fn ty(&mut self, t: &Type) -> String {
        let n = self.types.iter().position(|x| x == t).unwrap_or_else(|| {
            self.types.push(t.clone());
            self.types.len() - 1
        });
        format!("Known{n}")
    }

    fn module(&mut self, m: &str) -> String {
        let n = self.mods.iter().position(|x| x == m).unwrap_or_else(|| {
            self.mods.push(m.to_string());
            self.mods.len() - 1
        });
        format!("mod{n}")
    }

    fn line(&mut self, s: &str) {
        self.text.push_str(s);
        self.text.push('\n');
    }
}

/// A `$` in a name, which the code written here can't have.
const DOLLAR: &str = "_QQ_";

/// `Page[shop.Order]` of `web.Page[shop.Order]`.
fn short_name(name: &str) -> &str {
    let own = name.find('[').unwrap_or(name.len());
    &name[name[..own].rfind('.').map_or(0, |i| i + 1)..]
}

/// A name as people write it, for a message of the running program: `kinds.State` of
/// `shop$$kinds.State` (diag.rs does it for the compiler's own).
fn outer_name(name: &str) -> String {
    crate::diag::without_folders(name.to_string(), "")
}

/// How the names of the functions made here start.
pub const MADE: &str = "rows$";

/// A variable of the code written here, with a name that no program can write:
/// a file may import something called `first`, `text` or `r`.
fn unwritten(name: &str) -> String {
    match name {
        "_" => name.to_string(),
        n => format!("_$rows_{n}"),
    }
}

/// A text as BinX writes it.
pub fn literal(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '"' | '\\' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out + "\""
}

impl Made<'_> {
    fn is_time(&self, sid: usize) -> bool {
        is_time_struct(&self.chk.structs[sid].name)
    }

    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id - 1
    }

    fn expr(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.id();
        Expr { id, kind, span }
    }

    /// Adds the function `code` holds to `module`, and gives its name.
    fn function(&mut self, module: &str, code: Code, span: Span) -> String {
        let name = format!("{MADE}{}", self.funcs.len() + 1);
        let toks = crate::lexer::lex(&code.text, 0).expect("rows: generated code lexes");
        let (m, n) = crate::parser::parse(toks, self.next_id, module, false)
            .expect("rows: generated code parses");
        self.next_id = n;
        let mut f = m.funcs.into_iter().next().expect("rows: one function");
        f.name = name.clone();
        f.name_span = span;
        let chk = self.chk;
        let meant = |v: &str| {
            let i = v.strip_prefix("mod")?.parse::<usize>().ok()?;
            Some(format!("rows${}", code.mods[i]))
        };
        let known = |t: &mut TypeExpr| {
            // `Known1!`: the type inside.
            let t = match t {
                TypeExpr::Res(Some(x), _) => &mut **x,
                t => t,
            };
            let TypeExpr::Named(n, _) = t else { return };
            // `mod2.Value`: a type of a module.
            let of = n.split_once('.').and_then(|(m, t)| Some((meant(m)?, t)));
            if let Some((m, t)) = of {
                *n = format!("{m}.{t}");
            } else if let Some(i) = n
                .strip_prefix("Known")
                .and_then(|i| i.parse::<usize>().ok())
            {
                *t = rewritten(&code.types[i], chk, span);
            }
        };
        for p in &mut f.params {
            p.span = span;
            p.name = unwritten(&p.name);
            known(&mut p.ty);
        }
        if let Some(t) = &mut f.ret {
            known(t);
        }
        let plain = |name: &str| {
            let mut out = name.replace(DOLLAR, "$");
            for (i, g) in code.generics.iter().enumerate() {
                out = out.replace(&format!("_GG{i}_"), g);
            }
            out
        };
        each_expr_in_mut(&mut f.body, &mut |e| {
            e.span = span;
            match &mut e.kind {
                ExprKind::Method {
                    recv,
                    name,
                    name_span,
                    ..
                } => {
                    *name_span = span;
                    *name = plain(name);
                    if let ExprKind::Var(v) = &mut recv.kind {
                        if let Some(m) = meant(v) {
                            *v = m;
                        }
                    }
                }
                ExprKind::Var(v) if !v.starts_with("rows$") => *v = unwritten(v),
                ExprKind::Match { arms, .. } => {
                    for a in arms {
                        match &mut a.pat {
                            Pattern::Some(n) => *n = unwritten(n),
                            Pattern::Case(_, names) => {
                                for n in names {
                                    *n = unwritten(n);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                ExprKind::Call {
                    name, name_span, ..
                } => {
                    *name_span = span;
                    *name = plain(name);
                }
                ExprKind::Field { name_span, .. } => *name_span = span,
                _ => {}
            }
        });
        each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                s.span = span;
                match &mut s.kind {
                    StmtKind::Let {
                        name,
                        name_span,
                        ty,
                        ..
                    } => {
                        *name = unwritten(name);
                        *name_span = span;
                        if let Some(t) = ty {
                            known(t);
                        }
                    }
                    StmtKind::For { var, var_span, .. } => {
                        *var = unwritten(var);
                        *var_span = span;
                    }
                    _ => {}
                }
            }
        });
        for m in &code.mods {
            let alias = (module.to_string(), format!("rows${m}"), m.clone());
            if !self.aliases.contains(&alias) {
                self.aliases.push(alias);
            }
        }
        self.funcs.push(f);
        name
    }

    fn call(&mut self, name: String, args: Vec<Expr>, span: Span) -> ExprKind {
        let args = args.into_iter().map(|value| Arg { name: None, value });
        ExprKind::Call {
            name,
            name_span: span,
            args: args.collect(),
        }
    }

    // ============================================================ rows

    /// `db.query(...)` becomes `rows$1(db.query(...))`.
    fn fill(&mut self, e: &mut Expr, r: &Filled) {
        let key = (
            r.module.clone(),
            "fill".to_string(),
            vec![r.got.clone(), r.want.clone()],
        );
        let name = match self.names.get(&key) {
            Some(n) => n.clone(),
            None => {
                let code = self.filler(r);
                let n = self.function(&r.module, code, e.span);
                self.names.insert(key, n.clone());
                n
            }
        };
        let mut kind = std::mem::replace(&mut e.kind, ExprKind::None);
        // (Already done when `values` made a function of it.)
        if let ExprKind::Method { name, .. } = &mut kind {
            *name = r.method.clone();
        }
        let query = self.expr(kind, e.span);
        e.kind = self.call(name, vec![query], e.span);
    }

    fn filler(&self, r: &Filled) -> Code {
        let mut c = Code::default();
        let (got, want) = (c.ty(&r.got), c.ty(&r.want));
        c.line(&format!("fn f(got: {got}) -> {want}! {{"));
        if r.many {
            let Type::List(item) = &r.want else {
                unreachable!("a list is wanted")
            };
            c.line("let blocks = got?");
            c.line(&format!("var out: {want} = []"));
            c.line("if blocks.len() == 0 {\nreturn out\n}");
            c.line("let first = blocks[0]");
            let fields = self.places(&mut c, item, &r.defaults);
            c.line("for block in blocks {");
            self.direct_ones(&mut c, item);
            c.line("for r in 0..block.size() {");
            let value = self.values_of_row(&mut c, item, &fields);
            c.line(&format!("out.push({value})\n}}\n}}\nout\n}}"));
            return c;
        }
        let item = match &r.want {
            Type::Opt(x) => {
                // (No `catch` here: it's rewritten before this code is.)
                c.line("let blocks = match got {\nok(b) -> b\nerr(e) -> match e.kind {\nNotFound -> return none\n_ -> return e\n}\n}");
                (**x).clone()
            }
            t => {
                c.line("let blocks = got?");
                t.clone()
            }
        };
        c.line("let block = blocks[0]\nlet r = 0\nlet first = block");
        let fields = self.places(&mut c, &item, &r.defaults);
        self.direct_ones(&mut c, &item);
        // `Int?`: none too when the only column is NULL.
        let read = match (&r.want, &fields) {
            (Type::Opt(_), None) => self.values_of_row(&mut c, &r.want, &fields),
            _ => self.values_of_row(&mut c, &item, &fields),
        };
        c.line(&format!("{read}\n}}"));
        c
    }

    /// Finds each field's column. None: one value, not a type with fields.
    fn places(
        &self,
        c: &mut Code,
        item: &Type,
        defaults: &[bool],
    ) -> Option<Vec<(String, Type, Option<String>)>> {
        let sid = match item {
            Type::Struct(sid) if !self.is_time(*sid) => *sid,
            _ => {
                c.line("let columns = first.columns_of().len()");
                // (The built-in kind, whatever the file calls `Failed`.)
                c.line(&format!("if columns != 1 {{\nreturn {DOLLAR}failure{DOLLAR}Failed(\"the query gives {{columns}} columns, where one value was wanted\")\n}}"));
                c.line("let c0 = 0");
                return None;
            }
        };
        let ty = &self.chk.structs[sid];
        let short = short_name(&ty.name);
        let mut out = Vec::new();
        for (i, (name, t)) in ty.fields.iter().enumerate() {
            c.line(&format!("let c{i} = first.place({})", literal(name)));
            let default = defaults[i].then(|| {
                let m = c.module(&ty.module);
                let of = c.short(short);
                format!("{m}.{of}{DOLLAR}{name}{DOLLAR}0default()")
            });
            if default.is_none() {
                c.line(&format!(
                    "if c{i} < 0 {{\nfirst.missing({}, {})?\n}}",
                    literal(name),
                    literal(&format!("{short}.{name}"))
                ));
            }
            out.push((name.clone(), t.clone(), default));
        }
        Some(out)
    }

    /// For each column of `item`: can the whole block be read directly?
    fn direct_ones(&self, c: &mut Code, item: &Type) {
        match item {
            Type::Struct(sid) if !self.is_time(*sid) => {
                for (i, (_, t)) in self.chk.structs[*sid].fields.iter().enumerate() {
                    self.directly(c, i, t);
                }
            }
            _ => self.directly(c, 0, item),
        }
    }

    /// `let d2 = ...`: can column c2, wanted as a `t`, be read directly?
    fn directly(&self, c: &mut Code, i: usize, t: &Type) {
        let inner = match t {
            Type::Opt(x) => &**x,
            t => t,
        };
        if let Some((_, kind)) = now(inner) {
            c.line(&format!(
                "let d{i} = c{i} >= 0 and (block.direct(c{i}) & {kind}) != 0"
            ));
        }
    }

    /// Reads row `r` of `block` into variables, and gives the expression of its value.
    fn values_of_row(
        &self,
        c: &mut Code,
        item: &Type,
        fields: &Option<Vec<(String, Type, Option<String>)>>,
    ) -> String {
        let Some(fields) = fields else {
            self.column(c, 0, item, "the value", &None);
            return "v0".into();
        };
        let Type::Struct(sid) = item else {
            unreachable!("only a type has fields")
        };
        let ty = &self.chk.structs[*sid];
        let short = short_name(&ty.name);
        let mut given = Vec::new();
        for (i, (name, t, default)) in fields.iter().enumerate() {
            self.column(c, i, t, &format!("{short}.{name}"), default);
            given.push(format!("{name}: v{i}"));
        }
        let m = c.module(&ty.module);
        let of = c.short(short);
        format!("{m}.{of}({})", given.join(", "))
    }

    /// `let v2 = ...`: column c2 of row `r`, as a `t`.
    fn column(&self, c: &mut Code, i: usize, t: &Type, field: &str, default: &Option<String>) {
        let (inner, optional) = match t {
            Type::Opt(x) => (&**x, true),
            t => (t, false),
        };
        let whole = c.ty(t);
        let what = literal(field);
        let is_time = |sid: usize| self.is_time(sid);
        // An enum is read as its text.
        let texts = self.chk.texts(inner);
        let (method, want) = match (reader(inner, &is_time), texts) {
            (Some((m, w)), _) => (m, w.to_string()),
            (_, Some(texts)) => {
                let all = crate::enums::listed(texts);
                ("string_at", format!("{} ({all})", self.shown(inner)))
            }
            _ => ("json_at", self.shown(inner)),
        };
        let refuse = format!(
            "block.refused(p{i}, c{i}, {what}, {})?\npanic(\"a value was refused with no reason\")",
            literal(&want)
        );
        // A column the query doesn't give (c2 is -1) takes the default.
        c.line(&match default {
            Some(_) => format!("let p{i} = c{i} < 0 ? 0 : block.spot(r, c{i})"),
            None => format!("let p{i} = block.spot(r, c{i})"),
        });
        c.line(&format!("let v{i}: {whole} = "));
        c.text.pop();
        if let Some(d) = default {
            c.line(&format!("if c{i} < 0 {{\n{d}\n}} else {{"));
        }
        let empty = if optional { "none" } else { &refuse };
        c.line(&format!("if p{i} < 0 {{\n{empty}\n}} else {{"));
        if method == "json_at" {
            let json = c.module("json");
            let maybe = c.ty(&Type::Opt(Box::new(inner.clone())));
            c.line(&format!(
                "match block.json_at(p{i}, c{i}) {{\nsome(text) -> {{\nlet read: {maybe} = {json}.decode(text)\nmatch read {{\nsome(v) -> v\nnone -> {{\n{refuse}\n}}\n}}\n}}\nnone -> {{\n{refuse}\n}}\n}}"
            ));
        } else {
            if let Some((read, _)) = now(inner) {
                c.line(&format!("if d{i} {{\nblock.{read}(p{i}, c{i})\n}} else {{"));
            }
            let read = format!("block.{method}(p{i}, c{i})");
            let read = match inner {
                Type::Enum(eid) => {
                    let find = self.of_enum(*eid, "find", c);
                    format!("match {read} {{\nsome(v) -> {find}(v)\nnone -> none\n}}")
                }
                _ => read,
            };
            c.line(&format!(
                "match {read} {{\nsome(v) -> v\nnone -> {{\n{refuse}\n}}\n}}"
            ));
            if now(inner).is_some() {
                c.line("}");
            }
        }
        c.line("}");
        if default.is_some() {
            c.line("}");
        }
    }

    /// What a type read from JSON is called in a message.
    fn shown(&self, t: &Type) -> String {
        match t {
            Type::List(_) => "a List".into(),
            Type::Map(..) => "a Map".into(),
            Type::Struct(sid) => format!("a {}", outer_name(&self.chk.structs[*sid].name)),
            Type::Enum(eid) => format!("a {}", outer_name(&self.chk.enums[*eid].name)),
            _ => "that".into(),
        }
    }

    // ============================================================ values

    /// `db.query("... {city}")` becomes `db.query("... $1", [city])`.
    fn values(&mut self, e: &mut Expr, v: &Valued, fills: Option<&Filled>) {
        let span = e.span;
        let kind = std::mem::replace(&mut e.kind, ExprKind::None);
        let ExprKind::Method {
            recv,
            name,
            name_span,
            mut args,
        } = kind
        else {
            unreachable!("only a method has `@values`")
        };
        let mut text = String::new();
        let mut given: Vec<Expr> = Vec::new();
        let sql = args.remove(v.sql).value;
        match sql.kind {
            ExprKind::Str(s) => text = s,
            ExprKind::Interp(parts) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => text.push_str(&s),
                        InterpPart::Expr(x) => {
                            text.push(crate::sql::HOLE);
                            given.push(x);
                        }
                    }
                }
            }
            _ => unreachable!("the SQL is written there"),
        }
        let holes: Vec<Hole> = v.holes.iter().map(|t| hole(t, self.chk)).collect();
        // The same variable twice is one value.
        let same: Vec<usize> = (0..given.len())
            .map(|i| match &given[i].kind {
                ExprKind::Var(a) => (0..i)
                    .find(|j| matches!(&given[*j].kind, ExprKind::Var(b) if a == b))
                    .unwrap_or(i),
                _ => i,
            })
            .collect();
        let (sent, order) = crate::sql::placeholders(&text, v.dialect, &holes, &same);
        let method = match fills {
            Some(r) => r.method.clone(),
            None => v.with.clone().unwrap_or(name),
        };

        if let [Sent::Text(sql_text)] = &sent[..] {
            // Every value is there, whatever it holds: a plain list.
            let mut items = Vec::new();
            for n in order {
                let value = std::mem::replace(
                    &mut given[n],
                    Expr {
                        id: 0,
                        kind: ExprKind::None,
                        span,
                    },
                );
                items.push(self.as_value(value, &v.holes[n], v));
            }
            let sql = self.expr(ExprKind::Str(sql_text.clone()), sql.span);
            let list = self.expr(ExprKind::List(items), span);
            args.insert(
                v.sql,
                Arg {
                    name: None,
                    value: sql,
                },
            );
            args.push(Arg {
                name: None,
                value: list,
            });
            e.kind = ExprKind::Method {
                recv,
                name: method,
                name_span,
                args,
            };
            return;
        }

        // MySQL's `in (?, ?, ?)`: as many marks as the list has items, so a
        // function of its own builds both.
        let mut c = Code::default();
        let on = c.ty(&v.on);
        let ret = c.ty(fills.map_or(&v.ret, |r| &r.got));
        let mut params = vec![format!("on: {on}")];
        for (i, a) in args.iter().enumerate() {
            let t = c.ty(&self.chk.types[a.value.id]);
            params.push(format!("a{i}: {t}"));
        }
        for (i, t) in v.holes.iter().enumerate() {
            let t = c.ty(t);
            params.push(format!("h{i}: {t}"));
        }
        c.line(&format!("fn f({}) -> {ret} {{", params.join(", ")));
        c.line("var values: List[String?] = []");
        c.line("var sql = \"\"");
        let mut order = order.into_iter();
        for s in &sent {
            match s {
                Sent::Text(t) => {
                    c.line(&format!("sql = sql + {}", literal(t)));
                    // Its placeholders, in order.
                    let marks = crate::sql::read(t, v.dialect);
                    let marks = marks.iter().filter(|t| t.kind == crate::sql::Kind::Param);
                    for _ in marks {
                        let n = order.next().expect("a value for each mark");
                        let code = self.converted(&format!("h{n}"), &v.holes[n], v, &mut c);
                        c.line(&format!("let p{n}: String? = {code}\nvalues.push(p{n})"));
                    }
                }
                Sent::Marks(n) => {
                    order.next();
                    let item = match &v.holes[*n] {
                        Type::List(x) => (**x).clone(),
                        _ => unreachable!("a list"),
                    };
                    let code = self.converted("x", &item, v, &mut c);
                    c.line(&format!(
                        "for x in h{n} {{\nlet p: String? = {code}\nvalues.push(p)\n}}"
                    ));
                    // None at all: in nothing.
                    c.line(&format!("if h{n}.len() == 0 {{\nsql = sql + \"select null from dual where false\"\n}} else {{\nsql = sql + \"?\" + \", ?\".repeat(h{n}.len() - 1)\n}}"));
                }
            }
        }
        let mut all: Vec<String> = (0..args.len()).map(|i| format!("a{i}")).collect();
        all.insert(v.sql, "sql".into());
        all.push("values".into());
        c.line(&format!("on.{method}({})\n}}", all.join(", ")));
        let f = self.function(&v.module, c, span);
        let mut all = vec![*recv];
        all.extend(args.into_iter().map(|a| a.value));
        all.extend(given);
        e.kind = self.call(f, all, span);
    }

    /// `x` as the driver takes it: text for PostgreSQL and MySQL, its own
    /// `Value` for SQLite.
    fn as_value(&mut self, x: Expr, t: &Type, v: &Valued) -> Expr {
        let span = x.span;
        let text = v.dialect != Dialect::Sqlite;
        match t {
            Type::Str if text => return x,
            Type::Opt(i) if text && **i == Type::Str => return x,
            Type::Int if text => {
                return self.expr(ExprKind::Interp(vec![InterpPart::Expr(x)]), span)
            }
            _ => {}
        }
        let name = self.converter(t, v, span);
        let kind = self.call(name, vec![x], span);
        self.expr(kind, span)
    }

    /// The function that turns a `t` into what the driver takes.
    fn converter(&mut self, t: &Type, v: &Valued, span: Span) -> String {
        let key = (
            v.module.clone(),
            format!("{:?} {}", v.dialect, v.driver),
            vec![t.clone()],
        );
        if let Some(n) = self.names.get(&key) {
            return n.clone();
        }
        let mut c = Code::default();
        let ty = c.ty(t);
        let lite = v.dialect == Dialect::Sqlite;
        let value = writer(self.chk, v, "Value", &mut c);
        let ret = if lite { &value } else { "String?" };
        match t {
            Type::List(i) if one_value(i, self.chk) => {
                // PostgreSQL's array; a JSON list for the others.
                let array = v.dialect == Dialect::Postgres;
                let time = matches!(**i, Type::Struct(_));
                // As text, as one Decimal is: a column may keep its money so.
                let exact = **i == Type::Decimal && lite;
                let json = c.module("json");
                c.line(&format!("fn f(x: {ty}) -> {ret} {{"));
                let made = if array {
                    let item = self.converted("y", i, v, &mut c);
                    c.line(&format!("var items: List[String?] = []\nfor y in x {{\nlet item: String? = {item}\nitems.push(item)\n}}"));
                    format!("{}(items)", writer(self.chk, v, "array", &mut c))
                } else if time {
                    let f = writer(self.chk, v, "time_text", &mut c);
                    c.line(&format!(
                        "var items: List[String] = []\nfor y in x {{\nitems.push({f}(y))\n}}"
                    ));
                    format!("{json}.encode(items)")
                } else if exact {
                    c.line("var items: List[String] = []\nfor y in x {\nitems.push(\"{y}\")\n}");
                    format!("{json}.encode(items)")
                } else {
                    format!("{json}.encode(x)")
                };
                let made = if lite {
                    format!("{}({made})", writer(self.chk, v, "text", &mut c))
                } else {
                    made
                };
                c.line(&made);
            }
            _ => {
                c.line(&format!("fn f(x: {ty}) -> {ret} {{"));
                let code = self.converted("x", t, v, &mut c);
                c.line(&code);
            }
        }
        c.line("}");
        let n = self.function(&v.module, c, span);
        self.names.insert(key, n.clone());
        n
    }

    /// The hidden function `what` of an enum with a text (enums.rs).
    fn of_enum(&self, eid: usize, what: &str, c: &mut Code) -> String {
        let e = &self.chk.enums[eid];
        let short = e.name.rsplit('.').next().unwrap_or(&e.name);
        let name = crate::enums::hidden(short, what).replace('$', DOLLAR);
        format!("{}.{name}", c.module(&e.module))
    }

    /// The code that turns `x`, a `t`, into what the driver takes: text for
    /// PostgreSQL and MySQL, its own `Value` for SQLite.
    fn converted(&mut self, x: &str, t: &Type, v: &Valued, c: &mut Code) -> String {
        let lite = v.dialect == Dialect::Sqlite;
        let chk = self.chk;
        let own = |name: &str, c: &mut Code| writer(chk, v, name, c);
        let text = |s: String, c: &mut Code| {
            if lite {
                format!("{}({s})", own("text", c))
            } else {
                s
            }
        };
        match t {
            Type::Str => text(x.into(), c),
            Type::Int if lite => format!("{}({x})", own("integer", c)),
            Type::Float if lite => format!("{}({x})", own("real", c)),
            Type::Int | Type::Float | Type::Decimal => text(format!("\"{{{x}}}\""), c),
            Type::Bool if lite => {
                format!("{}(if {x} {{ 1 }} else {{ 0 }})", own("integer", c))
            }
            Type::Bool if v.dialect == Dialect::MySql => {
                format!("if {x} {{ \"1\" }} else {{ \"0\" }}")
            }
            Type::Bool => format!("\"{{{x}}}\""),
            Type::Bytes => match v.dialect {
                Dialect::Sqlite => format!("{}({x})", own("blob", c)),
                Dialect::MySql => format!("{x}.hex()"),
                Dialect::Postgres => format!("{}({x})", own("bytea", c)),
            },
            Type::Struct(sid) if self.is_time(*sid) => {
                let f = own("time_text", c);
                text(format!("{f}({x})"), c)
            }
            Type::Enum(eid) => {
                let f = self.of_enum(*eid, "text", c);
                text(format!("{f}({x})"), c)
            }
            Type::Opt(i) => {
                let some = self.converted("v", i, v, c);
                let nothing = if lite {
                    format!("{}()", own("null_value", c))
                } else {
                    "none".into()
                };
                format!("match {x} {{\nsome(v) -> {some}\nnone -> {nothing}\n}}")
            }
            Type::List(i) if one_value(i, self.chk) => {
                let f = self.converter(t, v, Span::new(0, 0));
                format!("{}({x})", f.replace('$', DOLLAR))
            }
            _ => {
                let json = c.module("json");
                text(format!("{json}.encode({x})"), c)
            }
        }
    }
}

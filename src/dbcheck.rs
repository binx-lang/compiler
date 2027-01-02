//! The SQL of a program, checked when it compiles: against the project's
//! migrations, or a file with the schema, and against the type its rows
//! fill.
//!
//! `"database"` in binx.json says how (`Settings`). By default it reads the
//! folder `migrations/` when there is one; without any schema, only the
//! columns a query names are compared with the type.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::check::{Checked, Type};
use crate::diag::{Diag, SourceMap, Span};
use crate::enums::must_be;
use crate::jsonv::J;
use crate::marks::Marked;
use crate::query::{check, creates, Given, HoleType};
use crate::rows::Query;
use crate::schema::{same, Holds, Schema, Table};
use crate::sql::{Dialect, HOLE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A mistake stops the build.
    Error,
    /// It's only said.
    Warn,
    Off,
}

/// binx.json's `"database"`.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub check: Mode,
    /// What describes the tables: folders of migrations, or files with the
    /// whole schema, one for each database: (the path, as it's written).
    pub schemas: Vec<(PathBuf, String)>,
    /// Tables that it doesn't describe, by name, or `legacy_*`.
    pub ignore: Vec<String>,
}

impl Settings {
    /// A project that says nothing: its `migrations/`, if it's there.
    pub fn by_default(root: &Path) -> Settings {
        let dir = root.join("migrations");
        let schemas = if dir.is_dir() {
            vec![(dir, "migrations".to_string())]
        } else {
            Vec::new()
        };
        Settings {
            check: Mode::Error,
            schemas,
            ignore: Vec::new(),
        }
    }

    /// `"database": {"schema": "schema.sql", "check": "warn", "ignore": ["legacy_*"]}`,
    /// or `"database": false`.
    pub fn read(v: &J, root: &Path, file: &Path) -> Result<Settings, String> {
        let bad = |why: &str| format!("{}: \"database\" {why}", file.display());
        let mut s = Settings::by_default(root);
        let fields = match v {
            J::Bool(false) => {
                s.check = Mode::Off;
                return Ok(s);
            }
            J::Obj(fields) => fields,
            _ => {
                return Err(bad(
                    "is an object, like {\"schema\": \"schema.sql\"}, or false to check no SQL",
                ))
            }
        };
        let texts = |v: &J| -> Option<Vec<String>> {
            match v {
                J::Arr(xs) => xs.iter().map(|x| x.str().map(str::to_string)).collect(),
                v => v.str().map(|s| vec![s.to_string()]),
            }
        };
        for (k, v) in fields {
            match k.as_str() {
                "check" => {
                    s.check = match v.str() {
                        Some("error") => Mode::Error,
                        Some("warn") => Mode::Warn,
                        Some("off") => Mode::Off,
                        _ => return Err(bad("has \"check\": \"error\" (the default: a mistake stops the build), \"warn\" (it's only said) or \"off\"")),
                    }
                }
                "schema" => {
                    let all = texts(v).ok_or_else(|| {
                        bad("has \"schema\": a folder of migrations, or a file with the schema, like \"db/schema.sql\"; several databases go in a list")
                    })?;
                    s.schemas = Vec::new();
                    for name in all {
                        let path = root.join(&name);
                        if !path.exists() {
                            return Err(bad(&format!("says the schema is in \"{name}\", and it isn't there")));
                        }
                        s.schemas.push((path, name.trim_end_matches('/').to_string()));
                    }
                }
                "ignore" => {
                    s.ignore = texts(v).ok_or_else(|| {
                        bad("has \"ignore\": the names of tables made somewhere else, like [\"legacy_*\"]")
                    })?
                }
                _ => {
                    return Err(bad(&format!(
                        "doesn't know \"{k}\" (it has \"schema\", \"check\" and \"ignore\")"
                    )))
                }
            }
        }
        Ok(s)
    }

    fn ignores(&self, table: &str) -> bool {
        self.ignore.iter().any(|i| match i.strip_suffix('*') {
            Some(start) => table.to_lowercase().starts_with(&start.to_lowercase()),
            None => same(i, table),
        })
    }
}

/// Every mistake in the program's own SQL, in the order it's written.
/// `own`: is this module the program's, not a package's?
pub fn mistakes(
    checked: &Checked,
    sm: &SourceMap,
    settings: &Settings,
    marked: &[Marked],
    own: &dyn Fn(&str) -> bool,
) -> Result<Vec<Diag>, String> {
    // A query that a mark adds (`#[Model]`) is about the type marked.
    let of = |q: &Query| q.mark.map(|i| &marked[i]);
    let yours = |q: &&Query| own(of(q).map_or(&q.module, |m| &m.module));
    let queries: Vec<&Query> = checked.queries.iter().filter(yours).collect();
    if settings.check == Mode::Off || queries.is_empty() {
        return Ok(Vec::new());
    }
    let mut schemas = Vec::new();
    for (path, shown) in &settings.schemas {
        schemas.push(
            Schema::from_path(path, shown).map_err(|e| format!("binx.json's \"database\": {e}"))?,
        );
    }
    if schemas.is_empty() {
        // Nothing is known of any table.
        schemas.push(Schema {
            open: true,
            ..Schema::default()
        });
    }
    // The tables the program makes itself (a temporary one, most often). One
    // that the files make too has the columns of both, and is still checked:
    // `create table if not exists users` mustn't turn that off.
    let made: Vec<(String, Table)> = queries.iter().flat_map(|q| creates(&q.text)).collect();
    for s in &mut schemas {
        let known: HashSet<String> = s.tables.keys().cloned().collect();
        for (name, own) in &made {
            let t = s.tables.entry(name.clone()).or_default();
            t.open |= own.open || !known.contains(name);
            for c in &own.columns {
                if t.column(&c.name).is_none() {
                    t.columns.push(c.clone());
                }
            }
        }
        for (name, t) in &mut s.tables {
            t.open |= settings.ignores(name);
        }
        for name in settings.ignore.iter().filter(|n| !n.ends_with('*')) {
            let t = s
                .tables
                .entry(name.to_lowercase())
                .or_insert(Table::default());
            t.open = true;
        }
    }
    let mut out = Vec::new();
    for q in queries {
        let found = mistake(q, checked, sm, &schemas, settings);
        let Some(m) = of(q) else {
            out.extend(found);
            continue;
        };
        // Said once, at the type: each function it gets would repeat it.
        let Some(d) = found.map(|d| on_type(d, q, m)) else {
            continue;
        };
        if !out
            .iter()
            .any(|o: &Diag| o.span == d.span && o.msg == d.msg)
        {
            out.push(d);
        }
    }
    out.sort_by_key(|d: &Diag| d.span.start);
    Ok(out)
}

/// A mistake in SQL that a mark wrote, shown where the type can mend it: at
/// the field it names, or at the mark.
fn on_type(mut d: Diag, q: &Query, m: &Marked) -> Diag {
    let quoted = |s: &str| d.msg.contains(&format!("`{s}`")) || d.msg.contains(&format!(".{s}`"));
    let field = m.fields.iter().find(|(n, _)| quoted(n));
    d.span = field.map_or(m.span, |(_, span)| *span);
    let sql = q.text.replace(HOLE, "?");
    let sql: Vec<&str> = sql.split_whitespace().collect();
    let help = d.help.take().map_or(String::new(), |h| format!("{h}. "));
    d.help(format!(
        "{help}`#[{}]` on `{}` asks: {}",
        m.mark,
        m.name,
        sql.join(" ")
    ))
}

/// What's wrong with one query, if anything is. With several databases, it's
/// right when it is for one of them.
fn mistake(
    q: &Query,
    checked: &Checked,
    sm: &SourceMap,
    schemas: &[Schema],
    settings: &Settings,
) -> Option<Diag> {
    let holes: Vec<HoleType> = q.holes.iter().map(|(_, t)| holds_of(t, checked)).collect();
    let at = |start: usize, end: usize| place(q, sm, start, end);
    let mut first = None;
    for schema in schemas {
        let found = match check(&q.text, q.dialect, schema, &holes) {
            None => return None,
            Some(Err(p)) => {
                let table = &q.text[p.start..p.end];
                if p.msg.starts_with("there is no table") && settings.ignores(table) {
                    return None;
                }
                // (`value.to_int()` isn't for an enum.)
                let hole = q.text[..p.start].matches(HOLE).count();
                let value = q.holes.get(hole).filter(|_| table.contains(HOLE));
                let its_enum = value.and_then(|(_, t)| match t {
                    Type::Opt(x) | Type::List(x) => checked.texts(x).and(Some(&**x)),
                    t => checked.texts(t).and(Some(t)),
                });
                let help = match its_enum {
                    Some(_) if p.msg.contains("number") => IN_NUMBERS.to_string(),
                    Some(Type::Enum(eid)) => {
                        let case = checked.enums[*eid].cases[0];
                        let name = &checked.structs[case].name;
                        let short = name.rsplit('.').next().unwrap_or(name);
                        p.help.replace("?? \"\"", &format!("?? {short}"))
                    }
                    _ => p.help,
                };
                Some(Diag::new(p.msg, at(p.start, p.end)).help(help))
            }
            Some(Ok(None)) => None,
            Some(Ok(Some(gives))) => {
                let fills = checked.rows.get(&q.id);
                fills.and_then(|f| {
                    let item = match (&f.want, f.many) {
                        (Type::List(x), true) => &**x,
                        (Type::Opt(x), false) => &**x,
                        (t, _) => t,
                    };
                    fits(q, &gives, item, &f.defaults, checked, &at)
                })
            }
        };
        let Some(found) = found else { return None };
        first = first.or(Some(found));
    }
    first
}

/// Do the columns a query gives fill the type wanted?
fn fits(
    q: &Query,
    gives: &[Given],
    item: &Type,
    defaults: &[bool],
    checked: &Checked,
    at: &dyn Fn(usize, usize) -> Span,
) -> Option<Diag> {
    let (start, end) = (gives.first()?.start, gives.last()?.end);
    let sid = match item {
        Type::Struct(sid) if !checked.is_time(*sid) => *sid,
        t => {
            // One value: the only column.
            let [one] = gives else {
                return Some(
                    Diag::new(
                        format!(
                            "this query gives {} columns, where one value is wanted",
                            gives.len()
                        ),
                        at(start, end),
                    )
                    .help("ask for one column, or for a type of yours with a field for each"),
                );
            };
            return column_fits(q, one, t, None, checked, at);
        }
    };
    let ty = &checked.structs[sid];
    let short = ty.name.rsplit('.').next().unwrap_or(&ty.name);
    // (Of two with one name, `a.id` and `b.id`, a driver takes one of them:
    // it's fine when either is.)
    let named = |name: &str| -> Vec<&Given> {
        // (PostgreSQL alone gives `userName` without quotes as `username`.)
        let same = |g: &&Given| match &g.name {
            Some(n) if q.dialect == Dialect::Postgres => n == name,
            Some(n) => n.eq_ignore_ascii_case(name),
            None => false,
        };
        gives.iter().filter(same).collect()
    };
    let unknown = gives.iter().any(|g| g.name.is_none());
    for (i, (name, t)) in ty.fields.iter().enumerate() {
        match named(name)[..] {
            [first, ..] => {
                let field = format!("{short}.{name}");
                let fits = |g: &Given| column_fits(q, g, t, Some(&field), checked, at);
                if named(name).into_iter().all(|g| fits(g).is_some()) {
                    return fits(first);
                }
            }
            [] if unknown || defaults.get(i).copied().unwrap_or(false) => {}
            [] => {
                let names: Vec<&str> = gives.iter().filter_map(|g| g.name.as_deref()).collect();
                let help = match crate::check::did_you_mean(name, names.iter().copied()) {
                    Some(n) => format!("`{n}` is there: did you mean that? (`{n} as {name}` gives it the field's name)"),
                    None => format!("add it to the query, or give the field a default value. The query gives {}", names.join(", ")),
                };
                let from = gives.iter().find(|g| {
                    Some(g.name.as_deref())
                        == Some(crate::check::did_you_mean(name, names.iter().copied()))
                });
                let span = from.map_or(at(start, end), |g| at(g.start, g.end));
                return Some(
                    Diag::new(
                        format!("the query gives no column `{name}`, which `{short}.{name}` needs"),
                        span,
                    )
                    .help(help),
                );
            }
        }
    }
    None
}

/// Help for an enum that meets a column of numbers.
const IN_NUMBERS: &str = "an enum is a text in the database: make it a column of text, or write the number each case has there, like `High = \"2\"`";

/// Can the column `g` be read as a `t`?
fn column_fits(
    q: &Query,
    g: &Given,
    t: &Type,
    field: Option<&str>,
    checked: &Checked,
    at: &dyn Fn(usize, usize) -> Span,
) -> Option<Diag> {
    let (inner, optional) = match t {
        Type::Opt(x) => (&**x, true),
        t => (t, false),
    };
    // As the query writes it, unless it's a `*`.
    let written_sql = q.text[g.start..g.end].trim();
    let name = match &g.name {
        Some(n) if written_sql.contains(['*', HOLE, '\n']) => n.clone(),
        None if written_sql.contains([HOLE, '\n']) => "this column".into(),
        _ => written_sql.to_string(),
    };
    let goes = field.map_or("the value wanted here".to_string(), |f| format!("`{f}`"));
    // An enum in a column of numbers, where none of its texts is one.
    let number = matches!(g.holds, Some(Holds::Int | Holds::Float | Holds::Decimal));
    let texts = checked.texts(inner).unwrap_or(&[]);
    if number && !texts.is_empty() && !texts.iter().any(|t| is_number(t)) {
        return Some(
            Diag::new(
                format!("`{name}` holds a number, and {goes} {}", must_be(texts)),
                at(g.start, g.end),
            )
            .help(IN_NUMBERS),
        );
    }
    let holds = holds_of(inner, checked);
    if let (Some(has), Some((want, _))) = (g.holds, holds) {
        if !reads(q.dialect, has, want) {
            return Some(
                Diag::new(
                    format!(
                        "`{name}` holds {}, and {goes} is {}",
                        has.shown(),
                        want.shown()
                    ),
                    at(g.start, g.end),
                )
                .help("change the field's type, or turn the column into it in the query"),
            );
        }
    }
    if g.null == Some(true) && !optional {
        let f = field.and_then(|f| f.split('.').next_back());
        let help = match f {
            Some(f) => format!("make the field optional (`{f}: {}?`), or never let it be empty in the query: `coalesce({name}, ...) as {f}`", written(inner, checked)),
            None => "ask for an optional, like `String?`, or never let it be empty in the query with `coalesce`".into(),
        };
        return Some(
            Diag::new(
                format!("`{name}` can be empty (NULL), and {goes} must have a value"),
                at(g.start, g.end),
            )
            .help(help),
        );
    }
    None
}

fn written<'a>(t: &Type, checked: &'a Checked) -> &'a str {
    match t {
        Type::Enum(eid) => &checked.enums[*eid].name,
        Type::Str => "String",
        Type::Int => "Int",
        Type::Float => "Float",
        Type::Decimal => "Decimal",
        Type::Bool => "Bool",
        Type::Bytes => "Bytes",
        Type::Struct(_) => "time.Time",
        _ => "...",
    }
}

/// Can a column that holds `has` be read as `want`?
fn reads(dialect: Dialect, has: Holds, want: Holds) -> bool {
    use Holds::*;
    let lite = dialect == Dialect::Sqlite;
    match (has, want) {
        (Other, _) => true,
        // Anything has a text form, and bytes may be text.
        (_, Text) => true,
        (a, b) if a == b => true,
        (Int | Decimal, Float) | (Int | Float, Decimal) => true,
        // MySQL's and SQLite's booleans are numbers.
        (Int, Bool) | (Bool, Int | Float | Decimal) => dialect != Dialect::Postgres,
        // SQLite has five kinds of value: dates, decimals and JSON are text.
        (Text, Time | Decimal | Bytes) | (Int, Time) => lite,
        (Decimal | Float, Int) => lite,
        // JSON in a text column.
        (Text | Json | Array, Json) => true,
        (_, Bytes) => dialect == Dialect::MySql,
        _ => false,
    }
}

fn is_number(text: &str) -> bool {
    text.trim().parse::<f64>().is_ok()
}

/// What a BinX type holds, and whether it may be none.
fn holds_of(t: &Type, checked: &Checked) -> HoleType {
    Some((
        match t {
            Type::Opt(x) => return holds_of(x, checked).map(|(h, _)| (h, true)),
            Type::Str => Holds::Text,
            // Its text (enums.rs): `High = "2"` goes in a column of numbers.
            Type::Enum(_) => match checked.texts(t) {
                Some(texts) if !texts.iter().all(|t| is_number(t)) => Holds::Text,
                _ => return None,
            },
            Type::Int => Holds::Int,
            Type::Float => Holds::Float,
            Type::Decimal => Holds::Decimal,
            Type::Bool => Holds::Bool,
            Type::Bytes => Holds::Bytes,
            Type::Struct(sid) if checked.is_time(*sid) => Holds::Time,
            Type::List(_) | Type::Map(..) | Type::Struct(_) => Holds::Json,
            _ => return None,
        },
        false,
    ))
}

/// Where bytes `start..end` of the SQL are in the source: a text has
/// escapes, `{values}`, and, over several lines, spaces that aren't its own.
fn place(q: &Query, sm: &SourceMap, start: usize, end: usize) -> Span {
    let raw = sm.text(q.span);
    let quotes = if raw.starts_with("\"\"\"") { 3 } else { 1 };
    let (b, t) = (raw.as_bytes(), q.text.as_bytes());
    let mut i = quotes;
    let mut holes = q.holes.iter();
    let (mut from, mut to) = (None, None);
    for (n, c) in t.iter().enumerate() {
        // Up to the byte that gives this one.
        while i < b.len() && b[i] != *c && *c != HOLE as u8 && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if n == start {
            from = Some(i);
        }
        if n == end {
            to = Some(i);
            break;
        }
        if *c == HOLE as u8 {
            // Past `{city}`.
            let Some((span, _)) = holes.next() else { break };
            i = span.end - q.span.start;
            while i < b.len() && b[i] != b'}' {
                i += 1;
            }
            i += 1;
        } else if b.get(i) == Some(&b'\\') {
            i += 2;
        } else if b.get(i) == Some(c) {
            i += 1;
        } else {
            return q.span; // not as expected: the whole text
        }
    }
    let to = to.unwrap_or(i);
    match from {
        // Spaces before what comes next aren't part of it.
        Some(f) if f < to => {
            let end = f + raw.get(f..to).map_or(to - f, |s| s.trim_end().len());
            Span::new(q.span.start + f, q.span.start + end)
        }
        _ => q.span,
    }
}

//! The tables of a database, as its migrations or a schema file make them:
//! `create table`, `alter table`, `drop table` and the like, read in order.
//!
//! It never guesses. What it can't read makes a table `open` (it may have
//! columns not seen here), or the whole schema, and nothing is said about
//! those: a check that's wrong is worse than none.

use std::collections::BTreeMap;
use std::path::Path;

use crate::sql::{read, Dialect, Kind, Token};

/// What a column holds, as far as filling a type goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    Int,
    Float,
    Decimal,
    Bool,
    Text,
    Time,
    Bytes,
    Json,
    Array,
    /// A uuid, an interval, a type of the database's own...
    Other,
}

impl Holds {
    pub fn shown(self) -> &'static str {
        match self {
            Holds::Int => "a whole number",
            Holds::Float | Holds::Decimal => "a number",
            Holds::Bool => "true or false",
            Holds::Text => "text",
            Holds::Time => "a date",
            Holds::Bytes => "bytes",
            Holds::Json => "JSON",
            Holds::Array => "an array",
            Holds::Other => "something else",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub holds: Holds,
    /// It can be NULL.
    pub null: bool,
    /// It has a default, or the database makes it.
    pub made: bool,
    /// A key that SQLite or MySQL numbers by itself, also when it's given NULL.
    pub numbered: bool,
    /// A part of the primary key, which MySQL never lets be NULL again.
    pub key: bool,
    /// Worked out from the others (`as (price * qty)`): nobody gives it.
    pub computed: bool,
}

impl Column {
    /// An insert can leave it out.
    pub fn optional(&self) -> bool {
        self.null || self.made
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<Column>,
    /// It may have columns that aren't here.
    pub open: bool,
    /// A trigger may fill what an insert leaves out.
    pub trigger: bool,
    /// The file that made it.
    pub file: String,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|c| same(&c.name, name))
    }
}

/// Names don't tell capitals apart here (PostgreSQL does for quoted ones:
/// then two names look like one, and nothing is said).
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[derive(Clone, Debug, Default)]
pub struct Schema {
    /// By name, in lowercase; `billing.invoices` for one in a schema.
    pub tables: BTreeMap<String, Table>,
    /// There may be tables that aren't here.
    pub open: bool,
    /// Where it was read: `migrations/`.
    pub from: String,
    /// The columns of each index, by its name.
    pub indexes: BTreeMap<String, Vec<String>>,
}

impl Schema {
    /// Finds a table by its name, with or without its schema's.
    pub fn table(&self, name: &str) -> Option<&Table> {
        let name = name.to_lowercase();
        if let Some(t) = self.tables.get(&name) {
            return Some(t);
        }
        let last = name.rsplit('.').next().unwrap_or(&name);
        if last != name {
            // `public.orders`, created as `orders`.
            return self.tables.get(last);
        }
        let end = format!(".{name}");
        let mut all = self.tables.iter().filter(|(k, _)| k.ends_with(&end));
        all.next().map(|(_, t)| t)
    }

    /// Reads a folder of migrations, or one file with the whole schema.
    pub fn from_path(path: &Path, shown: &str) -> Result<Schema, String> {
        let read = |p: &Path| {
            std::fs::read_to_string(p).map_err(|e| format!("can't read {}: {e}", p.display()))
        };
        let mut files = Vec::new();
        if path.is_dir() {
            let all = std::fs::read_dir(path)
                .map_err(|e| format!("can't read the folder {}: {e}", path.display()))?;
            let mut names: Vec<String> = all
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".sql") && !n.ends_with(".down.sql"))
                .collect();
            names.sort_by_key(|n| (version(n), n.clone()));
            for n in names {
                files.push((format!("{shown}/{n}"), read(&path.join(&n))?));
            }
        } else {
            files.push((shown.to_string(), read(path)?));
        }
        let from = if path.is_dir() {
            format!("{shown}/")
        } else {
            shown.to_string()
        };
        Ok(Schema::from_files(&files, &from))
    }

    pub fn from_files(files: &[(String, String)], from: &str) -> Schema {
        let mut s = Schema {
            from: from.to_string(),
            ..Schema::default()
        };
        let ups: Vec<String> = files.iter().map(|(_, t)| up_part(t)).collect();
        let dialect = dialect_of(&ups.concat());
        for ((file, _), text) in files.iter().zip(&ups) {
            s.add(text, dialect, file);
        }
        s
    }

    fn add(&mut self, text: &str, dialect: Dialect, file: &str) {
        let toks = read(text, dialect);
        for statement in toks.split(|t| t.op(";")) {
            self.statement(statement, text, dialect, file);
        }
    }

    fn statement(&mut self, toks: &[Token], text: &str, dialect: Dialect, file: &str) {
        let Some(first) = toks.first() else { return };
        // SQLite takes a table's name in single quotes too, and its full text search writes
        // the tables of its own like that.
        let mut named = toks.to_vec();
        if first.is("create") || first.is("drop") {
            for k in 1..named.len() {
                let before = ["table", "exists"].iter().any(|w| toks[k - 1].is(w));
                if before && toks[k].kind == Kind::Text {
                    let name = text[toks[k].start..toks[k].end].trim_matches('\'');
                    named[k].kind = Kind::Name(name.replace("''", "'"));
                }
            }
        }
        let toks = &named[..];
        let Some(first) = toks.first() else { return };
        let mut c = Cursor { toks, at: 1 };
        if first.is("create") {
            self.create(&mut c, file);
        } else if first.is("alter") {
            // (`alter materialized view`, `alter foreign table`)
            let _ = c.eat("materialized") || c.eat("foreign");
            if c.eat("table") || c.eat("view") {
                self.alter(&mut c);
            }
        } else if first.is("select") || first.is("with") {
            // PostgreSQL's `select a into copy from t` makes the table `copy`.
            let Some(at) = toks.iter().position(|t| t.is("into")) else {
                return;
            };
            if toks[at - 1].is("insert") || toks[at - 1].is("merge") {
                return;
            }
            c.at = at + 1;
            for word in ["temporary", "temp", "unlogged", "table"] {
                c.eat(word);
            }
            if let Some(name) = c.table() {
                self.put(name, true, file);
            }
        } else if first.is("drop") {
            c.eat("materialized");
            if !(c.eat("table") || c.eat("view")) {
                return;
            }
            c.eat("if");
            c.eat("exists");
            while let Some(name) = c.table() {
                self.forget(&name);
                if !c.op(",") {
                    break;
                }
            }
        } else if first.is("rename") && c.eat("table") {
            while let Some(old) = c.table() {
                c.eat("to");
                let Some(new) = c.table() else { break };
                self.rename(&old, new);
                if !c.op(",") {
                    break;
                }
            }
        } else if first.is("do") {
            // Code that may do anything: what it names isn't known any more.
            for t in toks.iter().filter(|t| t.kind == Kind::Text) {
                let body = text[t.start..t.end].trim_matches('$');
                let words = read(body, dialect);
                if !words.iter().any(|w| w.is("table") || w.is("execute")) {
                    continue;
                }
                self.open = true;
                for w in words.iter().filter_map(|w| w.name()) {
                    if let Some(t) = self.tables.get_mut(&w.to_lowercase()) {
                        t.open = true;
                    }
                }
            }
        }
    }

    /// The table's name in `tables`.
    fn key(&self, name: &str) -> Option<String> {
        if self.tables.contains_key(name) {
            return Some(name.to_string());
        }
        let last = name.rsplit('.').next().unwrap_or(name);
        if last != name {
            return self.tables.contains_key(last).then(|| last.to_string());
        }
        // `shops`, made as `app.shops`: that one, when there's only one.
        let end = format!(".{name}");
        let mut all = self.tables.keys().filter(|k| k.ends_with(&end));
        match (all.next(), all.next()) {
            (Some(one), None) => Some(one.clone()),
            _ => None,
        }
    }

    /// `shops`, made in several schemas: which one a migration means can't be said.
    fn one_of_many(&mut self, name: &str) {
        let end = format!(".{name}");
        if !name.contains('.') && self.key(name).is_none() {
            let all = self.tables.iter_mut().filter(|(k, _)| k.ends_with(&end));
            all.for_each(|(_, t)| t.open = true);
        }
    }

    /// The table that a migration changes. Of `legacy.orders`, when only `orders` is known, it
    /// can't be said whether it's the same one: that one is open from here on.
    fn changes(&mut self, name: &str) -> Option<String> {
        self.one_of_many(name);
        let key = self.key(name)?;
        if key == name || !name.contains('.') {
            return Some(key);
        }
        self.tables.get_mut(&key).expect("a key").open = true;
        None
    }

    fn forget(&mut self, name: &str) {
        if let Some(k) = self.changes(name) {
            self.tables.remove(&k);
        }
    }

    fn rename(&mut self, old: &str, new: String) {
        if self.changes(old).is_none() {
            if let Some(t) = self.key(old).map(|k| self.tables[&k].clone()) {
                self.tables.insert(new, t);
            }
            return;
        }
        let Some(key) = self.key(old) else { return };
        if let Some(t) = self.tables.remove(&key) {
            self.tables.insert(in_its_schema(&key, new), t);
        }
    }

    fn create(&mut self, c: &mut Cursor, file: &str) {
        let mut open = false;
        loop {
            if c.eat("table") {
                break;
            }
            if c.eat("view") {
                c.if_not_exists();
                if let Some(name) = c.table() {
                    self.put(name, true, file);
                }
                return;
            }
            if c.eat("trigger") {
                // `create trigger x before insert on orders ...`
                while c.at < c.toks.len() && !c.eat("on") {
                    c.at += 1;
                }
                if let Some(k) = c.table().and_then(|n| self.key(&n)) {
                    self.tables.get_mut(&k).expect("a key").trigger = true;
                }
                return;
            }
            if c.eat("sequence") {
                // `select last_value from orders_seq`
                c.if_not_exists();
                if let Some(name) = c.table() {
                    self.put(name, true, file);
                }
                return;
            }
            if c.eat("index") {
                // `create unique index by_city on orders (city)`: a key may be made of it.
                c.eat("concurrently");
                c.if_not_exists();
                let Some(name) = c.table() else { return };
                while c.at < c.toks.len() && !c.op("(") {
                    c.at += 1;
                }
                let columns = c.items();
                let columns = columns.iter().filter_map(|i| i.first()?.name());
                let columns = columns.map(str::to_string).collect();
                self.indexes.insert(name, columns);
                return;
            }
            // MySQL's `algorithm=merge definer='shop'@'%' sql security definer view ...`.
            if c.eat("algorithm") || c.eat("definer") {
                let goes_on = ["definer", "sql", "view", "trigger", "table"];
                while c.peek().is_some_and(|t| !goes_on.iter().any(|w| t.is(w))) {
                    c.at += 1;
                }
                continue;
            }
            if c.eat("sql") {
                c.eat("security");
                let _ = c.eat("definer") || c.eat("invoker");
                continue;
            }
            open |= c.peek().is_some_and(|t| t.is("virtual"));
            let before = [
                "or",
                "replace",
                "temp",
                "temporary",
                "global",
                "local",
                "unlogged",
                "foreign",
                "virtual",
                "materialized",
                "recursive",
                "constraint",
                "unique",
            ];
            if !before.iter().any(|w| c.eat(w)) {
                return;
            }
        }
        let known = c.if_not_exists();
        let Some(name) = c.table() else { return };
        if known && self.tables.contains_key(&name) {
            return;
        }
        if c.eat("partition") && c.eat("of") || c.eat("like") {
            let like = c.table().and_then(|n| self.table(&n).cloned());
            match like {
                Some(t) => {
                    self.tables.insert(name, t);
                }
                None => self.put(name, true, file),
            }
            return;
        }
        if open || !c.op("(") {
            self.put(name, true, file);
            return;
        }
        let mut t = Table {
            file: file.to_string(),
            ..Table::default()
        };
        for item in c.items() {
            self.item(&mut t, item);
        }
        // `inherits (other)`, `as select ...`, MySQL's `select ...` alone: columns from elsewhere.
        let elsewhere = ["inherits", "as", "select"];
        t.open |= c.rest().iter().any(|t| elsewhere.iter().any(|w| t.is(w)));
        self.tables.insert(name, t);
    }

    fn put(&mut self, name: String, open: bool, file: &str) {
        let t = Table {
            open,
            file: file.to_string(),
            ..Table::default()
        };
        self.tables.insert(name, t);
    }

    /// One item of `create table x (...)`: a column, or a rule about some.
    fn item(&self, t: &mut Table, item: &[Token]) {
        let Some(first) = item.first() else { return };
        if first.is("like") {
            let other = Cursor { toks: item, at: 1 }.table();
            match other.and_then(|n| self.table(&n)) {
                Some(o) => {
                    t.columns.extend(o.columns.iter().cloned());
                    t.open |= o.open;
                }
                None => t.open = true,
            }
            return;
        }
        if !is_rule(item) {
            match column(item) {
                Some(col) => t.columns.push(col),
                None => t.open = true,
            }
            return;
        }
        // `constraint always not null a` (PostgreSQL 18).
        let words = match first.is("constraint") {
            true => item.get(2..).unwrap_or_default(),
            false => item,
        };
        if let [not, null, name, ..] = words {
            if not.is("not") && null.is("null") {
                let name = name.name().unwrap_or_default();
                if let Some(c) = t.columns.iter_mut().find(|c| same(&c.name, name)) {
                    c.null = false;
                }
                return;
            }
        }
        // `primary key (a, b)`: never NULL.
        let Some(at) = item
            .windows(2)
            .position(|w| w[0].is("primary") && w[1].is("key"))
        else {
            return;
        };
        // `(id desc)`, `(id autoincrement)`, `(a, b)`: the first word of each.
        let mut names: Vec<&str> = Vec::new();
        let mut depth = 0;
        for (k, t) in item.iter().enumerate().skip(at + 2) {
            if t.op("(") {
                depth += 1;
            } else if t.op(")") {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            let begins = depth == 1 && (item[k - 1].op("(") || item[k - 1].op(","));
            names.extend(t.name().filter(|_| begins));
        }
        // PostgreSQL's `primary key using index orders_idx`.
        let index = match &item[at + 2..] {
            [using, index, name, ..] if using.is("using") && index.is("index") => name.name(),
            _ => None,
        };
        if let Some(index) = index {
            match self.indexes.get(&index.to_lowercase()) {
                Some(columns) => names.extend(columns.iter().map(String::as_str)),
                None => t.open = true,
            }
        }
        for n in &names {
            if let Some(c) = t.columns.iter_mut().find(|c| same(&c.name, n)) {
                c.null = false;
                c.key = true;
                // SQLite numbers a key that's one integer by itself.
                c.numbered |= names.len() == 1 && c.holds == Holds::Int;
                c.made |= c.numbered;
            }
        }
    }

    fn alter(&mut self, c: &mut Cursor) {
        c.eat("if");
        c.eat("exists");
        c.eat("only");
        let Some(key) = c.table().and_then(|n| self.changes(&n)) else {
            return;
        };
        let mut new_name = None;
        let mut t = self.tables.remove(&key).expect("a key");
        for action in split(c.rest()) {
            let mut a = Cursor {
                toks: action,
                at: 0,
            };
            if a.eat("add") {
                let whole = a.eat("column");
                a.if_not_exists();
                if a.op("(") {
                    for item in a.items() {
                        self.item(&mut t, item);
                    }
                } else if whole || !is_rule(a.rest()) {
                    match column(a.rest()) {
                        Some(col) if t.column(&col.name).is_none() => t.columns.push(col),
                        Some(_) => {}
                        None => t.open = true,
                    }
                } else {
                    self.item(&mut t, a.rest());
                }
            } else if a.eat("drop") {
                let whole = a.eat("column");
                a.eat("if");
                a.eat("exists");
                let rules = ["constraint", "index", "primary", "foreign", "key", "check"];
                // `drop key` alone is a column with that name; MySQL's index has one after it.
                let more = a.toks.get(a.at + 1);
                let named = more.is_some_and(|t| !t.is("cascade") && !t.is("restrict"));
                if !whole && named && a.peek().is_some_and(|x| rules.iter().any(|r| x.is(r))) {
                    continue;
                }
                match a.name() {
                    Some(n) => t.columns.retain(|c| !same(&c.name, &n)),
                    None => t.open = true,
                }
            } else if a.eat("rename") {
                // (MySQL leaves `to` out as it likes.)
                let alone = a.rest().len() == 1 || a.rest().get(1).is_some_and(|t| t.op("."));
                if a.eat("to") || a.eat("as") || alone {
                    new_name = a.table();
                    continue;
                }
                // (`rename key to slug`: a column. `rename key a to b`: MySQL's index.)
                let column =
                    a.toks.get(a.at + 1).is_some_and(|t| t.is("to")) && a.toks.len() == a.at + 3;
                if !column && (a.eat("index") || a.eat("key") || a.eat("constraint")) {
                    continue;
                }
                a.eat("column");
                let old = a.name();
                a.eat("to");
                match (old, a.name()) {
                    (Some(old), Some(new)) => {
                        for c in t.columns.iter_mut().filter(|c| same(&c.name, &old)) {
                            c.name = new.clone();
                        }
                    }
                    _ => t.open = true,
                }
            } else if a.eat("alter") {
                a.eat("column");
                let name = a.name();
                let Some(col) = name.and_then(|n| t.columns.iter_mut().find(|c| same(&c.name, &n)))
                else {
                    continue;
                };
                let rest = a.rest();
                let has = |words: &[&str]| {
                    rest.windows(words.len())
                        .any(|w| w.iter().zip(words).all(|(t, x)| t.is(x)))
                };
                if has(&["set", "not", "null"]) {
                    col.null = false;
                } else if has(&["drop", "not", "null"]) {
                    col.null = true;
                } else if has(&["set", "default"]) || has(&["add", "generated"]) {
                    col.made = true;
                } else if has(&["drop", "default"]) {
                    col.made = false;
                } else if let Some(at) = rest.iter().position(|t| t.is("type")) {
                    col.holds = holds(&rest[at + 1..]);
                }
            } else if a.eat("modify") || a.peek().is_some_and(|t| t.is("change")) {
                let old = if a.eat("change") {
                    a.eat("column");
                    a.name()
                } else {
                    a.eat("column");
                    a.peek().and_then(|t| t.name()).map(str::to_string)
                };
                let place = old.and_then(|o| t.columns.iter().position(|c| same(&c.name, &o)));
                match (place, column(a.rest())) {
                    (Some(i), Some(mut col)) => {
                        // What a key is stays, though it isn't said again.
                        if t.columns[i].key {
                            col.key = true;
                            col.null = false;
                            col.numbered |= col.holds == Holds::Int && t.columns[i].numbered;
                        }
                        t.columns[i] = col;
                    }
                    _ => t.open = true,
                }
            }
            // (`owner to`, `enable trigger`, `engine = ...`: not columns.)
        }
        let name = new_name.map_or(key.clone(), |new| in_its_schema(&key, new));
        self.tables.insert(name, t);
    }
}

/// A number at the start of a migration's name: 0002 before 0010, 9 before 10.
fn version(name: &str) -> u128 {
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    name[..digits].parse().unwrap_or(u128::MAX)
}

/// The part of a migration that applies it. The marks are migrate's, goose's, dbmate's and
/// sql-migrate's: `-- migrate: down`, `-- +goose Down`, `-- migrate:down transaction:false`,
/// `-- +migrate Down notransaction`.
fn up_part(text: &str) -> String {
    let mut up = true;
    let mut out = String::new();
    for line in text.lines() {
        let l = line.trim().to_lowercase();
        if let Some(mark) = l.strip_prefix("--") {
            let mark = mark.trim();
            let mark = mark
                .strip_prefix("migrate:")
                .or(mark.strip_prefix("+goose"))
                .or(mark.strip_prefix("+migrate"));
            let mut words = mark.unwrap_or_default().split_whitespace();
            let way = words.next();
            // (`-- migrate: down below, the other tables` is a remark.)
            let options = words.all(|w| w.contains(':') || w == "notransaction");
            match way.filter(|_| options) {
                Some("up") => up = true,
                Some("down") => up = false,
                _ => {}
            }
        }
        if up {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// The name of the table `key` once it's renamed: it stays in its schema.
fn in_its_schema(key: &str, new: String) -> String {
    match key.rsplit_once('.') {
        Some((schema, _)) if !new.contains('.') => format!("{schema}.{new}"),
        _ => new,
    }
}

/// Is a name written `"like this"`? For MySQL that's a text, which stands elsewhere:
/// `default "a"`, `enum("a", "b")`.
fn in_double_quotes(code: &str) -> bool {
    let of_a_name = [
        "table",
        "exists",
        "to",
        "references",
        "into",
        "on",
        "index",
        "column",
        "add",
        "update",
        "join",
        "view",
        "trigger",
        "constraint",
    ];
    // (Every second piece is inside quotes.)
    let pieces: Vec<&str> = code.split('"').collect();
    (1..pieces.len().saturating_sub(1)).step_by(2).any(|k| {
        let before = pieces[k - 1].trim_end();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let last = &before[before.trim_end_matches(word).len()..];
        // `("id" integer`
        let first = before.ends_with('(') || before.ends_with(',');
        let typed = pieces[k + 1].trim_start() != pieces[k + 1]
            && pieces[k + 1]
                .trim_start()
                .starts_with(|c: char| c.is_alphabetic());
        // (MySQL's `to "ana"@"localhost"`)
        of_a_name.contains(&last) && !pieces[k + 1].starts_with('@') || first && typed
    })
}

/// Which database's SQL it is, for how texts and names are quoted.
fn dialect_of(text: &str) -> Dialect {
    let t = only_code(&text.to_lowercase());
    if t.contains("auto_increment") || t.contains("engine=") {
        Dialect::MySql
    } else if t.contains("autoincrement") || t.contains("without rowid") || in_brackets(&t) {
        Dialect::Sqlite
    } else if t.contains('`') {
        // SQLite takes names in both quotes; for MySQL, `"a"` is a text.
        if in_double_quotes(&t) {
            Dialect::Sqlite
        } else {
            Dialect::MySql
        }
    } else {
        Dialect::Postgres
    }
}

/// Is a table or a column written `[like this]`? SQLite takes that; for PostgreSQL, `[`
/// belongs to lists (`text[]`, `array[a, b]`).
fn in_brackets(code: &str) -> bool {
    let name = |rest: &str| rest.starts_with(|c: char| c.is_alphabetic() || c == '_');
    let lists = code.contains("array");
    code.match_indices('[').any(|(at, _)| {
        let before = code[..at].trim_end();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let last = &before[before.trim_end_matches(word).len()..];
        let of_a_table = [
            "table",
            "exists",
            "into",
            "update",
            "on",
            "references",
            "to",
            "column",
            "add",
            "drop",
            "from",
            "join",
            "rename",
            "select",
            "index",
            "view",
            "trigger",
        ]
        .contains(&last);
        let first = before.ends_with('(') || before.ends_with(',');
        name(&code[at + 1..]) && (of_a_table || (first && !lists))
    })
}

/// The SQL without its comments and its texts.
fn only_code(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = ["--", "/*", "'"].iter().filter_map(|w| rest.find(w)).min() {
        out.push_str(&rest[..at]);
        let (skip, end) = match &rest[at..at + 1] {
            "-" => (2, "\n"),
            "/" => (2, "*/"),
            _ => (1, "'"),
        };
        let inside = &rest[at + skip..];
        rest = match inside.find(end) {
            Some(n) => &inside[n + end.len()..],
            None => "",
        };
        out.push(' ');
    }
    out.push_str(rest);
    out
}

struct Cursor<'a> {
    toks: &'a [Token],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.toks.get(self.at)
    }

    fn rest(&self) -> &'a [Token] {
        &self.toks[self.at.min(self.toks.len())..]
    }

    fn eat(&mut self, word: &str) -> bool {
        let yes = self.peek().is_some_and(|t| t.is(word));
        self.at += usize::from(yes);
        yes
    }

    fn op(&mut self, op: &str) -> bool {
        let yes = self.peek().is_some_and(|t| t.op(op));
        self.at += usize::from(yes);
        yes
    }

    fn if_not_exists(&mut self) -> bool {
        self.eat("if") && self.eat("not") && self.eat("exists")
    }

    fn name(&mut self) -> Option<String> {
        let n = self.peek()?.name()?.to_string();
        self.at += 1;
        Some(n)
    }

    /// `orders`, `billing.invoices`, in lowercase; `public.` and SQLite's `main.`
    /// left out.
    fn table(&mut self) -> Option<String> {
        let mut n = self.name()?;
        while self.op(".") {
            n = format!("{n}.{}", self.name()?);
        }
        let n = n.to_lowercase();
        let own = ["public.", "main."].iter().find_map(|s| n.strip_prefix(s));
        Some(own.map(str::to_string).unwrap_or(n))
    }

    /// The items up to the `)` that closes the `(` just read.
    fn items(&mut self) -> Vec<&'a [Token]> {
        let from = self.at;
        let mut deep = 1;
        while let Some(t) = self.peek() {
            deep += i32::from(t.op("(")) - i32::from(t.op(")"));
            if deep == 0 {
                break;
            }
            self.at += 1;
        }
        let inside = &self.toks[from..self.at];
        self.at += 1;
        split(inside)
    }
}

/// Split at the commas that aren't inside parentheses.
fn split(toks: &[Token]) -> Vec<&[Token]> {
    let mut deep = 0;
    toks.split(|t| {
        deep += i32::from(t.op("(")) - i32::from(t.op(")"));
        deep == 0 && t.op(",")
    })
    .collect()
}

/// Is this item a rule (`primary key (id)`), not a column?
fn is_rule(item: &[Token]) -> bool {
    let Some(first) = item.first() else {
        return false;
    };
    // `key text`, `index int`: columns with those names; `key by_city (city)`
    // is MySQL's index.
    // (`key text check (length(key) < 9)` is a column all the same.)
    let mut at = 1;
    if first.is("fulltext") || first.is("spatial") {
        at += usize::from(item.get(1).is_some_and(|t| t.is("key") || t.is("index")));
    }
    at += usize::from(item.get(at).is_some_and(|t| t.name().is_some()));
    if item.get(at).is_some_and(|t| t.is("using")) {
        at += 2;
    }
    let lists_columns = item.get(at).is_some_and(|t| t.op("("))
        && item
            .get(at + 1)
            .is_some_and(|t| t.op("(") || t.name().is_some());
    // `period for system_time (...)`, `exclude using gist (...)`; else they are columns.
    let next = |words: &[&str]| {
        item.get(1)
            .is_some_and(|t| t.op("(") || words.iter().any(|w| t.is(w)))
    };
    let rules = ["constraint", "foreign", "unique", "check"];
    rules.iter().any(|r| first.is(r))
        || (first.is("not") && next(&["null"]))
        || (first.is("period") && next(&["for"]))
        || (first.is("exclude") && next(&["using"]))
        || (first.is("primary") && item.get(1).is_some_and(|t| t.is("key")))
        || (["key", "index", "fulltext", "spatial"]
            .iter()
            .any(|r| first.is(r))
            && lists_columns)
}

/// `city varchar(100) not null default 'Laval'`.
fn column(toks: &[Token]) -> Option<Column> {
    let name = toks.first()?.name()?.to_string();
    let rest = &toks[1..];
    // The type, up to the first word that says something else.
    let after = [
        "not",
        "null",
        "default",
        "primary",
        "unique",
        "references",
        "check",
        "constraint",
        "generated",
        "auto_increment",
        "autoincrement",
        "collate",
        "comment",
        "on",
        "as",
        "identity",
        "key",
        "visible",
        "invisible",
        "first",
        "after",
        "virtual",
        "stored",
    ];
    let end = rest
        .iter()
        .position(|t| after.iter().any(|w| t.is(w)))
        .unwrap_or(rest.len());
    let kind = &rest[..end];
    let rules = &rest[end..];
    // (Not the words in a condition: `check (tel is not null or mail is not null)`.)
    let mut depth = 0;
    let mut own: Vec<&Token> = Vec::new();
    for t in rules {
        depth -= i32::from(t.op(")"));
        if depth == 0 {
            own.push(t);
        }
        depth += i32::from(t.op("("));
    }
    let has = |words: &[&str]| {
        own.windows(words.len())
            .any(|w| w.iter().zip(words).all(|(t, x)| t.is(x)))
    };
    let serial = kind
        .first()
        .and_then(|t| t.name())
        .is_some_and(|n| n.contains("serial"));
    let primary = has(&["primary", "key"]);
    let null = !(serial || primary || has(&["not", "null"]));
    let made = [
        "default",
        "generated",
        "auto_increment",
        "autoincrement",
        "identity",
        "as",
    ];
    // SQLite numbers an `integer primary key` by itself.
    let numbered = primary && kind.len() == 1 && kind[0].is("integer");
    Some(Column {
        name,
        holds: holds(kind),
        null,
        key: primary,
        made: serial || numbered || made.iter().any(|w| has(&[w])),
        numbered: (primary && holds(kind) == Holds::Int)
            || has(&["auto_increment"])
            || has(&["autoincrement"]),
        computed: rules.windows(2).any(|w| w[0].is("as") && w[1].op("(")),
    })
}

/// What a type written in SQL holds.
fn holds(kind: &[Token]) -> Holds {
    if kind.iter().any(|t| t.op("[")) || kind.iter().any(|t| t.is("array")) {
        return Holds::Array;
    }
    let Some(word) = kind.first().and_then(|t| t.name()) else {
        return Holds::Other;
    };
    let one = kind.get(1).is_some_and(|t| t.op("(")) && {
        let t = kind.get(2);
        t.is_some_and(|t| t.kind == Kind::Number && t.end - t.start == 1)
    };
    match word {
        // (MySQL's boolean; a tinyint(1) is one too, and so may a (4) not be.)
        "tinyint" if one => Holds::Bool,
        "int" | "integer" | "smallint" | "bigint" | "tinyint" | "mediumint" | "int2" | "int4"
        | "int8" | "serial" | "bigserial" | "smallserial" | "serial4" | "serial8" | "year" => {
            Holds::Int
        }
        "real" | "float" | "double" | "float4" | "float8" => Holds::Float,
        "numeric" | "decimal" | "dec" => Holds::Decimal,
        "boolean" | "bool" => Holds::Bool,
        "text" | "varchar" | "char" | "character" | "nvarchar" | "nchar" | "bpchar" | "citext"
        | "clob" | "tinytext" | "mediumtext" | "longtext" | "enum" | "set" => Holds::Text,
        "timestamp" | "timestamptz" | "datetime" | "date" => Holds::Time,
        "bytea" | "blob" | "tinyblob" | "mediumblob" | "longblob" | "binary" | "varbinary" => {
            Holds::Bytes
        }
        "json" | "jsonb" => Holds::Json,
        _ => Holds::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(files: &[&str]) -> Schema {
        let named: Vec<(String, String)> = files
            .iter()
            .enumerate()
            .map(|(i, t)| (format!("m/{i}.sql"), t.to_string()))
            .collect();
        Schema::from_files(&named, "m")
    }

    #[test]
    fn a_renamed_table_stays_in_its_schema() {
        let s = schema(&[
            "create table purchases (b int not null); create table app.orders (a int not null)",
            "alter table app.orders rename to purchases",
        ]);
        assert_eq!(shown(&s, "purchases"), "b:Int!");
        assert_eq!(shown(&s, "app.purchases"), "a:Int!");
    }

    /// `id:Int! name:Text? ...`: `!` for never NULL, `+` for one an insert
    /// can leave out.
    fn shown(s: &Schema, table: &str) -> String {
        let t = s.table(table).unwrap_or_else(|| panic!("no {table}"));
        let mut out: Vec<String> = t
            .columns
            .iter()
            .map(|c| {
                let null = if c.null { "?" } else { "!" };
                let more = if c.made { "+" } else { "" };
                format!("{}:{:?}{null}{more}", c.name, c.holds)
            })
            .collect();
        if t.open {
            out.push("open".into());
        }
        out.join(" ")
    }

    #[test]
    fn a_table_of_each_database() {
        let s = schema(&["create table if not exists public.orders (
            id bigserial primary key, city varchar(100) not null default 'Laval, QC',
            total numeric(12, 2) not null, paid boolean, at timestamp with time zone not null default now(),
            tags text[], data jsonb, key text, who uuid not null, photo bytea, rate double precision,
            constraint positive check (total > 0), foreign key (who) references people (id), unique (city));"]);
        assert_eq!(
            shown(&s, "orders"),
            "id:Int!+ city:Text!+ total:Decimal! paid:Bool? at:Time!+ tags:Array? data:Json? key:Text? who:Other! photo:Bytes? rate:Float?"
        );
        let s = schema(&["CREATE TABLE `orders` (`id` int unsigned NOT NULL AUTO_INCREMENT, `paid` tinyint(1) NOT NULL,
            n tinyint(4), kind enum('a','b') not null, PRIMARY KEY (`id`), KEY `by_kind` (`kind`)) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;"]);
        assert_eq!(
            shown(&s, "Orders"),
            "id:Int!+ paid:Bool! n:Bool? kind:Text!"
        );
        let s = schema(&["create table t (id integer primary key autoincrement, anything, d datetime not null) strict"]);
        assert_eq!(shown(&s, "t"), "id:Int!+ anything:Other? d:Time!");
        let s =
            schema(&["create table t (id integer primary key, a int, b int, primary key (a, b))"]);
        assert_eq!(shown(&s, "t"), "id:Int!+ a:Int! b:Int!");
    }

    #[test]
    fn tables_change() {
        let s = schema(&[
            "create table a (id int primary key, x text, y int not null, z int);",
            "alter table a add column b text not null default 'x', add c int, add constraint q unique (b), drop column z;
             alter table a rename column x to w; alter table a alter column w set not null, alter column y drop not null;
             alter table a alter column c type numeric(5, 2), alter w set default 'a';",
            "alter table if exists only a rename to b; create table gone (id int); drop table if exists gone, nothing cascade;",
        ]);
        assert_eq!(
            shown(&s, "b"),
            "id:Int! w:Text!+ y:Int? b:Text!+ c:Decimal?"
        );
        assert!(s.table("a").is_none() && s.table("gone").is_none());
        let s = schema(&[
            "create table a (id int, n int not null default 1) engine=InnoDB;",
            "alter table a modify column id bigint not null auto_increment, change n count int not null, add (p int, q text), add index (p), drop index p, drop primary key;",
            "rename table a to b; alter table b rename index x to y, engine = InnoDB; alter table b alter column count drop default",
        ]);
        assert_eq!(shown(&s, "b"), "id:Int!+ count:Int! p:Int? q:Text?");
    }

    #[test]
    fn columns_called_key_and_index() {
        let s = schema(&[
            "create table t (id int not null, key text, index int, k int);
            create table u (id int not null, key text not null, index int not null);
            alter table t rename key to slug, rename index to pos;
            alter table u drop key, drop index cascade;",
        ]);
        assert_eq!(shown(&s, "t"), "id:Int! slug:Text? pos:Int? k:Int?");
        assert_eq!(shown(&s, "u"), "id:Int!");
        // MySQL's indexes.
        let s = schema(&["create table t (id int not null, a int, key a (a)) engine=InnoDB;
            alter table t rename key a to b; alter table t rename index b to a, drop key a, drop index if exists c;"]);
        assert_eq!(shown(&s, "t"), "id:Int! a:Int?");
    }

    #[test]
    fn names_in_brackets() {
        for text in [
            "create table [pages] (id int not null, [key] text)",
            "create table if not exists [pages] (id int not null, key text)",
            "create table pages (\n  [id] int not null,\n  [key] text\n)",
            "create table old (id int not null, key text); alter table old rename to [pages]",
            "create table pages (id int not null, a text); alter table pages rename column a to [key]",
            "create table pages (id int not null); alter table pages add column [key] text",
            "create table pages (id int not null, key text, a int); alter table pages drop column [a]",
        ] {
            assert_eq!(
                shown(&schema(&[text]), "pages"),
                "id:Int! key:Text?",
                "{text}"
            );
        }
        let s = schema(&["create table t (tags text[] not null, n int [3], b int check (b = any (array[c, d])), a text default ('[x')); update t set b = (array [b, n])[1]"]);
        assert_eq!(shown(&s, "t"), "tags:Array! n:Array? b:Int? a:Text?+");
    }

    /// Tables made or renamed in other ways than `create table` and `alter table`.
    #[test]
    fn tables_from_elsewhere() {
        let s = schema(&[
            "create table t (a int, b int); create view v as select a from t;
            create materialized view m as select a from t; create foreign table f (a int) server s;
            alter view v rename to w; alter materialized view m rename to n;
            alter foreign table f add column b text; alter foreign table f rename to g;
            alter index i rename to j; alter sequence t rename to z;
            select a into u from t; with x as (select 1) select * into temp table y from x;
            with x as (select 1) insert into t select * from x;
            alter table t add constraint always not null a, add not null b;",
        ]);
        for name in ["w", "n", "u", "y"] {
            assert_eq!(shown(&s, name), "open", "{name}");
        }
        assert_eq!(shown(&s, "g"), "a:Int? b:Text?");
        assert_eq!(shown(&s, "t"), "a:Int! b:Int!");
        assert!(s.table("v").is_none() && s.table("f").is_none());
        let s = schema(&[
            "create table t (a int) engine=InnoDB; create table u (b int) select a from t;",
        ]);
        assert_eq!(shown(&s, "u"), "b:Int? open");
    }

    /// Each of these was lost or misread, and right queries were refused.
    #[test]
    fn columns_with_odd_names_and_keys() {
        let s = schema(&["create table plans (id int not null, period text, exclude int, key text check (length(key) < 100), \"index\" int);
            create table k (a int, key by_a (a), key (a), fulltext key f (a), index i using btree (a), key e ((lower(a))), period for system_time (a, a), exclude using gist (a with =));
            create table n (id integer, name text not null, primary key (id autoincrement));
            create table d (id integer, primary key (id desc));
            create table two (a integer, b integer, primary key (a, b desc));
            create table g (name text, size int as (length(name)) stored, n int generated always as identity)"]);
        assert_eq!(
            shown(&s, "plans"),
            "id:Int! period:Text? exclude:Int? key:Text? index:Int?"
        );
        assert_eq!(shown(&s, "k"), "a:Int?");
        assert_eq!(shown(&s, "n"), "id:Int!+ name:Text!");
        assert_eq!(shown(&s, "d"), "id:Int!+");
        assert_eq!(shown(&s, "two"), "a:Int! b:Int!");
        // The words of a condition aren't the column's own rules.
        let s2 = schema(&["create table contact (id integer primary key, tel text check (tel is not null or mail is not null), mail text check (mail <> 'default') default 'x' not null, n int check ((n) in (select 1 as one)))"]);
        assert_eq!(
            shown(&s2, "contact"),
            "id:Int!+ tel:Text? mail:Text!+ n:Int?"
        );
        let computed = |c: &Column| c.computed;
        let all: Vec<bool> = s.table("g").unwrap().columns.iter().map(computed).collect();
        assert_eq!(all, [false, true, false]);
        for (text, want) in [
            ("-- a `b`\ncreate table \"c\" (x int)", Dialect::Postgres),
            ("/* `b` */ insert into c values ('`')", Dialect::Postgres),
            (
                "create table \"a\" (x int); create table `b` (x int)",
                Dialect::Sqlite,
            ),
            ("create table `b` (x text default \"c\")", Dialect::MySql),
            ("-- never ends `", Dialect::Postgres),
            (
                "create table `a` (x int); alter table a rename to \"b\"",
                Dialect::Sqlite,
            ),
            (
                "create table b (\"id\" int, c text); drop table `a`",
                Dialect::Sqlite,
            ),
            (
                "create table `b` (x enum(\"c\", \"d\") default \"c\" comment \"e\")",
                Dialect::MySql,
            ),
            ("grant all on `b` to \"ana\"@\"localhost\"", Dialect::MySql),
        ] {
            assert_eq!(dialect_of(text), want, "{text}");
        }
    }

    #[test]
    fn what_isnt_known_is_open() {
        let s = schema(&["create table a as select 1; create view v as select 2; create virtual table f using fts5(x);
            create table child (x int) inherits (a); create table b (id int, like a); create table c (like nothing);
            create table d (id int); create table e (like d); create table p partition of d for values in (1);
            create table g like nowhere; create trigger t before insert on d for each row execute function f();
            create index i on d (id); create or replace materialized view m as select 1; create table h (, 1);
            alter table d rename; alter table nope add x int; insert into d values (1)"]);
        for t in ["a", "v", "f", "child", "b", "c", "g", "m"] {
            assert!(s.table(t).unwrap().open, "{t}");
        }
        assert_eq!(shown(&s, "e"), "id:Int?");
        assert_eq!(shown(&s, "p"), "id:Int?");
        assert!(s.table("d").unwrap().trigger && s.table("d").unwrap().open);
        assert!(!s.open);
        let s = schema(&["create table a (id int); create table b (id int);
            do $$ begin alter table a add column n int; end $$; do $$ begin perform 1; end $$;"]);
        assert!(s.open && s.table("a").unwrap().open && !s.table("b").unwrap().open);
    }

    #[test]
    fn only_the_way_up_counts() {
        for (up, down) in [
            ("-- migrate: up", "-- migrate: down"),
            ("-- migrate:up", "-- migrate:down"),
            ("-- +goose Up", "-- +goose Down"),
            ("-- +migrate Up", "-- +migrate Down"),
            (
                "-- migrate:up transaction:false",
                "-- migrate:down transaction:false",
            ),
            (
                "-- +migrate Up notransaction",
                "-- +migrate Down notransaction",
            ),
        ] {
            let s = schema(&[&format!(
                "{up}\ncreate table a (id int);\n{down}\ndrop table a;"
            )]);
            assert_eq!(shown(&s, "a"), "id:Int?");
        }
    }

    #[test]
    fn names_with_a_schema() {
        let s = schema(&["create table billing.invoices (id int); create table orders (id int);"]);
        assert!(s.table("invoices").is_some() && s.table("billing.invoices").is_some());
        assert!(s.table("public.orders").is_some() && s.table("nope.nope").is_none());

        // One of another schema isn't this one: `orders` lost its column, or went.
        let orders = "create table orders (id int not null, city text);";
        for change in [
            "drop table if exists legacy.orders",
            "alter table if exists legacy.orders drop column city",
            "alter table legacy.orders rename to old_orders",
        ] {
            let s = schema(&[orders, change]);
            assert_eq!(shown(&s, "orders"), "id:Int! city:Text? open", "{change}");
        }
        let s = schema(&[orders, "drop table orders"]);
        assert!(s.table("orders").is_none());

        // Made with its schema's name, and changed without it.
        for own in ["main", "app"] {
            let made = format!("create table {own}.shops (id int not null)");
            let s = schema(&[&made, "alter table shops add city text"]);
            assert_eq!(shown(&s, "shops"), "id:Int! city:Text?", "{own}");
            assert_eq!(shown(&s, &format!("{own}.shops")), "id:Int! city:Text?");
            let s = schema(&[&made, "drop table shops"]);
            assert!(s.table("shops").is_none(), "{own}");
            let s = schema(&[&made, "alter table shops rename to stores"]);
            assert!(s.table("shops").is_none() && s.table("stores").is_some());
            assert!(s.table(&format!("{own}.stores")).is_some(), "{own}");
        }
        // In two schemas: which one is meant can't be said.
        let two = "create table a.shops (id int not null); create table b.shops (id int not null)";
        let s = schema(&[two, "alter table shops add city text"]);
        assert_eq!(shown(&s, "a.shops"), "id:Int! open");
        assert_eq!(shown(&s, "b.shops"), "id:Int! open");
    }

    /// Right programs didn't build: each of these was read as something else, or not at all.
    #[test]
    fn what_dumps_and_mysql_write() {
        let s = schema(&[
            "create table `orders` (`id` int not null auto_increment, `n` int, primary key (`id`));
            /*!50001 CREATE ALGORITHM=UNDEFINED */
            /*!50013 DEFINER=`shop`@`%` SQL SECURITY DEFINER */
            /*!50001 VIEW `big_orders` AS select `orders`.`id` AS `id` from `orders` */;
            create algorithm = merge definer = current_user view plain as select 1;",
        ]);
        assert!(s.table("big_orders").unwrap().open && s.table("plain").unwrap().open);

        // A key is never NULL, though the change doesn't say so.
        for (change, now) in [
            ("modify id bigint auto_increment", "id:Int!+ n:Int?"),
            ("change id id bigint auto_increment", "id:Int!+ n:Int?"),
            ("change id num bigint", "num:Int! n:Int?"),
            ("modify n bigint", "id:Int!+ n:Int?"),
        ] {
            let s = schema(&[
                "create table `t` (id int not null auto_increment, n int, primary key (id)) engine=InnoDB;",
                &format!("alter table t {change}"),
            ]);
            assert_eq!(shown(&s, "t"), now, "{change}");
        }
        let s = schema(&[
            "create table `old` (id int not null);",
            "alter table old rename orders",
        ]);
        assert_eq!(shown(&s, "orders"), "id:Int!");
        assert!(s.table("old").is_none());

        // PostgreSQL's key over an index, and a sequence, which `select` reads.
        let s = schema(&["create table t (a int, b int, c int); create unique index concurrently by_ab on t using btree (a, b desc);
            alter table t add constraint t_key primary key using index by_ab; create sequence t_seq start 5;"]);
        assert_eq!(shown(&s, "t"), "a:Int! b:Int! c:Int?");
        assert!(s.table("t_seq").unwrap().open);
        let s = schema(&[
            "create table t (a int);",
            "alter table t add primary key using index elsewhere",
        ]);
        assert!(s.table("t").unwrap().open);

        // SQLite's own, for its text search.
        let s =
            schema(&["create table if not exists 'docs_data'(id integer primary key, block blob)"]);
        assert_eq!(shown(&s, "docs_data"), "id:Int!+ block:Bytes?");
    }

    #[test]
    fn a_folder_in_the_order_of_its_versions() {
        let d = std::env::temp_dir().join(format!("binx-schema-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (name, text) in [
            ("9_make.sql", "create table a (id int);"),
            ("10_add.sql", "alter table a add n int;"),
            ("10_add.down.sql", "drop table a;"),
            ("notes.txt", "drop table a;"),
        ] {
            std::fs::write(d.join(name), text).unwrap();
        }
        let s = Schema::from_path(&d, "migrations").unwrap();
        assert_eq!(shown(&s, "a"), "id:Int? n:Int?");
        assert_eq!(s.table("a").unwrap().file, "migrations/9_make.sql");
        let one = Schema::from_path(&d.join("9_make.sql"), "schema.sql").unwrap();
        assert_eq!(shown(&one, "a"), "id:Int?");
        assert!(Schema::from_path(&d.join("nope.sql"), "nope.sql").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

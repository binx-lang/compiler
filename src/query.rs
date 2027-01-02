//! A query checked against the tables (`schema.rs`): the names it uses, the
//! columns it gives, and where its values go.
//!
//! It reads the part of SQL that programs write every day. A query with
//! anything else in it is left alone, whole: `check` gives None, and not a
//! guess. That's what makes it safe to be on by default.

use crate::nulls::{column, past, Facts, Place, Reader};
use crate::schema::{same, Column, Holds, Schema};
use crate::sql::{read, Dialect, Kind, Token};
use std::collections::BTreeSet;
use std::ops::Range;

/// Something wrong in the query, and where (in bytes of its text).
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub start: usize,
    pub end: usize,
    pub msg: String,
    pub help: String,
}

/// A column that a query gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    /// None: it has one, but not one known here.
    pub name: Option<String>,
    pub holds: Option<Holds>,
    /// None: it isn't known whether it can be NULL.
    pub null: Option<bool>,
    pub start: usize,
    pub end: usize,
    /// The column of a table that it is, while its select is read.
    from: Option<Place>,
}

/// What a query gives: its columns, or None when some aren't known
/// (`select *` from a table that isn't).
pub type Gives = Option<Vec<Given>>;

/// What kind of value goes in a `{...}`: what it holds, and whether it may
/// be none. None for a type that says nothing here.
pub type HoleType = Option<(Holds, bool)>;

pub fn check(
    text: &str,
    dialect: Dialect,
    schema: &Schema,
    holes: &[HoleType],
) -> Option<Result<Gives, Problem>> {
    let mut toks = read(text, dialect);
    while toks.last().is_some_and(|t| t.op(";")) {
        toks.pop();
    }
    let mut p = Parser {
        text,
        toks: &toks,
        at: 0,
        dialect,
        schema,
        holes,
        scopes: Vec::new(),
        withs: Vec::new(),
        problem: None,
        deep: 0,
        or: Or::Fail,
    };
    let gives = p.statement()?;
    if p.at < toks.len() {
        return None;
    }
    Some(match p.problem {
        Some(problem) => Err(problem),
        None => Ok(gives),
    })
}

/// The tables that some SQL creates: a program may make its own.
pub fn creates(text: &str) -> Vec<(String, crate::schema::Table)> {
    let files = [("".to_string(), text.to_string())];
    let made = Schema::from_files(&files, "");
    made.tables.into_iter().collect()
}

/// The closest of `names` to what was written.
fn closest<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    crate::check::did_you_mean(name, names)
}

/// A table in sight, under the name it has in the query.
#[derive(Clone, Debug)]
struct Rel {
    name: String,
    /// The table's own name, for messages; empty for a subquery.
    table: String,
    file: String,
    columns: Vec<Column>,
    open: bool,
    /// From the side of a join that may have no row.
    maybe: bool,
}

#[derive(Default)]
struct Scope {
    rels: Vec<Rel>,
    /// `count(*) as total`: names given in the select list.
    named: Vec<String>,
    joins: Vec<Join>,
}

impl Scope {
    /// The columns of these tables that `name`, without a table, can mean. One, in a query that
    /// is right; after `a full join b using (id)`, `id` is the one of the side that has a row.
    fn columns(&self, tables: Range<usize>, name: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut n = tables.start;
        while n < tables.end {
            let here = |j: &&Join| j.first == n && j.end <= tables.end;
            let Some(j) = self.joins.iter().filter(here).max_by_key(|j| j.end) else {
                let mut columns = self.rels[n].columns.iter();
                out.extend(columns.position(|c| same(&c.name, name)).map(|c| (n, c)));
                n += 1;
                continue;
            };
            n = j.end;
            let mut left = self.columns(j.first..j.at, name);
            let right = self.columns(j.at..j.end, name);
            let merged = j.using.iter().any(|u| same(u, name));
            out.extend(match (j.left, j.right) {
                (true, false) if merged => right,
                (false, _) if merged && !left.is_empty() => left,
                _ => {
                    left.extend(right);
                    left
                }
            });
        }
        out
    }
}

/// The tables `first..at` joined with the tables `at..end`.
struct Join {
    first: usize,
    at: usize,
    end: usize,
    /// The left (or the right) ones may have no row for it.
    left: bool,
    right: bool,
    /// The tokens of its condition.
    on: Range<usize>,
    using: Vec<String>,
}

/// What's known of the rows that a select reads, for each of its tables and their columns.
struct Rows {
    facts: Facts,
    /// The sides of joins that a row may be without: all of a side's tables are there, or none.
    absent: Vec<Range<usize>>,
    /// When one of these tables has a row, this is true too: what an outer join was made on.
    matched: Vec<(Range<usize>, Facts)>,
}

impl Rows {
    fn learn(&mut self, facts: Facts) {
        let mut todo = vec![facts];
        while let Some(f) = todo.pop() {
            for &(n, _) in f.sure.iter().filter(|p| p.1.is_none()) {
                self.absent.retain(|side| !side.contains(&n));
                let (now, later) = std::mem::take(&mut self.matched)
                    .into_iter()
                    .partition(|(tables, _)| tables.contains(&n));
                self.matched = later;
                let now: Vec<(Range<usize>, Facts)> = now;
                todo.extend(now.into_iter().map(|(_, on)| on));
            }
            for &(n, _) in f.maybe.iter().filter(|p| p.1.is_none()) {
                let of = |(tables, _): &&(Range<usize>, Facts)| tables.contains(&n);
                let on: Vec<Facts> = self
                    .matched
                    .iter()
                    .filter(of)
                    .map(|m| m.1.clone())
                    .collect();
                // (Each once: learnt again, it would say nothing new.)
                let known = |p: &Place| self.facts.sure.contains(p) || self.facts.maybe.contains(p);
                let new = |f: &Facts| !f.maybe.iter().all(known);
                todo.extend(on.into_iter().map(Facts::unsure).filter(new));
            }
            self.facts = std::mem::take(&mut self.facts).and(f);
        }
    }
}

/// What an expression is, when it's one simple thing.
#[derive(Clone, Debug)]
enum Seen {
    /// A column, and what's known of it.
    Column(String, Option<Column>),
    Hole(usize),
    Null,
    Default,
    /// A function, by name.
    Call(String),
    Other,
}

struct Parser<'a> {
    text: &'a str,
    toks: &'a [Token],
    at: usize,
    dialect: Dialect,
    schema: &'a Schema,
    holes: &'a [HoleType],
    scopes: Vec<Scope>,
    /// `with recent as (...)`: like tables, by name.
    withs: Vec<Rel>,
    problem: Option<Problem>,
    deep: usize,
    /// What happens to a row that can't be stored: `insert or ignore`.
    or: Or,
}

#[derive(Clone, Copy, PartialEq)]
enum Or {
    Fail,
    /// It's left out, or MySQL puts something in the place of NULL.
    Ignore,
    /// SQLite puts the column's default in the place of NULL.
    Replace,
}

/// The words that end an expression, or can't be a column's name alone.
const RESERVED: &[&str] = &[
    "select",
    "from",
    "where",
    "group",
    "having",
    "order",
    "limit",
    "offset",
    "fetch",
    "for",
    "union",
    "intersect",
    "except",
    "window",
    "returning",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "cross",
    "natural",
    "on",
    "using",
    "as",
    "and",
    "or",
    "xor",
    "not",
    "in",
    "is",
    "between",
    "like",
    "ilike",
    "rlike",
    "regexp",
    "glob",
    "similar",
    "escape",
    "case",
    "when",
    "then",
    "else",
    "end",
    "exists",
    "distinct",
    "all",
    "any",
    "some",
    "asc",
    "desc",
    "nulls",
    "set",
    "values",
    "into",
    "with",
    "div",
    "mod",
    "collate",
    "cast",
    "array",
    "over",
    "filter",
    "within",
    "separator",
    "lateral",
    "straight_join",
    "isnull",
    "notnull",
    "conflict",
    "interval",
    "lock",
    "procedure",
    "tablesample",
    "overlaps",
    "operator",
    "unique",
    "references",
    "row",
    "against",
    "binary",
    "partition",
    "both",
    "leading",
    "trailing",
    "variadic",
    "table",
];

/// Words that are a value by themselves.
const VALUES: &[&str] = &[
    "true",
    "false",
    "unknown",
    "current_date",
    "current_time",
    "current_timestamp",
    "localtime",
    "localtimestamp",
    "current_user",
    "session_user",
    "user",
    "current_role",
    "current_schema",
    "current_catalog",
    "utc_date",
    "utc_time",
    "utc_timestamp",
];

const INFIX: &[&str] = &[
    "=", "<>", "!=", "<", ">", "<=", ">=", "==", "<=>", "+", "-", "*", "/", "%", "||", "&&", "->",
    "->>", "#>", "#>>", "@>", "<@", "~", "!~", "~*", "!~*", "^", "|", "&", "<<", ">>", "@@", "?",
    "?|", "?&", "#", "<->", "<#>",
];

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.toks.get(self.at)
    }

    fn after(&self, n: usize) -> Option<&'a Token> {
        self.toks.get(self.at + n)
    }

    fn is(&self, word: &str) -> bool {
        self.peek().is_some_and(|t| t.is(word))
    }

    fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    fn eat(&mut self, word: &str) -> bool {
        let yes = self.is(word);
        self.at += usize::from(yes);
        yes
    }

    fn need(&mut self, word: &str) -> Option<()> {
        self.eat(word).then_some(())
    }

    fn op(&mut self, op: &str) -> bool {
        let yes = self.peek().is_some_and(|t| t.op(op));
        self.at += usize::from(yes);
        yes
    }

    fn need_op(&mut self, op: &str) -> Option<()> {
        self.op(op).then_some(())
    }

    /// A name: quoted, or a word that isn't one of SQL's own.
    fn name(&mut self) -> Option<&'a Token> {
        let t = self.peek()?;
        match &t.kind {
            Kind::Word(w) if RESERVED.contains(&w.as_str()) => None,
            Kind::Word(_) | Kind::Name(_) => {
                self.at += 1;
                Some(t)
            }
            _ => None,
        }
    }

    fn wrong(&mut self, start: usize, end: usize, msg: String, help: String) {
        if self.problem.is_none() {
            self.problem = Some(Problem {
                start,
                end,
                msg,
                help,
            });
        }
    }

    /// As it's written in the query.
    fn written(&self, t: &Token) -> &'a str {
        &self.text[t.start..t.end]
    }

    // ======================================================== statements

    fn statement(&mut self) -> Option<Gives> {
        self.deep += 1;
        if self.deep > 40 {
            return None;
        }
        let known = self.withs.len();
        if self.eat("with") {
            let again = self.eat("recursive");
            loop {
                self.with_one(again)?;
                if !self.op(",") {
                    break;
                }
            }
        }
        let gives = if self.is_any(&["select", "values"]) || self.peek()?.op("(") {
            self.select()?
        } else if self.is("insert") || self.is("replace") {
            self.insert()?
        } else if self.eat("update") {
            self.update()?
        } else if self.eat("delete") {
            self.delete()?
        } else {
            return None;
        };
        self.withs.truncate(known);
        self.deep -= 1;
        Some(gives)
    }

    fn with_one(&mut self, recursive: bool) -> Option<()> {
        let name = self.name()?.name()?.to_string();
        let names = self.names_after()?;
        self.need("as")?;
        self.eat("not");
        self.eat("materialized");
        self.need_op("(")?;
        let mut rel = Rel {
            name: name.clone(),
            table: name,
            file: String::new(),
            columns: Vec::new(),
            open: true,
            maybe: false,
        };
        if recursive {
            // It can name itself, before its columns are known.
            self.withs.push(rel.clone());
        }
        let gives = self.statement()?;
        self.need_op(")")?;
        if recursive {
            self.withs.pop();
        }
        filled(&mut rel, gives, names);
        self.withs.push(rel);
        Some(())
    }

    /// `(a, b)` after a name, if it's there.
    fn names_after(&mut self) -> Option<Option<Vec<String>>> {
        if !self.op("(") {
            return Some(None);
        }
        let mut out = Vec::new();
        loop {
            out.push(self.name()?.name()?.to_string());
            if !self.op(",") {
                break;
            }
        }
        self.need_op(")")?;
        Some(Some(out))
    }

    /// Selects joined by `union` and the like, then `order by`, `limit`...
    fn select(&mut self) -> Option<Gives> {
        self.scopes.push(Scope::default());
        let mut gives = self.select_one()?;
        let mut before = 0;
        while let Some(word) = self.peek().filter(|t| {
            let all = ["union", "intersect", "except"];
            all.iter().any(|w| t.is(w))
        }) {
            self.at += 1;
            let (except, both) = (word.is("except"), word.is("intersect"));
            // (Elsewhere `intersect` belongs to the select right before it.)
            let in_order = before == 0 || self.dialect == Dialect::Sqlite;
            before += 1;
            if !self.eat("all") {
                self.eat("distinct");
            }
            // The first one names the columns; those of a `union` may be empty where it isn't.
            let named = std::mem::take(&mut self.scopes.last_mut()?.named);
            self.scopes.last_mut()?.rels.clear();
            self.scopes.last_mut()?.joins.clear();
            let next = self.select_one()?;
            self.scopes.last_mut()?.named = named;
            self.scopes.last_mut()?.rels.clear();
            gives = match (gives, next) {
                // It only takes rows away.
                (a, _) if except => a,
                (Some(mut a), Some(b)) => {
                    for (x, y) in a.iter_mut().zip(&b) {
                        x.null = match (x.null, y.null) {
                            // What's in both is as either of them says.
                            (Some(false), _) | (_, Some(false)) if both && in_order => Some(false),
                            (a, b) if both && a != b => None,
                            (Some(true), _) | (_, Some(true)) => Some(true),
                            (Some(false), Some(false)) => Some(false),
                            _ => None,
                        };
                        x.holds = (x.holds == y.holds).then_some(x.holds).flatten();
                    }
                    Some(a)
                }
                _ => None,
            };
            // (`order by` can use the names given: not looked at.)
            let rel = Rel {
                name: String::new(),
                table: String::new(),
                file: String::new(),
                columns: Vec::new(),
                open: true,
                maybe: false,
            };
            self.scopes.last_mut()?.rels.push(rel);
        }
        self.tail()?;
        self.scopes.pop();
        Some(gives)
    }

    /// `order by`, `limit`, `offset`, `for update`.
    fn tail(&mut self) -> Option<()> {
        loop {
            if self.eat("order") {
                self.need("by")?;
                self.ordered()?;
            } else if self.eat("limit") {
                if !self.eat("all") {
                    self.expr()?;
                    if self.op(",") {
                        self.expr()?;
                    }
                }
            } else if self.eat("offset") {
                self.expr()?;
                let _ = self.eat("rows") || self.eat("row");
            } else if self.eat("fetch") {
                let _ = self.eat("first") || self.eat("next");
                if !(self.is("rows") || self.is("row")) {
                    self.expr()?;
                }
                let _ = self.eat("rows") || self.eat("row");
                self.need("only")?;
            } else if self.eat("for") {
                self.eat("no");
                self.eat("key");
                if !(self.eat("update") || self.eat("share")) {
                    return None;
                }
                if self.eat("of") {
                    self.name()?;
                    while self.op(",") {
                        self.name()?;
                    }
                }
                if self.eat("skip") {
                    self.need("locked")?;
                } else {
                    self.eat("nowait");
                }
            } else {
                return Some(());
            }
        }
    }

    fn ordered(&mut self) -> Option<()> {
        loop {
            self.expr()?;
            let _ = self.eat("asc") || self.eat("desc");
            if self.eat("nulls") && !(self.eat("first") || self.eat("last")) {
                return None;
            }
            if !self.op(",") {
                return Some(());
            }
        }
    }

    /// The column of this select's tables that these tokens name, or a name given to one in
    /// its list: `select o.city as town ... having town is not null`.
    fn place(&self, toks: &[Token], gives: &[Given]) -> Option<Place> {
        let name = toks.last()?.name()?;
        let scope = self.scopes.last()?;
        let mut all = scope.rels.iter().enumerate();
        let column = |r: &Rel| r.columns.iter().position(|c| same(&c.name, name));
        if let [.., table, _, _] = toks {
            let table = table.name()?;
            let (n, rel) = all.rfind(|(_, r)| same(&r.name, table))?;
            return Some((n, column(rel)));
        }
        match scope.columns(0..scope.rels.len(), name)[..] {
            [] => {
                let named = |g: &&Given| g.name.as_deref().is_some_and(|n| same(n, name));
                gives.iter().filter(named).find_map(|g| g.from)
            }
            [(n, c)] => Some((n, Some(c))),
            // One or the other: see Scope::columns.
            _ => None,
        }
    }

    /// What the condition in the tokens `cond` says about NULL.
    fn says(&self, cond: Range<usize>, gives: &[Given]) -> Facts {
        let place = |t: &[Token]| self.place(t, gives);
        self.reader(&place).when_true(&self.toks[cond])
    }

    fn reader<'p>(&self, place: &'p dyn Fn(&[Token]) -> Option<Place>) -> Reader<'p> {
        Reader {
            mysql: self.dialect == Dialect::MySql,
            place,
        }
    }

    /// What's known of this select's columns after its joins and its `where`.
    fn known_rows(&self, cond: Range<usize>, gives: &[Given]) -> Option<Rows> {
        let scope = self.scopes.last()?;
        let mut rows = Rows {
            facts: Facts::default(),
            absent: Vec::new(),
            matched: Vec::new(),
        };
        for j in &scope.joins {
            let mut on = self.says(j.on.clone(), &[]);
            for name in &j.using {
                for side in [j.first..j.at, j.at..j.end] {
                    if let [(n, c)] = scope.columns(side, name)[..] {
                        on.is_there((n, Some(c)));
                    }
                }
            }
            // The side that may have no row has one, when something says so; then what the
            // join was made on is true as well.
            match (j.left, j.right) {
                (false, false) => rows.learn(on),
                (false, true) => rows.matched.push((j.at..j.end, on)),
                (true, false) => rows.matched.push((j.first..j.at, on)),
                (true, true) => {}
            }
            let sides = [(j.left, j.first..j.at), (j.right, j.at..j.end)];
            for (_, side) in sides.into_iter().filter(|s| s.0) {
                rows.absent.push(side);
            }
        }
        rows.learn(self.says(cond, gives));
        Some(rows)
    }

    /// Says of each column given whether it can be NULL.
    fn settle(&self, gives: &mut [Given], rows: &Rows) {
        let Some(scope) = self.scopes.last() else {
            return;
        };
        for g in gives.iter_mut() {
            let (Some((n, Some(c))), Some(_)) = (g.from, g.null) else {
                continue;
            };
            let column = &scope.rels[n].columns[c];
            let at = (n, Some(c));
            let empty = column.null && !rows.facts.sure.contains(&at);
            let maybe = |p| rows.facts.maybe.contains(&p);
            let mut sides = rows
                .absent
                .iter()
                .filter(|side| side.contains(&n))
                .peekable();
            let absent = sides.peek().is_some();
            let gone = sides.any(|side| !side.clone().any(|t| maybe((t, None))));
            // (`using (id)` gives the `id` of the side that has a row.)
            let merged = |j: &&Join| j.left && j.using.iter().any(|u| same(u, &column.name));
            g.null = if !empty && !absent {
                Some(false)
            } else if empty && !maybe(at) || gone {
                let whole = self.toks.iter().any(|t| t.start == g.start && t.op("*"));
                let alone = self.text[g.start..g.end].split_whitespace().next();
                let alone = whole || alone.is_some_and(|w| !w.contains('.'));
                (!(alone && scope.joins.iter().any(|j| merged(&j)))).then_some(true)
            } else {
                None
            };
        }
    }

    /// What's after `group by`: expressions, and `grouping sets ((city, age), city, ())`.
    fn group_items(&mut self) -> Option<()> {
        loop {
            let next = |k: usize| self.toks.get(self.at + k);
            if next(0)?.op("(") && next(1).is_some_and(|t| t.op(")")) {
                self.at += 2;
            } else if next(0)?.is("grouping") && next(1).is_some_and(|t| t.is("sets")) {
                self.at += 2;
                self.need_op("(")?;
                self.group_items()?;
                self.need_op(")")?;
            } else {
                self.expr()?;
            }
            if !self.op(",") {
                return Some(());
            }
        }
    }

    /// The columns that are NULL in the rows with the totals of these `group by` items: those
    /// of `rollup (...)` and its kind that don't also stand outside of it.
    fn in_totals(&self, items: Range<usize>) -> BTreeSet<Place> {
        let toks = &self.toks[items];
        let place = |t: &[Token]| self.place(t, &[]);
        let reader = self.reader(&place);
        let (mut inside, mut outside) = (BTreeSet::new(), BTreeSet::new());
        let (mut k, mut with) = (0, false);
        while k < toks.len() {
            let sets = ["rollup", "cube", "sets"].iter().any(|w| toks[k].is(w));
            if sets && toks.get(k + 1).is_some_and(|t| t.op("(")) {
                let end = past(toks, k + 1);
                inside.extend(reader.speaks_of(&toks[k + 1..end]).maybe);
                k = end;
                continue;
            }
            with |= toks[k].is("with");
            // (A column by itself: `lower(city)` may be there where `city` isn't.)
            let starts = k == 0 || toks[k - 1].op(",");
            let end = (k..toks.len())
                .find(|&e| toks[e].op(","))
                .unwrap_or(toks.len());
            let end = (k..end).find(|&e| toks[e].is("with")).unwrap_or(end);
            if starts && toks[k].name().is_some() {
                let name = column(&toks[k..end]).filter(|n| n.len() == end - k);
                outside.extend(name.and_then(place));
            }
            k += 1;
        }
        if with {
            return reader.speaks_of(toks).maybe;
        }
        inside.retain(|p| !outside.contains(p));
        inside
    }

    /// Does this select list make one row of all? `count(*)`, `max(total)`.
    fn is_total(&self, list: Range<usize>) -> bool {
        const TOTALS: &[&str] = &[
            "count",
            "sum",
            "avg",
            "min",
            "max",
            "total",
            "group_concat",
            "string_agg",
            "json_group_array",
            "json_group_object",
            "json_arrayagg",
            "json_objectagg",
        ];
        let toks = &self.toks[list];
        let next = |k: usize, w: &str| toks.get(k).is_some_and(|t| t.op(w) || t.is(w));
        let mut k = 0;
        while k < toks.len() {
            if next(k, "(") && (next(k + 1, "select") || next(k + 1, "with")) {
                k = past(toks, k);
                continue;
            }
            if TOTALS.iter().any(|w| toks[k].is(w)) && next(k + 1, "(") {
                let mut end = past(toks, k + 1);
                // SQLite's `max(a, b)` is the larger of the two.
                let two = (next(k, "min") || next(k, "max")) && {
                    let inner = &toks[k + 2..(end - 1).max(k + 2)];
                    let mut deep = 0;
                    inner.iter().any(|t| {
                        deep += i32::from(t.op("(")) - i32::from(t.op(")"));
                        deep == 0 && t.op(",")
                    })
                };
                if next(end, "filter") && next(end + 1, "(") {
                    end = past(toks, end + 1);
                }
                if !two && !next(end, "over") {
                    return true;
                }
            }
            k += 1;
        }
        false
    }

    fn select_one(&mut self) -> Option<Gives> {
        if self.op("(") {
            let gives = self.statement()?;
            self.need_op(")")?;
            return Some(gives);
        }
        if self.eat("values") {
            loop {
                self.need_op("(")?;
                self.list()?;
                self.need_op(")")?;
                if !self.op(",") {
                    return Some(None);
                }
            }
        }
        self.need("select")?;
        if !self.eat("distinct") {
            self.eat("all");
        }
        if self.dialect == Dialect::MySql
            && self.is_any(&[
                "sql_calc_found_rows",
                "sql_no_cache",
                "sql_cache",
                "sql_small_result",
                "sql_big_result",
                "sql_buffer_result",
                "high_priority",
                "distinctrow",
            ])
        {
            return None; // its own words, in any order: left alone
        }
        // The tables first: the list before them uses their columns.
        let list = self.at;
        let end = self.clause(&["from"]);
        if let Some(from) = end {
            self.at = from + 1;
            self.tables()?;
        }
        let after = self.at;
        self.at = list;
        if self.eat("on") {
            // `distinct on (city)`
            self.need_op("(")?;
            self.list()?;
            self.need_op(")")?;
        }
        let mut gives = self.given()?;
        if let Some(from) = end {
            if self.at != from {
                return None;
            }
            self.at = after;
        }
        let mut cond = self.at..self.at;
        if self.eat("where") {
            let from = self.at;
            self.expr()?;
            cond = from..self.at;
        }
        let mut rows = self.known_rows(cond, gives.as_deref().unwrap_or_default())?;
        if let Some(all) = &mut gives {
            self.settle(all, &rows);
        }
        let mut totals = false;
        if self.eat("group") {
            self.need("by")?;
            let from = self.at;
            self.group_items()?;
            let sets = |k: usize| {
                let (t, next) = (&self.toks[k], self.toks.get(k + 1));
                (t.is("rollup") || t.is("cube")) && next.is_some_and(|n| n.op("("))
                    || t.is("grouping") && next.is_some_and(|n| n.is("sets"))
            };
            totals = (from..self.at).any(sets);
            if self.eat("with") {
                self.need("rollup")?;
                totals = true;
            }
            // The row with the total of all cities has no city.
            if totals {
                let empty = self.in_totals(from..self.at);
                let is = |g: &&mut Given| g.from.is_some_and(|p| empty.contains(&p));
                for g in gives.iter_mut().flatten().filter(is) {
                    g.null = Some(true);
                }
            }
        } else if self.dialect != Dialect::Postgres && self.is_total(list..end.unwrap_or(list)) {
            // `select count(*), name from users where id = 77`: one row, also of no users. (A
            // `having` can leave it out. PostgreSQL refuses such a query.)
            let having = self.is("having");
            for g in gives
                .iter_mut()
                .flatten()
                .filter(|g| g.null.is_some() && g.from.is_some())
            {
                g.null = (!having).then_some(true);
                g.from = None;
            }
        }
        if self.eat("having") {
            let from = self.at;
            self.expr()?;
            let all = gives.as_deref().unwrap_or_default();
            let says = self.says(from..self.at, all);
            let is = |f: &BTreeSet<Place>, g: &Given| g.from.is_some_and(|p| f.contains(&p));
            for g in gives.iter_mut().flatten().filter(|_| totals) {
                if is(&says.sure, g) {
                    g.null = Some(false);
                } else if is(&says.maybe, g) {
                    g.null = None;
                }
            }
            if !totals {
                rows.learn(says);
                if let Some(all) = &mut gives {
                    self.settle(all, &rows);
                }
            }
        }
        if self.eat("window") {
            loop {
                self.name()?;
                self.need("as")?;
                self.window()?;
                if !self.op(",") {
                    break;
                }
            }
        }
        for g in gives.iter_mut().flatten() {
            g.from = None;
        }
        Some(gives)
    }

    /// Where the first of `words` is, at this depth of parentheses.
    fn clause(&self, words: &[&str]) -> Option<usize> {
        let mut deep = 0;
        for (i, t) in self.toks.iter().enumerate().skip(self.at) {
            if t.op("(") || t.op("[") {
                deep += 1;
            } else if t.op(")") || t.op("]") {
                deep -= 1;
                if deep < 0 {
                    return None;
                }
            } else if deep == 0 {
                if words.iter().any(|w| t.is(w)) {
                    // `a is distinct from b`
                    if i > 1 && t.is("from") && self.toks[i - 1].is("distinct") {
                        let before = &self.toks[i - 2];
                        if before.is("is") || before.is("not") {
                            continue;
                        }
                    }
                    return Some(i);
                }
                let ends = [
                    "union",
                    "intersect",
                    "except",
                    "where",
                    "order",
                    "limit",
                    "returning",
                ];
                if ends.iter().any(|w| t.is(w)) {
                    return None;
                }
            }
        }
        None
    }

    /// The select list: the columns it gives.
    fn given(&mut self) -> Option<Gives> {
        let mut out: Gives = Some(Vec::new());
        loop {
            let first = self.peek()?;
            let star = if self.op("*") {
                Some((0, self.scopes.last()?.rels.clone()))
            } else if self.after(1).is_some_and(|t| t.op("."))
                && self.after(2).is_some_and(|t| t.op("*"))
            {
                let t = self.name()?;
                self.at += 2;
                let name = t.name()?.to_string();
                let rel = self.rel(&name).cloned();
                let of = |r: &Rel| same(&r.name, &name);
                let n = self.scopes.last()?.rels.iter().rposition(of);
                match rel {
                    Some(r) => Some((n.unwrap_or(usize::MAX), vec![r])),
                    None => {
                        self.no_such_rel(t);
                        None
                    }
                }
            } else {
                None
            };
            if let Some((first_rel, rels)) = star {
                let end = self.toks[self.at - 1].end;
                if rels.iter().any(|r| r.open) || rels.is_empty() {
                    out = None;
                }
                for (n, r) in rels.iter().enumerate() {
                    let all = r.columns.iter().enumerate().map(|(k, c)| Given {
                        name: Some(c.name.clone()),
                        holds: Some(c.holds),
                        null: Some(c.null || r.maybe),
                        start: first.start,
                        end,
                        from: n.checked_add(first_rel).map(|n| (n, Some(k))),
                    });
                    if let Some(o) = &mut out {
                        o.extend(all);
                    }
                }
            } else if self.problem.is_none() || !self.toks[self.at - 1].op("*") {
                let from = self.at;
                let seen = self.expr()?;
                let end = self.toks[self.at - 1].end;
                let mut one = Given {
                    name: None,
                    holds: None,
                    null: None,
                    start: first.start,
                    end,
                    from: None,
                };
                let path = column(&self.toks[from..self.at]);
                match seen {
                    // (`-price`, `not paid`: what a calculation gives isn't looked at.)
                    Seen::Column(..) if path.is_none() => {}
                    Seen::Column(name, col) => {
                        let scope = self.scopes.last()?;
                        let alone = path.is_some_and(|p| p.len() == 1);
                        let sides = scope.columns(0..scope.rels.len(), &name).len();
                        one.name = Some(name);
                        one.from = self.place(path?, &[]);
                        if let Some(c) = col {
                            one.holds = Some(c.holds);
                            // (After a `full join ... using (id)`, the `id` of either side.)
                            one.null = (!alone || sides < 2).then_some(c.null);
                        }
                    }
                    Seen::Call(f) => {
                        if f == "count" {
                            one.holds = Some(Holds::Int);
                            one.null = Some(false);
                        }
                        if self.dialect == Dialect::Postgres {
                            one.name = Some(f);
                        }
                    }
                    _ => {}
                }
                let named = self.eat("as");
                let alias = self.peek().and_then(|t| match &t.kind {
                    Kind::Text if self.dialect != Dialect::Postgres => {
                        Some(self.written(t).trim_matches(['\'', '"']).to_string())
                    }
                    Kind::Name(n) => Some(n.clone()),
                    // After `as`, any word goes.
                    Kind::Word(w) if named || !RESERVED.contains(&w.as_str()) => Some(w.clone()),
                    _ => None,
                });
                if alias.is_some() {
                    self.at += 1;
                    one.name = alias.clone();
                    self.scopes.last_mut()?.named.extend(alias);
                } else if named {
                    return None;
                }
                if let Some(o) = &mut out {
                    o.push(one);
                }
            }
            if !self.op(",") {
                return Some(out);
            }
        }
    }

    // ======================================================== tables

    /// `orders o join customers c on ...`, into the scope.
    fn tables(&mut self) -> Option<()> {
        let all = self.scopes.last()?.rels.len();
        loop {
            // A comma binds less than `join`, but in SQLite it's a join as the others: what
            // comes before it is on the left side of a `right join` too.
            let first = match self.dialect {
                Dialect::Sqlite => all,
                _ => self.scopes.last()?.rels.len(),
            };
            self.joined(first)?;
            if !self.op(",") {
                return Some(());
            }
        }
    }

    /// `first`: where the left side of its joins begins.
    fn joined(&mut self, first: usize) -> Option<()> {
        self.table()?;
        loop {
            let natural = self.eat("natural");
            let (mut left, mut right, mut cross) = (false, false, false);
            if self.eat("left") {
                right = true;
                self.eat("outer");
            } else if self.eat("right") {
                left = true;
                self.eat("outer");
            } else if self.eat("full") {
                left = true;
                right = true;
                self.eat("outer");
            } else if self.eat("cross") {
                cross = true;
            } else {
                self.eat("inner");
            }
            if !(self.eat("join") || self.eat("straight_join")) {
                // (`left` and the others are reserved: nothing was eaten.)
                return Some(());
            }
            let at = self.scopes.last()?.rels.len();
            self.table()?;
            let rels = &mut self.scopes.last_mut()?.rels;
            for (i, r) in rels.iter_mut().enumerate().skip(first) {
                r.maybe |= if i < at { left } else { right };
            }
            let mut on = self.at..self.at;
            let mut using = Vec::new();
            if self.eat("on") {
                on.start = self.at;
                self.expr()?;
                on.end = self.at;
            } else if self.eat("using") {
                using = self.names_after()??;
            } else if natural {
                let rels = &self.scopes.last()?.rels;
                let names = |r: &[Rel]| -> Vec<String> {
                    let all = r.iter().flat_map(|r| &r.columns);
                    all.map(|c| c.name.to_lowercase()).collect()
                };
                let other = names(&rels[at..]);
                using = names(&rels[first..at]);
                using.retain(|n| other.contains(n));
            } else if !cross && self.dialect == Dialect::Postgres {
                return None;
            }
            let scope = self.scopes.last_mut()?;
            scope.joins.push(Join {
                first,
                at,
                end: scope.rels.len(),
                left,
                right,
                on,
                using,
            });
        }
    }

    fn table(&mut self) -> Option<()> {
        self.eat("lateral");
        self.eat("only");
        let mut rel;
        if self.op("(") {
            if !(self.is_any(&["select", "with", "values"]) || self.peek()?.op("(")) {
                self.tables()?;
                return self.need_op(")");
            }
            let gives = self.statement()?;
            self.need_op(")")?;
            rel = Rel {
                name: String::new(),
                table: String::new(),
                file: String::new(),
                columns: Vec::new(),
                open: true,
                maybe: false,
            };
            filled(&mut rel, gives, None);
        } else {
            let first = self.name()?;
            let mut name = first.name()?.to_string();
            let mut last = first;
            while self.op(".") {
                last = self.name()?;
                name = format!("{name}.{}", last.name()?);
            }
            if self.op("(") {
                // A function that gives rows: `generate_series(1, 5)`.
                if !self.op(")") {
                    self.list()?;
                    self.need_op(")")?;
                }
                if self.eat("with") {
                    self.need("ordinality")?;
                }
                rel = Rel {
                    name,
                    table: String::new(),
                    file: String::new(),
                    columns: Vec::new(),
                    open: true,
                    maybe: false,
                };
            } else {
                rel = self.known(&name, first.start, last.end);
            }
        }
        let named = self.eat("as");
        if let Some(alias) = self.name() {
            rel.name = alias.name()?.to_string();
        } else if named {
            return None;
        }
        if let Some(names) = self.names_after()? {
            // Its columns get other names.
            if names.len() == rel.columns.len() && !rel.open {
                for (c, n) in rel.columns.iter_mut().zip(names) {
                    c.name = n;
                }
            } else {
                rel.open = true;
            }
        }
        self.scopes.last_mut()?.rels.push(rel);
        Some(())
    }

    /// The table `name`, from a `with` or the schema.
    fn known(&mut self, name: &str, start: usize, end: usize) -> Rel {
        if let Some(w) = self.withs.iter().rev().find(|w| same(&w.name, name)) {
            return w.clone();
        }
        let short = name.rsplit('.').next().unwrap_or(name).to_string();
        let mut rel = Rel {
            name: short.clone(),
            table: name.to_string(),
            file: String::new(),
            columns: Vec::new(),
            open: true,
            maybe: false,
        };
        if let Some(t) = self.schema.table(name) {
            rel.columns = t.columns.clone();
            rel.open = t.open;
            rel.file = t.file.clone();
            return rel;
        }
        // The database's own, a migration tool's, an extension's: no table
        // of the migrations is in that schema.
        let own = [
            "pg_",
            "sqlite_",
            "schema_migrations",
            "goose_db_version",
            "binx_migrations",
        ];
        let lower = name.to_lowercase();
        let elsewhere = lower.rsplit_once('.').is_some_and(|(of, _)| {
            let of = format!("{of}.");
            of != "public." && !self.schema.tables.keys().any(|k| k.starts_with(&of))
        });
        if self.schema.open || elsewhere || own.iter().any(|o| lower.starts_with(o)) {
            return rel;
        }
        let from = &self.schema.from;
        let names = self.schema.tables.keys().map(String::as_str);
        let help = match closest(&lower, names) {
            Some(n) => format!("did you mean `{n}`? The tables are the ones in {from}"),
            None => format!("no file in {from} creates it. If it's made somewhere else, say so in binx.json: `\"database\": {{\"ignore\": [\"{name}\"]}}`"),
        };
        self.wrong(start, end, format!("there is no table `{name}`"), help);
        rel
    }

    fn rel(&self, name: &str) -> Option<&Rel> {
        let mut all = self.scopes.iter().rev().flat_map(|s| s.rels.iter().rev());
        all.find(|r| same(&r.name, name))
    }

    fn no_such_rel(&mut self, t: &Token) {
        let name = t.name().unwrap_or_default().to_string();
        let own = ["excluded", "new", "old"];
        if own.contains(&name.as_str()) {
            return;
        }
        let names: Vec<String> = self
            .scopes
            .iter()
            .flat_map(|s| s.rels.iter().map(|r| r.name.clone()))
            .filter(|n| !n.is_empty())
            .collect();
        let help = match closest(&name, names.iter().map(String::as_str)) {
            Some(n) => format!("did you mean `{n}`?"),
            None => format!("the tables here are {}", names.join(", ")),
        };
        let msg = format!("this query has no table called `{name}`");
        self.wrong(t.start, t.end, msg, help);
    }

    // ======================================================== columns

    fn no_such_column(&mut self, t: &Token, rel: Option<&Rel>) {
        let name = self.written(t).to_string();
        let here: Vec<Rel> = match rel {
            Some(r) => vec![r.clone()],
            None => self.scopes.iter().flat_map(|s| s.rels.clone()).collect(),
        };
        let named: Vec<&Rel> = here.iter().filter(|r| !r.table.is_empty()).collect();
        let msg = match &named[..] {
            [one] => format!("the table `{}` has no column `{name}`", one.table),
            _ => format!("no table in this query has a column `{name}`"),
        };
        let columns = || {
            here.iter()
                .flat_map(|r| &r.columns)
                .map(|c| c.name.as_str())
        };
        let help = match (closest(t.name().unwrap_or_default(), columns()), &named[..]) {
            (Some(n), [one]) if !one.file.is_empty() => {
                format!("did you mean `{n}`? ({})", one.file)
            }
            (Some(n), _) => format!("did you mean `{n}`?"),
            (None, _) => format!(
                "the columns are {}",
                columns().collect::<Vec<_>>().join(", ")
            ),
        };
        self.wrong(t.start, t.end, msg, help);
    }

    /// `city`, alone.
    fn bare(&mut self, t: &Token) -> Seen {
        let name = t.name().unwrap_or_default().to_string();
        let mut unsure = self.scopes.iter().all(|s| s.rels.is_empty());
        for s in self.scopes.iter().rev() {
            for r in &s.rels {
                if let Some(c) = r.columns.iter().find(|c| same(&c.name, &name)) {
                    // (Another table that isn't known may have one too.)
                    let mut c = c.clone();
                    c.null |= r.maybe;
                    let sure = !s.rels.iter().any(|r| r.open);
                    return Seen::Column(name, sure.then_some(c));
                }
                unsure |= r.open;
            }
            unsure |= s.named.iter().any(|n| same(n, &name));
            // The whole row: `count(o)`.
            unsure |= s.rels.iter().any(|r| same(&r.name, &name));
        }
        // SQLite takes a quoted name that's nobody's for a text.
        let text = self.dialect == Dialect::Sqlite && matches!(t.kind, Kind::Name(_));
        if !(unsure || text || self.own(&name)) {
            self.no_such_column(t, None);
        }
        Seen::Column(name, None)
    }

    /// A column that every table of this database has.
    fn own(&self, name: &str) -> bool {
        let own: &[&str] = match self.dialect {
            Dialect::Postgres => &["ctid", "xmin", "xmax", "tableoid", "oid"],
            Dialect::Sqlite => &["rowid", "oid", "_rowid_"],
            Dialect::MySql => &[],
        };
        own.iter().any(|o| same(o, name))
    }

    /// `o.city`.
    fn of_table(&mut self, table: &Token, t: &Token) -> Seen {
        let name = t.name().unwrap_or_default().to_string();
        let Some(rel) = self.rel(table.name().unwrap_or_default()).cloned() else {
            self.no_such_rel(table);
            return Seen::Column(name, None);
        };
        if let Some(c) = rel.columns.iter().find(|c| same(&c.name, &name)) {
            let mut c = c.clone();
            c.null |= rel.maybe;
            return Seen::Column(name, Some(c));
        }
        let own = ["ctid", "xmin", "xmax", "tableoid", "rowid", "oid"];
        if !(rel.open || own.contains(&name.as_str())) {
            self.no_such_column(t, Some(&rel));
        }
        Seen::Column(name, None)
    }

    // ======================================================== expressions

    fn list(&mut self) -> Option<Vec<Seen>> {
        let mut out = Vec::new();
        loop {
            out.push(self.expr()?);
            if !self.op(",") {
                return Some(out);
            }
        }
    }

    /// Values with something between them. (What goes first doesn't matter
    /// here: only the names in it do.)
    fn expr(&mut self) -> Option<Seen> {
        self.deep += 1;
        if self.deep > 60 {
            return None;
        }
        let mut seen = self.value()?;
        let mut several = false;
        loop {
            let from = self.at;
            let compares = self.peek().is_some_and(|t| {
                ["=", "<>", "!=", "<", ">", "<=", ">=", "<=>", "=="]
                    .iter()
                    .any(|o| t.op(o))
            });
            if INFIX.iter().any(|o| self.op(o)) {
            } else if self.eat("and") || self.eat("or") || self.eat("xor") {
            } else if self.eat("div") || self.eat("mod") || self.eat("overlaps") {
            } else if self.eat("isnull") || self.eat("notnull") {
                seen = Seen::Other;
                continue;
            } else if self.eat("is") {
                self.eat("not");
                if self.eat("distinct") {
                    self.need("from")?;
                }
            } else if self.eat("escape") {
            } else {
                self.eat("not");
                if self.eat("in") {
                    self.in_list(&seen)?;
                    seen = Seen::Other;
                    continue;
                }
                if self.eat("similar") {
                    self.need("to")?;
                } else if ![
                    "between", "like", "ilike", "rlike", "regexp", "glob", "match",
                ]
                .iter()
                .any(|w| self.eat(w))
                {
                    self.at = from;
                    self.deep -= 1;
                    // (`paid and city`: what it gives is neither.)
                    return Some(if several { Seen::Other } else { seen });
                }
            }
            let next = self.value()?;
            // `age = {n} + 1` compares with the sum.
            let sum = ["+", "-", "*", "/", "%", "||", "->", "->>"];
            let alone = !self.peek().is_some_and(|t| sum.iter().any(|o| t.op(o)));
            if compares && alone {
                match (&seen, &next) {
                    (Seen::Column(n, Some(c)), Seen::Hole(h))
                    | (Seen::Hole(h), Seen::Column(n, Some(c))) => {
                        self.goes(*h, n, c, false);
                    }
                    _ => {}
                }
            }
            // `a = b and c = {d}`: the next comparison starts at `c`.
            seen = if self.toks[from].is("and") || self.toks[from].is("or") {
                several = true;
                next
            } else {
                Seen::Other
            };
        }
    }

    /// `(1, 2)` or `(select ...)` after `in`.
    fn in_list(&mut self, what: &Seen) -> Option<()> {
        self.need_op("(")?;
        if self.is_any(&["select", "with", "values"]) {
            self.statement()?;
            return self.need_op(")");
        }
        let all = self.list()?;
        if let Seen::Column(n, Some(c)) = what {
            for one in all {
                if let Seen::Hole(h) = one {
                    self.goes(h, n, c, false);
                }
            }
        }
        self.need_op(")")
    }

    /// The value `{h}` goes to, or is compared with, column `c`.
    fn goes(&mut self, h: usize, name: &str, c: &Column, stored: bool) {
        let Some(Some((holds, maybe))) = self.holes.get(h).copied() else {
            return;
        };
        let Some(t) = self.toks.iter().find(|t| t.kind == Kind::Hole(h)) else {
            return;
        };
        let pg = self.dialect == Dialect::Postgres;
        let bad = match (holds, c.holds) {
            // SQLite keeps what it's given; it compares wrong, though.
            (Holds::Text, Holds::Int | Holds::Float | Holds::Decimal) => true,
            (Holds::Text, Holds::Bool) => true,
            (Holds::Float | Holds::Decimal, Holds::Int) => stored || pg,
            (Holds::Bool, Holds::Int | Holds::Float | Holds::Decimal) => pg,
            (Holds::Int, Holds::Bool) => false,
            (Holds::Time, Holds::Int | Holds::Float | Holds::Decimal | Holds::Bool) => pg,
            (Holds::Int | Holds::Float | Holds::Decimal | Holds::Bool, Holds::Time) => pg,
            _ => false,
        };
        if bad {
            let msg = format!(
                "`{name}` holds {}, and this value is {}",
                c.holds.shown(),
                holds.shown()
            );
            let help = match (holds, c.holds) {
                (Holds::Text, Holds::Int) => {
                    "turn it into one first: `value.to_int()` gives an `Int?`"
                }
                (Holds::Text, Holds::Bool) => "give a Bool: `value == \"yes\"`",
                (Holds::Text, _) => {
                    "turn it into one first: `value.to_decimal()` gives a `Decimal?`"
                }
                _ => "give a value of the column's type",
            };
            self.wrong(t.start, t.end, msg, help.into());
        } else if stored && maybe && !(c.null || (c.numbered && !pg) || self.takes_null(c)) {
            // (dbcheck.rs names a case, for an enum.)
            let other = match holds {
                Holds::Int => "0",
                Holds::Float => "0.0",
                Holds::Decimal => "0.00",
                Holds::Bool => "false",
                Holds::Text => "\"\"",
                _ => "...",
            };
            self.wrong(
                t.start,
                t.end,
                format!("`{name}` can't be empty (NULL), and this value may be none"),
                format!("give it a value for that case: `{{value ?? {other}}}`"),
            );
        }
    }

    fn value(&mut self) -> Option<Seen> {
        while self.op("-") || self.op("+") || self.op("~") || self.eat("not") || self.eat("binary")
        {
        }
        let t = self.peek()?;
        let mut seen = match &t.kind {
            Kind::Number | Kind::Text | Kind::Param => {
                self.at += 1;
                // 'a' 'b': one text.
                while t.kind == Kind::Text && self.peek().is_some_and(|t| t.kind == Kind::Text) {
                    self.at += 1;
                }
                Seen::Other
            }
            Kind::Hole(n) => {
                self.at += 1;
                Seen::Hole(*n)
            }
            Kind::Op("(") => {
                self.at += 1;
                if self.is_any(&["select", "with", "values"]) {
                    self.statement()?;
                    self.need_op(")")?;
                    Seen::Other
                } else {
                    let mut all = self.list()?;
                    self.need_op(")")?;
                    if all.len() == 1 {
                        all.remove(0)
                    } else {
                        Seen::Other
                    }
                }
            }
            Kind::Word(w) => self.word(t, w)?,
            Kind::Name(_) => self.named(t)?,
            _ => return None,
        };
        // What can follow a value.
        loop {
            if self.op("::") {
                self.type_name()?;
                // PostgreSQL keeps a column's name through it.
                seen = match seen {
                    Seen::Column(n, _) if self.dialect == Dialect::Postgres => {
                        Seen::Column(n, None)
                    }
                    _ => Seen::Other,
                };
            } else if self.op("[") {
                self.expr()?;
                if self.op(":") {
                    self.expr()?;
                }
                self.need_op("]")?;
                seen = Seen::Other;
            } else if self.is("at") && self.after(1).is_some_and(|t| t.is("time")) {
                self.at += 2;
                self.need("zone")?;
                self.value()?;
                seen = Seen::Other;
            } else if self.eat("collate") {
                self.name()?;
            } else {
                return Some(seen);
            }
        }
    }

    fn word(&mut self, t: &'a Token, w: &str) -> Option<Seen> {
        let paren = self.after(1).is_some_and(|t| t.op("("));
        match w {
            "null" => {
                self.at += 1;
                return Some(Seen::Null);
            }
            "default" if !paren => {
                self.at += 1;
                return Some(Seen::Default);
            }
            "case" => {
                self.at += 1;
                if !self.is("when") {
                    self.expr()?;
                }
                while self.eat("when") {
                    self.expr()?;
                    self.need("then")?;
                    self.expr()?;
                }
                if self.eat("else") {
                    self.expr()?;
                }
                self.need("end")?;
                return Some(Seen::Other);
            }
            "cast" if paren => {
                self.at += 2;
                self.expr()?;
                self.need("as")?;
                self.type_name()?;
                self.need_op(")")?;
                return Some(Seen::Other);
            }
            // `convert(age, char)`, `convert(name using utf8mb4)`: a type, or letters' name.
            "convert" if paren && self.dialect == Dialect::MySql => {
                self.at += 2;
                self.expr()?;
                if self.eat("using") {
                    self.name_after_dot()?;
                } else {
                    self.need_op(",")?;
                    self.type_name()?;
                }
                self.need_op(")")?;
                return Some(Seen::Other);
            }
            "exists" | "any" | "some" | "all" if paren => {
                self.at += 2;
                if self.is_any(&["select", "with", "values"]) {
                    self.statement()?;
                } else {
                    self.expr()?;
                }
                self.need_op(")")?;
                return Some(Seen::Other);
            }
            "array" => {
                self.at += 1;
                if self.op("(") {
                    self.statement()?;
                    self.need_op(")")?;
                } else {
                    self.need_op("[")?;
                    if !self.op("]") {
                        self.list()?;
                        self.need_op("]")?;
                    }
                }
                return Some(Seen::Other);
            }
            "interval" => {
                self.at += 1;
                let written = self.peek()?.kind == Kind::Text;
                self.value()?;
                if self.dialect == Dialect::MySql {
                    // `interval 7 day`
                    self.at += 1;
                } else if !written {
                    return None;
                }
                return Some(Seen::Other);
            }
            // `date '2026-12-26'`
            "date" | "time" | "timestamp" | "timestamptz"
                if self.after(1).is_some_and(|t| t.kind == Kind::Text) =>
            {
                self.at += 2;
                return Some(Seen::Other);
            }
            // `values(city)`, in MySQL's `on duplicate key update`; the
            // functions `left(a, 1)`, `mod(a, 2)`, `replace(...)`, `row(...)`.
            "values" | "left" | "right" | "mod" | "row" if paren => {
                self.at += 1;
                return self.called(w);
            }
            _ if VALUES.contains(&w) => {
                self.at += 1;
                if self.op("(") {
                    if !self.op(")") {
                        self.expr()?;
                        self.need_op(")")?;
                    }
                }
                return Some(Seen::Other);
            }
            _ => {}
        }
        self.named(t)
    }

    /// A column, a table's column, or a function.
    fn named(&mut self, t: &'a Token) -> Option<Seen> {
        self.name()?;
        if self.peek().is_some_and(|t| t.op("(")) {
            return self.called(t.name()?);
        }
        if !self.op(".") {
            // Two names side by side: something not read here.
            let next = self.peek();
            let beside =
                next.is_some_and(|n| matches!(n.kind, Kind::Text | Kind::Number | Kind::Hole(_)));
            return (!beside).then(|| self.bare(t));
        }
        if self.op("*") {
            return Some(Seen::Other); // count(o.*)
        }
        let second = self.name_after_dot()?;
        if self.op(".") {
            // `billing.invoices.id`
            let third = self.name_after_dot()?;
            return Some(self.of_table(second, third));
        }
        if self.peek().is_some_and(|t| t.op("(")) {
            return self.called(second.name()?); // a function of a schema
        }
        Some(self.of_table(t, second))
    }

    /// After a dot any word is a name.
    fn name_after_dot(&mut self) -> Option<&'a Token> {
        let t = self.peek()?;
        t.name()?;
        self.at += 1;
        Some(t)
    }

    /// The arguments of the function `name`, at its `(`.
    fn called(&mut self, name: &str) -> Option<Seen> {
        self.need_op("(")?;
        let inside_time = [
            "extract",
            "date_part",
            "timestampdiff",
            "timestampadd",
            "date_trunc",
        ];
        if name == "extract" {
            // `extract(year from at)`
            self.at += 1;
            self.need("from")?;
        } else if inside_time.contains(&name) && self.dialect == Dialect::MySql {
            // `timestampdiff(day, a, b)`
            self.at += 1;
            self.need_op(",")?;
        }
        let _ = self.eat("distinct") || self.eat("all") || self.eat("variadic");
        let _ = self.eat("both") || self.eat("leading") || self.eat("trailing");
        if name == "position" {
            // `position('a' in name)`
            self.value()?;
            self.need("in")?;
        }
        if !self.op("*") && !self.peek()?.op(")") {
            loop {
                // `make_interval(days => 3)`
                if self.after(1).is_some_and(|t| t.op("=>") || t.op(":=")) {
                    self.at += 2;
                }
                if !self.eat("from") {
                    self.expr()?;
                }
                if self.eat("order") {
                    self.need("by")?;
                    self.ordered()?;
                }
                let more = self.op(",")
                    || self.eat("from")
                    || self.eat("for")
                    || self.eat("using")
                    || self.eat("separator");
                if !more {
                    break;
                }
            }
        }
        self.need_op(")")?;
        if self.eat("within") {
            self.need("group")?;
            self.need_op("(")?;
            self.need("order")?;
            self.need("by")?;
            self.ordered()?;
            self.need_op(")")?;
        }
        if self.eat("filter") {
            self.need_op("(")?;
            self.need("where")?;
            self.expr()?;
            self.need_op(")")?;
        }
        if self.eat("over") {
            if self.peek()?.op("(") {
                self.window()?;
            } else {
                self.name()?;
            }
        }
        Some(Seen::Call(name.to_lowercase()))
    }

    /// `(partition by city order by total desc rows between ... and ...)`
    fn window(&mut self) -> Option<()> {
        self.need_op("(")?;
        if self.eat("partition") {
            self.need("by")?;
            self.list()?;
        }
        if self.eat("order") {
            self.need("by")?;
            self.ordered()?;
        }
        if self.eat("rows") || self.eat("range") || self.eat("groups") {
            let words = [
                "between",
                "unbounded",
                "preceding",
                "following",
                "current",
                "row",
                "and",
            ];
            while words.iter().any(|w| self.eat(w)) || self.peek()?.kind == Kind::Number {
                self.at += usize::from(self.peek()?.kind == Kind::Number);
            }
        }
        self.need_op(")")
    }

    /// `numeric(12, 2)`, `timestamp with time zone`, `text[]`.
    fn type_name(&mut self) -> Option<()> {
        self.name_after_dot()?;
        if self.op(".") {
            self.name_after_dot()?;
        }
        let more = ["precision", "varying", "integer", "unsigned", "signed"];
        while more.iter().any(|w| self.eat(w)) {}
        if self.op("(") {
            self.list()?;
            self.need_op(")")?;
        }
        if self.is_any(&["with", "without"]) && self.after(1).is_some_and(|t| t.is("time")) {
            self.at += 2;
            self.need("zone")?;
        }
        while self.op("[") {
            self.at += usize::from(self.peek()?.kind == Kind::Number);
            self.need_op("]")?;
        }
        Some(())
    }

    // ======================================================== changes

    /// `or ignore`, `or replace`, `or abort`, after `insert` and `update`.
    fn or_else(&mut self) -> Or {
        if !self.eat("or") {
            return Or::Fail;
        }
        let or = match (self.is("ignore"), self.is("replace")) {
            (true, _) => Or::Ignore,
            (_, true) => Or::Replace,
            _ => Or::Fail,
        };
        self.at += 1;
        or
    }

    fn insert(&mut self) -> Option<Gives> {
        let whole = self.dialect == Dialect::Sqlite && self.is("replace");
        self.at += 1;
        self.or = self.or_else();
        if whole {
            self.or = Or::Replace;
        }
        self.eat("low_priority");
        if self.eat("ignore") {
            self.or = Or::Ignore;
        }
        self.eat("into");
        let rel = self.changed()?;
        let start = self.at;
        let listed = if self.peek()?.op("(")
            && !self
                .after(1)
                .is_some_and(|t| t.is("select") || t.is("with"))
        {
            self.at += 1;
            let mut all = Vec::new();
            while !self.peek()?.op(")") {
                let t = self.name_after_dot()?;
                let col = rel
                    .columns
                    .iter()
                    .find(|c| same(&c.name, t.name().unwrap_or_default()));
                if col.is_none() && !rel.open && !self.own(t.name().unwrap_or_default()) {
                    self.no_such_column(t, Some(&rel));
                }
                all.push((t.name()?.to_string(), col.cloned()));
                if !self.op(",") {
                    break;
                }
            }
            self.need_op(")")?;
            Some(all)
        } else {
            None
        };
        let end = self.toks[self.at.max(1) - 1].end;
        let order: Option<Vec<(String, Option<Column>)>> = listed.clone().or_else(|| {
            // (SQLite leaves out those it works out itself.)
            let all = rel
                .columns
                .iter()
                .filter(|c| !(c.computed && self.dialect == Dialect::Sqlite))
                .map(|c| (c.name.clone(), Some(c.clone())));
            (!rel.open).then(|| all.collect())
        });
        let mut sets = Vec::new();
        // How many columns get a value, when they aren't named.
        let mut filled = 0;
        if self.eat("default") {
            self.need("values")?;
        } else if self.eat("values") || self.eat("value") {
            loop {
                let open = self.peek()?;
                self.need_op("(")?;
                let given = if self.peek()?.op(")") {
                    Vec::new()
                } else {
                    self.list()?
                };
                let close = self.peek()?;
                self.need_op(")")?;
                filled = filled.max(given.len());
                if let Some(order) = &order {
                    let fewer = listed.is_none() && given.len() < order.len();
                    let fine = given.len() == order.len()
                        || (fewer && self.dialect == Dialect::Postgres)
                        || (given.is_empty() && self.dialect == Dialect::MySql);
                    if !fine {
                        let msg = format!(
                            "{} given for {}",
                            count(given.len(), "value"),
                            count(order.len(), "column")
                        );
                        let names: Vec<&str> = order.iter().map(|(n, _)| n.as_str()).collect();
                        self.wrong(
                            open.start,
                            close.end,
                            msg,
                            format!("the columns are {}", names.join(", ")),
                        );
                    }
                    for (seen, (n, col)) in given.iter().zip(order) {
                        self.stores(seen, n, col.as_ref(), open.start, close.end);
                    }
                }
                if !self.op(",") {
                    break;
                }
            }
        } else if self.is("set") && self.dialect == Dialect::MySql {
            self.at += 1;
            sets = self.assigns(&rel)?;
        } else {
            self.statement()?;
            filled = usize::MAX;
        }
        // The columns it leaves out, that must have a value.
        let names = |n: &str| match &listed {
            Some(l) => l.iter().any(|(x, _)| same(x, n)),
            None => sets.iter().any(|x| same(x, n)),
        };
        let leaves_out = self.or == Or::Ignore;
        if !(rel.open || leaves_out || self.trigger(&rel)) && (listed.is_some() || !sets.is_empty())
        {
            let left: Vec<&str> = rel
                .columns
                .iter()
                .filter(|c| !c.optional() && !names(&c.name))
                .map(|c| c.name.as_str())
                .collect();
            if let [first, ..] = left[..] {
                let first_word = &self.toks[start];
                self.wrong(
                    first_word.start,
                    end.max(first_word.end),
                    format!(
                        "`{}` needs a value for `{first}`, and this gives none",
                        rel.table
                    ),
                    format!(
                        "add {}, or give {} a default in a migration",
                        ticked(&left),
                        if left.len() == 1 { "it" } else { "them" }
                    ),
                );
            }
        }
        self.scopes.push(Scope {
            rels: vec![rel.clone()],
            named: Vec::new(),
            joins: Vec::new(),
        });
        if self.eat("as") {
            self.name()?;
            return None; // MySQL's name for the new row
        }
        if self.eat("on") {
            if self.eat("duplicate") {
                self.need("key")?;
                self.need("update")?;
                self.assigns(&rel)?;
            } else {
                self.need("conflict")?;
                if self.op("(") {
                    self.list()?;
                    self.need_op(")")?;
                } else if self.eat("on") {
                    self.need("constraint")?;
                    self.name()?;
                }
                if self.eat("where") {
                    self.expr()?;
                }
                self.need("do")?;
                if !self.eat("nothing") {
                    self.need("update")?;
                    self.need("set")?;
                    self.assigns(&rel)?;
                    if self.eat("where") {
                        self.expr()?;
                    }
                }
            }
        }
        let named = listed.is_some();
        let all = listed.or(order).into_iter().flatten().map(|l| l.0);
        let names: Vec<String> = all.take(if named { usize::MAX } else { filled }).collect();
        self.returning(0..0, if names.is_empty() { &sets } else { &names })
    }

    fn trigger(&self, rel: &Rel) -> bool {
        self.schema.table(&rel.table).is_some_and(|t| t.trigger)
    }

    /// Is a NULL for this column no failure, whatever the column says?
    fn takes_null(&self, c: &Column) -> bool {
        self.or == Or::Ignore || self.or == Or::Replace && c.made
    }

    /// A value stored in a column.
    fn stores(&mut self, seen: &Seen, name: &str, col: Option<&Column>, start: usize, end: usize) {
        let Some(c) = col else { return };
        match seen {
            Seen::Hole(h) => self.goes(*h, name, c, true),
            Seen::Null if self.takes_null(c) => {}
            // (SQLite and MySQL number a key that's given NULL. A default isn't for it; outside
            // SQLite a trigger may still fill it.)
            Seen::Null
                if !c.optional() || (self.dialect == Dialect::Sqlite && !c.null && !c.numbered) =>
            {
                self.wrong(
                    start,
                    end,
                    format!("`{name}` can't be empty (NULL)"),
                    "give it a value".into(),
                )
            }
            _ => {}
        }
    }

    /// `returning id, city`, if it's there: what the statement gives. `cond`: its `where`.
    /// `sets`: the columns it changes, of its first table.
    fn returning(&mut self, cond: Range<usize>, sets: &[String]) -> Option<Gives> {
        let mut gives = if self.eat("returning") {
            self.given()?
        } else {
            Some(Vec::new())
        };
        let rows = self.known_rows(cond, &[])?;
        if let Some(all) = &mut gives {
            self.settle(all, &rows);
            for g in all {
                // (By its own name, whatever `as` calls it.)
                let columns = &self.scopes.last()?.rels[0].columns;
                let of_it = g.from.filter(|f| f.0 == 0).and_then(|f| f.1);
                let column = of_it.map(|c| &columns[c]);
                let set = |c: &&Column| sets.iter().any(|n| same(n, &c.name));
                if let (Some(_), Some(c)) = (g.null, column.filter(set)) {
                    g.null = if c.null { None } else { Some(false) };
                }
                g.from = None;
            }
        }
        self.scopes.pop();
        Some(gives)
    }

    /// The table that a statement changes, with the name it has there.
    fn changed(&mut self) -> Option<Rel> {
        self.eat("only");
        let first = self.name()?;
        let mut name = first.name()?.to_string();
        let mut last = first;
        while self.op(".") {
            last = self.name()?;
            name = format!("{name}.{}", last.name()?);
        }
        let mut rel = self.known(&name, first.start, last.end);
        if self.eat("as") {
            rel.name = self.name()?.name()?.to_string();
        } else if !(self.is("value") || self.is("default")) {
            if let Some(t) = self.name() {
                rel.name = t.name()?.to_string();
            }
        }
        Some(rel)
    }

    /// `city = {city}, total = total + 1`: the columns it changes.
    fn assigns(&mut self, rel: &Rel) -> Option<Vec<String>> {
        let mut out = Vec::new();
        loop {
            if self.op("(") {
                // (a, b) = (1, 2)
                self.at -= 1;
                let names = self.names_after()??;
                self.need_op("=")?;
                self.value()?;
                out.extend(names);
            } else {
                let mut t = self.name_after_dot()?;
                if self.op(".") {
                    t = self.name_after_dot()?;
                }
                let name = t.name()?.to_string();
                let col = rel.columns.iter().find(|c| same(&c.name, &name)).cloned();
                if col.is_none() && !rel.open && !self.own(&name) {
                    self.no_such_column(t, Some(rel));
                }
                self.need_op("=")?;
                let from = self.peek()?.start;
                let seen = self.expr()?;
                let end = self.toks[self.at - 1].end;
                self.stores(&seen, &name, col.as_ref(), from, end);
                out.push(name);
            }
            if !self.op(",") {
                return Some(out);
            }
        }
    }

    fn update(&mut self) -> Option<Gives> {
        self.or = self.or_else();
        if self.eat("ignore") {
            self.or = Or::Ignore;
        }
        let rel = self.changed()?;
        self.scopes.push(Scope {
            rels: vec![rel.clone()],
            named: Vec::new(),
            joins: Vec::new(),
        });
        // (MySQL's `update a join b ... set` isn't read.)
        self.need("set")?;
        let sets = self.at;
        let from = self.clause(&["from"]);
        let mut after = None;
        if let Some(from) = from {
            self.at = from + 1;
            self.tables()?;
            after = Some(self.at);
            self.at = sets;
        }
        let changes = self.assigns(&rel)?;
        if let (Some(from), Some(after)) = (from, after) {
            if self.at != from {
                return None;
            }
            self.at = after;
        }
        let mut cond = self.at..self.at;
        if self.eat("where") {
            cond.start = self.at;
            self.expr()?;
            cond.end = self.at;
        }
        self.tail()?;
        self.returning(cond, &changes)
    }

    fn delete(&mut self) -> Option<Gives> {
        self.need("from")?;
        let rel = self.changed()?;
        self.scopes.push(Scope {
            rels: vec![rel],
            named: Vec::new(),
            joins: Vec::new(),
        });
        if self.eat("using") {
            self.tables()?;
        }
        let mut cond = self.at..self.at;
        if self.eat("where") {
            cond.start = self.at;
            self.expr()?;
            cond.end = self.at;
        }
        self.tail()?;
        self.returning(cond, &[])
    }
}

/// A subquery's columns, as a table's.
fn filled(rel: &mut Rel, gives: Gives, names: Option<Vec<String>>) {
    let Some(gives) = gives else { return };
    let named = names.as_ref().is_some_and(|n| n.len() == gives.len());
    if !named && (names.is_some() || gives.iter().any(|g| g.name.is_none())) {
        return;
    }
    rel.open = gives.iter().any(|g| g.holds.is_none() || g.null.is_none());
    rel.columns = gives
        .into_iter()
        .enumerate()
        .filter(|(_, g)| g.holds.is_some() && g.null.is_some())
        .map(|(i, g)| Column {
            name: match &names {
                Some(n) => n[i].clone(),
                None => g.name.unwrap_or_default(),
            },
            holds: g.holds.unwrap_or(Holds::Other),
            null: g.null.unwrap_or(true),
            made: true,
            numbered: false,
            key: false,
            computed: false,
        })
        .collect();
}

fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn ticked(names: &[&str]) -> String {
    let all: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    all.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::HOLE;

    fn shop(dialect: Dialect) -> Schema {
        // (Backquotes only say that the file is MySQL's.)
        let mark = if dialect == Dialect::MySql {
            "create table `m` (id int);"
        } else {
            ""
        };
        let text = format!(
            "{mark} create table users (id bigint primary key default 1, name text not null, city text,
               age int not null default 0, joined timestamp not null default now(), paid boolean, data json);
             create table orders (id bigint primary key default 1, user_id bigint not null,
               total numeric(12, 2) not null, note text, tags text[]);
             create table billing.invoices (id bigint not null, order_id bigint);
             create table audit (id int not null); create trigger t before insert on audit for each row execute function f();
             create table jobs (done boolean not null, at timestamptz not null);
             create view recent as select 1;"
        );
        Schema::from_files(&[("m/1.sql".into(), text)], "m/")
    }

    /// `{}` is a value.
    fn run(sql: &str, dialect: Dialect, holes: &[HoleType]) -> Option<Result<Gives, Problem>> {
        let text = sql.replace("{}", &HOLE.to_string());
        check(&text, dialect, &shop(dialect), holes)
    }

    /// Is this query fine with a schema of its own?
    fn check_in(schema: &[&str], sql: &str, dialect: Dialect, holes: &[HoleType]) -> bool {
        let files: Vec<(String, String)> = schema
            .iter()
            .map(|t| ("m/1.sql".to_string(), t.to_string()))
            .collect();
        let text = sql.replace("{}", &HOLE.to_string());
        let s = Schema::from_files(&files, "m");
        check(&text, dialect, &s, holes).expect("read").is_ok()
    }

    const TEXT: HoleType = Some((Holds::Text, false));
    const MAYBE: HoleType = Some((Holds::Text, true));

    fn fine(dialect: Dialect, all: &[&str]) {
        for sql in all {
            match run(sql, dialect, &[None; 9]) {
                Some(Ok(_)) => {}
                None => panic!("not read: {sql}"),
                Some(Err(p)) => panic!("{}: {sql}", p.msg),
            }
        }
    }

    /// What's wrong, and the text it points at.
    fn wrong(sql: &str, dialect: Dialect, holes: &[HoleType]) -> String {
        let text = sql.replace("{}", &HOLE.to_string());
        match run(sql, dialect, holes) {
            Some(Err(p)) => format!(
                "{} [{}] {}",
                p.msg,
                text[p.start..p.end].replace(HOLE, "{}"),
                p.help
            ),
            other => panic!("nothing wrong in {sql}: {other:?}"),
        }
    }

    #[test]
    fn everyday_queries_are_read() {
        fine(
            Dialect::Postgres,
            &[
                "select * from users",
                "select u.*, o.total from users u join orders o on o.user_id = u.id where u.city = {};",
                "select distinct city from users where age between 18 and 65 and name not like 'A%' or city is not null",
                "select count(*), sum(o.total) filter (where o.total > 5) from orders as o group by user_id having count(*) > 1 order by 1 desc nulls last limit 5 offset 10",
                "select id, row_number() over (partition by city order by age desc) as n from users window w as (order by id)",
                "select sum(age) over w, sum(age) over (order by id rows between unbounded preceding and current row) from users window w as (order by id)",
                "with recent as (select user_id, max(id) as last from orders group by user_id) select u.name, r.last from users u join recent r on r.user_id = u.id",
                "with recursive tree(id, up) as (select id, user_id from orders union all select o.id, o.user_id from orders o join tree t on t.up = o.id) select id from tree",
                "with gone as (delete from orders where id = {} returning id, user_id) select user_id from gone",
                "select case when age > 18 then 'yes' else 'no' end as adult, case city when 'Laval' then 1 end from users",
                "select cast(age as numeric(5, 2)), age::text, (data->>'a')::int, data #>> '{a,b}' from users",
                "select extract(year from joined), date_trunc('day', joined), joined at time zone 'America/Montreal' from users where joined > now() - interval '7 days'",
                "select name from users where id in (select user_id from orders where user_id = users.id) and exists (select 1 from orders o where o.user_id = users.id)",
                "select name from users where id = any({}) and city = any(array['Laval', 'Quebec']) and not (age = 3 or age <> 4)",
                "select tags[1], tags[1:2], array(select id from users), array[]::text[] from orders where tags @> array['a'] and tags && {}",
                "select x.n from generate_series(1, 5) as x(n) left join lateral (select id from users where age = x.n) u on true",
                "select a.name, b.name from users a, users b where a.id < b.id",
                "select name from users union select note from orders union all (select 'x') order by name",
                "select id from billing.invoices i where billing.lower(i.id) = 1",
                "select invoices.id from billing.invoices",
                "select string_agg(distinct name, ', ' order by name), percentile_cont(0.5) within group (order by age), trim(both ' ' from name), substring(name from 1 for 3), position('a' in name) from users",
                "select id from users order by joined desc for update skip locked",
                "select o.id from users u, orders o order by u.data <-> o.tags for no key update of u, o nowait",
                "select id from users where (city, age) in ((select 'a', 1)) and age is distinct from 5 and city collate \"C\" > 'a'",
                "select make_interval(days => 3), current_date, current_timestamp(3), date '2026-12-26', count(u) from users u",
                "select relname from pg_class where oid = 1",
                "select table_name from information_schema.tables",
                "select distinct on (city, u.age) id, name from users u order by city, age",
                "select count(*) from schema_migrations, timescaledb_information.jobs",
                "select anything from recent r where r.other = 1",
                "insert into users (name, city) values ({}, {}), ('a', null) returning id, name as n",
                "insert into orders (user_id, total) select id, 5 from users where city = 'Laval'",
                "insert into users (id, name) values (1, 'a') on conflict (id) do update set name = excluded.name, age = users.age + 1 where users.age < 5",
                "insert into users (id, name) values (1, 'a') on conflict on constraint users_pkey do nothing",
                "insert into users values (1, 'a')",
                "insert into audit (id) values (1); ",
                "insert into recent default values",
                "update users set name = {}, age = age + 1 where id = {} returning *",
                "update orders o set total = u.age, note = default from users u where u.id = o.user_id",
                "update users u set (name, city) = (select note, note from orders limit 1)",
                "delete from orders using users where users.id = orders.user_id and users.city = 'Laval'",
                "delete from only orders o where o.id = 1",
                "values (1, 2), (3, 4)",
                "select id from users fetch first 5 rows only",
                "select t.n from (select count(*) as n from users) t where t.n > 1",
                "select a.id from (users a join orders b on a.id = b.user_id)",
                "select ctid, users.xmin from users",
                "select \"name\", 'it''s' from \"users\" where -age < +5 and name ~* '^a'",
                "select left(name, 1), replace(name, 'a', 'b'), coalesce(city, name) from users natural join orders cross join audit",
            ],
        );
        for q in [
            "select convert(age, char) as b from users",
            "select convert(age, decimal(8, 2)), convert(name using utf8mb4) from users",
        ] {
            fine(Dialect::MySql, &[q]);
        }
        // Words of MySQL's own after `select`: left alone.
        let odd = "select sql_calc_found_rows nmae from users";
        assert!(run(odd, Dialect::MySql, &[]).is_none());
        fine(
            Dialect::MySql,
            &[
                "select `name` from `users` where `city` = ? limit 5, 10",
                "insert ignore into users (name) values (?) on duplicate key update name = values(name), age = age + 1",
                "insert into users set name = 'a', age = 3",
                "select date_add(joined, interval 7 day), group_concat(distinct name order by name separator ', '), timestampdiff(day, joined, now()) from users where name rlike 'a' or binary name = 'b'",
                "select city, count(*) from users group by city with rollup",
                "update ignore users set age = 5 where id = 1 order by id limit 1",
                "delete from users where age div 2 = 1 limit 5",
                "replace into users (id, name) values (1, 'a')",
                "insert into recent () values ()",
                "select if(age > 5, 'a', \"b\") as x, json_extract(data, '$.a') from users straight_join orders",
            ],
        );
        fine(
            Dialect::Sqlite,
            &[
                "insert into users (rowid, name) values (7, 'a')",
                "update users set rowid = 8 where id = 7",
                "select rowid, name as 'full name', \"text\" from users where name glob 'a*' or age isnull",
                "insert or ignore into users (name) values (?1)",
                "insert or replace into users (id, name) values (null, 'a')",
                "select name from sqlite_master where type = 'table'",
                "select json_each.value from users, json_each(users.data)",
            ],
        );
    }

    #[test]
    fn names_that_arent_there() {
        use Dialect::*;
        let w = |sql| wrong(sql, Postgres, &[None; 9]);
        assert_eq!(
            w("select nmae from users"),
            "the table `users` has no column `nmae` [nmae] did you mean `name`? (m/1.sql)"
        );
        assert_eq!(w("select zzz from users"), "the table `users` has no column `zzz` [zzz] the columns are id, name, city, age, joined, paid, data");
        assert_eq!(
            w("select nme from users, orders"),
            "no table in this query has a column `nme` [nme] did you mean `name`?"
        );
        assert_eq!(
            w("select 1 from user"),
            "there is no table `user` [user] did you mean `users`? The tables are the ones in m/"
        );
        assert_eq!(w("select 1 from legacy"), "there is no table `legacy` [legacy] no file in m/ creates it. If it's made somewhere else, say so in binx.json: `\"database\": {\"ignore\": [\"legacy\"]}`");
        assert!(w("select 1 from billing.stuff").starts_with("there is no table `billing.stuff`"));
        assert_eq!(
            w("select u.name from users"),
            "this query has no table called `u` [u] the tables here are users"
        );
        assert_eq!(
            w("select usr.name from users as usrs"),
            "this query has no table called `usr` [usr] did you mean `usrs`?"
        );
        assert_eq!(
            w("select x.* from users"),
            "this query has no table called `x` [x] the tables here are users"
        );
        for sql in [
            "select o.totl from orders o",
            "select id from orders where totl = 1",
            "select id from orders group by totl",
            "select id from orders order by totl",
            "select sum(totl) from orders",
            "select id from users where id in (select totl from orders)",
            "select case when totl > 1 then 1 end from orders",
            "update orders set totl = 5",
            "update orders set total = totl + 5",
            "delete from orders where totl = 5",
            "delete from orders returning totl",
            "insert into orders (user_id, totl) values (1, 2)",
            "insert into orders (id, user_id, total) values (1, 1, 2) on conflict (totl) do nothing",
            "with a as (select total from orders) select a.totl from a",
            "select t.totl from (select total from orders) t",
        ] {
            assert!(w(sql).contains("[totl] did you mean `total`?"), "{sql}");
        }
    }

    /// Right queries were refused, "`city` can be empty (NULL)", though no row with an empty
    /// one can come back.
    #[test]
    fn what_a_where_says_about_null() {
        let city = |sql: &str, d| match run(sql, d, &[None; 9]) {
            Some(Ok(Some(all))) => all.last().expect("a column").null,
            other => panic!("{sql}: {other:?}"),
        };
        let (pg, lite, my) = (Dialect::Postgres, Dialect::Sqlite, Dialect::MySql);
        for when in [
            "city = 'a'",
            "city = {}",
            "{} = city",
            "city <> ''",
            "city > {}",
            "city like 'a%'",
            "city not like 'a%'",
            "city in ('a', 'b')",
            "city between 'a' and 'b'",
            "id = 1 and (city is not null)",
            "(city is not null and id > 1)",
            "not (city is null)",
            "not city is null",
            "lower(city) = 'laval'",
            "length(users.city) > 2",
            "city = 'a' or city = 'b'",
            "(city = 'a' or city like 'b%') and id = 2",
            "city not in ('a')",
            "not (city = 'a' or id = 1)",
            "not (city is null or id = 1)",
            "city not between 'a' and 'b'",
            "(city = 'a') = (id = 1)",
        ] {
            let sql = format!("select id, city from users where {when}");
            for d in [pg, lite, my] {
                assert_eq!(city(&sql, d), Some(false), "{when}");
            }
        }
        assert_eq!(
            city("select id, city from users where city notnull", lite),
            Some(false)
        );
        let sql = "select id, city from users group by id, city having city is not null";
        assert_eq!(city(sql, pg), Some(false));
        for when in [
            "city is null",
            "id = 1",
            "city = 'a' or id = 2",
            "city is distinct from 'a'",
            "not (city = 'a' and id = 1)",
            "name = 'a'",
            "id not between 1 and length(city)",
            "not (id between length(city) and 9)",
        ] {
            let sql = format!("select id, city from users where {when}");
            assert_eq!(city(&sql, pg), Some(true), "{when}");
        }
        // Not followed: nothing is said, in either direction.
        for when in [
            "coalesce(city, 'a') = 'a'",
            "case when city = 'a' then true else true end",
            "city not in (select note from orders)",
        ] {
            let sql = format!("select id, city from users where {when}");
            assert_eq!(city(&sql, pg), None, "{when}");
        }
        assert_eq!(
            city("select id, city from users where city <=> null", my),
            None
        );
        assert_eq!(
            city("select id, city from users where city = 'a' || id = 2", my),
            None
        );

        // Joins: known to be empty, or not known at all.
        let of = "select o.id, u.name from orders o left join users u on u.id = o.user_id";
        for (rest, null) in [
            ("", Some(true)),
            (" where u.id is not null", Some(false)),
            (" where u.age > 3", Some(false)),
            (" where u.name = 'a'", Some(false)),
            (" where o.total > 3", Some(true)),
            (" where u.id is null", Some(true)),
            (" join jobs j on j.done = u.paid", Some(false)),
            (" left join jobs j on j.done = u.paid", Some(true)),
        ] {
            assert_eq!(city(&format!("{of}{rest}"), pg), null, "{rest}");
        }
        let sql = "select o.id, u.city from orders o join users u on u.city = o.note";
        assert_eq!(city(sql, pg), Some(false));
        // An empty city of `users` was hidden by an inner join, and a right program refused
        // when the join or the `where` said that there's one.
        let of = "orders o join users u on u.id = o.user_id";
        for (sql, null) in [
            (format!("select o.id, u.city from {of}"), Some(true)),
            (format!("select o.id, u.city from {of} where u.city is not null"), Some(false)),
            (format!("select o.id, city from {of} where u.city is not null"), Some(false)),
            (format!("select o.id, u.city from {of} where city is not null"), Some(false)),
            // (`data` is the last of them.)
            (format!("select u.* from {of} where u.data is not null"), Some(false)),
            (format!("select u.* from {of} where u.city is not null"), Some(true)),
            // The left side's column says that the join found a row.
            ("select o.id, u.city from orders o left join users u on u.id = o.user_id and u.city > 'a' where u.id > 0".into(), Some(false)),
            ("select o.id, u.city from orders o left join users u on u.id = o.user_id and u.city > 'a'".into(), Some(true)),
            ("select u.id, o.id from orders o right join users u on u.id = o.user_id".into(), Some(true)),
            ("select o.id, u.id from orders o right join users u on u.id = o.user_id".into(), Some(false)),
            ("select o.id, u.id from orders o full join users u on u.id = o.user_id".into(), Some(true)),
            ("select id, name from users union select id, city from users".into(), Some(true)),
            ("select id, city from users union select id, name from users".into(), Some(true)),
            ("select id, name from users union select id, name from users".into(), Some(false)),
        ] {
            assert_eq!(city(&sql, pg), null, "{sql}");
        }
        // The row with the total of all names has no name.
        for (d, by) in [
            (my, "name with rollup"),
            (pg, "rollup (name)"),
            (pg, "cube (name)"),
            (pg, "grouping sets ((name), ())"),
        ] {
            let sql = format!("select count(*) as n, name from users group by {by}");
            assert_eq!(city(&sql, d), Some(true), "{by}");
            let sql = format!("{sql} having name is not null");
            assert_eq!(city(&sql, d), Some(false), "{by}");
        }
        let gone = "delete from users where city = 'a' returning id, city";
        assert_eq!(city(gone, pg), Some(false));
        let set = "update users set city = {} where city = 'a' returning id, city";
        assert_eq!(city(set, pg), None);
    }

    /// SQLite puts the default in the place of a NULL, or leaves the row out.
    /// What's known of each column that a query gives: `?` it can be NULL, `!` it can't, `-`
    /// it isn't known. Every table has an `id` and a `name` that are never NULL.
    fn nulls(sql: &str, dialect: Dialect) -> String {
        let text = "create table a (id bigint primary key, name text not null, city text, date text, day text);
             create table b (id bigint primary key, name text not null, city text, a_id bigint);
             create table c (id bigint primary key, name text not null, city text);
             create table n (id bigint, name text not null);";
        let files = [("m/1.sql".to_string(), text.to_string())];
        let s = Schema::from_files(&files, "m/");
        match check(
            &sql.replace("{}", &HOLE.to_string()),
            dialect,
            &s,
            &[None; 9],
        ) {
            Some(Ok(Some(all))) => {
                let one = |g: &Given| g.null.map_or('-', |n| if n { '?' } else { '!' });
                all.iter().map(one).collect()
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn joins_that_share_a_column() {
        for d in [Dialect::Postgres, Dialect::Sqlite, Dialect::MySql] {
            for (sql, want) in [
                // The second `using` speaks of a's id, and says nothing of b.
                ("select b.name from a left join b using (id) join c using (id)", "?"),
                ("select b.name from a left join b using (id) left join c using (id) where c.id > 0", "?"),
                ("select b.name from a left join b using (id) join c using (id) where b.id > 0", "!"),
                ("select a.name, b.name, c.name from a join b using (id) join c using (id)", "!!!"),
                // `id` is b's.
                ("select a.name from a right join b using (id) where id > 0", "?"),
                ("select a.name, b.name, id from a right join b using (id) where id > 0", "?!!"),
                ("select a.name, b.name, c.name from a right join b using (id) right join c using (id) where id > 0", "??!"),
                // `id` is the one of either side.
                ("select a.name from a full join b using (id) where id > 0", "?"),
                ("select a.name from a full join b using (id) where a.id > 0", "!"),
                ("select a.name, c.name from a full join b using (id) join c using (id)", "?!"),
                // Who has one of two tables joined has the other.
                ("select a.name from a join b on a.id = b.a_id right join c on c.id = b.id where b.id is not null", "!"),
                ("select a.name from a join b on a.id = b.a_id right join c on c.id = b.id", "?"),
                ("select b.name from a left join b on a.id = b.a_id right join c on c.id = a.id where a.id > 0", "?"),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
        }
        // A comma is a join as the others in SQLite; elsewhere it binds less than they do.
        for d in [Dialect::Postgres, Dialect::Sqlite, Dialect::MySql] {
            let a = if d == Dialect::Sqlite { "?" } else { "!" };
            for (sql, want) in [
                (
                    "select a.name, c.name from a, b right join c on c.id = b.id",
                    format!("{a}!"),
                ),
                (
                    "select a.name, b.name from b right join c on c.id = b.id, a",
                    "!?".into(),
                ),
                (
                    "select a.name from (a, b) right join c on c.id = b.id",
                    "?".into(),
                ),
                (
                    "select a.name from a, (b right join c on c.id = b.id)",
                    "!".into(),
                ),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
        }
        // (`name` and `city` are in all of them too.)
        let lite = Dialect::Sqlite;
        assert_eq!(
            nulls(
                "select a.name from a natural right join b where id > 0",
                lite
            ),
            "?"
        );
        assert_eq!(
            nulls(
                "select a.name from a natural full join b where id > 0",
                lite
            ),
            "?"
        );
    }

    #[test]
    fn what_a_calculation_gives_isnt_a_column() {
        for d in [Dialect::Postgres, Dialect::Sqlite, Dialect::MySql] {
            for (sql, want) in [
                ("select city = 'Laval' and id as x from a", "-"),
                (
                    "select id = 1 and city is not null and city as x from a",
                    "-",
                ),
                ("select id or city as x from a", "-"),
                ("select not city as x, -id as y from a", "--"),
                ("select (city) as x from a where city is not null", "!"),
                ("select ((a.city)) as x from a where city is not null", "!"),
                ("select (city) as x from a", "?"),
                (
                    "select city collate nocase as x from a where city > ''",
                    "!",
                ),
                ("select (id + 1) as x, (city) || 'a' as y from a", "--"),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
        }
    }

    #[test]
    fn selects_put_together() {
        for d in [Dialect::Postgres, Dialect::Sqlite, Dialect::MySql] {
            for (sql, want) in [
                ("select name from a except select city from b", "!"),
                ("select city from a except select name from b", "?"),
                ("select name from a intersect select city from b", "!"),
                ("select city from a intersect select name from b", "!"),
                ("select city from a intersect select city from b", "?"),
                ("select name from a union select city from b", "?"),
                (
                    "select name from a except all select city from b union select name from c",
                    "!",
                ),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
            // (`intersect` comes first, but in SQLite.)
            let sql = "select city from a union select city from b intersect select name from c";
            let want = if d == Dialect::Sqlite { "!" } else { "-" };
            assert_eq!(nulls(sql, d), want, "{d:?}");
        }
    }

    #[test]
    fn words_that_are_no_column() {
        let (pg, my) = (Dialect::Postgres, Dialect::MySql);
        for (sql, d, want) in [
            (
                "select date from a where name >= date '2026-01-01'",
                pg,
                "?",
            ),
            (
                "select date from a where name >= date '2026-01-01'",
                my,
                "?",
            ),
            (
                "select date from a where name >= date '2026-01-01' or id = 1",
                pg,
                "?",
            ),
            (
                "select date from a where date >= date '2026-01-01'",
                pg,
                "!",
            ),
            (
                "select day from a where name > now() - interval 7 day",
                my,
                "?",
            ),
            (
                "select day from a where name > now() - interval (id + 1) day",
                my,
                "?",
            ),
            (
                "select day from a where name > now() - interval {} day_hour",
                my,
                "?",
            ),
            (
                "select day from a where name > now() - interval '7 days'",
                pg,
                "?",
            ),
            (
                "select day from a where day > now() - interval 7 day",
                my,
                "!",
            ),
            (
                "select day from a where name > now() - interval day day",
                my,
                "!",
            ),
            ("select date from a where date(name) > '2026'", my, "?"),
            (
                "select date from a where name at time zone 'America/Montreal' > '2026'",
                pg,
                "?",
            ),
        ] {
            assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
        }
    }

    #[test]
    fn totals_beside_columns() {
        let (pg, lite, my) = (Dialect::Postgres, Dialect::Sqlite, Dialect::MySql);
        for d in [lite, my] {
            for (sql, want) in [
                ("select count(*) as n, name from a where id = 77", "!?"),
                ("select name, max(id) from a", "?-"),
                ("select name, count(*) from a group by name", "!!"),
                ("select name, count(*) from a having count(*) > 0", "-!"),
                ("select name, count(*) over () from a", "!!"),
                ("select name, (select count(*) from b) from a", "!-"),
                ("select name, lower(name) from a", "!-"),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
        }
        assert_eq!(nulls("select name, max(id, 5) from a", lite), "!-");
        for (sql, want) in [
            ("select id, name from a group by cube (id), name", "?!"),
            ("select id, name from a group by name, rollup (id)", "?!"),
            ("select id, name from a group by rollup (id, name)", "??"),
            (
                "select id, name from a group by grouping sets ((id, name), name)",
                "??",
            ),
            (
                "select id, name from a group by name, cube (id, name)",
                "?!",
            ),
            (
                "select id, name from a group by lower(name), cube (id, name)",
                "??",
            ),
        ] {
            assert_eq!(nulls(sql, pg), want, "{sql}");
        }
        assert_eq!(
            nulls("select id, name from a group by id, name with rollup", my),
            "??"
        );
    }

    #[test]
    fn what_returning_gives() {
        for d in [Dialect::Postgres, Dialect::Sqlite] {
            for (sql, want) in [
                (
                    "update a set city = null where city = 'Laval' returning city as x",
                    "-",
                ),
                (
                    "update a set city = null where city = 'Laval' returning city",
                    "-",
                ),
                (
                    "update a set name = {} where city = 'Laval' returning city as name",
                    "!",
                ),
                (
                    "insert into c (id, name, city) values (1, 'Ana', 'Laval') returning city as x",
                    "-",
                ),
                (
                    "insert into c values (1, 'Ana', 'Laval') returning city, name",
                    "-!",
                ),
                (
                    "insert into c (id, name) values (1, 'Ana') returning city",
                    "?",
                ),
                (
                    "insert into c select id, name, city from a returning city",
                    "-",
                ),
            ] {
                assert_eq!(nulls(sql, d), want, "{d:?}: {sql}");
            }
        }
        // (PostgreSQL takes fewer values than columns.)
        let sql = "insert into c values (1, 'Ana') returning city";
        assert_eq!(nulls(sql, Dialect::Postgres), "?");
    }

    #[test]
    fn a_row_that_replaces_or_is_left_out() {
        let w = |sql: &str| run(sql, Dialect::Sqlite, &[None; 9]).and_then(|r| r.err());
        let null = "insert into users (id, name) values (1, null)";
        assert!(w(null).is_some());
        for first in ["insert or ignore", "update or ignore"] {
            let sql = match first.starts_with("insert") {
                true => null.replace("insert", first),
                false => format!("{first} users set name = null where id = 1"),
            };
            assert!(w(&sql).is_none(), "{sql}");
        }
        // Without a default there's nothing to put there.
        assert!(w(&null.replace("insert", "insert or replace")).is_some());
        assert!(w(&null.replace("insert", "insert or abort")).is_some());
    }

    #[test]
    fn inserts_give_what_a_table_needs() {
        let w = |sql, d| wrong(sql, d, &[None; 9]);
        assert_eq!(
            w("insert into orders (note) values ('a')", Dialect::Postgres),
            "`orders` needs a value for `user_id`, and this gives none [(note)] add `user_id`, `total`, or give them a default in a migration"
        );
        assert_eq!(
            w(
                "insert into orders (user_id, total) values (1)",
                Dialect::Postgres
            ),
            "1 value given for 2 columns [(1)] the columns are user_id, total"
        );
        assert!(w("insert into audit values (1, 2)", Dialect::Sqlite)
            .starts_with("2 values given for 1 column [(1, 2)]"));
        assert!(w("insert into orders set note = 'a'", Dialect::MySql)
            .starts_with("`orders` needs a value for `user_id`"));
        assert_eq!(
            w(
                "insert into orders (user_id, total) values (null, 1)",
                Dialect::Postgres
            ),
            "`user_id` can't be empty (NULL) [(null, 1)] give it a value"
        );
        assert!(w("update orders set total = null", Dialect::Postgres)
            .starts_with("`total` can't be empty (NULL) [null]"));
    }

    #[test]
    fn values_go_where_their_type_does() {
        use Holds::*;
        let to = |column: &str, holds: Holds, d: Dialect| {
            run(
                &format!("select id from users where {column} = {{}}"),
                d,
                &[Some((holds, false))],
            )
            .expect("read")
            .is_err()
        };
        for (column, holds, pg, my) in [
            ("age", Text, true, true),
            ("paid", Text, true, true),
            ("age", Float, true, false),
            ("age", Bool, true, false),
            ("age", Time, true, false),
            ("joined", Int, true, false),
            ("paid", Int, false, false),
            ("age", Int, false, false),
            ("name", Int, false, false),
            ("joined", Text, false, false),
        ] {
            assert_eq!(
                to(column, holds, Dialect::Postgres),
                pg,
                "{column} {holds:?}"
            );
            assert_eq!(to(column, holds, Dialect::MySql), my, "{column} {holds:?}");
        }
        let pg = Dialect::Postgres;
        assert_eq!(
            wrong("select id from users where {} = age", pg, &[TEXT]),
            "`age` holds a whole number, and this value is text [{}] turn it into one first: `value.to_int()` gives an `Int?`"
        );
        assert!(wrong("select id from users where age in (1, {})", pg, &[TEXT]).contains("[{}]"));
        assert!(wrong("select id from orders where total > {}", pg, &[TEXT]).contains("to_decimal"));
        assert!(wrong("update users set paid = {}", pg, &[TEXT]).contains("give a Bool"));
        assert!(wrong(
            "update users set age = {}",
            Dialect::MySql,
            &[Some((Float, false))]
        )
        .contains("the column's type"));
        assert_eq!(
            wrong("update users set name = {}", pg, &[MAYBE]),
            "`name` can't be empty (NULL), and this value may be none [{}] give it a value for that case: `{value ?? \"\"}`"
        );
        for (sql, hole, other) in [
            ("update orders set total = {}", Int, "0"),
            ("update orders set total = {}", Float, "0.0"),
            ("update orders set total = {}", Decimal, "0.00"),
            ("update jobs set done = {}", Bool, "false"),
            ("update jobs set at = {}", Time, "..."),
        ] {
            assert!(
                wrong(sql, Dialect::Postgres, &[Some((hole, true))])
                    .contains(&format!("`{{value ?? {other}}}`")),
                "{other}"
            );
        }
        // SQLite and MySQL number a key that's given nothing; nothing else is filled so.
        for (d, id, written) in [
            (Dialect::Sqlite, true, false),
            (Dialect::MySql, true, true),
            (pg, false, true),
        ] {
            let sql = [
                "create table items (id integer primary key auto_increment, n int not null default 0)",
            ];
            let fine = |q: &str| check_in(&sql, q, d, &[Some((Int, true))]);
            assert_eq!(fine("insert into items (id) values ({})"), id, "{d:?}");
            assert!(!fine("update items set n = {}"), "{d:?}");
            assert_eq!(
                fine("insert into items (n) values (null)"),
                written,
                "{d:?}"
            );
        }
        assert!(run("update users set city = {}", pg, &[MAYBE])
            .unwrap()
            .is_ok());
        assert!(run("select id from users where name = {}", pg, &[MAYBE])
            .unwrap()
            .is_ok());
        assert!(run("select id from users where age = {} + 1", pg, &[TEXT])
            .unwrap()
            .is_ok());
    }

    #[test]
    fn the_columns_a_query_gives() {
        let gives = |sql: &str, d| match run(sql, d, &[None; 9]) {
            Some(Ok(Some(all))) => {
                let one = |g: &Given| {
                    let holds = g.holds.map_or("-".into(), |h| format!("{h:?}"));
                    let null = match g.null {
                        None => "",
                        Some(true) => "?",
                        Some(false) => "!",
                    };
                    format!("{}:{holds}{null}", g.name.as_deref().unwrap_or("_"))
                };
                all.iter().map(one).collect::<Vec<_>>().join(" ")
            }
            other => format!("{other:?}"),
        };
        let pg = Dialect::Postgres;
        assert_eq!(
            gives(
                "select u.id, city town, count(*), age::text, 1, age + 1 as next from users u",
                pg
            ),
            "id:Int! town:Text? count:Int! age:- _:- next:-"
        );
        assert_eq!(
            gives("select count(*), sum(age) as s from users", Dialect::Sqlite),
            "_:Int! s:-"
        );
        // Rows without a value are left out.
        for (sql, wanted) in [
            (
                "select city from users where city is not null",
                "city:Text!",
            ),
            (
                "select u.city as c from users u where u.age > 5 and u.city is not null",
                "c:Text!",
            ),
            (
                "select city from users where city is not null or age = 5",
                "city:Text?",
            ),
            (
                "select city from users where not (city is not null)",
                "city:Text?",
            ),
            (
                "select city from users where not city is not null",
                "city:Text?",
            ),
            (
                "select city from users where name is not null",
                "city:Text?",
            ),
            (
                "select city from users where age between 1 and city is not null",
                "city:Text",
            ),
        ] {
            assert_eq!(gives(sql, pg), wanted, "{sql}");
        }
        // The side of a join that may have no row.
        assert_eq!(
            gives(
                "select u.name, o.total from users u left join orders o on true",
                pg
            ),
            "name:Text! total:Decimal?"
        );
        assert_eq!(
            gives(
                "select u.name, o.total from users u right outer join orders o on true",
                pg
            ),
            "name:Text? total:Decimal!"
        );
        assert_eq!(
            gives(
                "select u.name, o.total from users u full join orders o on true",
                pg
            ),
            "name:Text? total:Decimal?"
        );
        assert_eq!(
            gives("select o.* from billing.invoices o", pg),
            "id:Int! order_id:Int?"
        );
        assert_eq!(
            gives("select name from users union select note from orders", pg),
            "name:Text?"
        );
        assert_eq!(
            gives("select x.b from (select city as b from users) x", pg),
            "b:Text?"
        );
        assert_eq!(
            gives(
                "with x(a, b) as (select id, city from users) select * from x",
                pg
            ),
            "a:Int! b:Text?"
        );
        assert_eq!(
            gives("select a from users as u(a, b, c, d, e, f, g)", pg),
            "a:Int!"
        );
        assert_eq!(
            gives("insert into users (name) values ('a') returning id", pg),
            "id:Int!"
        );
        assert_eq!(gives("delete from users", pg), "");
        assert_eq!(gives("select * from recent", pg), "Some(Ok(None))");
        // `*` with something unknown beside it.
        assert_eq!(
            gives("select *, 1 as n from users u join recent r on true", pg),
            "Some(Ok(None))"
        );
    }

    #[test]
    fn what_isnt_read_is_left_alone() {
        for sql in [
            "",
            "vacuum",
            "create table x (id int)",
            "select",
            "select nmae from users where",
            "select nmae nmae nmae from users",
            "select nmae from users tablesample system (5)",
            "select nmae from users for bananas",
            "select nmae as from users",
            "insert into users (name) values ('a') as fresh on conflict do nothing",
            "update users join orders on true set nmae = 1",
            "select nmae from users order by id nulls maybe",
            "select nmae from users where point '1' = 2",
            "merge into users using orders on true",
        ] {
            assert_eq!(run(sql, Dialect::Postgres, &[]), None, "{sql}");
        }
        let deep = format!("select {}nmae{} from users", "(".repeat(80), ")".repeat(80));
        assert_eq!(run(&deep, Dialect::Postgres, &[]), None);
    }

    #[test]
    fn tables_a_program_makes() {
        let names = |sql: &str| -> Vec<String> { creates(sql).into_iter().map(|t| t.0).collect() };
        assert_eq!(
            names("create temp table t (id int); create table if not exists u (id int)"),
            ["t", "u"]
        );
        assert_eq!(names("select 1"), [""; 0]);
    }
}

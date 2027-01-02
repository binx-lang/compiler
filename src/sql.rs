//! SQL, read just enough: words, names, texts, numbers and values, in the
//! three databases' ways of writing them.
//!
//! Two things are built on it: `{city}` inside a query, sent apart from the
//! SQL (`rows.rs`), and checking a query against the tables (`schema.rs`,
//! `query.rs`).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    MySql,
    Sqlite,
}

impl Dialect {
    pub const NAMES: &'static [(&'static str, Dialect)] = &[
        ("postgres", Dialect::Postgres),
        ("mysql", Dialect::MySql),
        ("sqlite", Dialect::Sqlite),
    ];

    pub fn named(name: &str) -> Option<Dialect> {
        let mut all = Self::NAMES.iter();
        all.find(|(n, _)| *n == name).map(|(_, d)| *d)
    }
}

/// Stands for a `{value}` in the text given to `read`: its number is how
/// many come before it.
pub const HOLE: char = '\0';

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A bare word, in lowercase: `select`, `users`.
    Word(String),
    /// `"Order"`, `` `order` ``, `[order]`: a name, whatever it says.
    Name(String),
    Text,
    Number,
    /// `$1`, `?`, `:city`.
    Param,
    /// The program's `{value}` number n.
    Hole(usize),
    /// One of those inside quotes, where the database reads only text.
    HoleInText(usize),
    /// Everything else: `(`, `,`, `>=`, `->>`.
    Op(&'static str),
    /// A character that isn't SQL here.
    Odd,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: Kind,
    /// Where it is in the text, in bytes.
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn is(&self, word: &str) -> bool {
        matches!(&self.kind, Kind::Word(w) if w == word)
    }

    pub fn op(&self, op: &str) -> bool {
        matches!(&self.kind, Kind::Op(o) if *o == op)
    }

    /// The name it can be: a word, or a quoted name.
    pub fn name(&self) -> Option<&str> {
        match &self.kind {
            Kind::Word(w) | Kind::Name(w) => Some(w),
            _ => None,
        }
    }
}

/// The longest first: `->>` before `->`.
const OPS: &[&str] = &[
    "#>>", "->>", "<=>", "<->", "<#>", "!~*", "::", ":=", "<>", "<=", ">=", "!=", "==", "||", "&&",
    "->", "#>", "@>", "<@", "@@", "~*", "!~", "<<", ">>", "=>", "?|", "?&", "(", ")", ",", ";",
    ".", "[", "]", "+", "-", "*", "/", "%", "=", "<", ">", "~", "!", "@", "#", "&", "|", "^", "?",
    ":", "{", "}",
];

pub fn read(text: &str, dialect: Dialect) -> Vec<Token> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut holes = 0;
    let mut i = 0;
    let at = |i: usize| b.get(i).copied().unwrap_or(b' ');
    // In MySQL's `/*!50001 ... */`, which isn't a comment: it runs what's in there.
    // (mysqldump writes every view like that.)
    let mut run = false;
    while i < b.len() {
        let start = i;
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if dialect == Dialect::MySql && (b[i..].starts_with(b"/*!") || b[i..].starts_with(b"/*M!"))
        {
            run = true;
            i += if at(i + 2) == b'M' { 4 } else { 3 };
            while at(i).is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        if run && c == b'*' && at(i + 1) == b'/' {
            run = false;
            i += 2;
            continue;
        }
        if (c == b'-' && at(i + 1) == b'-') || (c == b'#' && dialect == Dialect::MySql) {
            while i < b.len() && b[i] != b'\n' {
                holes += usize::from(b[i] == 0);
                i += 1;
            }
            continue;
        }
        if c == b'/' && at(i + 1) == b'*' {
            let mut deep = 0;
            while i < b.len() {
                if b[i] == b'/' && at(i + 1) == b'*' {
                    deep += 1;
                    i += 2;
                } else if b[i] == b'*' && at(i + 1) == b'/' {
                    deep -= 1;
                    i += 2;
                    // Only PostgreSQL's go inside one another.
                    if deep == 0 || dialect != Dialect::Postgres {
                        break;
                    }
                } else {
                    holes += usize::from(b[i] == 0);
                    i += 1;
                }
            }
            continue;
        }
        let kind = match c {
            0 => {
                i += 1;
                holes += 1;
                Kind::Hole(holes - 1)
            }
            b'\'' | b'"' | b'`' => {
                let escapes = c != b'`' && dialect == Dialect::MySql;
                let (end, text, hole) = quoted(b, i, c, escapes, &mut holes);
                i = end;
                match hole {
                    Some(n) => Kind::HoleInText(n),
                    None if c == b'\'' || (c == b'"' && dialect == Dialect::MySql) => Kind::Text,
                    None => Kind::Name(text),
                }
            }
            b'[' if dialect == Dialect::Sqlite => {
                let (end, text, hole) = quoted(b, i, b']', false, &mut holes);
                i = end;
                hole.map_or(Kind::Name(text), Kind::HoleInText)
            }
            b'$' if at(i + 1).is_ascii_digit() => {
                i += 1;
                while at(i).is_ascii_digit() {
                    i += 1;
                }
                Kind::Param
            }
            b'$' if dialect == Dialect::Postgres => match dollar_end(text, i) {
                Some(end) => {
                    let inside = b[i..end].iter().filter(|c| **c == 0).count();
                    holes += inside;
                    i = end;
                    if inside > 0 {
                        Kind::HoleInText(holes - inside)
                    } else {
                        Kind::Text
                    }
                }
                None => {
                    i += 1;
                    Kind::Odd
                }
            },
            b'?' if dialect != Dialect::Postgres => {
                i += 1;
                while at(i).is_ascii_digit() {
                    i += 1;
                }
                Kind::Param
            }
            b':' | b'@' | b'$'
                if dialect == Dialect::Sqlite && (is_word(at(i + 1)) && at(i + 1) != 0) =>
            {
                i += 1;
                while is_word(at(i)) {
                    i += 1;
                }
                Kind::Param
            }
            b'0'..=b'9' => {
                i = number(b, i);
                Kind::Number
            }
            b'.' if at(i + 1).is_ascii_digit() => {
                i = number(b, i);
                Kind::Number
            }
            _ if is_word(c) => {
                while i < b.len() && (is_word(b[i]) || b[i] == b'$') {
                    i += 1;
                }
                let word = text[start..i].to_lowercase();
                // E'a\'b', N'text', X'ff', B'01': a text with a letter before.
                if at(i) == b'\'' && matches!(word.as_str(), "e" | "n" | "x" | "b" | "u") {
                    let (end, _, hole) = quoted(b, i, b'\'', word == "e", &mut holes);
                    i = end;
                    hole.map_or(Kind::Text, Kind::HoleInText)
                } else if dialect == Dialect::Postgres
                    && word == "u"
                    && at(i) == b'&'
                    && matches!(at(i + 1), b'\'' | b'"')
                {
                    // U&'\0041', and a name written like that.
                    let close = at(i + 1);
                    let (end, name, hole) = quoted(b, i + 1, close, false, &mut holes);
                    i = end;
                    match hole {
                        Some(n) => Kind::HoleInText(n),
                        None if close == b'"' => Kind::Name(name),
                        None => Kind::Text,
                    }
                } else {
                    Kind::Word(word)
                }
            }
            _ => match OPS.iter().find(|o| b[i..].starts_with(o.as_bytes())) {
                Some(op) => {
                    i += op.len();
                    Kind::Op(op)
                }
                None => {
                    i += 1;
                    Kind::Odd
                }
            },
        };
        out.push(Token {
            kind,
            start,
            end: i,
        });
    }
    out
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 128
}

fn number(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        let sign = matches!(b[i], b'+' | b'-') && matches!(b[i - 1], b'e' | b'E');
        // 0x1f too.
        if !(b[i].is_ascii_alphanumeric() || b[i] == b'.' || sign) {
            break;
        }
        i += 1;
    }
    i
}

/// Past the text that opens at `i` and closes with `close`: where it ends,
/// what it says, and the first `{value}` inside it.
fn quoted(
    b: &[u8],
    mut i: usize,
    close: u8,
    escapes: bool,
    holes: &mut usize,
) -> (usize, String, Option<usize>) {
    let mut said = Vec::new();
    let mut first = None;
    i += 1;
    while i < b.len() {
        let c = b[i];
        if c == 0 {
            first = first.or(Some(*holes));
            *holes += 1;
        } else if c == b'\\' && escapes && i + 1 < b.len() {
            i += 1;
            said.push(b[i]);
            i += 1;
            continue;
        } else if c == close {
            // Twice: the quote itself.
            if close != b']' && b.get(i + 1) == Some(&close) {
                i += 1;
            } else {
                return (i + 1, String::from_utf8_lossy(&said).into(), first);
            }
        }
        said.push(c);
        i += 1;
    }
    (i, String::from_utf8_lossy(&said).into(), first)
}

/// Where PostgreSQL's `$$ ... $$` or `$tag$ ... $tag$` at `i` ends.
fn dollar_end(text: &str, i: usize) -> Option<usize> {
    let rest = &text[i + 1..];
    let tag = rest.find('$')?;
    if !rest.as_bytes()[..tag].iter().all(|c| is_word(*c)) {
        return None;
    }
    let mark = &text[i..i + tag + 2];
    let body = i + mark.len();
    let len = text[body..].find(mark)?;
    Some(body + len + mark.len())
}

// ================================================================ values

/// What a `{value}` is, for where it can go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hole {
    One,
    /// A list of texts, numbers...: `in ({ids})`.
    Many,
    /// A list of Decimals.
    ManyExact,
    /// Bytes: MySQL gets them as hex.
    Bytes,
    /// A Decimal: SQLite gets it as text, which keeps every digit.
    Exact,
}

/// A `{value}` where the database doesn't take one.
#[derive(Debug, PartialEq)]
pub enum Misplaced {
    /// `'{city}'`: the database would read a `?` as text.
    Quoted(usize),
    /// `order by {column}`: a name goes there.
    Name(usize, String),
    /// `$1` or `?` in SQL without a list of values.
    Param(usize, usize),
    /// `-- and open = {open}`: nobody would read it.
    Comment(usize),
}

/// Is the `from` at token `k` one that a value follows: `is distinct from {city}`,
/// `extract(year from {at})`, `substring({name} from {n})`, `trim(both {x} from {y})`?
fn compares_from(toks: &[Token], k: usize) -> bool {
    if k >= 2 && toks[k - 1].is("distinct") && (toks[k - 2].is("is") || toks[k - 2].is("not")) {
        return true;
    }
    around(toks, k).is_some_and(|open| {
        open >= 1
            && ["extract", "substring", "trim", "overlay"]
                .iter()
                .any(|w| toks[open - 1].is(w))
    })
}

/// The parenthesis that token `k` is in.
fn around(toks: &[Token], k: usize) -> Option<usize> {
    let mut depth = 0;
    (0..k).rev().find(|&j| {
        if toks[j].op(")") {
            depth += 1;
        } else if toks[j].op("(") {
            depth -= 1;
        }
        depth < 0
    })
}

/// Looks for values where the database takes none.
pub fn misplaced(text: &str, dialect: Dialect) -> Option<Misplaced> {
    let toks = read(text, dialect);
    for (i, t) in toks.iter().enumerate() {
        match &t.kind {
            Kind::HoleInText(n) => return Some(Misplaced::Quoted(*n)),
            Kind::Param => return Some(Misplaced::Param(t.start, t.end)),
            Kind::Hole(n) => {
                let before = i.checked_sub(1).map(|b| &toks[b]);
                let after = toks.get(i + 1);
                let touches = before.is_some_and(|b| b.end == t.start && b.name().is_some())
                    || after.is_some_and(|a| a.start == t.end && a.name().is_some());
                let around = before.is_some_and(|b| b.op("."))
                    || after.is_some_and(|a| a.op(".") || (a.op("(") && a.start == t.end));
                let after_word =
                    |words: &[&str]| before.is_some_and(|b| words.iter().any(|w| b.is(w)));
                let picks =
                    after_word(&["select", "distinct"]) && after.is_some_and(|a| a.is("from"));
                let by = after_word(&["by"])
                    && i > 1
                    && (toks[i - 2].is("order") || toks[i - 2].is("group"));
                let place = if by {
                    if toks[i - 2].is("order") {
                        "after `order by`"
                    } else {
                        "after `group by`"
                    }
                } else if picks {
                    "where the columns go"
                } else if after_word(&["join", "into", "update", "table"])
                    || (after_word(&["from"]) && !compares_from(&toks, i - 1))
                {
                    "where a table's name goes"
                } else if touches || around {
                    "as part of a name"
                } else if after_word(&["as"])
                    || (after.is_some_and(|a| a.is("asc") || a.is("desc"))
                        && !before.is_some_and(
                            |b| matches!(b.kind, Kind::Op(o) if ![",", "(", "."].contains(&o)),
                        ))
                {
                    "where a name goes"
                } else {
                    continue;
                };
                return Some(Misplaced::Name(*n, place.to_string()));
            }
            _ => {}
        }
    }
    let read_there = |n| {
        toks.iter()
            .any(|t| matches!(t.kind, Kind::Hole(k) | Kind::HoleInText(k) if k == n))
    };
    let holes = text.bytes().filter(|&b| b == 0).count();
    (0..holes).find(|&n| !read_there(n)).map(Misplaced::Comment)
}

/// A piece of the SQL as the database gets it.
#[derive(Debug, PartialEq)]
pub enum Sent {
    Text(String),
    /// MySQL's `in (?, ?, ?)`: as many as hole n has items.
    Marks(usize),
}

/// Which names of a statement stand for something worked out: `sum(price) as total`,
/// `price * qty total`, `with t(total) as (...)`. A column says of itself whether it holds
/// numbers; these don't.
fn worked_out(toks: &[Token]) -> Vec<&str> {
    let mut found: Vec<&str> = Vec::new();
    // A name given to such a name is one too: as many rounds as there are new ones.
    loop {
        let before = found.len();
        for (i, t) in toks.iter().enumerate().skip(1) {
            let Some(name) = t.name() else { continue };
            if found.contains(&name) || is_keyword(t) {
                continue;
            }
            // `... as total`, and `... total`, where something has ended.
            let last = &toks[i - 1];
            let end = if last.is("as") { i - 1 } else { i };
            let after_something = end < i
                || last.is("end")
                || is_closed(last)
                || last.name().is_some() && !is_keyword(last);
            // `price p`, `price as p`: only another name for the column.
            if after_something && !is_column(toks, name_start(toks, end), end, &found) {
                found.push(name);
            }
        }
        for (i, t) in toks.iter().enumerate() {
            // `with t(city, total) as (`
            if !t.op("(") || i < 2 || toks[i - 1].name().is_none() {
                continue;
            }
            let begins =
                toks[i - 2].is("with") || toks[i - 2].is("recursive") || toks[i - 2].op(",");
            let end = (i..toks.len()).find(|&k| toks[k].op(")"));
            if let Some(end) =
                end.filter(|&e| begins && toks.get(e + 1).is_some_and(|t| t.is("as")))
            {
                for t in &toks[i + 1..end] {
                    if let Some(name) = t.name().filter(|n| !found.contains(n)) {
                        found.push(name);
                    }
                }
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Can't it be the name of a column or a calculation, as it stands? (A name in quotes can.)
fn is_keyword(t: &Token) -> bool {
    const WORDS: &[&str] = &[
        "all",
        "and",
        "as",
        "asc",
        "between",
        "by",
        "case",
        "collate",
        "cross",
        "delete",
        "desc",
        "distinct",
        "else",
        "end",
        "escape",
        "except",
        "exists",
        "filter",
        "from",
        "full",
        "glob",
        "group",
        "having",
        "in",
        "inner",
        "insert",
        "intersect",
        "into",
        "is",
        "isnull",
        "join",
        "left",
        "like",
        "limit",
        "natural",
        "not",
        "notnull",
        "nulls",
        "offset",
        "on",
        "or",
        "order",
        "outer",
        "over",
        "recursive",
        "returning",
        "right",
        "select",
        "set",
        "then",
        "union",
        "update",
        "using",
        "values",
        "when",
        "where",
        "window",
        "with",
    ];
    matches!(&t.kind, Kind::Word(w) if WORDS.contains(&w.as_str()))
}

/// Can something end with this that isn't a name?
fn is_closed(t: &Token) -> bool {
    t.op(")") || matches!(t.kind, Kind::Number | Kind::Text | Kind::Hole(_))
}

/// Where the name that ends before token `end` begins: `o.price` is one.
fn name_start(toks: &[Token], end: usize) -> usize {
    let mut from = end.saturating_sub(1);
    while from >= 2 && toks[from - 1].op(".") {
        from -= 2;
    }
    from
}

/// Is `toks[from..to]`, a name or not, a column as it stands in its table?
fn is_column(toks: &[Token], from: usize, to: usize, worked_out: &[&str]) -> bool {
    let Some(name) = to.checked_sub(1).and_then(|k| toks[k].name()) else {
        return false;
    };
    let works = |t: &Token| {
        [
            "*", "/", "+", "-", "%", "||", "&", "|", "<<", ">>", "->", "->>",
        ]
        .iter()
        .any(|o| t.op(o))
    };
    // `price collate nocase` is the column; `sum(price) over w` isn't one.
    if from >= 2 && toks[from - 1].is("collate") {
        return is_column(toks, name_start(toks, from - 1), from - 1, worked_out);
    }
    !worked_out.iter().any(|w| w.eq_ignore_ascii_case(name))
        && !is_keyword(&toks[to - 1])
        && !["end", "null", "true", "false"].contains(&name)
        // `"price * 1"`, the name of a calculation that got none; `column2` of `values`.
        && !name.contains(['*', '/', '+', '|', '%', '('])
        && !(name.starts_with("column") && toks.iter().any(|t| t.is("values")))
        && !(from >= 1 && toks[from - 1].is("over"))
        && !(from >= 1 && works(&toks[from - 1]))
        && !toks.get(to).is_some_and(|t| t.op("(") || works(t))
}

/// Does token `k` close the parenthesis at `open`?
pub fn closes(toks: &[Token], open: usize, k: usize) -> bool {
    let mut depth = 0;
    for (n, t) in toks.iter().enumerate().take(k + 1).skip(open) {
        if t.op("(") {
            depth += 1;
        } else if t.op(")") {
            depth -= 1;
            if depth == 0 {
                return n == k;
            }
        }
    }
    false
}

/// How many commas of the parenthesis at `open` itself come before token `k`.
fn commas(toks: &[Token], open: usize, k: usize) -> usize {
    let (mut depth, mut n) = (0, 0);
    for t in &toks[open + 1..k] {
        if t.op("(") {
            depth += 1;
        } else if t.op(")") {
            depth -= 1;
        } else if t.op(",") && depth == 0 {
            n += 1;
        }
    }
    n
}

/// Where the item number `nth` of the parenthesis at `open` ends: at its comma, or the `)`.
fn item_end(toks: &[Token], open: usize, nth: usize) -> Option<usize> {
    let (mut depth, mut n) = (0, 0);
    for (k, t) in toks.iter().enumerate().skip(open + 1) {
        if t.op("(") {
            depth += 1;
        } else if t.op(")") && depth == 0 {
            return Some(k);
        } else if t.op(")") {
            depth -= 1;
        } else if t.op(",") && depth == 0 {
            if n == nth {
                return Some(k);
            }
            n += 1;
        }
    }
    None
}

/// The first `when` of the `case` at token `k` itself, past one inside it.
fn first_when(toks: &[Token], k: usize) -> Option<usize> {
    let mut inner = 0;
    (k + 1..toks.len()).find(|&j| {
        inner += i32::from(toks[j].is("case")) - i32::from(toks[j].is("end"));
        inner == 0 && toks[j].is("when")
    })
}

/// Is the `and` at token `k` the one of a `between low and`?
pub fn of_between(toks: &[Token], k: usize) -> bool {
    let mut inner = 0;
    for t in toks[..k].iter().rev() {
        if t.op(")") || t.is("end") {
            inner += 1;
        } else if t.op("(") || t.is("case") {
            inner -= 1;
            if inner < 0 {
                return false;
            }
        } else if inner == 0 && t.is("between") {
            return true;
        } else if inner == 0
            && ["and", "or", "where", "on", "having"]
                .iter()
                .any(|w| t.is(w))
        {
            return false;
        }
    }
    false
}

/// Is the value at token `i` part of a calculation: `{budget} / 4`, `({a}) * 2`?
fn beside_a_calculation(toks: &[Token], i: usize) -> bool {
    let (mut lo, mut hi) = (i, i);
    while lo >= 1 && toks[lo - 1].op("(") && toks.get(hi + 1).is_some_and(|t| t.op(")")) {
        (lo, hi) = (lo - 1, hi + 1);
    }
    let works = |t: &Token| ["*", "/", "+", "-", "%"].iter().any(|o| t.op(o));
    (lo >= 1 && works(&toks[lo - 1])) || toks.get(hi + 1).is_some_and(works)
}

/// Is the parenthesis at `open`, after a comma, one of the tables of a `from`?
fn among_tables(toks: &[Token], open: usize) -> bool {
    let begins = [
        "select", "from", "set", "values", "by", "where", "on", "having",
    ];
    let mut depth = 0;
    let list = toks[..open].iter().rev().find(|t| {
        depth += i32::from(t.op(")")) - i32::from(t.op("("));
        depth < 0 || depth == 0 && begins.iter().any(|w| t.is(w))
    });
    list.is_some_and(|t| t.is("from") || t.is("on"))
}

/// Does SQLite need the Decimal at token `i` as a number? It gets one as text, which keeps
/// every digit. A column of numbers takes the text as a number by itself, but a
/// calculation doesn't: for SQLite every number is less than every text, and equal to
/// none. So it stays text where it's stored, where it's read back, and where a column as it
/// stands in its table is asked for exactly this (`=`, `in`): that finds every digit of a
/// column of texts, and the column's index.
fn needs_a_number(toks: &[Token], i: usize, worked_out: &[&str]) -> bool {
    let exactly = |t: &Token| ["=", "==", "<>", "!="].iter().any(|o| t.op(o));
    let orders = |t: &Token| ["<", ">", "<=", ">="].iter().any(|o| t.op(o));
    let column_before = |end: usize| is_column(toks, name_start(toks, end), end, worked_out);
    let column_after = |from: usize| {
        let mut end = from + 1;
        while toks.get(end).is_some_and(|t| t.op(".")) {
            end += 2;
        }
        end <= toks.len() && column_before(end)
    };

    // `({a})` is what's in it: not the list of an `in`, nor what a function gets.
    let (mut lo, mut hi) = (i, i);
    while lo >= 2
        && toks[lo - 1].op("(")
        && toks.get(hi + 1).is_some_and(|t| t.op(")"))
        && !toks[lo - 2].is("in")
        && (toks[lo - 2].name().is_none() || is_keyword(&toks[lo - 2]))
    {
        (lo, hi) = (lo - 1, hi + 1);
    }

    // `case ... then {a} end`, `coalesce(price, {a})`: what is compared with the whole?
    // Its value goes on as it is, so it's a number, unless it's what a row gets.
    let clause = toks[..i].iter().rev().find_map(|t| {
        [
            "select",
            "where",
            "having",
            "on",
            "set",
            "values",
            "returning",
            "by",
        ]
        .into_iter()
        .find(|w| t.is(w))
    });
    let stored = matches!(clause, Some("set" | "values") | None);

    let before = lo.checked_sub(1).map(|k| &toks[k]);
    let after = toks.get(hi + 1);
    if before.is_some_and(orders) || after.is_some_and(orders) {
        return true;
    }
    if before.is_some_and(exactly) {
        return !column_before(lo - 1);
    }
    if after.is_some_and(exactly) {
        return !column_after(hi + 2);
    }
    // `price is {a}`, `is not`, `is distinct from`, and the other way round.
    let passes = |t: &Token| t.is("not") || t.is("distinct") || t.is("from");
    let is = toks[..lo].iter().rposition(|t| !passes(t));
    if let Some(is) = is.filter(|&k| toks[k].is("is")) {
        return !column_before(is);
    }
    if after.is_some_and(|t| t.is("is")) {
        let other = toks[hi + 2..].iter().position(|t| !passes(t));
        return !other.is_some_and(|k| column_after(hi + 2 + k));
    }
    // `{a} in (select price ...)` compares as `=` does; the items of a list are only values.
    let at = hi + 1 + usize::from(after.is_some_and(|t| t.is("not")));
    if toks.get(at).is_some_and(|t| t.is("in")) {
        let chosen = at + 3 + usize::from(toks.get(at + 3).is_some_and(|t| t.is("distinct")));
        let one = !toks[at..]
            .iter()
            .any(|t| ["union", "except", "intersect"].iter().any(|w| t.is(w)));
        return !(one && toks.get(at + 2).is_some_and(|t| t.is("select")) && column_after(chosen));
    }
    // `case price when {a}` and `case {a} when price`: compared as with `=`.
    if before.is_some_and(|t| t.is("when")) {
        let mut inner = 0;
        let case = (0..lo - 1).rev().find(|&k| {
            if toks[k].is("end") {
                inner += 1;
            } else if toks[k].is("case") {
                inner -= 1;
            }
            inner < 0
        });
        let first = case.and_then(|k| Some((k, first_when(toks, k)?)));
        return first.is_some_and(|(k, when)| when > k + 1 && !column_before(when));
    }
    if before.is_some_and(|t| t.is("case")) {
        let when = toks[hi..].iter().position(|t| t.is("when"));
        return !when.is_some_and(|k| column_after(hi + k + 1));
    }
    if before.is_some_and(|t| t.is("between")) || after.is_some_and(|t| t.is("between")) {
        return true;
    }
    if before.is_some_and(|t| t.is("and")) && of_between(toks, lo - 1) {
        return true;
    }
    if before.is_some_and(|t| t.is("then") || t.is("else")) {
        return !stored;
    }

    // What the nearest open parenthesis belongs to.
    let Some(open) = around(toks, i) else {
        return false;
    };
    let Some(owner) = open.checked_sub(1).map(|k| &toks[k]) else {
        return false;
    };
    if owner.is("in") {
        let not = open >= 2 && toks[open - 2].is("not");
        return !column_before(open - 1 - usize::from(not));
    }
    // `price * 1 > (select {a})`.
    if (exactly(owner) || orders(owner)) && toks[open + 1].is("select") {
        return !column_before(open - 1);
    }
    // `from orders, (select {a} as v) x`: a column with a name, which the query compares with
    // whatever it likes. (After `as`, `from` and `join`: below.)
    if owner.op(",") && toks[open + 1].is("select") && among_tables(toks, open) {
        return true;
    }
    // `(qty, price) in ((1, {a}), (2, {b}))`, `price in (values ({a}))`.
    if owner.is("values") || owner.op(",") || owner.op("(") {
        if let Some(up) = around(toks, open).filter(|&up| up >= 1) {
            let asks = &toks[up - 1];
            // `with x(v) as (values ({a}))` and `from orders, (values ({a})) x`: the same.
            let tables = asks.op(",") && among_tables(toks, up);
            if tables
                || ["as", "materialized", "from", "join"]
                    .iter()
                    .any(|w| asks.is(w))
            {
                return true;
            }
            if asks.is("in") || exactly(asks) || orders(asks) {
                let not = up >= 2 && toks[up - 2].is("not");
                return !column_before(up - 1 - usize::from(not));
            }
        }
    }
    // `(city, price) = ({b}, {a})`: each with the one in the same place.
    let close = (i..toks.len()).find(|&k| closes(toks, open, k));
    let nth = commas(toks, open, i);
    let other = if (exactly(owner) || orders(owner)) && open >= 2 && toks[open - 2].op(")") {
        (0..open - 2)
            .rev()
            .find(|&k| toks[k].op("(") && closes(toks, k, open - 2))
    } else {
        close
            .filter(|&k| {
                toks.get(k + 1).is_some_and(|t| exactly(t) || orders(t))
                    && toks.get(k + 2).is_some_and(|t| t.op("("))
                    && (owner.name().is_none() || is_keyword(owner))
            })
            .map(|k| k + 2)
    };
    if let Some(other) = other {
        return !item_end(toks, other, nth).is_some_and(column_before);
    }
    match owner.name() {
        Some("max" | "min" | "sum" | "total" | "avg" | "abs" | "round") => true,
        // `insert into t (a) values (...)`, `select (...)`, `and (...)` aren't calls.
        Some(
            "values" | "select" | "and" | "or" | "not" | "where" | "having" | "on" | "set" | "by",
        )
        | None => false,
        Some(_) => !stored,
    }
}

/// What a number put into SQL text that the program wrote needs there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    /// As it is.
    AsItIs,
    /// A space before it: `-{n}` with a number below 0 is `--1`, and the database takes the
    /// rest of the line for a comment.
    Apart,
    /// Quotes around it: SQLite reads `12345678901234567890.25` as a Float, and only a text
    /// keeps its digits.
    Quoted,
}

/// For a text that isn't given its values apart (`db.run("... {n} ...")`): what each number
/// in it needs.
pub fn joined(text: &str, dialect: Dialect, holes: &[Hole]) -> Vec<Joined> {
    let toks = read(text, dialect);
    let mut out = vec![Joined::AsItIs; holes.len()];
    let worked_out = match dialect {
        Dialect::Sqlite => worked_out(&toks),
        _ => Vec::new(),
    };
    for (i, t) in toks.iter().enumerate() {
        let Kind::Hole(n) = t.kind else { continue };
        let minus = i >= 1 && toks[i - 1].op("-") && toks[i - 1].end == t.start;
        if minus {
            out[n] = Joined::Apart;
        } else if dialect == Dialect::Sqlite
            && holes[n] == Hole::Exact
            && !beside_a_calculation(&toks, i)
            && !needs_a_number(&toks, i, &worked_out)
        {
            out[n] = Joined::Quoted;
        }
    }
    out
}

/// The SQL with a placeholder for each value, and which value goes to each.
/// `same`: for each hole, the first one that is the same variable
/// (PostgreSQL can use one placeholder twice).
pub fn placeholders(
    text: &str,
    dialect: Dialect,
    holes: &[Hole],
    same: &[usize],
) -> (Vec<Sent>, Vec<usize>) {
    let toks = read(text, dialect);
    let mut out: Vec<Sent> = Vec::new();
    let mut now = String::new();
    let mut order: Vec<usize> = Vec::new();
    let mut from = 0;
    let worked_out = if dialect == Dialect::Sqlite
        && holes
            .iter()
            .any(|h| matches!(h, Hole::Exact | Hole::ManyExact))
    {
        worked_out(&toks)
    } else {
        Vec::new()
    };
    // The places in `order` of values sent as text.
    let mut as_text = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Kind::Hole(n) = t.kind else { continue };
        let n_same = same.get(n).copied().unwrap_or(n);
        let inside = i >= 2
            && toks[i - 1].op("(")
            && toks[i - 2].is("in")
            && toks.get(i + 1).is_some_and(|a| a.op(")"));
        let list = matches!(holes[n], Hole::Many | Hole::ManyExact) && inside;
        let not = list && i >= 3 && toks[i - 3].is("not");
        // `in ({ids})` as a whole, when it's written another way.
        let whole = if not {
            toks[i.max(3) - 3].start
        } else {
            toks[i.max(2) - 2].start
        };
        // `{city} is null`: PostgreSQL can't tell the type of a value from
        // that, nor may it share the one of `c.city = {city}`.
        let mut next = toks[i + 1..].iter();
        let untyped = dialect == Dialect::Postgres
            && next.next().is_some_and(|t| t.is("is"))
            && next.find(|t| !t.is("not")).is_some_and(|t| t.is("null"));
        let mut mark = |order: &mut Vec<usize>| -> String {
            if untyped {
                as_text.push(order.len());
                order.push(n);
                return format!("${}::text", order.len());
            }
            if dialect == Dialect::Postgres {
                let mut all = order.iter().enumerate();
                let before = all.find(|(i, o)| **o == n_same && !as_text.contains(i));
                let at = before.map(|(i, _)| i).unwrap_or_else(|| {
                    order.push(n_same);
                    order.len() - 1
                });
                return format!("${}", at + 1);
            }
            order.push(n);
            "?".into()
        };
        match dialect {
            Dialect::Postgres if list => {
                now.push_str(&text[from..whole]);
                let mark = mark(&mut order);
                let how = if not { "<> all" } else { "= any" };
                now.push_str(&format!("{how}({mark})"));
                from = toks[i + 1].end;
            }
            Dialect::Sqlite if list => {
                now.push_str(&text[from..t.start]);
                let mark = mark(&mut order);
                let value = if holes[n] == Hole::ManyExact && needs_a_number(&toks, i, &worked_out)
                {
                    "cast(value as numeric)"
                } else {
                    "value"
                };
                now.push_str(&format!("select {value} from json_each({mark})"));
                from = t.end;
            }
            Dialect::MySql if list => {
                now.push_str(&text[from..t.start]);
                out.push(Sent::Text(std::mem::take(&mut now)));
                out.push(Sent::Marks(n));
                order.push(n);
                from = t.end;
            }
            _ => {
                now.push_str(&text[from..t.start]);
                let mark = mark(&mut order);
                if dialect == Dialect::MySql && holes[n] == Hole::Bytes {
                    now.push_str(&format!("unhex({mark})"));
                } else if dialect == Dialect::Sqlite
                    && holes[n] == Hole::Exact
                    && toks.iter().any(|t| t.op("/"))
                    && (beside_a_calculation(&toks, i) || needs_a_number(&toks, i, &worked_out))
                {
                    // 10.00 as a number is the whole number 10 there, and 10 / 4 is 2.
                    now.push_str(&format!("cast({mark} as real)"));
                } else if dialect == Dialect::Sqlite
                    && holes[n] == Hole::Exact
                    && needs_a_number(&toks, i, &worked_out)
                {
                    now.push_str(&format!("cast({mark} as numeric)"));
                } else {
                    now.push_str(&mark);
                }
                from = t.end;
            }
        }
    }
    now.push_str(&text[from..]);
    out.push(Sent::Text(now));
    (out, order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str, d: Dialect) -> Vec<Kind> {
        read(text, d).into_iter().map(|t| t.kind).collect()
    }

    fn word(w: &str) -> Kind {
        Kind::Word(w.into())
    }

    /// The SQL that SQLite gets, with every `{}` a Decimal and every `{all}` a list of them.
    fn priced(text: &str) -> String {
        let mut holes = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find('{') {
            let many = rest[at..].starts_with("{all}");
            holes.push(if many { Hole::ManyExact } else { Hole::Exact });
            rest = &rest[at + 1..];
        }
        let text = text.replace("{all}", "\0").replace("{}", "\0");
        let same: Vec<usize> = (0..holes.len()).collect();
        let (sent, _) = placeholders(&text, Dialect::Sqlite, &holes, &same);
        let Sent::Text(out) = &sent[0] else {
            panic!("{sent:?}")
        };
        out.replace("cast(? as numeric)", "N")
            .replace("cast(value as numeric)", "N")
            .replace("cast(? as real)", "R")
            .replace("json_each(?)", "list")
    }

    /// SQLite gets a Decimal as a number (N) beside what is worked out, and as text (?)
    /// where it's kept or where a column is asked for exactly this.
    /// `db.run("... {n} ...")`: the numbers are written into the SQL itself.
    #[test]
    fn numbers_written_into_the_text() {
        use Joined::*;
        let one = |sql: &str, d, hole| joined(&sql.replace("{}", &HOLE.to_string()), d, &[hole])[0];
        for d in [Dialect::Sqlite, Dialect::Postgres, Dialect::MySql] {
            for hole in [Hole::One, Hole::Exact] {
                assert_eq!(
                    one("select 1 from t where age > 30 -{} and b", d, hole),
                    Apart
                );
                assert_eq!(one("select -{}", d, hole), Apart);
            }
            assert_eq!(one("select 30 - {}", d, Hole::One), AsItIs);
            assert_eq!(one("select 30 /*-*/{}", d, Hole::One), AsItIs);
            assert_eq!(one("insert into t (a) values ({})", d, Hole::One), AsItIs);
        }
        let price = |sql, d| one(sql, d, Hole::Exact);
        assert_eq!(
            price("insert into t (a) values ({})", Dialect::Sqlite),
            Quoted
        );
        assert_eq!(price("update t set a = {}", Dialect::Sqlite), Quoted);
        assert_eq!(
            price("insert into t (a) values ({})", Dialect::Postgres),
            AsItIs
        );
        assert_eq!(
            price("select 1 from t where a * 2 > {}", Dialect::Sqlite),
            AsItIs
        );
        assert_eq!(
            price("select 1 from t where a > {} * 2", Dialect::Sqlite),
            AsItIs
        );
    }

    /// mysqldump writes every view in `/*!50001 ... */`, which MySQL runs.
    #[test]
    fn comments_that_mysql_runs() {
        let words = |sql, d| read(sql, d).len();
        assert_eq!(words("/*!50001 create view v */;", Dialect::MySql), 4);
        assert_eq!(words("/*M!100100 create view v */;", Dialect::MySql), 4);
        assert_eq!(words("/*!create */ /* no */ view", Dialect::MySql), 2);
        assert_eq!(words("select 2 * /* no */ 3", Dialect::MySql), 4);
        assert_eq!(words("/*!50001 create view v */;", Dialect::Sqlite), 1);
        // A text by the numbers of its letters, in PostgreSQL.
        assert_eq!(
            words("select U&'\\0041', u&\"d\\0061ta\"", Dialect::Postgres),
            4
        );
        assert_eq!(words("select u & 'a'", Dialect::Postgres), 4);
    }

    #[test]
    fn a_decimal_is_a_number_beside_a_calculation() {
        for number in [
            "select 1 from t where price * qty > {}",
            "select 1 from t where price > {}",
            "select 1 from t where {} <= t.price",
            "select 1 from t where price * qty = {}",
            "select 1 from t where (round(price, 2), qty) < ({}, 0)",
            "select 1 from t where (qty, round(price, 2)) = (0, {})",
            "select 1 from t where (coalesce(qty, 0), price * 1) = (0, {})",
            "select 1 from t where price between round(coalesce(discount, 0) * 0.5 + 1 - 2 + 3, 2) and {}",
            "select 1 from t where price between case when a and b then 1 else 2 end and {}",
            "select case (case vip when 1 then price * 1 else 0 end) when {} then 1 end from t",
            "select 1 from t where {} = round(price, 2)",
            "select 1 from t, (select {} as v) x where price * qty < x.v",
            "select 1 from t join s on s.id = t.id, (select {} as v) x where price * qty < x.v",
            "select 1 from t, (values ({})) x where price * qty < x.column1",
            "with x(v) as (values ({})) select 1 from t, x where price * qty < x.v",
            "with x(v) as materialized (values ({})) select 1 from t, x where price * qty < x.v",
            "select 1 from t where {} = price * qty",
            "select 1 from t where round(price, 2) in ({all})",
            "select 1 from t where price * qty not in ({all})",
            "select 1 from t where price + 1 in (3, {})",
            "select 1 from t where price between 1 and {}",
            "select sum(price) as total from t group by city having total = {}",
            "select sum(price) total from t group by city having total <> {}",
            "select price * qty total from t where total in ({all})",
            "select price * qty as \"the total\" from t where \"the total\" in ({all})",
            "select 1 from (select total as t2 from (select -price as total from t)) where t2 = {}",
            "with s(city, total) as (select city, sum(price) from t) select 1 from s where s.total = {}",
            "select 1 from t where case when qty > 1 then price else 0 end = {}",
            "select case when qty > 1 then {} else 0 end as least from t",
            "select case when qty > 1 then price end least from t where least = {}",
            "select 1 from t where max(price, {}) = price",
            "select 1 from t where coalesce(price, {}) > 5",
            "update t set dear = price > {}",
            "update t set dear = 1 where price * qty = {}",
            "select 1 from t where price * qty is {}",
        ] {
            assert!(!priced(number).contains('?'), "{}", priced(number));
        }
        for text in [
            "insert into t (price) values ({})",
            "insert into t (price, qty) values (1, 2), ({}, 3)",
            "update t set price = {}",
            "update t set qty = qty * 2, price = {}",
            "update t set price = coalesce({}, price)",
            "update t set price = case when qty > 1 then {} else price end",
            "select {} from t",
            "select {} as paid from t",
            "select 1 from t where price = {}",
            "select 1 from t where {} = o.price",
            "select 1 from t where o.price <> {} and qty * 2 > 5",
            "select price * qty from orders where price = {}",
            "select count(*) from orders where price = {}",
            "select price as p from orders o where p in ({all})",
            "select 1 from t where price in ({all})",
            "select 1 from t where price not in ({}, 3)",
            "select sum(qty) as n from t where price = {}",
            "select 1 from (select 1) t where price = {}",
            "select 1 from t where price is {}",
        ] {
            assert!(!priced(text).contains('N'), "{}", priced(text));
        }
    }

    #[test]
    fn words_names_and_texts() {
        let all = kinds(
            "SELECT \"Order\".id, 'it''s' -- {no}\n FROM x /* a /* b */ c */ where n>=1.5e-3",
            Dialect::Postgres,
        );
        let want = vec![
            word("select"),
            Kind::Name("Order".into()),
            Kind::Op("."),
            word("id"),
            Kind::Op(","),
            Kind::Text,
            word("from"),
            word("x"),
            word("where"),
            word("n"),
            Kind::Op(">="),
            Kind::Number,
        ];
        assert_eq!(all, want);
    }

    #[test]
    fn each_database_quotes_its_own_way() {
        use Dialect::*;
        assert_eq!(kinds("\"a\"", MySql), [Kind::Text]);
        assert_eq!(
            kinds("'a\\'b' `c``d`", MySql),
            [Kind::Text, Kind::Name("c`d".into())]
        );
        assert_eq!(kinds("'a\\' b", Sqlite), [Kind::Text, word("b")]);
        assert_eq!(kinds("[a b]", Sqlite), [Kind::Name("a b".into())]);
        assert_eq!(kinds("[", Postgres), [Kind::Op("[")]);
        assert_eq!(
            kinds("$$a ' b$$ $x$ $$ $x$", Postgres),
            [Kind::Text, Kind::Text]
        );
        assert_eq!(kinds("E'a\\'b' x'ff'", Postgres), [Kind::Text, Kind::Text]);
        assert_eq!(kinds("a # b\nc", MySql), [word("a"), word("c")]);
        assert_eq!(kinds("a /* b /* */ c", MySql), [word("a"), word("c")]);
        assert_eq!(kinds("$ $a", Postgres), [Kind::Odd, Kind::Odd, word("a")]);
        assert_eq!(kinds("\\ 'open", Postgres), [Kind::Odd, Kind::Text]);
        assert_eq!(
            kinds("0x1f .5 été", Sqlite),
            [Kind::Number, Kind::Number, word("été")]
        );
    }

    #[test]
    fn placeholders_already_there() {
        use Dialect::*;
        assert_eq!(kinds("$1 a::int", Postgres)[0], Kind::Param);
        assert_eq!(kinds("a ? b", Postgres)[1], Kind::Op("?"));
        assert_eq!(kinds("?", MySql), [Kind::Param]);
        assert_eq!(kinds("?2 :city @a $b", Sqlite), vec![Kind::Param; 4]);
    }

    fn sent(text: &str, d: Dialect, holes: &[Hole]) -> (String, Vec<usize>) {
        let same: Vec<usize> = (0..holes.len()).collect();
        let (parts, order) = placeholders(text, d, holes, &same);
        let one = |p: Sent| match p {
            Sent::Text(t) => t,
            Sent::Marks(n) => format!("<{n}>"),
        };
        (parts.into_iter().map(one).collect(), order)
    }

    #[test]
    fn values_get_placeholders() {
        use Dialect::*;
        use Hole::*;
        let q = "a = \0 and b = \0";
        assert_eq!(
            sent(q, Postgres, &[One, One]),
            ("a = $1 and b = $2".into(), vec![0, 1])
        );
        assert_eq!(
            sent(q, Sqlite, &[One, One]),
            ("a = ? and b = ?".into(), vec![0, 1])
        );
        // The same variable twice.
        let (parts, order) = placeholders(q, Postgres, &[One, One], &[0, 0]);
        assert_eq!(parts, [Sent::Text("a = $1 and b = $1".into())]);
        assert_eq!(order, [0]);
        // Whether it's NULL: a value of its own, as text.
        let (parts, order) = placeholders(
            "\0 is not null or a = \0 or \0 is null",
            Postgres,
            &[One; 3],
            &[0, 0, 0],
        );
        assert_eq!(
            parts,
            [Sent::Text(
                "$1::text is not null or a = $2 or $3::text is null".into()
            )]
        );
        assert_eq!(order, [0, 0, 2]);
        assert_eq!(sent("\0 is null", MySql, &[One]).0, "? is null");
        assert_eq!(sent("b = \0", MySql, &[Bytes]).0, "b = unhex(?)");
        assert_eq!(sent("b = \0", Postgres, &[Bytes]).0, "b = $1");
    }

    #[test]
    fn lists_go_in_in() {
        use Dialect::*;
        use Hole::*;
        let q = "id in (\0) and x not in (\0) and tags = \0";
        let all = [Many, Many, Many];
        assert_eq!(
            sent(q, Postgres, &all).0,
            "id = any($1) and x <> all($2) and tags = $3"
        );
        assert_eq!(
            sent(q, Sqlite, &all).0,
            "id in (select value from json_each(?)) and x not in (select value from json_each(?)) and tags = ?"
        );
        assert_eq!(
            sent(q, MySql, &all).0,
            "id in (<0>) and x not in (<1>) and tags = ?"
        );
        // One value, or two: as they are.
        assert_eq!(
            sent("id in (\0, \0)", Postgres, &[One, One]).0,
            "id in ($1, $2)"
        );
        assert_eq!(sent("in (\0)", Postgres, &[Many]).0, "= any($1)");
    }

    #[test]
    fn values_where_none_can_go() {
        let at = |q: &str| misplaced(q, Dialect::Postgres);
        let name = |n, place: &str| Some(Misplaced::Name(n, place.into()));
        assert_eq!(at("select a from t where a = \0 limit \0"), None);
        assert_eq!(at("select \0 as x"), None);
        assert_eq!(
            at("where a = \0 and b like '%\0%'"),
            Some(Misplaced::Quoted(1))
        );
        assert_eq!(at("a = $$ \0 $$"), Some(Misplaced::Quoted(0)));
        assert_eq!(at("where a = $1"), Some(Misplaced::Param(10, 12)));
        assert_eq!(at("order by \0"), name(0, "after `order by`"));
        assert_eq!(at("group by \0"), name(0, "after `group by`"));
        assert_eq!(at("order by a, \0 desc"), name(0, "where a name goes"));
        assert_eq!(at("select \0 from t"), name(0, "where the columns go"));
        assert_eq!(at("select 1 from \0"), name(0, "where a table's name goes"));
        assert_eq!(at("select 1 from t_\0"), name(0, "as part of a name"));
        assert_eq!(at("select t.\0"), name(0, "as part of a name"));
        assert_eq!(at("select 1 as \0"), name(0, "where a name goes"));
        let by = name(0, "where a name goes");
        assert_eq!(at("select 1 from t order by a, \0 desc"), by);
        // Places for a value, each refused once.
        for right in [
            "select 1 from t order by city = \0 desc, name",
            "select 1 from t where city is distinct from \0",
            "select 1 from t where city is not distinct from \0",
            "select extract(year from \0)",
            "select substring(a from \0)",
            "select trim(both 'x' from \0)",
        ] {
            assert_eq!(at(right), None, "{right}");
        }
        assert!(at("select distinct a from \0").is_some());
        assert!(at("select extract(year from b) from \0").is_some());
        assert_eq!(at("a = \0 -- \0\n and b = \0"), Some(Misplaced::Comment(1)));
        assert_eq!(at("a = \0 /* \0 */"), Some(Misplaced::Comment(1)));
        // In a comment nobody reads it, and it still counts.
        assert_eq!(at("-- \0\n/* \0 */ a = '\0'"), Some(Misplaced::Quoted(2)));
    }
}

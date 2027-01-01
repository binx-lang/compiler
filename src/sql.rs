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
    while i < b.len() {
        let start = i;
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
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
                } else if after_word(&["from", "join", "into", "update", "table"]) {
                    "where a table's name goes"
                } else if touches || around {
                    "as part of a name"
                } else if after_word(&["as"]) || after.is_some_and(|a| a.is("asc") || a.is("desc"))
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

/// `price * qty > {least}`, `sum(price) < {most}`: is what the value at `i` is compared
/// with worked out? A column says of itself whether it holds numbers, and SQLite takes the
/// value as one then. A calculation doesn't, and for SQLite every number is less than
/// every text. (Beside a column it stays text: that keeps every digit, and finds the
/// column's index.)
fn beside_a_calculation(toks: &[Token], i: usize) -> bool {
    let compares = |t: &Token| {
        ["=", "==", "<", ">", "<=", ">=", "<>", "!="]
            .iter()
            .any(|o| t.op(o))
    };
    let works = |t: &Token| ["*", "/", "+", "-", "%"].iter().any(|o| t.op(o));
    // What ends before token `at`.
    let left = |at: usize| {
        let Some(last) = at.checked_sub(1).map(|k| &toks[k]) else {
            return false;
        };
        // `o.price`: one name.
        let mut from = at - 1;
        while from >= 2 && toks[from - 1].op(".") {
            from -= 2;
        }
        last.op(")") || from >= 1 && works(&toks[from - 1])
    };
    // What begins at token `at`.
    let right = |mut at: usize| {
        while toks.get(at + 1).is_some_and(|t| t.op(".")) {
            at += 2;
        }
        toks.get(at).is_some_and(|t| t.op("("))
            || toks.get(at + 1).is_some_and(|t| t.op("(") || works(t))
    };
    let mut from = i;
    while from >= 1 && compares(&toks[from - 1]) {
        from -= 1;
    }
    let mut to = i + 1;
    while toks.get(to).is_some_and(compares) {
        to += 1;
    }
    // `price * qty between {a} and {b}`
    let between = |at: usize| {
        let not = at >= 1 && toks[at - 1].is("not");
        left(at - usize::from(not))
    };
    from < i && left(from)
        || to > i + 1 && right(to)
        || i >= 1 && toks[i - 1].is("between") && between(i - 1)
        || i >= 3 && toks[i - 1].is("and") && toks[i - 3].is("between") && between(i - 3)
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
    // The places in `order` of values sent as text.
    let mut as_text = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Kind::Hole(n) = t.kind else { continue };
        let n_same = same.get(n).copied().unwrap_or(n);
        let inside = i >= 2
            && toks[i - 1].op("(")
            && toks[i - 2].is("in")
            && toks.get(i + 1).is_some_and(|a| a.op(")"));
        let list = holes[n] == Hole::Many && inside;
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
                now.push_str(&format!("select value from json_each({mark})"));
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
                    && beside_a_calculation(&toks, i)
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
        assert_eq!(at("a = \0 -- \0\n and b = \0"), Some(Misplaced::Comment(1)));
        assert_eq!(at("a = \0 /* \0 */"), Some(Misplaced::Comment(1)));
        // In a comment nobody reads it, and it still counts.
        assert_eq!(at("-- \0\n/* \0 */ a = '\0'"), Some(Misplaced::Quoted(2)));
    }
}

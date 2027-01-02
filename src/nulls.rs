//! What a condition in SQL says about NULL: after `where city = 'Laval'` no row has an empty
//! `city`, and after `left join users u ... where u.id is not null` every row has a user.
//!
//! Each condition gives two lists of places (a column of a table, or the table itself: that
//! the row has one). `sure`: never NULL in a row for which the condition is true. `maybe`: the
//! condition speaks of it in a way that isn't followed here, so nothing may be said of it, in
//! either direction. What's in neither can be NULL as before.

use crate::sql::{closes, of_between, Kind, Token};
use std::collections::BTreeSet;

/// Table number n of the query, and column number m of it; without a column, that the row has
/// this table at all.
pub type Place = (usize, Option<usize>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub sure: BTreeSet<Place>,
    pub maybe: BTreeSet<Place>,
}

impl Facts {
    /// A column that isn't NULL is of a row that's there.
    pub fn is_there(&mut self, (table, column): Place) {
        self.sure.insert((table, column));
        self.sure.insert((table, None));
    }

    /// Both conditions are true.
    pub fn and(mut self, other: Facts) -> Facts {
        self.sure.extend(other.sure);
        self.maybe.extend(other.maybe);
        self.tidy()
    }

    /// One of them is true.
    fn or(self, other: Facts) -> Facts {
        let of = |f: &Facts, p: &Place| f.sure.contains(p) || f.maybe.contains(p);
        let all = self.sure.iter().chain(&self.maybe);
        let both: BTreeSet<Place> = all.filter(|p| of(&other, p)).copied().collect();
        let sure = self.sure.intersection(&other.sure).copied().collect();
        Facts { sure, maybe: both }.tidy()
    }

    fn tidy(mut self) -> Facts {
        self.maybe.retain(|p| !self.sure.contains(p));
        self
    }

    pub fn unsure(mut self) -> Facts {
        self.maybe.append(&mut self.sure);
        self
    }
}

/// `place` finds the column that these tokens name: `city`, `o.city`, `shop.orders.city`.
pub struct Reader<'a> {
    pub mysql: bool,
    pub place: &'a dyn Fn(&[Token]) -> Option<Place>,
}

/// With one of these in it, an expression can have a value though a part of it is NULL.
const ODD: &[&str] = &[
    "is",
    "or",
    "xor",
    "and",
    "not",
    "case",
    "when",
    "then",
    "else",
    "end",
    "distinct",
    "exists",
    "any",
    "some",
    "all",
    "isnull",
    "notnull",
    "over",
    "filter",
    "within",
    "unknown",
    "symmetric",
    "select",
    "from",
    "as",
    "in",
    "between",
    "array",
    "row",
    "using",
    "default",
];

/// Functions that give NULL as soon as something they get is NULL.
const STRICT: &[&str] = &[
    "lower",
    "upper",
    "length",
    "char_length",
    "character_length",
    "octet_length",
    "trim",
    "ltrim",
    "rtrim",
    "btrim",
    "abs",
    "round",
    "ceil",
    "ceiling",
    "floor",
    "sqrt",
    "substr",
    "substring",
    "replace",
    "instr",
    "strpos",
    "reverse",
    "md5",
    "sign",
    "mod",
    "power",
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "date_trunc",
    "to_char",
    "unaccent",
];

/// Words that compare two values: NULL when one of them is.
const LIKE: &[&str] = &[
    "like", "ilike", "glob", "regexp", "rlike", "similar", "match",
];

const COMPARE: &[&str] = &[
    "=", "==", "<>", "!=", "<", ">", "<=", ">=", "~", "~*", "!~", "!~*", "@>", "<@", "@@",
];

/// What MySQL counts an `interval 7 day` in; also `day_hour`.
const UNITS: &[&str] = &[
    "microsecond",
    "second",
    "minute",
    "hour",
    "day",
    "week",
    "month",
    "quarter",
    "year",
];

fn is_unit(t: &Token) -> bool {
    matches!(&t.kind, Kind::Word(w) if w.split('_').all(|p| UNITS.contains(&p)))
}

/// The tokens that name the column which is all that `toks` is: `city`, `(o.city)`,
/// `city collate nocase`, `city::text`.
pub fn column(toks: &[Token]) -> Option<&[Token]> {
    let first = toks.first()?;
    if first.op("(") {
        return column(&toks[1..past(toks, 0).max(2) - 1]);
    }
    first.name()?;
    let mut k = 1;
    while toks.get(k).is_some_and(|t| t.op(".")) && k + 1 < toks.len() {
        k += 2;
    }
    let ends = toks.get(k).is_none_or(|t| t.is("collate") || t.op("::"));
    ends.then_some(&toks[..k])
}

/// The place after the parenthesis that token `open` begins.
pub fn past(toks: &[Token], open: usize) -> usize {
    let close = (open + 1..toks.len()).find(|&k| closes(toks, open, k));
    close.map_or(toks.len(), |k| k + 1)
}

/// Without the parentheses around all of it.
fn bare(mut toks: &[Token]) -> &[Token] {
    while let [open, inner @ .., _] = toks {
        if !open.op("(") || !closes(toks, 0, toks.len() - 1) {
            break;
        }
        toks = inner;
    }
    toks
}

/// Which tokens aren't inside parentheses, brackets or a `case ... end`.
fn top(toks: &[Token]) -> Vec<usize> {
    let mut depth = 0i32;
    let mut out = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let (open, close) = (
            t.op("(") || t.op("[") || t.is("case"),
            t.op(")") || t.op("]") || depth > 0 && t.is("end"),
        );
        depth -= i32::from(close);
        if depth == 0 && !open && !close {
            out.push(k);
        }
        depth += i32::from(open);
    }
    out
}

/// The parts of `toks` between the tokens `at`.
fn parts(toks: &[Token], at: Vec<usize>) -> Vec<&[Token]> {
    let mut from = 0;
    let mut out = Vec::new();
    for end in at.into_iter().chain([toks.len()]) {
        out.push(&toks[from..end]);
        from = end + 1;
    }
    out
}

impl Reader<'_> {
    /// How many tokens from `k` on belong to a value, and name no column though they look like
    /// one: `date '2026-01-01'`, the `day` of `interval 7 day`, `at time zone`.
    fn no_column(&self, toks: &[Token], k: usize) -> usize {
        let is = |n: usize, w: &str| toks.get(k + n).is_some_and(|t| t.is(w));
        let text = |n: usize| toks.get(k + n).is_some_and(|t| t.kind == Kind::Text);
        if !matches!(toks[k].kind, Kind::Word(_)) {
            return 0;
        }
        if is(0, "at") && is(1, "time") && is(2, "zone") {
            return 3;
        }
        if text(1) {
            let unit = is(0, "interval") && toks.get(k + 2).is_some_and(is_unit);
            return 2 + usize::from(unit);
        }
        // The unit after `interval`, and one value.
        let counts = |i: usize| toks[i].is("interval") && self.one_value(toks, i + 1) == k;
        let unit = self.mysql && is_unit(&toks[k]) && (0..k).any(counts);
        usize::from(unit || self.mysql && is(0, "interval"))
    }

    /// The place after the value at `k`: `7`, `-n`, `(a + 1)`, `greatest(a, b)`.
    fn one_value(&self, toks: &[Token], mut k: usize) -> usize {
        while toks.get(k).is_some_and(|t| t.op("-") || t.op("+")) {
            k += 1;
        }
        if toks.get(k).is_some_and(|t| t.op("(")) {
            return past(toks, k);
        }
        k += 1;
        while toks.get(k).is_some_and(|t| t.op(".")) {
            k += 2;
        }
        match toks.get(k).is_some_and(|t| t.op("(")) {
            true => past(toks, k),
            false => k,
        }
    }

    /// What's known of a row for which the condition `toks` is true.
    pub fn when_true(&self, toks: &[Token]) -> Facts {
        self.truth(toks, false, 0)
    }

    /// `not`: the condition is false, and not NULL.
    fn truth(&self, toks: &[Token], not: bool, deep: usize) -> Facts {
        let toks = bare(toks);
        if toks.is_empty() || deep > 60 {
            return self.speaks_of(toks);
        }
        let outer = top(toks);
        let odd = |t: &Token| t.is("xor") || self.mysql && (t.op("||") || t.op("&&") || t.op("!"));
        if outer.iter().any(|&k| odd(&toks[k])) {
            return self.speaks_of(toks);
        }
        let each = |word: &str| -> Vec<usize> {
            let at = outer.iter().copied();
            at.filter(|&k| toks[k].is(word) && !(word == "and" && of_between(toks, k)))
                .collect()
        };
        for word in ["or", "and"] {
            let at = each(word);
            if at.is_empty() {
                continue;
            }
            let all = parts(toks, at).into_iter();
            let all = all.map(|p| self.truth(p, not, deep + 1));
            // `not (a or b)` is `not a and not b`.
            let one = (word == "or") != not;
            return all
                .reduce(|a, b| if one { a.or(b) } else { a.and(b) })
                .unwrap_or_default();
        }
        if toks[0].is("not") {
            return self.truth(&toks[1..], !not, deep + 1);
        }
        self.one(toks, &outer, not, deep)
    }

    /// A condition without `and`, `or` and `not`.
    fn one(&self, toks: &[Token], outer: &[usize], not: bool, deep: usize) -> Facts {
        let n = toks.len();
        let is = |k: usize, w: &str| toks.get(k).is_some_and(|t| t.is(w));

        // `city is not null`, and the other things after `is`.
        if is(n - 1, "notnull") || is(n - 1, "isnull") {
            return self.null_is(&toks[..n - 1], is(n - 1, "notnull") != not);
        }
        if let Some(k) = outer.iter().copied().rev().find(|&k| toks[k].is("is")) {
            let told = is(k + 1, "not");
            let what = k + 1 + usize::from(told);
            if what + 1 == n && is(what, "null") {
                return self.null_is(&toks[..k], told != not);
            }
            if what + 1 == n && is(what, "true") && !told && !not {
                return self.truth(&toks[..k], false, deep + 1);
            }
            // `a is distinct from b`, SQLite's `a is not b`: true also when `a` is NULL.
            let apart = is(what, "distinct") != told;
            let words = ["true", "false", "unknown", "null", "json", "document", "of"];
            if apart != not && !words.iter().any(|w| is(what, w)) {
                return Facts::default();
            }
            return self.speaks_of(toks);
        }

        let any = |words: &[&str]| {
            outer
                .iter()
                .copied()
                .find(|&k| words.iter().any(|w| is(k, w)))
        };
        let compares = outer.iter().filter(|&&k| {
            COMPARE.iter().any(|o| toks[k].op(o))
                || LIKE.iter().any(|w| is(k, w))
                || is(k, "in")
                || is(k, "between")
        });
        // `a between b and c = false`: not followed.
        let alone = compares.count() == 1;

        if let Some(k) = any(&["in"]) {
            let without = k > 0 && is(k - 1, "not");
            let of = &toks[..k - usize::from(without)];
            let list = &toks[k + 1..];
            if !alone || of.is_empty() {
                return self.speaks_of(toks);
            }
            // Nothing is in an empty list, so NULL isn't either: only a written one has items.
            let written = bare(list)
                .iter()
                .all(|t| matches!(t.kind, Kind::Number | Kind::Text) || t.op(",") || t.op("-"))
                && list.len() > 2;
            let value = self.strict(of, false);
            if without != not && !written {
                return value.unsure().and(self.speaks_of(list));
            }
            return value.and(self.speaks_of(list));
        }
        if let Some(k) = any(&["between"]) {
            let without = k > 0 && is(k - 1, "not");
            let of = &toks[..k - usize::from(without)];
            let and = outer.iter().copied().find(|&a| a > k && is(a, "and"));
            let (Some(and), true) = (and, alone && !is(k + 1, "symmetric")) else {
                return self.speaks_of(toks);
            };
            let value = self.strict(of, false);
            // `9 not between NULL and 5` is true.
            if without != not {
                return value;
            }
            let low = self.strict(&toks[k + 1..and], false);
            return value.and(low).and(self.strict(&toks[and + 1..], false));
        }
        // `id = any({ids})`
        if let Some(k) = any(&["any", "some"]) {
            if alone && !not && k > 0 && COMPARE.iter().any(|o| toks[k - 1].op(o)) {
                let value = self.strict(&toks[..k - 1], false);
                return value.and(self.speaks_of(&toks[k + 1..]));
            }
            return self.speaks_of(toks);
        }
        // `a not like b`: NULL as `a like b` is.
        let negated = |k: usize| is(k, "not") && LIKE.iter().any(|w| is(k + 1, w));
        if let Some(k) = outer.iter().copied().find(|&k| negated(k)) {
            let value = self.strict(&toks[..k], false);
            return value.and(self.strict(&toks[k + 1..], false));
        }
        // Anything else that is NULL isn't true, and its `not` isn't either.
        self.strict(toks, false)
    }

    /// `toks is not null`, or `is null`.
    fn null_is(&self, toks: &[Token], not: bool) -> Facts {
        match not {
            true => self.strict(toks, false),
            false => Facts::default(),
        }
    }

    /// The columns that make the expression `toks` NULL when one of them is. `list`: with
    /// commas, what a function gets.
    fn strict(&self, toks: &[Token], list: bool) -> Facts {
        let toks = if list { toks } else { bare(toks) };
        let mut out = Facts::default();
        let mut k = 0;
        while k < toks.len() {
            let t = &toks[k];
            let odd = matches!(&t.kind, Kind::Word(w) if ODD.contains(&w.as_str()))
                || ["<=>", "[", "?"].iter().any(|o| t.op(o))
                || t.op(",") && !list
                || self.mysql && (t.op("||") || t.op("&&") || t.op("!"));
            if odd {
                return self.speaks_of(toks);
            }
            if t.op("(") {
                let end = past(toks, k);
                let inner = &toks[k + 1..(end - 1).max(k + 1)];
                out = out.and(self.strict(inner, false));
                k = end;
                continue;
            }
            // `a::date`, `collate nocase`: a name that's no column.
            if t.op("::") || t.is("collate") {
                k += 2;
                while toks.get(k).is_some_and(|t| t.op(".")) {
                    k += 2;
                }
                continue;
            }
            if t.name().is_none() {
                k += 1;
                continue;
            }
            let skip = self.no_column(toks, k);
            if skip > 0 {
                k += skip;
                continue;
            }
            let first = k;
            k += 1;
            while toks.get(k).is_some_and(|t| t.op(".")) && k + 1 < toks.len() {
                k += 2;
            }
            if toks.get(k).is_some_and(|t| t.op("(")) {
                let end = past(toks, k);
                let inner = &toks[k + 1..(end - 1).max(k + 1)];
                let known = k == first + 1 && STRICT.iter().any(|w| t.is(w));
                out = out.and(match known {
                    true => self.strict(inner, true),
                    false => self.speaks_of(inner),
                });
                k = end;
            } else if let Some(place) = (self.place)(&toks[first..k]) {
                let mut one = Facts::default();
                one.is_there(place);
                out = out.and(one);
            }
        }
        out
    }

    /// Every column that `toks` names, in a way that isn't followed.
    pub fn speaks_of(&self, toks: &[Token]) -> Facts {
        let mut out = Facts::default();
        let mut k = 0;
        while k < toks.len() {
            let first = k;
            let skip = self.no_column(toks, k);
            k += skip.max(1);
            if toks[first].name().is_none() || skip > 0 {
                continue;
            }
            while toks.get(k).is_some_and(|t| t.op(".")) && k + 1 < toks.len() {
                k += 2;
            }
            // (`date(made)`: a function.)
            let calls = toks.get(k).is_some_and(|t| t.op("("));
            if let Some(place) = (self.place)(&toks[first..k]).filter(|_| !calls) {
                out.is_there(place);
            }
        }
        out.unsure()
    }
}

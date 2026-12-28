//! Random programs full of choices and failures: `if`, `match`, `catch`,
//! `return`, loops, branches with nothing in them, closures, results kept in
//! a variable. This file works out what each one must print (`Run`) and
//! compares: the engines could agree with each other and still be wrong.
//!
//!   BINX_PROGRAMS=500 cargo test --release --test branches      many
//!   BINX_PROGRAMS_FROM=1234 BINX_PROGRAMS=1 cargo test ...      that one again

use std::fmt::Write;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

// ------------------------------------------------------------- the programs

const KINDS: [&str; 4] = ["NotFound", "Invalid", "Conflict", "Unavailable"];

/// A question about the numbers `n` and `c`, which every function has.
#[derive(Clone)]
enum Ask {
    Rest(bool, i64, i64), // n (or c) % a == b
    Above(bool, i64),     // n (or c) > a
    Both(Box<Ask>, Box<Ask>),
    Either(Box<Ask>, Box<Ask>),
    Not(Box<Ask>),
}

type Block = Vec<Line>;

/// `(f, k)`: the function `f`, called with `n + k`.
type Call = (usize, i64);

#[derive(Clone)]
enum Line {
    Print(u64),
    Step(i64), // c changes
    Call(Call),
    Take(Call), // a number that may fail, added to c
    If(Ask, Block, Option<Block>),
    Match(Call, Block, Block), // ok, err
    MatchNumber(Call, Block, Block),
    Switch(i64, Vec<Block>),
    Catch(Call, Option<usize>, Block),
    /// The same, and then the failure is given back: `return e`. With a
    /// number that's added to c, or without.
    HandOn(Call, bool, Block),
    /// `f(n) ?? k`, added to c.
    Or(Call, i64),
    /// `match maybe(n) { some(v) -> ... none -> ... }` (see `maybe`).
    Maybe(Call, Block, Block),
    /// A result kept in a variable, from two branches, then handled.
    Keep(Ask, Block, Block, Block),
    Loop(i64, Block),
    Closure(Block, i64),
    Fail(usize, u64),
    Return,
    Break,
    Continue,
}

/// How a function that gives a number ends.
#[derive(Clone)]
enum End {
    Number(i64), // c + k
    Call(Call),
    If(Ask, Box<End>, Box<End>),
    Match(Call, i64, Box<End>), // ok(v) -> v + k
}

struct Function {
    body: Block,
    end: Option<End>, // None: `-> !`
}

// ------------------------------------------------------------ the generator

/// Random numbers that a seed gives again (splitmix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `lo` to `hi`, `hi` left out.
    fn within(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo) as u64) as i64
    }

    fn percent(&mut self, n: i64) -> bool {
        self.within(0, 100) < n
    }
}

/// Where a block is: what may stand in it.
#[derive(Clone, Copy)]
struct Place {
    depth: u32,
    looped: bool,
    /// The functions before this one: it can call them. (None: a branch
    /// where a failure has nowhere to go.)
    before: usize,
}

struct Maker {
    r: Random,
    marks: u64,          // so that every text printed is another one
    numbers: Vec<usize>, // the functions that give a number
    plain: Vec<usize>,   // and those that give nothing
}

impl Maker {
    fn mark(&mut self) -> u64 {
        self.marks += 1;
        self.marks
    }

    fn ask(&mut self, depth: u32) -> Ask {
        let r = &mut self.r;
        let on_n = r.percent(60);
        match r.within(0, if depth > 1 { 2 } else { 6 }) {
            0 | 3 => {
                let a = r.within(2, 5);
                Ask::Rest(on_n, a, r.within(0, a))
            }
            1 => Ask::Above(on_n, r.within(0, 6)),
            2 => Ask::Both(Box::new(self.ask(depth + 1)), Box::new(self.ask(depth + 1))),
            4 => Ask::Either(Box::new(self.ask(depth + 1)), Box::new(self.ask(depth + 1))),
            _ => Ask::Not(Box::new(self.ask(depth + 1))),
        }
    }

    fn call(&mut self, numbers: bool) -> Option<Call> {
        let all = if numbers { &self.numbers } else { &self.plain };
        if all.is_empty() {
            return None;
        }
        let f = all[self.r.within(0, all.len() as i64) as usize];
        Some((f, self.r.within(0, 4)))
    }

    /// Up to `most` lines; often none at all.
    fn block(&mut self, p: Place, most: i64) -> Block {
        let mut out = Vec::new();
        if self.r.percent(25) {
            return out;
        }
        for _ in 0..self.r.within(1, most + 1) {
            let l = self.line(p);
            out.push(l);
            if leaves(&out) {
                break; // nothing after it would run: the compiler refuses that
            }
        }
        out
    }

    fn line(&mut self, p: Place) -> Line {
        let inner = Place {
            depth: p.depth + 1,
            ..p
        };
        let deep = p.depth >= 3;
        let small = |m: &mut Maker| {
            if m.r.percent(50) {
                Line::Print(m.mark())
            } else {
                Line::Step(m.r.within(1, 9))
            }
        };
        let pick = self.r.within(0, 100);
        match pick {
            0..=24 => small(self),
            25..=39 => self.call(false).map_or_else(|| Line::Step(2), Line::Call),
            40..=43 => self.call(true).map_or_else(|| Line::Step(3), Line::Take),
            44..=46 => match self.call(true) {
                Some(c) => Line::Or(c, self.r.within(0, 9)),
                None => Line::Step(3),
            },
            47..=50 if p.depth > 0 => Line::Fail(self.r.within(0, 4) as usize, self.mark()),
            51..=53 if p.depth > 0 => Line::Return,
            54..=55 if p.looped && p.depth > 0 => Line::Break,
            56..=57 if p.looped && p.depth > 0 => Line::Continue,
            _ if deep => small(self),
            58..=69 => {
                let ask = self.ask(0);
                let then = self.block(inner, 3);
                let other = self.r.percent(60).then(|| self.block(inner, 3));
                Line::If(ask, then, other)
            }
            70..=78 => match self.call(false) {
                Some(c) => Line::Match(c, self.block(inner, 3), self.block(inner, 3)),
                None => small(self),
            },
            79..=81 => match self.call(true) {
                Some(c) => Line::Maybe(c, self.block(inner, 3), self.block(inner, 3)),
                None => small(self),
            },
            82..=83 => match self.call(true) {
                Some(c) => Line::MatchNumber(c, self.block(inner, 3), self.block(inner, 3)),
                None => small(self),
            },
            84..=87 => {
                let n = self.r.within(2, 5);
                Line::Switch(n, (0..n).map(|_| self.block(inner, 2)).collect())
            }
            88..=90 => {
                let number = self.r.percent(50);
                match self.call(number) {
                    Some(c) => Line::HandOn(c, number, self.block(inner, 2)),
                    None => small(self),
                }
            }
            91..=92 => match self.call(false) {
                Some(c) => {
                    let kind = self.r.percent(40).then(|| self.r.within(0, 4) as usize);
                    Line::Catch(c, kind, self.block(inner, 2))
                }
                None => small(self),
            },
            93..=95 => {
                // Its branches end with a call, or with nothing.
                let branch = |m: &mut Maker| {
                    let mut b: Block = (0..m.r.within(0, 2)).map(|_| small(m)).collect();
                    if m.r.percent(60) {
                        b.extend(m.call(false).map(Line::Call));
                    }
                    b
                };
                let (a, mut b) = (branch(self), branch(self));
                // At least one of them can fail, or it isn't a result.
                if !a.iter().chain(&b).any(|l| matches!(l, Line::Call(_))) {
                    match self.call(false) {
                        Some(c) => b.push(Line::Call(c)),
                        None => return small(self),
                    }
                }
                Line::Keep(self.ask(0), a, b, self.block(inner, 2))
            }
            96..=97 => {
                let p = Place {
                    looped: true,
                    ..inner
                };
                let mut b = self.block(p, 3);
                if leaves(&b) || b.is_empty() {
                    b = vec![small(self)];
                }
                Line::Loop(self.r.within(1, 4), b)
            }
            _ => {
                let p = Place {
                    looped: false,
                    ..inner
                };
                Line::Closure(self.block(p, 3), self.r.within(0, 4))
            }
        }
    }

    fn end(&mut self, depth: u32) -> End {
        let k = self.r.within(0, 9);
        match self.r.within(0, if depth > 2 { 2 } else { 4 }) {
            0 => End::Number(k),
            1 => self.call(true).map_or(End::Number(k), End::Call),
            2 => End::If(
                self.ask(0),
                Box::new(self.end(depth + 1)),
                Box::new(self.end(depth + 1)),
            ),
            _ => match self.call(true) {
                Some(c) => End::Match(c, k, Box::new(self.end(depth + 1))),
                None => End::Number(k),
            },
        }
    }
}

/// Whether nothing after this block can run.
fn leaves(b: &[Line]) -> bool {
    match b.last() {
        Some(Line::Fail(..) | Line::Return | Line::Break | Line::Continue) => true,
        Some(
            Line::If(_, a, Some(b))
            | Line::Match(_, a, b)
            | Line::MatchNumber(_, a, b)
            | Line::Maybe(_, a, b),
        ) => leaves(a) && leaves(b),
        Some(Line::Switch(_, all)) => all.iter().all(|b| leaves(b)),
        _ => false,
    }
}

fn functions(seed: u64) -> Vec<Function> {
    let mut m = Maker {
        r: Random(seed),
        marks: 0,
        numbers: Vec::new(),
        plain: Vec::new(),
    };
    let mut all = Vec::new();
    for f in 0..m.r.within(5, 11) as usize {
        let p = Place {
            depth: 0,
            looped: false,
            before: f,
        };
        let number = m.r.percent(35);
        let mut body = Vec::new();
        // The first ones fail for some numbers: something to handle.
        if p.before < 3 || m.r.percent(20) {
            let fail = Line::Fail(m.r.within(0, 4) as usize, m.mark());
            body.push(Line::If(m.ask(1), vec![fail], None));
        }
        for _ in 0..m.r.within(1, 6) {
            body.push(m.line(p));
            if leaves(&body) {
                break;
            }
        }
        let end = number.then(|| {
            if leaves(&body) {
                body.push(Line::Step(1));
                body.remove(body.len() - 2);
            }
            m.end(0)
        });
        if number {
            m.numbers.push(f);
        } else {
            m.plain.push(f);
        }
        all.push(Function { body, end });
    }
    all
}

// -------------------------------------------------------- written as BinX

struct Writer {
    out: String,
    names: u64,
}

impl Writer {
    fn put(&mut self, depth: usize, s: &str) {
        let _ = writeln!(self.out, "{}{s}", "  ".repeat(depth));
    }

    fn ask(a: &Ask, n: &str) -> String {
        let name = |on_n: &bool| if *on_n { n.to_string() } else { "c".into() };
        match a {
            Ask::Rest(v, a, b) => format!("{} % {a} == {b}", name(v)),
            Ask::Above(v, a) => format!("{} > {a}", name(v)),
            Ask::Both(a, b) => format!("({}) and ({})", Self::ask(a, n), Self::ask(b, n)),
            Ask::Either(a, b) => format!("({}) or ({})", Self::ask(a, n), Self::ask(b, n)),
            Ask::Not(a) => format!("not ({})", Self::ask(a, n)),
        }
    }

    /// A branch after `head`: `{}` when there's nothing in it.
    fn branch(&mut self, d: usize, head: &str, b: &[Line], n: &str, back: &str) {
        if b.is_empty() {
            return self.put(d, &format!("{head} {{}}"));
        }
        self.put(d, &format!("{head} {{"));
        self.block(d + 1, b, n, back);
        self.put(d, "}");
    }

    /// `n`: the name of the number here. `back`: what a `return` gives.
    fn block(&mut self, d: usize, b: &[Line], n: &str, back: &str) {
        for l in b {
            self.line(d, l, n, back);
        }
    }

    fn line(&mut self, d: usize, l: &Line, n: &str, back: &str) {
        let call = |c: &Call| format!("f{}({n} + {})", c.0, c.1);
        self.names += 1;
        let id = self.names;
        match l {
            Line::Print(m) => self.put(d, &format!("print(\"m{m} {{{n}}} {{c}}\")")),
            Line::Step(k) => self.put(d, &format!("c = (c * 3 + {k}) % 1000")),
            Line::Call(c) => self.put(d, &call(c)),
            Line::Take(c) => {
                self.put(d, &format!("let v{id} = {}", call(c)));
                self.put(d, &format!("c = (c + v{id}) % 1000"));
            }
            Line::If(a, then, other) => {
                self.put(d, &format!("if {} {{", Self::ask(a, n)));
                self.block(d + 1, then, n, back);
                if let Some(o) = other {
                    self.put(d, "} else {");
                    self.block(d + 1, o, n, back);
                }
                self.put(d, "}");
            }
            Line::Match(c, ok, err) => {
                self.put(d, &format!("match {} {{", call(c)));
                self.branch(d + 1, "ok ->", ok, n, back);
                self.branch(d + 1, "err(_) ->", err, n, back);
                self.put(d, "}");
            }
            Line::MatchNumber(c, ok, err) => {
                self.put(d, &format!("match {} {{", call(c)));
                self.branch(d + 1, "ok(_) ->", ok, n, back);
                self.put(d + 1, &format!("err(e{id}) -> {{"));
                self.put(d + 2, &format!("print(\"got {{e{id}.message}}\")"));
                self.block(d + 2, err, n, back);
                self.put(d + 1, "}");
                self.put(d, "}");
            }
            Line::Switch(k, all) => {
                self.put(d, &format!("match {n} % {k} {{"));
                for (i, b) in all.iter().enumerate() {
                    let head = if i + 1 == all.len() {
                        "_ ->".to_string()
                    } else {
                        format!("{i} ->")
                    };
                    self.branch(d + 1, &head, b, n, back);
                }
                self.put(d, "}");
            }
            Line::Catch(c, None, b) => {
                self.put(d, &format!("{} catch e{id} {{", call(c)));
                self.put(d + 1, &format!("print(\"caught {{e{id}.message}}\")"));
                self.block(d + 1, b, n, back);
                self.put(d, "}");
            }
            Line::Catch(c, Some(k), b) => {
                self.put(d, &format!("{} catch {} {{", call(c), KINDS[*k]));
                self.block(d + 1, b, n, back);
                self.put(d, "}");
            }
            Line::HandOn(c, number, b) => {
                let to = if *number {
                    format!("let v{id} = ")
                } else {
                    String::new()
                };
                self.put(d, &format!("{to}{} catch e{id} {{", call(c)));
                self.put(d + 1, &format!("print(\"on {{e{id}.message}}\")"));
                self.block(d + 1, b, n, back);
                if !leaves(b) {
                    self.put(d + 1, &format!("return e{id}"));
                }
                self.put(d, "}");
                if *number {
                    self.put(d, &format!("c = (c + v{id}) % 1000"));
                }
            }
            Line::Or(c, k) => {
                self.put(d, &format!("c = (c + ({} ?? {k})) % 1000", call(c)));
            }
            Line::Maybe((f, k), some, none) => {
                self.put(d, &format!("match maybe{f}({n} + {k}) {{"));
                self.put(d + 1, &format!("some(v{id}) -> {{"));
                self.put(d + 2, &format!("print(\"there {{v{id}}}\")"));
                self.block(d + 2, some, n, back);
                self.put(d + 1, "}");
                self.branch(d + 1, "none ->", none, n, back);
                self.put(d, "}");
            }
            Line::Keep(a, x, y, then) => {
                self.put(d, &format!("let r{id}: ! = if {} {{", Self::ask(a, n)));
                self.block(d + 1, x, n, back);
                self.put(d, "} else {");
                self.block(d + 1, y, n, back);
                self.put(d, "}");
                self.put(d, &format!("r{id} catch e{id} {{"));
                self.put(d + 1, &format!("print(\"kept {{e{id}.message}}\")"));
                self.block(d + 1, then, n, back);
                self.put(d, "}");
            }
            Line::Loop(k, b) => {
                self.put(d, &format!("for _ in 0..{k} {{"));
                self.block(d + 1, b, n, back);
                self.put(d, "}");
            }
            Line::Closure(b, k) => {
                // It has its own `c`: a closure can't change the outer one.
                self.put(d, &format!("let g{id} = fn(n{id}: Int) -> ! {{"));
                self.put(d + 1, &format!("var c = n{id}"));
                self.put(d + 1, "c += 1");
                self.put(d + 1, &format!("print(\"in {{n{id}}} {{c}}\")"));
                self.block(d + 1, b, &format!("n{id}"), "");
                self.put(d, "}");
                self.put(d, &format!("g{id}({n} + {k})"));
            }
            Line::Fail(k, m) => {
                self.put(d, &format!("return {}(\"m{m} {{{n}}}\")", KINDS[*k]));
            }
            Line::Return => self.put(d, format!("return {back}").trim_end()),
            Line::Break => self.put(d, "break"),
            Line::Continue => self.put(d, "continue"),
        }
    }

    fn end(&mut self, d: usize, e: &End) {
        match e {
            End::Number(k) => self.put(d, &format!("c + {k}")),
            End::Call((f, k)) => self.put(d, &format!("f{f}(n + {k})")),
            End::If(a, x, y) => {
                self.put(d, &format!("if {} {{", Self::ask(a, "n")));
                self.end(d + 1, x);
                self.put(d, "} else {");
                self.end(d + 1, y);
                self.put(d, "}");
            }
            End::Match((f, k), add, e) => {
                self.put(d, &format!("match f{f}(n + {k}) {{"));
                self.put(d + 1, &format!("ok(v) -> v + {add}"));
                self.put(d + 1, "err(_) -> {");
                self.end(d + 2, e);
                self.put(d + 1, "}");
                self.put(d, "}");
            }
        }
    }
}

const TRIES: i64 = 5;
/// `maybe` has nothing for the numbers that divide by this.
const GONE: i64 = 3;

fn written(all: &[Function]) -> String {
    let mut w = Writer {
        out: String::new(),
        names: 0,
    };
    for (i, f) in all.iter().enumerate() {
        let gives = if f.end.is_some() { "Int!" } else { "!" };
        w.put(0, &format!("fn f{i}(n: Int) -> {gives} {{"));
        w.put(1, "var c = n");
        w.put(1, "c += 1");
        w.put(1, &format!("print(\"f{i} {{n}} {{c}}\")"));
        w.block(1, &f.body, "n", if f.end.is_some() { "c" } else { "" });
        if let Some(e) = &f.end {
            w.end(1, e);
        }
        w.put(0, "}\n");
        if f.end.is_some() {
            // An `Int?`: none after a failure, and for some of the numbers.
            w.put(0, &format!("fn maybe{i}(n: Int) -> Int? {{"));
            w.put(1, &format!("match f{i}(n) {{"));
            w.put(2, &format!("ok(v) -> v % {GONE} == 0 ? none : v"));
            w.put(2, "err(_) -> none");
            w.put(1, "}");
            w.put(0, "}\n");
        }
    }
    w.put(0, "fn main() {");
    w.put(1, &format!("for n in 0..{TRIES} {{"));
    for (i, f) in all.iter().enumerate() {
        w.put(2, &format!("match f{i}(n) {{"));
        if f.end.is_some() {
            w.put(3, "ok(v) -> print(\"= {v}\")");
        } else {
            w.put(3, "ok -> print(\"= fine\")");
        }
        w.put(3, "err(e) -> print(\"= {e.message}\")");
        w.put(2, "}");
    }
    w.put(1, "}");
    w.put(0, "}");
    w.out
}

// ------------------------------------------------- what it must print

/// How a block ended.
enum Way {
    On,
    Break,
    Continue,
    Back(Got),
}

/// A number, or the kind and the message of a failure.
type Got = Result<i64, (usize, String)>;

struct Run<'a> {
    all: &'a [Function],
    out: String,
    /// Programs that call too much aren't worth their time.
    left: u64,
}

impl Run<'_> {
    fn say(&mut self, s: String) {
        self.out += &s;
        self.out.push('\n');
        self.left = self.left.saturating_sub(1);
    }

    fn ask(a: &Ask, n: i64, c: i64) -> bool {
        match a {
            Ask::Rest(v, a, b) => (if *v { n } else { c }) % a == *b,
            Ask::Above(v, a) => (if *v { n } else { c }) > *a,
            Ask::Both(a, b) => Self::ask(a, n, c) && Self::ask(b, n, c),
            Ask::Either(a, b) => Self::ask(a, n, c) || Self::ask(b, n, c),
            Ask::Not(a) => !Self::ask(a, n, c),
        }
    }

    fn call(&mut self, f: usize, n: i64) -> Got {
        if self.left == 0 {
            return Ok(0);
        }
        let all = self.all;
        let mut c = n + 1;
        self.say(format!("f{f} {n} {c}"));
        match self.block(&all[f].body, n, &mut c) {
            Way::Back(got) => got,
            _ => match &all[f].end {
                Some(e) => self.end(e, n, c),
                None => Ok(0),
            },
        }
    }

    fn end(&mut self, e: &End, n: i64, c: i64) -> Got {
        match e {
            End::Number(k) => Ok(c + k),
            End::Call((f, k)) => self.call(*f, n + k),
            End::If(a, x, y) => self.end(if Self::ask(a, n, c) { x } else { y }, n, c),
            End::Match((f, k), add, e) => match self.call(*f, n + k) {
                Ok(v) => Ok(v + add),
                Err(_) => self.end(e, n, c),
            },
        }
    }

    fn block(&mut self, b: &[Line], n: i64, c: &mut i64) -> Way {
        for l in b {
            match self.line(l, n, c) {
                Way::On => {}
                w => return w,
            }
        }
        Way::On
    }

    fn line(&mut self, l: &Line, n: i64, c: &mut i64) -> Way {
        match l {
            Line::Print(m) => self.say(format!("m{m} {n} {c}")),
            Line::Step(k) => *c = (*c * 3 + k) % 1000,
            Line::Call((f, k)) => {
                if let Err(e) = self.call(*f, n + k) {
                    return Way::Back(Err(e));
                }
            }
            Line::Take((f, k)) => match self.call(*f, n + k) {
                Ok(v) => *c = (*c + v) % 1000,
                Err(e) => return Way::Back(Err(e)),
            },
            Line::If(a, then, other) => {
                if Self::ask(a, n, *c) {
                    return self.block(then, n, c);
                }
                if let Some(o) = other {
                    return self.block(o, n, c);
                }
            }
            Line::Match((f, k), ok, err) => {
                let b = if self.call(*f, n + k).is_ok() {
                    ok
                } else {
                    err
                };
                return self.block(b, n, c);
            }
            Line::MatchNumber((f, k), ok, err) => match self.call(*f, n + k) {
                Ok(_) => return self.block(ok, n, c),
                Err((_, m)) => {
                    self.say(format!("got {m}"));
                    return self.block(err, n, c);
                }
            },
            Line::Switch(k, all) => return self.block(&all[(n % k) as usize], n, c),
            Line::Catch((f, k), kind, b) => {
                if let Err((got, m)) = self.call(*f, n + k) {
                    match kind {
                        None => self.say(format!("caught {m}")),
                        Some(k) if *k == got => {}
                        Some(_) => return Way::Back(Err((got, m))),
                    }
                    return self.block(b, n, c);
                }
            }
            Line::HandOn((f, k), number, b) => match self.call(*f, n + k) {
                Ok(v) if *number => *c = (*c + v) % 1000,
                Ok(_) => {}
                Err((kind, m)) => {
                    self.say(format!("on {m}"));
                    return match self.block(b, n, c) {
                        Way::On => Way::Back(Err((kind, m))),
                        w => w,
                    };
                }
            },
            Line::Or((f, k), other) => {
                *c = (*c + self.call(*f, n + k).unwrap_or(*other)) % 1000;
            }
            Line::Maybe((f, k), some, none) => {
                return match self.call(*f, n + k) {
                    Ok(v) if v % GONE != 0 => {
                        self.say(format!("there {v}"));
                        self.block(some, n, c)
                    }
                    _ => self.block(none, n, c),
                };
            }
            Line::Keep(a, x, y, then) => {
                // Only a call is in there that can fail, and it's the last.
                let b = if Self::ask(a, n, *c) { x } else { y };
                if let Way::Back(Err((_, m))) = self.block(b, n, c) {
                    self.say(format!("kept {m}"));
                    return self.block(then, n, c);
                }
            }
            Line::Loop(k, b) => {
                for _ in 0..*k {
                    match self.block(b, n, c) {
                        Way::Break => break,
                        Way::Back(got) => return Way::Back(got),
                        _ => {}
                    }
                }
            }
            Line::Closure(b, k) => {
                let n = n + k;
                let mut c = n + 1;
                self.say(format!("in {n} {c}"));
                if let Way::Back(Err(e)) = self.block(b, n, &mut c) {
                    return Way::Back(Err(e));
                }
            }
            Line::Fail(k, m) => return Way::Back(Err((*k, format!("m{m} {n}")))),
            Line::Return => return Way::Back(Ok(*c)),
            Line::Break => return Way::Break,
            Line::Continue => return Way::Continue,
        }
        Way::On
    }
}

/// None: it calls itself through so many functions that it takes too long.
fn must_print(all: &[Function]) -> Option<String> {
    let mut run = Run {
        all,
        out: String::new(),
        left: 200_000,
    };
    for n in 0..TRIES {
        for f in 0..all.len() {
            let got = match (run.call(f, n), &all[f].end) {
                (Ok(v), Some(_)) => v.to_string(),
                (Ok(_), None) => "fine".into(),
                (Err((_, m)), _) => m,
            };
            run.say(format!("= {got}"));
        }
    }
    (run.left > 0).then_some(run.out)
}

// --------------------------------------------------------------- running it

fn wrong(seed: u64) -> Option<String> {
    let all = functions(seed);
    let want = must_print(&all)?;
    let d = std::env::temp_dir().join(format!("binx-branches-{}-{seed}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("p.bx"), written(&all)).unwrap();
    for (how, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args([how, "p.bx"])
            .env("BINX_LLVM", llvm)
            .current_dir(&d)
            .output()
            .unwrap();
        let got = String::from_utf8_lossy(&o.stdout);
        if o.status.success() && got == want {
            continue;
        }
        let e = String::from_utf8_lossy(&o.stderr);
        let line = got
            .lines()
            .zip(want.lines())
            .take_while(|(a, b)| a == b)
            .count();
        return Some(format!(
            "program {seed}, {how}, LLVM {llvm}, {}: line {} is {:?}, not {:?}\n{}(the program is in {})",
            o.status,
            line + 1,
            got.lines().nth(line).unwrap_or(""),
            want.lines().nth(line).unwrap_or(""),
            e.lines().take(8).map(|l| format!("  {l}\n")).collect::<String>(),
            d.display()
        ));
    }
    let _ = fs::remove_dir_all(&d);
    None
}

fn setting(name: &str, other: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) => v
            .parse()
            .unwrap_or_else(|_| panic!("{name} must be a number, not {v}")),
        Err(_) => other,
    }
}

#[test]
fn random_programs_print_what_they_must() {
    let from = setting("BINX_PROGRAMS_FROM", 1);
    let end = from + setting("BINX_PROGRAMS", 40);
    let next = AtomicU64::new(from);
    let found: Mutex<Vec<String>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= end {
                    return;
                }
                if let Some(w) = wrong(seed) {
                    found.lock().unwrap().push(w);
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    assert!(
        found.is_empty(),
        "{} programs:\n{}",
        found.len(),
        found.join("\n\n")
    );
}

/// They do have failures, and few are too long to run.
#[test]
fn the_programs_are_worth_running() {
    let all: Vec<_> = (1..=200).map(|s| must_print(&functions(s))).collect();
    let run = all.iter().flatten().count();
    assert!(run >= 150, "only {run} of 200 are short enough");
    let with = |w: &str| all.iter().flatten().filter(|o| o.contains(w)).count();
    for w in [
        "= fine", "= m", "caught m", "got m", "kept m", "in ", "on m", "there ",
    ] {
        assert!(with(w) >= 30, "only {} of 200 print {w:?}", with(w));
    }
}

//! `"critical": true` in binx.json: rules for programs that can't fail.
//! Code that breaks one isn't built, and each error says what to write
//! instead (docs/critical-mode.md).
//!
//! It reads the program as first checked, before `catch`, closures and
//! database rows are rewritten, so it sees what you wrote. Your own code is
//! judged whole. Of a package, only the functions that end up in the
//! program are, and it gets one error with a count of each problem: its
//! lines aren't yours to fix. The standard library is part of BinX and
//! isn't judged here.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ast::*;
use crate::check::{self, Callee, Checked, Type};
use crate::diag::{Diag, Span};
use crate::failures::FnReport;

thread_local! {
    /// `binx check --critical`: judge a project that doesn't ask for it.
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

pub fn ask() {
    ASKED.with(|a| a.set(true));
}

pub fn asked() -> bool {
    ASKED.with(|a| a.get())
}

/// What a problem is about: how a package's are counted.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Rule {
    C,
    Unchecked,
    Trusted,
    Loop,
    Recursion,
    Queue,
    Wait,
    Panic,
}

impl Rule {
    /// "29 loops without a maximum".
    fn count(self, n: usize) -> String {
        let (one, many) = match self {
            Rule::C => ("C function", "C functions"),
            Rule::Unchecked => (
                "function with its checks off",
                "functions with their checks off",
            ),
            Rule::Trusted => ("use of `@trusted`", "uses of `@trusted`"),
            Rule::Loop => ("loop without a maximum", "loops without a maximum"),
            Rule::Recursion => (
                "function that calls itself",
                "functions that call themselves",
            ),
            Rule::Queue => ("queue without a size", "queues without a size"),
            Rule::Wait => ("wait without a time limit", "waits without a time limit"),
            Rule::Panic => ("place that stops on purpose", "places that stop on purpose"),
        };
        format!("{n} {}", if n == 1 { one } else { many })
    }
}

/// One line that breaks a rule.
pub struct Problem {
    pub rule: Rule,
    pub diag: Diag,
    pub module: String,
    /// The function it's in: a package's counts only if it's in the program.
    func: String,
}

/// Functions of the standard library that can wait forever: the module, the
/// function, and what to call instead.
const WAITS: &[(&str, &str, &str)] = &[
    ("net", "Conn$read", "read_within(5_000)"),
    ("net", "Conn$read_bytes", "read_bytes_within(5_000)"),
    ("net", "Conn$read_bytes_up_to", "read_bytes_within(5_000)"),
    ("net", "Udp$receive", "receive_within(5_000)"),
    ("net", "UdpConn$receive", "receive_within(5_000)"),
    ("tls", "Conn$read", "read_within(5_000)"),
    ("tls", "Conn$read_bytes", "read_bytes_within(5_000)"),
    ("process", "wait", "process.wait_within(p, 5_000)"),
    ("os", "Descriptor$readable", "readable_within(5_000)"),
    ("os", "Descriptor$writable", "writable_within(5_000)"),
];

/// A function, or a closure written in one: closures run on their own, so
/// each is a step of its own when looking for functions that call themselves.
struct Node {
    func: usize,
    closure: bool,
    /// What it calls: (node or symbol, where, whether it's a `spawn`).
    calls: Vec<(To, Span, bool)>,
}

enum To {
    Sym(String),
    Node(usize),
}

struct Scan<'a> {
    prog: &'a Program,
    chk: &'a Checked,
    std: &'a dyn Fn(&str) -> bool,
    nodes: Vec<Node>,
    problems: Vec<Problem>,
    /// Function values made in the program: their type and what they run.
    values: Vec<(Type, To)>,
    /// Calls of a function value that isn't a parameter: (node, the types
    /// given to it, where).
    through_values: Vec<(usize, Vec<Type>, Span)>,
}

/// Every problem in the code, unsorted. `std` says whether a module is the
/// standard library's.
pub fn scan(prog: &Program, chk: &Checked, std: &dyn Fn(&str) -> bool) -> Vec<Problem> {
    let mut s = Scan {
        prog,
        chk,
        std,
        nodes: Vec::new(),
        problems: Vec::new(),
        values: Vec::new(),
        through_values: Vec::new(),
    };
    for (i, _) in prog.funcs.iter().enumerate() {
        s.nodes.push(Node {
            func: i,
            closure: false,
            calls: Vec::new(),
        });
    }
    for (i, f) in prog.funcs.iter().enumerate() {
        s.settings(f);
        if !f.is_extern {
            let params: HashSet<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
            s.block(&f.body, i, &params, false);
        }
    }
    s.recursion();
    s.problems
}

impl<'a> Scan<'a> {
    fn say(
        &mut self,
        rule: Rule,
        node: usize,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        let f = &self.prog.funcs[self.nodes[node].func];
        if (self.std)(&f.module) {
            return;
        }
        let (module, func) = (f.module.clone(), f.name.clone());
        self.problems.push(Problem {
            rule,
            diag: Diag::new(msg, span).help(help),
            module,
            func,
        });
    }

    /// What's written above a function, and C.
    fn settings(&mut self, f: &Func) {
        if (self.std)(&f.module) {
            return;
        }
        let mut add = |rule, span, msg: String, help: &str| {
            self.problems.push(Problem {
                rule,
                diag: Diag::new(msg, span).help(help),
                module: f.module.clone(),
                func: f.name.clone(),
            })
        };
        if f.is_extern {
            add(
                Rule::C,
                f.name_span,
                format!("`{}` is C code, which BinX can't check, and this is a critical program", f.name),
                "write it in BinX, or move that work to another program and talk to it over the network",
            );
        }
        if let Some(a) = f.attr("unchecked") {
            add(
                Rule::Unchecked,
                a.span,
                "`@unchecked` turns off checks, and this is a critical program".to_string(),
                "take `@unchecked` out: a wrong number or a bad index then stops this process instead of going on",
            );
        }
        if let Some(a) = f.attr("trusted") {
            add(
                Rule::Trusted,
                a.span,
                "`@trusted` lets text go unchecked into SQL, HTML or code, and this is a critical program".to_string(),
                "take `@trusted` out and give the values apart: `db.query(\"... where city = {city}\")`, or `http.escape(name)` in HTML",
            );
        }
    }

    /// `endless`: this is the turn of a loop that `@endless` allows.
    fn block(&mut self, b: &'a Block, at: usize, params: &HashSet<&'a str>, spawned: bool) {
        // A parameter's name that means something else from here on.
        let mut left = params.clone();
        for s in b {
            let params = &left.clone();
            match &s.kind {
                StmtKind::Let { name, value, .. } => {
                    self.expr(value, at, params, spawned);
                    left.remove(name.as_str());
                }
                StmtKind::Expr(value) => self.expr(value, at, params, spawned),
                StmtKind::Spawn(value) => self.expr(value, at, params, true),
                StmtKind::Return(v) => {
                    if let Some(v) = v {
                        self.expr(v, at, params, false);
                    }
                }
                StmtKind::Assign { target, value } => {
                    self.expr(target, at, params, false);
                    self.expr(value, at, params, false);
                }
                StmtKind::While { cond, body } => {
                    self.endless(s.span, cond, at);
                    self.expr(cond, at, params, false);
                    self.block(body, at, params, false);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    match iter {
                        ForIter::List(x) => {
                            if matches!(self.chk.types[x.id], Type::Chan(_)) {
                                self.say(
                                    Rule::Loop,
                                    at,
                                    x.span,
                                    "this loop waits for messages for as long as they may come, and this is a critical program",
                                    "say how many turns and how long each waits: `for turn in 0..1000 { match jobs.receive_within(100) { ... } }`",
                                );
                            }
                            self.expr(x, at, params, false);
                        }
                        ForIter::Range(a, b) => {
                            self.expr(a, at, params, false);
                            self.expr(b, at, params, false);
                        }
                    }
                    let mut inner = params.clone();
                    inner.remove(var.as_str());
                    self.block(body, at, &inner, false);
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn endless(&mut self, span: Span, cond: &Expr, at: usize) {
        let f = &self.prog.funcs[self.nodes[at].func];
        let always = matches!(cond.kind, ExprKind::Bool(true));
        // (The parser checked that an `@endless` function has just one.)
        if always && f.attr("endless").is_some() && !self.nodes[at].closure {
            return;
        }
        let name = shown(f);
        let word = Span::new(span.start, span.start + "while".len());
        if always {
            self.say(
                Rule::Loop,
                at,
                word,
                "this loop never ends by itself, and this is a critical program",
                format!("give it a maximum: `for turn in 0..1000 {{ ... }}`. If it's the work the program does until it's turned off, write `@endless` above `fn {name}`"),
            );
        } else {
            self.say(
                Rule::Loop,
                at,
                word,
                "this loop could run forever, and this is a critical program",
                "say how many times to try: `for turn in 0..100 { ... }`, with a `break` when it's done, and decide what happens if it never is",
            );
        }
    }

    fn expr(&mut self, e: &'a Expr, at: usize, params: &HashSet<&'a str>, spawned: bool) {
        // A named function used as a value: whoever holds it may call it.
        if let Some(Some(sym)) = self.chk.fnrefs.get(e.id) {
            self.nodes[at]
                .calls
                .push((To::Sym(sym.clone()), e.span, false));
            self.values
                .push((self.chk.types[e.id].clone(), To::Sym(sym.clone())));
            self.library(e, sym, at, true);
        }
        if let Some(Some(c)) = self.chk.callees.get(e.id) {
            self.call(e, c, at, params, spawned);
        }
        let none = |me: &mut Self, x: &'a Expr| me.expr(x, at, params, false);
        match &e.kind {
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        none(self, x);
                    }
                }
            }
            ExprKind::List(items) => items.iter().for_each(|x| none(self, x)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    none(self, k);
                    none(self, v);
                }
            }
            ExprKind::Spawn(x) => self.expr(x, at, params, true),
            ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::AsFunc(x, _) => none(self, x),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                none(self, l);
                none(self, r);
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|a| none(self, &a.value)),
            ExprKind::Method { recv, args, .. } => {
                none(self, recv);
                args.iter().for_each(|a| none(self, &a.value));
            }
            ExprKind::Field { base, .. } => none(self, base),
            ExprKind::Index { base, index } => {
                none(self, base);
                none(self, index);
            }
            ExprKind::If { cond, then, els } => {
                none(self, cond);
                self.block(then, at, params, false);
                if let Some(b) = els {
                    self.block(b, at, params, false);
                }
            }
            ExprKind::Match { scrut, arms } => {
                none(self, scrut);
                for a in arms {
                    let mut inner = params.clone();
                    for name in a.pat.binds() {
                        inner.remove(name.as_str());
                    }
                    self.block(&a.body, at, &inner, false);
                }
            }
            ExprKind::Catch { value, body, .. } => {
                none(self, value);
                self.block(body, at, params, false);
            }
            ExprKind::Closure {
                params: own, body, ..
            } => {
                let id = self.nodes.len();
                self.nodes.push(Node {
                    func: self.nodes[at].func,
                    closure: true,
                    calls: Vec::new(),
                });
                self.nodes[at].calls.push((To::Node(id), e.span, false));
                self.values
                    .push((self.chk.types[e.id].clone(), To::Node(id)));
                let mut inner = params.clone();
                inner.extend(own.iter().map(|p| p.name.as_str()));
                self.block(body, id, &inner, false);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_)
            | ExprKind::CodeAddr(_) => {}
        }
    }

    fn call(
        &mut self,
        e: &'a Expr,
        c: &'a Callee,
        at: usize,
        params: &HashSet<&'a str>,
        spawned: bool,
    ) {
        let args: &[Arg] = match &e.kind {
            ExprKind::Call { args, .. } | ExprKind::Method { args, .. } => args,
            _ => &[], // can't happen: only calls have a callee
        };
        // `call(job.run, job)`: a function that was kept somewhere is given on, and whoever
        // gets it may call it. (A named one and a closure are counted where they stand, and
        // a parameter where this function got it.)
        for a in args {
            let named = match &a.value.kind {
                ExprKind::Closure { .. } => true,
                ExprKind::Var(name) => params.contains(name.as_str()),
                _ => false,
            };
            let counted = named || self.chk.fnrefs.get(a.value.id).is_some_and(Option::is_some);
            if let (false, Type::Func(takes, _)) = (counted, &self.chk.types[a.value.id]) {
                self.through_values.push((at, takes.clone(), a.value.span));
            }
        }
        match c {
            Callee::Func { sym, .. } => {
                self.nodes[at].calls.push((To::Sym(sym.clone()), e.span, spawned));
                self.library(e, sym, at, false);
                // `rule.test(5)`: the function is in a field, or a list
                // (src/held.rs). The call is counted here, not in the function
                // made for it, which the standard library's calls share.
                let held = matches!(&e.kind, ExprKind::Call { name, .. } if crate::held::made(name));
                if let (true, [_, given @ ..]) = (held, args) {
                    let types = given.iter().map(|a| self.chk.types[a.value.id].clone()).collect();
                    self.through_values.push((at, types, e.span));
                }
            }
            Callee::Indirect => {
                let kept = !matches!(&e.kind, ExprKind::Call { name, .. } if params.contains(name.as_str()));
                if kept {
                    let types = args.iter().map(|a| self.chk.types[a.value.id].clone()).collect();
                    self.through_values.push((at, types, e.span));
                }
            }
            Callee::ChanNew(_) if args.is_empty() => self.say(
                Rule::Queue,
                at,
                e.span,
                "this channel has no size, and this is a critical program",
                "give it the most messages it may hold: `channel(16)` makes a sender wait while 16 are waiting, so memory stays bounded",
            ),
            Callee::ChanNamed(_) => self.say(
                Rule::Queue,
                at,
                e.span,
                "a named channel has no size, and this is a critical program",
                "make it with a size, `channel(16)`, and give it to the functions that use it",
            ),
            Callee::ChanRecv => self.say(
                Rule::Wait,
                at,
                e.span,
                "this waits for a message for as long as it takes, and this is a critical program",
                "say how long, and what happens when nothing comes: `match readings.receive_within(100) { Message(x) -> ...  TimedOut -> ...  Closed -> ... }`",
            ),
            Callee::Select(false) => self.say(
                Rule::Wait,
                at,
                e.span,
                "this waits for a message for as long as it takes, and this is a critical program",
                "say how long, and what happens when nothing comes: add the line `after 100 -> ...`",
            ),
            Callee::Panic | Callee::Dump { stop: true } => self.say(
                Rule::Panic,
                at,
                e.span,
                "this stops the process on purpose, and this is a critical program",
                "give the failure to the caller, who can handle it: `return error(\"no reading\")` in a function that gives a `T!`",
            ),
            _ => {}
        }
    }

    /// Calls into the standard library that wait forever, or end the program.
    /// `handed`: the function is given to other code, which may call it.
    fn library(&mut self, e: &Expr, sym: &str, at: usize, handed: bool) {
        let is = |module: &str, name: &str| {
            sym == check::symbol(module, name, false) || sym == check::symbol(module, name, true)
        };
        if let Some((_, _, instead)) = WAITS.iter().find(|(m, f, _)| is(m, f)) {
            self.say(
                Rule::Wait,
                at,
                e.span,
                "this waits for as long as it takes, and this is a critical program",
                format!("say how long: `{instead}`, and what happens when nothing comes"),
            );
        }
        let f = &self.prog.funcs[self.nodes[at].func];
        // (A closure of `main` is called by whoever gets it.)
        let in_main = f.name == "main" && f.module.is_empty() && !self.nodes[at].closure;
        if is("os", "exit") && (handed || !in_main) {
            self.say(
                Rule::Panic,
                at,
                e.span,
                "this ends the whole program, and this is a critical program",
                "give the failure to the caller, and leave the decision to stop to `main`",
            );
        }
    }

    // ------------------------------------------------------------ recursion

    /// Functions that call themselves, by themselves or through others:
    /// nothing says how deep they go.
    fn recursion(&mut self) {
        let syms: HashMap<String, usize> = self
            .prog
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (check::symbol(&f.module, &f.name, f.is_extern), i))
            .collect();
        let find = |to: &To| match to {
            To::Sym(s) => syms.get(s).copied(),
            To::Node(n) => Some(*n),
        };
        let mut edges: Vec<Vec<(usize, Span, bool)>> = self
            .nodes
            .iter()
            .map(|n| {
                n.calls
                    .iter()
                    .filter_map(|(to, span, spawn)| Some((find(to)?, *span, *spawn)))
                    .collect()
            })
            .collect();
        // A function kept in a field or a list, then called: it could be any
        // of the program's that takes those values. (Not in the standard
        // library: what you give it, it calls for you, and that's counted
        // where you give it.)
        for (at, types, span) in &self.through_values {
            if (self.std)(&self.prog.funcs[self.nodes[*at].func].module) {
                continue;
            }
            for (ty, to) in &self.values {
                let want = match ty {
                    Type::Func(want, _) => want,
                    _ => continue, // can't happen: only functions are here
                };
                let fits =
                    want.len() == types.len() && want.iter().zip(types).all(|(w, t)| takes(w, t));
                if let (true, Some(n)) = (fits, find(to)) {
                    edges[*at].push((n, *span, false));
                }
            }
        }
        let group = groups(&edges);
        let mut done: HashSet<usize> = HashSet::new();
        // Functions first, for their names; then closures that only call
        // each other (kept in a list they're given, say).
        let mut starts: Vec<usize> = (0..self.nodes.len()).collect();
        starts.sort_by_key(|n| self.nodes[*n].closure);
        for start in starts {
            let f = &self.prog.funcs[self.nodes[start].func];
            if (self.std)(&f.module) || done.contains(&group[start]) {
                continue;
            }
            let Some(path) = way_back(&edges, &group, start) else {
                continue;
            };
            done.insert(group[start]);
            let spawns = path.iter().any(|(_, _, spawn)| *spawn);
            let mut names: Vec<String> = Vec::new();
            for (n, _, _) in &path {
                let g = &self.prog.funcs[self.nodes[*n].func];
                let name = if g.module == f.module || g.module.is_empty() {
                    shown(g)
                } else {
                    format!(
                        "{}.{}",
                        g.module.rsplit('$').next().unwrap_or(&g.module),
                        shown(g)
                    )
                };
                if names.last() != Some(&name) {
                    names.push(name);
                }
            }
            let only_closures = self.nodes[start].closure;
            let does = if spawns {
                "starts itself again"
            } else {
                "calls itself"
            };
            let nothing = if spawns {
                "nothing says how many there may be"
            } else {
                "nothing says how deep it may go"
            };
            // `walk` alone, or `a`, which calls `b`, which calls `a`: the
            // way back ends where it started.
            names.pop();
            let me = if only_closures {
                "this function without a name".to_string()
            } else {
                format!("`{}`", shown(f))
            };
            let through = if names.is_empty() || only_closures {
                String::new()
            } else {
                let list: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
                format!(" through {}", list.join(", then "))
            };
            let help = if spawns {
                "start each process once, from one place, and let `process.supervise` start it again if it crashes"
            } else {
                "use a loop with a maximum: keep what's left to do in a list, `for turn in 0..1000 { ... }`"
            };
            self.say(
                Rule::Recursion,
                start,
                path[0].1,
                format!("{me} {does}{through}: {nothing}, and this is a critical program"),
                help,
            );
        }
    }
}

/// `Order.total`, as it's written, for a function's name inside BinX.
fn shown(f: &Func) -> String {
    f.shown()
}

/// Whether a parameter of type `want` can be given a `have`.
fn takes(want: &Type, have: &Type) -> bool {
    want == have
        || match (want, have) {
            (_, Type::Never) => true,
            (Type::Opt(w), Type::Opt(h)) => takes(w, h),
            (Type::Opt(w), _) => takes(w, have),
            (Type::List(w), Type::List(h)) => takes(w, h),
            _ => false,
        }
}

/// For each node, the group it's in: two are in one when each reaches the
/// other (Tarjan's algorithm, with a stack of its own: a program can be
/// deeper than ours).
fn groups(edges: &[Vec<(usize, Span, bool)>]) -> Vec<usize> {
    const NEW: usize = usize::MAX;
    let n = edges.len();
    let (mut index, mut low, mut group) = (vec![NEW; n], vec![0; n], vec![NEW; n]);
    let mut open: Vec<usize> = Vec::new();
    let mut next = 0;
    for root in 0..n {
        if index[root] != NEW {
            continue;
        }
        let mut work = vec![(root, 0)];
        while let Some((v, at)) = work.pop() {
            if at == 0 {
                index[v] = next;
                low[v] = next;
                next += 1;
                open.push(v);
            }
            if let Some(&(to, _, _)) = edges[v].get(at) {
                work.push((v, at + 1));
                if index[to] == NEW {
                    work.push((to, 0));
                } else if group[to] == NEW {
                    low[v] = low[v].min(index[to]);
                }
                continue;
            }
            if low[v] == index[v] {
                while let Some(w) = open.pop() {
                    group[w] = v;
                    if w == v {
                        break;
                    }
                }
            }
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }
    group
}

/// The shortest way from `start` back to itself: each step's node, where the
/// call is, and whether it's a `spawn`. None when there is none.
fn way_back(
    edges: &[Vec<(usize, Span, bool)>],
    group: &[usize],
    start: usize,
) -> Option<Vec<(usize, Span, bool)>> {
    let mut from: HashMap<usize, (usize, Span, bool)> = HashMap::new();
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some(v) = queue.pop_front() {
        for &(to, span, spawn) in &edges[v] {
            if group[to] != group[start] || from.contains_key(&to) {
                continue;
            }
            from.insert(to, (v, span, spawn));
            if to == start {
                let mut path = Vec::new();
                let mut at = start;
                loop {
                    let (before, span, spawn) = from[&at];
                    path.push((at, span, spawn));
                    at = before;
                    if at == start {
                        path.reverse();
                        return Some(path);
                    }
                }
            }
            queue.push_back(to);
        }
    }
    None
}

// ---------------------------------------------------------------- the errors

/// What binx.json says that a critical program needs, or has and shouldn't.
pub struct Project<'a> {
    /// binx.json's text, and where it starts in the source map. None: the
    /// file isn't in a project.
    pub manifest: Option<(&'a str, usize)>,
    pub each: bool,
    pub together: bool,
    pub sandbox: bool,
    pub profile: Option<&'static str>,
}

impl Project<'_> {
    /// The settings that are missing or too loose, as errors at binx.json.
    fn missing(&self, main: Span) -> Vec<Diag> {
        let Some((text, base)) = self.manifest else {
            return vec![Diag::new("a critical program needs a binx.json, with its memory limits and its sandbox", main)
                .help("run `binx init`, then add `\"critical\": true`, `\"processes\": {\"memory\": {\"each\": \"64 MB\", \"together\": \"256 MB\"}}` and `\"sandbox\": true`")];
        };
        // At the key that's about it, else at "critical", else at the start.
        let at = |key: &str| {
            [key, "critical"]
                .iter()
                .find_map(|k| {
                    let k = format!("\"{k}\"");
                    text.find(&k)
                        .map(|i| Span::new(base + i, base + i + k.len()))
                })
                .unwrap_or(Span::new(base, base + 1))
        };
        let mut out = Vec::new();
        if !(self.each && self.together) {
            let what = match (self.each, self.together) {
                (false, false) => "a critical program needs a memory limit",
                (true, _) => {
                    "a critical program needs a memory limit for all its processes together"
                }
                _ => "a critical program needs a memory limit for each process",
            };
            out.push(Diag::new(what, at("processes")).help(
                "add how much each process may use, and all of them together: `\"processes\": {\"memory\": {\"each\": \"64 MB\", \"together\": \"256 MB\"}}`",
            ));
        }
        if !self.sandbox {
            out.push(Diag::new("a critical program needs a sandbox", at("sandbox")).help(
                "`\"sandbox\": true` allows nothing outside the program; then add only what it uses, like `\"sandbox\": {\"network\": true, \"write\": [\"data\"]}`",
            ));
        }
        if let Some(p) = self.profile.filter(|p| *p != "safe") {
            out.push(
                Diag::new(
                    format!("the profile \"{p}\" turns off checks, and this is a critical program"),
                    at("profile"),
                )
                .help("take `\"profile\"` out of \"build\": every check is on without it"),
            );
        }
        out
    }
}

/// What the errors need to know about the program around the code.
pub struct Around<'a> {
    pub project: Project<'a>,
    /// A module's package, or None for your own code.
    pub owner: &'a dyn Fn(&str) -> Option<String>,
    /// The package's functions that are in the program: (module, name).
    pub built: &'a HashSet<(String, String)>,
    /// `binx check` of a file without a `main`: a part of a program, whose
    /// limits and sandbox are the program's business.
    pub part: bool,
}

/// The errors to show, in the order of the files.
pub fn errors(
    problems: Vec<Problem>,
    failures: &[FnReport],
    prog: &Program,
    a: &Around,
) -> Vec<Diag> {
    let main = prog
        .funcs
        .iter()
        .find(|f| f.module.is_empty() && f.name == "main")
        .map_or(Span::new(0, 0), |f| f.name_span);
    let mut own: Vec<Diag> = Vec::new();
    let mut theirs: BTreeMap<String, BTreeMap<Rule, usize>> = BTreeMap::new();
    for p in problems {
        match (a.owner)(&p.module) {
            None => own.push(p.diag),
            Some(pkg) => {
                if a.built.contains(&(p.module, p.func)) {
                    *theirs.entry(pkg).or_default().entry(p.rule).or_default() += 1;
                }
            }
        }
    }
    // A failure nobody handles leaves `main` and stops the program.
    for r in failures.iter().filter(|r| r.is_main) {
        let mut said: Vec<Span> = Vec::new();
        for (kind, o) in &r.kinds {
            if said.contains(&o.span) {
                continue;
            }
            said.push(o.span);
            let kinds: Vec<String> = r
                .kinds
                .iter()
                .filter(|(_, x)| x.span == o.span)
                .map(|(k, _)| crate::failures::kind_name(*k))
                .collect();
            let what = if kinds.len() > 1 || *kind >= check::FAILURE_KINDS.len() {
                "a failure here".to_string()
            } else {
                format!("a failure here ({})", kinds[0])
            };
            own.push(
                Diag::new(
                    format!("{what} would stop the program, and this is a critical program"),
                    o.span,
                )
                .help("handle it: `let x = read() catch e { ... }`, with what to do instead, or `match`"),
            );
        }
    }
    own.sort_by_key(|d| d.span.start);
    let mut out = if a.part {
        Vec::new()
    } else {
        a.project.missing(main)
    };
    for (pkg, counts) in theirs {
        let list: Vec<String> = counts.iter().map(|(r, n)| r.count(*n)).collect();
        let c = if counts.contains_key(&Rule::C) {
            "use a package written only in BinX"
        } else {
            "use another package"
        };
        out.push(
            Diag::new(
                format!("the package {pkg} isn't ready for a critical program: {}", list.join(", ")),
                imported(prog, &pkg, a.owner).unwrap_or(main),
            )
            .help(format!("{c}, or ask its authors: `binx check --critical {pkg}.bx` in its folder lists each line")),
        );
    }
    out.extend(own);
    out
}

/// Where the package comes in: the first `import` of it, yours before
/// another package's.
fn imported(prog: &Program, pkg: &str, owner: &dyn Fn(&str) -> Option<String>) -> Option<Span> {
    let mut found: Vec<(bool, Span)> = Vec::new();
    for (module, list) in &prog.import_spans {
        for (written, span) in list {
            let real = prog
                .aliases
                .get(module)
                .and_then(|m| m.get(written))
                .unwrap_or(written);
            if owner(real).as_deref() == Some(pkg) && owner(module).as_deref() != Some(pkg) {
                found.push((owner(module).is_some(), *span));
            }
        }
    }
    found.sort_by_key(|(theirs, s)| (*theirs, s.start));
    found.first().map(|(_, s)| *s)
}

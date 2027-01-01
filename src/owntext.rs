//! Text that is code: SQL, HTML, and other languages inside a text.
//!
//! `@sql(text)` above a function says that its parameter `text` is SQL.
//! It then takes only text the program wrote itself: literals, constants,
//! numbers, and what's built from those. Text from outside (a request, a
//! file, a database) is refused where it's given, since somebody could write
//! SQL in it. `@html(text)` and `@code(text)` do the same for HTML and for
//! any other language. (PHPStan calls it `literal-string`.)
//!
//! `@trusted`, or `@trusted(html)`, is the way out: what the function gives
//! back is taken as the program's own. `http.escape` has it.
//!
//! How it works: for each function, which of its parameters can end up in
//! its answer (and in `self`, for a `var fn`), and whether text from outside
//! can. A variable counts as all that's ever put in it. What isn't known is
//! from outside.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type, LIST_TOOLS};
use crate::diag::{Diag, Span};

/// Where a value's text comes from: bit 0 is outside, bit n + 1 is the
/// function's parameter n (8 at most, and `self`).
type From = u32;
const OUTSIDE: From = 1;

fn param(i: usize) -> From {
    1 << (i + 1)
}

/// The languages a text can be in, by the setting that says so.
pub const KINDS: &[(&str, &str)] = &[("sql", "SQL"), ("html", "HTML"), ("code", "code")];

/// What a function does with text.
#[derive(Clone, Copy, Default, PartialEq)]
struct Does {
    answer: From,
    /// What a `var fn` leaves in `self`.
    itself: From,
}

struct Own<'a> {
    checked: &'a Checked,
    funcs: HashMap<String, &'a Func>,
    /// Function and kind -> what it does.
    done: HashMap<Key, Does>,
    /// The same for functions that call themselves, also through others,
    /// while that's worked out: at first nothing, then what each look found.
    guess: HashMap<Key, Does>,
    /// Those looked at in this round.
    round: HashSet<Key>,
    /// How often a guess was used, and how many functions are open.
    guesses_used: usize,
    open: usize,
}

type Key = (String, usize);

pub fn check(prog: &Program, checked: &Checked) -> Result<(), Diag> {
    let marked = |f: &Func| KINDS.iter().any(|(k, _)| f.attr(k).is_some());
    if !prog.funcs.iter().any(marked) {
        return Ok(());
    }
    for f in &prog.funcs {
        names_parameters(f)?;
    }
    let mut own = Own {
        checked,
        funcs: prog
            .funcs
            .iter()
            .map(|f| (symbol(&f.module, &f.name, f.is_extern), f))
            .collect(),
        done: HashMap::new(),
        guess: HashMap::new(),
        round: HashSet::new(),
        guesses_used: 0,
        open: 0,
    };
    for f in &prog.funcs {
        for kind in 0..KINDS.len() {
            let mut b = Body::new(&mut own, f, kind);
            b.settle(&f.body);
            b.look = true;
            b.block(&f.body);
            if let Some(d) = b.wrong {
                return Err(d);
            }
        }
    }
    Ok(())
}

fn is_text(t: &TypeExpr) -> bool {
    matches!(t, TypeExpr::Named(n, _) if n == "String")
}

/// `@sql(txt)` on a function without a parameter `txt` would check nothing.
fn names_parameters(f: &Func) -> Result<(), Diag> {
    for (kind, _) in KINDS {
        let Some(a) = f.attr(kind) else { continue };
        for name in &a.args {
            let text = f.params.iter().find(|p| p.name == *name);
            if text.is_some_and(|p| is_text(&p.ty)) {
                continue;
            }
            let why = match text {
                None => format!("`{}` has no parameter `{name}`", f.shown()),
                Some(_) => format!("`{name}` isn't a String"),
            };
            let help = format!("`@{kind}(...)` names the parameters that are code, each a String");
            return Err(Diag::new(why, a.span).help(help));
        }
    }
    Ok(())
}

impl Own<'_> {
    /// Does a value of this type hold text?
    fn has_text(&self, t: &Type) -> bool {
        self.text_in(t, &mut Vec::new())
    }

    fn text_in(&self, t: &Type, seen: &mut Vec<usize>) -> bool {
        let mut fields = |sid: usize| {
            if seen.contains(&sid) {
                return false;
            }
            seen.push(sid);
            let all = &self.checked.structs[sid].fields;
            all.iter().any(|(_, t)| self.text_in(t, seen))
        };
        match t {
            // (A Byte is only ever a list's item: `to_bytes` makes text of it.)
            Type::Str | Type::Bytes | Type::Byte | Type::Json | Type::Func(..) => true,
            Type::Struct(sid) => fields(*sid),
            Type::Enum(eid) => {
                let cases = self.checked.enums[*eid].cases.clone();
                cases.into_iter().any(fields)
            }
            Type::List(t) | Type::Chan(t) | Type::Opt(t) => self.text_in(t, seen),
            Type::Map(k, v) => self.text_in(k, seen) || self.text_in(v, seen),
            Type::Int
            | Type::Float
            | Type::Decimal
            | Type::Bool
            | Type::Unit
            | Type::Never
            | Type::Proc => false,
        }
    }

    fn does(&mut self, sym: &str, kind: usize) -> Does {
        let key = (sym.to_string(), kind);
        let unknown = Does {
            answer: OUTSIDE,
            itself: OUTSIDE,
        };
        if let Some(d) = self.done.get(&key) {
            return *d;
        }
        // It calls itself, or was looked at in this round with a guess.
        if self.round.contains(&key) {
            self.guesses_used += 1;
            return self.guess.get(&key).copied().unwrap_or_default();
        }
        let Some(f) = self.funcs.get(sym).copied() else {
            return unknown;
        };
        let trusted = f
            .attr("trusted")
            .is_some_and(|a| a.args.is_empty() || a.args.iter().any(|x| x == KINDS[kind].0));
        if trusted {
            return Does::default();
        }
        if f.is_extern {
            return unknown;
        }
        loop {
            let (before, known) = (self.guesses_used, self.guess.clone());
            self.round.insert(key.clone());
            self.open += 1;
            let d = self.look_at(f, kind);
            self.open -= 1;
            if self.guesses_used == before {
                self.round.remove(&key);
                self.done.insert(key, d);
                return d;
            }
            self.guess.insert(key.clone(), d);
            if self.open > 0 {
                return d; // the first one of the circle decides
            }
            // Text only ever comes from more places, so this ends: when a
            // whole round finds what was guessed, the guesses are right.
            let round = std::mem::take(&mut self.round);
            if self.guess == known {
                for k in round {
                    let d = self.guess.remove(&k).unwrap_or_default();
                    self.done.insert(k, d);
                }
                return d;
            }
        }
    }

    fn look_at(&mut self, f: &Func, kind: usize) -> Does {
        let mut b = Body::new(self, f, kind);
        b.settle(&f.body);
        let answer = b.block(&f.body) | b.given;
        let mut itself = b.vars.get(&("self".to_string(), 0)).copied().unwrap_or(0);
        // A `var fn` without an answer gives its changed value, which an
        // interface's writes with `return` (interfaces.rs, `choose`).
        if f.method.as_ref().is_some_and(|m| m.var && !m.answers) {
            itself |= b.given;
        }
        Does { answer, itself }
    }
}

/// One function, for one kind.
struct Body<'a, 'b> {
    own: &'b mut Own<'a>,
    kind: usize,
    params: Vec<String>,
    /// Those that are a String: the ones a setting can name.
    texts: Vec<String>,
    /// Each variable, by its name and where it's declared: two loops may
    /// both have an `x`.
    vars: HashMap<(String, usize), From>,
    /// The variables in sight, the innermost last.
    scope: Vec<(String, usize)>,
    /// What `return` gives.
    given: From,
    changed: bool,
    /// Inside a closure `return` is the closure's.
    closures: usize,
    /// Where the texts that the closure being read returns early are from.
    early: From,
    /// Looking for mistakes, now that the variables are known.
    look: bool,
    /// The text's pieces that were from somewhere, to point at the one.
    pieces: HashSet<usize>,
    wrong: Option<Diag>,
}

impl<'a, 'b> Body<'a, 'b> {
    fn new(own: &'b mut Own<'a>, f: &Func, kind: usize) -> Self {
        let marked = f.attr(KINDS[kind].0);
        let vars = f.params.iter().enumerate().map(|(i, p)| {
            // Checked at each call already.
            let code = marked.is_some_and(|a| a.args.contains(&p.name));
            ((p.name.clone(), 0), if code { 0 } else { param(i) })
        });
        Body {
            kind,
            params: f.params.iter().map(|p| p.name.clone()).collect(),
            texts: f
                .params
                .iter()
                .filter(|p| is_text(&p.ty))
                .map(|p| p.name.clone())
                .collect(),
            vars: vars.collect(),
            scope: f.params.iter().map(|p| (p.name.clone(), 0)).collect(),
            own,
            given: 0,
            changed: false,
            closures: 0,
            early: 0,
            look: false,
            pieces: HashSet::new(),
            wrong: None,
        }
    }

    /// Goes over the body until no variable changes: a loop can bring text
    /// into a variable that a line above it uses. (It ends: bits are only
    /// added.)
    fn settle(&mut self, body: &Block) {
        loop {
            self.changed = false;
            self.block(body);
            if !self.changed {
                return;
            }
        }
    }

    /// Declares a variable, for the lines after this one.
    fn declare(&mut self, name: &str, at: Span, from: From) {
        self.scope.push((name.to_string(), at.start));
        self.put(name, from);
    }

    fn put(&mut self, name: &str, from: From) {
        let Some(var) = self.scope.iter().rfind(|(n, _)| n == name) else {
            return;
        };
        let v = self.vars.entry(var.clone()).or_insert(0);
        if *v | from != *v {
            *v |= from;
            self.changed = true;
        }
    }

    fn block(&mut self, b: &Block) -> From {
        let outside = self.scope.len();
        let mut last = 0;
        for s in b {
            last = self.stmt(s);
        }
        self.scope.truncate(outside);
        last
    }

    /// What the line gives, if it's a value.
    fn stmt(&mut self, s: &Stmt) -> From {
        match &s.kind {
            StmtKind::Let {
                name,
                name_span,
                value,
                ..
            } => {
                let from = self.expr(value);
                self.declare(name, *name_span, from);
            }
            StmtKind::Assign { target, value } => {
                let mut from = self.expr(value);
                self.expr(target);
                if let ExprKind::Index { base, .. } = &target.kind {
                    from |= self.stored(base, value);
                }
                // `m[name] = 1`: `m.keys()` gives `name` back.
                let mut place = target;
                while let ExprKind::Index { base, .. } | ExprKind::Field { base, .. } = &place.kind
                {
                    if let ExprKind::Index { index, .. } = &place.kind {
                        from |= self.expr(index);
                    }
                    place = base;
                }
                self.put_place(target, from);
            }
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For {
                var,
                var_span,
                iter,
                body,
            } => {
                let from = match iter {
                    ForIter::Range(a, b) => {
                        self.expr(a);
                        self.expr(b);
                        // `for name, _ in form`: here still a loop by number,
                        // but `name` is one of the Map's keys.
                        match &b.kind {
                            ExprKind::Method { recv, .. } if is_pairs(recv) => self.expr(recv),
                            _ => 0,
                        }
                    }
                    ForIter::List(l) => {
                        let from = self.expr(l);
                        // `for name in names`, a channel: each one is a
                        // message from another process, as `receive()` gives.
                        match self.own.checked.types[l.id] {
                            Type::Chan(_) => OUTSIDE,
                            _ => from,
                        }
                    }
                };
                self.declare(var, *var_span, from);
                self.block(body);
                self.scope.pop();
            }
            StmtKind::Return(Some(v)) => {
                let from = self.expr(v);
                if self.closures == 0 {
                    self.given |= from;
                } else {
                    self.early |= from;
                }
            }
            StmtKind::Break | StmtKind::Continue | StmtKind::Return(None) => {}
            StmtKind::Expr(e) => return self.expr(e),
            StmtKind::Spawn(e) => {
                self.expr(e);
            }
        }
        0
    }

    /// The Int `x` stored in `list`: in a List[Byte], it's a piece of text.
    fn stored(&self, list: &Expr, x: &Expr) -> From {
        let types = &self.own.checked.types;
        match &types[list.id] {
            Type::List(item) if **item == Type::Byte && types[x.id] == Type::Int => numbers(x),
            _ => 0,
        }
    }

    /// `order.lines[2].name = text` puts it in `order`.
    fn put_place(&mut self, target: &Expr, from: From) {
        if let Some(p) = as_place(target) {
            let root = p.root.to_string();
            self.put(&root, from);
        }
    }

    fn expr(&mut self, e: &Expr) -> From {
        let from = self.parts(e);
        // A number read from a request is still a number.
        if from == 0 || !self.own.has_text(&self.own.checked.types[e.id]) {
            return 0;
        }
        if self.look {
            self.pieces.insert(e.id);
        }
        from
    }

    fn parts(&mut self, e: &Expr) -> From {
        match &e.kind {
            ExprKind::Var(name) => {
                if self.own.checked.fnrefs[e.id].is_some() {
                    self.as_value(e);
                    return OUTSIDE;
                }
                // (Not a variable: a constant.)
                let var = self.scope.iter().rfind(|(n, _)| n == name);
                var.map_or(0, |v| self.vars.get(v).copied().unwrap_or(0))
            }
            ExprKind::Interp(parts) => parts.iter().fold(0, |all, p| match p {
                InterpPart::Expr(x) => all | self.expr(x),
                InterpPart::Lit(_) => all,
            }),
            ExprKind::List(items) => items
                .iter()
                .fold(0, |all, x| all | self.expr(x) | self.stored(e, x)),
            ExprKind::Map(items) => items
                .iter()
                .fold(0, |all, (k, v)| all | self.expr(k) | self.expr(v)),
            ExprKind::Binary(_, a, b) | ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
                self.expr(a) | self.expr(b)
            }
            ExprKind::Unary(_, x) | ExprKind::Try(x) => self.expr(x),
            ExprKind::Field { base, .. } => {
                if self.own.checked.fnrefs[e.id].is_some() {
                    self.as_value(e);
                    // `orders.show`: what `orders` is made of.
                    if self.own.checked.adapted.contains_key(&e.id) {
                        self.expr(base);
                    }
                    return OUTSIDE;
                }
                if self.own.checked.const_uses.contains(&e.id) {
                    return 0;
                }
                self.expr(base)
            }
            ExprKind::Index { base, index } => {
                self.expr(index);
                self.expr(base)
            }
            // Which of two texts is chosen may depend on a request: both are
            // the program's own.
            ExprKind::If { cond, then, els } => {
                self.expr(cond);
                let a = self.block(then);
                a | els.as_ref().map_or(0, |b| self.block(b))
            }
            ExprKind::Match { scrut, arms } => {
                let from = self.expr(scrut);
                let mut all = 0;
                for a in arms {
                    let outside = self.scope.len();
                    // (A failure can come from further away, with any text in
                    // its message: as for a `catch`.)
                    let from = match &a.pat {
                        Pattern::Case(case, _) if case == "err" => OUTSIDE,
                        _ => from,
                    };
                    for n in a.pat.binds() {
                        self.declare(n, a.pat_span, from);
                    }
                    all |= self.block(&a.body);
                    self.scope.truncate(outside);
                }
                all
            }
            ExprKind::Catch {
                value, bind, body, ..
            } => {
                let from = self.expr(value);
                let outside = self.scope.len();
                if let Some((n, at)) = bind {
                    self.declare(n, *at, OUTSIDE);
                }
                let from = from | self.block(body);
                self.scope.truncate(outside);
                from
            }
            ExprKind::Call { args, .. } => self.call(e, None, args),
            ExprKind::Method { recv, args, .. } => self.call(e, Some(recv), args),
            ExprKind::Closure { params, body, .. } => {
                self.closure(params, body, OUTSIDE);
                OUTSIDE
            }
            ExprKind::Spawn(x) | ExprKind::AsFunc(x, _) => {
                self.expr(x);
                OUTSIDE
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::CodeAddr(_) => 0,
        }
    }

    /// A closure's body, whose parameters have text from `from`: where the
    /// text of its last line, and of each `return`, is from.
    fn closure(&mut self, params: &[ClosureParam], body: &Block, from: From) -> From {
        let outside = self.scope.len();
        for p in params {
            self.declare(&p.name, p.span, from);
        }
        self.closures += 1;
        let around = std::mem::take(&mut self.early);
        let made = self.block(body) | self.early;
        self.early = around;
        self.scope.truncate(outside);
        self.closures -= 1;
        made
    }

    fn call(&mut self, e: &Expr, recv: Option<&Expr>, args: &[Arg]) -> From {
        let callee = self.own.checked.callees[e.id].clone();
        // (`http.html(x)`: the receiver is a module's name, not a value.)
        let on = match (&callee, recv) {
            (Some(Callee::Func { ufcs: false, .. }), _) | (_, None) => None,
            (Some(Callee::Ctor(_)), _) => None,
            (_, Some(r)) => Some((r, self.expr(r))),
        };
        // `cols.filter(...)` has the list's own texts, and `cols.map(...)` what
        // its function makes of them.
        if let (Some(which @ (Callee::ListMap | Callee::ListFilter)), Some((_, from))) =
            (&callee, on)
        {
            let made = match &args[0].value.kind {
                ExprKind::Closure { params, body, .. } => self.closure(params, body, from),
                _ => self.expr(&args[0].value),
            };
            let keeps = matches!(which, Callee::ListFilter);
            return if keeps { from } else { made };
        }
        let froms: Vec<From> = args.iter().map(|a| self.expr(&a.value)).collect();
        let mut all = froms.iter().fold(on.map_or(0, |(_, f)| f), |a, f| a | f);
        // Text made of numbers: `Bytes.from_list(codes)`, `out.push(b.byte(i))`.
        match (&callee, on) {
            (Some(Callee::BytesFromList | Callee::StrFromBytes), _) => {
                all |= numbers(&args[0].value);
            }
            (Some(Callee::ListFilled), _) => all |= self.stored(e, &args[1].value),
            (Some(Callee::Push | Callee::ListTool(_)), Some((r, _))) => {
                all |= args.iter().fold(0, |a, x| a | self.stored(r, &x.value));
            }
            _ => {}
        }
        let edits = match &callee {
            Some(Callee::Func { sym, .. }) => {
                return self.function(e, &sym.clone(), on, args, &froms)
            }
            Some(Callee::Push | Callee::ListSortWith) => true,
            Some(Callee::ListTool(i)) => LIST_TOOLS[*i].edits,
            // What these give is made of what they're given.
            Some(
                Callee::Ctor(_)
                | Callee::StrMethod(_)
                | Callee::BytesMethod(_)
                | Callee::ListJoin
                | Callee::ListFilled
                | Callee::StrFromBytes
                | Callee::BytesFromList
                | Callee::MapKeys
                | Callee::MapValues,
            ) => false,
            // A message, decoded JSON, a function's value...
            _ => return OUTSIDE,
        };
        if let (true, Some((r, _))) = (edits, on) {
            self.put_place(r, all);
        }
        all
    }

    fn function(
        &mut self,
        e: &Expr,
        sym: &str,
        on: Option<(&Expr, From)>,
        args: &[Arg],
        froms: &[From],
    ) -> From {
        let f = self.own.funcs.get(sym).copied();
        // Each parameter's text, by its place. (A missing one has a default,
        // which is a fixed value.)
        let mut given = vec![0; f.map_or(0, |f| f.params.len())];
        let mut at = vec![e; given.len()];
        let first = usize::from(on.is_some());
        if let (Some((r, from)), true) = (on, !given.is_empty()) {
            given[0] = from;
            at[0] = r;
        }
        for (i, (a, from)) in args.iter().zip(froms).enumerate() {
            let slot = match (&a.name, f) {
                (Some((n, _)), Some(f)) => f.params.iter().position(|p| p.name == *n),
                _ => Some(first + i),
            };
            if let Some(slot) = slot.filter(|n| *n < given.len()) {
                given[slot] = *from;
                at[slot] = &a.value;
            }
        }
        // `{city}` in SQL without a list is a value, never SQL (rows.rs).
        if let Some(v) = self.own.checked.valued.get(&e.id) {
            given[first + v.sql] = 0;
        }
        if let (true, Some(f)) = (self.look, f) {
            self.marked(f, &given, &at);
        }
        let does = self.own.does(sym, self.kind);
        let mix = |what: From| {
            let through = given.iter().enumerate();
            through.fold(what & OUTSIDE, |all, (i, from)| {
                if what & param(i) != 0 {
                    all | from
                } else {
                    all
                }
            })
        };
        if let Some((r, _)) = on.filter(|_| self.own.checked.var_calls.contains(&e.id)) {
            let from = mix(does.itself);
            self.put_place(r, from);
        }
        mix(does.answer)
    }

    /// Text from outside given to a parameter that is code.
    fn marked(&mut self, f: &Func, given: &[From], at: &[&Expr]) {
        let (setting, what) = KINDS[self.kind];
        let Some(attr) = f.attr(setting) else { return };
        for (i, p) in f.params.iter().enumerate() {
            if given[i] == 0 || !attr.args.contains(&p.name) || self.wrong.is_some() {
                continue;
            }
            let mine: Vec<&String> = (0..self.params.len())
                .filter(|n| given[i] & param(*n) != 0)
                .map(|n| &self.params[n])
                .collect();
            let mut help = match setting {
                "sql" => "give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list".to_string(),
                "html" => "escape it: `http.escape(text)` turns `<` into `&lt;`, or use the `template` package, which escapes by itself".to_string(),
                _ => "give it apart from the code, as a value".to_string(),
            };
            if given[i] & OUTSIDE == 0 {
                if let [name] = mine[..] {
                    if self.texts.contains(name) {
                        help = format!("{help}. If `{name}` is {what} written by the program, say so above this function, and each call is checked: `@{setting}({name})`");
                    }
                }
            }
            if given[i] & OUTSIDE != 0 {
                help = format!("{help}. If you know this text is safe (a file you wrote), a function marked `@trusted({setting})` says so");
            }
            let start = match mine[..] {
                [name] if given[i] & OUTSIDE == 0 => format!("`{name}` can be anybody's text"),
                _ => "this has text that the program didn't write".to_string(),
            };
            self.wrong = Some(
                Diag::new(
                    format!("{start}, and `{}` reads it as {what}", f.shown()),
                    self.piece(at[i]),
                )
                .help(help),
            );
        }
    }

    /// `name` in `"select ... '{name}'"`: the piece to look at.
    fn piece(&self, e: &Expr) -> Span {
        let parts: Vec<&Expr> = match &e.kind {
            ExprKind::Interp(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    InterpPart::Expr(x) => Some(x),
                    InterpPart::Lit(_) => None,
                })
                .collect(),
            ExprKind::Binary(_, a, b) => vec![a, b],
            _ => Vec::new(),
        };
        let bad = parts.into_iter().find(|x| self.pieces.contains(&x.id));
        bad.map_or(e.span, |x| self.piece(x))
    }

    /// A function with a parameter that is code, used as a value: its calls
    /// can't be checked.
    fn as_value(&mut self, e: &Expr) {
        let sym = self.own.checked.fnrefs[e.id].clone().unwrap_or_default();
        let Some(f) = self.own.funcs.get(&sym) else {
            return;
        };
        let (setting, what) = KINDS[self.kind];
        if self.look && f.attr(setting).is_some() && self.wrong.is_none() {
            let shown = f.shown();
            self.wrong = Some(
                Diag::new(
                    format!("`{shown}` reads its text as {what}, so it can't be used as a value"),
                    e.span,
                )
                .help("what it's given couldn't be checked: write a function that calls it, and use that one"),
            );
        }
    }
}

/// Text made of these numbers is the program's own only if they're written
/// there: `[72, 105]`. Others can be a visitor's text, read byte by byte.
fn numbers(e: &Expr) -> From {
    match &e.kind {
        ExprKind::Int(_) => 0,
        ExprKind::List(items) => items.iter().fold(0, |all, x| all | numbers(x)),
        _ => OUTSIDE,
    }
}

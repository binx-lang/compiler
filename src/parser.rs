//! Recursive-descent parser.
//!
//! Precedence, lowest to highest (docs/spec-grammar.md, section 9.1):
//!   short if `c ? a : b`  <  catch  <  ?? and ?: (one level)  <  or  <  and
//!   <  not  <  comparisons (non-chaining)  <  |  <  ^  <  &  <  << >>
//!   <  + - +% -%  <  * / % *%  <  unary - ~  <  postfix (.field, .method(),
//!   [index], ?)  <  literals, names, calls, if, match, closures, spawn

use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{IPart, Tok, Token};

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    next_id: usize,
    module: String,
    /// Standard-library modules may declare `extern fn`.
    is_std: bool,
    /// (copy, original) literals: see `Module::twins`.
    twins: Vec<(usize, usize)>,
    /// Inside an interface: whether the function just read has no body, so
    /// a type must bring it.
    needed: Option<bool>,
    /// In a condition (`if`, `while`, `for`, `match`): a `{` there opens the
    /// block, so it can't start a Map (write the Map in parentheses).
    no_map: bool,
    /// Parsing a one-line match arm: a `,` may end it.
    in_arm: bool,
    /// The span of every expression, for runtime error messages.
    spans: Vec<Span>,
    /// `let`s to put before the statement just parsed: the index expressions
    /// of an assignment's target, evaluated once (see `hoist_indexes`). A
    /// statement takes only those it added (from its mark on): a statement
    /// nested in its value, like a `match` arm, leaves the outer ones alone.
    hoisted: Vec<Stmt>,
    /// See `Module::low_braces`.
    low_braces: Vec<usize>,
    /// See `Module::split_calcs`.
    split_calcs: Vec<SplitCalc>,
    /// Operators at the end of a line whose calculation is still being
    /// parsed.
    split_ops: Vec<(Span, usize)>,
    /// How many blocks, parentheses and brackets are open.
    nested: usize,
    /// How many expressions and statements are being parsed, one inside
    /// another.
    depth: usize,
    /// For each expression, by id from `first_id`: how many are inside one
    /// another in it.
    depths: Vec<u32>,
    first_id: usize,
    /// Where the code first went past `MAX_NESTED` or `MAX_CHAIN`.
    too_deep: Option<Diag>,
}

/// The compiler's work follows the code's nesting, on a stack that has an
/// end: main.rs gives it one large enough for these. The browser's (wasm/)
/// is much smaller.
const IN_BROWSER: bool = cfg!(target_arch = "wasm32");

/// How many blocks, parentheses and brackets can be inside one another.
const MAX_NESTED: usize = if IN_BROWSER { 50 } else { 1000 };

/// How many steps a chain can have (`a + b + c`, `else if`, `??`), counting
/// what each step has inside: programs write these, a table as an `else if`
/// for each row.
const MAX_CHAIN: usize = if IN_BROWSER { 200 } else { 20_000 };

/// What's written in `#[...]` above a type or a field.
#[derive(Default)]
struct Attributes {
    /// The first one's name, for messages; empty when there's none.
    first: String,
    sensitive: bool,
    /// `#[Mark]`
    mark: bool,
    marks: Vec<Mark>,
}

/// Code with a word that an edition keeps: when it's another language's way to
/// write something (`const x = 3`), what BinX writes instead. Another name for
/// it, which is what the edition asks for, wouldn't help.
pub fn instead(toks: Vec<Token>, next_id: usize, module: &str, is_std: bool) -> Option<Diag> {
    let d = parse(toks, next_id, module, is_std).err()?;
    d.msg.starts_with("BinX has no").then_some(d)
}

/// Parses one file of `module`. Expression ids start at `first_id`; returns
/// the module and the next free id.
pub fn parse(
    toks: Vec<Token>,
    first_id: usize,
    module: &str,
    is_std: bool,
) -> Result<(Module, usize), Diag> {
    let mut p = Parser {
        toks,
        pos: 0,
        next_id: first_id,
        module: module.to_string(),
        is_std,
        twins: Vec::new(),
        no_map: false,
        in_arm: false,
        spans: Vec::new(),
        hoisted: Vec::new(),
        low_braces: Vec::new(),
        needed: None,
        split_calcs: Vec::new(),
        split_ops: Vec::new(),
        nested: 0,
        depth: 0,
        depths: Vec::new(),
        first_id,
        too_deep: None,
    };
    let m = p.module();
    match p.too_deep {
        Some(d) => Err(d),
        None => Ok((m?, p.next_id)),
    }
}

type R<T> = Result<T, Diag>;

/// The channels of one `select` (runtime/sched.c has a bit for each).
const MAX_SELECT: usize = 64;

/// A line of a `select`, `job = jobs.receive() -> work(job)`.
struct SelectLine {
    /// The hidden variable that holds the channel.
    held: String,
    /// The name for what's received, if it has one.
    name: Option<(String, Span)>,
    chan: Expr,
    body: Block,
}

/// One `catch`: the kind it handles, the failure's name, and what it does.
type CatchClause = (Option<(String, Span)>, Option<(String, Span)>, Block);

/// How to write a long calculation.
pub const ON_SEVERAL_LINES: &str = "a calculation ends at the end of its line; to write it over several lines, put it in parentheses: `(` before its first value and `)` after its last";

/// `@endless` is for a function whose work is one `while true` loop.
fn endless_shape(f: &Func) -> R<()> {
    let Some(a) = f.attr("endless") else {
        return Ok(());
    };
    match endless_loops(&f.body) {
        1 => Ok(()),
        n => Err(Diag::new(
            format!(
                "`@endless` is for a function with one `while true` loop, and `{}` has {}",
                f.shown(),
                if n == 0 { "none".to_string() } else { n.to_string() }
            ),
            a.span,
        )
        .help(if n == 0 {
            "take `@endless` out, or put it above the function whose loop runs until the program stops"
        } else {
            "keep the one loop that runs until the program stops, and give each loop inside it a maximum: `for turn in 0..100 { ... }`"
        })),
    }
}

/// The `while true` loops of a function, those inside its `if`s and other
/// loops included.
fn endless_loops(b: &Block) -> usize {
    fn inside(e: &Expr) -> usize {
        match &e.kind {
            ExprKind::If { then, els, .. } => {
                endless_loops(then) + els.as_ref().map_or(0, endless_loops)
            }
            ExprKind::Match { arms, .. } => arms.iter().map(|a| endless_loops(&a.body)).sum(),
            ExprKind::Catch { value, body, .. } => inside(value) + endless_loops(body),
            _ => 0,
        }
    }
    b.iter()
        .map(|s| match &s.kind {
            StmtKind::While { cond, body } => {
                usize::from(matches!(cond.kind, ExprKind::Bool(true))) + endless_loops(body)
            }
            StmtKind::For { body, .. } => endless_loops(body),
            StmtKind::Let { value, .. } | StmtKind::Expr(value) | StmtKind::Return(Some(value)) => {
                inside(value)
            }
            StmtKind::Assign { value, .. } => inside(value),
            _ => 0,
        })
        .sum()
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }

    fn span(&self) -> Span {
        self.toks[self.pos].span
    }

    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }

    fn advance(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        if t.split {
            let next = self.span().start;
            self.split_ops.push((t.span, next));
        }
        t
    }

    fn at(&self, t: &Tok) -> bool {
        self.peek() == t
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.at(t) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, t: Tok, ctx: &str) -> R<Token> {
        if self.at(&t) {
            Ok(self.advance())
        } else if let Some(d) = self.fat_arrow() {
            Err(d)
        } else {
            if matches!(t, Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Comma) {
                if let Some(d) = self.misread_value() {
                    return Err(d);
                }
            }
            let help = match t {
                Tok::RParen => {
                    "every `(` needs a matching `)`: add the missing `)`, or a `,` between values"
                }
                Tok::RBracket => {
                    "every `[` needs a matching `]`: add the missing `]`, or a `,` between items"
                }
                Tok::RBrace => "every `{` needs a matching `}`",
                Tok::Colon => {
                    "a name and its type are written with `:` between them, like `age: Int`"
                }
                Tok::Arrow => "a `match` arm is written `pattern -> what to do`",
                Tok::In => "a loop is written `for item in list {`, `for i, item in list {` or `for i in 0..10 {`",
                _ => "this line has a symbol missing or one too many here",
            };
            Err(Diag::new(
                format!(
                    "expected {} {ctx}, found {}",
                    t.describe(),
                    self.peek().describe()
                ),
                self.span(),
            )
            .help(help))
        }
    }

    fn ident(&mut self, ctx: &str) -> R<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(n) => {
                let s = self.advance().span;
                Ok((n, s))
            }
            other => Err(Diag::new(
                format!("expected a name {ctx}, found {}", other.describe()),
                self.span(),
            )
            .help("names start with a letter or `_` and use letters, digits and `_`, like `total` or `user_name`")),
        }
    }

    /// A name that this line declares. `self` always means the value a method
    /// is called on: another one would take its place, and a `var fn` would
    /// give that one back.
    fn new_name(&mut self, ctx: &str) -> R<(String, Span)> {
        let (name, span) = self.ident(ctx)?;
        if name == "self" {
            return Err(Diag::new("`self` can't be the name of something else", span)
                .help("`self` is the value a method is called on: pick another name, like `other` or `item`"));
        }
        Ok((name, span))
    }

    /// The name of a field or a method being declared: a keyword is fine
    /// when `next` follows it (`type: String`, `fn match(self)`), as it's
    /// only ever used after a dot or as a label.
    fn member(&mut self, next: Tok, ctx: &str) -> R<(String, Span)> {
        if let Some(word) = self.peek().as_name() {
            if self.peek_at(1) == &next {
                return Ok((word.to_string(), self.advance().span));
            }
        }
        self.ident(ctx)
    }

    /// After `import`: `stats`, `math as m` or `stats.{average, median}`,
    /// with the folders of the file before it: `models.order`.
    fn import(&mut self) -> R<Import> {
        let (mut module, mut span) = self.ident("of the module to import")?;
        let mut folders = Vec::new();
        let mut names = Vec::new();
        while self.at(&Tok::Dot) && matches!(self.peek_at(1), Tok::Ident(_)) {
            self.advance();
            let (next, at) = self.ident("of the module to import")?;
            folders.push(std::mem::replace(&mut module, next));
            span = span.to(at);
        }
        if self.eat(&Tok::Dot) {
            let open = self.span();
            self.expect(
                Tok::LBrace,
                &format!(
                    "to list what to take from `{module}`, like `import {module}.{{name, other}}`"
                ),
            )?;
            loop {
                self.skip_newlines();
                if self.at(&Tok::RBrace) {
                    break;
                }
                names.push(self.ident(&format!("to take from `{module}`"))?);
                // `{encode as e64}`, as other languages have it.
                if matches!(self.peek(), Tok::Ident(w) if w == "as") {
                    let name = names.last().map(|n| n.0.as_str()).unwrap_or_default();
                    return Err(Diag::new("a name in braces keeps its name", self.span())
                        .help(format!("give the file another one: `import {module} as other`, then write `other.{name}` (when `{name}` is a file in the folder `{module}`: `import {module}.{name} as other`)")));
                }
                self.skip_newlines();
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.skip_newlines();
            self.expect(Tok::RBrace, "to close the list of names")?;
            if names.is_empty() {
                return Err(Diag::new(format!("no names between the braces of `import {module}.{{}}`"), open)
                    .help(format!("list what to use without `{module}.`, like `import {module}.{{name}}`, or write `import {module}`")));
            }
        }
        let mut alias = None;
        if matches!(self.peek(), Tok::Ident(w) if w == "as") {
            let as_span = self.advance().span;
            let (a, a_span) = self.ident(&format!("for `{module}` in this file"))?;
            if !names.is_empty() {
                return Err(Diag::new("an import takes a list of names or a new name, not both", as_span)
                    .help(format!("pick one: `import {module}.{{...}}` to use those names alone, or `import {module} as {a}` to call the module `{a}`")));
            }
            alias = Some((a, a_span));
        }
        Ok(Import {
            folders,
            module,
            span,
            alias,
            names,
            listed: false,
            exported: false,
        })
    }

    fn skip_newlines(&mut self) {
        while self.at(&Tok::Newline) {
            self.advance();
        }
    }

    /// `assert(cond)`, `assert(cond, "message")` and `assert_eq(actual, expected)`
    /// become plain BinX: an `if` that calls `panic` with a message saying what
    /// failed. assert_eq evaluates each side once, into variables named with a
    /// `$`, which no BinX program can write.
    fn assertion(&mut self, name: &str, name_span: Span, args: Vec<Arg>, span: Span) -> R<Expr> {
        if let Some(a) = args.iter().find(|a| a.name.is_some()) {
            return Err(Diag::new(
                format!("`{name}` does not take named arguments"),
                a.name.as_ref().unwrap().1,
            )
            .help("pass the values in order: assert(total > 0, \"the total must be positive\")"));
        }
        let mut vals: Vec<Expr> = args.into_iter().map(|a| a.value).collect();
        let lit = |p: &mut Self, s: &str| p.node(ExprKind::Str(s.to_string()), span);
        let (pre, cond, msg): (Vec<Stmt>, Expr, Expr) = if name == "assert" {
            if vals.is_empty() || vals.len() > 2 {
                return Err(Diag::new(
                    "`assert` takes a condition and, optionally, a message",
                    name_span,
                )
                .help("assert(total > 0) or assert(total > 0, \"the total must be positive\")"));
            }
            let msg = if vals.len() == 2 {
                vals.pop().unwrap()
            } else {
                lit(self, "assertion failed")
            };
            let c = vals.pop().unwrap();
            let not = self.node(ExprKind::Unary(UnOp::Not, Box::new(c)), span);
            (Vec::new(), not, msg)
        } else {
            if vals.len() != 2 {
                return Err(Diag::new(
                    "`assert_eq` takes two values: what you got, then what you expected",
                    name_span,
                )
                .help("assert_eq(total(prices), 42)"));
            }
            let expected = vals.pop().unwrap();
            let actual = vals.pop().unwrap();
            // A literal or a variable is used as it is (twice, as fresh nodes),
            // so `assert_eq(price, 1.50)` still reads 1.50 as a Decimal when
            // `price` is one. Anything else is evaluated once, into a variable.
            // The message's nodes are all in `twins`: that's how the checker
            // knows them, and lets them be of any type.
            let mut pre = Vec::new();
            let mut sides = Vec::new();
            for (var, v) in [("$actual", actual), ("$expected", expected)] {
                if let Some(copy) = self.fresh(&v) {
                    sides.push((v, InterpPart::Expr(copy)));
                    continue;
                }
                // `[]`, `{}` and `none` get their type from the other side.
                let empty = match &v.kind {
                    ExprKind::List(items) if items.is_empty() => "[]",
                    ExprKind::Map(entries) if entries.is_empty() => "{}",
                    ExprKind::None => "none",
                    _ => "",
                };
                if !empty.is_empty() {
                    sides.push((v, InterpPart::Lit(empty.into())));
                    continue;
                }
                let vs = v.span;
                pre.push(Stmt {
                    kind: StmtKind::Let {
                        name: var.into(),
                        name_span: vs,
                        mutable: false,
                        ty: None,
                        value: v,
                    },
                    span: vs,
                });
                let a = self.node(ExprKind::Var(var.into()), vs);
                let b = self.node(ExprKind::Var(var.into()), vs);
                self.twins.push((b.id, a.id));
                sides.push((a, InterpPart::Expr(b)));
            }
            let (r, r2) = sides.pop().unwrap();
            let (l, l2) = sides.pop().unwrap();
            let ne = self.node(ExprKind::Binary(BinOp::Ne, Box::new(l), Box::new(r)), span);
            // Its own twin: a comparison that takes optionals too.
            self.twins.push((ne.id, ne.id));
            let (l, r) = (l2, r2);
            let msg = self.node(
                ExprKind::Interp(vec![
                    InterpPart::Lit("assert_eq failed: got ".into()),
                    l,
                    InterpPart::Lit(", expected ".into()),
                    r,
                ]),
                span,
            );
            (pre, ne, msg)
        };
        let panic = self.node(
            ExprKind::Call {
                name: "panic".into(),
                name_span,
                args: vec![Arg {
                    name: None,
                    value: msg,
                }],
            },
            span,
        );
        let check = self.node(
            ExprKind::If {
                cond: Box::new(cond),
                then: vec![Stmt {
                    kind: StmtKind::Expr(panic),
                    span,
                }],
                els: None,
            },
            span,
        );
        if pre.is_empty() {
            return Ok(check);
        }
        let mut body = pre;
        body.push(Stmt {
            kind: StmtKind::Expr(check),
            span,
        });
        let yes = self.node(ExprKind::Bool(true), span);
        Ok(self.node(
            ExprKind::If {
                cond: Box::new(yes),
                then: body,
                els: None,
            },
            span,
        ))
    }

    /// A copy, with new ids, of a literal or a variable (`-2.5` and a list of
    /// literals included); `None` for anything that does work when evaluated.
    fn fresh(&mut self, e: &Expr) -> Option<Expr> {
        let kind = match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Var(_) => e.kind.clone(),
            ExprKind::Unary(UnOp::Neg, x)
                if matches!(
                    x.kind,
                    ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::BigInt
                ) =>
            {
                ExprKind::Unary(UnOp::Neg, Box::new(self.fresh(x)?))
            }
            // `["paid", "sent"]`: its items are read as what the other side's are.
            ExprKind::List(items)
                if !items.is_empty()
                    && items.iter().all(|x| {
                        let x = if let ExprKind::Unary(UnOp::Neg, x) = &x.kind {
                            x
                        } else {
                            x
                        };
                        matches!(
                            x.kind,
                            ExprKind::Int(_)
                                | ExprKind::Float(_)
                                | ExprKind::BigInt
                                | ExprKind::Str(_)
                        )
                    }) =>
            {
                let copies: Option<Vec<Expr>> = items.iter().map(|x| self.fresh(x)).collect();
                ExprKind::List(copies?)
            }
            _ => return None,
        };
        let copy = self.node(kind, e.span);
        self.twins.push((copy.id, e.id));
        Some(copy)
    }

    /// `body`, which goes after a `let` of `name` that the compiler writes. When it has one of
    /// its own, `for i, x in xs { let x = x + 1`, it's a block inside the other.
    fn under(&mut self, name: &str, body: Block) -> Block {
        if !declares(&body, name) {
            return body;
        }
        vec![inner_block(body, &mut |kind, span| self.node(kind, span))]
    }

    fn node(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.next_id;
        self.next_id += 1;
        self.spans.push(span);
        let depth = 1 + self.depth_inside(&kind);
        if depth as usize > MAX_CHAIN {
            // Nothing walks a value this deep, not even to free it.
            std::mem::forget(kind);
            self.stop(too_long(self.prev_span()));
            self.depths.push(1);
            return Expr {
                id,
                kind: ExprKind::None,
                span,
            };
        }
        self.depths.push(depth);
        Expr { id, kind, span }
    }

    /// The deepest of the expressions right inside a new one.
    fn depth_inside(&self, kind: &ExprKind) -> u32 {
        let d = |e: &Expr| self.depths[e.id - self.first_id];
        let args = |args: &[Arg]| args.iter().map(|a| d(&a.value)).max().unwrap_or(0);
        match kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_)
            | ExprKind::CodeAddr(_) => 0,
            ExprKind::Map(entries) => {
                let both = entries.iter().map(|(k, v)| d(k).max(d(v)));
                both.max().unwrap_or(0)
            }
            ExprKind::Interp(parts) => {
                let values = parts.iter().map(|p| match p {
                    InterpPart::Lit(_) => 0,
                    InterpPart::Expr(e) => d(e),
                });
                values.max().unwrap_or(0)
            }
            ExprKind::List(items) => items.iter().map(d).max().unwrap_or(0),
            ExprKind::Unary(_, e)
            | ExprKind::Try(e)
            | ExprKind::Spawn(e)
            | ExprKind::AsFunc(e, _)
            | ExprKind::Field { base: e, .. } => d(e),
            ExprKind::Binary(_, a, b)
            | ExprKind::Coalesce(a, b)
            | ExprKind::Elvis(a, b)
            | ExprKind::Index { base: a, index: b } => d(a).max(d(b)),
            ExprKind::Call { args: a, .. } => args(a),
            ExprKind::Method { recv, args: a, .. } => d(recv).max(args(a)),
            ExprKind::If { cond, then, els } => d(cond)
                .max(self.depth_of_block(then))
                .max(els.as_ref().map_or(0, |b| self.depth_of_block(b))),
            ExprKind::Match { scrut, arms } => {
                let arms = arms.iter().map(|a| self.depth_of_block(&a.body));
                d(scrut).max(arms.max().unwrap_or(0))
            }
            ExprKind::Catch { value, body, .. } => d(value).max(self.depth_of_block(body)),
            ExprKind::Closure { body, .. } => self.depth_of_block(body),
        }
    }

    fn depth_of_block(&self, b: &Block) -> u32 {
        let d = |e: &Expr| self.depths[e.id - self.first_id];
        let stmts = b.iter().map(|s| match &s.kind {
            StmtKind::Let { value: e, .. }
            | StmtKind::Spawn(e)
            | StmtKind::Return(Some(e))
            | StmtKind::Expr(e) => d(e),
            StmtKind::Assign { target, value } => d(target).max(d(value)),
            StmtKind::While { cond, body } => 1 + d(cond).max(self.depth_of_block(body)),
            StmtKind::For { iter, body, .. } => {
                let iter = match iter {
                    ForIter::List(e) => d(e),
                    ForIter::Range(a, b) => d(a).max(d(b)),
                };
                1 + iter.max(self.depth_of_block(body))
            }
            StmtKind::Break | StmtKind::Continue | StmtKind::Return(None) => 0,
        });
        stmts.max().unwrap_or(0)
    }

    /// Keeps why the code can't be parsed (`parse` gives it), and skips the
    /// rest of the file.
    fn stop(&mut self, why: Diag) -> Diag {
        self.pos = self.toks.len() - 1;
        self.too_deep.get_or_insert(why).clone()
    }

    /// Runs `f`, which parses something inside what is being parsed.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_CHAIN {
            return Err(self.stop(too_long(self.prev_span())));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// Runs `f`, which parses what is inside a block, parentheses or brackets.
    fn inside<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.nested >= MAX_NESTED {
            let d = Diag::new(
                format!("the code is nested more than {MAX_NESTED} levels deep here"),
                self.prev_span(),
            )
            .help("each block, `(`, `[` and `{` inside another is a level: move the inner part to a function, or store it in a variable first");
            return Err(self.stop(d));
        }
        self.nested += 1;
        let r = f(self);
        self.nested -= 1;
        r
    }

    /// After a statement: a newline, or a following `}` / EOF (or `,` after
    /// a one-line match arm).
    /// `=>` outside a closure: `>=` with the signs swapped, or PHP's `=>`
    /// for arrays and `match`.
    fn fat_arrow(&self) -> Option<Diag> {
        self.at(&Tok::FatArrow).then(|| {
            Diag::new("BinX uses `=>` only in closures, like `fn(x: Int) => x * 2`", self.span()).help(
                "to compare, the `>` comes first: `if age >= 18 {`. A map is written `{\"a\": 1}` and a `match` case `18 -> ...`",
            )
        })
    }

    fn end_of_statement(&mut self) -> R<()> {
        if let Some(d) = self.fat_arrow() {
            return Err(d);
        }
        match self.peek() {
            Tok::Newline => {
                self.advance();
                Ok(())
            }
            Tok::RBrace | Tok::Eof => Ok(()),
            Tok::Comma if self.in_arm => Ok(()),
            Tok::PlusPlus | Tok::MinusMinus => Err(Diag::new(
                format!(
                    "`{}` can't be used inside an expression",
                    if self.peek() == &Tok::PlusPlus {
                        "++"
                    } else {
                        "--"
                    }
                ),
                self.span(),
            )
            .help("`i++` is a statement of its own: put it on its own line, then use `i`")),
            Tok::Ident(w) if matches!(w.as_str(), "elseif" | "elif" | "elsif") => {
                Err(Diag::new(format!("BinX has no `{w}`"), self.span())
                    .help("write `} else if condition {`, with a space between `else` and `if`"))
            }
            other => {
                if let Some(d) = self.misread_value() {
                    return Err(d);
                }
                let after = match &self.toks[self.pos.saturating_sub(1)].tok {
                    Tok::Newline | Tok::LBrace => String::new(),
                    t => format!(" after {}", t.describe()),
                };
                let extra = Diag::new(
                    format!("there's an extra {}{after}", other.describe()),
                    self.span(),
                );
                if self.in_arm {
                    return Err(extra.help(
                        "each `match` arm goes on its own line; on one line, put a `,` between them: `some(n) -> n, none -> 0`",
                    ));
                }
                Err(extra.help(
                    "each statement ends at the end of its line: remove it, put it on a line of its own, or join the two with an operator, like `1 + 2`",
                ))
            }
        }
    }

    /// A value right after a name on the same line, where BinX expects an
    /// operator, a `,` or the end of the line. Almost always a call written
    /// without parentheses (`print "hi"`, `time.zone "UTC"`, `xs.push 5`), or
    /// a word from another language (`echo`, `function`, `new`, `throw`).
    fn misread_value(&self) -> Option<Diag> {
        let last = self.pos.checked_sub(1)?;
        let Tok::Ident(_) = self.toks[last].tok else {
            return None;
        };
        // The whole name: `print`, `time.zone`, `user.address.city`.
        let mut first = last;
        while first >= 2
            && self.toks[first - 1].tok == Tok::Dot
            && matches!(self.toks[first - 2].tok, Tok::Ident(_))
        {
            first -= 2;
        }
        if first >= 1 && self.toks[first - 1].tok == Tok::Dot {
            return None; // `f().name "x"`: not a plain name
        }
        let name: String = self.toks[first..=last]
            .iter()
            .map(|t| match &t.tok {
                Tok::Ident(n) => n.as_str(),
                _ => ".",
            })
            .collect();
        // `foreach (xs as x)`: PHP's loop, read as a call so far.
        let php_loop = first >= 2
            && self.toks[first - 1].tok == Tok::LParen
            && self.toks[first - 2].tok == Tok::Ident("foreach".into());
        if php_loop {
            return Some(
                Diag::new("BinX has no `foreach`", self.toks[first - 2].span)
                    .help(format!("write `for item in {name} {{`")),
            );
        }
        let alone = first == 0
            || matches!(
                self.toks[first - 1].tok,
                Tok::Newline | Tok::LBrace | Tok::RBrace
            );
        let arg = match self.peek() {
            Tok::Str(t) if t.len() <= 40 && !t.contains(['"', '\\', '\n', '{', '}']) => {
                format!("\"{t}\"")
            }
            Tok::Int(v) => v.to_string(),
            Tok::Ident(n) => n.clone(),
            Tok::True => "true".into(),
            Tok::False => "false".into(),
            Tok::Str(_) | Tok::Interp(_) | Tok::Float(_) | Tok::BigInt => "...".into(),
            Tok::LBrace if alone && matches!(name.as_str(), "try" | "do") => String::new(),
            Tok::LParen | Tok::LBracket if alone => String::new(),
            _ => return None,
        };
        let d = |msg: String, help: String| Some(Diag::new(msg, self.span()).help(help));
        if first == last && (alone || name == "new") {
            match name.as_str() {
                "echo" | "puts" | "printf" | "console" => {
                    let a = if arg.is_empty() { "..." } else { &arg };
                    return d(
                        format!("BinX has no `{name}`"),
                        format!("to show text, write `print({a})`"),
                    );
                }
                "function" | "func" | "def" | "fun" => {
                    return d(
                        format!("BinX has no `{name}`"),
                        format!("functions start with `fn`: `fn {arg}(...) {{`"),
                    );
                }
                "new" => {
                    return d(
                        "BinX has no `new`".into(),
                        format!("make a value by calling its type: `{arg}(...)`"),
                    );
                }
                "const" => {
                    return d(
                        "BinX has no `const`".into(),
                        format!(
                            "a value that doesn't change is written with `let`: `let {arg} = ...`"
                        ),
                    );
                }
                "throw" | "raise" => {
                    return d(format!("BinX has no `{name}`"), "to fail, return an error: `return error(\"what went wrong\")`, from a function declared `-> T!`".into());
                }
                "switch" => {
                    return d(
                        "BinX has no `switch`".into(),
                        format!("use `match`: `match {arg} {{ 1 -> ...  _ -> ... }}`"),
                    );
                }
                "try" => {
                    return d("BinX has no `try` blocks".into(), "handle a failure where it happens: `fs.read(path) catch e { ... }`, or pass it up with `fs.read(path)?` from a function declared `-> T!`".into());
                }
                "foreach" => {
                    return d(
                        "BinX has no `foreach`".into(),
                        "write `for item in list {`".into(),
                    );
                }
                _ => {}
            }
        }
        if arg.is_empty() {
            return None;
        }
        d(
            format!("`{name}` is missing its parentheses"),
            format!("to call it, put what it's given in parentheses: `{name}({arg})`"),
        )
    }

    /// The `:` between a parameter's or field's name and its type.
    fn type_colon(&mut self, kind: &str, name: &str) -> R<()> {
        if self.eat(&Tok::Colon) {
            return Ok(());
        }
        let example = if kind == "field" { "String" } else { "Int" };
        // `int a`, `String name`: PHP, Java and C put the type first.
        let first = match name {
            "int" | "integer" | "long" | "short" | "uint" => Some("Int"),
            "string" | "str" => Some("String"),
            "float" | "double" => Some("Float"),
            "bool" | "boolean" => Some("Bool"),
            n if n.starts_with(char::is_uppercase) => Some(n),
            _ => None,
        };
        Err(match self.peek() {
            Tok::Ident(t) if first.is_some() && !t.starts_with(char::is_uppercase) => Diag::new(
                format!("the name of a {kind} comes first, then its type"),
                self.span(),
            )
            .help(format!("write `{t}: {}`", first.unwrap_or_default())),
            // Go's `x Int`.
            Tok::Ident(t) => Diag::new(
                format!("put `:` between `{name}` and its type"),
                self.span(),
            )
            .help(format!("write `{name}: {t}`")),
            _ => Diag::new(format!("{kind} `{name}` needs a type"), self.span()).help(format!(
                "write `{name}: {example}` (or String, Int, Float, Bool, your own type...)"
            )),
        })
    }

    /// The `{` that opens the body of `what`: on the same line, or the next.
    fn open_block(&mut self, what: &str) -> R<Span> {
        if let Some(d) = self.fat_arrow() {
            return Err(d);
        }
        if self.at(&Tok::Newline) && self.peek_past_newlines() == &Tok::LBrace {
            self.skip_newlines();
            let start = self.span().start;
            self.low_braces.push(start);
        }
        if self.at(&Tok::LBrace) {
            return Ok(self.advance().span);
        }
        let is_fn = what.starts_with("function");
        let next = match self.toks.get(self.pos + 1).map(|t| &t.tok) {
            Some(Tok::Ident(n)) => n.clone(),
            _ => "Int".into(),
        };
        let prev = match &self.toks[self.pos.saturating_sub(1)].tok {
            Tok::Ident(n) => n.clone(),
            _ => "x".into(),
        };
        Err(match self.peek() {
            // TypeScript and Python's `fn add(a: Int): Int {`.
            Tok::Colon if is_fn => Diag::new("BinX writes the result type after `->`", self.span())
                .help(format!("write `-> {next} {{` instead of `: {next} {{`")),
            // Python's `if x > 1:`.
            Tok::Colon => Diag::new("blocks use braces in BinX, not `:`", self.span()).help(
                format!("end the line with `{{` instead of `:`, and close {what} with `}}`"),
            ),
            // `if x = 5 {`
            Tok::Assign => {
                let value = match self.toks.get(self.pos + 1).map(|t| &t.tok) {
                    Some(Tok::Int(v)) => v.to_string(),
                    Some(Tok::Ident(n)) => n.clone(),
                    Some(Tok::True) => "true".into(),
                    Some(Tok::False) => "false".into(),
                    Some(Tok::Str(t)) if !t.contains(['"', '\\', '{', '}']) => format!("\"{t}\""),
                    _ => "...".into(),
                };
                Diag::new("`=` stores a value; to compare, write `==`", self.span())
                    .help(format!("`{prev} == {value}`"))
            }
            other => Diag::new(
                format!("expected `{{` to start {what}, found {}", other.describe()),
                self.span(),
            )
            .help(if is_fn {
                "a function's body is written in braces: `fn main() {` ... `}`"
            } else {
                "a block is written in braces: `if total > 0 {` ... `}`"
            }),
        })
    }

    /// `{ statements }`: the body of `what`.
    fn braced_block(&mut self, what: &str) -> R<Block> {
        let open = self.open_block(what)?;
        let saved = (self.no_map, self.in_arm);
        (self.no_map, self.in_arm) = (false, false);
        let b = self.block();
        (self.no_map, self.in_arm) = saved;
        let b = b.map_err(|d| unclosed(d, open, what))?;
        self.expect(Tok::RBrace, &format!("to close {what}"))?;
        Ok(b)
    }

    /// The first token after any line breaks.
    fn peek_past_newlines(&self) -> &Tok {
        let mut k = 0;
        while self.peek_at(k) == &Tok::Newline {
            k += 1;
        }
        self.peek_at(k)
    }

    /// At a `{`: is it a Map, `{}` or `{key: ...}` with a simple key?
    fn map_ahead(&self) -> bool {
        let mut k = 1;
        while self.peek_at(k) == &Tok::Newline {
            k += 1;
        }
        self.peek_at(k) == &Tok::RBrace || self.peek_at(k + 1) == &Tok::Colon
    }

    /// An expression where a `{` opens a block: a condition, a `for` range
    /// or list, a `match` value.
    fn cond_expr(&mut self) -> R<Expr> {
        let saved = self.no_map;
        self.no_map = true;
        let e = self.expr();
        self.no_map = saved;
        e
    }

    /// Runs `f` where a `{` is a Map again (inside `( )`, `[ ]` or `{ }`).
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = (self.no_map, self.in_arm);
        (self.no_map, self.in_arm) = (false, false);
        let r = self.inside(f);
        (self.no_map, self.in_arm) = saved;
        r
    }

    fn module(&mut self) -> R<Module> {
        let mut mark_fns = Vec::new();
        let mut implements = Vec::new();
        let mut funcs = Vec::new();
        let mut types = Vec::new();
        let mut imports = Vec::new();
        let mut consts = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                Tok::Eof => break,
                Tok::Fn => funcs.push(self.func()?),
                Tok::Let => consts.push(self.const_decl()?),
                Tok::Var => {
                    return Err(Diag::new("a `var` outside functions would be one value shared by the whole program", self.span())
                        .help("BinX runs many processes at once, and a value they all change is a data race. For a fixed value, write `let NAME = value`; for a value that changes, give it one owner: a process, or `process.put` for values that follow the work"));
                }
                Tok::At => {
                    let attrs = self.attrs()?;
                    let private = self.private_word()?;
                    if !self.at(&Tok::Fn) {
                        return Err(Diag::new(
                            format!("a setting like `@{}` goes right before a function, but this is {}", attrs[0].name, self.peek().describe()),
                            self.span(),
                        )
                        .help("write it on the line above `fn`, like `@inline` then `fn add(a: Int, b: Int) -> Int {`"));
                    }
                    let mut f = self.func()?;
                    f.attrs = attrs;
                    f.private = private;
                    endless_shape(&f)?;
                    funcs.push(f);
                }
                Tok::Ident(w) if w == "private" => {
                    self.private_word()?;
                    if self.at(&Tok::Fn) {
                        let mut f = self.func()?;
                        f.private = true;
                        funcs.push(f);
                    } else {
                        let (mut t, methods) = match self.peek() {
                            Tok::Type => self.type_decl()?,
                            Tok::Enum => self.enum_decl()?,
                            _ => self.interface_decl()?,
                        };
                        t.private = true;
                        types.push(t);
                        funcs.extend(methods);
                    }
                }
                Tok::Type => {
                    let (t, methods) = self.type_decl()?;
                    types.push(t);
                    funcs.extend(methods);
                }
                // Words only here: a variable can be called `interface`.
                Tok::Ident(w) if w == "interface" && matches!(self.peek_at(1), Tok::Ident(_)) => {
                    let (t, methods) = self.interface_decl()?;
                    types.push(t);
                    funcs.extend(methods);
                }
                Tok::Ident(w) if w == "export" => {
                    self.advance();
                    let mut import = self.import()?;
                    if let Some((_, span)) = import.alias {
                        return Err(Diag::new("an `export` gives no new name", span).help(format!(
                            "others see each name as its file writes it: `export {}.{{name, other}}`",
                            import.path()
                        )));
                    }
                    import.exported = true;
                    imports.push(import);
                    self.end_of_statement()?;
                }
                Tok::Ident(w) if w == "extend" => {
                    if matches!(
                        self.toks.get(self.pos + 1).map(|t| &t.tok),
                        Some(Tok::Attr(..))
                    ) {
                        mark_fns.push(self.extend_mark()?);
                    } else {
                        funcs.extend(self.extend_decl(&mut implements)?);
                    }
                }
                Tok::Attr(..) => {
                    let span = self.span();
                    let on = self.attributes("a type")?;
                    let private = self.private_word()?;
                    if !self.at(&Tok::Type) {
                        let name = &on.first;
                        if name == "test" {
                            return Err(Diag::new("BinX has no attribute `#[test]`", span)
                                .help("a test is a function whose name starts with `test_`, in a file that ends in `_test.bx`: `fn test_total() {`"));
                        }
                        let d = Diag::new(
                            format!(
                                "`#[{name}]` goes on a type or a field, but this is {}",
                                self.peek().describe()
                            ),
                            span,
                        );
                        return Err(d.help(if name == "Sensitive" {
                            "put it on the line above `type`, to hide every field, or above one field inside the type"
                        } else {
                            "put it on the line above `type`, or above one field inside a type"
                        }));
                    }
                    let (mut t, methods) = self.type_decl()?;
                    t.sensitive = on.sensitive;
                    t.is_mark = on.mark;
                    t.marks = on.marks;
                    t.private = private;
                    types.push(t);
                    funcs.extend(methods);
                }
                Tok::Enum => {
                    let (t, methods) = self.enum_decl()?;
                    types.push(t);
                    funcs.extend(methods);
                }
                Tok::Import => {
                    self.advance();
                    imports.push(self.import()?);
                    self.end_of_statement()?;
                }
                Tok::Extern => {
                    self.advance();
                    funcs.push(self.func_sig(true)?);
                    self.end_of_statement()?;
                }
                other => {
                    let word = match other {
                        Tok::Ident(w) => w.as_str(),
                        _ => "",
                    };
                    let next = match &self.toks.get(self.pos + 1).map(|t| &t.tok) {
                        Some(Tok::Ident(n)) => n.clone(),
                        _ => "name".into(),
                    };
                    let (msg, help) = match word {
                        "function" | "func" | "def" | "fun" => (
                            format!("BinX has no `{word}`"),
                            format!("functions start with `fn`: `fn {next}(...) {{`"),
                        ),
                        "trait" | "protocol" => (
                            format!("BinX has no `{word}`"),
                            format!("say which functions a type must have with `interface`: `interface {next} {{ fn name(self) -> String }}`, then `type Order implements {next} {{ ... }}`"),
                        ),
                        "class" | "struct" => (
                            format!("BinX has no `{word}`"),
                            format!("declare the data and its methods with `type`: `type {next} {{ name: String }}`, with methods inside: `fn describe(self) -> String {{ ... }}`, called as `x.describe()`"),
                        ),
                        "const" | "define" => (
                            format!("BinX has no `{word}`"),
                            "a fixed value is written with `let`, here too: `let MAX = 5`".into(),
                        ),
                        "from" | "use" | "require" | "include" | "using" => (
                            format!("BinX has no `{word}`"),
                            "modules come in with `import`: `import stats`, then `stats.average(xs)`; `import stats.{average}` to write `average(xs)`; `import stats as s` to call it `s`".into(),
                        ),
                        _ if *other == Tok::RBrace => (
                            "this `}` closes nothing".into(),
                            "every `{` above is closed already: take this one out, or one further up that closes too early".into(),
                        ),
                        _ => (
                            format!(
                                "expected `fn`, `type`, `enum`, `let` or `import` at the top level, found {}",
                                other.describe()
                            ),
                            "code runs inside functions: put it in `fn main() {` ... `}`".into(),
                        ),
                    };
                    return Err(Diag::new(msg, self.span()).help(help));
                }
            }
        }
        Ok(Module {
            mark_fns,
            implements,
            imports,
            types,
            funcs,
            consts,
            twins: std::mem::take(&mut self.twins),
            low_braces: std::mem::take(&mut self.low_braces),
            split_calcs: std::mem::take(&mut self.split_calcs),
            spans: std::mem::take(&mut self.spans),
        })
    }

    fn type_expr(&mut self) -> R<TypeExpr> {
        self.inside(Self::type_inside)
    }

    fn type_inside(&mut self) -> R<TypeExpr> {
        if self.at(&Tok::Bang) {
            // `-> !`: returns nothing, but can fail.
            let span = self.advance().span;
            return Ok(TypeExpr::Res(None, span));
        }
        if self.at(&Tok::Fn) {
            // A function type: `fn(Int, String) -> Bool`.
            let start = self.advance().span;
            self.expect(Tok::LParen, "after `fn` in a function type")?;
            let mut params = Vec::new();
            while !self.at(&Tok::RParen) {
                params.push(self.type_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::RParen, "to close the parameter types")?;
            let ret = if self.eat(&Tok::Arrow) {
                Some(Box::new(self.type_expr()?))
            } else {
                None
            };
            let span = start.to(self.prev_span());
            if self.at(&Tok::Question) || self.at(&Tok::Ternary) {
                return Err(Diag::new("an optional function type goes in parentheses", self.span()).help("write `(fn(Int) -> Int)?`: without them, the `?` would belong to what the function gives back"));
            }
            return Ok(TypeExpr::Fn(params, ret, span));
        }
        if self.at(&Tok::LParen) {
            return self.type_in_parentheses();
        }
        let (mut name, mut span) = self.ident("for the type")?;
        if self.at(&Tok::Dot) {
            // A type from another module: `net.Conn`.
            self.advance();
            let (inner, s) = self.ident("for the type after `.`")?;
            name = format!("{name}.{inner}");
            span = span.to(s);
        }
        let mut t = if self.at(&Tok::LBracket) && name == "Map" {
            self.advance();
            let key = self.type_expr()?;
            self.expect(Tok::Comma, "between the key and value types of `Map[K, V]`")?;
            let value = self.type_expr()?;
            self.expect(Tok::RBracket, "to close the type arguments")?;
            TypeExpr::Map(Box::new(key), Box::new(value), span.to(self.prev_span()))
        } else if self.at(&Tok::LBracket) {
            self.advance();
            let inner = self.type_expr()?;
            let mut given = vec![inner.clone()];
            let one = matches!(name.as_str(), "List" | "Channel" | "Received");
            while !one && self.eat(&Tok::Comma) {
                given.push(self.type_expr()?);
            }
            self.expect(Tok::RBracket, "to close the type argument")?;
            let span = span.to(self.prev_span());
            match name.as_str() {
                "List" => TypeExpr::List(Box::new(inner), span),
                "Channel" => TypeExpr::Chan(Box::new(inner), span),
                "Received" => TypeExpr::Received(Box::new(inner), span),
                _ => TypeExpr::App(name, given, span),
            }
        } else {
            TypeExpr::Named(name, span)
        };
        t = self.type_ending(t)?;
        Ok(t)
    }

    /// `(fn(Int) -> Int)?`: a function that may be missing, or one that may
    /// fail to be there (`!`). Only these need parentheses.
    fn type_in_parentheses(&mut self) -> R<TypeExpr> {
        let open = self.advance().span;
        let t = self.type_expr()?;
        self.expect(Tok::RParen, "to close the type's parentheses")?;
        let span = open.to(self.prev_span());
        let ends = [Tok::Question, Tok::Ternary, Tok::Bang, Tok::Coalesce];
        if !matches!(t, TypeExpr::Fn(..)) || !ends.iter().any(|e| self.at(e)) {
            return Err(Diag::new("this type doesn't need parentheses", span).help(format!(
                "write `{}`: parentheses are for a function that may be missing, `(fn(Int) -> Int)?`",
                t.written()
            )));
        }
        self.type_ending(t)
    }

    /// The `?` and the `!` after a type.
    fn type_ending(&mut self, mut t: TypeExpr) -> R<TypeExpr> {
        // In a type, a `?` with a space before it (`Int ?`) is still the
        // optional mark: a type never holds a short `if`.
        let question = |p: &Self| p.at(&Tok::Question) || p.at(&Tok::Ternary);
        // `Int??` reads as the `??` operator: say what it means as a type.
        if self.at(&Tok::Coalesce) {
            return Err(Diag::new("a type can only be optional once", self.span())
                .help("`Int?` can already be none: write the `?` once"));
        }
        if question(self) {
            let q = self.advance().span;
            let span = t.span().to(q);
            t = TypeExpr::Opt(Box::new(t), span);
            if question(self) {
                return Err(Diag::new("a type can only be optional once", self.span())
                    .help("`Int?` can already be none: write the `?` once"));
            }
        }
        if self.at(&Tok::Bang) {
            let b = self.advance().span;
            let span = t.span().to(b);
            t = TypeExpr::Res(Some(Box::new(t)), span);
            if question(self) || self.at(&Tok::Bang) {
                return Err(Diag::new("`!` must come last in a type", self.span())
                    .help("`User?!` is a user, none, or an error; `User!?` isn't a type: write the `?` before the `!`"));
            }
        }
        Ok(t)
    }

    fn type_decl(&mut self) -> R<(TypeDecl, Vec<Func>)> {
        self.expect(Tok::Type, "")?;
        let (name, name_span) = self.ident("for the type")?;
        let generics = self.type_params(&name)?;
        let implements = self.implements()?;
        let open = self.open_block(&format!("the fields of `{name}`"))?;
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                let d = Diag::new("unexpected end of file", self.span());
                return Err(unclosed(d, open, &format!("the fields of `{name}`")));
            }
            if self.starts_method() {
                methods.push(self.method(&TypeExpr::Named(name.clone(), name_span), false)?);
                continue;
            }
            if let Some(first) = methods.first() {
                let first: &Func = first;
                return Err(Diag::new("a field comes after a method", self.span())
                    .help(format!("in a type, the fields come first, then the methods: move this field above `fn {}`", first.method.as_ref().map(|m| m.name.as_str()).unwrap_or(""))));
            }
            let on = self.attributes("a field")?;
            if !on.first.is_empty() && self.starts_method() {
                let name = &on.first;
                return Err(Diag::new(format!("`#[{name}]` goes on a field or a type, not a method"), self.span())
                    .help(if name == "Sensitive" {
                        "put it on the line above the field to hide: `#[Sensitive]` then `password: String`"
                    } else {
                        "put it on the line above a field, or above the type"
                    }));
            }
            if on.mark {
                return Err(Diag::new("`#[Mark]` goes on a type, not a field", self.span())
                    .help("it says that the type is a mark: `#[Mark]`, then `type Model { table: String = \"\" }`"));
            }
            // (A field can be called `private`: a `:` follows it then.)
            let private = matches!(self.peek(), Tok::Ident(w) if w == "private")
                && !matches!(
                    self.toks.get(self.pos + 1).map(|t| &t.tok),
                    Some(Tok::Colon)
                );
            if private {
                self.advance();
            }
            let (fname, fspan) = self.member(
                Tok::Colon,
                "for the field, or `fn` for a method (or `}` to finish the type)",
            )?;
            self.type_colon("field", &fname)?;
            let ty = self.type_expr()?;
            // `= value`: the field's default (src/defaults.rs).
            let default = if self.eat(&Tok::Assign) {
                Some(self.expr()?)
            } else {
                None
            };
            fields.push(FieldDecl {
                name: fname,
                span: fspan,
                ty,
                sensitive: on.sensitive,
                private,
                default,
                marks: on.marks,
            });
            // Fields go one per line; a comma between them works too
            // (`type User { id: Int, name: String }`), as most languages write it.
            if !self.eat(&Tok::Comma) {
                self.end_of_statement()?;
            }
        }
        self.end_of_statement()?;
        Ok((
            TypeDecl {
                module: self.module.clone(),
                name,
                name_span,
                fields,
                cases: None,
                sensitive: false,
                private: false,
                is_mark: false,
                marks: Vec::new(),
                generics,
                of: None,
                implements,
                interface: None,
            },
            methods,
        ))
    }

    /// The attributes before a declaration, each on its own line. Marks
    /// (`#[Model]`) are looked up later, when every file is read (marks.rs).
    fn attributes(&mut self, what: &'static str) -> R<Attributes> {
        let mut on = Attributes::default();
        loop {
            self.skip_newlines();
            let Tok::Attr(name, values) = self.peek().clone() else {
                return Ok(on);
            };
            let span = self.span();
            if on.first.is_empty() {
                on.first = name.clone();
            }
            let twice = match name.as_str() {
                "Sensitive" => std::mem::replace(&mut on.sensitive, true),
                "Mark" => std::mem::replace(&mut on.mark, true),
                _ => on.marks.iter().any(|m| m.name == name),
            };
            if twice {
                return Err(Diag::new(format!("`#[{name}]` is written twice"), span)
                    .help("once is enough: remove one"));
            }
            self.advance();
            if matches!(name.as_str(), "Sensitive" | "Mark") {
                if !values.is_empty() {
                    return Err(Diag::new(format!("`#[{name}]` takes no values"), span)
                        .help(format!("write it `#[{name}]`")));
                }
            } else {
                let args = if values.is_empty() {
                    Vec::new()
                } else {
                    self.within(values, |p| {
                        p.expect(Tok::LParen, "")?;
                        p.call_args()
                    })?
                };
                on.marks.push(Mark {
                    name: name.clone(),
                    written: name.clone(),
                    span,
                    args,
                });
            }
            if !self.at(&Tok::Newline) {
                let next = if what == "a type" {
                    "type User {"
                } else {
                    "password: String"
                };
                return Err(
                    Diag::new("an attribute goes on its own line", self.span()).help(format!(
                        "put what it marks on the next line: `#[{name}]`, then `{next}`"
                    )),
                );
            }
        }
    }

    /// `extend #[Model] { fn find(id: Int) -> Self! { ... } }`: functions for
    /// every type with that mark (marks.rs).
    fn extend_mark(&mut self) -> R<MarkFns> {
        self.advance();
        let span = self.span();
        let Tok::Attr(mark, values) = self.advance().tok else {
            unreachable!("the caller saw the mark");
        };
        if !values.is_empty() {
            return Err(Diag::new(
                format!("`extend #[{mark}]` is for every type with the mark, whatever its values"),
                span,
            )
            .help(format!(
                "write `extend #[{mark}] {{`, and read the values inside: `Self.table`"
            )));
        }
        let shown = format!("the functions `#[{mark}]` adds");
        let open = self.open_block(&shown)?;
        let me = TypeExpr::Named("Self".into(), span);
        let mut funcs = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                let d = Diag::new("unexpected end of file", self.span());
                return Err(unclosed(d, open, &shown));
            }
            if !self.starts_method() {
                return Err(Diag::new(
                    format!("`extend` adds functions, but this is {}", self.peek().describe()),
                    self.span(),
                )
                .help("write `fn name(self) { ... }` for a method, or `fn name() { ... }` for a function of the type"));
            }
            funcs.push(self.method(&me, true)?);
        }
        self.end_of_statement()?;
        if funcs.is_empty() {
            return Err(Diag::new(format!("this adds nothing to `#[{mark}]`"), span)
                .help("write the functions between the braces: `fn name(self) { ... }`"));
        }
        Ok(MarkFns {
            module: self.module.clone(),
            mark,
            span,
            funcs,
        })
    }

    /// `extend http.Request { fn expects_json(self) -> Bool { ... } }`:
    /// methods added to a type from outside it.
    fn extend_decl(&mut self, all: &mut Vec<Implements>) -> R<Vec<Func>> {
        self.advance();
        let ty = self.type_expr()?;
        if matches!(ty, TypeExpr::Opt(..) | TypeExpr::Res(..) | TypeExpr::Fn(..)) {
            return Err(Diag::new(
                format!(
                    "`extend` adds methods to a type, and `{}` can't have any",
                    ty.written()
                ),
                ty.span(),
            )
            .help("name the type itself, like `extend http.Request {` or `extend String {`"));
        }
        let owner = ty.written();
        let implements = self.implements()?;
        let any = !implements.is_empty();
        for interface in implements {
            all.push(Implements {
                module: self.module.clone(),
                ty: ty.clone(),
                interface,
            });
        }
        let open = self.open_block(&format!("the methods added to `{owner}`"))?;
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                let d = Diag::new("unexpected end of file", self.span());
                return Err(unclosed(
                    d,
                    open,
                    &format!("the methods added to `{owner}`"),
                ));
            }
            if !self.starts_method() {
                return Err(Diag::new(
                    format!("`extend` adds methods, but this is {}", self.peek().describe()),
                    self.span(),
                )
                .help(format!("a type's fields and cases can't be added to from outside: write methods, `fn name(self) {{ ... }}`. To keep more with a value, declare a type of your own with a `{owner}` in it")));
            }
            methods.push(self.method(&ty, true)?);
        }
        self.end_of_statement()?;
        if methods.is_empty() && !any {
            return Err(
                Diag::new(format!("this adds nothing to `{owner}`"), ty.span())
                    .help("write the methods between the braces: `fn name(self) { ... }`"),
            );
        }
        Ok(methods)
    }

    /// `private` before a top-level `fn`, `type` or `enum`: eaten, and true.
    fn private_word(&mut self) -> R<bool> {
        if !matches!(self.peek(), Tok::Ident(w) if w == "private") {
            return Ok(false);
        }
        let span = self.span();
        self.advance();
        let interface = matches!(self.peek(), Tok::Ident(w) if w == "interface");
        if !interface && !matches!(self.peek(), Tok::Fn | Tok::Type | Tok::Enum) {
            return Err(Diag::new(
                format!("`private` goes before `fn`, `type`, `enum` or `interface`, but this is {}", self.peek().describe()),
                span,
            )
            .help("what is private is used only by its own file: `private fn parse_row(line: String) -> Row {`. The constants a file declares are always usable by the files that import it"));
        }
        Ok(true)
    }

    /// At `fn`, `private fn`, `var fn` or `@setting` inside a type.
    fn starts_method(&self) -> bool {
        let next = self.toks.get(self.pos + 1).map(|t| &t.tok);
        match self.peek() {
            Tok::At => true,
            Tok::Fn => !matches!(next, Some(Tok::Colon)), // a field named `fn`
            Tok::Var => matches!(next, Some(Tok::Fn)),
            Tok::Ident(w) => w == "private" && matches!(next, Some(Tok::Fn | Tok::Var)),
            _ => false,
        }
    }

    /// A method inside `type Owner { ... }`: `fn name(self, ...)`, with
    /// `private` and/or `var` before `fn`, and settings above. With
    /// `extends`, one of an `extend Owner { ... }`.
    fn method(&mut self, of: &TypeExpr, extends: bool) -> R<Func> {
        let owner = &of.written();
        // The type, written again at `span`.
        let of = |span: Span| match of {
            TypeExpr::Named(n, _) => TypeExpr::Named(n.clone(), span),
            _ => of.clone(),
        };
        let attrs = if self.at(&Tok::At) {
            self.attrs()?
        } else {
            Vec::new()
        };
        let mut private = false;
        if matches!(self.peek(), Tok::Ident(w) if w == "private") {
            self.advance();
            private = true;
        }
        let var = self.eat(&Tok::Var);
        if !self.at(&Tok::Fn) {
            return Err(Diag::new(format!("expected `fn` for a method, found {}", self.peek().describe()), self.span())
                .help("a method is written `fn name(self) {`, `private fn name(self) {` or `var fn name(self) {`"));
        }
        self.expect(Tok::Fn, "")?;
        let (mname, name_span) = self.member(Tok::LParen, "for the method")?;
        let generics = self.type_params(&mname)?;
        self.expect(Tok::LParen, "after the method name")?;
        // `self` first: the value the method is called on. Without it, a
        // function of the type itself: `Order.find(1)`.
        let self_span = self.span();
        let on_type = !matches!(self.peek(), Tok::Ident(w) if w == "self");
        if !on_type {
            self.advance();
        } else if var {
            return Err(Diag::new(
                format!("the method `{mname}` must take `self` first"),
                self_span,
            )
            .help(format!(
                "write `var fn {mname}(self, ...)`: `self` is the `{owner}` it changes"
            )));
        } else if !matches!(of(self_span), TypeExpr::Named(..)) {
            return Err(Diag::new(format!("the method `{mname}` must take `self` first"), self_span).help(format!(
                "write `fn {mname}(self, ...)`: only a type with a name of its own can have functions without `self`"
            )));
        }
        if self.at(&Tok::Colon) {
            return Err(
                Diag::new("`self` has no type to write", self.span()).help(format!(
                    "it's always the `{owner}` the method is called on: write just `self`"
                )),
            );
        }
        let mut params = Vec::new();
        if !on_type {
            params.push(Param {
                name: "self".into(),
                span: self_span,
                ty: of(self_span),
            });
        }
        while if params.is_empty() {
            !self.at(&Tok::RParen)
        } else {
            self.eat(&Tok::Comma)
        } {
            if self.at(&Tok::RParen) {
                break;
            }
            let (pname, pspan) = self.ident("for the parameter")?;
            if pname == "self" {
                return Err(Diag::new("`self` is written once, first", pspan)
                    .help(format!("write `fn {mname}(self, ...)`")));
            }
            self.type_colon("parameter", &pname)?;
            let ty = self.type_expr()?;
            params.push(Param {
                name: pname,
                span: pspan,
                ty,
            });
        }
        self.expect(Tok::RParen, "to close the parameter list")?;
        let ret = if self.eat(&Tok::Arrow) {
            Some(self.type_expr()?)
        } else {
            None
        };
        // In an interface, no body: what a type must have.
        let needed = self.needed.is_some() && !self.at(&Tok::LBrace);
        let mut body = if needed {
            self.needed = Some(true);
            let why = format!("nothing implements `{owner}`");
            let value = self.node(ExprKind::Str(why), name_span);
            let kind = ExprKind::Call {
                name: "panic".into(),
                name_span,
                args: vec![Arg { name: None, value }],
            };
            // Zero-width: not in the source.
            let span = Span::new(name_span.start, name_span.start);
            vec![Stmt {
                kind: StmtKind::Expr(self.node(kind, name_span)),
                span,
            }]
        } else {
            self.braced_block(&format!("method `{owner}.{mname}`"))?
        };
        self.end_of_statement()?;
        // A `var fn` gives its changed `self` back: the checker turns each
        // call `x.m(...)` into `x = x.m(...)`. Its `return`s (not those of
        // closures inside it) give `self` too, and so does its end.
        // (One with an answer of its own: `Method::answers`.)
        let answers = var && ret.is_some();
        let ret = if var && !answers {
            let span = name_span;
            let me = |p: &mut Self| p.node(ExprKind::Var("self".into()), span);
            let mut ids = Vec::new();
            each_block_mut(&mut body, false, &mut |b| {
                for s in b.iter_mut() {
                    if matches!(s.kind, StmtKind::Return(None)) {
                        ids.push(s.span);
                    }
                }
            });
            let mut fill: Vec<Expr> = ids.iter().map(|_| me(self)).collect();
            each_block_mut(&mut body, false, &mut |b| {
                for s in b.iter_mut() {
                    if matches!(s.kind, StmtKind::Return(None)) {
                        s.kind = StmtKind::Return(fill.pop());
                    }
                }
            });
            // Zero-width: written by the compiler, not in the source. Its
            // end is no code of yours: never reported as code that never
            // runs (every way out may be a `return`), never counted by
            // coverage.
            let tail = me(self);
            body.push(Stmt {
                kind: StmtKind::Expr(tail),
                span: Span::new(span.start, span.start),
            });
            Some(of(span))
        } else {
            ret
        };
        let f = Func {
            module: self.module.clone(),
            is_extern: false,
            // `http.Request` is `http$Request` here: a `.` ends a module's name.
            name: format!(
                "{}${mname}",
                owner.replace(|c: char| !c.is_alphanumeric() && c != '_', "$")
            ),
            name_span,
            params,
            ret,
            body,
            attrs,
            method: Some(Method {
                owner: owner.to_string(),
                name: mname,
                private,
                var,
                answers,
                extends,
                on_type,
                mark: None,
            }),
            private: false,
            generics,
        };
        endless_shape(&f)?;
        Ok(f)
    }

    /// `let NAME = value` outside functions.
    fn const_decl(&mut self) -> R<ConstDecl> {
        self.expect(Tok::Let, "")?;
        let (name, span) = self.new_name("for the constant")?;
        let ty = if self.eat(&Tok::Colon) {
            Some(self.type_expr()?)
        } else {
            None
        };
        self.expect(Tok::Assign, "(a constant needs its value: `let MAX = 5`)")?;
        let value = self.expr()?;
        self.end_of_statement()?;
        Ok(ConstDecl {
            module: self.module.clone(),
            name,
            span,
            ty,
            value,
        })
    }

    /// `implements Cache, Counter` after a type's name.
    fn implements(&mut self) -> R<Vec<TypeExpr>> {
        let mut all = Vec::new();
        if matches!(self.peek(), Tok::Ident(w) if w == "implements") {
            self.advance();
            all.push(self.type_expr()?);
            while self.eat(&Tok::Comma) {
                all.push(self.type_expr()?);
            }
        }
        Ok(all)
    }

    /// `interface Cache { fn get(self, key: String) -> String? }`: what a type
    /// must have. A function with a body is for every type that implements it.
    fn interface_decl(&mut self) -> R<(TypeDecl, Vec<Func>)> {
        self.advance();
        let (name, name_span) = self.ident("for the interface")?;
        let generics = self.type_params(&name)?;
        if matches!(self.peek(), Tok::Ident(w) if w == "implements") {
            return Err(Diag::new(
                format!("`{name}` is an interface, and types implement those"),
                self.span(),
            )
            .help(format!(
                "a type can say several: `type Order implements {name}, Shown {{ ... }}`"
            )));
        }
        let what = format!("the functions of `{name}`");
        let open = self.open_block(&what)?;
        let mut needs = Vec::new();
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                let d = Diag::new("unexpected end of file", self.span());
                return Err(unclosed(d, open, &what));
            }
            if !self.starts_method() {
                return Err(Diag::new(
                    format!(
                        "an interface holds functions, but this is {}",
                        self.peek().describe()
                    ),
                    self.span(),
                )
                .help("say what a type must be able to do: `fn price(self) -> Int`. Fields stay in the types: a function gives their value"));
            }
            self.needed = Some(false);
            let f = self.method(&TypeExpr::Named(name.clone(), name_span), false);
            let needed = self.needed.take();
            let f = f?;
            let m = f.method.as_ref().expect("a method");
            let wrong = if m.on_type {
                Some((
                    "a function of an interface starts with `self`",
                    format!("write `fn {}(self, ...)`: it's called on a value", m.name),
                ))
            } else if m.private {
                Some((
                    "a function of an interface can't be private",
                    "an interface is what others may call: take `private` out".into(),
                ))
            } else if !f.generics.is_empty() {
                Some((
                    "a function of an interface can't have types of its own",
                    format!("give them to the interface: `interface {name}[T]`"),
                ))
            } else {
                None
            };
            if let Some((msg, help)) = wrong {
                return Err(Diag::new(msg, f.name_span).help(help));
            }
            if needed == Some(true) {
                needs.push(m.name.clone());
            }
            methods.push(f);
        }
        self.end_of_statement()?;
        if methods.is_empty() {
            return Err(
                Diag::new(format!("`{name}` asks for nothing"), name_span).help(
                    "write the functions a type must have, one per line: `fn price(self) -> Int`",
                ),
            );
        }
        Ok((
            TypeDecl {
                module: self.module.clone(),
                name,
                name_span,
                fields: Vec::new(),
                cases: Some(Vec::new()),
                sensitive: false,
                private: false,
                is_mark: false,
                marks: Vec::new(),
                generics,
                of: None,
                implements: Vec::new(),
                interface: Some(needs),
            },
            methods,
        ))
    }

    /// `enum Shape { Circle(radius: Float)  Square(side: Float)  Empty }`,
    /// one case per line.
    fn enum_decl(&mut self) -> R<(TypeDecl, Vec<Func>)> {
        self.expect(Tok::Enum, "")?;
        let (name, name_span) = self.ident("for the enum")?;
        let generics = self.type_params(&name)?;
        let implements = self.implements()?;
        let what = format!("the cases of `{name}`");
        let open = self.open_block(&what)?;
        let mut cases = Vec::new();
        let mut methods: Vec<Func> = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                let d = Diag::new("unexpected end of file", self.span());
                return Err(unclosed(d, open, &what));
            }
            if self.starts_method() {
                methods.push(self.method(&TypeExpr::Named(name.clone(), name_span), false)?);
                continue;
            }
            if let Some(first) = methods.first() {
                return Err(Diag::new("a case comes after a method", self.span())
                    .help(format!("in an enum, the cases come first, then the methods: move this case above `fn {}`", first.method.as_ref().map(|m| m.name.as_str()).unwrap_or(""))));
            }
            let (cname, cspan) =
                self.ident("for the case, or `fn` for a method (or `}` to finish the enum)")?;
            let mut fields = Vec::new();
            if self.eat(&Tok::LParen) {
                while !self.at(&Tok::RParen) {
                    let (fname, fspan) = self.member(Tok::Colon, "for the case's field")?;
                    self.expect(
                        Tok::Colon,
                        "after the field name (fields need a type, like `Circle(radius: Float)`)",
                    )?;
                    let ty = self.type_expr()?;
                    fields.push(FieldDecl {
                        name: fname,
                        span: fspan,
                        ty,
                        sensitive: false,
                        private: false,
                        default: None,
                        marks: Vec::new(),
                    });
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RParen, "to close the case's fields")?;
            }
            if cname == "some" && fields.is_empty() {
                return Err(Diag::new("`some` can't be the name of a case without fields", cspan)
                    .help("in a `match`, `some(...)` is the value of an optional: choose another word, like `a_few`"));
            }
            let text = self.case_text(&cname, !fields.is_empty())?;
            let case = CaseDecl {
                name: cname,
                span: cspan,
                fields,
                text: text.as_ref().map(|(t, _)| t.clone()),
            };
            // (Two cases of one name are the checker's to refuse.)
            let mine = case.text.as_ref().unwrap_or(&case.name);
            let same = cases.iter().find(|c: &&CaseDecl| {
                let its = c.text.as_ref().unwrap_or(&c.name);
                c.fields.is_empty() && case.fields.is_empty() && its == mine && c.name != case.name
            });
            if let Some(other) = same {
                let span = text.map_or(cspan, |(_, s)| s);
                return Err(Diag::new(
                    format!("`{}` and `{}` have the same text, \"{mine}\"", other.name, case.name),
                    span,
                )
                .help("each case needs its own, or a text could mean either of them; without `= \"...\"`, a case's text is its name"));
            }
            cases.push(case);
            // Cases go one per line; a comma between them works too
            // (`enum Color { Red, Green }`), as most languages write it.
            if !self.eat(&Tok::Comma) {
                self.end_of_statement()?;
            }
        }
        self.end_of_statement()?;
        if cases.is_empty() {
            return Err(Diag::new(format!("`{name}` has no cases"), name_span).help(
                "list its cases between the braces, one per line, like `Circle(radius: Float)`",
            ));
        }
        Ok((
            TypeDecl {
                module: self.module.clone(),
                name,
                name_span,
                fields: Vec::new(),
                cases: Some(cases),
                sensitive: false,
                private: false,
                is_mark: false,
                marks: Vec::new(),
                generics,
                of: None,
                implements,
                interface: None,
            },
            methods,
        ))
    }

    /// `= "paid"` after the case `name` of an enum, if it's there: its text.
    fn case_text(&mut self, name: &str, has_fields: bool) -> R<Option<(String, Span)>> {
        if !self.eat(&Tok::Assign) {
            return Ok(None);
        }
        let span = self.span();
        if has_fields {
            return Err(Diag::new(
                format!("`{name}` has fields, so it can't have a text"),
                span,
            )
            .help("a text says which case it is, and the values of the fields would be lost: take the `= ...` out"));
        }
        let given = self.peek().clone();
        let number = match &given {
            Tok::Int(n) => Some(n.to_string()),
            _ => None,
        };
        if let Tok::Str(text) = given {
            self.advance();
            // (Nothing more: `"a" + "b"` is a calculation.)
            if matches!(
                self.peek(),
                Tok::Newline | Tok::Comma | Tok::RBrace | Tok::Eof
            ) {
                return Ok(Some((text, span)));
            }
        }
        let help = match number {
            Some(n) => format!("write the number in quotes, `{name} = \"{n}\"`: a case is always a text outside the program"),
            None => format!("write the text itself in quotes, like `{name} = \"{}\"`: no `{{...}}`, no constant, no calculation", name.to_lowercase()),
        };
        Err(Diag::new(format!("the text of `{name}` must be a plain text"), span).help(help))
    }

    /// The settings before a function: `@name` or `@name(arg, arg)`, one
    /// per line. Each is checked here, so a typo is an error, not ignored.
    fn attrs(&mut self) -> R<Vec<Attr>> {
        let mut attrs: Vec<Attr> = Vec::new();
        while self.eat(&Tok::At) {
            let (name, span) = self.ident("after `@` (a setting, like `@inline`)")?;
            let mut args = Vec::new();
            let mut arg_spans = Vec::new();
            if self.eat(&Tok::LParen) {
                while !self.at(&Tok::RParen) {
                    // `@sql(text)` names a parameter: any name goes.
                    let (a, sp) = self.ident("in the setting's parentheses")?;
                    args.push(a);
                    arg_spans.push(sp);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RParen, "to close the setting's parentheses")?;
            }
            // (`@values(params, postgres)` and `@fills(blocks)` are checked by
            // check.rs.)
            let fills = name == "fills";
            let code =
                fills || name == "values" || crate::owntext::KINDS.iter().any(|(k, _)| *k == name);
            let allowed: &[&str] = match name.as_str() {
                "unchecked" => &["overflow", "bounds"],
                "trusted" => &["sql", "html", "code"],
                _ if code => {
                    if args.is_empty() && !fills {
                        return Err(Diag::new(
                            format!("`@{name}` needs the name of the parameter it's about"),
                            span,
                        )
                        .help(format!("write it in parentheses: `@{name}(text)`")));
                    }
                    &[]
                }
                "inline" | "noinline" | "cold" | "checked" | "ignorable" | "endless" => &[],
                _ => {
                    return Err(Diag::new(format!("there is no setting `@{name}`"), span).help(
                        "the settings are `@inline`, `@noinline`, `@cold`, `@ignorable` (a call may ignore the answer), `@endless` (its `while true` is the work a critical program does until it stops), `@checked` (every check on, whatever the profile), `@unchecked` (or `@unchecked(overflow)`, `@unchecked(bounds)`), `@sql(text)`, `@html(text)` and `@code(text)` (a parameter that takes only text the program wrote), `@trusted` (its answer counts as such text), and `@fills(blocks)` and `@values(params, postgres)` for a database driver",
                    ))
                }
            };
            for (a, sp) in args.iter().zip(&arg_spans).filter(|_| !code) {
                if !allowed.contains(&a.as_str()) {
                    let help = if allowed.is_empty() {
                        format!("`@{name}` takes nothing in parentheses: write just `@{name}`")
                    } else if name == "trusted" {
                        "`@trusted` alone is for any text; `@trusted(sql)`, `@trusted(html)` or `@trusted(code)` for one kind".to_string()
                    } else {
                        "`@unchecked` can turn off `overflow` (integer overflow checks) or `bounds` (index checks): `@unchecked(overflow)`".to_string()
                    };
                    return Err(Diag::new(format!("`@{name}` doesn't know `{a}`"), *sp).help(help));
                }
            }
            if attrs.iter().any(|x| x.name == name) {
                return Err(Diag::new(format!("`@{name}` is written twice"), span).help(
                    "write each setting once; `@unchecked(overflow, bounds)` turns off both checks",
                ));
            }
            let clash = |a: &str, b: &str| name == a && attrs.iter().any(|x| x.name == b);
            if clash("inline", "noinline") || clash("noinline", "inline") {
                return Err(
                    Diag::new("`@inline` and `@noinline` contradict each other", span)
                        .help("keep one of them"),
                );
            }
            if clash("checked", "unchecked") || clash("unchecked", "checked") {
                return Err(
                    Diag::new("`@checked` and `@unchecked` contradict each other", span)
                        .help("keep one of them: `@checked` keeps every check on in this function, whatever the profile"),
                );
            }
            attrs.push(Attr { name, args, span });
            self.end_of_statement()?;
            self.skip_newlines();
        }
        Ok(attrs)
    }

    fn func(&mut self) -> R<Func> {
        let mut f = self.func_sig(false)?;
        f.body = self.braced_block(&format!("function `{}`", f.name))?;
        self.end_of_statement()?;
        Ok(f)
    }

    /// `[T]`, `[K, V: Priced]` after the name of a type or a function: types
    /// that each use decides.
    fn type_params(&mut self, of: &str) -> R<Vec<TypeParam>> {
        let mut all: Vec<TypeParam> = Vec::new();
        if !self.eat(&Tok::LBracket) {
            return Ok(all);
        }
        while !self.at(&Tok::RBracket) {
            let (name, span) = self.ident("for a type that each use decides, like `T`")?;
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                return Err(Diag::new(
                    format!("`{name}` stands for a type, so it starts with a capital letter"),
                    span,
                )
                .help(format!("one letter is usual: `{of}[T]`")));
            }
            if all.iter().any(|p| p.name == name) {
                return Err(Diag::new(format!("`{name}` is listed twice"), span)
                    .help(format!("give each type its own letter: `{of}[K, V]`")));
            }
            let needs = if self.eat(&Tok::Colon) {
                Some(self.type_expr()?)
            } else {
                None
            };
            all.push(TypeParam { name, span, needs });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        let end = self.span();
        self.expect(Tok::RBracket, "to close the list of types")?;
        if all.is_empty() {
            return Err(Diag::new("this list of types is empty", end).help(format!(
                "name the type that each use decides, `{of}[T]`, or take the `[]` out"
            )));
        }
        Ok(all)
    }

    /// `fn name(params) -> Ret`, without a body.
    fn func_sig(&mut self, is_extern: bool) -> R<Func> {
        self.expect(Tok::Fn, "")?;
        let (name, name_span) = self.new_name("for the function")?;
        let generics = self.type_params(&name)?;
        self.expect(Tok::LParen, "after the function name")?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen) {
            let (pname, pspan) = self.new_name("for the parameter")?;
            self.type_colon("parameter", &pname)?;
            let ty = self.type_expr()?;
            params.push(Param {
                name: pname,
                span: pspan,
                ty,
            });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "to close the parameter list")?;
        let ret = if self.eat(&Tok::Arrow) {
            Some(self.type_expr()?)
        } else {
            None
        };
        Ok(Func {
            module: self.module.clone(),
            is_extern,
            name,
            name_span,
            params,
            ret,
            attrs: Vec::new(),
            body: Vec::new(),
            method: None,
            private: false,
            generics,
        })
    }

    /// Statements up to (not including) the `}` that closes the block.
    fn block(&mut self) -> R<Block> {
        self.inside(Self::block_inside)
    }

    fn block_inside(&mut self) -> R<Block> {
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                Tok::RBrace => break,
                Tok::Eof => {
                    return Err(Diag::new(
                        "unexpected end of file: a block is missing its closing `}`",
                        self.span(),
                    ))
                }
                Tok::Else => {
                    return Err(Diag::new("`else` without `if`", self.span())
                        .help("`else` follows the `}` of an `if`: `} else {`"))
                }
                // `fn(x: Int) => ...` starts a closure, a value.
                // (`fn helper() {` here: closure() says where it goes.)
                Tok::Fn
                    if matches!(
                        self.toks.get(self.pos + 1).map(|t| &t.tok),
                        Some(Tok::LParen | Tok::Ident(_))
                    ) =>
                {
                    let mark = self.hoisted.len();
                    let st = self.stmt()?;
                    stmts.extend(self.hoisted.drain(mark..));
                    stmts.push(st)
                }
                Tok::Fn | Tok::Type | Tok::Enum | Tok::Import | Tok::Extern => {
                    return Err(Diag::new(
                        "functions and types are declared at the top level",
                        self.span(),
                    )
                    .help("is a `}` missing above this line?"))
                }
                _ => {
                    let mark = self.hoisted.len();
                    let st = self.stmt()?;
                    stmts.extend(self.hoisted.drain(mark..));
                    stmts.push(st)
                }
            }
        }
        Ok(stmts)
    }

    /// An assignment's target, like `grid[row(a)][col(b)]`: every index that
    /// could do something (a call, arithmetic that may panic) is evaluated
    /// once, into a hidden `let` before the assignment, in order. So
    /// `xs[f()] += 1` calls `f` once, not once to read and once to write, and
    /// every assignment evaluates its target's indexes, then its value, the
    /// same in every back end (docs/spec-semantics.md, 4.1).
    fn hoist_indexes(&mut self, place: &mut Expr) {
        fn simple(e: &Expr) -> bool {
            match &e.kind {
                ExprKind::Var(_)
                | ExprKind::Int(_)
                | ExprKind::Float(_)
                | ExprKind::Bool(_)
                | ExprKind::Str(_) => true,
                ExprKind::Unary(UnOp::Neg, x) => matches!(x.kind, ExprKind::Int(_)),
                ExprKind::Field { base, .. } => simple(base),
                _ => false,
            }
        }
        match &mut place.kind {
            ExprKind::Field { base, .. } => self.hoist_indexes(base),
            ExprKind::Index { base, index } => {
                self.hoist_indexes(base);
                if simple(index) {
                    return;
                }
                let span = index.span;
                let name = format!("_$ix{}", self.next_id);
                let var = self.node(ExprKind::Var(name.clone()), span);
                let value = std::mem::replace(&mut **index, var);
                self.hoisted.push(Stmt {
                    kind: StmtKind::Let {
                        name,
                        name_span: span,
                        mutable: false,
                        ty: None,
                        value,
                    },
                    span,
                });
            }
            _ => {}
        }
    }

    fn stmt(&mut self) -> R<Stmt> {
        self.deeper(Self::stmt_inside)
    }

    /// `for i, x in xs { ... }`, from after the comma: each item with its
    /// number. It becomes a loop by number over a list that's looked at once:
    ///
    /// ```text
    /// let _$pairs7 = xs
    /// for i in 0.._$pairs7.len() {
    ///   let x = _$pairs7[i]
    ///   ...
    /// }
    /// ```
    ///
    /// so the engines see nothing new. `for key, value in map` begins the same
    /// way, and lists.rs writes it as two lists once the types are known.
    fn numbered(&mut self, first: String, first_span: Span, start: Span) -> R<Stmt> {
        let (second, second_span) = self.new_name("for the item, after its number")?;
        if self.at(&Tok::Comma) {
            return Err(Diag::new("a loop has one or two names", self.span())
                .help("`for x in list`, `for i, x in list` or `for key, value in map`"));
        }
        if first == second && first != "_" {
            return Err(Diag::new(
                format!("both names of this loop are `{first}`"),
                second_span,
            )
            .help("give the number and the item a name each: `for i, x in list`"));
        }
        self.expect(Tok::In, "after the loop variables")?;
        let over = self.cond_expr()?;
        if self.at(&Tok::DotDot) {
            return Err(
                Diag::new("a loop over a range has one name", second_span).help(format!(
                    "a range's items are the numbers themselves: `for {first} in 0..10 {{`"
                )),
            );
        }
        let span = over.span;
        let pairs = format!("{PAIRS}{}", self.next_id);
        // `for _, x in xs`: the number still needs a name in here.
        let first = match first.as_str() {
            "_" => format!("_$at{}", self.next_id),
            _ => first,
        };
        self.hoisted.push(Stmt {
            kind: StmtKind::Let {
                name: pairs.clone(),
                name_span: span,
                mutable: false,
                ty: None,
                value: over,
            },
            span,
        });
        let recv = Box::new(self.node(ExprKind::Var(pairs.clone()), span));
        let len = ExprKind::Method {
            recv,
            name: "len".into(),
            name_span: span,
            args: Vec::new(),
        };
        let iter = ForIter::Range(self.node(ExprKind::Int(0), span), self.node(len, span));
        let mut body = self.braced_block("`for`")?;
        if second != "_" {
            body = self.under(&second, body);
            let base = Box::new(self.node(ExprKind::Var(pairs), span));
            let index = Box::new(self.node(ExprKind::Var(first.clone()), first_span));
            let value = self.node(ExprKind::Index { base, index }, second_span);
            let kind = StmtKind::Let {
                name: second,
                name_span: second_span,
                mutable: false,
                ty: None,
                value,
            };
            let span = second_span;
            body.insert(0, Stmt { kind, span });
        }
        let kind = StmtKind::For {
            var: first,
            var_span: first_span,
            iter,
            body,
        };
        let span = start.to(self.prev_span());
        Ok(Stmt { kind, span })
    }

    fn stmt_inside(&mut self) -> R<Stmt> {
        let start = self.span();
        let kind = match self.peek().clone() {
            Tok::Let | Tok::Var => {
                let mutable = self.advance().tok == Tok::Var;
                let (mut name, name_span) = self.new_name("for the variable")?;
                // `let _ = x` only ignores a value: each one gets a hidden
                // name of its own, so a block can have several.
                if name == "_" {
                    name = format!("_${}", name_span.start);
                }
                let ty = if self.eat(&Tok::Colon) {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                self.expect(Tok::Assign, "(variables need a starting value)")?;
                let value = self.expr()?;
                StmtKind::Let {
                    name,
                    name_span,
                    mutable,
                    ty,
                    value,
                }
            }
            Tok::While => {
                self.advance();
                let cond = self.cond_expr()?;
                let body = self.braced_block("`while`")?;
                StmtKind::While { cond, body }
            }
            Tok::For => {
                self.advance();
                let (var, var_span) = self.new_name("for the loop variable")?;
                if self.eat(&Tok::Comma) {
                    return self.numbered(var, var_span, start);
                }
                self.expect(Tok::In, "after the loop variable")?;
                let first = self.cond_expr()?;
                let iter = if self.eat(&Tok::DotDot) {
                    ForIter::Range(first, self.cond_expr()?)
                } else {
                    ForIter::List(first)
                };
                let body = self.braced_block("`for`")?;
                StmtKind::For {
                    var,
                    var_span,
                    iter,
                    body,
                }
            }
            Tok::Break => {
                self.advance();
                StmtKind::Break
            }
            Tok::Spawn => {
                self.advance();
                let call = self.expr()?;
                if !matches!(call.kind, ExprKind::Call { .. } | ExprKind::Method { .. }) {
                    return Err(Diag::new("`spawn` needs a function call", call.span)
                        .help("e.g. `spawn worker(jobs)`"));
                }
                StmtKind::Spawn(call)
            }
            Tok::Continue => {
                self.advance();
                StmtKind::Continue
            }
            Tok::Return => {
                self.advance();
                let value = match self.peek() {
                    Tok::Newline | Tok::RBrace | Tok::Eof => None,
                    Tok::Comma if self.in_arm => None,
                    _ => Some(self.expr()?),
                };
                StmtKind::Return(value)
            }
            _ => {
                let e = self.expr()?;
                let op = match self.peek() {
                    Tok::Assign => Some(None),
                    Tok::PlusAssign => Some(Some(BinOp::Add)),
                    Tok::MinusAssign => Some(Some(BinOp::Sub)),
                    Tok::StarAssign => Some(Some(BinOp::Mul)),
                    Tok::SlashAssign => Some(Some(BinOp::Div)),
                    Tok::PercentAssign => Some(Some(BinOp::Rem)),
                    Tok::AmpAssign => Some(Some(BinOp::BitAnd)),
                    Tok::PipeAssign => Some(Some(BinOp::BitOr)),
                    Tok::CaretAssign => Some(Some(BinOp::BitXor)),
                    Tok::ShlAssign => Some(Some(BinOp::Shl)),
                    Tok::ShrAssign => Some(Some(BinOp::Shr)),
                    Tok::PlusPlus | Tok::MinusMinus => {
                        // `i++` is `i += 1`, `i--` is `i -= 1`.
                        let op = self.advance();
                        let op_span = op.span;
                        let (bop, text) = if op.tok == Tok::PlusPlus {
                            (BinOp::Add, "++")
                        } else {
                            (BinOp::Sub, "--")
                        };
                        if as_place(&e).is_none() {
                            return Err(Diag::new(format!("cannot use `{text}` here"), e.span)
                                .help("`++` and `--` work on a variable, a field or a list item: `i++`, `xs[0]--`"));
                        }
                        let mut e = e;
                        self.hoist_indexes(&mut e);
                        let one = self.node(ExprKind::Int(1), op_span);
                        let span = e.span.to(op_span);
                        let value = self.node(
                            ExprKind::Binary(bop, Box::new(e.clone()), Box::new(one)),
                            span,
                        );
                        let kind = StmtKind::Assign { target: e, value };
                        let span = start.to(self.prev_span());
                        self.end_of_statement()?;
                        return Ok(Stmt { kind, span });
                    }
                    _ => None,
                };
                match op {
                    None => StmtKind::Expr(e),
                    Some(op) => {
                        self.advance();
                        if as_place(&e).is_none() {
                            return Err(Diag::new("cannot assign to this expression", e.span)
                                .help("you can assign to a variable, a field (`user.age = 3`) or a list item (`xs[0] = 3`)"));
                        }
                        let mut e = e;
                        self.hoist_indexes(&mut e);
                        let rhs = self.expr()?;
                        let value = match op {
                            None => rhs,
                            Some(bop) => {
                                let span = e.span.to(rhs.span);
                                self.node(
                                    ExprKind::Binary(bop, Box::new(e.clone()), Box::new(rhs)),
                                    span,
                                )
                            }
                        };
                        StmtKind::Assign { target: e, value }
                    }
                }
            }
        };
        let span = start.to(self.prev_span());
        self.end_of_statement()?;
        Ok(Stmt { kind, span })
    }

    pub fn expr(&mut self) -> R<Expr> {
        let (start, mark) = (self.span(), self.split_ops.len());
        let e = self.deeper(Self::expr_inside)?;
        if self.split_ops.len() > mark {
            let whole = start.to(self.prev_span());
            let ops = self.split_ops.drain(mark..).collect();
            self.split_calcs.push(SplitCalc { whole, ops });
        }
        Ok(e)
    }

    fn expr_inside(&mut self) -> R<Expr> {
        let cond = self.catch_expr()?;
        if !self.at(&Tok::Ternary) {
            return Ok(cond);
        }
        // The short `if`: `n > 0 ? "positive" : "not positive"`. It is the
        // same expression as `if n > 0 { "positive" } else { "not positive" }`.
        // Right-associative: `a ? x : b ? y : z` is `a ? x : (b ? y : z)`.
        self.advance();
        let then = self.expr()?;
        if !self.at(&Tok::Colon) {
            return Err(Diag::new(format!("expected `:` in the short `if`, found {}", self.peek().describe()), self.span())
                .help("a short `if` has both values: `condition ? value_if_true : value_if_false`. Add `:` and the value for when the condition is false"));
        }
        self.advance();
        let els = self.expr()?;
        let span = cond.span.to(els.span);
        let (then_span, els_span) = (then.span, els.span);
        Ok(self.node(
            ExprKind::If {
                cond: Box::new(cond),
                then: vec![Stmt {
                    kind: StmtKind::Expr(then),
                    span: then_span,
                }],
                els: Some(vec![Stmt {
                    kind: StmtKind::Expr(els),
                    span: els_span,
                }]),
            },
            span,
        ))
    }

    /// `value catch ...`, after something that can fail:
    ///
    /// - `catch e { ... }`: handle any failure, named `e`;
    /// - `catch NotFound { ... }` or `catch NotFound(e) { ... }`: handle
    ///   one kind (others pass up to the caller);
    /// - `catch { ... }`: handle any failure, unnamed;
    /// - `catch fallback`: the value to use instead.
    ///
    /// Several may follow one another, as in PHP: `catch Invalid { ... }
    /// catch e { ... }`. Each handles what the ones before it left, and
    /// never a failure of another's block.
    ///
    /// `catch` is only special here, after a value, so it can still name
    /// a variable or function anywhere else.
    fn catch_expr(&mut self) -> R<Expr> {
        let value = self.coalesce_expr()?;
        if !matches!(self.peek(), Tok::Ident(w) if w == "catch") {
            return Ok(value);
        }
        let mut found = vec![self.catch_clause()?];
        while matches!(self.peek(), Tok::Ident(w) if w == "catch")
            && self.toks[self.pos - 1].tok == Tok::RBrace
        {
            if found.last().is_some_and(|(kind, ..)| kind.is_none()) {
                return Err(Diag::new(
                    "the `catch` before this one handles every failure, so nothing reaches this one",
                    self.span(),
                )
                .help("put the ones that name a kind first: `find(id) catch NotFound { ... } catch e { ... }`"));
            }
            found.push(self.catch_clause()?);
        }
        let span = value.span.to(self.prev_span());
        let (kind, bind, body) = if found.len() == 1 {
            found.remove(0)
        } else {
            self.catch_each(found, span)
        };
        Ok(self.node(
            ExprKind::Catch {
                value: Box::new(value),
                kind,
                bind,
                body,
            },
            span,
        ))
    }

    /// Several `catch` in a row, as the body of a single one: a `match` on
    /// the failure's kind. What no kind takes goes to the last one, or up to
    /// the caller when that one names a kind too.
    fn catch_each(&mut self, found: Vec<CatchClause>, span: Span) -> CatchClause {
        let name = format!("{}{}", crate::ast::CAUGHT, self.next_id);
        let caught = |p: &mut Self, at: Span| p.node(ExprKind::Var(name.clone()), at);
        let mut arms = Vec::new();
        for (kind, bind, mut body) in found {
            if let Some((b, at)) = bind {
                let value = caught(self, at);
                body.insert(
                    0,
                    Stmt {
                        kind: StmtKind::Let {
                            name: b,
                            name_span: at,
                            mutable: false,
                            ty: None,
                            value,
                        },
                        span: at,
                    },
                );
            }
            let (pat, pat_span) = match kind {
                Some((k, at)) => (Pattern::Case(k, Vec::new()), at),
                None => (Pattern::Wildcard, span),
            };
            arms.push(Arm {
                pat,
                pat_span,
                as_next: false,
                body,
            });
        }
        if !matches!(arms.last(), Some(a) if matches!(a.pat, Pattern::Wildcard)) {
            let same = caught(self, span);
            arms.push(Arm {
                pat: Pattern::Wildcard,
                pat_span: span,
                as_next: false,
                body: vec![Stmt {
                    kind: StmtKind::Return(Some(same)),
                    span,
                }],
            });
        }
        let base = Box::new(caught(self, span));
        let kind = self.node(
            ExprKind::Field {
                base,
                name: "kind".into(),
                name_span: span,
            },
            span,
        );
        let choose = self.node(
            ExprKind::Match {
                scrut: Box::new(kind),
                arms,
            },
            span,
        );
        let body = vec![Stmt {
            kind: StmtKind::Expr(choose),
            span,
        }];
        (None, Some((name, span)), body)
    }

    /// One `catch ...`, from the word on: the kind it handles, the name it
    /// gives the failure, and what it does.
    fn catch_clause(&mut self) -> R<CatchClause> {
        self.advance();
        let upper = |n: &str| n.starts_with(|c: char| c.is_ascii_uppercase());
        let (mut kind, mut bind) = (None, None);
        let body = match (self.peek().clone(), self.peek_at(1).clone()) {
            (Tok::LBrace, _) => self.braced_block("the `catch`")?,
            (Tok::Ident(n), Tok::LBrace) => {
                let sp = self.new_name("for the error")?.1;
                if upper(&n) {
                    kind = Some((n, sp));
                } else {
                    bind = Some((n, sp));
                }
                self.braced_block("the `catch`")?
            }
            (Tok::Ident(n), Tok::LParen)
                if upper(&n)
                    && matches!(self.peek_at(2), Tok::Ident(_))
                    && self.peek_at(3) == &Tok::RParen
                    && self.peek_at(4) == &Tok::LBrace =>
            {
                let sp = self.advance().span;
                kind = Some((n, sp));
                self.advance();
                bind = Some(self.new_name("for the error")?);
                self.advance();
                self.braced_block("the `catch`")?
            }
            _ => {
                let fallback = self.deeper(Self::catch_expr)?;
                let span = fallback.span;
                vec![Stmt {
                    kind: StmtKind::Expr(fallback),
                    span,
                }]
            }
        };
        Ok((kind, bind, body))
    }

    fn coalesce_expr(&mut self) -> R<Expr> {
        let lhs = self.or_expr()?;
        if self.eat(&Tok::Coalesce) {
            let rhs = self.deeper(Self::coalesce_expr)?; // right-associative: a ?? b ?? c
            let span = lhs.span.to(rhs.span);
            return Ok(self.node(ExprKind::Coalesce(Box::new(lhs), Box::new(rhs)), span));
        }
        if self.eat(&Tok::Elvis) {
            let rhs = self.deeper(Self::coalesce_expr)?; // right-associative, like `??`
            let span = lhs.span.to(rhs.span);
            return Ok(self.node(ExprKind::Elvis(Box::new(lhs), Box::new(rhs)), span));
        }
        Ok(lhs)
    }

    fn or_expr(&mut self) -> R<Expr> {
        let mut lhs = self.and_expr()?;
        while self.eat(&Tok::Or) {
            let rhs = self.and_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.node(
                ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)),
                span,
            );
        }
        Ok(lhs)
    }

    fn and_expr(&mut self) -> R<Expr> {
        let mut lhs = self.not_expr()?;
        while self.eat(&Tok::And) {
            let rhs = self.not_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.node(
                ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)),
                span,
            );
        }
        Ok(lhs)
    }

    fn not_expr(&mut self) -> R<Expr> {
        if self.at(&Tok::Not) {
            let start = self.advance().span;
            let inner = self.inside(Self::not_expr)?;
            let span = start.to(inner.span);
            return Ok(self.node(ExprKind::Unary(UnOp::Not, Box::new(inner)), span));
        }
        self.cmp_expr()
    }

    fn cmp_op(&self) -> Option<BinOp> {
        Some(match self.peek() {
            Tok::EqEq => BinOp::Eq,
            Tok::NotEq => BinOp::Ne,
            Tok::Lt => BinOp::Lt,
            Tok::Le => BinOp::Le,
            Tok::Gt => BinOp::Gt,
            Tok::Ge => BinOp::Ge,
            _ => return None,
        })
    }

    fn cmp_expr(&mut self) -> R<Expr> {
        let lhs = self.bitor_expr()?;
        let Some(op) = self.cmp_op() else {
            return Ok(lhs);
        };
        self.advance();
        let rhs = self.bitor_expr()?;
        if self.cmp_op().is_some() {
            return Err(Diag::new("comparisons cannot be chained", self.span())
                .help("combine them with `and`, e.g. `a < b and b < c`"));
        }
        let span = lhs.span.to(rhs.span);
        Ok(self.node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span))
    }

    /// One level of left-associative operators: `next` parses its operands.
    fn level(
        &mut self,
        next: fn(&mut Self) -> R<Expr>,
        op_of: fn(&Tok) -> Option<BinOp>,
    ) -> R<Expr> {
        let mut lhs = next(self)?;
        while let Some(op) = op_of(self.peek()) {
            self.advance();
            let rhs = next(self)?;
            let span = lhs.span.to(rhs.span);
            lhs = self.node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn bitor_expr(&mut self) -> R<Expr> {
        self.level(Self::bitxor_expr, |t| {
            (*t == Tok::Pipe).then_some(BinOp::BitOr)
        })
    }

    fn bitxor_expr(&mut self) -> R<Expr> {
        self.level(Self::bitand_expr, |t| {
            (*t == Tok::Caret).then_some(BinOp::BitXor)
        })
    }

    fn bitand_expr(&mut self) -> R<Expr> {
        self.level(Self::shift_expr, |t| {
            (*t == Tok::Amp).then_some(BinOp::BitAnd)
        })
    }

    fn shift_expr(&mut self) -> R<Expr> {
        self.level(Self::add_expr, |t| match t {
            Tok::Shl => Some(BinOp::Shl),
            Tok::Shr => Some(BinOp::Shr),
            _ => None,
        })
    }

    fn add_expr(&mut self) -> R<Expr> {
        let mut lhs = self.mul_expr()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                Tok::PlusWrap => BinOp::WrapAdd,
                Tok::MinusWrap => BinOp::WrapSub,
                _ => break,
            };
            self.advance();
            let rhs = self.mul_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn mul_expr(&mut self) -> R<Expr> {
        let mut lhs = self.unary_expr()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::StarWrap => BinOp::WrapMul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.advance();
            let rhs = self.unary_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn unary_expr(&mut self) -> R<Expr> {
        if self.at(&Tok::Bang) {
            return Err(Diag::new("unexpected character `!`", self.span())
                .help("use `not` for negation: `if not done {`"));
        }
        if self.at(&Tok::Tilde) {
            let start = self.advance().span;
            let inner = self.inside(Self::unary_expr)?;
            let span = start.to(inner.span);
            return Ok(self.node(ExprKind::Unary(UnOp::BitNot, Box::new(inner)), span));
        }
        if self.at(&Tok::Minus) {
            let start = self.advance().span;
            // Fold `-literal` so the most negative Int can be written.
            if let Tok::Int(v) = *self.peek() {
                if !matches!(self.peek_at(1), Tok::Dot | Tok::LBracket) {
                    let lit = self.advance().span;
                    let span = start.to(lit);
                    let value = (v as i128).wrapping_neg() as i64;
                    return Ok(self.node(ExprKind::Int(value), span));
                }
            }
            if matches!(self.peek(), Tok::BigInt)
                && !matches!(self.peek_at(1), Tok::Dot | Tok::LBracket)
            {
                let lit = self.advance().span;
                return Ok(self.node(ExprKind::BigInt, start.to(lit)));
            }
            if let Tok::Float(bits) = *self.peek() {
                if !matches!(self.peek_at(1), Tok::Dot | Tok::LBracket) {
                    let lit = self.advance().span;
                    return Ok(self.node(
                        ExprKind::Float((-f64::from_bits(bits)).to_bits()),
                        start.to(lit),
                    ));
                }
            }
            let inner = self.inside(Self::unary_expr)?;
            let span = start.to(inner.span);
            return Ok(self.node(ExprKind::Unary(UnOp::Neg, Box::new(inner)), span));
        }
        self.postfix_expr()
    }

    fn postfix_expr(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            // `checks[0](5)`, `maker()(5)`
            let gives = matches!(
                e.kind,
                ExprKind::Index { .. } | ExprKind::Call { .. } | ExprKind::Method { .. }
            );
            if gives && self.at(&Tok::LParen) {
                self.advance();
                let args = self.call_args()?;
                let span = e.span.to(self.prev_span());
                let kind = ExprKind::Method {
                    name: crate::held::CALL.into(),
                    name_span: e.span,
                    recv: Box::new(e),
                    args,
                };
                e = self.node(kind, span);
                continue;
            }
            if self.eat(&Tok::Dot) {
                let (name, name_span) = self.ident("after `.`")?;
                if self.eat(&Tok::LParen) {
                    let args = self.call_args()?;
                    let span = e.span.to(self.prev_span());
                    e = self.node(
                        ExprKind::Method {
                            recv: Box::new(e),
                            name,
                            name_span,
                            args,
                        },
                        span,
                    );
                } else {
                    let span = e.span.to(name_span);
                    e = self.node(
                        ExprKind::Field {
                            base: Box::new(e),
                            name,
                            name_span,
                        },
                        span,
                    );
                }
            } else if self.at(&Tok::Question) {
                // `load(path)?`: the value, or return the error at once.
                let q = self.advance().span;
                // `n > 0? "yes" : "no"`: meant as a short `if`, but the `?`
                // touches the value, so it reads as the error operator.
                if matches!(
                    self.peek(),
                    Tok::Str(_)
                        | Tok::Interp(_)
                        | Tok::Int(_)
                        | Tok::BigInt
                        | Tok::Float(_)
                        | Tok::Ident(_)
                        | Tok::True
                        | Tok::False
                        | Tok::None
                ) {
                    return Err(Diag::new("a short `if` needs a space before its `?`", q)
                        .help("write `condition ? value_if_true : value_if_false`, with spaces around `?`. A `?` right after a value, like `load(path)?`, returns the error if there is one"));
                }
                let span = e.span.to(q);
                e = self.node(ExprKind::Try(Box::new(e)), span);
            } else if self.at(&Tok::LBracket) {
                self.advance();
                let index = self.expr()?;
                self.expect(Tok::RBracket, "to close the index")?;
                let span = e.span.to(self.prev_span());
                e = self.node(
                    ExprKind::Index {
                        base: Box::new(e),
                        index: Box::new(index),
                    },
                    span,
                );
            } else {
                return Ok(e);
            }
        }
    }

    /// Arguments after `(`, through `)`. Each may be named: `name: value`.
    fn call_args(&mut self) -> R<Vec<Arg>> {
        self.nested(|p| p.call_args_inner())
    }

    fn call_args_inner(&mut self) -> R<Vec<Arg>> {
        let mut args = Vec::new();
        while !self.at(&Tok::RParen) {
            let name = match (self.peek().clone(), self.peek_at(1)) {
                (Tok::Ident(n), Tok::Colon) => {
                    let s = self.advance().span;
                    self.advance();
                    Some((n, s))
                }
                (t, Tok::Colon) if t.as_name().is_some() => {
                    let s = self.advance().span;
                    self.advance();
                    t.as_name().map(|n| (n.to_string(), s))
                }
                _ => None,
            };
            let value = self.expr()?;
            args.push(Arg { name, value });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "to close the argument list")?;
        Ok(args)
    }

    /// Parses `toks`, code nested in one token: a value in a text's `{...}`,
    /// or those of `#[Model(...)]`.
    fn within<T>(&mut self, toks: Vec<Token>, read: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let mut sub = Parser {
            toks,
            pos: 0,
            next_id: self.next_id,
            module: self.module.clone(),
            is_std: self.is_std,
            twins: Vec::new(),
            no_map: false,
            in_arm: false,
            spans: Vec::new(),
            hoisted: Vec::new(),
            low_braces: Vec::new(),
            needed: None,
            split_calcs: Vec::new(),
            split_ops: Vec::new(),
            nested: self.nested,
            depth: self.depth,
            depths: std::mem::take(&mut self.depths),
            first_id: self.first_id,
            too_deep: None,
        };
        let got = read(&mut sub);
        self.depths = std::mem::take(&mut sub.depths);
        if let Some(d) = sub.too_deep.take() {
            self.stop(d);
        }
        let got = got?;
        self.next_id = sub.next_id;
        self.twins.append(&mut sub.twins);
        self.spans.append(&mut sub.spans);
        Ok(got)
    }

    fn primary(&mut self) -> R<Expr> {
        let t = self.advance();
        let kind = match t.tok {
            Tok::Spawn => {
                let call = self.inside(Self::unary_expr)?;
                if !matches!(call.kind, ExprKind::Call { .. } | ExprKind::Method { .. }) {
                    return Err(Diag::new("`spawn` needs a function call", call.span)
                        .help("e.g. `let worker = spawn work(jobs)`"));
                }
                ExprKind::Spawn(Box::new(call))
            }
            // Past Int's range it can still be a Decimal: the checker decides.
            Tok::Int(v) if v > i64::MAX as u64 => ExprKind::BigInt,
            Tok::Int(v) => ExprKind::Int(v as i64),
            Tok::Float(bits) => ExprKind::Float(bits),
            Tok::BigInt => ExprKind::BigInt,
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Interp(parts) => {
                let mut out = Vec::new();
                for p in parts {
                    match p {
                        IPart::Lit(s) => out.push(InterpPart::Lit(s)),
                        IPart::Code(toks) => {
                            let e = self.within(toks, |sub| {
                                let e = sub.expr().map_err(|mut d| {
                                    d.msg = d.msg.replace("found end of file", "found `}`");
                                    d
                                })?;
                                if !sub.at(&Tok::Eof) {
                                    return Err(Diag::new(
                                        format!(
                                            "expected `}}` after the value, found {}",
                                            sub.peek().describe()
                                        ),
                                        sub.span(),
                                    )
                                    .help(match sub.peek() {
                                        // `"*.{jpg,png}"`, a pattern for files.
                                        Tok::Comma => "for text that has `{...}` itself, like a pattern, use single quotes: '*.{jpg,png}'; to put a value in the text, only one goes in each `{...}`, like \"{a + b}\"",
                                        // `"{"a": 1}"`, JSON written by hand.
                                        Tok::Colon if matches!(e.kind, ExprKind::Str(_)) => "JSON goes in single quotes, where `{` and `\"` stay as written: '{\"a\": 1}'; to put values of the program in it, use `json.encode(value)`, which writes them safely",
                                        _ => "put one value inside `{...}` in a string, like \"{a + b}\"",
                                    }));
                                }
                                Ok(e)
                            })?;
                            out.push(InterpPart::Expr(e));
                        }
                    }
                }
                ExprKind::Interp(out)
            }
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::None => ExprKind::None,
            Tok::Ident(name) if name == "select" && self.at(&Tok::LBrace) => {
                return self.select_rest(t.span);
            }
            Tok::Ident(name) => {
                if self.eat(&Tok::LParen) {
                    let args = self.call_args()?;
                    let span = t.span.to(self.prev_span());
                    if name == "assert" || name == "assert_eq" {
                        return self.assertion(&name, t.span, args, span);
                    }
                    return Ok(self.node(
                        ExprKind::Call {
                            name,
                            name_span: t.span,
                            args,
                        },
                        span,
                    ));
                }
                ExprKind::Var(name)
            }
            Tok::LParen => {
                let inner = self.nested(|p| p.expr())?;
                self.expect(Tok::RParen, "to close `(`")?;
                return Ok(inner);
            }
            Tok::LBracket => {
                let items = self.nested(|p| {
                    let mut items = Vec::new();
                    p.skip_newlines();
                    while !p.at(&Tok::RBracket) {
                        items.push(p.expr()?);
                        if !p.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    Ok(items)
                })?;
                self.expect(Tok::RBracket, "to close the list")?;
                let span = t.span.to(self.prev_span());
                return Ok(self.node(ExprKind::List(items), span));
            }
            Tok::LBrace if self.no_map => {
                return Err(Diag::new("a Map here needs parentheses", t.span).help(
                    "after `if`, `while`, `for` and `match`, a `{` starts the block: write `({...})` for a Map",
                ));
            }
            Tok::LBrace => {
                // A Map: `{"Montreal": 1_762_949, "Laval": 438_366}`, on one
                // line or several (newlines inside braces count as tokens).
                let entries = self.nested(|p| {
                    let mut entries = Vec::new();
                    p.skip_newlines();
                    while !p.at(&Tok::RBrace) {
                        let key = p.expr()?;
                        p.expect(Tok::Colon, "between a key and its value in a Map")?;
                        let value = p.expr()?;
                        entries.push((key, value));
                        p.skip_newlines();
                        if !p.eat(&Tok::Comma) {
                            break;
                        }
                        p.skip_newlines();
                    }
                    Ok(entries)
                })?;
                self.expect(Tok::RBrace, "to close the Map")?;
                let span = t.span.to(self.prev_span());
                return Ok(self.node(ExprKind::Map(entries), span));
            }
            Tok::If => return self.if_rest(t.span),
            Tok::Match => return self.match_rest(t.span),
            Tok::Fn => return self.closure(t.span),
            other => {
                // `+ shipping` on a line of its own.
                let before = self.pos.checked_sub(2).map(|k| &self.toks[k].tok);
                if other.joins_values() && before == Some(&Tok::Newline) {
                    return Err(Diag::new(
                        format!("a line can't start with {} here", other.describe()),
                        t.span,
                    )
                    .help(ON_SEVERAL_LINES));
                }
                return Err(Diag::new(
                    format!("expected an expression, found {}", other.describe()),
                    t.span,
                )
                .help("a value goes here: a number, a string, a variable, a call, or an expression in parentheses"));
            }
        };
        Ok(self.node(kind, t.span))
    }

    /// A closure, after `fn`: `fn(x: Int) => x * 2`, or with a block,
    /// `fn(order: Order) -> Bool { ... }`. Parameter types may be left out
    /// where the function type it's given to says them (the checker decides).
    fn closure(&mut self, start: Span) -> R<Expr> {
        if let Tok::Ident(name) = self.peek().clone() {
            // At the very start of a line, it's where functions stand: what
            // is missing is the end of the one before.
            let before = self.pos.checked_sub(2).map(|k| &self.toks[k]);
            let at_the_edge = |t: &Token| t.tok == Tok::Newline && t.span.end == start.start;
            if before.is_some_and(at_the_edge) {
                return Err(Diag::new(
                    format!("`fn {name}` begins inside another function"),
                    start.to(self.span()),
                )
                .help("a `}` is missing above this line: a block that opens with `{` has to close before the next function"));
            }
            return Err(Diag::new(
                format!("`fn {name}` declares a function, which goes at the top level"),
                start.to(self.span()),
            )
            .help(format!(
                "move `fn {name}(...)` outside, before or after `fn main`; or, for a function value here, write a closure with no name: `let {name} = fn(x: Int) => x * 2`"
            )));
        }
        self.expect(Tok::LParen, "after `fn` in a closure")?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen) {
            let (name, span) = self.new_name("for the parameter")?;
            let ty = if self.eat(&Tok::Colon) {
                Some(self.type_expr()?)
            } else if matches!(self.peek(), Tok::Ident(_)) {
                // Go's `x Int`: says to write `x: Int`.
                self.type_colon("parameter", &name)?;
                None
            } else {
                None
            };
            params.push(ClosureParam { name, span, ty });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "to close the closure's parameters")?;
        let ret = if self.eat(&Tok::Arrow) {
            Some(self.type_expr()?)
        } else {
            None
        };
        let body = if self.eat(&Tok::FatArrow) {
            if self.at(&Tok::Newline) {
                self.skip_newlines();
            }
            // `=> { let x = ... }`: braces after `=>` would be a Map.
            let block = self.at(&Tok::LBrace).then(|| self.span());
            let block = block.filter(|_| !self.map_ahead());
            let e = self.inside(Self::expr).map_err(|d| match block {
                Some(at) => Diag::new("after `=>` comes one value, not a block of lines", at)
                    .help("for several lines, take the `=>` away and keep the rest: `fn(x) { ... }`. The last line is the answer, as in any function"),
                None => d,
            })?;
            if matches!(
                self.peek(),
                Tok::Assign | Tok::PlusAssign | Tok::MinusAssign
            ) {
                return Err(Diag::new(
                    "after `=>` comes the closure's result, which can't be an assignment",
                    self.span(),
                )
                .help("a closure can't change variables from outside it: have it return the new value instead, like `fn(x: Int) => total + x`"));
            }
            let span = e.span;
            vec![Stmt {
                kind: StmtKind::Expr(e),
                span,
            }]
        } else if self.at(&Tok::LBrace)
            || (self.at(&Tok::Newline) && self.peek_past_newlines() == &Tok::LBrace)
        {
            self.braced_block("the closure")?
        } else {
            return Err(Diag::new(
                format!("expected the closure's body, found {}", self.peek().describe()),
                self.span(),
            )
            .help("after the parameters comes `=> value`, like `fn(x: Int) => x * 2`, or a block: `fn(x: Int) -> Int { ... }`"));
        };
        let span = start.to(self.prev_span());
        Ok(self.node(ExprKind::Closure { params, ret, body }, span))
    }

    /// Parses the rest of an `if` after the keyword:
    /// `if cond { ... } else if cond { ... } else { ... }`.
    fn if_rest(&mut self, start: Span) -> R<Expr> {
        let cond = self.cond_expr()?;
        let then = self.braced_block("the `if`")?;
        // `else` may follow the `}` on the same line or on the next.
        if self.at(&Tok::Newline) && self.peek_past_newlines() == &Tok::Else {
            self.skip_newlines();
        }
        let els = if self.eat(&Tok::Else) {
            if self.at(&Tok::If) {
                let if_span = self.advance().span;
                let nested = self.deeper(move |p| p.if_rest(if_span))?;
                let span = nested.span;
                Some(vec![Stmt {
                    kind: StmtKind::Expr(nested),
                    span,
                }])
            } else {
                Some(self.braced_block("the `else`")?)
            }
        } else {
            None
        };
        let span = start.to(self.prev_span());
        Ok(self.node(
            ExprKind::If {
                cond: Box::new(cond),
                then,
                els,
            },
            span,
        ))
    }

    /// `match value { pattern -> statement ... }`. An arm's body is one
    /// statement, or a block in braces: `some(u) -> { ... }`. Arms are on
    /// separate lines, or separated by commas.
    fn match_rest(&mut self, start: Span) -> R<Expr> {
        let scrut = self.cond_expr()?;
        let open = self.open_block("the arms of `match`")?;
        let saved = (self.no_map, self.in_arm);
        let arms = self.arms();
        (self.no_map, self.in_arm) = saved;
        let arms = arms.map_err(|d| unclosed(d, open, "this `match`"))?;
        if arms.is_empty() {
            return Err(Diag::new("`match` needs at least one arm", start).help("add an arm for each value, like `1 -> print(\"one\")`, and `_ -> ...` for the rest"));
        }
        let span = start.to(self.prev_span());
        Ok(self.node(
            ExprKind::Match {
                scrut: Box::new(scrut),
                arms,
            },
            span,
        ))
    }

    /// The arms of a `match`, through its closing `}`.
    fn arms(&mut self) -> R<Vec<Arm>> {
        self.inside(Self::arms_inside)
    }

    fn arms_inside(&mut self) -> R<Vec<Arm>> {
        let mut arms = Vec::new();
        // What each arm's `some(...)` holds, when it isn't a name.
        let mut held = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                return Err(Diag::new(
                    "unexpected end of file: a `match` is missing its closing `}`",
                    self.span(),
                ));
            }
            // One pattern, or several with the same answer: `"sat", "sun" ->`.
            let mut pats = Vec::new();
            loop {
                let pat_start = self.span();
                let (pat, inside) = self.pattern()?;
                pats.push((pat, pat_start.to(self.prev_span())));
                held.push(inside);
                if !self.eat(&Tok::Comma) {
                    break;
                }
                self.skip_newlines();
            }
            self.several_patterns(&pats, &held[arms.len()..])?;
            self.expect(Tok::Arrow, "after the pattern")?;
            let body = self.arm_body()?;
            // Each pattern gets an arm of its own, with a copy of the body.
            // (`as_next` lets a big `match` write that body once.)
            let last = pats.len() - 1;
            for (i, (pat, pat_span)) in pats.into_iter().enumerate() {
                let body = if i < last {
                    self.copy_of(&body)
                } else {
                    body.clone()
                };
                arms.push(Arm {
                    pat,
                    pat_span,
                    as_next: i < last,
                    body,
                });
            }
        }
        Ok(self.look_inside(arms, held, ""))
    }

    /// What an arm does, after its `->`: a block or one statement.
    fn arm_body(&mut self) -> R<Block> {
        let body = if self.at(&Tok::LBrace) {
            let b = self.braced_block("this arm")?;
            self.end_of_arm()?;
            b
        } else {
            (self.no_map, self.in_arm) = (false, true);
            let mark = self.hoisted.len();
            let s = self.stmt();
            self.in_arm = false;
            let mut body: Vec<Stmt> = self.hoisted.drain(mark..).collect();
            body.push(s?);
            body
        };
        self.eat(&Tok::Comma);
        Ok(body)
    }

    /// `select { job = jobs.receive() -> work(job)  after 5_000 -> rest() }`:
    /// what comes first of several channels, or of the time. It becomes
    ///
    /// ```text
    /// match 0 { _ -> {
    ///   let $select1 = jobs          // each channel, once, from top to bottom
    ///   let $select2 = stop
    ///   match $select1.$select_within($select2, 5_000) {   // or $select(...)
    ///     0 -> { let job = $select1.$select_got()  work(job) }
    ///     _ -> rest()
    ///   }
    /// } }
    /// ```
    ///
    /// so nothing after the parser knows of it but those three methods. The
    /// number is that of the line, or how many there are when the time is up.
    fn select_rest(&mut self, start: Span) -> R<Expr> {
        let open = self.open_block("the lines of `select`")?;
        let saved = (self.no_map, self.in_arm);
        let lines = self.inside(Self::select_lines);
        (self.no_map, self.in_arm) = saved;
        let (lines, after) = lines.map_err(|d| unclosed(d, open, "this `select`"))?;
        let span = start.to(self.prev_span());
        if let Some(line) = lines.get(MAX_SELECT) {
            return Err(Diag::new(
                format!("a `select` waits for at most {MAX_SELECT} channels"),
                line.chan.span,
            )
            .help(
                "give the senders one channel, of an enum with a case for each kind of message",
            ));
        }
        let Some(first) = lines.first().map(|l| l.held.clone()) else {
            return Err(Diag::new("`select` needs at least one channel", start).help(
                "add a line for each channel, like `job = jobs.receive() -> work(job)`; to wait only for the time, use `time.sleep(ms)`",
            ));
        };
        let call = |p: &mut Self, held: &str, name: &str, args: Vec<Expr>, at: Span| {
            let recv = Box::new(p.node(ExprKind::Var(held.into()), at));
            let args = args.into_iter().map(|value| Arg { name: None, value });
            let kind = ExprKind::Method {
                recv,
                name: name.into(),
                name_span: at,
                args: args.collect(),
            };
            p.node(kind, at)
        };
        let keep = |name: &str, name_span: Span, value: Expr| Stmt {
            span: value.span,
            kind: StmtKind::Let {
                name: name.into(),
                name_span,
                mutable: false,
                ty: None,
                value,
            },
        };
        let mut block: Block = Vec::new();
        let mut others = Vec::new();
        let mut arms: Vec<Arm> = Vec::new();
        let count = lines.len();
        for (i, line) in lines.into_iter().enumerate() {
            let at = line.chan.span;
            block.push(keep(&line.held, at, line.chan));
            if i > 0 {
                others.push(self.node(ExprKind::Var(line.held.clone()), at));
            }
            let got = call(self, &line.held, "$select_got", Vec::new(), at);
            let (name, name_span) = line.name.unwrap_or(("_".into(), at));
            let mut body = vec![keep(&name, name_span, got)];
            body.extend(self.under(&name, line.body));
            // The last one is what's left when there's no time limit.
            let last = i + 1 == count && after.is_none();
            arms.push(Arm {
                pat: if last {
                    Pattern::Wildcard
                } else {
                    Pattern::Int(i as i64)
                },
                pat_span: at,
                body,
                as_next: false,
            });
        }
        let wait = match after {
            Some(_) => "$select_within",
            None => "$select",
        };
        if let Some((ms, body, at)) = after {
            // Worked out after the channels, as it's written.
            let name = format!("$select{}", self.next_id);
            let ms_span = ms.span;
            block.push(keep(&name, ms_span, ms));
            others.push(self.node(ExprKind::Var(name), ms_span));
            arms.push(Arm {
                pat: Pattern::Wildcard,
                pat_span: at,
                body,
                as_next: false,
            });
        }
        let scrut = Box::new(call(self, &first, wait, others, start));
        let choose = self.node(ExprKind::Match { scrut, arms }, span);
        block.push(Stmt {
            span,
            kind: StmtKind::Expr(choose),
        });
        let scrut = Box::new(self.node(ExprKind::Int(0), start));
        let whole = Arm {
            pat: Pattern::Wildcard,
            pat_span: start,
            body: block,
            as_next: false,
        };
        let arms = vec![whole];
        Ok(self.node(ExprKind::Match { scrut, arms }, span))
    }

    /// The lines of a `select`, through its closing `}`.
    fn select_lines(&mut self) -> R<(Vec<SelectLine>, Option<(Expr, Block, Span)>)> {
        const LINE: &str = "each line waits for a message, `job = jobs.receive() -> work(job)`, or, once, for the time: `after 5_000 -> ...` (milliseconds)";
        let mut lines: Vec<SelectLine> = Vec::new();
        let mut after: Option<(Expr, Block, Span)> = None;
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                return Ok((lines, after));
            }
            let start = self.span();
            if self.at(&Tok::Eof) {
                return Err(Diag::new(
                    "unexpected end of file: a `select` is missing its closing `}`",
                    start,
                ));
            }
            (self.no_map, self.in_arm) = (false, false);
            let next = self.toks.get(self.pos + 1).map(|t| &t.tok);
            let limit = matches!(self.peek(), Tok::Ident(w) if w == "after")
                && !matches!(
                    next,
                    Some(Tok::Dot | Tok::Assign | Tok::LBracket | Tok::Arrow)
                );
            if limit {
                self.advance();
                let ms = self.expr()?;
                if after.is_some() {
                    return Err(Diag::new("this `select` has two time limits", start)
                        .help("keep the shorter one: the other never comes"));
                }
                self.expect(Tok::Arrow, "after the time limit")?;
                after = Some((ms, self.arm_body()?, start));
                continue;
            }
            if self.at(&Tok::Let) || self.at(&Tok::Var) {
                return Err(Diag::new("a line of `select` has no `let`", start)
                    .help("write only the name: `job = jobs.receive() -> work(job)`"));
            }
            let name = match (self.peek().clone(), next) {
                (Tok::Ident(_), Some(Tok::Assign)) => {
                    let held = self.new_name("for the message")?;
                    self.advance();
                    Some(held)
                }
                _ => None,
            };
            let what = self.expr()?;
            let at = what.span;
            let chan = match what.kind {
                ExprKind::Method {
                    recv, name, args, ..
                } if name == "receive" && args.is_empty() => *recv,
                ExprKind::Method { name, .. } if name == "receive_within" => {
                    return Err(Diag::new("in a `select`, the time limit is a line of its own", at)
                        .help("write `jobs.receive()` here, and `after 5_000 -> ...` as the last line: it counts for all the channels"));
                }
                _ => {
                    return Err(
                        Diag::new("a line of `select` receives from a channel", at).help(LINE)
                    )
                }
            };
            self.expect(Tok::Arrow, "after the channel")?;
            let held = format!("$select{}", self.next_id);
            let body = self.arm_body()?;
            lines.push(SelectLine {
                held,
                name,
                chan,
                body,
            });
        }
    }

    /// `some("a") -> x` and `some(b) -> y` become one `some(...)` arm, which
    /// looks at its value with a `match` of its own; `ok(some(d)) -> x` and
    /// `ok(none) -> y` one `ok(...)` arm, and `err(NotFound) -> x` and
    /// `err(e) -> y` one `err(...)` arm, which looks at the error's kind. So
    /// nothing after the parser has to know that a pattern can hold another.
    /// `around`: the patterns these are already inside of, as `$ok`.
    fn look_inside(&mut self, arms: Vec<Arm>, held: Vec<Option<Inside>>, around: &str) -> Vec<Arm> {
        let (mut arms, mut held) = (arms, held);
        for of in ["some", "ok", "err"] {
            let holds = |(a, h): (&Arm, &Option<Inside>)| h.is_some() && holder(&a.pat) == Some(of);
            if arms.iter().zip(&held).any(holds) {
                (arms, held) = self.look_inside_one(of, arms, held, around);
            }
        }
        arms
    }

    fn look_inside_one(
        &mut self,
        of: &str,
        arms: Vec<Arm>,
        held: Vec<Option<Inside>>,
        around: &str,
    ) -> (Vec<Arm>, Vec<Option<Inside>>) {
        // The checker reads from it how to write these patterns.
        let around = format!("{around}${of}");
        let value = format!("{HELD}{around}${}", self.next_id);
        let (mut out, mut inner): (Vec<Arm>, Vec<Arm>) = (Vec::new(), Vec::new());
        let (mut out_held, mut inner_held) = (Vec::new(), Vec::new());
        let mut place = None;
        let mut rest = None;
        for (mut arm, inside) in arms.into_iter().zip(held) {
            if arm.pat == Pattern::Wildcard {
                rest = rest.or(Some(out.len()));
            }
            // (One after `_` stays: the checker says it never runs.)
            let name = match &arm.pat {
                p if holder(p) != Some(of) || rest.is_some() => None,
                Pattern::Some(name) => Some(name.clone()),
                Pattern::Case(_, binds) if binds.len() < 2 => {
                    Some(binds.first().cloned().unwrap_or("_".into()))
                }
                _ => None,
            };
            let Some(name) = name else {
                out.push(arm);
                out_held.push(inside);
                continue;
            };
            if place.is_none() {
                place = Some((out.len(), arm.pat_span));
                out.push(Arm {
                    pat: if of == "some" {
                        Pattern::Some(value.clone())
                    } else {
                        Pattern::Case(of.into(), vec![value.clone()])
                    },
                    pat_span: arm.pat_span,
                    as_next: false,
                    body: Vec::new(),
                });
                out_held.push(None);
            }
            let deeper;
            (arm.pat, arm.pat_span, deeper) = match inside {
                Some(i) => (i.pat, i.span, i.inside.map(|b| *b)),
                None => (Pattern::Wildcard, arm.pat_span, None),
            };
            if arm.pat == Pattern::Wildcard && name != "_" {
                let span = arm.pat_span;
                let value = self.node(ExprKind::Var(value.clone()), span);
                let body = std::mem::take(&mut arm.body);
                arm.body = self.under(&name, body);
                let kind = StmtKind::Let {
                    name,
                    name_span: span,
                    mutable: false,
                    ty: None,
                    value,
                };
                arm.body.insert(0, Stmt { kind, span });
            }
            inner.push(arm);
            inner_held.push(deeper);
        }
        let Some((at, span)) = place else {
            return (out, out_held);
        };
        // What the outer `_` takes, the values not named here are part of.
        let has = |f: &dyn Fn(&Pattern) -> bool| {
            let mut whole = inner.iter().zip(&inner_held);
            whole.any(|(a, h)| h.is_none() && f(&a.pat))
        };
        let all = has(&|p| *p == Pattern::Wildcard)
            || has(&|p| *p == Pattern::None) && has(&|p| matches!(p, Pattern::Some(_)));
        if let (false, Some(i)) = (all, rest) {
            let body = out[i].body.clone();
            inner.push(Arm {
                pat: Pattern::Wildcard,
                pat_span: out[i].pat_span,
                as_next: false,
                body: self.copy_of(&body),
            });
            inner_held.push(None);
        }
        let mut scrut = self.node(ExprKind::Var(value), span);
        if of == "err" {
            let kind = ExprKind::Field {
                base: Box::new(scrut),
                name: "kind".into(),
                name_span: span,
            };
            scrut = self.node(kind, span);
        }
        let scrut = Box::new(scrut);
        let arms = self.look_inside(inner, inner_held, &around);
        let look = self.node(ExprKind::Match { scrut, arms }, span);
        out[at].body = vec![Stmt {
            kind: StmtKind::Expr(look),
            span,
        }];
        (out, out_held)
    }

    /// Several patterns in one arm can't give names: which value would the
    /// name have?
    fn several_patterns(&self, pats: &[(Pattern, Span)], held: &[Option<Inside>]) -> R<()> {
        if matches!(self.peek(), Tok::Pipe) {
            return Err(
                Diag::new("several patterns are separated by commas", self.span())
                    .help("write `\"sat\", \"sun\" -> ...`"),
            );
        }
        if let (Some((Pattern::Case(name, binds), at)), Tok::Dot) = (pats.last(), self.peek()) {
            if binds.is_empty() {
                return Err(Diag::new(
                    format!("a `match` names a case without `{name}.`"),
                    at.to(self.span()),
                )
                .help("write only the case: `Circle(r) -> ...`. The value says which enum it is"));
            }
        }
        if pats.len() < 2 {
            return Ok(());
        }
        for ((pat, at), inside) in pats.iter().zip(held) {
            let name = match inside.as_ref().map_or(pat, Inside::innermost) {
                Pattern::Some(n) if n != "_" => Some(n),
                Pattern::Case(_, binds) => binds.iter().find(|b| *b != "_"),
                _ => None,
            };
            if let Some(n) = name {
                return Err(Diag::new(
                    format!("`{n}` would have a value only for one of these patterns"),
                    *at,
                )
                .help("write `_` for the values you don't need, or give this pattern an arm of its own"));
            }
        }
        Ok(())
    }

    /// The same code again, its expressions with numbers of their own.
    fn copy_of(&mut self, body: &Block) -> Block {
        let mut copy = body.clone();
        let mut ids = std::collections::HashMap::new();
        let (next, depths, first) = (&mut self.next_id, &mut self.depths, self.first_id);
        each_expr_in_mut(&mut copy, &mut |e| {
            e.id = *ids.entry(e.id).or_insert_with(|| {
                depths.push(depths[e.id - first]); // as deep as the original
                *next += 1;
                *next - 1
            });
        });
        let known: Vec<(usize, usize)> = self
            .twins
            .iter()
            .filter_map(|(c, o)| Some((*ids.get(c)?, *ids.get(o)?)))
            .collect();
        self.twins.extend(known);
        copy
    }

    /// After an arm's `}`: a new line, a `,`, or the match's `}`.
    fn end_of_arm(&mut self) -> R<()> {
        match self.peek() {
            Tok::Newline | Tok::Comma | Tok::RBrace => Ok(()),
            other => Err(Diag::new(
                format!("expected the next arm, found {}", other.describe()),
                self.span(),
            )
            .help("put each arm on its own line, or separate arms with `,`")),
        }
    }

    /// A pattern, and what's in its `some(...)`, `ok(...)` or `err(...)` when
    /// that isn't a name.
    fn pattern(&mut self) -> R<(Pattern, Option<Inside>)> {
        let t = self.advance();
        let mut inside = None;
        let pat = match t.tok {
            Tok::None => Pattern::None,
            Tok::True => Pattern::Bool(true),
            Tok::False => Pattern::Bool(false),
            Tok::Str(s) => Pattern::Str(s),
            Tok::Int(v) if v <= i64::MAX as u64 => Pattern::Int(v as i64),
            Tok::Minus => match self.advance().tok {
                Tok::Int(v) => Pattern::Int((v as i128).wrapping_neg() as i64),
                _ => return Err(Diag::new("expected a number after `-`", self.prev_span()).help("a pattern can be a negative number, like `-1`, but not a negative name")),
            },
            Tok::Ident(n) if n == "_" => Pattern::Wildcard,
            Tok::Ident(n) if n == "some" => {
                self.expect(Tok::LParen, "after `some`")?;
                // A name in lowercase is a new variable; anything else is
                // what the value must be: `some("paid")`, `some(Paid)`.
                let name = match self.peek() {
                    Tok::Ident(n) if !n.starts_with(char::is_uppercase) => Some(n.clone()),
                    _ => None,
                };
                let name = match name {
                    Some(n) if n != "some" => self.new_name("for the value")?.0,
                    _ => {
                        let at = self.span();
                        if matches!(self.peek(), Tok::None) || name.is_some() {
                            return Err(Diag::new("`some(...)` always holds a value: there's no optional in it", at)
                                .help("`none -> ...`, an arm of its own, is for when there's no value"));
                        }
                        inside = Some(self.pattern_inside(at)?);
                        "_".to_string()
                    }
                };
                self.expect(Tok::RParen, "to close `some(...)`")?;
                Pattern::Some(name)
            }
            Tok::Ident(n) => {
                let mut binds = Vec::new();
                if self.eat(&Tok::LParen) {
                    // `err(NotFound)`: one kind of failure. `ok(some(d))`,
                    // `ok(none)`, `ok("paid")`: what the value must be.
                    let kind = matches!(self.peek(), Tok::Ident(k) if k.starts_with(char::is_uppercase));
                    let value = match self.peek() {
                        Tok::None | Tok::True | Tok::False | Tok::Str(_) | Tok::Int(_) | Tok::Minus => true,
                        Tok::Ident(k) if k == "some" => matches!(self.peek_at(1), Tok::LParen),
                        _ => kind,
                    };
                    if n == "err" && kind || n == "ok" && value {
                        let at = self.span();
                        inside = Some(self.pattern_inside(at)?);
                        binds.push("_".to_string());
                    }
                    while !self.at(&Tok::RParen) {
                        let (b, _) = self.new_name("to bind the case's field (or `_` to skip it)")?;
                        binds.push(b);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::RParen, "to close the case's fields")?;
                }
                Pattern::Case(n, binds)
            }
            other => {
                return Err(Diag::new(format!("expected a pattern, found {}", other.describe()), t.span)
                    .help("patterns are: some(name), none, a number, a string, true, false, an enum case like Circle(r), or _ for anything else"))
            }
        };
        Ok((pat, inside))
    }

    fn pattern_inside(&mut self, at: Span) -> R<Inside> {
        let (pat, inside) = self.pattern()?;
        let span = at.to(self.prev_span());
        Ok(Inside {
            pat,
            span,
            inside: inside.map(Box::new),
        })
    }
}

/// What a pattern holds between its parentheses, when that isn't a name:
/// `"paid"` in `some("paid")`, `some(d)` in `ok(some(d))`.
struct Inside {
    pat: Pattern,
    span: Span,
    inside: Option<Box<Inside>>,
}

impl Inside {
    fn innermost(&self) -> &Pattern {
        self.inside.as_ref().map_or(&self.pat, |i| i.innermost())
    }
}

/// `some`, `ok` or `err`: the patterns that can hold another.
fn holder(p: &Pattern) -> Option<&'static str> {
    match p {
        Pattern::Some(_) => Some("some"),
        Pattern::Case(n, _) if n == "ok" => Some("ok"),
        Pattern::Case(n, _) if n == "err" => Some("err"),
        _ => None,
    }
}

fn too_long(at: Span) -> Diag {
    Diag::new(
        format!("a chain of more than {MAX_CHAIN} steps ends here"),
        at,
    )
    .help("each step of `a + b + c`, `a ?? b ?? c` or `else if` is inside the one before it: store a part in a variable first, or use a list, a Map or a `match`")
}

/// An "unexpected end of file" inside a block becomes an error at the `{`
/// that was never closed, which is where the fix goes.
fn unclosed(d: Diag, open: Span, what: &str) -> Diag {
    if !d.msg.starts_with("unexpected end of file") {
        return d;
    }
    Diag::new("this `{` is never closed", open).help(format!(
        "add a `}}` to close {what}; if it looks closed, a `{{` inside it is the one missing its `}}`"
    ))
}

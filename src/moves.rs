//! Which variables are sent, or given another name, for the last time.
//!
//! `ch.send(order)` copies `order`: two processes never share a value. But
//! when nothing reads `order` afterwards, the copy is wasted work: the
//! message can take the value itself. This module finds those sends, and
//! the runtime (`bx_chan_send`) hands over the parts nothing else holds.
//!
//! And `var out = xs`, how a function changes what it was given: when `xs`
//! isn't read again, `out` takes the value itself. Else both would hold it,
//! and the first change would copy it all.
//!
//! It only has to be right when it says "never read again"; when it isn't
//! sure, it says nothing, and the value is copied as always. So:
//!
//! - a variable is the declaration, not the name (an inner `let order` is
//!   another variable);
//! - what a loop reads is read again by its next round, except what the
//!   loop itself declares;
//! - `return`, `break` and `continue` count as going on to the next line,
//!   which can only add reads;
//! - only a send that is a line of its own counts, in blocks, `if`s and
//!   `match`es. Inside a calculation, everything it reads counts as read
//!   again.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::check::{Callee, Checked};

/// The declarations a piece of code reads.
type Reads = HashSet<usize>;

struct Moves<'a> {
    chk: &'a Checked,
    scopes: Vec<HashMap<String, usize>>,
    declared: usize,
    /// The declaration each `Var` expression means.
    means: HashMap<usize, usize>,
    /// The declarations made inside each block, with a loop's own variable
    /// and what an arm of a `match` names: from, to (not included).
    inside: HashMap<*const Block, (usize, usize)>,
    /// Expressions met twice (code written by an earlier pass can repeat
    /// one): what is true of one place may not be of the other.
    twice: HashSet<usize>,
    given: HashSet<usize>,
}

/// The `send`s in `f` that may take their variable's value, and the variables
/// that may be moved to another one (`var out = xs`), by expression.
pub fn given_away(chk: &Checked, f: &Func) -> HashSet<usize> {
    let mut m = Moves {
        chk,
        scopes: vec![HashMap::new()],
        declared: 0,
        means: HashMap::new(),
        inside: HashMap::new(),
        twice: HashSet::new(),
        given: HashSet::new(),
    };
    for p in &f.params {
        m.declare(&p.name);
    }
    let mut seen = HashSet::new();
    m.name_block(&f.body, &mut seen);
    m.block(&f.body, Reads::new());
    let twice = std::mem::take(&mut m.twice);
    m.given.retain(|id| !twice.contains(id));
    m.given
}

impl Moves<'_> {
    // ------------------------------------------------ which variable is which

    fn declare(&mut self, name: &str) {
        let scope = self.scopes.last_mut().expect("a scope is open");
        scope.insert(name.to_string(), self.declared);
        self.declared += 1;
    }

    fn name_block(&mut self, b: &Block, seen: &mut HashSet<usize>) {
        let from = self.declared;
        self.scopes.push(HashMap::new());
        for s in b {
            match &s.kind {
                StmtKind::Let { name, value, .. } => {
                    self.name_expr(value, seen);
                    self.declare(name);
                }
                StmtKind::Assign { target, value } => {
                    self.name_expr(target, seen);
                    self.name_expr(value, seen);
                }
                StmtKind::While { cond, body } => {
                    self.name_expr(cond, seen);
                    let from = self.declared;
                    self.name_block(body, seen);
                    self.inside.insert(body, (from, self.declared));
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    match iter {
                        ForIter::List(x) => self.name_expr(x, seen),
                        ForIter::Range(a, z) => {
                            self.name_expr(a, seen);
                            self.name_expr(z, seen);
                        }
                    }
                    let from = self.declared;
                    self.scopes.push(HashMap::new());
                    self.declare(var);
                    self.name_block(body, seen);
                    self.scopes.pop();
                    self.inside.insert(body, (from, self.declared));
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    self.name_expr(e, seen)
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        self.scopes.pop();
        self.inside.insert(b, (from, self.declared));
    }

    fn name_expr(&mut self, e: &Expr, seen: &mut HashSet<usize>) {
        if !seen.insert(e.id) {
            self.twice.insert(e.id);
        }
        if let ExprKind::Var(n) = &e.kind {
            if let Some(&d) = self.scopes.iter().rev().find_map(|s| s.get(n)) {
                self.means.insert(e.id, d);
            }
        }
        if let ExprKind::Match { scrut, arms } = &e.kind {
            self.name_expr(scrut, seen);
            for a in arms {
                let from = self.declared;
                self.scopes.push(HashMap::new());
                for n in a.pat.binds() {
                    self.declare(n);
                }
                self.name_block(&a.body, seen);
                self.scopes.pop();
                self.inside.insert(&a.body, (from, self.declared));
            }
            return;
        }
        let me = std::cell::RefCell::new((self, seen));
        each_child(
            e,
            &mut |x| {
                let (m, seen) = &mut *me.borrow_mut();
                m.name_expr(x, seen);
            },
            &mut |b| {
                let (m, seen) = &mut *me.borrow_mut();
                m.name_block(b, seen);
            },
        );
    }

    // ------------------------------------------------ what is read, and when

    /// What `e` reads of the variables outside it. Those declared inside it
    /// are nobody else's: with them, each step of a chain of 20,000 `catch`
    /// carried the variables of all the others, 3 GB in all.
    fn reads(&self, e: &Expr, out: &mut Reads) {
        self.reads_below(e, usize::MAX, out);
    }

    fn block_reads(&self, b: &Block, out: &mut Reads) {
        self.block_reads_below(b, usize::MAX, out);
    }

    /// Only the declarations before `limit`: those from it on are made in
    /// the piece of code that's being looked at.
    fn reads_below(&self, e: &Expr, limit: usize, out: &mut Reads) {
        if let Some(&d) = self.means.get(&e.id).filter(|d| **d < limit) {
            out.insert(d);
        }
        let cell = std::cell::RefCell::new(out);
        each_child(
            e,
            &mut |x| self.reads_below(x, limit, &mut cell.borrow_mut()),
            &mut |b| self.block_reads_below(b, limit, &mut cell.borrow_mut()),
        );
    }

    fn block_reads_below(&self, b: &Block, limit: usize, out: &mut Reads) {
        // What a block declares comes after all that it can see.
        let limit = limit.min(self.inside[&(b as *const Block)].0);
        for s in b {
            match &s.kind {
                StmtKind::Let { value, .. } => self.reads_below(value, limit, out),
                StmtKind::Assign { target, value } => {
                    self.reads_below(target, limit, out);
                    self.reads_below(value, limit, out);
                }
                StmtKind::While { cond, body } => {
                    self.reads_below(cond, limit, out);
                    self.block_reads_below(body, limit, out);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::List(x) => self.reads_below(x, limit, out),
                        ForIter::Range(a, z) => {
                            self.reads_below(a, limit, out);
                            self.reads_below(z, limit, out);
                        }
                    }
                    self.block_reads_below(body, limit, out);
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    self.reads_below(e, limit, out)
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    /// From the end to the start: `after` is what is read once the block is
    /// over; the answer, what is read from its start on, of the variables
    /// outside it.
    fn block(&mut self, b: &Block, after: Reads) -> Reads {
        let mut later = after;
        for s in b.iter().rev() {
            match &s.kind {
                StmtKind::Let { value, .. } => {
                    self.moved(value, &later);
                    later = self.expr(value, later);
                }
                StmtKind::Expr(e) | StmtKind::Return(Some(e)) => later = self.expr(e, later),
                StmtKind::Assign { target, value } => {
                    self.reads(target, &mut later);
                    self.moved(value, &later);
                    later = self.expr(value, later);
                }
                StmtKind::While { cond, body } => {
                    self.round(body, &mut later);
                    self.reads(cond, &mut later);
                    self.block(body, later.clone());
                }
                StmtKind::For { iter, body, .. } => {
                    self.round(body, &mut later);
                    self.block(body, later.clone());
                    match iter {
                        ForIter::List(x) => later = self.expr(x, later),
                        ForIter::Range(a, z) => {
                            self.reads(a, &mut later);
                            self.reads(z, &mut later);
                        }
                    }
                }
                StmtKind::Spawn(e) => self.reads(e, &mut later),
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
        let (from, to) = self.inside[&(b as *const Block)];
        if from < to {
            later.retain(|d| !(from..to).contains(d));
        }
        later
    }

    /// `value` is what a variable, or a place, gets as it is.
    fn moved(&mut self, value: &Expr, later: &Reads) {
        if !crate::check::is_ref(&self.chk.types[value.id]) {
            return;
        }
        if self
            .means
            .get(&value.id)
            .is_some_and(|d| !later.contains(d))
        {
            self.given.insert(value.id);
        }
    }

    /// Adds what the next round of a loop reads of the variables outside it.
    fn round(&self, body: &Block, later: &mut Reads) {
        self.block_reads(body, later);
    }

    fn expr(&mut self, e: &Expr, after: Reads) -> Reads {
        match &e.kind {
            ExprKind::If { cond, then, els } => {
                let mut start = self.block(then, after.clone());
                start.extend(match els {
                    Some(b) => self.block(b, after),
                    None => after,
                });
                self.expr(cond, start)
            }
            ExprKind::Match { scrut, arms } => {
                let mut start = after.clone();
                for a in arms {
                    start.extend(self.block(&a.body, after.clone()));
                }
                self.expr(scrut, start)
            }
            ExprKind::Method { recv, args, .. }
                if matches!(
                    self.chk.callees[e.id],
                    Some(Callee::ChanSend | Callee::ChanSendWithin)
                ) =>
            {
                let mut later = after;
                self.reads(recv, &mut later);
                if let Some(d) = self.means.get(&args[0].value.id) {
                    if !later.contains(d) {
                        self.given.insert(e.id);
                    }
                }
                self.reads(&args[0].value, &mut later);
                if let Some(limit) = args.get(1) {
                    self.reads(&limit.value, &mut later); // before it's sent
                }
                later
            }
            _ => {
                let mut all = after;
                self.reads(e, &mut all);
                let me = std::cell::RefCell::new(self);
                each_child(
                    e,
                    &mut |x| {
                        me.borrow_mut().expr(x, all.clone());
                    },
                    &mut |b| {
                        me.borrow_mut().block(b, all.clone());
                    },
                );
                all
            }
        }
    }
}

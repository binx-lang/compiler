//! What a calculation may do.
//!
//! - **It ends at the end of its line.** Over several lines it needs
//!   parentheses: `let t = price` and `- discount` below it are two lines of
//!   code, and nobody would be told that the discount is lost. The parser
//!   finds the operators at the end of a line (`Module::split_calcs`);
//!   `binx check --fix` writes the parentheses.
//! - **Inside it, you only calculate.** `stock + (if sold { stock = 3 ... })`
//!   depends on which side is read first, and `100 + (match x { none ->
//!   continue ... })` leaves a sum half done. Changing a variable from outside
//!   and leaving (`break`, `continue`, `return`) are for a line of their own,
//!   or an `if`, `match` or `catch` that is the whole value.
//!
//! - **Its result goes somewhere.** `price * 2` on a line of its own is a
//!   mistake (`Checked::nowhere`, found where the types are: check.rs).

use crate::ast::*;
use crate::check::{Callee, Checked, Fix, Unused};
use crate::diag::{Diag, Span};
use crate::parser::ON_SEVERAL_LINES;

/// The calculations of `m` that go on over several lines without parentheses.
pub fn split(m: &Module, module: &str) -> Vec<Unused> {
    m.split_calcs
        .iter()
        .map(|c| Unused {
            module: module.to_string(),
            diag: Diag::new(
                "this calculation goes on to the next line without parentheses",
                c.ops[0].0,
            )
            .help(format!(
                "{ON_SEVERAL_LINES} (`binx check --fix` can do this)"
            )),
            fix: Fix::Wrap(c.clone()),
        })
        .collect()
}

/// A calculation whose result goes nowhere, or that does something besides
/// calculating. After the first `check::check`, which knows the types and what
/// each method call is.
pub fn check(prog: &Program, checked: &Checked) -> R {
    if let Some(d) = checked.nowhere.iter().min_by_key(|d| d.span.start) {
        return Err(d.clone());
    }
    for f in &prog.funcs {
        Walk::new(checked).block(&f.body)?;
    }
    for t in &prog.types {
        let cases = t.cases.iter().flatten().flat_map(|c| &c.fields);
        let fields = t.fields.iter().chain(cases);
        for d in fields.filter_map(|f| f.default.as_ref()) {
            Walk::new(checked).whole(d)?;
        }
    }
    Ok(())
}

/// A calculation around the code being looked at.
struct Around {
    /// `None`: any change or exit is refused. `total += match p { ... }` has
    /// read `total` and nothing else: only `total` can't change.
    only: Option<String>,
    /// Variables declared inside it: its own business.
    names: Vec<String>,
    /// Loops inside it that are open here.
    loops: usize,
}

/// Around this code, innermost last; a closure's body starts with none.
struct Walk<'a> {
    around: Vec<Around>,
    checked: &'a Checked,
}

type R = Result<(), Diag>;

impl<'a> Walk<'a> {
    fn new(checked: &'a Checked) -> Self {
        Walk {
            around: Vec::new(),
            checked,
        }
    }

    fn block(&mut self, b: &Block) -> R {
        let names = self.around.last().map(|a| a.names.len());
        for s in b {
            self.stmt(s)?;
        }
        if let (Some(a), Some(n)) = (self.around.last_mut(), names) {
            a.names.truncate(n);
        }
        Ok(())
    }

    fn declare(&mut self, name: &str) {
        if let Some(a) = self.around.last_mut() {
            a.names.push(name.to_string());
        }
    }

    /// Runs `f` with `names` declared.
    fn with(&mut self, names: &[String], f: impl FnOnce(&mut Self) -> R) -> R {
        let n = self.around.last().map(|a| a.names.len());
        names.iter().for_each(|x| self.declare(x));
        f(self)?;
        if let (Some(a), Some(n)) = (self.around.last_mut(), n) {
            a.names.truncate(n);
        }
        Ok(())
    }

    fn in_loop(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        if let Some(a) = self.around.last_mut() {
            a.loops += 1;
        }
        f(self)?;
        if let Some(a) = self.around.last_mut() {
            a.loops -= 1;
        }
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt) -> R {
        match &s.kind {
            StmtKind::Let { value: e, .. }
            | StmtKind::Assign { value: e, .. }
            | StmtKind::Return(Some(e))
            | StmtKind::Expr(e)
            | StmtKind::Spawn(e)
            | StmtKind::While { cond: e, .. }
            | StmtKind::For {
                iter: ForIter::List(e),
                ..
            } => self.edits(e, s.span)?,
            _ => {}
        }
        match &s.kind {
            StmtKind::Let { name, value, .. } => {
                self.whole(value)?;
                self.declare(name);
                Ok(())
            }
            StmtKind::Assign { target, value } => {
                let name = as_place(target).map(|p| p.root.to_string());
                if let Some(n) = &name {
                    self.changes(n, s.span)?;
                }
                match &value.kind {
                    // `total += value`, written by the parser as
                    // `total = total + value`, both from the same text.
                    ExprKind::Binary(_, l, r) if l.span == target.span => {
                        self.inside(name, |w| w.whole(r))
                    }
                    _ => self.whole(value),
                }
            }
            StmtKind::While { cond, body } => {
                self.whole(cond)?;
                self.in_loop(|w| w.block(body))
            }
            StmtKind::For {
                var, iter, body, ..
            } => {
                match iter {
                    ForIter::Range(a, b) => {
                        self.whole(a)?;
                        self.whole(b)?;
                    }
                    ForIter::List(l) => self.whole(l)?,
                }
                self.with(std::slice::from_ref(var), |w| w.in_loop(|w| w.block(body)))
            }
            StmtKind::Break => self.leaves("break", true, s.span),
            StmtKind::Continue => self.leaves("continue", true, s.span),
            StmtKind::Return(v) => {
                if let Some(v) = v {
                    self.whole(v)?;
                }
                self.leaves("return", false, s.span)
            }
            StmtKind::Expr(e) => self.whole(e),
            StmtKind::Spawn(e) => self.whole(e),
        }
    }

    /// `xs.push(1)`, `m.remove(k)`, `xs.pop()` and a `var fn` change what
    /// they're called on, wherever they are in the statement. (Its blocks
    /// have statements of their own.)
    fn edits(&self, e: &Expr, span: Span) -> R {
        if let ExprKind::Method { recv, .. } = &e.kind {
            let changes = match self.checked.callees[e.id] {
                Some(Callee::Push | Callee::MapRemove | Callee::ListSortWith) => true,
                Some(Callee::ListTool(i)) => crate::check::LIST_TOOLS[i].edits,
                _ => false,
            };
            if changes || self.checked.var_calls.contains(&e.id) {
                if let Some(p) = as_place(recv) {
                    self.changes(p.root, span)?;
                }
            }
        }
        // These two become other expressions once this pass is done. A
        // closure's body can't change what's outside it.
        match &e.kind {
            ExprKind::Catch { value, .. } => return self.edits(value, span),
            ExprKind::Closure { .. } => return Ok(()),
            _ => {}
        }
        let mut out = Ok(());
        crate::codegen::each_child(
            e,
            &mut |x| {
                if out.is_ok() {
                    out = self.edits(x, span);
                }
            },
            &mut |_| {},
        );
        out
    }

    /// `name = ...`: refused when a calculation around it began before the
    /// variable's declaration.
    fn changes(&self, name: &str, span: Span) -> R {
        for a in self.around.iter().rev() {
            if a.names.iter().any(|n| n == name) {
                return Ok(());
            }
            if a.only.as_deref().is_none_or(|o| o == name) {
                return Err(Diag::new(
                    format!("this changes `{name}` in the middle of a calculation"),
                    span,
                )
                .help(format!(
                    "a calculation reads its values from left to right, so its result would depend on where `{name}` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`"
                )));
            }
        }
        Ok(())
    }

    fn leaves(&self, word: &str, a_loop: bool, span: Span) -> R {
        for a in self.around.iter().rev() {
            if a_loop && a.loops > 0 {
                return Ok(());
            }
            if a.only.is_none() {
                return Err(Diag::new(
                    format!("`{word}` in the middle of a calculation"),
                    span,
                )
                .help(format!(
                    "the calculation would be left half done: store this value first, `let value = match ... {{ ... -> {word} }}`, then calculate with `value`"
                )));
            }
        }
        Ok(())
    }

    fn inside(&mut self, only: Option<String>, f: impl FnOnce(&mut Self) -> R) -> R {
        self.around.push(Around {
            only,
            names: Vec::new(),
            loops: 0,
        });
        f(self)?;
        self.around.pop();
        Ok(())
    }

    /// One value among others.
    fn part(&mut self, e: &Expr) -> R {
        self.inside(None, |w| w.whole(e))
    }

    /// A value that isn't a piece of a larger one.
    fn whole(&mut self, e: &Expr) -> R {
        match &e.kind {
            ExprKind::If { cond, then, els } => {
                self.whole(cond)?;
                self.block(then)?;
                els.as_ref().map_or(Ok(()), |b| self.block(b))
            }
            ExprKind::Match { scrut, arms } => {
                self.whole(scrut)?;
                for a in arms {
                    self.with(a.pat.binds(), |w| w.block(&a.body))?;
                }
                Ok(())
            }
            ExprKind::Catch {
                value, bind, body, ..
            } => {
                self.whole(value)?;
                let bind: Vec<String> = bind.iter().map(|(n, _)| n.clone()).collect();
                self.with(&bind, |w| w.block(body))
            }
            ExprKind::Try(x) | ExprKind::AsFunc(x, _) | ExprKind::Spawn(x) => self.whole(x),
            ExprKind::Coalesce(a, b) | ExprKind::Elvis(a, b) => {
                self.whole(a)?;
                self.whole(b)
            }
            ExprKind::Closure { body, .. } => Walk::new(self.checked).block(body),
            ExprKind::Binary(_, a, b) | ExprKind::Index { base: a, index: b } => {
                self.part(a)?;
                self.part(b)
            }
            ExprKind::Unary(_, x) | ExprKind::Field { base: x, .. } => self.part(x),
            ExprKind::Call { args, .. } => args.iter().try_for_each(|a| self.part(&a.value)),
            ExprKind::Method { recv, args, .. } => {
                self.part(recv)?;
                args.iter().try_for_each(|a| self.part(&a.value))
            }
            ExprKind::List(items) => items.iter().try_for_each(|x| self.part(x)),
            ExprKind::Map(entries) => entries.iter().try_for_each(|(k, v)| {
                self.part(k)?;
                self.part(v)
            }),
            ExprKind::Interp(parts) => parts.iter().try_for_each(|p| match p {
                InterpPart::Expr(x) => self.part(x),
                InterpPart::Lit(_) => Ok(()),
            }),
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_)
            | ExprKind::CodeAddr(_) => Ok(()),
        }
    }
}

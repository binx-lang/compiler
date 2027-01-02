//! Enum cases known when the program compiles.
//!
//! `inflect.language("pt-BR")` reaches a `match` with an arm for every
//! language, and each arm brings its words into the program. When every call
//! that `main` can reach gives that parameter one of a few cases written in
//! the code, the other arms never run: they're left out here, before the
//! functions nobody calls are (`reachable_only` in main.rs).
//!
//! How it works: from `main`, follow the calls. Each parameter has the cases
//! that can arrive in it: a case written in the call, those of the caller's
//! own parameter handed on, or anything at all. A `match` on a parameter is
//! followed only into the arms its cases take. When a parameter gains a case,
//! its function is followed again, until nothing changes. A function used as
//! a value may be called with anything.
//!
//! Only for the program as it's compiled, after every check: errors, editors
//! and coverage still see all the arms.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type};

/// The cases (indexes into `Checked::structs`) a parameter can hold; `None`
/// is anything.
type Cases = Option<BTreeSet<usize>>;

/// Leaves out the arms no call can reach.
pub fn cases(prog: &mut Program, chk: &Checked) {
    let main = |f: &Func| f.module.is_empty() && f.name == "main";
    let Some(main) = prog.funcs.iter().position(main) else {
        return;
    };
    let follow = Follow {
        chk,
        by_sym: prog
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (symbol(&f.module, &f.name, f.is_extern), i))
            .collect(),
        prog,
    };
    let held = follow.all(main);
    // Each function by itself: `colors.map(name)` has a copy of `name` in its loop, with the
    // same ids, where any color can come.
    for (func, held) in prog.funcs.iter_mut().zip(held) {
        let Some(held) = held else { continue };
        let mut gone: HashMap<usize, Vec<bool>> = HashMap::new();
        each_expr(&func.body, &mut |e| {
            if let Some(dead) = dead_arms(chk, &held, e) {
                gone.insert(e.id, dead);
            }
        });
        if gone.is_empty() {
            continue;
        }
        each_expr_in_mut(&mut func.body, &mut |e| {
            if let (Some(dead), ExprKind::Match { arms, .. }) = (gone.get(&e.id), &mut e.kind) {
                let mut i = 0;
                arms.retain(|_| {
                    i += 1;
                    !dead[i - 1]
                });
            }
        });
    }
}

/// What a function's parameters can hold, by name. One that isn't here can
/// hold anything.
type Held = HashMap<String, BTreeSet<usize>>;

struct Follow<'a> {
    prog: &'a Program,
    chk: &'a Checked,
    by_sym: HashMap<String, usize>,
}

impl Follow<'_> {
    /// For each function `main` reaches, what its parameters can hold.
    fn all(&self, main: usize) -> Vec<Option<Held>> {
        let funcs = &self.prog.funcs;
        let mut params: Vec<Option<Vec<Cases>>> = vec![None; funcs.len()];
        params[main] = Some(vec![None; funcs[main].params.len()]);
        let mut todo = vec![main];
        while let Some(i) = todo.pop() {
            let held = self.held(i, params[i].as_ref().expect("reached"));
            for (sym, given) in self.calls(i, &held) {
                let Some(&j) = self.by_sym.get(&sym) else {
                    continue;
                };
                let n = funcs[j].params.len();
                let given = given.filter(|g| g.len() == n).unwrap_or(vec![None; n]);
                let changed = match &mut params[j] {
                    Some(before) => {
                        // Every one of them, not only up to the first.
                        let mut changed = false;
                        for (b, g) in before.iter_mut().zip(given) {
                            changed |= join(b, g);
                        }
                        changed
                    }
                    new => {
                        *new = Some(given);
                        true
                    }
                };
                if changed && !todo.contains(&j) {
                    todo.push(j);
                }
            }
        }
        let held = |(i, p): (usize, &Option<Vec<Cases>>)| p.as_ref().map(|p| self.held(i, p));
        params.iter().enumerate().map(held).collect()
    }

    fn held(&self, i: usize, params: &[Cases]) -> Held {
        let f = &self.prog.funcs[i];
        let mut held = Held::new();
        // A `var fn` changes its `self`.
        if f.method.as_ref().is_some_and(|m| m.var) || params.iter().all(|p| p.is_none()) {
            return held;
        }
        for (p, cases) in f.params.iter().zip(params) {
            if let Some(cases) = cases {
                held.insert(p.name.clone(), cases.clone());
            }
        }
        // A name that also means something else in the body: not followed.
        for name in renamed(&f.body) {
            held.remove(&name);
        }
        held
    }

    /// The functions this one calls or names, with what each call gives (`None`:
    /// anything).
    fn calls(&self, i: usize, held: &Held) -> Vec<(String, Option<Vec<Cases>>)> {
        let mut found = Vec::new();
        let mut skip: HashSet<usize> = HashSet::new();
        each_expr(&self.prog.funcs[i].body, &mut |e| {
            // Outermost first: a dead arm is met before what's in it.
            if skip.contains(&e.id) {
                return;
            }
            if let (Some(dead), ExprKind::Match { arms, .. }) =
                (dead_arms(self.chk, held, e), &e.kind)
            {
                for (arm, _) in arms.iter().zip(&dead).filter(|(_, dead)| **dead) {
                    each_expr(&arm.body, &mut |x| {
                        skip.insert(x.id);
                    });
                }
            }
            if let Some(Some(sym)) = self.chk.fnrefs.get(e.id) {
                found.push((sym.clone(), None));
            }
            match self.chk.callees.get(e.id) {
                Some(Some(Callee::Func { sym, ufcs, .. })) => {
                    let given = |x: &Expr| self.given(x, held);
                    let given = match &e.kind {
                        ExprKind::Call { args, .. } => {
                            Some(args.iter().map(|a| given(&a.value)).collect())
                        }
                        ExprKind::Method { recv, args, .. } => {
                            let me = ufcs.then(|| given(recv));
                            let rest = args.iter().map(|a| given(&a.value));
                            Some(me.into_iter().chain(rest).collect())
                        }
                        _ => None,
                    };
                    found.push((sym.clone(), given));
                }
                // The default values of the type it reads.
                Some(Some(Callee::JsonDecode(defaults))) => {
                    found.extend(defaults.iter().map(|d| (d.sym.clone(), None)));
                }
                _ => {}
            }
        });
        found
    }

    /// The cases an argument can be.
    fn given(&self, x: &Expr, held: &Held) -> Cases {
        if let ExprKind::Var(name) = &x.kind {
            return held.get(name).cloned();
        }
        match self.chk.callees.get(x.id) {
            Some(Some(Callee::Ctor(sid))) if self.chk.structs[*sid].case_of.is_some() => {
                Some(BTreeSet::from([*sid]))
            }
            _ => None,
        }
    }
}

/// Adds what another call gives; says whether that's something new.
fn join(before: &mut Cases, given: Cases) -> bool {
    match (&mut *before, given) {
        (None, _) => false,
        (Some(_), None) => {
            *before = None;
            true
        }
        (Some(b), Some(g)) => {
            let n = b.len();
            b.extend(g);
            b.len() > n
        }
    }
}

/// For a `match` on a parameter whose cases are known: which arms never run.
/// Nothing when all of them can.
fn dead_arms(chk: &Checked, held: &Held, e: &Expr) -> Option<Vec<bool>> {
    let ExprKind::Match { scrut, arms } = &e.kind else {
        return None;
    };
    let ExprKind::Var(name) = &scrut.kind else {
        return None;
    };
    let Some(Type::Enum(eid)) = chk.types.get(scrut.id) else {
        return None;
    };
    let mut left = held.get(name)?.clone();
    let of_it = |s: &usize| chk.structs[*s].case_of.is_some_and(|(of, _)| of == *eid);
    if left.is_empty() || !left.iter().all(of_it) {
        return None;
    }
    let mut dead = Vec::new();
    for arm in arms {
        match &arm.pat {
            Pattern::Case(case, _) => {
                let n = left.len();
                left.retain(|s| chk.structs[*s].name != *case);
                dead.push(left.len() == n);
            }
            // Whatever is left comes here.
            _ => {
                dead.push(left.is_empty());
                left.clear();
            }
        }
    }
    dead.contains(&true).then_some(dead)
}

/// The names a body gives to something: `let`, `for`, patterns, `catch`, and
/// what's assigned to.
fn renamed(body: &Block) -> HashSet<String> {
    // Without what's inside expressions: `each_expr` brings those blocks.
    fn block(b: &Block, names: &mut HashSet<String>) {
        for s in b {
            match &s.kind {
                StmtKind::Let { name, .. } => {
                    names.insert(name.clone());
                }
                StmtKind::Assign { target, .. } => {
                    let mut at = target;
                    while let ExprKind::Field { base, .. } | ExprKind::Index { base, .. } = &at.kind
                    {
                        at = base;
                    }
                    if let ExprKind::Var(name) = &at.kind {
                        names.insert(name.clone());
                    }
                }
                StmtKind::While { body, .. } => block(body, names),
                StmtKind::For { var, body, .. } => {
                    names.insert(var.clone());
                    block(body, names);
                }
                _ => {}
            }
        }
    }
    let mut names = HashSet::new();
    block(body, &mut names);
    each_expr(body, &mut |e| match &e.kind {
        ExprKind::If { then, els, .. } => {
            block(then, &mut names);
            if let Some(els) = els {
                block(els, &mut names);
            }
        }
        ExprKind::Match { arms, .. } => {
            for a in arms {
                names.extend(a.pat.binds().iter().cloned());
                block(&a.body, &mut names);
            }
        }
        ExprKind::Catch { bind, body, .. } => {
            names.extend(bind.iter().map(|(n, _)| n.clone()));
            block(body, &mut names);
        }
        ExprKind::Closure { params, body, .. } => {
            names.extend(params.iter().map(|p| p.name.clone()));
            block(body, &mut names);
        }
        _ => {}
    });
    names
}

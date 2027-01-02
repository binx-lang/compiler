//! List tools and `==` that need code of their own for each type:
//!
//!   xs.sort_by(key)       the runtime sorts, by a list of keys made here
//!   xs.sort_with(before)  a merge sort that calls `before`
//!   xs.map(change), xs.filter(keep)
//!                         a loop that calls the function for each item
//!   for key, value in m   a loop over the keys and the values
//!   xs.contains(v), xs.find(v), a == b
//!                         for types, enums, lists and Maps: compared field
//!                         by field, item by item
//!
//! How it works: after the first check, which knows the types, each such
//! expression becomes a call of a hidden function, `$list3(a, b)`, written
//! here in BinX for the types it needs and shared by every use of them. The
//! program is then checked again, so the interpreter and both code
//! generators see nothing new. (Numbers and text go straight to
//! runtime/list.c: see `check::LIST_TOOLS`.)

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::ast::*;
use crate::check::{order_of, symbol, Callee, Checked, Type, LIST_TOOLS};
use crate::diag::Span;
use crate::lexer::{lex, Tok, Token};

/// Is `name` one of these hidden functions?
pub fn is_hidden(name: &str) -> bool {
    // `$list3`, or `shop.$list3`: `Order$list$0default` is the default of a
    // field somebody called `list`.
    name.match_indices("$list").any(|(i, w)| {
        (i == 0 || name.as_bytes()[i - 1] == b'.')
            && name[i + w.len()..].starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Set while the lines that run are counted (`binx test --coverage`): the
/// functions given to `map`, `filter` and `sort_with` are then called, and not
/// written into the loop, where nobody would see their lines run.
pub static COUNTS_LINES: AtomicBool = AtomicBool::new(false);

/// Rewrites the program; true if anything changed.
pub fn lower(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    let mut made = Made {
        chk,
        names: HashMap::new(),
        funcs: Vec::new(),
        next_id: *next_id,
        module: String::new(),
    };
    let mut changed = false;
    // What the functions given to `sort_with`, `map` and `filter` do.
    let uses = |c: &Option<Callee>| {
        matches!(
            c,
            Some(Callee::ListSortWith | Callee::ListMap | Callee::ListFilter)
        )
    };
    let counted = COUNTS_LINES.load(Ordering::Relaxed);
    let bodies: Bodies = if !counted && chk.callees.iter().any(uses) {
        let of = |f: &Func| {
            let what = Body {
                module: f.module.clone(),
                params: f.params.clone(),
                code: f.body.clone(),
                checks: f.check_attrs(),
            };
            (symbol(&f.module, &f.name, f.is_extern), what)
        };
        prog.funcs.iter().map(of).collect()
    } else {
        HashMap::new()
    };
    for f in &mut prog.funcs {
        made.module.clone_from(&f.module);
        // `rows[pick()].sort_by(...)` names its list twice from here on, so
        // which one it is gets worked out before: `let $at0 = pick()`.
        each_block_mut(&mut f.body, true, &mut |b| made.settle(b));
        // `xs.sort_with(before)` is a line of its own (it gives nothing):
        // `xs = $list1(xs, before)`.
        each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                let StmtKind::Expr(e) = &mut s.kind else {
                    continue;
                };
                if !matches!(chk.callees.get(e.id), Some(Some(Callee::ListSortWith))) {
                    continue;
                }
                let ExprKind::Method { recv, args, .. } = &mut e.kind else {
                    continue;
                };
                let target = (**recv).clone();
                let before = args.remove(0).value;
                let value = made.sort_with(target.clone(), before, &bodies, e.span);
                s.kind = StmtKind::Assign { target, value };
                changed = true;
            }
        });
        each_block_mut(&mut f.body, true, &mut |b| changed |= made.pairs(b));
        each_expr_in_mut(&mut f.body, &mut |e| {
            changed |= made.rewrite(e, &bodies);
        });
    }
    *next_id = made.next_id;
    prog.funcs.append(&mut made.funcs);
    changed
}

/// `let name = value`.
fn hidden(name: String, span: Span, value: Expr) -> Stmt {
    let kind = StmtKind::Let {
        name,
        name_span: span,
        mutable: false,
        ty: None,
        value,
    };
    Stmt { kind, span }
}

struct Made<'a> {
    chk: &'a Checked,
    /// What each hidden function does, and its name.
    names: HashMap<(String, Vec<Type>), String>,
    funcs: Vec<Func>,
    next_id: usize,
    /// Of the code being translated.
    module: String,
}

impl Made<'_> {
    /// `for key, value in m`, as the parser left it: a loop by number over
    /// the list of its keys and the list of its values.
    fn pairs(&mut self, b: &mut Block) -> bool {
        let mut changed = false;
        let mut at = 0;
        while at + 1 < b.len() {
            at += 1;
            let StmtKind::Let { name, value, .. } = &b[at - 1].kind else {
                continue;
            };
            let is_map = matches!(self.chk.types.get(value.id), Some(Type::Map(..)));
            if !name.starts_with(PAIRS) || !is_map {
                continue;
            }
            let (pairs, span) = (name.clone(), value.span);
            let (keys, values) = (format!("{pairs}k"), format!("{pairs}v"));
            let read = |me: &mut Self, list: &str| {
                let base = Box::new(me.expr(ExprKind::Var(list.into()), span));
                let index = Box::new(me.expr(ExprKind::Var(format!("{pairs}n")), span));
                me.expr(ExprKind::Index { base, index }, span)
            };
            let all = |me: &mut Self, list: &str, of: &str| {
                let recv = me.expr(ExprKind::Var(pairs.clone()), span);
                let value = me.method(recv, of, span);
                hidden(list.into(), span, value)
            };
            let (key, value) = (read(self, &keys), read(self, &values));
            let list = self.expr(ExprKind::Var(keys.clone()), span);
            let len = self.method(list, "len", span);
            let StmtKind::For {
                var,
                var_span,
                iter: ForIter::Range(_, end),
                body,
            } = &mut b[at].kind
            else {
                unreachable!("the parser puts the loop right after its list")
            };
            // `for key, _ in m` has no `let` for the value.
            let mut uses_value = false;
            if let Some(Stmt {
                kind: StmtKind::Let { value: v, .. },
                ..
            }) = body.first_mut()
            {
                if matches!(&v.kind, ExprKind::Index { base, .. } if matches!(&base.kind, ExprKind::Var(n) if *n == pairs))
                {
                    *v = value;
                    uses_value = true;
                }
            }
            let key_name = std::mem::replace(var, format!("{pairs}n"));
            body.insert(0, hidden(key_name, *var_span, key));
            *end = len;
            let mut lists = vec![all(self, &keys, "keys")];
            if uses_value {
                lists.push(all(self, &values, "values"));
            }
            b.splice(at..at, lists);
            changed = true;
        }
        changed
    }

    /// For the sorts that are given a function: every index of their list
    /// that isn't a number or a name, put in a variable of its own.
    fn settle(&mut self, b: &mut Block) {
        let mut at = 0;
        while at < b.len() {
            let mut before = Vec::new();
            if let StmtKind::Expr(Expr {
                kind: ExprKind::Method { recv, name, .. },
                ..
            }) = &mut b[at].kind
            {
                let list = matches!(self.chk.types.get(recv.id), Some(Type::List(_)));
                if list && matches!(name.as_str(), "sort_by" | "sort_with") {
                    self.settle_place(recv, &mut before);
                }
            }
            let n = before.len();
            b.splice(at..at, before);
            at += n + 1;
        }
    }

    fn settle_place(&mut self, place: &mut Expr, before: &mut Block) {
        match &mut place.kind {
            ExprKind::Field { base, .. } => self.settle_place(base, before),
            ExprKind::Index { base, index } => {
                self.settle_place(base, before);
                if !matches!(index.kind, ExprKind::Var(_) | ExprKind::Int(_)) {
                    let name = format!("$at{}", self.next_id);
                    let span = index.span;
                    let read = self.expr(ExprKind::Var(name.clone()), span);
                    let value = std::mem::replace(&mut **index, read);
                    before.push(hidden(name, span, value));
                }
            }
            _ => {}
        }
    }

    fn expr(&mut self, kind: ExprKind, span: Span) -> Expr {
        Expr {
            id: self.id(),
            kind,
            span,
        }
    }

    fn method(&mut self, recv: Expr, name: &str, span: Span) -> Expr {
        let kind = ExprKind::Method {
            recv: Box::new(recv),
            name: name.into(),
            name_span: span,
            args: Vec::new(),
        };
        self.expr(kind, span)
    }

    fn rewrite(&mut self, e: &mut Expr, bodies: &Bodies) -> bool {
        let span = e.span;
        if let Some(t) = self.chk.deep_eqs.get(&e.id) {
            let ExprKind::Binary(op, l, r) = std::mem::replace(&mut e.kind, ExprKind::None) else {
                unreachable!("a comparison")
            };
            if self.by_case(t, &l, &r) {
                let case = |x: Box<Expr>, id: usize| Expr {
                    id,
                    span: x.span,
                    kind: ExprKind::Unary(UnOp::Case, x),
                };
                let (l, r) = (case(l, self.id()), case(r, self.id()));
                e.kind = ExprKind::Binary(op, Box::new(l), Box::new(r));
                e.id = self.id();
                return true;
            }
            let name = self.equal(t, span);
            let call = self.call(name, vec![*l, *r], span);
            e.kind = if op == BinOp::Ne {
                ExprKind::Unary(UnOp::Not, Box::new(call))
            } else {
                call.kind
            };
            e.id = self.id();
            return true;
        }
        if let Some(Some(which @ (Callee::ListMap | Callee::ListFilter))) =
            self.chk.callees.get(e.id)
        {
            let keeps = matches!(which, Callee::ListFilter);
            let ExprKind::Method { recv, args, .. } = &mut e.kind else {
                return false;
            };
            let types = [
                self.chk.types[recv.id].clone(),
                self.chk.types[args[0].value.id].clone(),
                self.chk.types[e.id].clone(),
            ];
            let (xs, f) = ((**recv).clone(), args.remove(0).value);
            // `let ys = xs.map(may_fail)`: its failure goes up by itself. Said
            // here, since the checker knows the call by the id it had.
            let passes = self.chk.auto_try.contains(&e.id);
            let call = match self.each_inside(keeps, &types, &xs, &f, bodies, span) {
                Some(call) => call,
                None => {
                    let name = self.each(keeps, types, span);
                    self.call(name, vec![xs, f], span)
                }
            };
            e.kind = if passes {
                ExprKind::Try(Box::new(call))
            } else {
                call.kind
            };
            e.id = self.id();
            return true;
        }
        let Some(Some(Callee::ListTool(i))) = self.chk.callees.get(e.id) else {
            return false;
        };
        let ExprKind::Method {
            recv, name, args, ..
        } = &mut e.kind
        else {
            return false;
        };
        let list = self.chk.types[recv.id].clone();
        let Type::List(item) = &list else {
            return false;
        };
        let tool = LIST_TOOLS[*i].name;
        if name == "sort_by" {
            let key = self.chk.types[args[0].value.id].clone();
            let keys = self.keys(&list, &key, span);
            let given = vec![(**recv).clone(), args.remove(0).value];
            let value = self.call(keys, given, span);
            args.push(Arg { name: None, value });
            *name = tool.to_string();
            return true;
        }
        let simple = order_of(item).is_some() || **item == Type::Bool;
        if simple || !matches!(tool, "contains" | "find") {
            return false;
        }
        let name = self.search(tool, &list, item, span);
        let given = vec![(**recv).clone(), args.remove(0).value];
        e.kind = self.call(name, given, span).kind;
        e.id = self.id();
        true
    }

    /// Are two values of `t` equal as soon as they are the same case? So it
    /// is when no case holds anything, or when one side names a case that
    /// doesn't: `order.status == Paid`.
    fn by_case(&self, t: &Type, l: &Expr, r: &Expr) -> bool {
        let Type::Enum(eid) = t else {
            return false;
        };
        let bare = |sid: usize| {
            let case = &self.chk.structs[sid];
            case.fields.is_empty() && case.same.is_none()
        };
        let names = |x: &Expr| matches!(self.chk.callees.get(x.id), Some(Some(Callee::Ctor(sid))) if bare(*sid));
        self.chk.enums[*eid].cases.iter().all(|&sid| bare(sid)) || names(l) || names(r)
    }

    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id - 1
    }

    fn call(&mut self, name: String, args: Vec<Expr>, span: Span) -> Expr {
        Expr {
            id: self.id(),
            kind: ExprKind::Call {
                name,
                name_span: span,
                args: args
                    .into_iter()
                    .map(|value| Arg { name: None, value })
                    .collect(),
            },
            span,
        }
    }

    /// The name of the function that does `what` for `types`, and whether
    /// it's new (its code must be added).
    fn name(&mut self, what: &str, types: &[Type]) -> (String, bool) {
        let n = self.names.len();
        let key = (what.to_string(), types.to_vec());
        if let Some(known) = self.names.get(&key) {
            return (known.clone(), false);
        }
        let name = format!("$list{n}");
        self.names.insert(key, name.clone());
        (name, true)
    }

    // ------------------------------------------------------------ equality

    /// The function that says if two values of `t` are equal.
    fn equal(&mut self, t: &Type, span: Span) -> String {
        let (name, new) = self.name("equal", std::slice::from_ref(t));
        if !new {
            return name;
        }
        let body = match t {
            Type::Opt(x) => {
                let same = self.same(x, "x", "y", span);
                format!(
                    "match a {{
                       some(x) -> match b {{ some(y) -> {same}\n none -> false }}
                       none -> match b {{ some(_) -> false\n none -> true }}
                     }}"
                )
            }
            Type::List(x) => {
                let same = self.same(x, "a[i]", "b[i]", span);
                format!(
                    "let n = a.len()
                     if n != b.len() {{ return false }}
                     for i in 0..n {{ if not ({same}) {{ return false }} }}
                     true"
                )
            }
            Type::Map(_, v) => {
                // `m[k]` is an optional, as the value may be missing.
                let read = match &**v {
                    Type::Opt(_) => (**v).clone(),
                    _ => Type::Opt(v.clone()),
                };
                let same = self.same(&read, "a[k]", "b[k]", span);
                format!(
                    "if a.len() != b.len() {{ return false }}
                     for k in a.keys() {{ if not b.has(k) or not ({same}) {{ return false }} }}
                     true"
                )
            }
            Type::Struct(sid) => {
                let sid = *sid;
                self.same_fields(sid, "a", "b", span)
            }
            // An interface that no type implements: there's no value to compare.
            Type::Enum(eid) if self.chk.enums[*eid].cases.is_empty() => "true".to_string(),
            Type::Enum(eid) => {
                let cases = self.chk.enums[*eid].cases.clone();
                let mut code = "match a {\n".to_string();
                for sid in &cases {
                    let case = &self.chk.structs[*sid];
                    let fields = case.fields.clone();
                    let bare = format!("{CASE}{sid}");
                    let names = |v: char| -> String {
                        let list: Vec<String> =
                            (0..fields.len()).map(|i| format!("{v}{i}")).collect();
                        if list.is_empty() {
                            String::new()
                        } else {
                            format!("({})", list.join(", "))
                        }
                    };
                    let mut same = Vec::new();
                    for (i, (_, ft)) in fields.iter().enumerate() {
                        same.push(self.same(ft, &format!("x{i}"), &format!("y{i}"), span));
                    }
                    let same = if same.is_empty() {
                        "true".to_string()
                    } else {
                        same.join(" and ")
                    };
                    let other = if cases.len() > 1 { "\n _ -> false" } else { "" };
                    code.push_str(&format!(
                        "{bare}{} -> match b {{ {bare}{} -> {same}{other} }}\n",
                        names('x'),
                        names('y')
                    ));
                }
                code + "}"
            }
            _ => unreachable!("checked: these can be compared"),
        };
        self.add(&name, "a: TY0, b: TY0", "Bool", &body, &[t.clone()], span);
        name
    }

    /// The code that says if `a` and `b`, two values of `t`, are equal.
    fn same(&mut self, t: &Type, a: &str, b: &str, span: Span) -> String {
        if order_of(t).is_some() || *t == Type::Bool {
            return format!("{a} == {b}");
        }
        let f = self.equal(t, span);
        format!("{}({a}, {b})", written(&f))
    }

    /// The same for two values of a type, all of its fields: numbers first,
    /// then texts, then what needs a call of its own, as most values that
    /// differ do so in a number.
    fn same_fields(&mut self, sid: usize, a: &str, b: &str, span: Span) -> String {
        let mut fields = self.chk.structs[sid].fields.clone();
        fields.sort_by_key(|(_, t)| match t {
            Type::Int | Type::Bool | Type::Float => 0,
            _ if order_of(t).is_some() => 1,
            _ => 2,
        });
        let all: Vec<String> = fields
            .iter()
            .map(|(f, t)| self.same(t, &format!("{a}.{f}"), &format!("{b}.{f}"), span))
            .collect();
        if all.is_empty() {
            return "true".into();
        }
        all.join(" and ")
    }

    /// `contains` and `find` for items without an order.
    fn search(&mut self, what: &'static str, list: &Type, item: &Type, span: Span) -> String {
        let (name, new) = self.name(what, std::slice::from_ref(list));
        if new {
            let same = match item {
                Type::Struct(sid) => self.same_fields(*sid, "xs[i]", "v", span),
                _ => self.same(item, "xs[i]", "v", span),
            };
            let (ret, yes, no) = match what {
                "contains" => ("Bool", "true", "false"),
                _ => ("Int?", "i", "none"),
            };
            let body = format!("for i in 0..xs.len() {{ if {same} {{ return {yes} }} }}\n{no}");
            let types = [list.clone(), item.clone()];
            self.add(&name, "xs: TY0, v: TY1", ret, &body, &types, span);
        }
        name
    }

    // ------------------------------------------------------ map and filter

    /// `xs.map(call)` or `xs.filter(call)`: the list, the function and what
    /// comes back, which is a result when the function can fail. Then its
    /// first failure leaves the loop, and comes out.
    fn each(&mut self, keeps: bool, types: [Type; 3], span: Span) -> String {
        let what = if keeps { "filter" } else { "map" };
        let (name, new) = self.name(&self.for_here(what), &types);
        if new {
            let result = |t: &Type| match t {
                Type::Enum(eid) => self.chk.result_inner.get(eid).cloned(),
                _ => None,
            };
            let fails = matches!(&types[1], Type::Func(_, gives) if result(gives).is_some());
            // Of a `List[Int]!`, the list.
            let list = result(&types[2]).unwrap_or_else(|| types[2].clone());
            let (call, answer) = if fails {
                ("call(x)?", "TY3!")
            } else {
                ("call(x)", "TY3")
            };
            let one = if keeps {
                "if it { out.push(x) }"
            } else {
                "out.push(it)"
            };
            let body =
                format!("var out: TY3 = []\nfor x in xs {{\nlet it = {call}\n{one}\n}}\nout");
            let [xs, function, gives] = types;
            let types = [xs, function, gives, list];
            self.add(&name, "xs: TY0, call: TY1", answer, &body, &types, span);
            self.put_here(1);
        }
        self.named_here(name)
    }

    // `call` may be a function of the standard library: then whoever wrote
    // `xs.map(call)` is the one that reads a file with it (runtime/acts.c),
    // not the program. So the loop belongs to that module, one for each.
    fn for_here(&self, what: &str) -> String {
        format!("{what} in {}", self.module)
    }

    fn put_here(&mut self, made: usize) {
        let first = self.funcs.len() - made;
        for f in &mut self.funcs[first..] {
            f.module.clone_from(&self.module);
        }
    }

    fn named_here(&self, name: String) -> String {
        if self.module.is_empty() {
            name
        } else {
            format!("{}.{name}", self.module)
        }
    }

    /// The same, with the function's code in the loop, so that it costs what
    /// the loop written by hand does. For a function of one expression that
    /// can't fail, which is nearly all of them.
    fn each_inside(
        &mut self,
        keeps: bool,
        types: &[Type; 3],
        xs: &Expr,
        f: &Expr,
        bodies: &Bodies,
        span: Span,
    ) -> Option<Expr> {
        let (body, copies) = self.body_of(f, bodies);
        let (function, body) = body?;
        let (module, params) = (&body.module, &body.params);
        let (reads, rest) = after_copies(&body.code, copies.is_some());
        let [Stmt {
            kind: StmtKind::Expr(value) | StmtKind::Return(Some(value)),
            ..
        }] = rest
        else {
            return None;
        };
        let Type::Func(_, gives) = &types[1] else {
            return None;
        };
        if matches!(&**gives, Type::Enum(eid) if self.chk.result_inner.contains_key(eid))
            || leaves(value)
        {
            return None;
        }
        // (Named before its code is made: a function that maps itself over a
        // list calls what is being made here.)
        let what = format!("{} {function}", if keeps { "filter" } else { "map" });
        let (name, new) = self.name(&what, types);
        if new {
            let here = std::mem::replace(&mut self.module, module.clone());
            let code = self.inside(value, bodies);
            self.module = here;
            self.add_each(keeps, &name, types, gives, code, params, reads, span);
            let made = self.funcs.last_mut().expect("just added");
            // It lives in the function's module, whose names it uses.
            made.module = module.clone();
            made.params.extend(copies.and(params.get(1)).cloned());
            made.attrs.clone_from(&body.checks);
        }
        let name = if module.is_empty() {
            name
        } else {
            format!("{module}.{name}")
        };
        let mut args = vec![xs.clone()];
        args.extend(copies.cloned());
        Some(self.call(name, args, span))
    }

    /// What the function value `f` does, when it's a function of the program or
    /// a closure, and for one that copied something, the struct with the copies.
    fn body_of<'b, 'f>(
        &self,
        f: &'f Expr,
        bodies: &'b Bodies,
    ) -> (Option<(String, &'b Body)>, Option<&'f Expr>) {
        let closure = |n: &str| symbol(&self.module, n, false);
        let (named, copies) = match &f.kind {
            // (`$`: a closure's own name.)
            ExprKind::Var(n) if n.contains('$') => (Some(closure(n)), None),
            // The function, not a variable that is called the same: which one a
            // variable holds is known only while the program runs.
            ExprKind::Var(_) => (self.chk.fnrefs.get(f.id).cloned().flatten(), None),
            ExprKind::AsFunc(made, _) => match &made.kind {
                ExprKind::Call { name, .. } => {
                    (name.strip_suffix("$env").map(closure), Some(&**made))
                }
                _ => (None, None),
            },
            _ => (None, None),
        };
        let body = named.and_then(|n| bodies.get(&n).map(|b| (n, b)));
        (body, copies)
    }

    /// A copy of `value`, with the list tools in it translated.
    fn inside(&mut self, value: &Expr, bodies: &Bodies) -> Expr {
        let span = value.span;
        let mut block = vec![Stmt {
            kind: StmtKind::Expr(value.clone()),
            span,
        }];
        each_expr_in_mut(&mut block, &mut |e| {
            self.rewrite(e, bodies);
        });
        match block.pop().map(|s| s.kind) {
            Some(StmtKind::Expr(e)) => e,
            _ => unreachable!("put there above"),
        }
    }

    /// The function `name`: a loop with `value` in it, worked out from the
    /// item that the function given calls `params[0]`.
    #[allow(clippy::too_many_arguments)]
    fn add_each(
        &mut self,
        keeps: bool,
        name: &str,
        types: &[Type; 3],
        gives: &Type,
        value: Expr,
        params: &[Param],
        reads: &[Stmt],
        span: Span,
    ) {
        let one = if keeps {
            format!("if it {{ {OUT}.push({ITEM}0) }}")
        } else {
            format!("{OUT}.push(it)")
        };
        let code = format!(
            "var {OUT}: TY1 = []\nfor {ITEM}0 in {XS} {{\nlet it: TY2 = {KEY}0\n{one}\n}}\n{OUT}"
        );
        let used = [types[0].clone(), types[2].clone(), gives.clone()];
        self.add(name, &format!("{XS}: TY0"), "TY1", &code, &used, span);
        let made = self.funcs.last_mut().expect("just added");
        made.body.splice(0..0, reads.iter().cloned());
        let item = &params[0].name;
        each_block_mut(&mut made.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let StmtKind::For { var, .. } = &mut s.kind {
                    if var.starts_with(ITEM) {
                        *var = item.clone();
                    }
                }
            }
        });
        each_expr_in_mut(&mut made.body, &mut |e| match &mut e.kind {
            ExprKind::Var(n) if n.starts_with(KEY) => *e = value.clone(),
            ExprKind::Var(n) if n.starts_with(ITEM) => *n = item.clone(),
            _ => {}
        });
    }

    // ------------------------------------------------------------ sorting

    /// The keys of a list, for `sort_by`: `key` is called once per item.
    fn keys(&mut self, list: &Type, key: &Type, span: Span) -> String {
        let types = [list.clone(), key.clone()];
        let (name, new) = self.name("keys", &types);
        if new {
            let Type::Func(_, k) = key else {
                unreachable!("checked: a function")
            };
            let types = [list.clone(), key.clone(), (**k).clone()];
            let body = "var keys: List[TY2] = []
                        for x in xs { keys.push(call(x)) }
                        keys";
            self.add(&name, "xs: TY0, call: TY1", "List[TY2]", body, &types, span);
        }
        name
    }

    /// `xs.sort_with(before)`, as a call. A function that compares the same
    /// thing of its two items (`a.stops < b.stops`; if equal, the names)
    /// becomes sorts by that: worked out once per item, and sorted by the
    /// runtime, much faster than any number of calls. Any other one is
    /// called by a merge sort written here.
    fn sort_with(&mut self, xs: Expr, before: Expr, bodies: &Bodies, span: Span) -> Expr {
        let types = [
            self.chk.types[xs.id].clone(),
            self.chk.types[before.id].clone(),
        ];
        let (body, copies) = self.body_of(&before, bodies);
        if let Some((_, body)) = body {
            let (module, params) = (&body.module, &body.params);
            let (reads, rest) = after_copies(&body.code, copies.is_some());
            let names: Vec<String> = params.iter().take(2).map(|p| p.name.clone()).collect();
            if let Some(keys) = order_keys(self.chk, &names, rest) {
                let env = copies.and(params.get(2)).cloned();
                let mut name = self.sort_by_keys(&types[0], &keys, reads, env, span);
                // It lives in the closure's module, whose names it uses.
                let f = self.funcs.last_mut().expect("just added");
                f.attrs.clone_from(&body.checks);
                if !module.is_empty() {
                    f.module = module.clone();
                    name = format!("{module}.{name}");
                }
                let mut args = vec![xs];
                args.extend(copies.cloned());
                return self.call(name, args, span);
            }
        }
        let name = self.merge_sort(&types, span);
        self.call(name, vec![xs, before], span)
    }

    /// Sorted by the last key first: a sort keeps the order of equal items,
    /// so the first key, sorted last, decides. `reads`: the lines that read
    /// what a closure copied, from its parameter `env`.
    fn sort_by_keys(
        &mut self,
        list: &Type,
        keys: &[Key],
        reads: &[Stmt],
        env: Option<Param>,
        span: Span,
    ) -> String {
        let name = format!("$list{}", self.names.len());
        self.names.insert((name.clone(), Vec::new()), name.clone());
        let mut types = vec![list.clone()];
        let mut code = String::new();
        for (i, k) in keys.iter().enumerate().rev() {
            types.push(if k.flag { Type::Int } else { k.ty.clone() });
            let ty = types.len() - 1;
            // From the largest: sorted back to front, so equal ones stay put.
            let turn = if k.down {
                format!("{OUT}.reverse()\n")
            } else {
                String::new()
            };
            let key = if k.flag {
                format!("if {KEY}{i} {{ 1 }} else {{ 0 }}")
            } else {
                format!("{KEY}{i}")
            };
            code.push_str(&format!(
                "{turn}var {KEYS}{i}: List[TY{ty}] = []
                 for {ITEM}{i} in {OUT} {{ {KEYS}{i}.push({key}) }}
                 {OUT}.{SORT_BY}({KEYS}{i})
                 {turn}"
            ));
        }
        // (With fewer than two items, nothing is compared.)
        let code = format!("if {XS}.len() < 2 {{ return {XS} }}\nvar {OUT} = {XS}\n{code}{OUT}");
        self.add(&name, &format!("{XS}: TY0"), "TY0", &code, &types, span);
        let f = self.funcs.last_mut().expect("just added");
        f.params.extend(env);
        f.body.splice(0..0, reads.iter().cloned());
        each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let StmtKind::For { var, .. } = &mut s.kind {
                    if let Some(k) = var.strip_prefix(ITEM).and_then(|i| i.parse::<usize>().ok()) {
                        *var = keys[k].item.clone();
                    }
                }
            }
        });
        each_expr_in_mut(&mut f.body, &mut |e| {
            let ExprKind::Var(n) = &e.kind else { return };
            if let Some(k) = n.strip_prefix(KEY).and_then(|i| i.parse::<usize>().ok()) {
                *e = keys[k].value.clone();
            }
        });
        name
    }

    /// A stable merge sort of the items' positions: runs of 8 by insertion,
    /// then merged from one list into another and back.
    fn merge_sort(&mut self, types: &[Type; 2], span: Span) -> String {
        let (name, new) = self.name(&self.for_here("sort_with"), types);
        if !new {
            return self.named_here(name);
        }
        let (merge, _) = self.name(&self.for_here("merge"), types);
        let body = "let n = from.len()
             var out = into
             var start = 0
             while start < n {
               let mid = if start + width < n { start + width } else { n }
               let end = if mid + width < n { mid + width } else { n }
               var i = start
               var j = mid
               var at = start
               if mid < end and call(xs[from[mid]], xs[from[mid - 1]]) {
                 while i < mid and j < end {
                   if call(xs[from[j]], xs[from[i]]) { out[at] = from[j]
                     j += 1 } else { out[at] = from[i]
                     i += 1 }
                   at += 1
                 }
               }
               while i < mid { out[at] = from[i]
                 i += 1
                 at += 1 }
               while j < end { out[at] = from[j]
                 j += 1
                 at += 1 }
               start = end
             }
             out";
        let params = "xs: TY0, from: List[Int], into: List[Int], width: Int, call: TY1";
        self.add(&merge, params, "List[Int]", body, types, span);
        let m = written(&merge);
        let body = format!(
            "let n = xs.len()
             var a: List[Int] = []
             for i in 0..n {{ a.push(i) }}
             var start = 0
             while start < n {{
               let end = if start + 8 < n {{ start + 8 }} else {{ n }}
               for i in (start + 1)..end {{
                 var j = i
                 while j > start and call(xs[i], xs[a[j - 1]]) {{
                   a[j] = a[j - 1]
                   j -= 1
                 }}
                 a[j] = i
               }}
               start = end
             }}
             if n > 8 {{
               var b = a
               var width = 8
               while width < n {{
                 b = {m}(xs, a, b, width, call)
                 width *= 2
                 a = {m}(xs, b, a, width, call)
                 width *= 2
               }}
             }}
             var out: TY0 = []
             for p in a {{ out.push(xs[p]) }}
             out"
        );
        self.add(&name, "xs: TY0, call: TY1", "TY0", &body, types, span);
        self.put_here(2);
        let whole = self.named_here(merge.clone());
        let made = self.funcs.last_mut().expect("just added");
        each_expr_in_mut(&mut made.body, &mut |e| {
            if let ExprKind::Call { name, .. } = &mut e.kind {
                if *name == merge {
                    name.clone_from(&whole);
                }
            }
        });
        self.named_here(name)
    }

    // ------------------------------------------------------------ writing it

    /// Adds a function: `TY0`, `TY1`... stand for `types`, and `call(...)`
    /// calls the function value in the parameter `call`.
    fn add(&mut self, name: &str, params: &str, ret: &str, body: &str, types: &[Type], span: Span) {
        let code = format!("fn {}({params}) -> {ret} {{\n{body}\n}}\n", written(name));
        // Zero-width: written by the compiler, so no line of yours for
        // coverage, and a failure inside points at the call.
        let here = Span::new(span.start, span.start);
        let mut toks = lex(&code, 0).expect("the compiler's own code");
        hide_locals(&mut toks);
        for t in &mut toks {
            t.span = here;
            if let Tok::Ident(n) = &mut t.tok {
                let case = n.strip_prefix(CASE).and_then(|i| i.parse::<usize>().ok());
                if let Some(sid) = case {
                    *n = last(&self.chk.structs[sid].name).to_string();
                    continue;
                }
                if let Some(rest) = n.strip_prefix(WRITTEN) {
                    *n = format!("$list{rest}");
                } else if n == SORT_BY {
                    *n = "$sort_by".into();
                }
            }
        }
        let (module, next) =
            crate::parser::parse(toks, self.next_id, "", true).expect("the compiler's own code");
        self.next_id = next;
        let chk = self.chk;
        for mut f in module.funcs {
            let known = |t: &mut TypeExpr| place_types(t, types, chk, here);
            f.params.iter_mut().for_each(|p| known(&mut p.ty));
            f.ret.iter_mut().for_each(known);
            each_block_mut(&mut f.body, true, &mut |b| {
                for s in b.iter_mut() {
                    if let StmtKind::Let { ty: Some(t), .. } = &mut s.kind {
                        known(t);
                    }
                }
            });
            let mut next = self.next_id;
            each_expr_in_mut(&mut f.body, &mut |e| {
                if let ExprKind::Call { name, args, .. } = &mut e.kind {
                    if name == "$call" {
                        // As closures.rs does for calls through a value.
                        args.push(Arg {
                            name: Some(("$env".into(), here)),
                            value: Expr {
                                id: next,
                                kind: ExprKind::Var("$call".into()),
                                span: here,
                            },
                        });
                        next += 1;
                    }
                }
            });
            self.next_id = next;
            self.funcs.push(f);
        }
    }
}

/// Gives the variables and parameters of the compiler's own code names that
/// nobody can write: the file it's put in may have a constant `at`, or have
/// imported a `j`.
pub fn hide_locals(toks: &mut [Token]) {
    let mut locals = HashSet::new();
    for i in 1..toks.len() {
        let Tok::Ident(name) = &toks[i].tok else {
            continue;
        };
        let declared = matches!(toks[i - 1].tok, Tok::Let | Tok::Var | Tok::For);
        // `(a: TY0, b: TY0)`
        let param = matches!(toks[i - 1].tok, Tok::LParen | Tok::Comma)
            && toks.get(i + 1).is_some_and(|t| t.tok == Tok::Colon);
        if (declared || param) && name != "_" && !name.starts_with("hidden_") {
            locals.insert(name.clone());
        }
    }
    for i in 0..toks.len() {
        // (Not a field, a method or a function's own name.)
        let field = i > 0 && matches!(toks[i - 1].tok, Tok::Dot | Tok::Fn);
        if let Tok::Ident(name) = &mut toks[i].tok {
            if !field && locals.contains(name) {
                name.insert(0, '$');
            }
        }
    }
}

/// `$` can't be written in BinX: a hidden name as the code above writes it.
const WRITTEN: &str = "hidden_list_";

/// The case of an enum, by its number: an interface's are named after types
/// (`Page[Order]`), which isn't a name one can write.
const CASE: &str = "HiddenCase";

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// `xs.$sort_by(keys)`, the same way.
const SORT_BY: &str = "hidden_sort_by";

/// Names in the function that sorts by keys, which holds pieces of yours.
const XS: &str = "hidden_xs";
const OUT: &str = "hidden_out";
const ITEM: &str = "hidden_item";
const KEY: &str = "hidden_key";
const KEYS: &str = "hidden_all";

/// Each function, by its symbol: two files can each have one of the same name.
type Bodies = HashMap<String, Body>;

struct Body {
    module: String,
    params: Vec<Param>,
    code: Block,
    /// Its `@unchecked` or `@checked`, which its code keeps wherever it goes.
    checks: Vec<Attr>,
}

/// What a list is sorted by, worked out from one item.
struct Key {
    value: Expr,
    /// The item's name in it.
    item: String,
    ty: Type,
    /// From the largest.
    down: bool,
    /// A Bool: false before true.
    flag: bool,
}

/// The first lines of a closure's body, which read its copies back, and the
/// rest.
fn after_copies(body: &[Stmt], copied: bool) -> (&[Stmt], &[Stmt]) {
    let n = if copied {
        body.iter().take_while(|s| reads_copy(s)).count()
    } else {
        0
    };
    body.split_at(n)
}

/// Is there a `return` in `e`, or a `?` that leaves its function?
fn leaves(e: &Expr) -> bool {
    let mut found = false;
    let mut block = vec![Stmt {
        kind: StmtKind::Expr(e.clone()),
        span: e.span,
    }];
    each_block_mut(&mut block, true, &mut |b| {
        found |= b.iter().any(|s| matches!(s.kind, StmtKind::Return(_)));
    });
    each_expr_in_mut(&mut block, &mut |e| {
        found |= matches!(e.kind, ExprKind::Try(_));
    });
    found
}

/// `let rate = $env.rate`, written by closures.rs.
fn reads_copy(s: &Stmt) -> bool {
    let StmtKind::Let { value, .. } = &s.kind else {
        return false;
    };
    matches!(&value.kind, ExprKind::Field { base, .. }
        if matches!(&base.kind, ExprKind::Var(n) if n == "$env"))
}

/// The keys that a function given to `sort_with` compares, if that's all it
/// does: `a.stops < b.stops`, or with more keys for equal items, either way
/// it's usually written:
///
///   if a.stops == b.stops { a.name < b.name } else { a.stops < b.stops }
///
///   if a.stops != b.stops { return a.stops < b.stops }
///   a.name < b.name
///
///   a.stops < b.stops or (a.stops == b.stops and a.name < b.name)
fn order_keys(chk: &Checked, params: &[String], body: &[Stmt]) -> Option<Vec<Key>> {
    match body {
        [s] => match &s.kind {
            StmtKind::Expr(e) | StmtKind::Return(Some(e)) => value_keys(chk, params, e),
            _ => None,
        },
        [s, rest @ ..] => {
            let StmtKind::Expr(e) = &s.kind else {
                return None;
            };
            let ExprKind::If {
                cond,
                then,
                els: None,
            } = &e.kind
            else {
                return None;
            };
            let [Stmt {
                kind: StmtKind::Return(Some(v)),
                ..
            }] = &then[..]
            else {
                return None;
            };
            let (op, key) = compared(chk, params, cond)?;
            (op == BinOp::Ne).then_some(())?;
            first_key(
                chk,
                key,
                value_keys(chk, params, v)?,
                order_keys(chk, params, rest)?,
            )
        }
        [] => None,
    }
}

fn value_keys(chk: &Checked, params: &[String], e: &Expr) -> Option<Vec<Key>> {
    if let ExprKind::If {
        cond,
        then,
        els: Some(els),
    } = &e.kind
    {
        let (op, key) = compared(chk, params, cond)?;
        let then = order_keys(chk, params, then)?;
        let els = order_keys(chk, params, els)?;
        return match op {
            BinOp::Eq => first_key(chk, key, els, then),
            BinOp::Ne => first_key(chk, key, then, els),
            _ => None,
        };
    }
    if let ExprKind::Binary(BinOp::Or, ..) = &e.kind {
        return either_keys(chk, params, e);
    }
    let (op, key) = compared(chk, params, e)?;
    matches!(op, BinOp::Lt | BinOp::Gt).then(|| vec![key])
}

/// The way of C and PHP: the first key, or equal in it and the second, and
/// so on, with the rest in parentheses or as one more `or`:
///
///   a.city < b.city or (a.city == b.city and a.name < b.name)
fn either_keys(chk: &Checked, params: &[String], e: &Expr) -> Option<Vec<Key>> {
    let mut terms = Vec::new();
    spread(BinOp::Or, e, &mut terms);
    let mut keys = value_keys(chk, params, terms[0])?;
    for term in &terms[1..] {
        let mut parts = Vec::new();
        spread(BinOp::And, term, &mut parts);
        let next = parts.pop()?;
        let none = |_: &str| None;
        let equal = |(part, key): (&&Expr, &Key)| {
            compared(chk, params, part)
                .is_some_and(|(op, k)| op == BinOp::Eq && same_code(&k.value, &key.value, &none))
        };
        if parts.len() != keys.len() || !parts.iter().zip(&keys).all(equal) {
            return None;
        }
        // As in `first_key`: worked out for every item now.
        let more = value_keys(chk, params, next)?;
        more.iter()
            .all(|k| can_not_stop(chk, &k.value))
            .then(|| keys.extend(more))?;
    }
    Some(keys)
}

/// The parts of `a or b or c`, in order.
fn spread<'a>(op: BinOp, e: &'a Expr, out: &mut Vec<&'a Expr>) {
    match &e.kind {
        ExprKind::Binary(o, l, r) if *o == op => {
            spread(op, l, out);
            spread(op, r, out);
        }
        _ => out.push(e),
    }
}

/// Items differing in `key` are ordered by `by`, which must be that same
/// key; equal ones by `rest`. Those keys are now worked out for every item,
/// where the function did it only for equal ones: they must be unable to
/// stop the program.
fn first_key(chk: &Checked, key: Key, mut by: Vec<Key>, rest: Vec<Key>) -> Option<Vec<Key>> {
    let none = |_: &str| None;
    let same = by.len() == 1 && same_code(&key.value, &by[0].value, &none);
    if !same || !rest.iter().all(|k| can_not_stop(chk, &k.value)) {
        return None;
    }
    by.extend(rest);
    Some(by)
}

/// `a.stops < b.stops`: the comparison, and what both sides say of their
/// item. (`a.urgent and not b.urgent`: the ones with `true` first.)
fn compared(chk: &Checked, params: &[String], e: &Expr) -> Option<(BinOp, Key)> {
    let [a, b] = params else { return None };
    let ExprKind::Binary(op, l, r) = &e.kind else {
        return None;
    };
    let not = |e: &Expr| match &e.kind {
        ExprKind::Unary(UnOp::Not, x) => Some((**x).clone()),
        _ => None,
    };
    let (op, l, r, flag) = match op {
        BinOp::Lt | BinOp::Gt | BinOp::Eq | BinOp::Ne => (*op, (**l).clone(), (**r).clone(), false),
        BinOp::And => match (not(l), not(r)) {
            (None, Some(r)) => (BinOp::Gt, (**l).clone(), r, true),
            (Some(l), None) => (BinOp::Lt, l, (**r).clone(), true),
            _ => return None,
        },
        _ => return None,
    };
    let ty = chk.types[l.id].clone();
    if !flag {
        order_of(&ty)?;
    }
    if ty != chk.types[r.id] || !can_move(chk, &l) || !can_move(chk, &r) {
        return None;
    }
    // One side says of `a` what the other says of `b`.
    let swap = |n: &str| match n {
        n if n == a => Some(b.clone()),
        n if n == b => Some(a.clone()),
        _ => None,
    };
    if !same_code(&l, &r, &swap) {
        return None;
    }
    let (reads_a, reads_b) = (reads(&l, a), reads(&l, b));
    if reads_a == reads_b {
        return None;
    }
    Some((
        op,
        Key {
            value: l,
            item: if reads_a { a.clone() } else { b.clone() },
            ty,
            down: (op == BinOp::Gt) != reads_b,
            flag,
        },
    ))
}

fn any(e: &Expr, f: &mut dyn FnMut(&Expr) -> bool) -> bool {
    let mut found = false;
    let line = Stmt {
        kind: StmtKind::Expr(e.clone()),
        span: e.span,
    };
    each_expr(&vec![line], &mut |x| found |= f(x));
    found
}

fn reads(e: &Expr, name: &str) -> bool {
    any(e, &mut |x| matches!(&x.kind, ExprKind::Var(n) if n == name))
}

/// Can `e` be used in another function as it is? Not what a pass still has
/// to rewrite, or what this one does (`contains`, `==` on types).
fn can_move(chk: &Checked, e: &Expr) -> bool {
    !any(e, &mut |x| {
        chk.deep_eqs.contains_key(&x.id)
            || chk.auto_try.contains(&x.id)
            || matches!(
                chk.callees.get(x.id),
                Some(Some(Callee::ListTool(_) | Callee::Indirect))
            )
    })
}

/// Reading `e` can't overflow, divide by zero or miss an index.
fn can_not_stop(chk: &Checked, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Var(_) | ExprKind::Int(_) | ExprKind::Str(_) | ExprKind::Bool(_) => true,
        ExprKind::Field { base, .. } => can_not_stop(chk, base),
        ExprKind::Unary(UnOp::Not, x) => can_not_stop(chk, x),
        ExprKind::Coalesce(a, b) => can_not_stop(chk, a) && can_not_stop(chk, b),
        ExprKind::Method {
            recv, name, args, ..
        } => {
            let known = ["len", "lower", "upper", "trim", "trim_start", "trim_end"]
                .contains(&name.as_str());
            // (Not a method of the program's own with such a name.)
            let built_in = matches!(
                chk.callees.get(e.id),
                Some(Some(
                    Callee::Len | Callee::StrMethod(_) | Callee::BytesMethod(_)
                ))
            );
            known && built_in && args.is_empty() && can_not_stop(chk, recv)
        }
        _ => false,
    }
}

/// The same code, with the names in `l` changed by `other`.
fn same_code(l: &Expr, r: &Expr, other: &dyn Fn(&str) -> Option<String>) -> bool {
    let same = |l: &Expr, r: &Expr| same_code(l, r, other);
    let all = |l: &[Arg], r: &[Arg]| {
        l.len() == r.len()
            && l.iter().zip(r).all(|(x, y)| {
                x.name.as_ref().map(|n| &n.0) == y.name.as_ref().map(|n| &n.0)
                    && same(&x.value, &y.value)
            })
    };
    use ExprKind::*;
    match (&l.kind, &r.kind) {
        (Var(x), Var(y)) => other(x).as_ref().unwrap_or(x) == y,
        (Int(x), Int(y)) => x == y,
        (Float(x), Float(y)) => x == y,
        (Bool(x), Bool(y)) => x == y,
        (Str(x), Str(y)) => x == y,
        (Unary(p, x), Unary(q, y)) => p == q && same(x, y),
        (Binary(p, a, b), Binary(q, c, d)) => p == q && same(a, c) && same(b, d),
        (Coalesce(a, b), Coalesce(c, d)) => same(a, c) && same(b, d),
        (
            Field {
                base: x, name: n, ..
            },
            Field {
                base: y, name: m, ..
            },
        ) => n == m && same(x, y),
        (Index { base: x, index: i }, Index { base: y, index: j }) => same(x, y) && same(i, j),
        (
            Call {
                name: n, args: x, ..
            },
            Call {
                name: m, args: y, ..
            },
        ) => n == m && all(x, y),
        (
            Method {
                recv: x,
                name: n,
                args: a,
                ..
            },
            Method {
                recv: y,
                name: m,
                args: b,
                ..
            },
        ) => n == m && same(x, y) && all(a, b),
        _ => false,
    }
}

fn written(name: &str) -> String {
    name.replacen("$list", WRITTEN, 1)
}

fn place_types(t: &mut TypeExpr, types: &[Type], chk: &Checked, span: Span) {
    match t {
        TypeExpr::Named(n, _) => {
            if let Some(i) = n.strip_prefix("TY").and_then(|i| i.parse::<usize>().ok()) {
                *t = crate::closures::rewritten(&types[i], chk, span);
            }
        }
        TypeExpr::List(x, _) | TypeExpr::Opt(x, _) | TypeExpr::Res(Some(x), _) => {
            place_types(x, types, chk, span)
        }
        _ => {}
    }
}

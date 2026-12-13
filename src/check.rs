//! Type checker.
//!
//! Records the type of every expression (by id) for the code generator and
//! enforces BinX's safety rules: no implicit conversions, immutable `let`,
//! every path of a function returns a value of its declared type.

use std::collections::HashMap;
use std::fmt;

use crate::ast::*;
use crate::diag::{Diag, Span};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    Int,
    Bool,
    Str,
    /// No value (functions without `-> Type`, loops, assignments).
    Unit,
    /// The type of something that never finishes normally (e.g. a block that always returns).
    Never,
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Type::Int => "Int",
            Type::Bool => "Bool",
            Type::Str => "String",
            Type::Unit => "no value",
            Type::Never => "Never",
        })
    }
}

struct Sig {
    params: Vec<Type>,
    ret: Type,
}

struct Local {
    ty: Type,
    mutable: bool,
}

struct Checker {
    sigs: HashMap<String, Sig>,
    types: Vec<Type>,
    scopes: Vec<HashMap<String, Local>>,
    ret: Type,
    fn_name: String,
}

type R<T> = Result<T, Diag>;

pub fn check(prog: &Program, nexprs: usize) -> R<Vec<Type>> {
    let mut c = Checker {
        sigs: HashMap::new(),
        types: vec![Type::Unit; nexprs],
        scopes: Vec::new(),
        ret: Type::Unit,
        fn_name: String::new(),
    };

    // Pass 1: signatures, so functions can call each other in any order.
    let mut seen: HashMap<&str, Span> = HashMap::new();
    for f in &prog.funcs {
        if f.name == "print" {
            return Err(Diag::new("`print` is a built-in function and cannot be redefined", f.name_span));
        }
        if seen.insert(&f.name, f.name_span).is_some() {
            return Err(Diag::new(format!("function `{}` is defined twice", f.name), f.name_span));
        }
        let params = f.params.iter().map(|p| resolve_type(&p.ty)).collect::<R<Vec<_>>>()?;
        let ret = match &f.ret {
            Some(t) => resolve_type(t)?,
            None => Type::Unit,
        };
        c.sigs.insert(f.name.clone(), Sig { params, ret });
    }

    match prog.funcs.iter().find(|f| f.name == "main") {
        None => {
            return Err(Diag::new("this program has no `main` function", Span::new(0, 0))
                .help("add `fn main()` ... `end`: it is where the program starts"))
        }
        Some(m) => {
            if !m.params.is_empty() || m.ret.is_some() {
                return Err(Diag::new("`main` takes no parameters and returns no value", m.name_span)
                    .help("write it as `fn main()`"));
            }
        }
    }

    // Pass 2: bodies.
    for f in &prog.funcs {
        c.check_func(f)?;
    }
    Ok(c.types)
}

fn resolve_type(t: &TypeExpr) -> R<Type> {
    match t.name.as_str() {
        "Int" => Ok(Type::Int),
        "Bool" => Ok(Type::Bool),
        "String" => Ok(Type::Str),
        other => {
            let d = Diag::new(format!("unknown type `{other}`"), t.span);
            Err(match other {
                "int" | "integer" | "i64" | "number" => d.help("did you mean `Int`?"),
                "bool" | "boolean" => d.help("did you mean `Bool`?"),
                "string" | "str" => d.help("did you mean `String`?"),
                _ => d.help("available types: Int, Bool, String"),
            })
        }
    }
}

/// `actual` fits where `expected` is required. `Never` fits anywhere.
fn fits(actual: Type, expected: Type) -> bool {
    actual == expected || actual == Type::Never
}

impl Checker {
    fn check_func(&mut self, f: &Func) -> R<()> {
        let sig = &self.sigs[&f.name];
        self.ret = sig.ret;
        self.fn_name = f.name.clone();
        let mut scope = HashMap::new();
        for (p, ty) in f.params.iter().zip(sig.params.clone()) {
            if scope.contains_key(&p.name) {
                return Err(Diag::new(format!("parameter `{}` is declared twice", p.name), p.span));
            }
            scope.insert(p.name.clone(), Local { ty, mutable: false });
        }
        self.scopes.push(scope);
        let need_value = self.ret != Type::Unit;
        let body_ty = self.block(&f.body, need_value)?;
        self.scopes.pop();

        if need_value && !fits(body_ty, self.ret) {
            let span = f.body.last().map(|s| s.span).unwrap_or(f.name_span);
            let msg = if body_ty == Type::Unit {
                format!("`{}` must return {}, but its body can finish without a value", f.name, self.ret)
            } else {
                format!("`{}` must return {}, but its body ends with a value of type {}", f.name, self.ret, body_ty)
            };
            return Err(Diag::new(msg, span)
                .help("the last expression of a function is its result; every `if` used as a result needs an `else`"));
        }
        Ok(())
    }

    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// Checks a block. Its type is `Never` if it always diverges, else the type of
    /// its last statement when that statement is an expression, else `Unit`.
    fn block(&mut self, block: &Block, need_value: bool) -> R<Type> {
        self.scopes.push(HashMap::new());
        let mut result = Type::Unit;
        let mut diverged = false;
        for (i, stmt) in block.iter().enumerate() {
            let last = i + 1 == block.len();
            let t = self.stmt(stmt, last && need_value)?;
            if t == Type::Never {
                diverged = true;
            }
            result = if last { t } else { Type::Unit };
        }
        self.scopes.pop();
        Ok(if diverged { Type::Never } else { result })
    }

    fn stmt(&mut self, s: &Stmt, need_value: bool) -> R<Type> {
        match &s.kind {
            StmtKind::Let { name, name_span, mutable, ty, value } => {
                let vt = self.expr(value, true)?;
                if vt == Type::Unit {
                    return Err(Diag::new("this expression produces no value to store", value.span));
                }
                let declared = match ty {
                    Some(t) => {
                        let d = resolve_type(t)?;
                        if !fits(vt, d) {
                            return Err(Diag::new(
                                format!("`{name}` is declared as {d}, but its value is {vt}"),
                                value.span,
                            ));
                        }
                        d
                    }
                    None => vt,
                };
                let scope = self.scopes.last_mut().unwrap();
                if scope.contains_key(name) {
                    return Err(Diag::new(format!("`{name}` is already declared in this block"), *name_span)
                        .help(format!("to change it, declare it with `var` and assign: `{name} = ...`")));
                }
                scope.insert(name.clone(), Local { ty: declared, mutable: *mutable });
                Ok(if vt == Type::Never { Type::Never } else { Type::Unit })
            }
            StmtKind::Assign { name, name_span, value } => {
                let (ty, mutable) = match self.lookup(name) {
                    Some(l) => (l.ty, l.mutable),
                    None => {
                        return Err(Diag::new(format!("`{name}` is not declared"), *name_span)
                            .help(format!("declare it first: `var {name} = ...`")))
                    }
                };
                if !mutable {
                    return Err(Diag::new(format!("cannot change `{name}`: it was declared with `let`"), *name_span)
                        .help(format!("declare it with `var {name} = ...` if it needs to change")));
                }
                let vt = self.expr(value, true)?;
                if !fits(vt, ty) {
                    return Err(Diag::new(format!("`{name}` holds {ty}, but this value is {vt}"), value.span));
                }
                Ok(if vt == Type::Never { Type::Never } else { Type::Unit })
            }
            StmtKind::While { cond, body } => {
                self.expect(cond, Type::Bool, "a `while` condition")?;
                self.block(body, false)?;
                Ok(Type::Unit)
            }
            StmtKind::Return(value) => {
                match value {
                    None => {
                        if self.ret != Type::Unit {
                            return Err(Diag::new(
                                format!("`{}` must return {}, but this `return` has no value", self.fn_name, self.ret),
                                s.span,
                            ));
                        }
                    }
                    Some(v) => {
                        if self.ret == Type::Unit {
                            return Err(Diag::new(
                                format!("`{}` does not return a value", self.fn_name),
                                v.span,
                            )
                            .help("declare the result type in the signature, e.g. `fn name() -> Int`"));
                        }
                        let ret = self.ret;
                        self.expect(v, ret, "the return value")?;
                    }
                }
                Ok(Type::Never)
            }
            StmtKind::Expr(e) => self.expr(e, need_value),
        }
    }

    fn expect(&mut self, e: &Expr, want: Type, what: &str) -> R<Type> {
        let t = self.expr(e, true)?;
        if !fits(t, want) {
            return Err(Diag::new(format!("{what} must be {want}, but this is {t}"), e.span));
        }
        Ok(t)
    }

    fn expr(&mut self, e: &Expr, need_value: bool) -> R<Type> {
        let t = self.expr_inner(e, need_value)?;
        self.types[e.id] = t;
        Ok(t)
    }

    fn expr_inner(&mut self, e: &Expr, need_value: bool) -> R<Type> {
        Ok(match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Str(_) => Type::Str,
            ExprKind::Var(name) => match self.lookup(name) {
                Some(l) => l.ty,
                None => return Err(Diag::new(format!("`{name}` is not declared"), e.span)),
            },
            ExprKind::Unary(op, inner) => match op {
                UnOp::Neg => {
                    self.expect(inner, Type::Int, "the operand of `-`")?;
                    Type::Int
                }
                UnOp::Not => {
                    self.expect(inner, Type::Bool, "the operand of `not`")?;
                    Type::Bool
                }
            },
            ExprKind::Binary(op, l, r) => {
                let lt = self.expr(l, true)?;
                let rt = self.expr(r, true)?;
                let both = |t: Type| fits(lt, t) && fits(rt, t);
                let bad = || {
                    Diag::new(format!("`{}` cannot be used with {lt} and {rt}", op.symbol()), e.span)
                };
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if !both(Type::Int) {
                            let d = bad();
                            return Err(if *op == BinOp::Add && (lt == Type::Str || rt == Type::Str) {
                                d.help("joining strings arrives in milestone 2; for printing, pass the pieces to print(a, b, c)")
                            } else {
                                d.help("arithmetic works on Int values; BinX never converts types implicitly")
                            });
                        }
                        Type::Int
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if !both(Type::Int) {
                            return Err(bad().help("ordering comparisons work on Int values"));
                        }
                        Type::Bool
                    }
                    BinOp::Eq | BinOp::Ne => {
                        let ok = lt == rt && matches!(lt, Type::Int | Type::Bool | Type::Str)
                            || lt == Type::Never
                            || rt == Type::Never;
                        if !ok {
                            return Err(bad().help("only values of the same type can be compared; `\"1\" == 1` is always an error in BinX"));
                        }
                        Type::Bool
                    }
                    BinOp::And | BinOp::Or => {
                        if !both(Type::Bool) {
                            return Err(bad().help("`and` / `or` work on Bool values"));
                        }
                        Type::Bool
                    }
                }
            }
            ExprKind::Call { name, name_span, args } => {
                if name == "print" {
                    for a in args {
                        let t = self.expr(a, true)?;
                        if !matches!(t, Type::Int | Type::Bool | Type::Str | Type::Never) {
                            return Err(Diag::new(format!("cannot print {t}"), a.span));
                        }
                    }
                    return Ok(Type::Unit);
                }
                let Some(sig) = self.sigs.get(name) else {
                    return Err(Diag::new(format!("function `{name}` is not defined"), *name_span));
                };
                let (params, ret) = (sig.params.clone(), sig.ret);
                if params.len() != args.len() {
                    return Err(Diag::new(
                        format!("`{name}` takes {} argument(s), but {} were given", params.len(), args.len()),
                        e.span,
                    ));
                }
                if args.len() > 8 {
                    return Err(Diag::new("functions with more than 8 parameters are not supported yet", e.span));
                }
                for (i, (a, p)) in args.iter().zip(params).enumerate() {
                    self.expect(a, p, &format!("argument {} of `{name}`", i + 1))?;
                }
                ret
            }
            ExprKind::If { cond, then, els } => {
                self.expect(cond, Type::Bool, "an `if` condition")?;
                let tt = self.block(then, need_value)?;
                match els {
                    None => Type::Unit,
                    Some(eb) => {
                        let et = self.block(eb, need_value)?;
                        if tt == Type::Never {
                            et
                        } else if et == Type::Never || tt == et {
                            tt
                        } else if need_value {
                            return Err(Diag::new(
                                format!("the branches of this `if` produce different types: {tt} and {et}"),
                                e.span,
                            ));
                        } else {
                            Type::Unit
                        }
                    }
                }
            }
        })
    }
}

//! Recursive-descent parser.
//!
//! Precedence, lowest to highest:
//!   or  <  and  <  not  <  comparisons (non-chaining)  <  + -  <  * / %  <  unary -  <  calls / literals

use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{Tok, Token};

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    next_id: usize,
}

/// Parses a whole program. Returns the AST and the number of expression ids used.
pub fn parse(toks: Vec<Token>) -> Result<(Program, usize), Diag> {
    let mut p = Parser { toks, pos: 0, next_id: 0 };
    let prog = p.program()?;
    Ok((prog, p.next_id))
}

type R<T> = Result<T, Diag>;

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
        } else {
            Err(Diag::new(
                format!("expected {} {ctx}, found {}", t.describe(), self.peek().describe()),
                self.span(),
            ))
        }
    }

    fn ident(&mut self, ctx: &str) -> R<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(n) => {
                let s = self.advance().span;
                Ok((n, s))
            }
            other => Err(Diag::new(format!("expected a name {ctx}, found {}", other.describe()), self.span())),
        }
    }

    fn skip_newlines(&mut self) {
        while self.at(&Tok::Newline) {
            self.advance();
        }
    }

    fn expr_node(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.next_id;
        self.next_id += 1;
        Expr { id, kind, span }
    }

    /// After a statement: a newline, or a following `end` / `else` / EOF.
    fn end_of_statement(&mut self) -> R<()> {
        match self.peek() {
            Tok::Newline => {
                self.advance();
                Ok(())
            }
            Tok::End | Tok::Else | Tok::Eof => Ok(()),
            other => Err(Diag::new(
                format!("expected end of line, found {}", other.describe()),
                self.span(),
            )
            .help("put each statement on its own line")),
        }
    }

    fn expect_line_break(&mut self, after: &str) -> R<()> {
        if self.eat(&Tok::Newline) {
            Ok(())
        } else {
            Err(Diag::new(
                format!("expected a new line after {after}, found {}", self.peek().describe()),
                self.span(),
            )
            .help("the body of a block starts on the next line and finishes with `end`"))
        }
    }

    fn program(&mut self) -> R<Program> {
        let mut funcs = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                Tok::Eof => break,
                Tok::Fn => funcs.push(self.func()?),
                other => {
                    return Err(Diag::new(
                        format!("expected a function (`fn`) at the top level, found {}", other.describe()),
                        self.span(),
                    )
                    .help("code runs inside functions: put it in `fn main()` ... `end`"))
                }
            }
        }
        Ok(Program { funcs })
    }

    fn type_expr(&mut self) -> R<TypeExpr> {
        let (name, span) = self.ident("for the type")?;
        Ok(TypeExpr { name, span })
    }

    fn func(&mut self) -> R<Func> {
        self.expect(Tok::Fn, "")?;
        let (name, name_span) = self.ident("for the function")?;
        self.expect(Tok::LParen, "after the function name")?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen) {
            let (pname, pspan) = self.ident("for the parameter")?;
            self.expect(Tok::Colon, "after the parameter name (parameters need a type, like `n: Int`)")?;
            let ty = self.type_expr()?;
            params.push(Param { name: pname, span: pspan, ty });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "to close the parameter list")?;
        let ret = if self.eat(&Tok::Arrow) { Some(self.type_expr()?) } else { None };
        self.expect_line_break("the function signature")?;
        let body = self.block()?;
        self.expect(Tok::End, &format!("to close function `{name}`"))?;
        self.end_of_statement()?;
        Ok(Func { name, name_span, params, ret, body })
    }

    /// Statements up to (not including) `end` or `else`.
    fn block(&mut self) -> R<Block> {
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                Tok::End | Tok::Else => break,
                Tok::Eof => {
                    return Err(Diag::new("unexpected end of file: a block is missing its `end`", self.span()))
                }
                Tok::Fn => {
                    return Err(Diag::new("functions cannot be declared inside other functions (yet)", self.span())
                        .help("is an `end` missing above this line?"))
                }
                _ => stmts.push(self.stmt()?),
            }
        }
        Ok(stmts)
    }

    fn stmt(&mut self) -> R<Stmt> {
        let start = self.span();
        let kind = match self.peek().clone() {
            Tok::Let | Tok::Var => {
                let mutable = self.advance().tok == Tok::Var;
                let (name, name_span) = self.ident("for the variable")?;
                let ty = if self.eat(&Tok::Colon) { Some(self.type_expr()?) } else { None };
                self.expect(Tok::Assign, "(variables need a starting value)")?;
                let value = self.expr()?;
                StmtKind::Let { name, name_span, mutable, ty, value }
            }
            Tok::While => {
                self.advance();
                let cond = self.expr()?;
                self.expect_line_break("the `while` condition")?;
                let body = self.block()?;
                self.expect(Tok::End, "to close `while`")?;
                StmtKind::While { cond, body }
            }
            Tok::Return => {
                self.advance();
                let value = match self.peek() {
                    Tok::Newline | Tok::End | Tok::Else | Tok::Eof => None,
                    _ => Some(self.expr()?),
                };
                StmtKind::Return(value)
            }
            Tok::Ident(name)
                if matches!(self.peek_at(1), Tok::Assign | Tok::PlusAssign | Tok::MinusAssign | Tok::StarAssign) =>
            {
                let name_span = self.advance().span;
                let op = self.advance().tok;
                let rhs = self.expr()?;
                let value = match op {
                    Tok::Assign => rhs,
                    _ => {
                        let bop = match op {
                            Tok::PlusAssign => BinOp::Add,
                            Tok::MinusAssign => BinOp::Sub,
                            _ => BinOp::Mul,
                        };
                        let span = name_span.to(rhs.span);
                        let lhs = self.expr_node(ExprKind::Var(name.clone()), name_span);
                        self.expr_node(ExprKind::Binary(bop, Box::new(lhs), Box::new(rhs)), span)
                    }
                };
                StmtKind::Assign { name, name_span, value }
            }
            _ => StmtKind::Expr(self.expr()?),
        };
        let span = start.to(self.prev_span());
        self.end_of_statement()?;
        Ok(Stmt { kind, span })
    }

    pub fn expr(&mut self) -> R<Expr> {
        self.or_expr()
    }

    fn or_expr(&mut self) -> R<Expr> {
        let mut lhs = self.and_expr()?;
        while self.eat(&Tok::Or) {
            let rhs = self.and_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.expr_node(ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn and_expr(&mut self) -> R<Expr> {
        let mut lhs = self.not_expr()?;
        while self.eat(&Tok::And) {
            let rhs = self.not_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.expr_node(ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn not_expr(&mut self) -> R<Expr> {
        if self.at(&Tok::Not) {
            let start = self.advance().span;
            let inner = self.not_expr()?;
            let span = start.to(inner.span);
            return Ok(self.expr_node(ExprKind::Unary(UnOp::Not, Box::new(inner)), span));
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
        let lhs = self.add_expr()?;
        let Some(op) = self.cmp_op() else { return Ok(lhs) };
        self.advance();
        let rhs = self.add_expr()?;
        if self.cmp_op().is_some() {
            return Err(Diag::new("comparisons cannot be chained", self.span())
                .help("combine them with `and`, e.g. `a < b and b < c`"));
        }
        let span = lhs.span.to(rhs.span);
        Ok(self.expr_node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span))
    }

    fn add_expr(&mut self) -> R<Expr> {
        let mut lhs = self.mul_expr()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let rhs = self.mul_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.expr_node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn mul_expr(&mut self) -> R<Expr> {
        let mut lhs = self.unary_expr()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.advance();
            let rhs = self.unary_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = self.expr_node(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        Ok(lhs)
    }

    fn unary_expr(&mut self) -> R<Expr> {
        if self.at(&Tok::Minus) {
            let start = self.advance().span;
            // Fold `-literal` so the most negative Int can be written.
            if let Tok::Int(v) = *self.peek() {
                let lit = self.advance().span;
                let span = start.to(lit);
                let value = (v as i128).wrapping_neg() as i64;
                return Ok(self.expr_node(ExprKind::Int(value), span));
            }
            let inner = self.unary_expr()?;
            let span = start.to(inner.span);
            return Ok(self.expr_node(ExprKind::Unary(UnOp::Neg, Box::new(inner)), span));
        }
        self.primary()
    }

    fn primary(&mut self) -> R<Expr> {
        let t = self.advance();
        let kind = match t.tok {
            Tok::Int(v) => {
                if v > i64::MAX as u64 {
                    return Err(Diag::new("number is too large for Int", t.span)
                        .help("the largest Int is 9223372036854775807"));
                }
                ExprKind::Int(v as i64)
            }
            Tok::Str(s) => ExprKind::Str(s),
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::Ident(name) => {
                if self.eat(&Tok::LParen) {
                    let mut args = Vec::new();
                    while !self.at(&Tok::RParen) {
                        args.push(self.expr()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::RParen, "to close the argument list")?;
                    let span = t.span.to(self.prev_span());
                    return Ok(self.expr_node(ExprKind::Call { name, name_span: t.span, args }, span));
                }
                ExprKind::Var(name)
            }
            Tok::LParen => {
                let inner = self.expr()?;
                self.expect(Tok::RParen, "to close `(`")?;
                return Ok(inner);
            }
            Tok::If => return self.if_rest(t.span),
            other => {
                return Err(Diag::new(format!("expected an expression, found {}", other.describe()), t.span))
            }
        };
        Ok(self.expr_node(kind, t.span))
    }

    /// Parses the rest of an `if` after the keyword. `else if` chains share one `end`.
    fn if_rest(&mut self, start: Span) -> R<Expr> {
        let cond = self.expr()?;
        self.expect_line_break("the `if` condition")?;
        let then = self.block()?;
        let els = if self.at(&Tok::Else) {
            self.advance();
            if self.at(&Tok::If) {
                let if_span = self.advance().span;
                let nested = self.if_rest(if_span)?;
                let span = nested.span;
                Some(vec![Stmt { kind: StmtKind::Expr(nested), span }])
            } else {
                self.expect_line_break("`else`")?;
                let b = self.block()?;
                self.expect(Tok::End, "to close `if`")?;
                Some(b)
            }
        } else {
            self.expect(Tok::End, "to close `if`")?;
            None
        };
        let span = start.to(self.prev_span());
        Ok(self.expr_node(ExprKind::If { cond: Box::new(cond), then, els }, span))
    }
}

//! Abstract syntax tree.
//!
//! Every expression has a unique `id`; the type checker records each
//! expression's type in a table indexed by that id, which the code
//! generator then reads.

use crate::diag::Span;

pub struct Program {
    pub funcs: Vec<Func>,
}

pub struct Func {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Block,
}

pub struct Param {
    pub name: String,
    pub span: Span,
    pub ty: TypeExpr,
}

pub struct TypeExpr {
    pub name: String,
    pub span: Span,
}

pub type Block = Vec<Stmt>;

pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

pub enum StmtKind {
    Let { name: String, name_span: Span, mutable: bool, ty: Option<TypeExpr>, value: Expr },
    Assign { name: String, name_span: Span, value: Expr },
    While { cond: Expr, body: Block },
    Return(Option<Expr>),
    Expr(Expr),
}

pub struct Expr {
    pub id: usize,
    pub kind: ExprKind,
    pub span: Span,
}

pub enum ExprKind {
    Int(i64),
    Bool(bool),
    Str(String),
    Var(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call { name: String, name_span: Span, args: Vec<Expr> },
    If { cond: Box<Expr>, then: Block, els: Option<Block> },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }
}

//! Abstract syntax tree.
//!
//! Every expression has an `id`; the type checker records each expression's
//! type in a table indexed by that id, which the code generator then reads.
//! (A compound assignment `x += 1` clones its target expression, ids
//! included; both copies get identical types, so sharing ids is harmless.)

use std::collections::{HashMap, HashSet};

use crate::diag::Span;

/// A whole program: every module's types and functions together.
/// The root file is module `""`; `import net` adds module `"net"`.
#[derive(Clone)]
pub struct Program {
    pub types: Vec<TypeDecl>,
    pub funcs: Vec<Func>,
    /// `let NAME = value` written outside functions: fixed values.
    pub consts: Vec<ConstDecl>,
    /// For each module, the modules it imports.
    pub imports: HashMap<String, Vec<String>>,
    /// The same, with where each `import` is written (for warnings).
    pub import_spans: HashMap<String, Vec<(String, Span)>>,
    /// Those that came from a folder's braces, `import controllers.{orders}`.
    pub listed_spans: HashSet<Span>,
    /// Files whose own name isn't used in a file that lists names of them,
    /// because it means something else there too (`imports::quiet`): per
    /// module, the name, and the `import` that would give it another one.
    pub quiet: HashMap<String, Vec<(String, String)>>,
    /// Imports whose module has another name program-wide: inside package
    /// `money`, `import util` is module `money$util` (src/pkg.rs). Per
    /// module: name as written -> module name.
    pub aliases: HashMap<String, HashMap<String, String>>,
    /// Copied literal -> its original (see `Module::twins`). The comparison
    /// that an `assert_eq` makes is its own.
    pub twins: HashMap<usize, usize>,
    /// Check only the bodies of generic code, each `T` standing for a type
    /// nothing is known about (generics.rs, `written`).
    pub only_generic: bool,
    /// Generic types and functions, set aside (generics.rs).
    pub templates: std::rc::Rc<crate::generics::Templates>,
    /// Names a module imports by themselves (`import stats.{average}`): per
    /// module, (name, the module's name as written there, where it's
    /// listed). Resolved by `imports::named` before checking.
    pub named: HashMap<String, Vec<(String, String, Span)>>,
    /// Names listed in braces that the file never uses: (module, name,
    /// where it's listed). Reported with the other unused code.
    pub named_unused: Vec<(String, String, Span)>,
    /// Names read in a part of a mark's function that one type or field leaves out
    /// (`if f.optional`): (name, where the function begins, where it's read). They are
    /// used in the source, whatever a copy does.
    pub left_out: Vec<(String, usize, usize)>,
    /// When the program is a test file (`*_test.bx`): your own modules,
    /// next to it, whose `private fn`s it may call, as Go's tests can call
    /// their package's unexported functions. Never a package's or the
    /// standard library's.
    pub open_privates: HashSet<String>,
    /// `extend #[Model] { ... }`: what every type with the mark gets.
    pub mark_fns: Vec<MarkFns>,
    /// `extend Type implements Interface`.
    pub implements: Vec<Implements>,
    /// The types a mark adds functions to (marks.rs).
    pub marked: Vec<crate::marks::Marked>,
    /// Imports that a mark uses: (module, the name written there).
    pub used_by_marks: HashSet<(String, String)>,
    /// `export parts.message.{Message}`: what a file offers from another
    /// (exports.rs).
    pub exports: Vec<crate::exports::Export>,
}

/// A mark on a type or a field: `#[Model(table: "orders")]` (src/marks.rs).
#[derive(Clone)]
pub struct Mark {
    /// `Model`, or `framework.Model`, also when it's listed in the import.
    pub name: String,
    /// As the file writes it.
    pub written: String,
    pub span: Span,
    pub args: Vec<Arg>,
}

/// `extend #[Model] { ... }`: functions for every type with that mark, in
/// which `Self` is the type.
#[derive(Clone)]
pub struct MarkFns {
    pub module: String,
    pub mark: String,
    pub span: Span,
    pub funcs: Vec<Func>,
}

/// One `import` line: `import stats`, `import math as m` (the module is
/// called `m` in this file), or `import stats.{average, median}` (those
/// names also work without `stats.`). A module in a folder has the folders
/// before it: `import models.order`.
#[derive(Clone)]
pub struct Import {
    pub folders: Vec<String>,
    pub module: String,
    pub span: Span,
    pub alias: Option<(String, Span)>,
    pub names: Vec<(String, Span)>,
    /// It was one of the names in a folder's braces, `import models.{Order}`:
    /// the line may bring others too.
    pub listed: bool,
    /// `export`: other files find the names in this one too (exports.rs).
    pub exported: bool,
}

impl Import {
    /// As it's written after `import`: `models.order`.
    pub fn path(&self) -> String {
        let mut p = self.folders.join(".");
        if !p.is_empty() {
            p.push('.');
        }
        p + &self.module
    }

    /// What the file calls the module: its alias, or its name.
    pub fn written(&self) -> &str {
        self.alias
            .as_ref()
            .map_or(self.module.as_str(), |(a, _)| a.as_str())
    }
}

/// One parsed file.
pub struct Module {
    pub mark_fns: Vec<MarkFns>,
    pub implements: Vec<Implements>,
    pub imports: Vec<Import>,
    pub types: Vec<TypeDecl>,
    pub funcs: Vec<Func>,
    pub consts: Vec<ConstDecl>,
    /// (copy, original): literals the parser copied (for `assert_eq`'s message),
    /// which must take the type their original gets (`100.00` as a Decimal).
    pub twins: Vec<(usize, usize)>,
    /// The span of every expression, for runtime error messages.
    pub spans: Vec<Span>,
    /// Where each `{` is that opens a block from a line of its own (`binx fmt`
    /// moves it up; a Map that starts a line stays there).
    pub low_braces: Vec<usize>,
    /// Calculations over several lines without parentheses.
    pub split_calcs: Vec<SplitCalc>,
}

/// A calculation that goes on after a line ending in an operator, without
/// parentheses around it: an error `binx check --fix` can correct.
#[derive(Clone)]
pub struct SplitCalc {
    /// The whole calculation, from its first character to its last.
    pub whole: Span,
    /// Each operator at the end of a line, and where its next value starts.
    pub ops: Vec<(Span, usize)>,
}

/// `let NAME = value` outside functions: a value fixed when the program
/// compiles (numbers, text, true/false, and arithmetic on them), usable
/// anywhere in its module and as `module.NAME` elsewhere.
#[derive(Clone)]
pub struct ConstDecl {
    pub module: String,
    pub name: String,
    pub span: Span,
    /// `let MAX: Int = 5`: the type, when written.
    pub ty: Option<TypeExpr>,
    pub value: Expr,
}

/// The `T` of `type Page[T]` or `fn first[T: Priced](...)`: stands for a
/// type that each use decides.
#[derive(Clone, Debug)]
pub struct TypeParam {
    pub name: String,
    pub span: Span,
    /// The interface its type must implement (`: Priced`).
    pub needs: Option<TypeExpr>,
}

#[derive(Clone)]
pub struct TypeDecl {
    pub module: String,
    pub name: String,
    pub name_span: Span,
    pub fields: Vec<FieldDecl>,
    /// For an `enum`: its cases, each with its own fields (`fields` is then empty).
    pub cases: Option<Vec<CaseDecl>>,
    /// `#[Sensitive]` on the whole type: every field hidden, wherever it is.
    pub sensitive: bool,
    /// `private type`, `private enum`: named only in its own file.
    pub private: bool,
    /// `#[Mark]`: the type is a mark, written `#[Name(...)]` on others.
    pub is_mark: bool,
    pub marks: Vec<Mark>,
    /// `type Page[T]`: the types each use of it decides (generics.rs).
    pub generics: Vec<TypeParam>,
    /// `Page[Order]`: the generic type it's a copy of, and for which types.
    pub of: Option<(String, Vec<TypeExpr>)>,
    /// `type FileCache implements Cache`: the interfaces it says it has.
    pub implements: Vec<TypeExpr>,
    /// For an `interface`: the functions a type must have to implement it.
    /// It's an enum besides, with a case for each type that does
    /// (interfaces.rs).
    pub interface: Option<Vec<String>>,
}

/// `extend redis.Client implements Cache { ... }`.
#[derive(Clone)]
pub struct Implements {
    pub module: String,
    pub ty: TypeExpr,
    pub interface: TypeExpr,
}

/// One case of an `enum`: `Circle(radius: Float)`, or `Empty` with no fields.
#[derive(Clone)]
pub struct CaseDecl {
    pub name: String,
    pub span: Span,
    pub fields: Vec<FieldDecl>,
    /// `Paid = "paid"`: the text it's written as; its name when there's none.
    pub text: Option<String>,
}

impl TypeDecl {
    /// The text of each case, if it's a text enum: none of its cases has
    /// fields (enums.rs).
    pub fn texts(&self) -> Option<Vec<String>> {
        let cases = self.cases.as_ref().filter(|_| self.interface.is_none())?;
        let plain = self.generics.is_empty() && self.of.is_none();
        let text = |c: &CaseDecl| c.text.clone().unwrap_or_else(|| c.name.clone());
        (plain && cases.iter().all(|c| c.fields.is_empty()))
            .then(|| cases.iter().map(text).collect())
    }
}

#[derive(Clone)]
pub struct FieldDecl {
    pub name: String,
    pub span: Span,
    pub ty: TypeExpr,
    /// `#[Sensitive]`: written as `[hidden]` by `json.encode`, `dump`, ...
    pub sensitive: bool,
    /// `private cents: Int`: only the type's own file reads it, changes it or
    /// gives it a value.
    pub private: bool,
    /// `city: String = "Montreal"`: the value when a construction by name
    /// leaves the field out (src/defaults.rs). Types' fields only.
    pub default: Option<Expr>,
    pub marks: Vec<Mark>,
}

#[derive(Clone)]
pub struct Func {
    pub module: String,
    /// `extern fn`: implemented in the C runtime (standard library only). No body.
    pub is_extern: bool,
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Block,
    /// Settings written before it: `@inline`, `@unchecked(overflow)`, ...
    pub attrs: Vec<Attr>,
    /// A method: written inside `type Owner { ... }` (or an enum). Its
    /// `name` is then `Owner$method` (`$` can't appear in BinX names, so it
    /// never clashes with a function of the module), its first parameter
    /// is `self`, and it's called only as `value.method(...)`.
    pub method: Option<Method>,
    /// `private fn` outside a type: only its own module (file) calls it.
    /// (A private method says so in `method`.)
    pub private: bool,
    /// `fn first[T](...)`: the types each call decides (generics.rs).
    pub generics: Vec<TypeParam>,
}

/// What makes a function a method.
#[derive(Clone, Debug)]
pub struct Method {
    /// The type it belongs to, as named in its module (`Order`).
    pub owner: String,
    /// The name after the dot (`total`).
    pub name: String,
    /// `private fn`: only the type's own methods can call it.
    pub private: bool,
    /// `var fn`: may change `self`; called only on a `var`. Its function
    /// gives the changed `self` back.
    pub var: bool,
    /// `var fn next(self) -> String?`: it has an answer too. Its function
    /// gives that, and leaves the changed `self` with the running process,
    /// for whoever called to take (`check::CHANGED`).
    pub answers: bool,
    /// Written in `extend Type { ... }`, outside the type: `owner` is then
    /// the type as written there (`http.Request`, `List[Int]`).
    pub extends: bool,
    /// `fn find(id: Int)`, without `self`: a function of the type, called on
    /// its name, `Order.find(1)`.
    pub on_type: bool,
    /// Added by a mark: which of `Program::marked`. It's there wherever the
    /// type is, imported or not.
    pub mark: Option<usize>,
}

impl Func {
    /// A method called on a value, which is its first parameter.
    pub fn has_self(&self) -> bool {
        self.method.as_ref().is_some_and(|m| !m.on_type)
    }

    /// The name as written in BinX: `total` for a function, `Order.total` for a method.
    pub fn shown(&self) -> String {
        match &self.method {
            Some(m) => format!("{}.{}", m.owner, m.name),
            None => self.name.clone(),
        }
        .replace(crate::generics::DOT, ".")
    }
}

/// A setting on a function: `@name` or `@name(arg, arg)`.
#[derive(Clone, Debug)]
pub struct Attr {
    pub name: String,
    pub args: Vec<String>,
    pub span: Span,
}

impl Func {
    /// Is setting `name` written on this function?
    pub fn attr(&self, name: &str) -> Option<&Attr> {
        self.attrs.iter().find(|a| a.name == name)
    }

    /// `@unchecked` and `@checked`, for code that moves from here to a function
    /// of its own.
    pub fn check_attrs(&self) -> Vec<Attr> {
        let all = self
            .attrs
            .iter()
            .filter(|a| matches!(a.name.as_str(), "unchecked" | "checked"));
        all.cloned().collect()
    }

    /// Does `@unchecked` turn off this kind of check (`overflow` or
    /// `bounds`)? A bare `@unchecked` turns off both.
    pub fn unchecked(&self, what: &str) -> bool {
        self.attr("unchecked")
            .is_some_and(|a| a.args.is_empty() || a.args.iter().any(|x| x == what))
    }

    /// Is this kind of check on in this function? `all_off` is `--unchecked`, for
    /// the whole program: the standard library (`std`) and `@checked` keep theirs.
    /// Every part that makes code asks here, so that they can't disagree.
    pub fn keeps_check(&self, what: &str, all_off: bool, std: bool) -> bool {
        std || self.attr("checked").is_some() || !(all_off || self.unchecked(what))
    }
}

#[derive(Clone)]
pub struct Param {
    pub name: String,
    pub span: Span,
    pub ty: TypeExpr,
}

#[derive(Clone, Debug)]
pub enum TypeExpr {
    Named(String, Span),
    List(Box<TypeExpr>, Span),
    /// `Map[K, V]`.
    Map(Box<TypeExpr>, Box<TypeExpr>, Span),
    Chan(Box<TypeExpr>, Span),
    /// `Received[T]`: what `ch.receive_within(ms)` answers.
    Received(Box<TypeExpr>, Span),
    Opt(Box<TypeExpr>, Span),
    /// `T!`: a T, or an error. `!` alone (`-> !`): nothing, or an error.
    Res(Option<Box<TypeExpr>>, Span),
    /// A function type: `fn(Int, String) -> Bool`.
    Fn(Vec<TypeExpr>, Option<Box<TypeExpr>>, Span),
    /// A type of yours with its types given: `Page[Order]`. generics.rs
    /// makes the copy it names, so nothing after it sees one.
    App(String, Vec<TypeExpr>, Span),
    /// A type already worked out by the checker (closures::lower).
    Known(crate::check::Type, Span),
}

/// A function type before a `?` or a `!`: `(fn(Int) -> Int)?`.
pub fn grouped(t: String) -> String {
    if t.starts_with("fn(") {
        format!("({t})")
    } else {
        t
    }
}

impl TypeExpr {
    /// `Int`, `Bool`, `Float`, `Decimal`, `String`, `Bytes` or `Byte`, whether
    /// it's written by name or it's what a `T` stands for in the copy of a
    /// generic function.
    pub fn plain(&self) -> Option<crate::check::Type> {
        use crate::check::Type;
        match self {
            TypeExpr::Named(n, _) => match n.as_str() {
                "Int" => Some(Type::Int),
                "Bool" => Some(Type::Bool),
                "Float" => Some(Type::Float),
                "Decimal" => Some(Type::Decimal),
                "String" => Some(Type::Str),
                "Bytes" => Some(Type::Bytes),
                "Byte" => Some(Type::Byte),
                _ => None,
            },
            TypeExpr::Known(t, _) => matches!(
                t,
                Type::Int
                    | Type::Bool
                    | Type::Float
                    | Type::Decimal
                    | Type::Str
                    | Type::Bytes
                    | Type::Byte
            )
            .then(|| t.clone()),
            _ => None,
        }
    }

    /// The type as it would be written, built from its parts (types the
    /// compiler inferred have no source text of their own).
    pub fn written(&self) -> String {
        self.written_as(&|t| format!("{t:?}"))
    }

    /// What's inside a `T?`, or the type itself.
    pub fn inside(&self) -> &TypeExpr {
        match self {
            TypeExpr::Opt(x, _) => x,
            t => t,
        }
    }

    /// The same, with `known` naming the types that are worked out already.
    pub fn written_as(&self, known: &dyn Fn(&crate::check::Type) -> String) -> String {
        match self {
            TypeExpr::Named(n, _) => n.clone(),
            TypeExpr::List(x, _) => format!("List[{}]", x.written_as(known)),
            TypeExpr::Map(k, v, _) => {
                format!("Map[{}, {}]", k.written_as(known), v.written_as(known))
            }
            TypeExpr::Chan(x, _) => format!("Channel[{}]", x.written_as(known)),
            TypeExpr::Received(x, _) => format!("Received[{}]", x.written_as(known)),
            TypeExpr::App(n, given, _) => {
                let given: Vec<String> = given.iter().map(|t| t.written_as(known)).collect();
                format!("{n}[{}]", given.join(", "))
            }
            TypeExpr::Opt(x, _) => format!("{}?", grouped(x.written_as(known))),
            TypeExpr::Res(Some(x), _) => format!("{}!", grouped(x.written_as(known))),
            TypeExpr::Res(None, _) => "!".into(),
            TypeExpr::Fn(ps, r, _) => {
                let ps: Vec<String> = ps.iter().map(|p| p.written_as(known)).collect();
                match r {
                    Some(r) => format!("fn({}) -> {}", ps.join(", "), r.written_as(known)),
                    None => format!("fn({})", ps.join(", ")),
                }
            }
            TypeExpr::Known(t, _) => known(t),
        }
    }

    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named(_, s)
            | TypeExpr::List(_, s)
            | TypeExpr::Map(_, _, s)
            | TypeExpr::Chan(_, s)
            | TypeExpr::Received(_, s)
            | TypeExpr::App(_, _, s)
            | TypeExpr::Opt(_, s)
            | TypeExpr::Res(_, s)
            | TypeExpr::Fn(_, _, s)
            | TypeExpr::Known(_, s) => *s,
        }
    }
}

pub type Block = Vec<Stmt>;

#[derive(Clone)]
pub struct ClosureParam {
    pub name: String,
    pub span: Span,
    pub ty: Option<TypeExpr>,
}

#[derive(Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone)]
pub enum StmtKind {
    Let {
        name: String,
        name_span: Span,
        mutable: bool,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    /// `target` is a place: a variable, optionally followed by `.field` / `[index]` steps.
    Assign {
        target: Expr,
        value: Expr,
    },
    While {
        cond: Expr,
        body: Block,
    },
    For {
        var: String,
        var_span: Span,
        iter: ForIter,
        body: Block,
    },
    Break,
    Continue,
    /// `spawn f(args)`: run the call in a new lightweight process.
    Spawn(Expr),
    Return(Option<Expr>),
    Expr(Expr),
}

#[derive(Clone)]
pub enum ForIter {
    List(Expr),
    /// `start..end`, end exclusive.
    Range(Expr, Expr),
}

#[derive(Clone)]
pub struct Expr {
    pub id: usize,
    pub kind: ExprKind,
    pub span: Span,
}

/// `for i, x in xs`: the hidden name of `xs`, looked at once, before the loop
/// (`Parser::numbered`). No program can write such a name.
pub const PAIRS: &str = "_$pairs";

/// Is this the hidden list or Map of a loop with two names?
pub fn is_pairs(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Var(n) if n.starts_with(PAIRS))
}

/// How the failure is called inside several `catch` in a row (`catch_each`
/// in the parser). No program can write such a name.
pub const CAUGHT: &str = "_$caught";

#[derive(Clone)]
pub enum ExprKind {
    Int(i64),
    /// A Float literal, as f64 bits.
    Float(u64),
    /// `{key: value, ...}`; `{}` is an empty Map.
    Map(Vec<(Expr, Expr)>),
    /// A whole-number literal too large for an Int: an error unless it is
    /// used as a Decimal (then `check::literals` makes it one).
    BigInt,
    /// A Decimal literal: only made by `check::literals`, from a number
    /// literal used where a Decimal is expected.
    Decimal(crate::decimal::Dec),
    Bool(bool),
    Str(String),
    None,
    Var(String),
    /// `"text {expr} text"`
    Interp(Vec<InterpPart>),
    List(Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `a ?? b`: the value inside optional `a`, or `b` if it is none.
    Coalesce(Box<Expr>, Box<Expr>),
    /// `a ?: b`: text, a List or a Map `a`, or `b` when `a` is empty.
    Elvis(Box<Expr>, Box<Expr>),
    /// A function call or a struct construction.
    Call {
        name: String,
        name_span: Span,
        args: Vec<Arg>,
    },
    /// `recv.name(args)`: a built-in method, a function of the receiver's
    /// module (`conn.write(x)` = `write(conn, x)`), or `module.function(args)`.
    Method {
        recv: Box<Expr>,
        name: String,
        name_span: Span,
        args: Vec<Arg>,
    },
    Field {
        base: Box<Expr>,
        name: String,
        name_span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then: Block,
        els: Option<Block>,
    },
    Match {
        scrut: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// `call()?`: the value of a `T!`, or return its error from the
    /// function at once.
    Try(Box<Expr>),
    /// `call() catch ...`: the value of a `T!`, or what to do when it
    /// failed. `kind` limits it to one failure kind (other kinds pass up
    /// to the caller), `bind` names the `Error`. A fallback value
    /// (`fetch() catch cached()`) is a body of one expression. Rewritten
    /// into a `match` after checking (`check::lower_failures`).
    Catch {
        value: Box<Expr>,
        kind: Option<(String, Span)>,
        bind: Option<(String, Span)>,
        body: Block,
    },
    /// A closure: `fn(x: Int) => x * 2`, or `fn(order: Order) -> Bool { ... }`.
    /// Parameter types may be left out where the expected function type
    /// gives them. It copies the variables it uses when it's created
    /// (`check::lower_closures` makes it a function and a value).
    Closure {
        params: Vec<ClosureParam>,
        ret: Option<TypeExpr>,
        body: Block,
    },
    /// Written only by `closures::lower`: the machine address of a
    /// function (an Int), stored in a closure's first field.
    CodeAddr(String),
    /// Written only by `closures::lower`: a closure's captured values (a
    /// struct whose first field is a `CodeAddr`), used as a function value.
    AsFunc(Box<Expr>, TypeExpr),
    /// `spawn f(args)` used as a value: starts the process and gives its
    /// `Process` handle (see std/process.bx).
    Spawn(Box<Expr>),
}

#[derive(Clone)]
pub struct Arg {
    pub name: Option<(String, Span)>,
    pub value: Expr,
}

#[derive(Clone)]
pub enum InterpPart {
    Lit(String),
    Expr(Expr),
}

#[derive(Clone)]
pub struct Arm {
    pub pat: Pattern,
    pub pat_span: Span,
    pub body: Block,
    /// `"sat", "sun" -> x`: the arm of `"sat"` has the body of the next one.
    pub as_next: bool,
}

#[derive(Clone, PartialEq)]
pub enum Pattern {
    Wildcard,
    None,
    /// `some(name)`; name may be `_`.
    Some(String),
    Int(i64),
    Str(String),
    Bool(bool),
    /// A case of an `enum`: `Circle(r)` binds the case's fields in order
    /// (`_` skips one); `Empty` is a case with no fields.
    Case(String, Vec<String>),
}

/// How the variable starts that keeps what a `some(...)` holds while its
/// patterns are tried (parser.rs, `look_inside`).
pub const HELD: &str = "$held";

impl Pattern {
    /// Every name the pattern binds: `n` in `some(n)`, `ok(n)`, `err(n)` and
    /// `Circle(n)` (`_` included). An analysis that follows variables by name
    /// must ask this, not look at one kind of pattern: a name it misses looks
    /// like it's bound once when it's bound twice.
    pub fn binds(&self) -> &[String] {
        match self {
            Pattern::Some(n) => std::slice::from_ref(n),
            Pattern::Case(_, names) => names,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UnOp {
    Neg,
    Not,
    /// `~x`: every bit flipped.
    BitNot,
    /// Which case of its enum a value is, as an Int that only `==` looks at.
    /// Written only by `lists::lower`.
    Case,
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
    /// Bit operators, on Ints only.
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    /// `+%`, `-%`, `*%`: Int arithmetic that wraps around instead of
    /// stopping on overflow, on purpose (hashes, checksums, random numbers).
    WrapAdd,
    WrapSub,
    WrapMul,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::WrapAdd => "+%",
            BinOp::WrapSub => "-%",
            BinOp::WrapMul => "*%",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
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

/// A place that can be assigned to: `root(.field | [index])*`.
pub struct Place<'a> {
    pub root: &'a str,
    pub root_span: Span,
    pub steps: Vec<Step<'a>>,
}

pub enum Step<'a> {
    /// Field access; `base_id` is the id of the expression the field is read from.
    Field { base_id: usize, name: &'a str },
    /// `id` is the id of the indexing expression (its type is the item's);
    /// `base_id` the id of what is indexed (a List or a Map).
    Index {
        id: usize,
        base_id: usize,
        index: &'a Expr,
    },
}

/// Interprets an expression as a place, if it is one.
pub fn as_place(e: &Expr) -> Option<Place<'_>> {
    match &e.kind {
        ExprKind::Var(name) => Some(Place {
            root: name,
            root_span: e.span,
            steps: Vec::new(),
        }),
        ExprKind::Field { base, name, .. } => {
            let mut p = as_place(base)?;
            p.steps.push(Step::Field {
                base_id: base.id,
                name,
            });
            Some(p)
        }
        ExprKind::Index { base, index } => {
            let mut p = as_place(base)?;
            p.steps.push(Step::Index {
                id: e.id,
                base_id: base.id,
                index,
            });
            Some(p)
        }
        _ => None,
    }
}

/// Calls `f` on every expression of every function, outermost first.
pub fn each_expr_mut(prog: &mut Program, f: &mut impl FnMut(&mut Expr)) {
    for func in &mut prog.funcs {
        each_expr_in_mut(&mut func.body, f);
    }
}

/// Does `name` get a `let` or a `var` in this block itself?
pub fn declares(b: &Block, name: &str) -> bool {
    b.iter()
        .any(|s| matches!(&s.kind, StmtKind::Let { name: n, .. } if n == name))
}

/// A block with names of its own, as a line of another one: `match 0 { _ -> { ... } }`.
pub fn inner_block(body: Block, node: &mut dyn FnMut(ExprKind, Span) -> Expr) -> Stmt {
    let span = match (body.first(), body.last()) {
        (Some(a), Some(z)) => a.span.to(z.span),
        _ => Span::new(0, 0),
    };
    let scrut = Box::new(node(ExprKind::Int(0), span));
    let arms = vec![Arm {
        pat: Pattern::Wildcard,
        pat_span: span,
        body,
        as_next: false,
    }];
    Stmt {
        kind: StmtKind::Expr(node(ExprKind::Match { scrut, arms }, span)),
        span,
    }
}

/// Every expression in a block, outer ones first.
pub fn each_expr_in_mut(b: &mut Block, f: &mut impl FnMut(&mut Expr)) {
    fn block(b: &mut Block, f: &mut impl FnMut(&mut Expr)) {
        for s in b {
            match &mut s.kind {
                StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
                    expr(value, f)
                }
                StmtKind::Return(v) => {
                    if let Some(v) = v {
                        expr(v, f);
                    }
                }
                StmtKind::Assign { target, value } => {
                    expr(target, f);
                    expr(value, f);
                }
                StmtKind::While { cond, body } => {
                    expr(cond, f);
                    block(body, f);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::List(x) => expr(x, f),
                        ForIter::Range(a, b) => {
                            expr(a, f);
                            expr(b, f);
                        }
                    }
                    block(body, f);
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    fn expr(e: &mut Expr, f: &mut impl FnMut(&mut Expr)) {
        f(e);
        match &mut e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Decimal(_)
            | ExprKind::BigInt
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_) => {}
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        expr(x, f);
                    }
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|x| expr(x, f)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    expr(k, f);
                    expr(v, f);
                }
            }
            ExprKind::Unary(_, x)
            | ExprKind::Try(x)
            | ExprKind::Spawn(x)
            | ExprKind::AsFunc(x, _) => expr(x, f),
            ExprKind::CodeAddr(_) => {}
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                expr(l, f);
                expr(r, f);
            }
            ExprKind::Call { args, .. } => args.iter_mut().for_each(|a| expr(&mut a.value, f)),
            ExprKind::Method { recv, args, .. } => {
                expr(recv, f);
                args.iter_mut().for_each(|a| expr(&mut a.value, f));
            }
            ExprKind::Field { base, .. } => expr(base, f),
            ExprKind::Index { base, index } => {
                expr(base, f);
                expr(index, f);
            }
            ExprKind::If { cond, then, els } => {
                expr(cond, f);
                block(then, f);
                if let Some(b) = els {
                    block(b, f);
                }
            }
            ExprKind::Match { scrut, arms } => {
                expr(scrut, f);
                for a in arms {
                    block(&mut a.body, f);
                }
            }
            ExprKind::Catch { value, body, .. } => {
                expr(value, f);
                block(body, f);
            }
            ExprKind::Closure { body, .. } => block(body, f),
        }
    }
    block(b, f);
}

/// Does `b` give `name` to something new anywhere: a `let`, a loop's variable, a closure's
/// parameter, what a pattern or a `catch` names?
pub fn names_anew(b: &Block, name: &str) -> bool {
    fn in_expr(e: &Expr, name: &str) -> bool {
        let here = match &e.kind {
            ExprKind::Match { arms, .. } => {
                arms.iter().any(|a| a.pat.binds().iter().any(|n| n == name))
            }
            ExprKind::Catch {
                bind: Some((n, _)), ..
            } => n == name,
            ExprKind::Closure { params, .. } => params.iter().any(|p| p.name == name),
            _ => false,
        };
        // `each_child` is for what comes after these two are rewritten.
        match &e.kind {
            ExprKind::Catch { value, body, .. } => {
                return here || in_expr(value, name) || names_anew(body, name);
            }
            ExprKind::Closure { body, .. } => return here || names_anew(body, name),
            _ => {}
        }
        let found = std::cell::Cell::new(here);
        each_child(
            e,
            &mut |x| found.set(found.get() || in_expr(x, name)),
            &mut |b| found.set(found.get() || names_anew(b, name)),
        );
        found.get()
    }
    b.iter().any(|s| match &s.kind {
        StmtKind::Let { name: n, value, .. } => n == name || in_expr(value, name),
        StmtKind::Assign { target, value } => in_expr(target, name) || in_expr(value, name),
        StmtKind::While { cond, body } => in_expr(cond, name) || names_anew(body, name),
        StmtKind::For {
            var, iter, body, ..
        } => {
            var == name
                || match iter {
                    ForIter::List(x) => in_expr(x, name),
                    ForIter::Range(a, b) => in_expr(a, name) || in_expr(b, name),
                }
                || names_anew(body, name)
        }
        StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => in_expr(e, name),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    })
}

/// Calls `f` on `b` and every block inside it, outermost first: bodies
/// of loops, `if`, `match` and `catch`, and of closures when
/// `into_closures` (a closure's `return` is its own, not the function's).
pub fn each_block_mut(b: &mut Block, into_closures: bool, f: &mut impl FnMut(&mut Block)) {
    fn block(b: &mut Block, c: bool, f: &mut impl FnMut(&mut Block)) {
        f(b);
        for s in b.iter_mut() {
            match &mut s.kind {
                StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
                    expr(value, c, f)
                }
                StmtKind::Return(v) => {
                    if let Some(v) = v {
                        expr(v, c, f);
                    }
                }
                StmtKind::Assign { target, value } => {
                    expr(target, c, f);
                    expr(value, c, f);
                }
                StmtKind::While { cond, body } => {
                    expr(cond, c, f);
                    block(body, c, f);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::List(x) => expr(x, c, f),
                        ForIter::Range(a, b) => {
                            expr(a, c, f);
                            expr(b, c, f);
                        }
                    }
                    block(body, c, f);
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    fn expr(e: &mut Expr, c: bool, f: &mut impl FnMut(&mut Block)) {
        match &mut e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Decimal(_)
            | ExprKind::BigInt
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_)
            | ExprKind::CodeAddr(_) => {}
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        expr(x, c, f);
                    }
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|x| expr(x, c, f)),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    expr(k, c, f);
                    expr(v, c, f);
                }
            }
            ExprKind::Unary(_, x)
            | ExprKind::Try(x)
            | ExprKind::Spawn(x)
            | ExprKind::AsFunc(x, _) => expr(x, c, f),
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                expr(l, c, f);
                expr(r, c, f);
            }
            ExprKind::Call { args, .. } => args.iter_mut().for_each(|a| expr(&mut a.value, c, f)),
            ExprKind::Method { recv, args, .. } => {
                expr(recv, c, f);
                args.iter_mut().for_each(|a| expr(&mut a.value, c, f));
            }
            ExprKind::Field { base, .. } => expr(base, c, f),
            ExprKind::Index { base, index } => {
                expr(base, c, f);
                expr(index, c, f);
            }
            ExprKind::If { cond, then, els } => {
                expr(cond, c, f);
                block(then, c, f);
                if let Some(b) = els {
                    block(b, c, f);
                }
            }
            ExprKind::Match { scrut, arms } => {
                expr(scrut, c, f);
                for a in arms {
                    block(&mut a.body, c, f);
                }
            }
            ExprKind::Catch { value, body, .. } => {
                expr(value, c, f);
                block(body, c, f);
            }
            ExprKind::Closure { body, .. } => {
                if c {
                    block(body, c, f)
                }
            }
        }
    }
    block(b, into_closures, f);
}

/// Every expression of a block, outermost first.
pub fn each_expr<'a>(b: &'a Block, f: &mut dyn FnMut(&'a Expr)) {
    for s in b {
        match &s.kind {
            StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
                each_inside(value, f)
            }
            StmtKind::Return(v) => {
                if let Some(v) = v {
                    each_inside(v, f)
                }
            }
            StmtKind::Assign { target, value } => {
                each_inside(target, f);
                each_inside(value, f);
            }
            StmtKind::While { cond, body } => {
                each_inside(cond, f);
                each_expr(body, f);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::List(x) => each_inside(x, f),
                    ForIter::Range(a, b) => {
                        each_inside(a, f);
                        each_inside(b, f);
                    }
                }
                each_expr(body, f);
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

/// `e` and every expression inside it, outermost first.
pub fn each_inside<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    each_inside(x, f);
                }
            }
        }
        ExprKind::List(items) => items.iter().for_each(|x| each_inside(x, f)),
        ExprKind::Map(entries) => {
            for (k, v) in entries {
                each_inside(k, f);
                each_inside(v, f);
            }
        }
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) | ExprKind::AsFunc(x, _) => {
            each_inside(x, f)
        }
        ExprKind::CodeAddr(_) => {}
        ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
            each_inside(l, f);
            each_inside(r, f);
        }
        ExprKind::Call { args, .. } => args.iter().for_each(|a| each_inside(&a.value, f)),
        ExprKind::Method { recv, args, .. } => {
            each_inside(recv, f);
            args.iter().for_each(|a| each_inside(&a.value, f));
        }
        ExprKind::Field { base, .. } => each_inside(base, f),
        ExprKind::Index { base, index } => {
            each_inside(base, f);
            each_inside(index, f);
        }
        ExprKind::If { cond, then, els } => {
            each_inside(cond, f);
            each_expr(then, f);
            if let Some(b) = els {
                each_expr(b, f);
            }
        }
        ExprKind::Match { scrut, arms } => {
            each_inside(scrut, f);
            for a in arms {
                each_expr(&a.body, f);
            }
        }
        ExprKind::Catch { value, body, .. } => {
            each_inside(value, f);
            each_expr(body, f);
        }
        ExprKind::Closure { body, .. } => each_expr(body, f),
        _ => {}
    }
}

/// Whether a `break` in `body` ends the loop it is the body of: one in it,
/// or in an `if` or `match` inside it, but not in a nested loop (that one's
/// own).
pub fn may_break(body: &Block) -> bool {
    fn block(b: &Block) -> bool {
        b.iter().any(|s| match &s.kind {
            StmtKind::Break => true,
            StmtKind::While { .. } | StmtKind::For { .. } | StmtKind::Continue => false,
            StmtKind::Let { value, .. } | StmtKind::Spawn(value) | StmtKind::Expr(value) => {
                expr(value)
            }
            StmtKind::Return(v) => v.as_ref().is_some_and(expr),
            StmtKind::Assign { target, value } => expr(target) || expr(value),
        })
    }
    fn expr(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::If { cond, then, els } => {
                expr(cond) || block(then) || els.as_ref().is_some_and(block)
            }
            ExprKind::Match { scrut, arms } => expr(scrut) || arms.iter().any(|a| block(&a.body)),
            ExprKind::Catch { value, body, .. } => expr(value) || block(body),
            ExprKind::Interp(parts) => parts
                .iter()
                .any(|p| matches!(p, InterpPart::Expr(x) if expr(x))),
            ExprKind::List(items) => items.iter().any(expr),
            ExprKind::Map(entries) => entries.iter().any(|(k, v)| expr(k) || expr(v)),
            ExprKind::Unary(_, x)
            | ExprKind::Try(x)
            | ExprKind::Spawn(x)
            | ExprKind::AsFunc(x, _) => expr(x),
            // A `break` in a closure's body leaves a loop inside it.
            ExprKind::Closure { .. } | ExprKind::CodeAddr(_) => false,
            ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
                expr(l) || expr(r)
            }
            ExprKind::Call { args, .. } => args.iter().any(|a| expr(&a.value)),
            ExprKind::Method { recv, args, .. } => {
                expr(recv) || args.iter().any(|a| expr(&a.value))
            }
            ExprKind::Field { base, .. } => expr(base),
            ExprKind::Index { base, index } => expr(base) || expr(index),
            // No catch-all: a new kind of expression must be added here.
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None
            | ExprKind::Var(_) => false,
        }
    }
    block(body)
}

/// Calls `f` on each direct sub-expression of `e` and `g` on each block it holds.
pub fn each_child(e: &Expr, f: &mut dyn FnMut(&Expr), g: &mut dyn FnMut(&Block)) {
    match &e.kind {
        ExprKind::Interp(parts) => parts.iter().for_each(|p| {
            if let InterpPart::Expr(x) = p {
                f(x);
            }
        }),
        ExprKind::List(items) => items.iter().for_each(|x| f(x)),
        ExprKind::Map(entries) => entries.iter().for_each(|(k, v)| {
            f(k);
            f(v);
        }),
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) | ExprKind::AsFunc(x, _) => {
            f(x)
        }
        ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
            f(l);
            f(r);
        }
        ExprKind::Call { args, .. } => args.iter().for_each(|a| f(&a.value)),
        ExprKind::Method { recv, args, .. } => {
            f(recv);
            args.iter().for_each(|a| f(&a.value));
        }
        ExprKind::Field { base, .. } => f(base),
        ExprKind::Index { base, index } => {
            f(base);
            f(index);
        }
        ExprKind::If { cond, then, els } => {
            f(cond);
            g(then);
            if let Some(b) = els {
                g(b);
            }
        }
        ExprKind::Match { scrut, arms } => {
            f(scrut);
            arms.iter().for_each(|a| g(&a.body));
        }
        // Named one by one, so a new kind can't be forgotten here.
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::BigInt
        | ExprKind::Decimal(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None
        | ExprKind::Var(_)
        | ExprKind::CodeAddr(_) => {}
        ExprKind::Catch { .. } | ExprKind::Closure { .. } => {
            unreachable!("rewritten once checked (check.rs, closures.rs)")
        }
    }
}

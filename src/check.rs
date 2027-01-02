//! Type checker.
//!
//! Records the type of every expression (by id) for the code generator and
//! enforces BinX's safety rules: no implicit conversions (except wrapping a
//! value into an optional), immutable `let`, no use of an optional without
//! checking it, exhaustive `match`, and every path of a function returns a
//! value of its declared type.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::decimal::Dec;
use crate::diag::{Diag, SourceMap, Span};
use crate::generics::{self, Asked, Of, Templates, Wanted, ABSOLUTE};
use crate::held;
use crate::interfaces::{Case, Has, Inside, Put};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Type {
    Int,
    /// A 64-bit IEEE 754 floating-point number. Kept as its bit pattern in
    /// general registers and memory, like an Int.
    Float,
    /// An exact base-10 number (runtime/decimal.c): a heap value, like a String.
    Decimal,
    Bool,
    /// Only as the item type of a list: `List[Byte]` keeps one byte per
    /// item, as a List[Bool] does. Read, an item is an Int; stored, an Int
    /// is checked to be 0 to 255 (`Checked::to_byte`). No value has this type.
    Byte,
    Str,
    /// Raw bytes (0 to 255 each), not necessarily text. At run time the
    /// same object as a String (runtime/bx.h BxStr), so `byte(i)`, `+` and
    /// `==` share its code; only text-only operations are kept away.
    Bytes,
    /// No value (functions without `-> Type`, loops, assignments).
    Unit,
    /// Something that never finishes normally (`return`, `break`, ...).
    /// Inside List/Opt it stands for "unknown yet": `[]` is List(Never), `none` is Opt(Never).
    Never,
    Struct(usize),
    /// An `enum`: index into `Checked::enums`. At run time a value is one of
    /// its cases, each a struct of its own (`StructInfo::case_of`).
    Enum(usize),
    List(Box<Type>),
    /// Keys (Int or String) to values, in insertion order (runtime/map.c).
    Map(Box<Type>, Box<Type>),
    /// A channel between processes. Unlike every other value it is shared:
    /// copies of a channel refer to the same channel.
    Chan(Box<Type>),
    /// A running (or finished) process, from `spawn` used as a value. Shared
    /// like a channel: at run time it is the channel closed when it ends.
    Proc,
    Opt(Box<Type>),
    /// A function value: a function, or a closure with the values it copied
    /// (src/closures.rs).
    Func(Vec<Type>, Box<Type>),
    /// Only as a parameter type: accepts any value, which the caller converts
    /// to JSON text. Inside the function the parameter is a String.
    Json,
}

impl Type {
    /// More than a number, a Bool or a text: a string can't hold it with
    /// `{...}`, and `assert_eq`'s message shows it as `dump` does.
    pub fn shown_whole(&self) -> bool {
        !matches!(
            self,
            Type::Int | Type::Float | Type::Decimal | Type::Bool | Type::Str | Type::Never
        )
    }
}

/// What reading an item of a list gives: the item, or for a Byte an Int.
pub fn read_as(item: &Type) -> Type {
    match item {
        Type::Byte => Type::Int,
        t => t.clone(),
    }
}

/// Whether a list keeps its items as single bytes: Bools and Bytes.
pub fn byte_sized(item: &Type) -> bool {
    matches!(item, Type::Bool | Type::Byte)
}

/// Values of these types live on the heap and are reference counted.
pub fn is_ref(t: &Type) -> bool {
    matches!(
        t,
        Type::Str
            // A function value points to an object: a closure's copies of
            // what it uses, or an immortal one for a named function.
            | Type::Func(..)
            | Type::Bytes
            | Type::Decimal
            | Type::Struct(_)
            | Type::Enum(_)
            | Type::List(_)
            | Type::Map(..)
            | Type::Chan(_)
            | Type::Proc
            | Type::Opt(_)
    )
}

impl Checked {
    /// Can a message of this channel lead back to the channel itself (a type
    /// with a channel of its own type, or a function or a Process, which may
    /// hold anything)? Only such channels can form loops (runtime/sched.c).
    /// `item` is Never where the type wasn't known yet: then it might.
    pub fn channel_loops(&self, item: &Type) -> bool {
        let mut seen: Vec<&Type> = Vec::new();
        let mut todo: Vec<&Type> = vec![item];
        while let Some(t) = todo.pop() {
            if matches!(t, Type::Chan(x) if **x == *item)
                || matches!(t, Type::Func(..) | Type::Proc | Type::Never)
            {
                return true;
            }
            if seen.contains(&t) {
                continue;
            }
            seen.push(t);
            match t {
                Type::Struct(s) => todo.extend(self.structs[*s].fields.iter().map(|(_, t)| t)),
                Type::Enum(e) => {
                    for c in &self.enums[*e].cases {
                        todo.extend(self.structs[*c].fields.iter().map(|(_, t)| t));
                    }
                }
                Type::List(t) | Type::Opt(t) | Type::Chan(t) => todo.push(t),
                Type::Map(_, v) => todo.push(v),
                _ => {}
            }
        }
        false
    }
}

/// Optionals of these types are stored as a heap "box" (null = none).
pub fn needs_box(t: &Type) -> bool {
    matches!(t, Type::Int | Type::Float | Type::Bool)
}

fn contains_never(t: &Type) -> bool {
    match t {
        Type::Never => true,
        Type::List(x) | Type::Chan(x) | Type::Opt(x) => contains_never(x),
        Type::Map(k, v) => contains_never(k) || contains_never(v),
        _ => false,
    }
}

/// `(fn(Int) -> Int)?`
fn may_be_missing(t: &Type) -> bool {
    matches!(t, Type::Opt(x) if matches!(**x, Type::Func(..)))
}

fn uncallable_yet(name: &str, at: Span) -> Diag {
    Diag::new(
        format!("`{name}` may be missing: it can't be called yet"),
        at,
    )
    .help(format!(
        "see whether it's there: `match {name} {{ some(f) -> f(...)  none -> ... }}`"
    ))
}

/// Can a value of type `a` be used where `e` is expected?
/// `Some(true)` means yes, after wrapping it into a boxed optional.
pub fn compat(a: &Type, e: &Type) -> Option<bool> {
    if a == e || *a == Type::Never {
        return Some(false);
    }
    match (a, e) {
        (Type::List(x), Type::List(_))
        | (Type::Chan(x), Type::Chan(_))
        | (Type::Opt(x), Type::Opt(_))
            if **x == Type::Never =>
        {
            Some(false)
        }
        // `if missing { none } else { [] }` is a List[Int]?. (Both kinds of list are
        // the same in memory, so nothing has to be wrapped again.)
        (Type::Opt(x), Type::Opt(y))
            if matches!(**x, Type::List(_) | Type::Map(..)) && compat(x, y) == Some(false) =>
        {
            Some(false)
        }
        // `{}` fits any Map; `{"a": []}` a Map[String, List[Int]].
        (Type::Map(k, _), Type::Map(..)) if **k == Type::Never => Some(false),
        (Type::Map(k1, v1), Type::Map(k2, v2)) if k1 == k2 && compat(v1, v2) == Some(false) => {
            Some(false)
        }
        // `[[]]` is a List[List[Int]].
        (Type::List(x), Type::List(y)) if compat(x, y) == Some(false) => Some(false),
        (_, Type::Opt(inner)) if !matches!(a, Type::Opt(_) | Type::Unit) => {
            compat(a, inner).map(|_| needs_box(inner))
        }
        _ => None,
    }
}

fn join2(a: &Type, b: &Type) -> Option<Type> {
    if compat(a, b).is_some() {
        return Some(b.clone());
    }
    if compat(b, a).is_some() {
        return Some(a.clone());
    }
    let none = Type::Opt(Box::new(Type::Never));
    let plain = |t: &Type| !matches!(t, Type::Opt(_) | Type::Unit | Type::Never);
    if *a == none && plain(b) {
        return Some(Type::Opt(Box::new(b.clone())));
    }
    if *b == none && plain(a) {
        return Some(Type::Opt(Box::new(a.clone())));
    }
    // `none`, `[]` and then `[1]`: what the first two gave is an empty list, if anything.
    for (maybe, full) in [(a, b), (b, a)] {
        if let (Type::Opt(x), Type::List(_) | Type::Map(..)) = (maybe, full) {
            if compat(x, full) == Some(false) {
                return Some(Type::Opt(Box::new(full.clone())));
            }
        }
    }
    None
}

pub struct StructInfo {
    /// Display name, qualified outside the root module (`net.Conn`).
    pub name: String,
    pub module: String,
    pub fields: Vec<(String, Type)>,
    /// For the case of an enum: (enum index, the case's position in it).
    pub case_of: Option<(usize, usize)>,
    /// For the case of an interface: the type it's for. In machine code the
    /// value of such a case is that type's own object, with no box around it:
    /// an object already says what it is (interfaces.rs).
    pub same: Option<usize>,
}

/// An `enum`: its name and its cases, as indexes into `Checked::structs`
/// (each case is stored like a struct of its own, so native code tells the
/// cases apart by their descriptor, with no extra tag field).
#[derive(Clone, Debug)]
pub struct EnumInfo {
    pub name: String,
    pub module: String,
    pub cases: Vec<usize>,
    /// The text of each case, for an enum whose cases all have no fields
    /// (enums.rs); empty for any other.
    pub texts: Vec<String>,
}

/// A number that stands for `t` in this program (named channels check
/// that everyone using a name agrees on what it carries).
pub fn type_id(t: &Type) -> i64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{t:?}").bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    h as i64
}

/// A field's default value, for reading a type from text that leaves the
/// field out: field `field` of type `sid`, and the function that gives its
/// value (defaults.rs).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDefault {
    pub sid: usize,
    pub field: usize,
    pub sym: String,
}

/// What a call or method call refers to, resolved by the checker for the code generator.
#[derive(Clone, Debug)]
pub enum Callee {
    Print,
    /// `dump(values...)` (`stop` false) or `dd(values...)` (`stop` true): prints
    /// any values readably for debugging; `dd` then stops the program.
    Dump {
        stop: bool,
    },
    /// `panic(message)`: stops the process with the message and where it was called.
    Panic,
    /// Creating a value of a `type`.
    Ctor(usize),
    /// A function. `ext` = implemented in C: arguments are borrowed, not handed over.
    /// For a `Method` node, `ufcs` means the receiver is the first argument
    /// (`conn.write(x)`); otherwise the receiver was a module name (`net.listen(80)`).
    Func {
        sym: String,
        ext: bool,
        ufcs: bool,
    },
    Len,
    Push,
    /// Index into `STR_METHODS`.
    StrMethod(usize),
    /// Index into `INT_METHODS`.
    IntMethod(usize),
    /// Index into `FLOAT_METHODS`.
    FloatMethod(usize),
    /// Index into `DEC_METHODS`.
    DecMethod(usize),
    /// Index into `BYTES_METHODS`.
    BytesMethod(usize),
    MapHas,
    MapRemove,
    MapKeys,
    MapValues,
    /// `channel()`, with its item type (Never while it isn't known).
    ChanNew(Type),
    /// `channel_named("mailer")`: the channel's item type, known once the
    /// call is used where a `Channel[T]` is wanted.
    ChanNamed(Type),
    ChanSend,
    ChanRecv,
    /// `ch.send_within(x, ms)`: did it go in?
    ChanSendWithin,
    /// `ch.receive_within(ms)`.
    ChanRecvWithin,
    /// `.value()` on what `receive_within` answered: the message, or none.
    ReceivedValue,
    ChanClose,
    /// A `select` (`select_rest` in the parser), with a time limit or not:
    /// the number of the first channel that has something. And what it had.
    Select(bool),
    SelectGot,
    /// Calling a function stored in a variable or parameter.
    Indirect,
    /// `json.decode(text)`: the result type (`T?`) is the expression's
    /// type. With the default values the text may leave to the type.
    JsonDecode(Vec<FieldDefault>),
    /// `List.filled(count, value)`: a new list of `count` copies of `value`.
    ListFilled,
    /// `String.from_bytes(list)`: `none` unless every item is 0 to 255 and
    /// together they are valid UTF-8.
    StrFromBytes,
    /// `Bytes.from_list(list)`: `none` unless every item is 0 to 255.
    BytesFromList,
    /// `xs.join(sep)` on a `List[String]`.
    ListJoin,
    /// Index into `LIST_TOOLS`: `xs.sort()`, `xs.pop()`...
    ListTool(usize),
    /// `xs.sort_with(before)`: sorted by a function written in BinX
    /// (`lists::lower`).
    ListSortWith,
    /// `xs.map(change)`: the results of a function (lists.rs).
    ListMap,
    /// `xs.filter(keep)`: the items for which a function says true.
    ListFilter,
    /// `error(message)` or a failure kind like `NotFound(message)`: the
    /// `err` case of a result, holding an `Error`. `kind` is the struct of
    /// the `Failure` case; `fields` says a second argument gives the
    /// error's `fields` map (otherwise it is empty). `kept` says it's
    /// wanted as an `Error`, a value like any other: then it isn't inside
    /// an `err`.
    MakeError {
        kind: usize,
        fields: bool,
        kept: bool,
    },
    /// `$reraise(e)`, written by `lower_failures` for `catch NotFound`:
    /// another kind of failure goes on to the caller unchanged.
    Reraise,
    /// `$main_failed(message, code)`, written by `lower_failures` for
    /// `fn main() -> !`: prints `error: message` and exits with `code`.
    MainFailed,
    /// `$changed()`, right after a call of a `var fn` with an answer: the
    /// changed value, which that left with the running process.
    Changed,
}

/// What stands for one of PHP's `mb_` functions: a String is always UTF-8, and
/// what goes by characters is in the `text` package.
fn for_mb(name: &str) -> String {
    let package = "from github.com/binx-packages/text";
    match name {
        "mb_strlen" => format!("`name.len()` counts bytes; for characters: `text.code_point_count(name)`, {package}"),
        "mb_substr" => format!("`text.slice_code_points(name, 0, 3)`, {package}"),
        "mb_strtoupper" => format!("`name.upper()` changes a to z; for every letter: `text.upper(name)`, {package}"),
        "mb_strtolower" => format!("`name.lower()` changes A to Z; for every letter: `text.lower(name)`, {package}"),
        "mb_str_split" => format!("`text.graphemes(name)`, {package}"),
        "mb_strpos" => "`name.find(\"é\")`: a String is always UTF-8".into(),
        "mb_strrpos" => "`name.find_last(\"é\")`: a String is always UTF-8".into(),
        "mb_str_pad" => "`name.pad_left(8, \" \")` and `name.pad_right(8, \" \")` count characters".into(),
        "mb_check_encoding" => "a String is always valid UTF-8; `bytes.to_string()` gives none when bytes aren't".into(),
        _ => format!("a String is always UTF-8, and its own methods never cut a letter in half; what goes by characters is in the `text` package, {package}"),
    }
}

/// The searches that take a second value, the byte to begin at: a method of its
/// own in the tables (`$find_from`), and one in the editor.
pub fn takes_from(method: &str) -> bool {
    matches!(method, "find" | "find_any" | "find_any_ignoring_case")
}

/// Parameter/result types of built-in methods.
#[derive(Clone, Copy)]
pub enum BT {
    Int,
    Float,
    Bool,
    Str,
    OptInt,
    OptFloat,
    Dec,
    OptDec,
    ListStr,
    ListBytes,
    /// List[Byte].
    ByteList,
    Bytes,
    OptStr,
}

impl BT {
    pub fn ty(self) -> Type {
        match self {
            BT::Int => Type::Int,
            BT::Float => Type::Float,
            BT::Bool => Type::Bool,
            BT::Str => Type::Str,
            BT::OptInt => Type::Opt(Box::new(Type::Int)),
            BT::OptFloat => Type::Opt(Box::new(Type::Float)),
            BT::Dec => Type::Decimal,
            BT::OptDec => Type::Opt(Box::new(Type::Decimal)),
            BT::ListStr => Type::List(Box::new(Type::Str)),
            BT::ListBytes => Type::List(Box::new(Type::Bytes)),
            BT::ByteList => Type::List(Box::new(Type::Byte)),
            BT::Bytes => Type::Bytes,
            BT::OptStr => Type::Opt(Box::new(Type::Str)),
        }
    }
}

/// What a list tool takes, item types aside.
#[derive(Clone, Copy, PartialEq)]
pub enum LP {
    Int,
    Item,
    /// One key for each item (`$sort_by`).
    Keys,
    /// Another list of the same type (`append`).
    Items,
    /// A whole number to store as bytes.
    Number,
    Bytes,
}

/// What it gives.
#[derive(Clone, Copy, PartialEq)]
pub enum LR {
    Unit,
    Bool,
    OptInt,
    Item,
    OptItem,
    List,
    Bytes,
}

/// The last argument of its C function, known when compiling.
#[derive(Clone, Copy, PartialEq)]
pub enum LX {
    Nothing,
    /// What an item is stored as (`list_kind`).
    Kind,
    /// Whether an optional item is a box.
    Box,
    /// How items compare.
    ByItem,
    /// How keys compare.
    ByKey,
}

/// A method of `List` in the runtime (runtime/list.c).
pub struct ListTool {
    pub name: &'static str,
    pub sym: &'static str,
    /// It changes the list, which must be in a `var`.
    pub edits: bool,
    pub params: &'static [LP],
    pub ret: LR,
    pub extra: LX,
    pub example: &'static str,
}

const fn list_tool(
    (name, sym): (&'static str, &'static str),
    edits: bool,
    params: &'static [LP],
    ret: LR,
    extra: LX,
    example: &'static str,
) -> ListTool {
    ListTool {
        name,
        sym,
        edits,
        params,
        ret,
        extra,
        example,
    }
}

pub const LIST_TOOLS: &[ListTool] = &[
    list_tool(
        ("contains", "_bx_list_contains"),
        false,
        &[LP::Item],
        LR::Bool,
        LX::ByItem,
        "if cities.contains(\"Laval\") {",
    ),
    list_tool(
        ("find", "_bx_list_find"),
        false,
        &[LP::Item],
        LR::OptInt,
        LX::ByItem,
        "let at = cities.find(\"Laval\") ?? -1",
    ),
    list_tool(
        ("first", "_bx_list_first"),
        false,
        &[],
        LR::OptItem,
        LX::Box,
        "let next = queue.first() ?? \"nobody\"",
    ),
    list_tool(
        ("last", "_bx_list_last"),
        false,
        &[],
        LR::OptItem,
        LX::Box,
        "let newest = orders.last()",
    ),
    list_tool(
        ("slice", "_bx_list_slice"),
        false,
        &[LP::Int, LP::Int],
        LR::List,
        LX::Kind,
        "let page = orders.slice(0, 20)",
    ),
    list_tool(
        ("sort", "_bx_list_sort"),
        true,
        &[],
        LR::Unit,
        LX::ByItem,
        "cities.sort()",
    ),
    list_tool(
        ("$sort_by", "_bx_list_sort_by"),
        true,
        &[LP::Keys],
        LR::Unit,
        LX::ByKey,
        "",
    ),
    list_tool(
        ("reverse", "_bx_list_reverse"),
        true,
        &[],
        LR::Unit,
        LX::Nothing,
        "cities.reverse()",
    ),
    list_tool(
        ("pop", "_bx_list_pop"),
        true,
        &[],
        LR::OptItem,
        LX::Box,
        "let last = stack.pop()",
    ),
    list_tool(
        ("insert", "_bx_list_insert"),
        true,
        &[LP::Int, LP::Item],
        LR::Unit,
        LX::Kind,
        "queue.insert(0, \"Ana\")",
    ),
    list_tool(
        ("remove_at", "_bx_list_remove_at"),
        true,
        &[LP::Int],
        LR::Item,
        LX::Nothing,
        "let gone = queue.remove_at(0)",
    ),
    list_tool(
        ("truncate", "_bx_list_truncate"),
        true,
        &[LP::Int],
        LR::Unit,
        LX::Nothing,
        "top.truncate(10)",
    ),
    list_tool(
        ("append", "_bx_list_add_all"),
        true,
        &[LP::Items],
        LR::Unit,
        LX::Kind,
        "cities.append([\"Laval\", \"Gatineau\"])",
    ),
    // The same of a List[Byte], given Bytes.
    list_tool(
        ("$append_bytes", "_bx_list_append"),
        true,
        &[LP::Bytes],
        LR::Unit,
        LX::Nothing,
        "",
    ),
    list_tool(
        ("to_bytes", "_bx_list_to_bytes"),
        false,
        &[],
        LR::Bytes,
        LX::Nothing,
        "let done = out.to_bytes()",
    ),
    // A whole number as 2, 4 or 8 bytes: at the end, or over the bytes at a position.
    list_tool(
        ("push_int16_be", "_bx_list_push_int16_be"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int16_be(300)",
    ),
    list_tool(
        ("push_int16_le", "_bx_list_push_int16_le"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int16_le(300)",
    ),
    list_tool(
        ("push_int32_be", "_bx_list_push_int32_be"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int32_be(300)",
    ),
    list_tool(
        ("push_int32_le", "_bx_list_push_int32_le"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int32_le(300)",
    ),
    list_tool(
        ("push_int64_be", "_bx_list_push_int64_be"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int64_be(300)",
    ),
    list_tool(
        ("push_int64_le", "_bx_list_push_int64_le"),
        true,
        &[LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.push_int64_le(300)",
    ),
    list_tool(
        ("set_int16_be", "_bx_list_set_int16_be"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int16_be(0, out.len())",
    ),
    list_tool(
        ("set_int16_le", "_bx_list_set_int16_le"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int16_le(0, out.len())",
    ),
    list_tool(
        ("set_int32_be", "_bx_list_set_int32_be"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int32_be(0, out.len())",
    ),
    list_tool(
        ("set_int32_le", "_bx_list_set_int32_le"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int32_le(0, out.len())",
    ),
    list_tool(
        ("set_int64_be", "_bx_list_set_int64_be"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int64_be(0, out.len())",
    ),
    list_tool(
        ("set_int64_le", "_bx_list_set_int64_le"),
        true,
        &[LP::Int, LP::Number],
        LR::Unit,
        LX::Nothing,
        "out.set_int64_le(0, out.len())",
    ),
];

/// The tools that only a `List[Byte]` has.
pub const BYTE_TOOLS: &[&str] = &[
    "to_bytes",
    "push_int16_be",
    "push_int16_le",
    "push_int32_be",
    "push_int32_le",
    "push_int64_be",
    "push_int64_le",
    "set_int16_be",
    "set_int16_le",
    "set_int32_be",
    "set_int32_le",
    "set_int64_be",
    "set_int64_le",
];

/// How values of `t` compare in runtime/list.c (its BY_...), if they have an
/// order: numbers by size, text and Bytes byte by byte.
pub fn order_of(t: &Type) -> Option<i64> {
    match t {
        Type::Int | Type::Byte => Some(0),
        Type::Float => Some(1),
        Type::Str | Type::Bytes => Some(2),
        Type::Decimal => Some(3),
        _ => None,
    }
}

/// The last argument of a tool's C function, for a list of `item`.
/// `list_kind`: how its items are stored.
pub fn list_extra(tool: &ListTool, item: &Type, key: Option<&Type>, kind: i64) -> Option<i64> {
    match tool.extra {
        LX::Nothing => None,
        LX::Kind => Some(kind),
        LX::Box => Some(needs_box(&read_as(item)) as i64),
        // (A Bool is looked for as a number.)
        LX::ByItem => Some(order_of(item).unwrap_or(0)),
        LX::ByKey => Some(key.and_then(order_of).unwrap_or(0)),
    }
}

pub struct BuiltinMethod {
    pub name: &'static str,
    /// C function in the runtime: receiver and arguments are borrowed, result is owned.
    pub sym: &'static str,
    pub params: &'static [BT],
    pub ret: BT,
}

pub const STR_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod {
        name: "starts_with",
        sym: "bx_str_starts_with",
        params: &[BT::Str],
        ret: BT::Bool,
    },
    BuiltinMethod {
        name: "ends_with",
        sym: "bx_str_ends_with",
        params: &[BT::Str],
        ret: BT::Bool,
    },
    BuiltinMethod {
        name: "contains",
        sym: "bx_str_contains",
        params: &[BT::Str],
        ret: BT::Bool,
    },
    BuiltinMethod {
        name: "find",
        sym: "bx_str_find",
        params: &[BT::Str],
        ret: BT::OptInt,
    },
    // `find` with a place to begin: see `takes_from`.
    BuiltinMethod {
        name: "$find_from",
        sym: "bx_str_find_from",
        params: &[BT::Str, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_last",
        sym: "bx_str_find_last",
        params: &[BT::Str],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_any",
        sym: "bx_str_find_any",
        params: &[BT::ListStr],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "$find_any_from",
        sym: "bx_str_find_any_from",
        params: &[BT::ListStr, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_any_ignoring_case",
        sym: "bx_str_find_any_ignoring_case",
        params: &[BT::ListStr],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "$find_any_ignoring_case_from",
        sym: "bx_str_find_any_ignoring_case_from",
        params: &[BT::ListStr, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "byte",
        sym: "bx_str_byte",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "slice",
        sym: "bx_str_slice",
        params: &[BT::Int, BT::Int],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "split",
        sym: "bx_str_split",
        params: &[BT::Str],
        ret: BT::ListStr,
    },
    BuiltinMethod {
        name: "trim",
        sym: "bx_str_trim",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "trim_start",
        sym: "bx_str_trim_start",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "trim_end",
        sym: "bx_str_trim_end",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "lower",
        sym: "bx_str_lower",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "upper",
        sym: "bx_str_upper",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "replace",
        sym: "bx_str_replace",
        params: &[BT::Str, BT::Str],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "repeat",
        sym: "bx_str_repeat",
        params: &[BT::Int],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "pad_left",
        sym: "bx_str_pad_left",
        params: &[BT::Int, BT::Str],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "pad_right",
        sym: "bx_str_pad_right",
        params: &[BT::Int, BT::Str],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "to_int",
        sym: "bx_str_to_int",
        params: &[],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "to_float",
        sym: "bx_str_to_float",
        params: &[],
        ret: BT::OptFloat,
    },
    BuiltinMethod {
        name: "to_decimal",
        sym: "bx_str_to_decimal",
        params: &[],
        ret: BT::OptDec,
    },
    BuiltinMethod {
        name: "to_bytes",
        sym: "bx_str_to_bytes",
        params: &[],
        ret: BT::Bytes,
    },
];

/// Methods of `Bytes` (besides `len`). `byte` must keep the name: the back
/// ends read it inline, as for a String.
pub const BYTES_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod {
        name: "byte",
        sym: "bx_str_byte",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "slice",
        sym: "bx_bytes_slice",
        params: &[BT::Int, BT::Int],
        ret: BT::Bytes,
    },
    // `for rec in b.records(100)`: see records.rs, which makes that loop
    // read the buffer in place.
    BuiltinMethod {
        name: "records",
        sym: "bx_bytes_records",
        params: &[BT::Int],
        ret: BT::ListBytes,
    },
    // Only made by records.rs (no BinX name has a `$`): a read outside a
    // record read in place stops with the error a copy of the record would
    // give. `$oob_byte(i, size)`, `$oob_read(at, width, size)`.
    BuiltinMethod {
        name: "$oob_byte",
        sym: "bx_bytes_oob_byte",
        params: &[BT::Int, BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "$oob_read",
        sym: "bx_bytes_oob_read",
        params: &[BT::Int, BT::Int, BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "find",
        sym: "bx_str_find",
        params: &[BT::Bytes],
        ret: BT::OptInt,
    },
    // `find` with a place to begin: see `takes_from`.
    BuiltinMethod {
        name: "$find_from",
        sym: "bx_str_find_from",
        params: &[BT::Bytes, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_last",
        sym: "bx_str_find_last",
        params: &[BT::Bytes],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_any",
        sym: "bx_str_find_any",
        params: &[BT::ListStr],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "$find_any_from",
        sym: "bx_str_find_any_from",
        params: &[BT::ListStr, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "find_any_ignoring_case",
        sym: "bx_str_find_any_ignoring_case",
        params: &[BT::ListStr],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "$find_any_ignoring_case_from",
        sym: "bx_str_find_any_ignoring_case_from",
        params: &[BT::ListStr, BT::Int],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "to_string",
        sym: "bx_bytes_to_string",
        params: &[],
        ret: BT::OptStr,
    },
    BuiltinMethod {
        name: "to_string_lossy",
        sym: "bx_bytes_to_string_lossy",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "to_list",
        sym: "bx_bytes_to_list",
        params: &[],
        ret: BT::ByteList,
    },
    BuiltinMethod {
        name: "hex",
        sym: "bx_bytes_hex",
        params: &[],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "int16_be",
        sym: "bx_bytes_int16_be",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "int32_be",
        sym: "bx_bytes_int32_be",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "int64_be",
        sym: "bx_bytes_int64_be",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "uint16_be",
        sym: "bx_bytes_uint16_be",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "uint32_be",
        sym: "bx_bytes_uint32_be",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "int16_le",
        sym: "bx_bytes_int16_le",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "int32_le",
        sym: "bx_bytes_int32_le",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "int64_le",
        sym: "bx_bytes_int64_le",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "uint16_le",
        sym: "bx_bytes_uint16_le",
        params: &[BT::Int],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "uint32_le",
        sym: "bx_bytes_uint32_le",
        params: &[BT::Int],
        ret: BT::Int,
    },
];

pub const INT_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod {
        name: "to_float",
        sym: "bx_int_to_float",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "to_decimal",
        sym: "bx_int_to_decimal",
        params: &[],
        ret: BT::Dec,
    },
];

pub const FLOAT_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod {
        name: "abs",
        sym: "bx_float_abs",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "sqrt",
        sym: "bx_float_sqrt",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "floor",
        sym: "bx_float_floor",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "ceil",
        sym: "bx_float_ceil",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "round",
        sym: "bx_float_round",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "trunc",
        sym: "bx_float_trunc",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "min",
        sym: "bx_float_min",
        params: &[BT::Float],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "max",
        sym: "bx_float_max",
        params: &[BT::Float],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "multiply_add",
        sym: "bx_float_multiply_add",
        params: &[BT::Float, BT::Float],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "to_int",
        sym: "bx_float_to_int",
        params: &[],
        ret: BT::OptInt,
    },
    BuiltinMethod {
        name: "is_nan",
        sym: "bx_float_is_nan",
        params: &[],
        ret: BT::Bool,
    },
    BuiltinMethod {
        name: "fixed",
        sym: "bx_float_fixed",
        params: &[BT::Int],
        ret: BT::Str,
    },
    BuiltinMethod {
        name: "to_decimal",
        sym: "bx_float_to_decimal",
        params: &[],
        ret: BT::OptDec,
    },
];

/// Decimal methods. Rounding takes the number of decimal places to keep.
pub const DEC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod {
        name: "round",
        sym: "bx_dec_round",
        params: &[BT::Int],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "round_even",
        sym: "bx_dec_round_even",
        params: &[BT::Int],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "trunc",
        sym: "bx_dec_trunc",
        params: &[BT::Int],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "floor",
        sym: "bx_dec_floor",
        params: &[BT::Int],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "ceil",
        sym: "bx_dec_ceil",
        params: &[BT::Int],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "abs",
        sym: "bx_dec_abs",
        params: &[],
        ret: BT::Dec,
    },
    BuiltinMethod {
        name: "places",
        sym: "bx_dec_places",
        params: &[],
        ret: BT::Int,
    },
    BuiltinMethod {
        name: "to_float",
        sym: "bx_dec_to_float",
        params: &[],
        ret: BT::Float,
    },
    BuiltinMethod {
        name: "to_int",
        sym: "bx_dec_to_int",
        params: &[],
        ret: BT::OptInt,
    },
];

/// `s.byte(i)` on a String or Bytes: read inline by the back ends.
pub fn is_byte_method(c: &Callee) -> bool {
    match c {
        Callee::StrMethod(i) => STR_METHODS[*i].name == "byte",
        Callee::BytesMethod(i) => BYTES_METHODS[*i].name == "byte",
        _ => false,
    }
}

/// Names that always mean the type BinX brings, so no program can declare
/// its own. (`Byte` isn't here: it only means something inside `List[Byte]`.)
const BUILT_IN: [&str; 13] = [
    "Int", "Float", "Decimal", "Bool", "String", "Bytes", "List", "Map", "Channel", "Received",
    "Process", "Json", "Error",
];

/// The built-in methods of values of type `t`.
pub fn builtin_table(t: &Type) -> &'static [BuiltinMethod] {
    match t {
        Type::Int => INT_METHODS,
        Type::Float => FLOAT_METHODS,
        Type::Decimal => DEC_METHODS,
        Type::Str => STR_METHODS,
        Type::Bytes => BYTES_METHODS,
        _ => &[],
    }
}

impl Checked {
    /// The `ok` case to finish with when a function returns `!` and its body
    /// ends without a result of its own: written `-> !`.
    pub fn unit_ok_of(&self, ret: &Option<TypeExpr>) -> Option<usize> {
        let ok = self.unit_ok?;
        match ret {
            Some(TypeExpr::Res(None, _)) => Some(ok),
            _ => None,
        }
    }

    /// Is `t` always an object, one that says what it is? Then the `ok` case
    /// of `t!` is the value itself, with no box around it: whatever isn't
    /// the `err` case went well (codegen.rs, `if_err`).
    pub fn unboxed(&self, t: &Type) -> bool {
        match t {
            Type::Str | Type::Bytes | Type::Struct(_) | Type::List(_) | Type::Map(..) => true,
            Type::Enum(eid) => !self.enums[*eid].cases.contains(&self.err_sid),
            _ => false,
        }
    }

    /// Is the case `sid` the `ok` of a result, holding something or not?
    fn ok_of(&self, sid: usize) -> Option<Option<&Type>> {
        let (eid, 0) = self.structs[sid].case_of? else {
            return None;
        };
        let result = self.enums[eid].cases.get(1) == Some(&self.err_sid);
        result.then(|| self.structs[sid].fields.first().map(|(_, t)| t))
    }

    /// Is it the `ok` of a value with no box around it?
    pub fn ok_is_value(&self, sid: usize) -> bool {
        self.ok_of(sid).flatten().is_some_and(|t| self.unboxed(t))
    }

    /// Is it the `ok` of a `!`, which holds nothing?
    pub fn is_plain_ok(&self, sid: usize) -> bool {
        self.ok_of(sid) == Some(None)
    }

    /// The texts of an enum that has them (enums.rs).
    pub fn texts(&self, t: &Type) -> Option<&[String]> {
        match t {
            Type::Enum(eid) => Some(&self.enums[*eid].texts[..]).filter(|t| !t.is_empty()),
            _ => None,
        }
    }

    /// For the case of an enum that has a text: its place in the enum.
    pub fn text_case(&self, sid: usize) -> Option<usize> {
        let (eid, tag) = self.structs[sid].case_of?;
        (!self.enums[eid].texts.is_empty()).then_some(tag)
    }

    /// The text of that case.
    pub fn case_text(&self, sid: usize) -> Option<&str> {
        let (eid, tag) = self.structs[sid].case_of?;
        self.enums[eid].texts.get(tag).map(String::as_str)
    }

    /// Is this the standard library's `time.Time` (JSON writes it as text)?
    /// Where `name` is declared, for the file `module`: another one, when an
    /// `import` or `export` with braces brings it.
    pub fn brought_from<'a>(&'a self, module: &'a str, name: &str) -> &'a str {
        brought(&self.brought, module, name)
    }

    pub fn is_time(&self, sid: usize) -> bool {
        is_time_struct(&self.structs[sid].name)
    }

    /// May a value of type `t` hold a connection, itself or in its fields,
    /// cases or items? Giving it to a process gives it the connection too
    /// (conns_given, runtime/sched.c).
    pub fn holds_conn(&self, t: &Type) -> bool {
        let mut todo = vec![t];
        let mut seen = HashSet::new();
        while let Some(t) = todo.pop() {
            match t {
                Type::Struct(sid) if seen.insert(*sid) => {
                    if conn_bit(&self.structs[*sid].name) & !(OPEN_OTHER | OPEN_DB) != 0 {
                        return true;
                    }
                    todo.extend(self.structs[*sid].fields.iter().map(|(_, t)| t));
                }
                Type::Enum(eid) => {
                    for &sid in &self.enums[*eid].cases {
                        if seen.insert(sid) {
                            todo.extend(self.structs[sid].fields.iter().map(|(_, t)| t));
                        }
                    }
                }
                Type::List(x) | Type::Opt(x) | Type::Map(_, x) => todo.push(x),
                // Among what it copied.
                Type::Func(..) => return true,
                _ => {}
            }
        }
        false
    }
}

impl Checked {
    /// May a value of type `t` hold something open: a connection, a listener
    /// or a file? (A function may, among what it copied.) Sending one, or
    /// spawning with it, leaves it to others too (handed_on, runtime/sched.c).
    pub fn holds_open(&self, t: &Type) -> bool {
        let mut todo = vec![t];
        let mut seen = HashSet::new();
        while let Some(t) = todo.pop() {
            match t {
                Type::Func(..) => return true,
                Type::Struct(sid) if seen.insert(*sid) => {
                    if conn_bit(&self.structs[*sid].name) != 0 {
                        return true;
                    }
                    todo.extend(self.structs[*sid].fields.iter().map(|(_, t)| t));
                }
                Type::Enum(eid) => {
                    for &sid in &self.enums[*eid].cases {
                        if seen.insert(sid) {
                            todo.extend(self.structs[sid].fields.iter().map(|(_, t)| t));
                        }
                    }
                }
                Type::List(x) | Type::Opt(x) | Type::Map(_, x) => todo.push(x),
                _ => {}
            }
        }
        false
    }
}

/// The bit of a type whose first field is another open handle.
const OPEN_OTHER: u64 = 1 << 61;
/// The bit of a type that is an open database, or a statement of one.
const OPEN_DB: u64 = 1 << 60;

/// Is it a connection, or something else that is open? The bit that says so in
/// its descriptor's mask (CONN_NET and those after it in runtime/bx.h), else 0.
pub fn conn_bit(name: &str) -> u64 {
    match name {
        "net.Conn" => 1 << 63,
        "tls.Conn" => 1 << 62,
        "fs.File" | "net.Listener" | "net.Udp" | "net.UdpConn" => OPEN_OTHER,
        "sqlite.Conn" | "sqlite.Statement" => OPEN_DB,
        _ => 0,
    }
}

/// `time.Time` by its display name.
/// By file and name: the file that a name brought by an `import` with braces
/// comes from.
type Brought = HashMap<(String, String), String>;

fn brought<'a>(all: &'a Brought, module: &'a str, name: &str) -> &'a str {
    let mut at = module;
    // (A file can bring what another one brought: never in a circle, which
    // `imports` and `exports` refuse.)
    while let Some(next) = all.get(&(at.to_string(), name.to_string())) {
        at = next;
    }
    at
}

pub fn is_time_struct(name: &str) -> bool {
    name == "time.Time"
}

pub struct Checked {
    /// The private fields of each type that has any, for the editor's lists.
    pub private_fields: HashMap<usize, Vec<String>>,
    /// Copies of generic code to make before the next check.
    pub asked: Asked,
    /// (module, import) pairs that the module uses.
    pub used_imports: HashSet<(String, String)>,
    /// `x.m(...)` calls of `var fn`s, to become `x = x.m(...)`.
    pub var_calls: Vec<usize>,
    /// Of those, the ones with an answer (`Method::answers`).
    pub answer_calls: Vec<usize>,
    /// Texts with `{name}` left in them, where `name` is a variable
    /// (quotes.rs), and that name.
    pub braces: Vec<(Span, String)>,
    /// Lines that calculate something nobody uses: errors in the code as
    /// written (calc.rs), not in what a later pass made of it.
    pub nowhere: Vec<Diag>,
    /// Uses of constants, to become calls of their hidden functions.
    pub const_uses: Vec<usize>,
    /// Expressions that pass their failure up by themselves, and `catch`
    /// expressions (whether what they handle is `!`): `lower_failures`
    /// rewrites both, and the program is checked again.
    pub auto_try: Vec<usize>,
    /// `==` and `!=` between two values of a type, an enum, a list or a Map
    /// (their type): `lists::lower` writes the function that compares them.
    pub deep_eqs: HashMap<usize, Type>,
    /// Enums inside a string or given to `print` (which enum): `enums::lower`
    /// puts their text there.
    pub enum_texts: HashMap<usize, usize>,
    /// Calls ending a `-> !` function whose value is dropped: a `return`
    /// goes after each (see `lower_failures`).
    pub drop_tails: Vec<usize>,
    /// Calls on a value or a type (`q.where("a")`, `Query.select(4)`) of what's named with
    /// a reserved word: where the name is, and the function's full name
    /// (`shop.Query$where`). For `binx upgrade`, which renames both.
    pub reserved_calls: Vec<(Span, String)>,
    pub catches: Vec<(usize, bool)>,
    pub types: Vec<Type>,
    /// Expressions whose Int/Bool value must be boxed into an optional.
    pub wrap: Vec<bool>,
    /// Expressions stored in a `List[Byte]` that could be outside 0 to 255:
    /// checked when the program runs.
    pub to_byte: Vec<bool>,
    /// Expressions whose value becomes the `ok` case of a `T!` result: the
    /// case's struct (applied after `wrap`).
    pub okwrap: Vec<Option<usize>>,
    /// `T!` results: the struct of the built-in `Error` type, and of the
    /// `err` case that every result type shares (so an error passes from
    /// one result type to another unchanged, as `?` does).
    pub error_sid: usize,
    /// For each `T!`, by its enum: the T (Unit for `!`).
    pub result_inner: HashMap<usize, Type>,
    /// Enum -> T, for the `Received[T]` enums.
    /// Which of `enums` are interfaces (interfaces.rs).
    pub interfaces: HashSet<usize>,
    pub received_inner: HashMap<usize, Type>,
    pub err_sid: usize,
    /// The `ok` case of `!` (nothing, or an error), if a program uses it:
    /// a `-> !` function that finishes, or `return`s, gives this.
    pub unit_ok: Option<usize>,
    pub structs: Vec<StructInfo>,
    /// What each Call / Method expression calls.
    pub callees: Vec<Option<Callee>>,
    /// Expressions that name a function used as a value: its symbol.
    pub fnrefs: Vec<Option<String>>,
    /// Each closure (by expression): its types and the variables it copies.
    pub closures: HashMap<usize, ClosureInfo>,
    /// Function values to wrap in one of another shape, by expression
    /// (`closures::lower` does).
    pub adapted: HashMap<usize, Adapted>,
    /// `req.validated()`, by expression: what `closures::lower` makes of it.
    pub filled: HashMap<usize, Filled>,
    /// The SQL written in calls of a database driver, for `dbcheck`.
    pub queries: Vec<crate::rows::Query>,
    /// Database queries whose rows fill a type, and those with their values
    /// inside the SQL, by expression: `rows::lower` rewrites both.
    pub rows: HashMap<usize, crate::rows::Filled>,
    pub valued: HashMap<usize, crate::rows::Valued>,
    /// SQL with numbers written into it, by expression: what each of them needs around it.
    pub joined: HashMap<usize, Vec<crate::sql::Joined>>,
    /// Where names brought by an `import` with braces are declared.
    pub brought: Brought,
    /// What `extend` added: the functions of each type and method name.
    pub extended: HashMap<(Type, String), Vec<String>>,
    /// Those of them that are a part of the type, seen wherever it is.
    pub parts: HashMap<String, String>,
    /// Arguments passed to a `Json` parameter: the type to encode.
    pub json: Vec<Option<Type>>,
    /// Of those, the ones given to `json.encode_with_secrets`: written with
    /// their `#[Sensitive]` fields as they are.
    pub json_reveal: HashSet<usize>,
    /// Per type (by struct index), which fields are hidden by
    /// `#[Sensitive]`: empty when none is.
    pub hidden: Vec<Vec<bool>>,
    /// Unused variables and imports (errors, reported after checking).
    pub unused: Vec<Unused>,
    /// Whole-number literals used as Floats (`half(3)`): `float_literals`
    /// turns them into Float literals before code is generated.
    pub float_lits: Vec<usize>,
    /// Number literals used as Decimals (`price * 1.05`): `literals` turns
    /// them into Decimal literals, read exactly from their source text.
    pub dec_lits: Vec<usize>,
    /// Where `dd` and `dump` are called: allowed by `binx run`, `binx test`
    /// and the playground, refused by `binx build`.
    pub debug_calls: Vec<Span>,
    /// `channel()` with no size: (where, its module), for binx.json's
    /// `"processes": {"channels": "sized"}`.
    pub unsized_chans: Vec<(Span, String)>,
    pub enums: Vec<EnumInfo>,
    /// Cases with no fields written without parentheses (`Empty`,
    /// `shapes.Empty`): `literals` turns them into calls (`Empty()`).
    pub case_values: Vec<usize>,
    /// Texts written where an enum is wanted, `language("pt-BR")`: the case
    /// each one is, by its program-wide name. `literals` writes the case.
    pub text_cases: HashMap<usize, String>,
    /// The same in the arms of a `match`: (the `match`, which arm).
    pub text_arms: HashMap<(usize, usize), String>,
    /// Expressions proven safe by construction (records.rs): no overflow
    /// check on their `+ - *`, and as an index, no bounds check.
    pub proven: HashSet<usize>,
    /// The `if`s (by id) that guard a read in a record read in place
    /// (records.rs): `if i >= 0 and i <= size - width { read } else { error }`.
    pub guards: HashMap<usize, ViewGuard>,
}

/// One guard of a read in place, for `range_loop` in llvm.rs, which can
/// test it once before a loop as it does an index.
#[derive(Clone, Debug)]
pub struct ViewGuard {
    /// The variable holding the record's size, and the read's width.
    pub size: String,
    pub width: i64,
    /// The `+ - *` of the index's other copies in the `if`: they can't
    /// overflow when the tested one doesn't.
    pub ops: Vec<usize>,
}

/// Rewrites the number literals the checker gave another type: whole
/// numbers used as Floats (`Checked::float_lits`) and numbers used as
/// Decimals (`Checked::dec_lits`, read exactly from the source text, so
/// `0.1` is exactly one tenth). Every back end then sees ordinary literals.
/// The exit code of a program whose `main` fails with each kind (the BSD
/// `sysexits.h` codes scripts and service managers know).
pub const FAILURE_EXIT_CODES: [i64; 7] = [66, 65, 77, 77, 75, 69, 1];

/// `fn main() -> !`: the user's `main` becomes `main$`, and a new `main`
/// calls it; when it fails, the program prints `error: message` on
/// standard error and exits with the code for its kind. False when `main`
/// can't fail.
fn lower_main(prog: &mut Program, next_id: &mut usize) -> bool {
    let Some(i) = prog
        .funcs
        .iter()
        .position(|f| f.module.is_empty() && f.name == "main" && f.ret.is_some())
    else {
        return false;
    };
    let span = prog.funcs[i].name_span;
    let mut fresh = |kind: ExprKind| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let stmt = |kind: StmtKind| Stmt { kind, span };
    let inner = fresh(ExprKind::Call {
        name: "main$".into(),
        name_span: span,
        args: Vec::new(),
    });
    let var = |fresh: &mut dyn FnMut(ExprKind) -> Expr| fresh(ExprKind::Var("_$main_err".into()));
    let e1 = var(&mut fresh);
    let message = fresh(ExprKind::Field {
        base: Box::new(e1),
        name: "message".into(),
        name_span: span,
    });
    let e2 = var(&mut fresh);
    let kind = fresh(ExprKind::Field {
        base: Box::new(e2),
        name: "kind".into(),
        name_span: span,
    });
    let mut arms = Vec::new();
    for (k, code) in FAILURE_KINDS.iter().zip(FAILURE_EXIT_CODES) {
        let n = fresh(ExprKind::Int(code));
        arms.push(Arm {
            pat: Pattern::Case((*k).into(), Vec::new()),
            pat_span: span,
            as_next: false,
            body: vec![stmt(StmtKind::Expr(n))],
        });
    }
    let code = fresh(ExprKind::Match {
        scrut: Box::new(kind),
        arms,
    });
    let failed = fresh(ExprKind::Call {
        name: "$main_failed".into(),
        name_span: span,
        args: vec![
            Arg {
                name: None,
                value: message,
            },
            Arg {
                name: None,
                value: code,
            },
        ],
    });
    let body_match = fresh(ExprKind::Match {
        scrut: Box::new(inner),
        arms: vec![
            Arm {
                pat: Pattern::Case("ok".into(), Vec::new()),
                pat_span: span,
                as_next: false,
                body: Vec::new(),
            },
            Arm {
                pat: Pattern::Case("err".into(), vec!["_$main_err".into()]),
                pat_span: span,
                as_next: false,
                body: vec![stmt(StmtKind::Expr(failed))],
            },
        ],
    });
    let mut wrapper = prog.funcs[i].clone();
    wrapper.ret = None;
    wrapper.attrs = Vec::new();
    wrapper.body = vec![stmt(StmtKind::Expr(body_match))];
    prog.funcs[i].name = "main$".into();
    prog.funcs.push(wrapper);
    true
}

/// Rewrites what `check` found into ordinary BinX, to be checked again:
///
/// - a failure passed up by itself becomes `x?`;
/// - `x catch e { body }` becomes `match x { ok(v) -> v  err(e) -> { body } }`;
/// - `x catch NotFound(e) { body }` handles only that kind: its `err` arm
///   matches `e.kind`, and any other kind is returned unchanged.
///
/// False when there was nothing to rewrite.
/// `x.m(...)` of a `var fn` becomes `x = x.m(...)`; a constant's name
/// becomes a call of its hidden function (consts.rs). True if any changed.
fn lower_methods_and_consts(prog: &mut Program, checked: &Checked, next_id: &mut usize) -> bool {
    if checked.var_calls.is_empty() && checked.const_uses.is_empty() {
        return false;
    }
    let consts: HashSet<usize> = checked.const_uses.iter().copied().collect();
    let mut fresh = |kind: ExprKind, span: Span| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let mut renamed: HashMap<usize, usize> = HashMap::new();
    crate::ast::each_expr_mut(prog, &mut |e| {
        if !consts.contains(&e.id) {
            return;
        }
        let old = e.id;
        let span = e.span;
        e.kind = match std::mem::replace(&mut e.kind, ExprKind::None) {
            ExprKind::Var(name) => ExprKind::Call {
                name: crate::consts::hidden(&name),
                name_span: span,
                args: Vec::new(),
            },
            ExprKind::Field {
                base,
                name,
                name_span,
            } => ExprKind::Method {
                recv: base,
                name: crate::consts::hidden(&name),
                name_span,
                args: Vec::new(),
            },
            other => other,
        };
        // A new id: the call gets its own entries when checked again.
        e.id = fresh(ExprKind::None, span).id;
        renamed.insert(old, e.id);
    });
    // `assert_eq(DAYS, ["mon"])`: its message still knows its copy of `DAYS`.
    let now = |id: usize| renamed.get(&id).copied().unwrap_or(id);
    let twins = std::mem::take(&mut prog.twins);
    prog.twins = twins.into_iter().map(|(c, o)| (now(c), now(o))).collect();
    let answers: HashSet<usize> = checked.answer_calls.iter().copied().collect();
    if !answers.is_empty() {
        answers_first(prog, &answers, next_id);
    }
    let calls = checked.var_calls.iter().filter(|c| !answers.contains(c));
    let calls: HashSet<usize> = calls.copied().collect();
    if !calls.is_empty() {
        for f in &mut prog.funcs {
            crate::ast::each_block_mut(&mut f.body, true, &mut |b| {
                for s in b.iter_mut() {
                    let StmtKind::Expr(e) = &mut s.kind else {
                        continue;
                    };
                    if !calls.contains(&e.id) {
                        continue;
                    }
                    let ExprKind::Method { recv, .. } = &e.kind else {
                        continue;
                    };
                    let target = (**recv).clone();
                    let value = std::mem::replace(
                        e,
                        Expr {
                            id: e.id,
                            kind: ExprKind::None,
                            span: e.span,
                        },
                    );
                    s.kind = StmtKind::Assign { target, value };
                }
            });
        }
    }
    true
}

pub fn lower_failures(prog: &mut Program, checked: &Checked, next_id: &mut usize) -> bool {
    let methods = lower_methods_and_consts(prog, checked, next_id);
    let failing_main = lower_main(prog, next_id) | methods;
    if checked.auto_try.is_empty() && checked.catches.is_empty() && checked.drop_tails.is_empty() {
        return failing_main;
    }
    for f in &mut prog.funcs {
        let Some(last) = f.body.last() else { continue };
        if let StmtKind::Expr(e) = &last.kind {
            if checked.drop_tails.contains(&e.id) {
                let span = last.span;
                f.body.push(Stmt {
                    kind: StmtKind::Return(None),
                    span,
                });
            }
        }
    }
    let mut auto: HashSet<usize> = checked.auto_try.iter().copied().collect();
    let catches: HashMap<usize, bool> = checked.catches.iter().copied().collect();
    let mut fresh = |kind: ExprKind, span: Span| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    crate::ast::each_expr_mut(prog, &mut |e| {
        if auto.remove(&e.id) {
            let span = e.span;
            let inner = std::mem::replace(&mut e.kind, ExprKind::None);
            let inner = Expr {
                id: e.id,
                kind: inner,
                span,
            };
            *e = fresh(ExprKind::Try(Box::new(inner)), span);
            return;
        }
        let Some(&unit) = catches.get(&e.id) else {
            return;
        };
        let ExprKind::Catch {
            value,
            kind,
            bind,
            body,
        } = std::mem::replace(&mut e.kind, ExprKind::None)
        else {
            unreachable!("a catch")
        };
        let span = e.span;
        let stmt = |kind: StmtKind| Stmt { kind, span };
        let ok_name = format!("_$ok{}", e.id);
        let ok_arm = Arm {
            pat: Pattern::Case(
                "ok".into(),
                if unit {
                    Vec::new()
                } else {
                    vec![ok_name.clone()]
                },
            ),
            pat_span: span,
            as_next: false,
            body: if unit {
                Vec::new()
            } else {
                vec![stmt(StmtKind::Expr(fresh(ExprKind::Var(ok_name), span)))]
            },
        };
        let err_arm = match kind {
            None => Arm {
                pat: Pattern::Case("err".into(), vec![bind.map_or("_".into(), |(b, _)| b)]),
                pat_span: span,
                as_next: false,
                body,
            },
            Some((k, ks)) => {
                let err_name = format!("_$err{}", e.id);
                let mut handled = Vec::new();
                let mut body = body;
                if let Some((b, bs)) = bind {
                    body = crate::closures::hiding(body, &[&b], span, &mut |k| fresh(k, span));
                    handled.push(Stmt {
                        kind: StmtKind::Let {
                            name: b,
                            name_span: bs,
                            mutable: false,
                            ty: None,
                            value: fresh(ExprKind::Var(err_name.clone()), bs),
                        },
                        span: bs,
                    });
                }
                handled.extend(body);
                let err_var = fresh(ExprKind::Var(err_name.clone()), span);
                let kind_of = fresh(
                    ExprKind::Field {
                        base: Box::new(err_var),
                        name: "kind".into(),
                        name_span: ks,
                    },
                    span,
                );
                let err_again = fresh(ExprKind::Var(err_name.clone()), span);
                let again = fresh(
                    ExprKind::Call {
                        name: "$reraise".into(),
                        name_span: span,
                        args: vec![Arg {
                            name: None,
                            value: err_again,
                        }],
                    },
                    span,
                );
                let by_kind = fresh(
                    ExprKind::Match {
                        scrut: Box::new(kind_of),
                        arms: vec![
                            Arm {
                                pat: Pattern::Case(k, Vec::new()),
                                pat_span: ks,
                                as_next: false,
                                body: handled,
                            },
                            Arm {
                                pat: Pattern::Wildcard,
                                pat_span: span,
                                as_next: false,
                                body: vec![stmt(StmtKind::Return(Some(again)))],
                            },
                        ],
                    },
                    span,
                );
                Arm {
                    pat: Pattern::Case("err".into(), vec![err_name]),
                    pat_span: span,
                    as_next: false,
                    body: vec![stmt(StmtKind::Expr(by_kind))],
                }
            }
        };
        e.kind = ExprKind::Match {
            scrut: value,
            arms: vec![ok_arm, err_arm],
        };
    });
    true
}

pub fn literals(prog: &mut Program, checked: &Checked, sm: &SourceMap) -> Result<(), Diag> {
    if checked.float_lits.is_empty()
        && checked.dec_lits.is_empty()
        && checked.case_values.is_empty()
        && checked.text_cases.is_empty()
        && checked.text_arms.is_empty()
    {
        return Ok(());
    }
    let cases: HashSet<usize> = checked.case_values.iter().copied().collect();
    let floats: HashSet<usize> = checked.float_lits.iter().copied().collect();
    let decs: HashSet<usize> = checked.dec_lits.iter().copied().collect();
    let mut err = None;
    crate::ast::each_expr_mut(prog, &mut |e| {
        if let ExprKind::Match { arms, .. } = &mut e.kind {
            for (i, arm) in arms.iter_mut().enumerate() {
                if let Some(case) = checked.text_arms.get(&(e.id, i)) {
                    arm.pat = Pattern::Case(case.clone(), Vec::new());
                }
            }
        } else if let Some(case) = checked.text_cases.get(&e.id) {
            e.kind = ExprKind::Call {
                name: format!("{ABSOLUTE}{case}"),
                name_span: e.span,
                args: Vec::new(),
            };
        } else if cases.contains(&e.id) {
            // `Empty` -> `Empty()`, `shapes.Empty` -> `shapes.Empty()`:
            // written out, so the program can be checked again (records.rs).
            e.kind = match &e.kind {
                ExprKind::Field {
                    base,
                    name,
                    name_span,
                } => ExprKind::Method {
                    recv: base.clone(),
                    name: name.clone(),
                    name_span: *name_span,
                    args: Vec::new(),
                },
                ExprKind::Var(n) => ExprKind::Call {
                    name: n.clone(),
                    name_span: e.span,
                    args: Vec::new(),
                },
                _ => ExprKind::Call {
                    name: String::new(),
                    name_span: e.span,
                    args: Vec::new(),
                },
            };
        } else if decs.contains(&e.id) {
            let f = sm.file_at(e.span.start);
            let text: String = f.text[e.span.start - f.base..e.span.end - f.base]
                .chars()
                .filter(|c| *c != '_' && !c.is_whitespace())
                .collect();
            match Dec::parse(&text) {
                Some(d) => e.kind = ExprKind::Decimal(d),
                None => {
                    err.get_or_insert(
                        Diag::new("this number doesn't fit in a Decimal", e.span)
                            .help("a Decimal has at most 38 digits, and at most 38 of them after the point"),
                    );
                }
            }
        } else if let ExprKind::Int(v) = e.kind {
            if floats.contains(&e.id) {
                e.kind = ExprKind::Float((v as f64).to_bits());
            }
        }
    });
    match err {
        Some(d) => Err(d),
        None => Ok(()),
    }
}

/// `name` is written alone, and it's in the imported file `module`. An enum's
/// case can't be imported by its own name.
pub fn in_import(name: &str, module: &str, is_case: bool) -> String {
    let file = module.rsplit('.').next().unwrap_or(module);
    if is_case {
        return format!("it's in `{file}`: write `{file}.{name}(...)`");
    }
    format!("it's in `{file}`: write `{file}.{name}(...)`, or import it by its name: `import {module}.{{{name}}}`")
}

/// `"/posts/{slug}"` where nothing is called `slug`: a route's path, whose
/// `{slug}` belongs in single quotes.
fn path_in_quotes(parts: &[InterpPart], x: &Expr, d: Diag) -> Diag {
    let ExprKind::Var(name) = &x.kind else {
        return d;
    };
    if d.msg != format!("`{name}` is not declared") {
        return d;
    }
    let mut path = String::new();
    for p in parts {
        match p {
            InterpPart::Lit(text) => path.push_str(text),
            InterpPart::Expr(e) => match &e.kind {
                ExprKind::Var(name) => path.push_str(&format!("{{{name}}}")),
                _ => return d,
            },
        }
    }
    if !path.starts_with('/') || path.contains(|c: char| c.is_whitespace() || c == '\'') {
        return d;
    }
    d.help(format!(
        "a route's path goes in single quotes, where `{{{name}}}` stays as written: `'{path}'`; in double quotes it's the value of a variable"
    ))
}

/// `name` inside `module` as a program-wide key: `listen` in `net` is `net.listen`.
/// The candidate closest to `name` (a likely typo), if one is close enough:
/// at most 1 edit for short names, 2 for longer ones.
pub fn did_you_mean<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let limit = if name.chars().count() <= 4 { 1 } else { 2 };
    candidates
        .filter(|c| *c != name)
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= limit)
        .min()
        .map(|(_, c)| c)
}

/// Is `close` a type, and not what the function `name` was meant to be?
fn mistaken_for_a_type(name: &str, close: &str) -> bool {
    name.starts_with(char::is_lowercase)
        && close.starts_with(char::is_uppercase)
        && !name.eq_ignore_ascii_case(close)
}

/// Help for what other languages' web libraries have on an answer or on
/// routes, by a name that BinX doesn't use.
fn web_help(on: &str, name: &str) -> Option<&'static str> {
    Some(match (on, name) {
        ("http.Response", "json" | "decode" | "into") => "read its body into a type of yours: `let order: Order = json.decode(answer.body)` (with `import json`)",
        ("http.Response", "text" | "content" | "data") => "the text that came back is its `body`",
        ("http.Response", "status_code" | "statusCode") => "the number is its `code`",
        ("http.Response", "header" | "get_header") => "a header that came back is `answer.header_of(\"etag\")`; one to send goes before the request: `http.with_headers({\"Accept\": \"text/csv\"}).get(url)`",
        ("http.Response", "with_headers" | "headers" | "query" | "timeout" | "bearer" | "retry" | "send") => "this is already the answer: settings go before the request, like `http.with_headers({\"Accept\": \"text/csv\"}).get(url)`",
        ("http.Routes", "use" | "middleware" | "wrap" | "layer") => "`.around(f)` runs your function around every route, and `.before(check)` runs one before them, which can refuse",
        _ => return None,
    })
}

/// Levenshtein distance, ignoring case (`Total` and `total` are 0 apart),
/// with two letters swapped (`nmae`) as one mistake.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    let mut above = row.clone();
    for (i, ca) in a.iter().enumerate() {
        let two_above = std::mem::replace(&mut above, row.clone());
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + (ca != cb) as usize).min(row[j] + 1).min(cur + 1);
            if i > 0 && j > 0 && *ca == b[j - 1] && a[i - 1] == *cb {
                row[j + 1] = row[j + 1].min(two_above[j - 1] + 1);
            }
            prev = cur;
        }
    }
    row[b.len()]
}

/// How a Map or Channel method is called, for "takes N argument(s)".
fn method_example(name: &str) -> &'static str {
    match name {
        "has" => "e.g. `ages.has(\"Ana\")`",
        "remove" => "e.g. `ages.remove(\"Ana\")`",
        "keys" => "e.g. `for name in ages.keys() {`",
        "values" => "e.g. `for age in ages.values() {`",
        "send" => "e.g. `jobs.send(job)`",
        "receive" => "e.g. `let job = jobs.receive()`",
        "receive_within" => "e.g. `jobs.receive_within(5000)` (waits at most 5 seconds)",
        "send_within" => {
            "e.g. `if not jobs.send_within(job, 50) { ... }` (waits at most 50 ms for room)"
        }
        _ => "e.g. `jobs.close()`",
    }
}

/// A type's name without its module: `net.Conn` -> `Conn`.
fn bare(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The name of a case, program-wide. Each copy of a generic enum has its own
/// (`Tree[Int]#Leaf`), and so has an interface (`Cache#FileCache`).
fn case_key(t: &TypeDecl, case: &str) -> String {
    match t.of.is_some() || t.interface.is_some() {
        true => qualify(&t.module, &format!("{}#{case}", t.name)),
        false => qualify(&t.module, case),
    }
}

pub fn qualify(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_string()
    } else {
        format!("{module}.{name}")
    }
}

/// The names of `private` types and enums, and of those enums' cases, each
/// with its module.
fn private_types(prog: &Program) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let templates = prog.templates.types.values();
    let named = prog.types.iter().filter(|t| t.of.is_none());
    for t in named.chain(templates).filter(|t| t.private) {
        let cases = t.cases.iter().flatten().map(|c| &c.name);
        for name in std::iter::once(&t.name).chain(cases) {
            out.insert(qualify(&t.module, name), t.module.clone());
        }
    }
    out
}

/// Who `m`'s private methods are for: the type's own methods, or those an
/// `extend` of the same type adds in the same file.
fn owner_key(module: &str, m: &Method) -> String {
    let how = if m.extends { "extend " } else { "" };
    format!("{how}{}", qualify(module, &m.owner))
}

/// `queue.claim(...)` from another file, when `claim` is a `private fn`.
fn private_fn(shown: &str, module: &str, span: Span) -> Diag {
    let short = module.rsplit('/').next().unwrap_or(module);
    Diag::new(format!("`{shown}` is private to the `{short}` module"), span).help(format!(
        "it's a step inside `{short}`, which may change without notice: use the functions `{short}` offers (its docs list them)"
    ))
}

/// Assembly symbol of a function.
pub fn symbol(module: &str, name: &str, is_extern: bool) -> String {
    if is_extern && !crate::stdlib::STD.iter().any(|(m, _)| *m == module) {
        crate::native::symbol(module, name)
    } else if is_extern {
        // One function in C for every type of a generic one: `f[Int]` is `f`.
        format!("_{}", name.split('[').next().unwrap_or(name))
    } else if module.is_empty() && name == "main" {
        "_bx_main".into()
    } else if module.is_empty() {
        // The main file's functions start with a digit, which no name in
        // BinX code and none of the runtime's (`bx_fs_read`) can: a helper
        // named `fs_read` must never take the runtime's place.
        label(&format!("_bx_0{name}"))
    } else {
        // A module's functions have `__` between the module and the name,
        // which the runtime's names never do, and a package's own module
        // `money$util` keeps its `$`, which no name in BinX code can
        // contain, so symbols never collide.
        label(&format!("_bx_{}", joined(&qualify(module, name))))
    }
}

/// `shop.Order.total` as `shop__Order__total`. Where a name's own underscores could be
/// taken for the ones in between (`a._b` and `a_.b`, `a.b__c` and `a__b.c`), `$$` is in
/// between, which no name has.
pub fn joined(name: &str) -> String {
    let unclear = |p: &str| p.starts_with('_') || p.ends_with('_') || p.contains("__");
    let between = if name.split('.').any(unclear) {
        "$$"
    } else {
        "__"
    };
    name.replace('.', between)
}

/// `name` as a label for the assembler: the brackets and commas of a copy's
/// name, `first_or[String]`, become `$5b` and the like, which no name in
/// BinX code can contain.
fn label(name: &str) -> String {
    if !name.contains('[') {
        return name.to_string();
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    name.chars()
        .map(|c| match plain(c) {
            true => c.to_string(),
            false => format!("${:x}", c as u32),
        })
        .collect()
}

struct Sig {
    params: Vec<Type>,
    ret: Type,
    sym: String,
    ext: bool,
    /// Module that declares it: `extern fn`s are private to it.
    module: String,
    /// A method: its type, and whether it's `private` or a `var fn`.
    method: Option<crate::ast::Method>,
    /// `private fn` outside a type: called only from `module`.
    private: bool,
    /// Where it comes in the program, to list methods in written order.
    order: usize,
}

struct Local {
    ty: Type,
    mutable: bool,
    /// Where a `let`/`var` declared it (others aren't checked for use).
    decl: Option<Span>,
    used: std::cell::Cell<bool>,
    /// The declaring statement, and whether its value is simple (see
    /// `Checker::simple`).
    stmt: Option<(Span, bool)>,
    /// A `let` that holds this Int, whatever the program does.
    known: Option<i64>,
    /// A `let` of a text with values in it: that text, for the SQL it may be.
    text: Option<Expr>,
    /// A `Json` parameter: its text is JSON already.
    is_json: bool,
    /// Plain assignments `x = value`: (statement, value is simple).
    assigns: std::cell::RefCell<Vec<(Span, bool)>>,
}

impl Local {
    fn new(ty: Type, mutable: bool, decl: Option<Span>) -> Self {
        Local {
            ty,
            mutable,
            decl,
            used: std::cell::Cell::new(false),
            stmt: None,
            known: None,
            text: None,
            is_json: false,
            assigns: Default::default(),
        }
    }
}

/// Something declared but never used: an error, as in Go.
pub struct Unused {
    pub module: String,
    pub diag: Diag,
    pub fix: Fix,
}

/// How `binx check --fix` can remove unused or unreachable code.
pub enum Fix {
    /// Delete these statements (whole lines).
    Delete(Vec<Span>),
    /// Delete the `import` line naming this module.
    DeleteImport(Span),
    /// Delete this name from the braces of its `import` line, and the line
    /// when no name is left. With the name of its file when the program still
    /// uses that one (`order.first()`): then the file stays imported.
    DeleteName(Span, Option<String>),
    /// Rename the variable (its value has a call that must still run, or
    /// could stop the program).
    Rename { span: Span, to: String },
    /// Write the parentheses of a calculation over several lines (calc.rs).
    Wrap(SplitCalc),
    /// Needs a person to decide.
    Manual,
}

struct Checker {
    /// Generic code (generics.rs): the declarations, what this check asks
    /// for, what a template's parameters stand for while its declaration is
    /// read, and which copy of what each copied type is.
    templates: std::rc::Rc<Templates>,
    asked: Asked,
    bound: Vec<(String, Type)>,
    copy_of: HashMap<Type, (String, Vec<Type>)>,
    /// Arguments checked to find out what a `T` is: once is enough.
    prechecked: HashMap<usize, Type>,
    /// The type wanted from a call, for a `T` no argument tells.
    copy_want: HashMap<usize, Type>,
    /// Copied literal -> its original (`Program::twins`).
    twins: HashMap<usize, usize>,
    float_lits: Vec<usize>,
    dec_lits: Vec<usize>,
    debug_calls: Vec<Span>,
    unsized_chans: Vec<(Span, String)>,
    /// Whole-number literals too large for an Int (they must become Decimals).
    big_ints: Vec<(usize, Span)>,
    /// `channel_named(...)` calls: each must get its item type from where
    /// it's used.
    named_chans: Vec<(usize, Span)>,
    sigs: HashMap<String, Sig>,
    /// The module a test file tests (`shop` for shop_test.bx): its private
    /// functions are open to the test file.
    open_privates: HashSet<String>,
    structs: Vec<StructInfo>,
    struct_ids: HashMap<String, usize>,
    /// The `private` types and enums, and the cases of those: their module.
    private_types: HashMap<String, String>,
    /// What each module that isn't BinX's own offers (imports.rs).
    offers: HashMap<String, Vec<String>>,
    /// The private fields of each type that has any.
    private_fields: HashMap<usize, Vec<String>>,
    enums: Vec<EnumInfo>,
    enum_ids: HashMap<String, usize>,
    /// Program-wide case name (`shapes.Circle`) -> its struct.
    case_ids: HashMap<String, usize>,
    case_values: Vec<usize>,
    text_cases: HashMap<usize, String>,
    text_arms: HashMap<(usize, usize), String>,
    types: Vec<Type>,
    wrap: Vec<bool>,
    to_byte: Vec<bool>,
    okwrap: Vec<Option<usize>>,
    pub error_sid: usize,
    err_sid: usize,
    /// The built-in `Failure` enum: what kind of failure an `Error` is.
    failure_eid: usize,
    /// Set just before checking an expression whose result (`T!`) is
    /// handled where it is (`?`, `??`, `catch`, `match`, an argument or
    /// return value of a result type): it then keeps its result type.
    /// Anywhere else in a function that can fail, a result passes its
    /// failure up by itself, as if written with `?`.
    allow_result: bool,
    /// Expressions that pass their failure up by themselves (`auto ?`).
    auto_try: Vec<usize>,
    enum_texts: HashMap<usize, usize>,
    deep_eqs: HashMap<usize, Type>,
    /// The last line of a `-> !` function when it's a call with a value:
    /// the value is dropped (lowering adds a `return` after it).
    drop_tails: Vec<usize>,
    reserved_calls: Vec<(Span, String)>,
    /// The expressions whose value the current function returns (its
    /// body's last one, through `if` and `match`): a result there is
    /// returned as it is, not unwrapped and rebuilt.
    fn_tails: HashSet<usize>,
    /// The branches just joined give a `!`, and one ends with nothing.
    ends_missing: bool,
    /// `catch` expressions, and whether the value they handle is `!`.
    catches: Vec<(usize, bool)>,
    /// The pseudo-enum `error(...)` has before it meets a result type.
    err_any: usize,
    /// `T!` result types already made: T -> enum.
    results: HashMap<Type, usize>,
    /// `Received[T]` types already made: T -> enum, and back.
    received: HashMap<Type, usize>,
    pub received_inner: HashMap<usize, Type>,
    /// Enum -> T, for the enums that are `T!` results.
    pub result_inner: HashMap<usize, Type>,
    callees: Vec<Option<Callee>>,
    fnrefs: Vec<Option<String>>,
    json: Vec<Option<Type>>,
    json_reveal: HashSet<usize>,
    hidden: Vec<Vec<bool>>,
    imports: HashMap<String, Vec<String>>,
    quiet: HashMap<String, Vec<(String, String)>>,
    aliases: HashMap<String, HashMap<String, String>>,
    /// (module, import) pairs that the module actually uses.
    used_imports: std::cell::RefCell<HashSet<(String, String)>>,
    /// In a function that a mark adds: which of `Program::marked`.
    in_mark: Option<usize>,
    /// Unused variables and imports.
    unused: Vec<Unused>,
    /// Module of the code being checked.
    module: String,
    scopes: Vec<HashMap<String, Local>>,
    ret: Type,
    fn_name: String,
    /// `fn greet(name: String)`: the current function's first line, without
    /// its result type, for helps that show how to write it.
    fn_head: String,
    loops: usize,
    /// The type the next block's last expression must have, when known
    /// (a function body's result), for expressions typed by their use.
    tail_want: Option<Type>,
    closures: HashMap<usize, ClosureInfo>,
    adapted: HashMap<usize, Adapted>,
    filled: HashMap<usize, Filled>,
    /// The type that `req.validated()` reads, from where its value goes.
    fill_want: Option<Type>,
    /// The same for a database query: the call, and the type.
    row_want: HashMap<usize, Type>,
    /// The functions marked `@fills`, and those marked `@values`.
    /// (`@fills`: the method that gives the rows in blocks.)
    fills: HashMap<String, String>,
    /// Where each `@fills` is: the function's key, how it's shown.
    fill_marks: Vec<(String, String, Span)>,
    takes_values: HashMap<String, ValueMark>,
    queries: Vec<crate::rows::Query>,
    /// Which parameter of a method is SQL (not counting `self`), and which
    /// database a driver's type speaks to.
    sql_params: HashMap<String, usize>,
    speaks: HashMap<Type, crate::sql::Dialect>,
    rows: HashMap<usize, crate::rows::Filled>,
    valued: HashMap<usize, crate::rows::Valued>,
    joined: HashMap<usize, Vec<crate::sql::Joined>>,
    /// The interfaces among `enums`, and what each needs.
    interfaces: HashMap<usize, Vec<String>>,
    /// (type, interface, where it says so) (interfaces.rs).
    implements: Vec<(Type, usize, Span)>,
    /// `Box[Own]` in a field, while `implements` isn't filled yet: whether
    /// `Own` has what `Box` needs is asked after. (module, `Box`, given, where)
    allowed_later: Option<Vec<(String, String, Vec<Type>, Span)>>,
    /// Expressions whose value goes where interface `usize` is wanted; true
    /// when it's what the function returns.
    into: HashMap<usize, (usize, bool)>,
    extended: HashMap<(Type, String), Vec<String>>,
    /// Those that are a part of the type, in a file that the type's own
    /// imports: seen wherever the type is. With the type's name.
    parts: HashMap<String, String>,
    /// The closures being checked, innermost last.
    frames: std::cell::RefCell<Vec<Frame>>,
    /// The function type a closure is given to (from `coerce`), which gives
    /// the types of parameters written without one.
    closure_want: Option<Type>,
    /// The parameters' types when only they are known: `sort_by`'s function
    /// gives what it likes.
    closure_takes: Option<Vec<Type>>,
    /// In a closure whose result type is worked out from its body.
    closure_infer: bool,
    /// The function type of a list literal's items, for closures in it.
    item_want: Option<Type>,
    /// The type that the List or Map literal about to be checked goes in, for the literals inside
    /// it: `[[1, 2], [none]]` where a `List[List[Int?]]` goes.
    literal_want: Option<Type>,
    /// What the next expression's value is used as, when that is a Decimal, a
    /// Float, an enum that has texts, or a List or Map of them: a literal that
    /// gives the value (also from inside an `if`, a `match` or a `catch`) is
    /// read as one: `2` as a Decimal, `"paid"` as `Paid`.
    num_want: Option<Type>,
    /// The methods written inside types: `http.Request$header`, and
    /// Process's: `process.wait`.
    own_methods: HashSet<String>,
    /// In a function `closures::lower` made: checked where it was written.
    made: bool,
    /// In a method: its type (`module.Owner`), for `private` methods.
    method_owner: Option<String>,
    /// The expression of the statement being checked, when the statement
    /// is just an expression: the only place a `var fn` call can be.
    stmt_expr: Option<usize>,
    /// `x.m(...)` calls of `var fn`s: lowered to `x = x.m(...)`.
    var_calls: Vec<usize>,
    answer_calls: Vec<usize>,
    braces: Vec<(Span, String)>,
    /// What the statement being checked calculates before anything else: a
    /// call here can be moved to a line of its own before it.
    firsts: HashSet<usize>,
    /// The type of the value that the last `var fn` with an answer changed.
    last_changed: Option<Type>,
    /// Lines that calculate something nobody uses.
    /// The symbols of the functions marked `@ignorable`.
    ignorable: HashSet<String>,
    nowhere: Vec<Diag>,
    /// Uses of constants (`MAX`, `http.MAX`): lowered to calls of their
    /// hidden functions (consts.rs).
    const_uses: Vec<usize>,
    /// Constants, by (module, name).
    consts: HashSet<(String, String)>,
    /// Names each module takes bare (`import stats.{average}`): module,
    /// name -> the module as written there.
    named: HashMap<(String, String), String>,
    brought: Brought,
}

/// What the checker knows about a closure, for `closures::lower`.
#[derive(Clone, Debug)]
pub struct ClosureInfo {
    pub module: String,
    pub params: Vec<Type>,
    pub ret: Type,
    /// The variables from outside it uses, in the order first used.
    pub captures: Vec<(String, Type)>,
}

/// A function value that needs a function of its own around it: a method of a
/// value (`orders.show`), or one that can't fail where one that may is wanted.
#[derive(Clone, Debug)]
pub struct Adapted {
    /// The module of the function where it's written.
    pub module: String,
    pub params: Vec<Type>,
    pub ret: Type,
    /// `orders.show`: the value goes with it.
    pub method: bool,
}

/// `@values(params, postgres)` above a driver's method.
#[derive(Clone, Debug)]
struct ValueMark {
    dialect: crate::sql::Dialect,
    /// Which argument is the SQL, not counting `self`.
    sql: usize,
    with: Option<String>,
}

/// `req.validated()` or `req.query_values()`: a type filled with what a
/// visitor sent. Or `json.decode(text)` where a failure can go up.
#[derive(Clone, Debug)]
pub struct Filled {
    pub module: String,
    /// None: it's filled from a text of JSON.
    pub request: Option<Type>,
    pub ty: Type,
    /// The type's fields, for `Filler` in std/http.bx (`Checker::shape`).
    pub shape: String,
    /// From the address's query string, not the body.
    pub query: bool,
    /// `json.decode_strict`: a name the type doesn't have is a mistake.
    pub strict: bool,
}

/// Is `e` the call `json.decode_strict(text)`? (It's `json.decode` or that.)
pub fn is_strict(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Method { name, .. } if name == "decode_strict")
}

/// The calls whose answer is what `e` gives: itself, under a `?` or a
/// `catch`, or at the end of each branch of an `if` or a `match`.
fn calls_in(e: &Expr, out: &mut Vec<usize>) {
    let mut last = |b: &Block| {
        if let Some(StmtKind::Expr(x)) = b.last().map(|s| &s.kind) {
            calls_in(x, out);
        }
    };
    match &e.kind {
        ExprKind::Method { .. } => out.push(e.id),
        ExprKind::Try(x) => calls_in(x, out),
        ExprKind::Catch { value, body, .. } => {
            last(body);
            calls_in(value, out);
        }
        ExprKind::If { then, els, .. } => {
            last(then);
            els.iter().for_each(last);
        }
        ExprKind::Match { arms, .. } => arms.iter().for_each(|a| last(&a.body)),
        _ => {}
    }
}

/// The kinds that several `catch` in a row name (`catch_each` in the parser
/// made them the arms of a `match`), and whether what they leave goes up to
/// the caller.
fn kinds_caught(body: &Block) -> (Vec<(String, Span)>, bool) {
    let Some(StmtKind::Expr(e)) = body.first().map(|s| &s.kind) else {
        return (Vec::new(), false);
    };
    let ExprKind::Match { arms, .. } = &e.kind else {
        return (Vec::new(), false);
    };
    let named = arms.iter().filter_map(|a| match &a.pat {
        Pattern::Case(k, _) => Some((k.clone(), a.pat_span)),
        _ => None,
    });
    let up = |s: &Stmt| {
        matches!(&s.kind, StmtKind::Return(Some(x))
            if matches!(&x.kind, ExprKind::Var(n) if n.starts_with(CAUGHT)))
    };
    let passes_up = arms.last().is_some_and(|a| a.body.first().is_some_and(up));
    (named.collect(), passes_up)
}

/// `(String) -> Value`, from `fn text(s: String) -> Value`.
fn shape_of(written: &str) -> String {
    let (_, rest) = written.split_once('(').expect("a function");
    let (params, ret) = rest.split_once(')').expect("a function");
    let types: Vec<&str> = params
        .split(", ")
        .map(|p| p.split_once(": ").map_or(p, |(_, t)| t))
        .collect();
    format!("({}){ret}", types.join(", "))
}

/// The call that fills a type in `e`: itself, or under a `?` or a `catch`.
fn fill_call(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Try(x) => fill_call(x),
        ExprKind::Catch { value, .. } => fill_call(value),
        ExprKind::Method { name, args, .. } => {
            args.is_empty() && matches!(name.as_str(), "validated" | "query_values")
        }
        _ => false,
    }
}

/// A closure being checked: variables in scopes below `floor` are outside it.
struct Frame {
    floor: usize,
    captures: Vec<(String, Type)>,
}

type R<T> = Result<T, Diag>;

pub fn check(prog: &Program, nexprs: usize) -> R<Checked> {
    let mut c = Checker {
        templates: prog.templates.clone(),
        asked: Asked::default(),
        bound: Vec::new(),
        copy_of: HashMap::new(),
        prechecked: HashMap::new(),
        copy_want: HashMap::new(),
        open_privates: prog.open_privates.clone(),
        twins: prog.twins.clone(),
        sigs: HashMap::new(),
        structs: Vec::new(),
        struct_ids: HashMap::new(),
        private_types: private_types(prog),
        offers: crate::imports::offers(prog),
        private_fields: HashMap::new(),
        enums: Vec::new(),
        enum_ids: HashMap::new(),
        case_ids: HashMap::new(),
        case_values: Vec::new(),
        text_cases: HashMap::new(),
        text_arms: HashMap::new(),
        types: vec![Type::Unit; nexprs],
        wrap: vec![false; nexprs],
        to_byte: vec![false; nexprs],
        okwrap: vec![None; nexprs],
        error_sid: 0,
        err_sid: 0,
        failure_eid: 0,
        allow_result: false,
        auto_try: Vec::new(),
        deep_eqs: HashMap::new(),
        enum_texts: HashMap::new(),
        drop_tails: Vec::new(),
        reserved_calls: Vec::new(),
        fn_tails: HashSet::new(),
        ends_missing: false,
        catches: Vec::new(),
        err_any: 0,
        results: HashMap::new(),
        result_inner: HashMap::new(),
        received: HashMap::new(),
        received_inner: HashMap::new(),
        float_lits: Vec::new(),
        dec_lits: Vec::new(),
        debug_calls: Vec::new(),
        unsized_chans: Vec::new(),
        big_ints: Vec::new(),
        named_chans: Vec::new(),
        callees: vec![None; nexprs],
        fnrefs: vec![None; nexprs],
        closures: HashMap::new(),
        adapted: HashMap::new(),
        filled: HashMap::new(),
        fill_want: None,
        row_want: HashMap::new(),
        fills: HashMap::new(),
        fill_marks: Vec::new(),
        takes_values: HashMap::new(),
        rows: HashMap::new(),
        valued: HashMap::new(),
        joined: HashMap::new(),
        queries: Vec::new(),
        sql_params: HashMap::new(),
        speaks: HashMap::new(),
        extended: HashMap::new(),
        parts: HashMap::new(),
        interfaces: HashMap::new(),
        implements: Vec::new(),
        allowed_later: Some(Vec::new()),
        into: HashMap::new(),
        made: false,
        own_methods: prog
            .funcs
            .iter()
            .chain(prog.templates.funcs.values())
            .filter(|f| match &f.method {
                Some(m) => !m.extends,
                None => f.module == "process", // Process's (std/process.bx)
            })
            .map(|f| qualify(&f.module, &f.name))
            .collect(),
        frames: std::cell::RefCell::new(Vec::new()),
        closure_want: None,
        closure_takes: None,
        closure_infer: false,
        item_want: None,
        literal_want: None,
        num_want: None,
        json: vec![None; nexprs],
        json_reveal: HashSet::new(),
        hidden: Vec::new(),
        imports: prog.imports.clone(),
        quiet: prog.quiet.clone(),
        aliases: prog.aliases.clone(),
        used_imports: std::cell::RefCell::new(prog.used_by_marks.clone()),
        unused: Vec::new(),
        module: String::new(),
        scopes: Vec::new(),
        ret: Type::Unit,
        fn_name: String::new(),
        method_owner: None,
        in_mark: None,
        stmt_expr: None,
        var_calls: Vec::new(),
        answer_calls: Vec::new(),
        braces: Vec::new(),
        firsts: HashSet::new(),
        last_changed: None,
        nowhere: Vec::new(),
        ignorable: HashSet::new(),
        const_uses: Vec::new(),
        consts: prog
            .consts
            .iter()
            .map(|c| (c.module.clone(), c.name.clone()))
            .collect(),
        named: prog
            .named
            .iter()
            .flat_map(|(m, list)| {
                list.iter()
                    .map(move |(n, w, _)| ((m.clone(), n.clone()), w.clone()))
            })
            .collect(),
        brought: prog
            .named
            .iter()
            .flat_map(|(m, list)| {
                let aliases = prog.aliases.get(m);
                list.iter().map(move |(n, w, _)| {
                    let home = aliases.and_then(|a| a.get(w)).unwrap_or(w);
                    ((m.clone(), n.clone()), home.clone())
                })
            })
            .collect(),
        fn_head: String::new(),
        loops: 0,
        tail_want: None,
    };

    // Those with a type parameter aren't in `prog.types`: `type Map[K, V]`
    // would be there, and `Map[K, V]` still mean the built-in one.
    let mut generic: Vec<_> = prog.templates.types.values().collect();
    generic.sort_by_key(|t| t.name_span.start);
    for t in prog.types.iter().chain(generic) {
        if BUILT_IN.contains(&t.name.as_str()) {
            return Err(
                Diag::new(format!("`{}` is a built-in type", t.name), t.name_span).help(format!(
                    "built-in types ({}) keep their names: pick another name for your type",
                    BUILT_IN.join(", ")
                )),
            );
        }
    }

    // Types: names first, so fields can refer to any type.
    for (i, t) in prog.types.iter().enumerate() {
        let key = qualify(&t.module, &t.name);
        if t.cases.is_some() {
            if c.struct_ids.contains_key(&key) || c.enum_ids.contains_key(&key) {
                return Err(
                    Diag::new(format!("type `{}` is defined twice", t.name), t.name_span)
                        .help("rename one of them"),
                );
            }
            c.enum_ids.insert(key.clone(), c.enums.len());
            if let Some(needs) = &t.interface {
                c.interfaces.insert(c.enums.len(), needs.clone());
            }
            c.enums.push(EnumInfo {
                name: key.clone(),
                module: t.module.clone(),
                cases: Vec::new(),
                texts: t.texts().unwrap_or_default(),
            });
            // A placeholder keeps `structs[i]` lined up with `prog.types[i]`.
            c.structs.push(StructInfo {
                name: key,
                module: t.module.clone(),
                fields: Vec::new(),
                case_of: None,
                same: None,
            });
            continue;
        }
        if c.enum_ids.contains_key(&key) || c.struct_ids.insert(key.clone(), i).is_some() {
            return Err(
                Diag::new(format!("type `{}` is defined twice", t.name), t.name_span).help(
                    format!(
                        "rename one of them, or put all the fields in one `type {} {{ ... }}`",
                        t.name
                    ),
                ),
            );
        }
        c.structs.push(StructInfo {
            name: key,
            module: t.module.clone(),
            fields: Vec::new(),
            case_of: None,
            same: None,
        });
    }
    // Enum cases: each becomes a struct of its own, after all the types.
    for t in &prog.types {
        let Some(cases) = &t.cases else { continue };
        let eid = c.enum_ids[&qualify(&t.module, &t.name)];
        for (tag, case) in cases.iter().enumerate() {
            let key = case_key(t, &case.name);
            if c.case_ids.contains_key(&key)
                || c.struct_ids.contains_key(&key)
                || c.enum_ids.contains_key(&key)
            {
                return Err(Diag::new(
                    format!("`{}` is already the name of a type or a case", case.name),
                    case.span,
                )
                .help("cases share one set of names with types in a file: rename this case"));
            }
            let sid = c.structs.len();
            c.case_ids.insert(key, sid);
            c.enums[eid].cases.push(sid);
            c.structs.push(StructInfo {
                name: case.name.clone(),
                module: t.module.clone(),
                fields: Vec::new(),
                case_of: Some((eid, tag)),
                same: None,
            });
        }
    }
    // `T!` results: the built-in `Error` type, the `err` case all result
    // types share, and the pseudo-enum `error(...)` has on its own.
    // The built-in `Failure` enum: the kinds of failure every program
    // shares (web servers turn them into HTTP statuses). Its names aren't
    // in `case_ids`, so a program's own `NotFound` always wins.
    c.failure_eid = c.enums.len();
    c.enums.push(EnumInfo {
        name: "Failure".into(),
        module: String::new(),
        cases: Vec::new(),
        texts: Vec::new(),
    });
    for (tag, kind) in FAILURE_KINDS.iter().enumerate() {
        let sid = c.structs.len();
        c.enums[c.failure_eid].cases.push(sid);
        c.structs.push(StructInfo {
            name: (*kind).into(),
            module: String::new(),
            fields: Vec::new(),
            case_of: Some((c.failure_eid, tag)),
            same: None,
        });
    }
    c.error_sid = c.structs.len();
    c.structs.push(StructInfo {
        name: "Error".into(),
        module: String::new(),
        fields: vec![
            ("message".into(), Type::Str),
            ("kind".into(), Type::Enum(c.failure_eid)),
            (
                "fields".into(),
                Type::Map(Box::new(Type::Str), Box::new(Type::Str)),
            ),
        ],
        case_of: None,
        same: None,
    });
    c.err_any = c.enums.len();
    c.err_sid = c.structs.len();
    c.structs.push(StructInfo {
        name: "err".into(),
        module: String::new(),
        fields: vec![("error".into(), Type::Struct(c.error_sid))],
        case_of: Some((c.err_any, 1)),
        same: None,
    });
    c.enums.push(EnumInfo {
        name: "an error".into(),
        module: String::new(),
        cases: vec![c.err_sid],
        texts: Vec::new(),
    });
    for t in &prog.types {
        let Some(cases) = &t.cases else { continue };
        c.module = t.module.clone();
        for case in cases {
            let sid = c.case_ids[&case_key(t, &case.name)];
            let mut fields: Vec<(String, Type)> = Vec::new();
            for f in &case.fields {
                if fields.iter().any(|(n, _)| *n == f.name) {
                    return Err(
                        Diag::new(format!("field `{}` is declared twice", f.name), f.span)
                            .help("remove one of them, or give it another name"),
                    );
                }
                fields.push((f.name.clone(), c.resolve(&f.ty)?));
            }
            c.structs[sid].fields = fields;
        }
    }
    for (i, t) in prog.types.iter().enumerate() {
        c.module = t.module.clone();
        let mut fields: Vec<(String, Type)> = Vec::new();
        for f in &t.fields {
            if fields.iter().any(|(n, _)| *n == f.name) {
                return Err(
                    Diag::new(format!("field `{}` is declared twice", f.name), f.span)
                        .help("remove one of them, or give it another name"),
                );
            }
            fields.push((f.name.clone(), c.resolve(&f.ty)?));
        }
        c.structs[i].fields = fields;
    }
    for t in prog.types.iter().filter(|t| t.interface.is_some()) {
        for case in t.cases.iter().flatten() {
            let sid = c.case_ids[&case_key(t, &case.name)];
            if let Some((_, Type::Struct(of))) = c.structs[sid].fields.first() {
                c.structs[sid].same = Some(*of);
            }
        }
    }
    for (i, t) in prog.types.iter().enumerate() {
        let private: Vec<_> = t.fields.iter().filter(|f| f.private).collect();
        if let (true, Some(f)) = (t.is_mark, private.first()) {
            return Err(Diag::new("a mark's field can't be private", f.span)
                .help("its values are written by others, above their types: take `private` out"));
        }
        if !private.is_empty() {
            let names = private.iter().map(|f| f.name.clone()).collect();
            c.private_fields.insert(i, names);
        }
    }
    // `#[Sensitive]`: a field marked, every field of a marked type, and a
    // field holding a marked type (so `api_key: ApiKey` is hidden as a whole).
    c.hidden = vec![Vec::new(); c.structs.len()];
    let whole = |s: usize| prog.types.get(s).is_some_and(|t| t.sensitive);
    for (i, t) in prog.types.iter().enumerate() {
        let flags: Vec<bool> = t
            .fields
            .iter()
            .zip(&c.structs[i].fields)
            .map(|(f, (_, ty))| {
                let inner = match ty {
                    Type::Opt(x) => &**x,
                    other => other,
                };
                whole(i) || f.sensitive || matches!(inner, Type::Struct(s) if whole(*s))
            })
            .collect();
        if flags.contains(&true) {
            c.hidden[i] = flags;
        }
    }
    for (i, t) in prog.types.iter().enumerate() {
        if c.contains_itself(i, i, &mut vec![false; c.structs.len()]) {
            return Err(Diag::new(
                format!(
                    "type `{}` contains itself, so it could never be created",
                    t.name
                ),
                t.name_span,
            )
            .help("make the field optional (like `next: Node?`) or a list"));
        }
    }
    // An enum whose every case needs a value of the enum itself (or of
    // something that does) could never be created either: which values can
    // be built, found by growing the set until it stops growing.
    let mut built_s = vec![false; c.structs.len()];
    let mut built_e = vec![false; c.enums.len()];
    loop {
        let mut grew = false;
        for sid in 0..c.structs.len() {
            if built_s[sid] {
                continue;
            }
            let ok = c.structs[sid].fields.iter().all(|(_, t)| match t {
                Type::Struct(j) => built_s[*j],
                Type::Enum(e) => built_e[*e],
                _ => true,
            });
            if ok {
                built_s[sid] = true;
                grew = true;
            }
        }
        for eid in 0..c.enums.len() {
            // An interface without a type yet has one once it's needed.
            let any = c.interfaces.contains_key(&eid);
            if any && !built_e[eid] {
                built_e[eid] = true;
                grew = true;
            }
            if !built_e[eid] && c.enums[eid].cases.iter().any(|&sid| built_s[sid]) {
                built_e[eid] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for t in &prog.types {
        let key = qualify(&t.module, &t.name);
        let never = match c.enum_ids.get(&key) {
            Some(&eid) => !built_e[eid],
            None => c.struct_ids.get(&key).is_some_and(|&sid| !built_s[sid]),
        };
        if never {
            let msg = if t.cases.is_some() {
                format!(
                    "every case of `{}` needs a `{}` value, so none could ever be created",
                    t.name, t.name
                )
            } else {
                format!(
                    "type `{}` has a field whose value could never be created",
                    t.name
                )
            };
            return Err(Diag::new(msg, t.name_span)
                .help("give the enum a case without one, like `End`, or make the field optional (like `next: Chain?`) or a list"));
        }
    }

    for (i, t) in prog.types.iter().enumerate() {
        if let Some((of, given)) = &t.of {
            c.module = t.module.clone();
            let given = given.iter().map(|g| c.resolve_item(g)).collect::<R<_>>()?;
            let copy = match c.enum_ids.get(&qualify(&t.module, &t.name)) {
                Some(&eid) => Type::Enum(eid),
                None => Type::Struct(i),
            };
            c.copy_of.insert(copy, (of.clone(), given));
        }
    }
    for (i, t) in prog.types.iter().enumerate() {
        let ty = match c.enum_ids.get(&qualify(&t.module, &t.name)) {
            Some(&eid) => Type::Enum(eid),
            None => Type::Struct(i),
        };
        c.module = t.module.clone();
        for interface in &t.implements {
            c.implement(&ty, interface)?;
        }
    }
    for x in &prog.implements {
        c.module = x.module.clone();
        let ty = c.resolve(&x.ty)?;
        c.implement(&ty, &x.interface)?;
    }
    let templates = c.templates.clone();
    for (module, key, given, span) in c.allowed_later.take().into_iter().flatten() {
        c.module = module;
        c.allowed(Of::Type(&templates.types[&key]), &given, span)?;
    }

    // Function signatures, so functions can call each other in any order.
    for f in &prog.funcs {
        c.module = f.module.clone();
        let key = qualify(&f.module, &f.name);
        // Said where the function is written, not only where it's called.
        if f.params.len() == 9 && f.params[8].name == "$env" {
            return Err(Diag::new(
                "a function that uses a value from around it has at most 7 parameters",
                f.name_span,
            )
            .help("what it uses takes the place of the eighth: group related parameters into a type (`type Options { ... }`) and pass one value of it"));
        }
        if f.params.len() > 8 {
            return Err(Diag::new(
                "functions with more than 8 parameters are not supported yet",
                f.name_span,
            ).help("group related values into a type (`type Options { ... }`) and pass one value of it"));
        }
        if matches!(
            f.name.as_str(),
            "print"
                | "channel"
                | "channel_named"
                | "dump"
                | "dd"
                | "error"
                | "panic"
                | "assert"
                | "assert_eq"
        ) {
            return Err(Diag::new(
                format!(
                    "`{}` is a built-in function and cannot be redefined",
                    f.name
                ),
                f.name_span,
            )
            .help(format!("pick another name, like `my_{}`", f.name)));
        }
        if c.struct_ids.contains_key(&key)
            || c.enum_ids.contains_key(&key)
            || c.case_ids.contains_key(&key)
        {
            return Err(Diag::new(
                format!("`{}` is already the name of a type", f.name),
                f.name_span,
            ).help("functions and types share one set of names: rename the function (function names are lowercase by convention, like `make_user`)"));
        }
        if let Some(m) = &f.method {
            if c.sigs.contains_key(&key) {
                return Err(Diag::new(
                    format!("method `{}.{}` is defined twice", m.owner, m.name),
                    f.name_span,
                )
                .help(format!(
                    "rename one of them: each method name is used once in `{}`",
                    m.owner
                )));
            }
            // `p.timeout` must mean one thing: a field or a method, not both.
            let tkey = qualify(&f.module, &m.owner);
            if let Some(&sid) = c.struct_ids.get(&tkey) {
                if c.structs[sid].fields.iter().any(|(n, _)| *n == m.name) {
                    return Err(Diag::new(
                        format!("`{}` has a field named `{}` already", m.owner, m.name),
                        f.name_span,
                    ).help("a field and a method can't share a name, or `x.{0}` would mean two things: rename one (a method that sets it is often `with_{0}`)".replace("{0}", &m.name)));
                }
            }
        } else if c.sigs.contains_key(&key) {
            return Err(Diag::new(
                format!("function `{}` is defined twice", f.name),
                f.name_span,
            ).help("rename one of them: BinX has no overloading, so each function name is used once per file"));
        }
        let params = f
            .params
            .iter()
            .map(|p| c.resolve_param(&p.ty))
            .collect::<R<Vec<_>>>()?;
        let ret = match &f.ret {
            Some(t) => c.resolve(t)?,
            None => Type::Unit,
        };
        if let Some(m) = f.method.as_ref().filter(|m| m.extends) {
            let on = match params.first() {
                Some(t) if !m.on_type => t.clone(),
                _ => c.resolve(&TypeExpr::Named(m.owner.clone(), f.name_span))?,
            };
            c.extension(f, m, &on, &key)?;
        }
        let sym = symbol(&f.module, &f.name, f.is_extern);
        let order = c.sigs.len();
        let fkey = key.clone();
        c.sigs.insert(
            key,
            Sig {
                params,
                ret,
                sym: sym.clone(),
                ext: f.is_extern,
                module: f.module.clone(),
                method: f.method.clone(),
                private: f.private,
                order,
            },
        );
        if f.attr("ignorable").is_some() {
            c.ignorable.insert(sym);
        }
        c.driver_marks(f, &fkey)?;
    }
    c.row_types_are_whole()?;
    c.asked.cases = c.implementers(prog)?;

    match prog
        .funcs
        .iter()
        .find(|f| f.module.is_empty() && f.name == "main")
    {
        None => {
            return Err(
                Diag::new("this program has no `main` function", Span::new(0, 0))
                    .help("add `fn main() { ... }`: it is where the program starts"),
            )
        }
        Some(m) => {
            let can_fail = matches!(m.ret, Some(TypeExpr::Res(None, _)));
            if !m.params.is_empty() || (m.ret.is_some() && !can_fail) {
                return Err(Diag::new(
                    "`main` takes no parameters and returns no value",
                    m.name_span,
                )
                .help("write it as `fn main()`, or `fn main() -> !` if it can fail"));
            }
        }
    }

    // Each function is read even when one before it has an error, to show
    // the first error of each at once.
    let mut wrong: Vec<Diag> = Vec::new();
    for f in &prog.funcs {
        let copy = f.name.contains('[');
        if !f.is_extern && (copy || !prog.only_generic) {
            let warned = c.unused.len();
            c.in_mark = f.method.as_ref().and_then(|m| m.mark);
            let checked = c.check_func(f).map_err(|d| match c.in_mark {
                Some(i) => crate::marks::said_of(d, &prog.marked[i]),
                // Said once for any `T`, or for the types that don't do.
                None if copy && !f.name.contains(generics::UNSHOWN) => {
                    let msg = format!("{} (in `{}`)", d.msg, f.shown());
                    Diag { msg, ..d }
                }
                None => d,
            });
            if let Err(d) = checked {
                // (Once for all the types a generic function is used with.)
                if !wrong.iter().any(|w| w.span == d.span) {
                    wrong.push(d);
                }
                c.leave_function();
            }
            // A copy's warnings are its generic function's, said once.
            if copy && !prog.only_generic {
                c.unused.truncate(warned);
            }
        }
    }
    if !wrong.is_empty() {
        let mut first = wrong.remove(0);
        first.more = wrong;
        return Err(first);
    }
    // What writes a driver's values, brought by name to the file of its
    // connection, is used by the programs that send some (rows.rs).
    let drivers: HashSet<String> = c.speaks.keys().filter_map(|t| c.home_of(t)).collect();
    let for_programs = |module: &String, name: &String| {
        drivers.contains(module) && crate::rows::WRITERS.iter().any(|(n, _)| n == name)
    };
    for (module, list) in &prog.named {
        for (_, w, _) in list.iter().filter(|(n, ..)| for_programs(module, n)) {
            c.used_imports
                .borrow_mut()
                .insert((module.clone(), w.clone()));
        }
    }
    // Imports a module never uses.
    let used = c.used_imports.borrow().clone();
    for (module, imps) in prog.import_spans.iter().filter(|_| !prog.only_generic) {
        for (m, span) in imps {
            if !used.contains(&(module.clone(), m.clone())) {
                if prog.listed_spans.contains(span) {
                    c.unused.push(Unused {
                        module: module.clone(),
                        diag: Diag::new(format!("module `{m}` is imported but never used"), *span)
                            .help(format!("remove `{m}` from the braces of the `import` line (`binx check --fix` can do this)")),
                        fix: Fix::DeleteName(*span, None),
                    });
                    continue;
                }
                c.unused.push(Unused {
                    module: module.clone(),
                    diag: Diag::new(format!("module `{m}` is imported but never used"), *span)
                        .help(format!(
                            "remove `import {m}` (`binx check --fix` can do this)"
                        )),
                    fix: Fix::DeleteImport(*span),
                });
            }
        }
    }
    // Names listed in an import's braces that the file never uses.
    for (module, name, span) in &prog.named_unused {
        if prog.only_generic || for_programs(module, name) {
            continue;
        }
        let listed = prog.named.get(module).into_iter().flatten();
        let file = listed
            .filter(|(_, _, at)| at == span)
            .map(|(_, written, _)| written)
            .find(|written| {
                let known = prog.aliases.get(module).and_then(|a| a.get(*written));
                known
                    .into_iter()
                    .chain([*written])
                    .any(|m| used.contains(&(module.clone(), m.clone())))
            });
        c.unused.push(Unused {
            module: module.clone(),
            diag: Diag::new(format!("`{name}` is imported but never used"), *span).help(format!(
                "remove `{name}` from the braces of the `import` line (`binx check --fix` can do this)"
            )),
            fix: Fix::DeleteName(*span, file.cloned()),
        });
    }
    // Whole numbers too large for an Int that didn't become Decimals.
    if let Some(&(_, span)) = c.big_ints.iter().find(|(id, _)| !c.dec_lits.contains(id)) {
        return Err(Diag::new("number is too large for Int", span).help(
            "an Int goes up to 9223372036854775807; for bigger whole numbers use a Decimal (up to 38 digits): `let n: Decimal = 9223372036854775808`",
        ));
    }
    for &(id, span) in &c.named_chans {
        if matches!(&c.callees[id], Some(Callee::ChanNamed(Type::Never))) {
            return Err(Diag::new("cannot tell what this named channel carries", span).help(
                "write its type where you keep it: `let inbox: Channel[Email] = channel_named(\"mailer\")`",
            ));
        }
    }
    // An arm with several patterns is checked once per pattern: say it once.
    let mut unused = std::mem::take(&mut c.unused);
    let mut said = HashSet::new();
    unused.retain(|u| said.insert((u.diag.span, u.diag.msg.clone())));
    // Nor is a name that only another copy of a mark's function uses.
    unused.retain(|u| {
        let at = u.diag.span.start;
        !prog.left_out.iter().any(|(name, begins, read)| {
            (*begins..*read).contains(&at) && u.diag.msg.starts_with(&format!("`{name}` "))
        })
    });
    Ok(Checked {
        asked: std::mem::take(&mut c.asked),
        used_imports: used,
        var_calls: std::mem::take(&mut c.var_calls),
        answer_calls: std::mem::take(&mut c.answer_calls),
        braces: std::mem::take(&mut c.braces),
        nowhere: std::mem::take(&mut c.nowhere),
        const_uses: std::mem::take(&mut c.const_uses),
        auto_try: std::mem::take(&mut c.auto_try),
        deep_eqs: std::mem::take(&mut c.deep_eqs),
        enum_texts: std::mem::take(&mut c.enum_texts),
        drop_tails: std::mem::take(&mut c.drop_tails),
        reserved_calls: std::mem::take(&mut c.reserved_calls),
        catches: std::mem::take(&mut c.catches),
        types: c.types,
        wrap: c.wrap,
        to_byte: c.to_byte,
        okwrap: c.okwrap,
        error_sid: c.error_sid,
        result_inner: c.result_inner,
        interfaces: c.interfaces.keys().copied().collect(),
        received_inner: c.received_inner,
        err_sid: c.err_sid,
        unit_ok: c.results.get(&Type::Unit).map(|&eid| c.enums[eid].cases[0]),
        structs: c.structs,
        callees: c.callees,
        fnrefs: c.fnrefs,
        closures: c.closures,
        adapted: c.adapted,
        filled: c.filled,
        queries: c.queries,
        rows: c.rows,
        valued: c.valued,
        joined: c.joined,
        brought: c.brought,
        extended: c.extended,
        parts: c.parts,
        json: c.json,
        json_reveal: c.json_reveal,
        hidden: c.hidden,
        private_fields: c.private_fields,
        unused,
        float_lits: c.float_lits,
        dec_lits: c.dec_lits,
        debug_calls: c.debug_calls,
        unsized_chans: c.unsized_chans,
        enums: c.enums,
        case_values: c.case_values,
        text_cases: c.text_cases,
        text_arms: c.text_arms,
        proven: HashSet::new(),
        guards: HashMap::new(),
    })
}

impl Checker {
    pub fn tn(&self, t: &Type) -> String {
        match t {
            Type::Int => "Int".into(),
            Type::Float => "Float".into(),
            Type::Decimal => "Decimal".into(),
            Type::Bool => "Bool".into(),
            Type::Str => "String".into(),
            Type::Bytes => "Bytes".into(),
            Type::Byte => "Byte".into(),
            Type::Unit => "no value".into(),
            Type::Never => "unknown".into(),
            Type::Struct(i) => self.structs[*i].name.clone(),
            Type::Enum(i) => self.enums[*i].name.clone(),
            Type::List(x) => format!("List[{}]", self.tn(x)),
            Type::Map(k, v) => format!("Map[{}, {}]", self.tn(k), self.tn(v)),
            Type::Chan(x) => format!("Channel[{}]", self.tn(x)),
            Type::Proc => "Process".into(),
            Type::Opt(x) if **x == Type::Never => "none".into(),
            Type::Opt(x) => format!("{}?", crate::ast::grouped(self.tn(x))),
            Type::Func(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|p| self.tn(p)).collect();
                match **r {
                    Type::Unit => format!("fn({})", ps.join(", ")),
                    _ => format!("fn({}) -> {}", ps.join(", "), self.tn(r)),
                }
            }
            Type::Json => "Json".into(),
        }
    }

    /// The enum for `t!` (`!` alone when `t` is Unit), made on first use:
    /// cases `ok` (with `value: t`, none for `!`) and the shared `err`.
    fn result_type(&mut self, t: Type) -> Type {
        if let Some(&eid) = self.results.get(&t) {
            return Type::Enum(eid);
        }
        let eid = self.enums.len();
        let ok_sid = self.structs.len();
        let fields = if t == Type::Unit {
            Vec::new()
        } else {
            vec![("value".into(), t.clone())]
        };
        self.structs.push(StructInfo {
            name: "ok".into(),
            module: String::new(),
            fields,
            case_of: Some((eid, 0)),
            same: None,
        });
        let name = if t == Type::Unit {
            "!".to_string()
        } else {
            format!("{}!", crate::ast::grouped(self.tn(&t)))
        };
        self.enums.push(EnumInfo {
            name,
            module: String::new(),
            cases: vec![ok_sid, self.err_sid],
            texts: Vec::new(),
        });
        self.results.insert(t.clone(), eid);
        self.result_inner.insert(eid, t);
        Type::Enum(eid)
    }

    /// The enum `Received[t]` that `receive_within` answers, made on first
    /// use: `Message(value: t)`, `TimedOut` and `Closed`, in this order (the
    /// interpreter and `ChanRecvWithin` in codegen.rs rely on it). A case is
    /// looked up in the enum being matched, so a program's own `Closed` or
    /// `Message` never gets in the way.
    fn received_type(&mut self, t: Type) -> Type {
        if let Some(&eid) = self.received.get(&t) {
            return Type::Enum(eid);
        }
        let eid = self.enums.len();
        let first = self.structs.len();
        let cases = [
            ("Message", vec![("value".to_string(), t.clone())]),
            ("TimedOut", Vec::new()),
            ("Closed", Vec::new()),
        ];
        for (i, (name, fields)) in cases.into_iter().enumerate() {
            self.structs.push(StructInfo {
                name: name.into(),
                module: String::new(),
                fields,
                case_of: Some((eid, i)),
                same: None,
            });
        }
        self.enums.push(EnumInfo {
            name: format!("Received[{}]", self.tn(&t)),
            module: String::new(),
            cases: (first..first + 3).collect(),
            texts: Vec::new(),
        });
        self.received.insert(t.clone(), eid);
        self.received_inner.insert(eid, t);
        Type::Enum(eid)
    }

    /// Is `t` what `receive_within` answers?
    fn is_received(&self, t: &Type) -> bool {
        matches!(t, Type::Enum(eid) if self.received_inner.contains_key(eid))
    }

    /// For a `T!` result type: T (Unit for `!`).
    fn result_of(&self, t: &Type) -> Option<&Type> {
        match t {
            Type::Enum(eid) => self.result_inner.get(eid),
            _ => None,
        }
    }

    /// Does a value of type `t` fit where the result type `want` is
    /// expected? An error does, as does a value of the result's type (it
    /// becomes the `ok` case: marked on expression `id`).
    fn fit_result(&mut self, t: &Type, want: &Type, id: Option<usize>) -> bool {
        let Some(inner) = self.result_of(want).cloned() else {
            return false;
        };
        let Type::Enum(eid) = want else {
            unreachable!()
        };
        if t == want || *t == Type::Enum(self.err_any) || *t == Type::Never {
            return true;
        }
        if self.result_of(t).is_some() {
            return false;
        }
        match compat(t, &inner) {
            Some(w) => {
                if let Some(id) = id {
                    if w {
                        self.wrap[id] = true;
                    }
                    self.okwrap[id] = Some(self.enums[*eid].cases[0]);
                }
                true
            }
            // An `Error` caught earlier (`catch e { ...; return e }`) is
            // the failure case: it passes up unchanged, kind and fields
            // included. Every result shares that `err` case.
            None if *t == Type::Struct(self.error_sid) => match id {
                Some(id) => {
                    self.okwrap[id] = Some(self.err_sid);
                    true
                }
                None => false,
            },
            None => false,
        }
    }

    /// `down ? Unavailable("...") : none`: a failure or nothing, so far of no
    /// type in particular. Where an `Int?!` is wanted, it's one: every branch
    /// is told so. The same for `[]` and `{}` beside a failure.
    fn result_becomes(&mut self, e: &Expr, want: &Type) -> bool {
        let t = self.types[e.id].clone();
        if t == *want || t == Type::Enum(self.err_any) {
            return true;
        }
        let (Some(x), Some(y)) = (self.result_of(&t), self.result_of(want)) else {
            // A branch with the value itself, or an `Error` caught earlier.
            let Type::Enum(eid) = want else {
                return false;
            };
            if self.okwrap[e.id].is_some_and(|sid| sid != self.err_sid) {
                self.okwrap[e.id] = Some(self.enums[*eid].cases[0]);
            }
            return true;
        };
        if !contains_never(x) || compat(x, y) != Some(false) {
            return false;
        }
        let ends: Vec<&Block> = match &e.kind {
            ExprKind::If {
                then,
                els: Some(els),
                ..
            } => vec![then, els],
            ExprKind::Match { arms, .. } => arms.iter().map(|a| &a.body).collect(),
            _ => return false,
        };
        self.types[e.id] = want.clone();
        ends.into_iter()
            .filter_map(tail_of)
            .all(|x| self.result_becomes(x, want))
    }

    /// The same among branches: `5`, and `down ? Unavailable("...") : none`.
    fn results_agree(&mut self, each: &[Option<&Expr>], branches: &mut [(Type, Option<usize>)]) {
        let open = |c: &Self, t: &Type| c.result_of(t).is_some_and(contains_never);
        if !branches.iter().any(|(t, _)| open(self, t)) {
            return;
        }
        let made = Type::Enum(self.err_any);
        let mut all = Type::Never;
        for (t, _) in branches.iter().filter(|(t, _)| *t != made) {
            let Some(j) = join2(&all, self.result_of(t).unwrap_or(t)) else {
                return;
            };
            all = j;
        }
        if contains_never(&all) {
            return;
        }
        let want = self.result_type(all);
        for (e, b) in each.iter().zip(branches.iter_mut()) {
            if open(self, &b.0) && e.is_some_and(|e| self.result_becomes(e, &want)) {
                b.0 = want.clone();
            }
        }
    }

    /// A parameter's type: like `resolve`, but `Json` is allowed.
    fn resolve_param(&mut self, t: &TypeExpr) -> R<Type> {
        match t {
            TypeExpr::Named(n, _) if n == "Json" => Ok(Type::Json),
            _ => self.resolve(t),
        }
    }

    /// Is `t` an enum that has a text (enums.rs)?
    fn has_text(&self, t: &Type) -> bool {
        matches!(t, Type::Enum(eid) if !self.enums[*eid].texts.is_empty())
    }

    /// How this file writes the case `case` of an enum of `home`: `Paid`, or
    /// `shop.Paid`. `None` when it doesn't import that file.
    fn case_here(&self, home: &str, case: &str) -> Option<String> {
        if home == self.module {
            return Some(case.to_string());
        }
        let mut names = self.imports.get(&self.module)?.iter();
        let its = |m: &&String| {
            !m.contains(generics::UNSHOWN) && self.import_target(m).as_deref() == Some(home)
        };
        names.find(its).map(|m| format!("{m}.{case}"))
    }

    /// Help for the text `e`, which arrives while the program runs, where the
    /// enum `eid` is wanted: how to read one.
    fn from_text_help(&self, eid: usize, e: &Expr) -> String {
        let name = self.tn(&Type::Enum(eid));
        let x = short_text(e).unwrap_or_else(|| "text".into());
        format!("read it from the text: `{name}.from({x})`, which fails with any text that isn't one of its own")
    }

    /// `language("pt-BT")`: no case of `eid` has this text.
    fn no_such_text(&self, eid: usize, text: &str, span: Span) -> Diag {
        let name = self.tn(&Type::Enum(eid));
        crate::enums::no_such_text(&name, &self.enums[eid].texts, text, span)
    }

    /// Help for an enum of the program where a text is wanted.
    fn no_text_help(&self, eid: usize) -> Option<String> {
        let e = &self.enums[eid];
        let sid = *e
            .cases
            .iter()
            .find(|s| !self.structs[**s].fields.is_empty())?;
        let ours = !self.interfaces.contains_key(&eid)
            && !self.result_inner.contains_key(&eid)
            && !self.received_inner.contains_key(&eid);
        ours.then(|| format!("only an enum whose cases all have no fields has a text, and `{}` of `{}` has some: write a `match` that says what each case is", self.structs[sid].name, bare(&e.name)))
    }

    /// Can values of type `t` be converted to JSON? Err names the part that can't.
    fn encodable(&self, t: &Type, seen: &mut Vec<usize>) -> Result<(), String> {
        match t {
            Type::Int | Type::Float | Type::Decimal | Type::Bool | Type::Str | Type::Never => {
                Ok(())
            }
            Type::List(x) if **x == Type::Byte => Err(self.tn(t)),
            Type::List(x) | Type::Opt(x) => self.encodable(x, seen),
            // A JSON object; Int keys are written as strings ("1").
            Type::Map(_, v) => self.encodable(v, seen),
            Type::Enum(eid) if self.interfaces.contains_key(eid) => {
                Err(format!("interface {}", self.enums[*eid].name))
            }
            Type::Enum(eid) if !self.enums[*eid].texts.is_empty() => Ok(()),
            Type::Enum(eid) => Err(format!("enum {}", self.enums[*eid].name)),
            Type::Struct(sid) => {
                if seen.contains(sid) {
                    return Ok(());
                }
                seen.push(*sid);
                self.all_open(*sid)?;
                for (_, ft) in &self.structs[*sid].fields {
                    self.encodable(ft, seen)?;
                }
                Ok(())
            }
            other => Err(self.tn(other)),
        }
    }

    /// The program-wide name of module `m` as the current module imports it,
    /// if it does (counting the import as used).
    fn import_target(&self, m: &str) -> Option<String> {
        // Written by closures::lower, in any file.
        if m == "$json" {
            return Some("json".into());
        }
        if !self.imports_module(m) {
            return None;
        }
        Some(
            self.aliases
                .get(&self.module)
                .and_then(|a| a.get(m))
                .cloned()
                .unwrap_or_else(|| m.to_string()),
        )
    }

    /// The module that `m` before a `.` means, unless a variable has that
    /// name. A name taken with `import order.{Line}` was written as
    /// `order.Line` by the compiler (imports.rs, over no text at all): it
    /// means the module even beside a variable called `order`.
    fn module_meant(&self, m: &str, span: Span) -> Option<String> {
        if span.start != span.end && self.lookup(m).is_some() {
            return None;
        }
        self.import_target(m)
    }

    /// Help for `tar.nope`, where `tar` (as this file writes it) has no such
    /// name: one that is nearly it, or all of them.
    fn what_it_offers(&self, written: &str, name: &str, types: bool) -> String {
        /// More than these is a list that nobody reads.
        const MOST: usize = 24;
        let module = self.import_target(written);
        let Some(names) = module.and_then(|m| self.offers.get(&m)) else {
            return format!("check the spelling; docs/stdlib.md lists what `{written}` offers");
        };
        // `GB` is a constant, `Entry` a type.
        let constant = |n: &str| n.len() > 1 && !n.contains(char::is_lowercase);
        let fits = |n: &&str| !types || n.starts_with(char::is_uppercase) && !constant(n);
        let names: Vec<&str> = names.iter().map(String::as_str).filter(fits).collect();
        let close = did_you_mean(name, names.iter().copied());
        if let Some(close) = close.filter(|c| !mistaken_for_a_type(name, c)) {
            return format!("did you mean `{written}.{close}`?");
        }
        // `throttle.per_minute`, which another package of this file has.
        let others = self.imports.get(&self.module).into_iter().flatten();
        let there = others.filter(|m| !m.contains(generics::UNSHOWN)).find(|m| {
            let its = self.import_target(m).and_then(|m| self.offers.get(&m));
            its.is_some_and(|names| names.iter().any(|n| n == name))
        });
        if let Some(m) = there {
            return format!("`{m}` has it: `{m}.{name}`");
        }
        let kind = if types { "types" } else { "names" };
        match names.len() {
            0 => format!("`{written}` has no {kind} for other files"),
            n if n > MOST => format!(
                "`{written}` offers {}, and {} more",
                names[..MOST].join(", "),
                n - MOST
            ),
            _ => format!("`{written}` offers {}", names.join(", ")),
        }
    }

    /// A local name can't be a constant's: one name, one meaning.
    fn not_a_constant(&self, name: &str, span: Span) -> R<()> {
        if self
            .consts
            .contains(&(self.module.clone(), name.to_string()))
        {
            return Err(Diag::new(format!("`{name}` is a constant of this file"), span)
                .help(format!("a variable can't have a constant's name, or `{name}` would mean two things here: pick another name")));
        }
        if let Some(m) = self.named.get(&(self.module.clone(), name.to_string())) {
            return Err(Diag::new(format!("`{name}` is imported from `{m}` in this file"), span)
                .help(format!("a variable can't have an imported name, or `{name}` would mean two things here: pick another name")));
        }
        Ok(())
    }

    /// `x.m(...)` where `m` is a `var fn`: allowed only as a statement of
    /// its own, on a `var` (or its fields), never through an index.
    fn var_call(&mut self, e: &Expr, recv: &Expr, m: &crate::ast::Method) -> R<()> {
        let call = format!(
            "{}.{}",
            short_text(recv).unwrap_or_else(|| "value".into()),
            m.name
        );
        if m.answers && !self.firsts.contains(&e.id) {
            let root = crate::ast::as_place(recv).map_or("its value", |p| p.root);
            return Err(Diag::new(
                format!("`{}` changes `{root}`, so its answer goes to a variable first", m.name),
                e.span,
            )
            .help(format!(
                "write `let answer = {call}(...)` on a line of its own, then use `answer`; in a loop, `while true {{` with that line first"
            )));
        }
        if !m.answers && self.stmt_expr != Some(e.id) {
            return Err(Diag::new(
                format!(
                    "`{}` changes its value and returns nothing, so it can't be used as a value",
                    m.name
                ),
                e.span,
            )
            .help(format!("call it on a line of its own: `{call}(...)`")));
        }
        // `tea.add_twice()`, with its body in an interface: `tea` was put in the
        // interface for the call (interfaces.rs), and it's that one that changes.
        if let ExprKind::Call { name, args, .. } = &recv.kind {
            if let (true, Some(Type::Enum(eid)), [on]) =
                (name.contains('#'), self.types.get(recv.id), &args[..])
            {
                let of = bare(&self.enums[*eid].name);
                return Err(Diag::new(
                    format!(
                        "`{}` has its body in `{of}`, so it changes only a variable of the type `{of}`",
                        m.name
                    ),
                    e.span,
                )
                .help(format!(
                    "say the type where the variable is declared: `var {}: {of} = ...`",
                    short_text(&on.value).unwrap_or_else(|| "it".into())
                )));
            }
        }
        let place = crate::ast::as_place(recv);
        let Some(place) = place else {
            return Err(Diag::new(
                format!(
                    "`{}` changes the value it's called on, so it needs a variable",
                    m.name
                ),
                recv.span,
            )
            .help(format!(
                "put the value in a `var` first: `var x = ...`, then `x.{}(...)`",
                m.name
            )));
        };
        if place
            .steps
            .iter()
            .any(|s| matches!(s, crate::ast::Step::Index { .. }))
        {
            return Err(Diag::new(format!("`{}` changes the value it's called on, and can't be called on a list or map item directly", m.name), recv.span)
                .help(format!("take the item out, change it, put it back: `var item = xs[i]`, `item.{}(...)`, `xs[i] = item`", m.name)));
        }
        if self.captured(place.root) {
            return Err(self.captured_change(place.root, place.root_span));
        }
        match self.lookup(place.root) {
            Some(l) if l.mutable => {}
            Some(_) if place.root == "self" => {
                return Err(Diag::new(
                    format!("`{}` changes `self`, which only a `var fn` can do", m.name),
                    recv.span,
                )
                .help("make this method a `var fn` too, or call it on a copy: `var copy = self`"));
            }
            Some(_) => {
                return Err(Diag::new(
                    format!("`{}` changes `{}`, which is a `let`", m.name, place.root),
                    recv.span,
                )
                .help(format!(
                    "declare it with `var {}` to let it change",
                    place.root
                )));
            }
            None if self
                .consts
                .contains(&(self.module.clone(), place.root.to_string())) =>
            {
                return Err(Diag::new(
                    format!(
                        "`{}` changes `{}`, which is a constant, and constants never change",
                        m.name, place.root
                    ),
                    recv.span,
                )
                .help(format!(
                    "change a copy: `var copy = {}`, then `copy.{}(...)`",
                    place.root, m.name
                )));
            }
            // A constant of another file, the case of an enum...
            None => {
                return Err(Diag::new(
                    format!(
                        "`{}` changes the value it's called on, so it needs a variable",
                        m.name
                    ),
                    recv.span,
                )
                .help(format!(
                    "change a copy: `var copy = {}`, then `copy.{}(...)`",
                    short_text(recv).unwrap_or_else(|| "...".into()),
                    m.name
                )));
            }
        }
        if m.answers {
            self.last_changed = Some(self.types[recv.id].clone());
            self.answer_calls.push(e.id);
        }
        self.var_calls.push(e.id);
        Ok(())
    }

    /// The methods of a struct or enum type, by name, in the order written.
    fn methods_of(&self, t: &Type) -> Vec<String> {
        let (module, name) = match t {
            Type::Struct(sid) => (&self.structs[*sid].module, bare(&self.structs[*sid].name)),
            Type::Enum(eid) => (&self.enums[*eid].module, bare(&self.enums[*eid].name)),
            _ => return Vec::new(),
        };
        let prefix = qualify(module, &format!("{name}$"));
        let mut found: Vec<(&String, &Sig)> = self
            .sigs
            .iter()
            .filter(|(k, s)| {
                // `city$0default` is a field's default, not a method.
                k.strip_prefix(&prefix).is_some_and(|n| !n.contains('$'))
                    && s.method.as_ref().is_none_or(|m| !m.private && !m.on_type)
            })
            .collect();
        found.sort_by_key(|(_, s)| s.order);
        // (`read[Int]` is a copy of `read`, which comes below.)
        let mut names: Vec<String> = found
            .into_iter()
            .map(|(k, _)| k[prefix.len()..].to_string())
            .filter(|n| !n.contains('['))
            .collect();
        // Those with types of their own, `fn read[T](self)`.
        let mut own: Vec<(usize, &str)> = self
            .templates
            .funcs
            .iter()
            .filter(|(_, f)| f.method.as_ref().is_some_and(|m| !m.private && !m.on_type))
            .filter_map(|(k, f)| Some((f.name_span.start, k.strip_prefix(&prefix)?)))
            .collect();
        own.sort_unstable();
        names.extend(own.into_iter().map(|(_, n)| n.to_string()));
        if self.has_text(t) && !names.iter().any(|n| n == "text") {
            names.push("text".into());
        }
        names
    }

    /// Help for `x.name()` when x's type has no such method: what it has.
    fn no_method_help(&self, t: &Type, name: &str) -> String {
        let methods = self.methods_of(t);
        let no_text = match (t, name) {
            (Type::Enum(eid), "text") => self.no_text_help(*eid),
            _ => None,
        };
        if let Some(why) = no_text {
            return why;
        }
        // (Not the private ones, which this file can't use.)
        let fields: Vec<String> = match t {
            Type::Struct(sid) => self.structs[*sid]
                .fields
                .iter()
                .map(|(n, _)| n.clone())
                .filter(|n| !self.closed(*sid, n))
                .collect(),
            _ => Vec::new(),
        };
        if let Some(close) = did_you_mean(name, methods.iter().map(String::as_str)) {
            return format!("did you mean `{close}`?");
        }
        if fields.iter().any(|f| f == name) {
            return format!("`{name}` is a field: read it without `()`, as `.{name}`");
        }
        let tn = self.tn(t);
        match (methods.is_empty(), fields.is_empty()) {
            (false, false) => format!(
                "{tn}'s methods: {}; its fields: {}",
                methods.join(", "),
                fields.join(", ")
            ),
            (false, true) => format!("{tn}'s methods: {}", methods.join(", ")),
            _ => format!("write it inside `type {}`: `fn {name}(self) {{`", bare(&tn)),
        }
    }

    /// For `x.name()` that isn't a method: a function `name` taking x's
    /// type first, here or in the type's module, as it would be called.
    fn plain_fn_for(&self, t: &Type, name: &str) -> Option<String> {
        let takes = |k: &str| {
            self.sigs.get(k).is_some_and(|s| {
                s.method.is_none() && s.params.first().is_some_and(|p| compat(t, p).is_some())
            })
        };
        if takes(&qualify(&self.module, name)) {
            return Some(name.to_string());
        }
        let module = match t {
            Type::Struct(sid) => &self.structs[*sid].module,
            Type::Enum(eid) => &self.enums[*eid].module,
            _ => return None,
        };
        (module != &self.module && takes(&qualify(module, name)))
            .then(|| format!("{}.{name}", module.rsplit('$').next().unwrap_or(module)))
    }

    /// Does the current module import the module named `global` program-wide,
    /// under any name (`import process as p`)? Counts that import as used.
    fn imports_as(&self, global: &str) -> bool {
        let written: Vec<String> = self.imports.get(&self.module).cloned().unwrap_or_default();
        written.iter().any(|w| {
            let g = self
                .aliases
                .get(&self.module)
                .and_then(|a| a.get(w))
                .map_or(w.as_str(), |g| g.as_str());
            g == global && self.imports_module(w)
        })
    }

    /// The name this file imports `global` under: `w` for `import web as w`.
    fn written_as(&self, global: &str) -> String {
        let all = self.aliases.get(&self.module);
        all.and_then(|a| a.iter().find(|(_, g)| *g == global))
            .map_or(global, |(w, _)| w)
            .to_string()
    }

    /// Does the current module import `m`? Counts the import as used.
    fn imports_module(&self, m: &str) -> bool {
        let yes = self
            .imports
            .get(&self.module)
            .is_some_and(|v| v.iter().any(|x| x == m));
        if yes {
            // (`mail.Message`, that `mail` exports: exports.rs.)
            let written = m.rsplit(generics::UNSHOWN).next().unwrap_or(m);
            self.used_imports
                .borrow_mut()
                .insert((self.module.clone(), written.to_string()));
        }
        yes
    }

    /// Does the current module declare a type `name` of its own?
    fn own_type(&self, name: &str) -> bool {
        let key = qualify(&self.module, name);
        self.struct_ids.contains_key(&key) || self.enum_ids.contains_key(&key)
    }

    // ------------------------------------------------- generics (generics.rs)

    /// A call that may be of generic code: `want` tells it a `T` that no
    /// argument does.
    fn want_copy(&mut self, e: &Expr, want: &Type) {
        if self.templates.is_empty() {
            return;
        }
        let mut last = |b: &Block| {
            if let Some(StmtKind::Expr(e)) = b.last().map(|s| &s.kind) {
                self.want_copy(e, want);
            }
        };
        match &e.kind {
            ExprKind::If {
                then,
                els: Some(els),
                ..
            } => {
                last(then);
                last(els);
            }
            ExprKind::Match { arms, .. } => arms.iter().for_each(|a| last(&a.body)),
            ExprKind::Catch { value, body, .. } => {
                last(body);
                self.want_copy(value, want);
            }
            ExprKind::Coalesce(l, r) => {
                self.want_copy(l, want);
                self.want_copy(r, want);
            }
            ExprKind::List(_) | ExprKind::Map(_) => {
                let want = self.result_of(want).unwrap_or(want);
                let want = if let Type::Opt(x) = want { x } else { want };
                match (&e.kind, want.clone()) {
                    (ExprKind::List(items), Type::List(item)) => {
                        items.iter().for_each(|x| self.want_copy(x, &item));
                    }
                    (ExprKind::Map(items), Type::Map(_, v)) => {
                        items.iter().for_each(|(_, x)| self.want_copy(x, &v));
                    }
                    _ => {}
                }
            }
            ExprKind::Call { .. }
            | ExprKind::Method { .. }
            | ExprKind::Var(_)
            | ExprKind::Field { .. } => {
                self.copy_want.insert(e.id, want.clone());
            }
            _ => {}
        }
    }

    /// `let all: List[Int!] = [check(1), check(2)]`: the list asks for results,
    /// so a failure stays in it, where elsewhere it would pass up.
    fn keep_failures(&mut self, e: &Expr, want: &Type) {
        // `high ? [check(1)] : [check(2)]`: each branch gives the list.
        if matches!(
            &e.kind,
            ExprKind::If { els: Some(_), .. } | ExprKind::Match { .. }
        ) {
            return each_tail(e, &mut |x| self.keep_failures(x, want));
        }
        let want = self.result_of(want).unwrap_or(want);
        let want = if let Type::Opt(x) = want { x } else { want };
        let (items, of): (Vec<&Expr>, Type) = match (&e.kind, want) {
            (ExprKind::List(items), Type::List(of)) => (items.iter().collect(), (**of).clone()),
            (ExprKind::Map(items), Type::Map(_, of)) => {
                (items.iter().map(|(_, x)| x).collect(), (**of).clone())
            }
            _ => return,
        };
        let results = self.result_of(&of).is_some();
        for x in items {
            if results {
                self.fn_tails.insert(x.id);
                branch_tails(x, &mut self.fn_tails);
            }
            self.keep_failures(x, &of);
        }
    }

    /// The same for the last value of a function that gives such a list.
    fn keep_in_last(&mut self, body: &Block, want: &Type) {
        if let Some(e) = tail_of(body) {
            self.keep_failures(e, want);
        }
    }

    /// The type `t` as a declaration would write it, in any module and in
    /// any later check.
    fn as_written(&self, t: &Type, span: Span) -> TypeExpr {
        let again = |t: &Type| Box::new(self.as_written(t, span));
        match t {
            Type::List(x) => TypeExpr::List(again(x), span),
            Type::Map(k, v) => TypeExpr::Map(again(k), again(v), span),
            Type::Chan(x) => TypeExpr::Chan(again(x), span),
            Type::Opt(x) => TypeExpr::Opt(again(x), span),
            Type::Func(params, ret) => TypeExpr::Fn(
                params.iter().map(|p| self.as_written(p, span)).collect(),
                (**ret != Type::Unit).then(|| again(ret)),
                span,
            ),
            Type::Struct(sid) if *sid == self.error_sid => TypeExpr::Named("Error".into(), span),
            Type::Struct(_) | Type::Enum(_) if self.copy_of.contains_key(t) => {
                let (of, given) = &self.copy_of[t];
                let given = given.iter().map(|t| self.as_written(t, span)).collect();
                TypeExpr::App(format!("{ABSOLUTE}{of}"), given, span)
            }
            Type::Enum(eid) if *eid == self.failure_eid => TypeExpr::Named("Failure".into(), span),
            Type::Enum(eid) if self.received_inner.contains_key(eid) => {
                TypeExpr::Received(again(&self.received_inner[eid]), span)
            }
            Type::Enum(eid) if self.result_inner.contains_key(eid) => {
                let inner = &self.result_inner[eid];
                TypeExpr::Res((*inner != Type::Unit).then(|| again(inner)), span)
            }
            _ => TypeExpr::Known(t.clone(), span),
        }
    }

    fn all_written(&self, given: &[Type]) -> Vec<TypeExpr> {
        let at = Span::new(0, 0);
        given.iter().map(|t| self.as_written(t, at)).collect()
    }

    /// Reads part of a template's declaration, in its own module, with its
    /// parameters standing for `given`.
    fn in_template<T>(
        &mut self,
        module: &str,
        params: &[TypeParam],
        given: &[Type],
        read: impl FnOnce(&mut Self) -> R<T>,
    ) -> R<T> {
        let names = params.iter().map(|p| p.name.clone());
        let bound = names.zip(given.iter().cloned()).collect();
        let bound = std::mem::replace(&mut self.bound, bound);
        let module = std::mem::replace(&mut self.module, module.to_string());
        let out = read(self);
        self.bound = bound;
        self.module = module;
        out
    }

    fn wanted(&self, of: &str, given: &[Type], name: &str, span: Span) -> R<Wanted> {
        // (`fn(T) -> Int` has no brackets, and doubles each time.)
        if name.matches('[').count() + name.matches("fn(").count() > generics::DEEPEST {
            let bare = bare(of);
            return Err(Diag::new(
                format!("`{bare}` would need copies for ever longer types, without end"),
                span,
            )
            .help(format!(
                "inside `{bare}`, something uses it again with a type made from its own, like `{bare}[List[T]]`: use it there with `T` itself"
            )));
        }
        Ok(Wanted {
            of: of.to_string(),
            given: given.iter().map(|t| self.as_written(t, span)).collect(),
            name: name.to_string(),
        })
    }

    /// `Page[Order]`: the type it is, asked for when it's the first use.
    fn copied_type(&mut self, key: &str, given: Vec<Type>, span: Span) -> R<Type> {
        let templates = self.templates.clone();
        let t = &templates.types[key];
        if given.len() == t.generics.len() {
            let module = self.module.clone();
            match &mut self.allowed_later {
                Some(later) => later.push((module, key.to_string(), given.clone(), span)),
                None => self.allowed(Of::Type(t), &given, span)?,
            }
        }
        if given.len() != t.generics.len() {
            let names: Vec<&str> = t.generics.iter().map(|p| p.name.as_str()).collect();
            return Err(Diag::new(
                format!(
                    "`{}` takes {} type(s), but {} were given",
                    t.name,
                    names.len(),
                    given.len()
                ),
                span,
            )
            .help(format!(
                "it's declared as `{}[{}]`",
                t.name,
                names.join(", ")
            )));
        }
        let shown: Vec<String> = given.iter().map(|g| self.tn(g)).collect();
        let name = generics::copy_name(&t.name, &shown);
        let full = qualify(&t.module, &name);
        if let Some(&sid) = self.struct_ids.get(&full) {
            return Ok(Type::Struct(sid));
        }
        if let Some(&eid) = self.enum_ids.get(&full) {
            return Ok(Type::Enum(eid));
        }
        let asked = self.wanted(key, &given, &name, span)?;
        self.asked.types.push(asked);
        // Until the copy is declared, what's needed to go on: its fields or
        // cases, and what its methods look like.
        if let Some(cases) = &t.cases {
            let eid = self.enums.len();
            self.enum_ids.insert(full.clone(), eid);
            if let Some(needs) = &t.interface {
                self.interfaces.insert(eid, needs.clone());
            }
            let first = self.structs.len();
            self.enums.push(EnumInfo {
                name: full,
                module: t.module.clone(),
                cases: (first..first + cases.len()).collect(),
                texts: Vec::new(),
            });
            for (tag, case) in cases.iter().enumerate() {
                let key = qualify(&t.module, &format!("{name}#{}", case.name));
                self.case_ids.insert(key, first + tag);
                self.structs.push(StructInfo {
                    name: case.name.clone(),
                    module: t.module.clone(),
                    fields: Vec::new(),
                    case_of: Some((eid, tag)),
                    same: None,
                });
            }
            self.hidden.resize(self.structs.len(), Vec::new());
            self.copy_of
                .insert(Type::Enum(eid), (key.to_string(), given.clone()));
            for (tag, case) in cases.iter().enumerate() {
                self.structs[first + tag].fields =
                    self.copied_fields(&t.module, &t.generics, &given, &case.fields)?;
            }
            self.copied_implements(t, &given, Type::Enum(eid))?;
            self.copied_methods(key, &given, &name)?;
            return Ok(Type::Enum(eid));
        }
        let sid = self.structs.len();
        self.struct_ids.insert(full.clone(), sid);
        self.structs.push(StructInfo {
            name: full,
            module: t.module.clone(),
            fields: Vec::new(),
            case_of: None,
            same: None,
        });
        self.hidden.resize(self.structs.len(), Vec::new());
        self.copy_of
            .insert(Type::Struct(sid), (key.to_string(), given.clone()));
        self.structs[sid].fields = self.copied_fields(&t.module, &t.generics, &given, &t.fields)?;
        self.copied_implements(t, &given, Type::Struct(sid))?;
        self.copied_methods(key, &given, &name)?;
        Ok(Type::Struct(sid))
    }

    fn copied_implements(&mut self, t: &TypeDecl, given: &[Type], ty: Type) -> R<()> {
        self.in_template(&t.module, &t.generics, given, |c| {
            t.implements.iter().try_for_each(|i| c.implement(&ty, i))
        })
    }

    fn copied_fields(
        &mut self,
        module: &str,
        params: &[TypeParam],
        given: &[Type],
        fields: &[FieldDecl],
    ) -> R<Vec<(String, Type)>> {
        self.in_template(module, params, given, |c| {
            let field = |f: &FieldDecl| Ok((f.name.clone(), c.resolve(&f.ty)?));
            fields.iter().map(field).collect()
        })
    }

    fn copied_methods(&mut self, key: &str, given: &[Type], owner: &str) -> R<()> {
        let templates = self.templates.clone();
        let params = &templates.types[key].generics;
        for m in &templates.methods[key] {
            let name = generics::inner(m);
            // One with types of its own waits for its calls.
            if !m.generics.is_empty() {
                let (at, f) = generics::method_of(m, params, &self.all_written(given), owner);
                std::rc::Rc::make_mut(&mut self.templates)
                    .funcs
                    .insert(at, f);
                continue;
            }
            self.copied_fn(m, params, given, &format!("{owner}${name}"), Some(owner))?;
        }
        Ok(())
    }

    /// Declares the copy `name` of the function `f`, as calls see it.
    fn copied_fn(
        &mut self,
        f: &Func,
        params: &[TypeParam],
        given: &[Type],
        name: &str,
        owner: Option<&str>,
    ) -> R<()> {
        let (takes, ret) = self.in_template(&f.module, params, given, |c| {
            let takes = f.params.iter().map(|p| c.resolve_param(&p.ty));
            let takes = takes.collect::<R<Vec<_>>>()?;
            Ok((
                takes,
                f.ret.as_ref().map_or(Ok(Type::Unit), |t| c.resolve(t))?,
            ))
        })?;
        let mut method = f.method.clone();
        if let Some(m) = &mut method {
            match owner {
                Some(owner) => m.owner = owner.to_string(),
                None => m.name = generics::called(f, name).to_string(),
            }
        }
        let sym = symbol(&f.module, name, false);
        if f.attr("ignorable").is_some() {
            self.ignorable.insert(sym.clone());
        }
        let order = self.sigs.len();
        self.sigs.insert(
            qualify(&f.module, name),
            Sig {
                params: takes,
                ret,
                sym,
                ext: false,
                module: f.module.clone(),
                method,
                private: f.private,
                order,
            },
        );
        Ok(())
    }

    /// The copy of the generic function `f` (`key`) for the types `given`,
    /// which `e` uses.
    fn fn_copy(&mut self, e: &Expr, key: &str, f: &Func, given: &[Type], span: Span) -> R<String> {
        let types: Vec<String> = given.iter().map(|g| self.tn(g)).collect();
        let name = generics::copy_name(&f.name, &types);
        let full = qualify(&f.module, &name);
        if !self.sigs.contains_key(&full) {
            let asked = self.wanted(key, given, &name, span)?;
            self.asked.funcs.push(asked);
            self.copied_fn(f, &f.generics, given, &name, None)?;
        }
        let called = generics::called(f, &name);
        self.asked.calls.insert(e.id, called.to_string());
        Ok(full)
    }

    /// A generic function used as a value, `each(prices, double)`: where it
    /// goes says which types it's for.
    fn generic_value(&mut self, e: &Expr, key: &str, shown: &str) -> R<Type> {
        let want = self.copy_want.remove(&e.id);
        let templates = self.templates.clone();
        let f = &templates.funcs[key];
        let mut found: Vec<Option<Type>> = vec![None; f.generics.len()];
        if let Some(Type::Func(takes, gives)) = &want {
            for (p, t) in f.params.iter().zip(takes) {
                self.learn(&p.ty, t, &f.generics, &mut found);
            }
            if let Some(r) = &f.ret {
                self.learn(r, gives, &f.generics, &mut found);
            }
        }
        let Some(given) = found.into_iter().collect::<Option<Vec<Type>>>() else {
            let xs = ["x", "y", "z"][..f.params.len().min(3)].join(", ");
            return Err(Diag::new(
                format!("`{shown}` is for many types, and nothing here tells which one"),
                e.span,
            )
            .help(format!(
                "give a function that calls it: `fn({xs}) => {shown}({xs})`; or say the type: `let f: fn(Int) -> Int = {shown}`"
            )));
        };
        self.allowed(Of::Func(f), &given, e.span)?;
        let copy = self.fn_copy(e, key, f, &given, e.span)?;
        self.fn_value(e, &copy, shown)
    }

    /// A use of the generic function, type or case `key` (or `Page$empty`, a
    /// function of a generic type): works out what its types are, and gives
    /// the name of the copy.
    fn copy_for(
        &mut self,
        e: &Expr,
        key: &str,
        shown: &str,
        name_span: Span,
        recv: Option<&Expr>,
        args: &[Arg],
    ) -> R<String> {
        let want = self.copy_want.remove(&e.id);
        let templates = self.templates.clone();
        let what = templates.get(key).expect("the caller found it");
        let (module, params, mut takes) = (what.module(), what.params(), what.takes());
        let f = what.func();
        if let Some(f) = f.filter(|f| f.params.len() != args.len() + recv.is_some() as usize) {
            let mut ps: Vec<String> = f.params.iter().map(|p| p.ty.written()).collect();
            let skip = recv.is_some() as usize;
            let needs = ps.len() - skip;
            if recv.is_some() {
                ps[0] = "self".into();
            }
            return Err(Diag::new(
                format!(
                    "`{shown}` takes {needs} argument(s), but {} were given",
                    args.len()
                ),
                e.span,
            )
            .help(format!("it is declared as `fn {shown}({})`", ps.join(", "))));
        }
        let mut found: Vec<Option<Type>> = vec![None; params.len()];
        if let Some(r) = recv {
            let (_, ty) = takes.remove(0);
            let t = self.types[r.id].clone();
            self.learn(ty, &t, params, &mut found);
        }
        for (i, a) in args.iter().enumerate() {
            let ty = match &a.name {
                Some((n, _)) => takes.iter().find(|(f, _)| f == n),
                None => takes.get(i),
            };
            // One that's too many or misspelled is said with the others.
            let Some((_, ty)) = ty else { continue };
            // Nothing to learn from this one: checked with its type known.
            // (`or_first(0, bytes)`: the 0 says Int, and the list that it's
            // for bytes.)
            let list = matches!((ty, &a.value.kind), (TypeExpr::List(..), k) if !matches!(k, ExprKind::List(_)));
            let maybe_bytes = list && found.contains(&Some(Type::Int));
            let known = !generics::unknown(ty, params, &found) && !maybe_bytes;
            if known || self.unsettled(&a.value) {
                continue;
            }
            if let (ExprKind::Closure { .. }, TypeExpr::Fn(ps, ..)) = (&a.value.kind, ty.inside()) {
                if !ps.iter().any(|p| generics::unknown(p, params, &found)) {
                    let known: Vec<Type> = found
                        .iter()
                        .map(|t| t.clone().unwrap_or(Type::Never))
                        .collect();
                    self.closure_takes = Some(self.in_template(module, params, &known, |c| {
                        ps.iter().map(|p| c.resolve(p)).collect()
                    })?);
                }
            }
            let mut t = self.expr(&a.value, true)?;
            // `keep(Unavailable("..."))`, for a `T`: an `Error`.
            if !matches!(ty, TypeExpr::Res(..)) && self.made_kept(&a.value) {
                t = self.types[a.value.id].clone();
            }
            self.learn(ty, &t, params, &mut found);
            self.prechecked.insert(a.value.id, t);
        }
        if let Some(want) = &want {
            if let Some(ret) = f.and_then(|f| f.ret.as_ref()) {
                let ret = match (ret, self.result_of(want)) {
                    (TypeExpr::Res(Some(x), _), None) => x,
                    _ => ret,
                };
                self.learn(ret, want, params, &mut found);
            } else if f.is_none() {
                let want = self.result_of(want).unwrap_or(want);
                let want = if let Type::Opt(x) = want { x } else { want };
                if let Some((of, given)) = self.copy_of.get(want) {
                    if *of == what.key() {
                        for (f, g) in found.iter_mut().zip(given) {
                            // (An item read from a `List[Byte]` says Int.)
                            if f.is_none() || *f == Some(Type::Int) && *g == Type::Byte {
                                *f = Some(g.clone());
                            }
                        }
                    }
                }
                // `MemoryStore()` where a `Store[Order]` goes.
                if let Of::Type(t) = what {
                    for i in &t.implements {
                        self.learn(i, want, params, &mut found);
                    }
                }
            }
        }
        // `each(prices, double)`: a generic function, for what's known by now.
        for (i, a) in args.iter().enumerate() {
            let Some((_, ty)) = takes.get(i) else {
                continue;
            };
            let TypeExpr::Fn(ps, ..) = ty.inside() else {
                continue;
            };
            let settled = a.name.is_some() || !self.unsettled(&a.value);
            if settled || !generics::unknown(ty, params, &found) {
                continue;
            }
            if ps.iter().any(|p| generics::unknown(p, params, &found)) {
                continue;
            }
            let known: Vec<Type> = found
                .iter()
                .map(|t| t.clone().unwrap_or(Type::Never))
                .collect();
            let given: Vec<Type> = self.in_template(module, params, &known, |c| {
                ps.iter().map(|p| c.resolve(p)).collect()
            })?;
            let gives = Box::new(Type::Never);
            self.copy_want.insert(a.value.id, Type::Func(given, gives));
            let t = self.expr(&a.value, true)?;
            self.learn(ty, &t, params, &mut found);
            self.prechecked.insert(a.value.id, t);
        }
        // `[T, S: Store[T]]`: what `S` implements tells what `T` is.
        for (i, p) in params.iter().enumerate() {
            if let (Some(needs @ TypeExpr::App(..)), Some(t)) = (&p.needs, found[i].clone()) {
                self.learn(needs, &t, params, &mut found);
            }
        }
        let mut given = Vec::new();
        for (p, t) in params.iter().zip(found) {
            let Some(t) = t else {
                let whole: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
                let of = what.name();
                let example = match f {
                    Some(_) => {
                        format!("say it where the value goes: `let found: ... = {shown}(...)`")
                    }
                    None => format!(
                        "say it where the value goes: `let x: {of}[{}] = ...`",
                        vec!["Int"; whole.len()].join(", ")
                    ),
                };
                return Err(Diag::new(
                    format!(
                        "nothing here tells what `{}` of `{of}[{}]` is",
                        p.name,
                        whole.join(", ")
                    ),
                    name_span,
                )
                .help(example));
            };
            given.push(t);
        }
        self.allowed(what, &given, name_span)?;
        if let Of::Func(f) = what {
            return self.fn_copy(e, key, f, &given, name_span);
        }
        let copy = match self.copied_type(&what.key(), given, name_span)? {
            Type::Struct(sid) => self.structs[sid].name.clone(),
            Type::Enum(eid) => self.enums[eid].name.clone(),
            t => unreachable!("a copy of a type is a type, not {t:?}"),
        };
        let name = generics::last(&copy).to_string();
        Ok(match what {
            Of::Case(_, case) => {
                self.asked
                    .calls
                    .insert(e.id, format!("{name}#{}", case.name));
                format!("{copy}#{}", case.name)
            }
            Of::OnType(_, f) => {
                // `Page.empty()` becomes `Page[Order].empty()`.
                if let ExprKind::Method { recv, .. } = &e.kind {
                    self.asked.calls.insert(recv.id, name);
                }
                let method = f.method.as_ref().expect("a function of a type");
                format!("{copy}${}", method.name)
            }
            _ => {
                // The defaults of the fields left out are the copy's too.
                if let Some(&sid) = self.struct_ids.get(&copy) {
                    for (i, a) in args.iter().enumerate() {
                        let fields = &self.structs[sid].fields;
                        let of = match &a.name {
                            Some((n, _)) => fields.iter().find(|(f, _)| f == n),
                            None => fields.get(i),
                        };
                        let Some((field, ty)) = of.filter(|_| generics::is_default(&a.value))
                        else {
                            continue;
                        };
                        let (field, ty) = (field.clone(), ty.clone());
                        let to = crate::defaults::hidden(&name, &field);
                        self.asked.calls.insert(a.value.id, to);
                        self.prechecked.insert(a.value.id, ty);
                    }
                }
                self.asked.calls.insert(e.id, name);
                copy
            }
        })
    }

    /// Whether the types `given` have what `what` asks of each: `T: Priced`.
    fn allowed(&mut self, what: Of, given: &[Type], span: Span) -> R<()> {
        for (p, t) in what.params().iter().zip(given) {
            let (Some(needs), module) = (&p.needs, what.module()) else {
                continue;
            };
            let own = |name: &str| {
                let key = qualify(module, name);
                self.struct_ids.contains_key(&key)
                    || self.enum_ids.contains_key(&key)
                    || self.templates.types.contains_key(&key)
            };
            let of = what.name();
            let shown = self.tn(t);
            if let Some((name, types)) = generics::ability(&p.needs, own) {
                // (The items of a `List[Byte]` are read as Ints.)
                if !types.contains(&shown.as_str()) && *t != Type::Byte {
                    return Err(Diag::new(
                        format!("`{of}` needs a {name}, but this is {shown}"),
                        span,
                    )
                    .help(format!("a {name} is one of {}", types.join(", "))));
                }
                continue;
            }
            let Type::Enum(eid) =
                self.in_template(module, what.params(), given, |c| c.resolve(needs))?
            else {
                continue; // said where it's declared
            };
            if *t != Type::Enum(eid) && !self.has_interface(t, eid) {
                let i = bare(&self.enums[eid].name).to_string();
                return Err(Diag::new(
                    format!("`{of}` needs a type that implements `{i}`, but {shown} doesn't"),
                    span,
                )
                .help(self.say_implements(t, &i)));
            }
        }
        Ok(())
    }

    /// How to say that `t` implements `interface`.
    fn say_implements(&self, t: &Type, interface: &str) -> String {
        let shown = self.tn(t);
        match t {
            Type::Struct(sid) if self.structs[*sid].module == self.module => format!(
                "say that it does, and give it the functions of `{interface}`: `type {} implements {interface} {{`",
                bare(&shown)
            ),
            _ => format!(
                "from here, give it the functions of `{interface}`: `extend {shown} implements {interface} {{ ... }}`"
            ),
        }
    }

    /// An argument that says nothing about a `T`, but takes it from the
    /// others: a field's default, `Leaf`, a generic call without values, or
    /// one whose values don't say it (`label("Hello")`, a `View[E]`).
    fn unsettled(&self, e: &Expr) -> bool {
        if self.templates.is_empty() {
            return generics::is_default(e);
        }
        let last = |b: &Block| match b.last().map(|s| &s.kind) {
            Some(StmtKind::Expr(e)) => self.unsettled(e),
            _ => false,
        };
        let of = |m: &str, name: &str| {
            let target = self
                .import_target(m)
                .filter(|_| self.lookup_quiet(m).is_none());
            target.is_some_and(|m| self.templates.has(&qualify(&m, name)))
        };
        let own = |name: &str| self.templates.has(&qualify(&self.module, name));
        generics::is_default(e)
            || match &e.kind {
                ExprKind::Var(n) => self.lookup_quiet(n).is_none() && own(n),
                ExprKind::List(items) => items.iter().all(|x| self.unsettled(x)),
                ExprKind::If {
                    then,
                    els: Some(els),
                    ..
                } => last(then) || last(els),
                ExprKind::Match { arms, .. } => arms.iter().any(|a| last(&a.body)),
                ExprKind::Call { name, args, .. } => {
                    own(name) && self.says_nothing(&qualify(&self.module, name), args)
                }
                ExprKind::Field { base, name, .. } => {
                    matches!(&base.kind, ExprKind::Var(m) if of(m, name))
                }
                ExprKind::Method {
                    recv, name, args, ..
                } => match &recv.kind {
                    ExprKind::Var(m) if of(m, name) => {
                        let m = self.import_target(m).expect("`of` found it");
                        self.says_nothing(&qualify(&m, name), args)
                    }
                    _ => self
                        .template_meant(recv)
                        .is_some_and(|key| self.says_nothing(&format!("{key}${name}"), args)),
                },
                _ => false,
            }
    }

    /// Do the values given to the generic `key` leave out what one of its
    /// types is? (Too many or too few values: said with the others.)
    fn says_nothing(&self, key: &str, args: &[Arg]) -> bool {
        if args.is_empty() {
            return true;
        }
        let Some(what) = self.templates.get(key) else {
            return false;
        };
        let (params, takes) = (what.params(), what.takes());
        // (`[T, S: Store[T]]`: what `S` is may tell it.)
        if params
            .iter()
            .any(|p| matches!(p.needs, Some(TypeExpr::App(..))))
        {
            return false;
        }
        let mut told: Vec<Option<Type>> = vec![None; params.len()];
        for (i, a) in args.iter().enumerate() {
            let ty = match &a.name {
                Some((n, _)) => takes.iter().find(|(f, _)| f == n),
                None => takes.get(i),
            };
            let Some((_, ty)) = ty else { return false };
            if !generics::unknown(ty, params, &told) || self.unsettled(&a.value) {
                continue;
            }
            for (p, t) in params.iter().zip(&mut told) {
                if generics::unknown(ty, std::slice::from_ref(p), &[None]) {
                    *t = Some(Type::Unit);
                }
            }
        }
        told.contains(&None)
    }

    /// `Page` in `Page.empty()`, or `pages.Page`: the generic type it names.
    fn template_meant(&self, e: &Expr) -> Option<String> {
        let key = match &e.kind {
            ExprKind::Var(n) if self.lookup_quiet(n).is_none() => qualify(&self.module, n),
            ExprKind::Field { base, name, .. } => match &base.kind {
                ExprKind::Var(m) if self.lookup_quiet(m).is_none() => {
                    qualify(&self.import_target(m)?, name)
                }
                _ => return None,
            },
            _ => return None,
        };
        self.templates.types.contains_key(&key).then_some(key)
    }

    /// What a value of type `t`, where the declaration says `ty`, tells about
    /// the parameters not `found` yet.
    fn learn(&self, ty: &TypeExpr, t: &Type, params: &[TypeParam], found: &mut [Option<Type>]) {
        match (ty, t) {
            (TypeExpr::Named(n, _), _) => {
                if let Some(i) = params.iter().position(|p| p.name == *n) {
                    // (A fallback of 0 beside a `List[Byte]`: it's for bytes.)
                    let byte = *t == Type::Byte && found[i] == Some(Type::Int);
                    if (found[i].is_none() || byte) && !contains_never(t) && *t != Type::Unit {
                        found[i] = Some(t.clone());
                    }
                }
            }
            (TypeExpr::List(x, _), Type::List(t)) | (TypeExpr::Chan(x, _), Type::Chan(t)) => {
                self.learn(x, t, params, found)
            }
            (TypeExpr::Opt(x, _), Type::Opt(t)) => self.learn(x, t, params, found),
            (TypeExpr::Opt(x, _), _) => self.learn(x, t, params, found),
            (TypeExpr::Map(k, v, _), Type::Map(kt, vt)) => {
                self.learn(k, kt, params, found);
                self.learn(v, vt, params, found);
            }
            (TypeExpr::Fn(ps, r, _), Type::Func(pts, rt)) => {
                for (p, t) in ps.iter().zip(pts) {
                    self.learn(p, t, params, found);
                }
                if let Some(r) = r {
                    self.learn(r, rt, params, found);
                }
            }
            (TypeExpr::Res(Some(x), _), _) => {
                let inner = self.result_of(t).unwrap_or(t);
                self.learn(x, inner, params, found);
                // `fn(Conn) -> T!`, given a `fn(Conn) -> !`: T is nothing,
                // and `T!` is `!`. (Not for a plain `T`, which is a value.)
                let named = |p: &TypeParam| matches!(&**x, TypeExpr::Named(n, _) if *n == p.name);
                if self.result_of(t) == Some(&Type::Unit) {
                    if let Some(i) = params.iter().position(named) {
                        found[i].get_or_insert(Type::Unit);
                    }
                }
            }
            (TypeExpr::Received(x, _), Type::Enum(eid)) => {
                if let Some(t) = self.received_inner.get(eid) {
                    self.learn(x, t, params, found);
                }
            }
            (TypeExpr::App(name, given, _), Type::Struct(_) | Type::Enum(_)) => {
                let same = |of: &str| generics::last(of) == generics::last(name);
                let mut types = self.copy_of.get(t).filter(|(of, _)| same(of));
                // `Memory implements Store[Order]`, where a `Store[T]` goes:
                // when it's the only `Store` it implements.
                if types.is_none() {
                    let its = self.implements.iter().filter(|(x, ..)| x == t);
                    let mut its = its
                        .filter_map(|(_, eid, _)| self.copy_of.get(&Type::Enum(*eid)))
                        .filter(|(of, _)| same(of));
                    types = its.next().filter(|_| its.next().is_none());
                }
                if let Some((_, types)) = types {
                    for (x, t) in given.iter().zip(types) {
                        self.learn(x, t, params, found);
                    }
                }
            }
            _ => {}
        }
    }

    // ----------------------------------------------- interfaces (interfaces.rs)

    /// `ty` says that it implements `interface`.
    fn implement(&mut self, ty: &Type, interface: &TypeExpr) -> R<()> {
        let span = interface.span();
        let eid = match self.resolve(interface)? {
            Type::Enum(eid) if self.interfaces.contains_key(&eid) => eid,
            t => {
                return Err(
                    Diag::new(format!("{} isn't an interface", self.tn(&t)), span).help(
                        "`implements` names what a type can do, declared with `interface Priced { fn price(self) -> Int }`",
                    ),
                )
            }
        };
        if matches!(ty, Type::Enum(e) if self.interfaces.contains_key(e)) {
            return Err(Diag::new(
                format!("{} is an interface itself", self.tn(ty)),
                span,
            )
            .help("a type implements interfaces: name both after the type, `implements Cache, Counter`"));
        }
        if self.has_interface(ty, eid) {
            let (of, shown) = (self.tn(ty), interface.written());
            return Err(Diag::new(
                format!("{of} says twice that it implements `{shown}`"),
                span,
            )
            .help("once is enough: remove one of them"));
        }
        self.implements.push((ty.clone(), eid, span));
        Ok(())
    }

    fn has_interface(&self, t: &Type, eid: usize) -> bool {
        self.implements.iter().any(|(x, e, _)| x == t && *e == eid)
    }

    /// The function `name` that type `t` has itself, seen from anywhere.
    fn own_fn(&self, t: &Type, name: &str) -> Option<String> {
        let own = self.method_name(t, name);
        own.filter(|k| self.sigs.contains_key(k)).or_else(|| {
            let added = self.extended.get(&(t.clone(), name.to_string()))?;
            added.first().cloned()
        })
    }

    /// Every type that implements an interface, with its functions: it must
    /// have those the interface needs, as the interface writes them.
    fn implementers(&self, prog: &Program) -> R<Vec<Case>> {
        let mut all = Vec::new();
        // The functions that come with their body, and from which interface.
        let mut brought: HashMap<(Type, String), usize> = HashMap::new();
        for (ty, eid, span) in &self.implements {
            // A `T: Cache` that nothing else is known about (generics.rs).
            let shown = self.tn(ty);
            if shown.ends_with(generics::UNSHOWN) {
                continue;
            }
            let interface = &self.enums[*eid];
            let of = bare(&interface.name).to_string();
            let mut has = Vec::new();
            for f in &prog.funcs {
                let m = f.method.as_ref().filter(|m| !m.extends && m.owner == of);
                // (The body of an interface's function, for a type with its own: nobody's.)
                let Some(m) = m.filter(|m| {
                    f.module == interface.module && !m.name.ends_with(crate::interfaces::BASE)
                }) else {
                    continue;
                };
                let mut written = crate::interfaces::signature(f);
                // (A copy for one type has it by its number: `Struct(0)`.)
                if written.contains("Struct(") || written.contains("Enum(") {
                    for (i, s) in self.structs.iter().enumerate() {
                        written = written.replace(&format!("Struct({i})"), &s.name);
                    }
                    for (i, e) in self.enums.iter().enumerate() {
                        written = written.replace(&format!("Enum({i})"), &e.name);
                    }
                }
                let asked = &self.sigs[&qualify(&f.module, &f.name)];
                let must = self.interfaces[eid].contains(&m.name);
                // The `text` of an enum that has one is there already.
                let text = || {
                    let key = self.enum_key(ty, &m.name).filter(|_| must)?;
                    let its = &self.sigs[&key];
                    (its.params == [ty.clone()] && asked.params.len() == 1 && asked.ret == its.ret)
                        .then_some(key)
                };
                let Some(key) = self.own_fn(ty, &m.name).or_else(text) else {
                    if must {
                        return Err(Diag::new(
                            format!("{shown} implements `{of}`, but has no `{}`", m.name),
                            *span,
                        )
                        .help(format!("add it: `{written} {{ ... }}`")));
                    }
                    let first = brought.insert((ty.clone(), m.name.clone()), *eid);
                    if let Some(first) = first.filter(|first| first != eid) {
                        return Err(Diag::new(
                            format!(
                                "{shown} gets `{}` from both `{}` and `{}`",
                                m.name,
                                bare(&self.enums[first].name),
                                of
                            ),
                            *span,
                        )
                        .help(format!(
                            "say which one it is, with a function of its own: `{written} {{ ... }}`"
                        )));
                    }
                    continue;
                };
                let own = &self.sigs[&key];
                let mine = own.method.as_ref().expect("a method");
                let at = prog
                    .funcs
                    .iter()
                    .find(|f| qualify(&f.module, &f.name) == key);
                let at = at.map_or(*span, |f| f.name_span);
                if mine.private {
                    return Err(Diag::new(
                        format!("`{}` is private, but `{of}` offers it to everyone", m.name),
                        at,
                    )
                    .help("take `private` out"));
                }
                // One that can't fail, or that changes nothing, does too.
                let same = own.ret == asked.ret
                    || self.result_of(&asked.ret) == Some(&own.ret)
                    || m.var && !mine.var && own.ret == Type::Unit;
                let answers = match (mine.answers, m.answers) {
                    (true, true) => same,
                    (false, true) => self.result_of(&asked.ret) == Some(&Type::Unit),
                    (true, false) => false,
                    (false, false) => true,
                };
                let changed = mine.var && m.var && answers && own.params.first() == Some(ty);
                let takes =
                    own.params.len() == asked.params.len() && own.params[1..] == asked.params[1..];
                let kind = if mine.var { changed } else { same };
                if mine.on_type || !takes || !kind {
                    let text = prog.funcs.iter().find(|f| f.name_span == at);
                    let text = text.map_or(String::new(), crate::interfaces::signature);
                    return Err(Diag::new(
                        format!("`{}` of {shown} isn't the one that `{of}` needs", m.name),
                        at,
                    )
                    .help(format!("`{of}` says `{written}`, but this is `{text}`")));
                }
                has.push(Has {
                    name: m.name.clone(),
                    quiet: own.ret == Type::Unit,
                    var: mine.var,
                    answers: mine.answers,
                    key,
                });
            }
            all.push(Case {
                interface: interface.name.clone(),
                name: shown.replace('.', &generics::DOT.to_string()),
                ty: self.as_written(ty, *span),
                has,
            });
        }
        Ok(all)
    }

    /// `e` goes where a `want` is: notes the values in it that go where an
    /// interface is wanted. Its branches are each one of them, and so are the
    /// items of a list written there.
    fn into_interface(&mut self, e: &Expr, want: &Type, returned: bool) {
        if self.interfaces.is_empty() {
            return;
        }
        let mut last = |b: &Block| {
            if let Some(StmtKind::Expr(e)) = b.last().map(|s| &s.kind) {
                self.into_interface(e, want, returned);
            }
        };
        match &e.kind {
            ExprKind::If {
                then,
                els: Some(els),
                ..
            } => {
                last(then);
                last(els);
            }
            ExprKind::Match { arms, .. } => arms.iter().for_each(|a| last(&a.body)),
            ExprKind::Catch { value, body, .. } => {
                last(body);
                self.into_interface(value, want, false);
            }
            ExprKind::Coalesce(l, r) => {
                self.into_interface(l, want, false);
                self.into_interface(r, want, false);
            }
            _ => {}
        }
        // What may be missing or may fail takes the same values.
        let goal = match self.result_of(want).unwrap_or(want).clone() {
            Type::Opt(x) => *x,
            other => other,
        };
        match (&e.kind, goal) {
            (ExprKind::List(items), Type::List(item)) => {
                items
                    .iter()
                    .for_each(|x| self.into_interface(x, &item, false));
            }
            (ExprKind::Map(items), Type::Map(_, v)) => {
                items
                    .iter()
                    .for_each(|(_, x)| self.into_interface(x, &v, false));
            }
            (_, want) => {
                if let Type::Enum(eid) = want {
                    if self.interfaces.contains_key(&eid) {
                        self.into.insert(e.id, (eid, returned));
                    }
                }
            }
        }
    }

    /// The type of `e`, a `t`, once it's in the interface it goes to.
    fn in_interface(&mut self, e: &Expr, t: Type) -> Type {
        let Some(&(eid, _)) = self.into.get(&e.id) else {
            return t;
        };
        let (held, inside) = match (&t, self.result_of(&t)) {
            (_, Some(x)) => (x.clone(), Inside::Result),
            (Type::Opt(x), _) => ((**x).clone(), Inside::Optional),
            _ => (t.clone(), Inside::Nothing),
        };
        if !self.has_interface(&held, eid) {
            return t;
        }
        self.put_in(e, &held, eid, inside);
        let i = Type::Enum(eid);
        match inside {
            Inside::Nothing => i,
            Inside::Optional => Type::Opt(Box::new(i)),
            Inside::Result => self.result_type(i),
        }
    }

    fn put_in(&mut self, e: &Expr, t: &Type, eid: usize, inside: Inside) {
        let name = self.tn(t).replace('.', &generics::DOT.to_string());
        let case = format!("{}#{name}", self.enums[eid].name);
        self.asked.puts.insert(e.id, Put { case, inside });
    }

    /// The qualified name of the type `name`, as this module writes it.
    fn type_key(&self, name: &str, span: Span) -> R<String> {
        let Some((m, t)) = name.split_once('.') else {
            return Ok(qualify(&self.module, name));
        };
        match self.import_target(m) {
            Some(target) => Ok(qualify(&target, t)),
            None => Err(Diag::new(format!("module `{m}` is not imported"), span)
                .help(format!("add `import {m}` at the top of the file"))),
        }
    }

    /// What a list, or a generic type, holds. For generic code used with a
    /// `List[Byte]`, `T` is `Byte` here and `Int` anywhere else: an item
    /// that was read is an Int.
    fn resolve_item(&mut self, t: &TypeExpr) -> R<Type> {
        match t {
            TypeExpr::Known(t, _) => Ok(t.clone()),
            TypeExpr::Named(n, _) => match self.bound.iter().find(|(b, _)| b == n) {
                Some((_, t)) => Ok(t.clone()),
                None => self.resolve(t),
            },
            _ => self.resolve(t),
        }
    }

    fn resolve(&mut self, t: &TypeExpr) -> R<Type> {
        match t {
            TypeExpr::List(inner, _) => {
                if matches!(&**inner, TypeExpr::Named(n, _) if n == "Byte")
                    && !self.own_type("Byte")
                {
                    return Ok(Type::List(Box::new(Type::Byte)));
                }
                Ok(Type::List(Box::new(self.resolve_item(inner)?)))
            }
            TypeExpr::Map(k, v, _) => {
                let kt = self.resolve(k)?;
                if !matches!(kt, Type::Int | Type::Str) {
                    return Err(Diag::new(
                        format!("a Map key can't be {}", self.tn(&kt)),
                        k.span(),
                    )
                    .help(match self.has_text(&kt) {
                        true => "Map keys are Int or String: use the enum's text, `Map[String, Int]`, and `m[status.text()]`",
                        false => "Map keys are Int or String, e.g. `Map[String, Int]`",
                    }));
                }
                let vt = self.resolve(v)?;
                if matches!(vt, Type::Opt(_)) {
                    return Err(
                        Diag::new("a Map can't hold optional values", v.span()).help(
                            "leave the key out instead: reading a missing key already gives none",
                        ),
                    );
                }
                Ok(Type::Map(Box::new(kt), Box::new(vt)))
            }
            TypeExpr::Chan(inner, _) => {
                let t = self.resolve(inner)?;
                if let Type::Opt(x) = &t {
                    let x = self.tn(x);
                    return Err(Diag::new(
                        "a Channel can't carry optional values",
                        inner.span(),
                    )
                    .help(format!(
                        "`none` from a channel means it's closed: send a type with a `{x}?` field, an enum with a case for \"nothing\", or use `Channel[{x}!]` and send a failure like `NotFound(...)`"
                    )));
                }
                Ok(Type::Chan(Box::new(t)))
            }
            TypeExpr::Received(inner, _) => {
                let t = self.resolve(inner)?;
                Ok(self.received_type(t))
            }
            TypeExpr::Opt(inner, _) => Ok(Type::Opt(Box::new(self.resolve(inner)?))),
            TypeExpr::Res(inner, _) => {
                let t = match inner {
                    Some(i) => self.resolve(i)?,
                    None => Type::Unit,
                };
                Ok(self.result_type(t))
            }
            TypeExpr::Known(Type::Byte, _) => Ok(Type::Int),
            TypeExpr::Known(t, _) => Ok(t.clone()),
            TypeExpr::App(name, given, span) => {
                let key = match name.strip_prefix(ABSOLUTE) {
                    Some(key) => key.to_string(),
                    None => {
                        let key = self.type_key(name, *span)?;
                        self.may_name(&key, name, *span)?;
                        key
                    }
                };
                if self.templates.types.contains_key(&key) {
                    let given = given
                        .iter()
                        .map(|t| self.resolve_item(t))
                        .collect::<R<_>>()?;
                    return self.copied_type(&key, given, *span);
                }
                // One that isn't there at all: say that.
                self.resolve(&TypeExpr::Named(name.clone(), *span))?;
                Err(Diag::new(
                format!("`{name}` does not take a type argument"),
                *span,
            )
            .help("only `List[T]`, `Map[K, V]`, `Channel[T]` and `Received[T]` take them, and types declared with one, like `type Page[T] { ... }`"))
            }
            TypeExpr::Fn(params, ret, _) => {
                let ps = params
                    .iter()
                    .map(|p| self.resolve(p))
                    .collect::<R<Vec<_>>>()?;
                let r = match ret {
                    Some(r) => self.resolve(r)?,
                    None => Type::Unit,
                };
                Ok(Type::Func(ps, Box::new(r)))
            }
            TypeExpr::Named(name, span) => match name.as_str() {
                n if self.bound.iter().any(|(b, _)| b == n) => {
                    let (_, t) = self
                        .bound
                        .iter()
                        .find(|(b, _)| b == n)
                        .expect("it is there");
                    Ok(if *t == Type::Byte {
                        Type::Int
                    } else {
                        t.clone()
                    })
                }
                "Json" => Err(Diag::new(
                    "`Json` can only be the type of a function parameter",
                    *span,
                )
                .help(
                    "a `Json` parameter accepts any value and receives it as JSON text (a String)",
                )),
                // The type of a constant, worked out in consts.rs.
                n if n.starts_with(ABSOLUTE) => {
                    let key = &n[ABSOLUTE.len_utf8()..];
                    Ok(match self.enum_ids.get(key) {
                        Some(&id) => Type::Enum(id),
                        None => Type::Struct(self.struct_ids[key]),
                    })
                }
                "Int" => Ok(Type::Int),
                "Float" => Ok(Type::Float),
                "Decimal" => Ok(Type::Decimal),
                "Bool" => Ok(Type::Bool),
                "String" => Ok(Type::Str),
                "Bytes" => Ok(Type::Bytes),
                "Process" => Ok(Type::Proc),
                "List" => {
                    Err(Diag::new("`List` needs an item type", *span).help("e.g. `List[Int]`"))
                }
                "Channel" => Err(Diag::new("`Channel` needs a message type", *span)
                    .help("e.g. `Channel[String]`")),
                other => {
                    let key = self.type_key(other, *span)?;
                    self.may_name(&key, other, *span)?;
                    if let Some(t) = self.templates.types.get(&key) {
                        let given: Vec<&str> = t.generics.iter().map(|p| p.name.as_str()).collect();
                        return Err(Diag::new(
                            format!("`{other}` needs to know which type it's for"),
                            *span,
                        )
                        .help(format!(
                            "it's declared as `{}[{}]`: write, say, `{other}[{}]`",
                            t.name,
                            given.join(", "),
                            vec!["Int"; given.len()].join(", ")
                        )));
                    }
                    if let Some(&id) = self.struct_ids.get(&key) {
                        return Ok(Type::Struct(id));
                    }
                    if let Some(&id) = self.enum_ids.get(&key) {
                        return Ok(Type::Enum(id));
                    }
                    if other == "Byte" {
                        return Err(Diag::new("only a list has bytes for items", *span).help(
                            "one byte by itself is an `Int`, 0 to 255; `List[Byte]` keeps many of them, one byte each",
                        ));
                    }
                    if other == "Error" {
                        return Ok(Type::Struct(self.error_sid));
                    }
                    if other == "Failure" {
                        return Ok(Type::Enum(self.failure_eid));
                    }
                    if let Some(&sid) = self.case_ids.get(&key) {
                        let (eid, _) = self.structs[sid].case_of.unwrap();
                        return Err(Diag::new(
                            format!(
                                "`{other}` is a case of `{}`, not a type",
                                self.enums[eid].name
                            ),
                            *span,
                        )
                        .help(format!("use the enum's name, `{}`", self.enums[eid].name)));
                    }
                    let d = Diag::new(format!("unknown type `{other}`"), *span);
                    Err(match other {
                        "process.Process" => d.help("it's written without the module: `Process`"),
                        "int" | "integer" | "i64" | "number" => d.help("did you mean `Int`?"),
                        "bool" | "boolean" => d.help("did you mean `Bool`?"),
                        "string" | "str" => d.help("did you mean `String`?"),
                        "array" | "Array" | "list" => d.help("did you mean `List[...]`?"),
                        _ => match other.rsplit_once('.') {
                            Some((m, name)) => d.help(self.what_it_offers(m, name, true)),
                            None => d.help("built-in types are Int, Bool, String and List[T]; declare your own with `type`"),
                        },
                    })
                }
            },
        }
    }

    /// Does struct `cur` (transitively, through non-optional struct fields) contain `target`?
    fn contains_itself(&self, target: usize, cur: usize, seen: &mut Vec<bool>) -> bool {
        if seen[cur] {
            return false;
        }
        seen[cur] = true;
        self.structs[cur].fields.iter().any(|(_, t)| match t {
            Type::Struct(j) => *j == target || self.contains_itself(target, *j, seen),
            _ => false,
        })
    }

    /// Forgets where an error left the reading of a function.
    fn leave_function(&mut self) {
        self.scopes.clear();
        self.frames.borrow_mut().clear();
        self.bound.clear();
        self.loops = 0;
        self.allow_result = false;
        self.ends_missing = false;
        self.closure_infer = false;
        self.closure_takes = None;
        self.tail_want = None;
        self.fill_want = None;
        self.closure_want = None;
        self.item_want = None;
        self.literal_want = None;
        self.num_want = None;
        self.stmt_expr = None;
    }

    fn check_func(&mut self, f: &Func) -> R<()> {
        self.module = f.module.clone();
        let sig = &self.sigs[&qualify(&f.module, &f.name)];
        self.ret = sig.ret.clone();
        self.fn_name = f.shown();
        // A constant's value and a field's default are somebody's own code,
        // though a hidden function holds them.
        let written = crate::consts::is_hidden(&f.name) || crate::defaults::is_hidden(&f.name);
        self.made = f.method.is_none() && f.name.contains('$') && !written;
        self.method_owner = self.owner_of(&qualify(&f.module, &f.name));
        let params: Vec<String> = f
            .params
            .iter()
            .zip(sig.params.iter())
            .map(|(p, t)| format!("{}: {}", p.name, self.tn(t)))
            .collect();
        self.fn_head = format!("fn {}({})", f.shown(), params.join(", "));
        self.fn_tails.clear();
        tails(&f.body, &mut self.fn_tails);
        let mut scope = HashMap::new();
        for (p, ty) in f.params.iter().zip(sig.params.clone()) {
            if scope.contains_key(&p.name) {
                return Err(
                    Diag::new(format!("parameter `{}` is declared twice", p.name), p.span)
                        .help("give each parameter its own name"),
                );
            }
            // A `Json` parameter holds the JSON text of whatever was passed.
            let is_json = ty == Type::Json;
            let ty = if is_json { Type::Str } else { ty };
            self.not_a_constant(&p.name, p.span)?;
            // `self` changes only in a `var fn`.
            let mutable = p.name == "self" && f.method.as_ref().is_some_and(|m| m.var);
            let mut local = Local::new(ty, mutable, None);
            local.is_json = is_json;
            scope.insert(p.name.clone(), local);
        }
        self.scopes.push(scope);
        self.keep_in_last(&f.body, &self.ret.clone());
        let need_value = self.ret != Type::Unit;
        if need_value {
            self.tail_want = Some(self.ret.clone());
            self.num_want = self.number_in(&self.ret);
        }
        let body_ty = self.block(&f.body, need_value)?;
        self.end_scope();

        self.finish_body(
            &f.body,
            &match (
                f.name.strip_suffix("$0let"),
                f.name.strip_suffix("$0default"),
            ) {
                (Some(c), _) => format!("the constant `{c}`"),
                // `Order$city$0default`: the default of field `city` of `Order`.
                (_, Some(d)) => match d.split_once('$') {
                    Some((ty, field)) => format!("the default of `{ty}.{field}`"),
                    None => format!("`{d}`"),
                },
                _ => format!("`{}`", f.shown()),
            },
            f.name_span,
            body_ty,
            need_value,
        )
    }

    /// Checks that a function's (or closure's) body ends with what it
    /// promises to return. `name` is how messages refer to it.
    fn finish_body(
        &mut self,
        body: &Block,
        name: &str,
        name_span: Span,
        mut body_ty: Type,
        need_value: bool,
    ) -> R<()> {
        // `fn lost(host: String) -> Error { Unavailable("...") }`
        if let Some(e) = tail_of(body).filter(|_| need_value && body_ty != Type::Never) {
            let ret = self.ret.clone();
            body_ty = self.settled(e, body_ty, &ret);
        }
        if self.result_of(&self.ret) == Some(&Type::Unit) {
            // `-> !`: the body may end with nothing (success), or with a
            // result of this type, which is returned.
            let ok = matches!(body_ty, Type::Unit | Type::Never)
                || body_ty == self.ret
                || body_ty == Type::Enum(self.err_any);
            // A call that gives a value, last: like the lines above it, its
            // failure passes up and its value is dropped, so
            // `db.run("commit")` can end a `-> !` function.
            let dropped = !ok
                && match body.last().map(|s| &s.kind) {
                    Some(StmtKind::Expr(e))
                        if matches!(
                            e.kind,
                            ExprKind::Call { .. }
                                | ExprKind::Method { .. }
                                | ExprKind::Try(_)
                                | ExprKind::Catch { .. }
                        ) =>
                    {
                        if self.result_of(&body_ty).is_some() {
                            self.auto_try.push(e.id);
                        }
                        self.drop_tails.push(e.id);
                        self.answer_ignored(e, &body_ty);
                        true
                    }
                    _ => false,
                };
            if !ok && !dropped {
                let span = body.last().map(|s| s.span).unwrap_or(name_span);
                return Err(Diag::new(
                    format!(
                        "{} returns `!` (nothing, or an error), but its body ends with {}",
                        name,
                        self.tn(&body_ty)
                    ),
                    span,
                )
                .help(if self.result_of(&body_ty).is_some() {
                    "add `?` to pass this result's error on, then the function ends with nothing"
                } else {
                    "a `-> !` function gives no value: remove the last expression, or declare `-> T!` to return it"
                }));
            }
        } else if need_value && self.fit_result(&body_ty, &self.ret.clone(), tail_id(body)) {
            // A value, or an error, for a `T!` result.
        } else if need_value
            && self.result_of(&body_ty).is_some_and(contains_never)
            && tail_of(body).is_some_and(|e| self.result_becomes(e, &self.ret.clone()))
        {
            // A failure or `none`, for a `T?!`.
        } else if need_value {
            let ret = self.ret.clone();
            match compat(&body_ty, &ret) {
                Some(w) => {
                    if w {
                        if let Some(id) = tail_id(body) {
                            self.wrap[id] = true;
                        }
                    }
                }
                None => {
                    let span = body.last().map(|s| s.span).unwrap_or(name_span);
                    // A constant or a field's default is one value, not a body.
                    if name.starts_with("the constant ") || name.starts_with("the default of ") {
                        return Err(Diag::new(
                            format!(
                                "{name} must be {}, but it's {}",
                                self.tn(&ret),
                                self.tn(&body_ty)
                            ),
                            span,
                        )
                        .help(format!("give it a value of type {}", self.tn(&ret))));
                    }
                    let msg = if body_ty == Type::Unit {
                        format!(
                            "{} must return {}, but its body can finish without a value",
                            name,
                            self.tn(&ret)
                        )
                    } else {
                        format!(
                            "{} must return {}, but its body ends with a value of type {}",
                            name,
                            self.tn(&ret),
                            self.tn(&body_ty)
                        )
                    };
                    let help = if body_ty == Type::Enum(self.err_any) {
                        format!(
                            "a function that can fail says so in its type: `-> {}!`",
                            self.tn(&ret)
                        )
                    } else {
                        "the last expression of a function is its result; every `if` used as a result needs an `else`".to_string()
                    };
                    return Err(Diag::new(msg, span).help(help));
                }
            }
        }
        Ok(())
    }

    /// Finds a variable, and counts it as used.
    fn lookup(&self, name: &str) -> Option<&Local> {
        let l = self.lookup_quiet(name);
        if let Some(l) = l {
            l.used.set(true);
            self.note_capture(name, if l.is_json { &Type::Json } else { &l.ty });
        }
        l
    }

    /// A variable from outside the closures being checked: each of them
    /// copies it when it's created.
    fn note_capture(&self, name: &str, ty: &Type) {
        let mut frames = self.frames.borrow_mut();
        if frames.is_empty() {
            return;
        }
        let Some(at) = self.scopes.iter().rposition(|s| s.contains_key(name)) else {
            return;
        };
        for f in frames.iter_mut() {
            if at < f.floor && !f.captures.iter().any(|(n, _)| n == name) {
                f.captures.push((name.to_string(), ty.clone()));
            }
        }
    }

    /// Whether `name` is a variable from outside the closure being checked.
    fn captured(&self, name: &str) -> bool {
        let Some(floor) = self.frames.borrow().last().map(|f| f.floor) else {
            return false;
        };
        self.scopes
            .iter()
            .rposition(|s| s.contains_key(name))
            .is_some_and(|at| at < floor)
    }

    fn captured_change(&self, name: &str, span: Span) -> Diag {
        Diag::new(
            format!("a closure can't change `{name}`: it works on its own copy, made when the closure was created"),
            span,
        )
        .help(format!(
            "have the closure return the new value, and store it outside: `{name} = update({name})`"
        ))
    }

    /// `fn(x: Int) => x * 2`: checks the body with its own parameters, and
    /// notes which variables from outside it copies.
    fn closure(
        &mut self,
        e: &Expr,
        params: &[ClosureParam],
        ret: Option<&TypeExpr>,
        body: &Block,
    ) -> R<Type> {
        let want = self.closure_want.take();
        let takes = self.closure_takes.take();
        let (wp, wr) = match &want {
            Some(Type::Func(p, r)) => (Some(p.clone()), Some((**r).clone())),
            _ => (takes, None),
        };
        if let (Some(wp), Some(w)) = (&wp, &want) {
            if wp.len() != params.len() {
                return Err(Diag::new(
                    format!(
                        "this closure takes {} value(s), but {} is expected here",
                        params.len(),
                        self.tn(w)
                    ),
                    e.span,
                )
                .help("give it exactly the parameters that type lists, in order"));
            }
        }
        let mut ptys = Vec::new();
        let mut scope = HashMap::new();
        for (i, p) in params.iter().enumerate() {
            let expected = wp.as_ref().and_then(|w| w.get(i)).cloned();
            let t = match (&p.ty, &expected) {
                (Some(t), _) => {
                    let t = self.resolve(t)?;
                    if let Some(x) = &expected {
                        if *x != t {
                            return Err(Diag::new(
                                format!(
                                    "parameter `{}` is {}, but {} is expected here",
                                    p.name,
                                    self.tn(&t),
                                    self.tn(x)
                                ),
                                p.span,
                            )
                            .help(format!(
                                "write `{}: {}`, or leave the type out",
                                p.name,
                                self.tn(x)
                            )));
                        }
                    }
                    t
                }
                (None, Some(x)) => x.clone(),
                (None, None) => {
                    return Err(
                        Diag::new(format!("parameter `{}` needs a type", p.name), p.span).help(
                            format!(
                                "nothing here says what it is, so write it: `fn({}: Int) => ...`",
                                p.name
                            ),
                        ),
                    )
                }
            };
            if scope.contains_key(&p.name) {
                return Err(
                    Diag::new(format!("parameter `{}` is declared twice", p.name), p.span)
                        .help("give each parameter its own name"),
                );
            }
            self.not_a_constant(&p.name, p.span)?;
            scope.insert(p.name.clone(), Local::new(t.clone(), false, None));
            ptys.push(t);
        }
        let declared = match ret {
            Some(r) => Some(self.resolve(r)?),
            None => wr,
        };
        let need_value = match &declared {
            Some(t) => *t != Type::Unit,
            None => matches!(body.last().map(|s| &s.kind), Some(StmtKind::Expr(_))),
        };
        let saved_ret = std::mem::replace(&mut self.ret, declared.clone().unwrap_or(Type::Unit));
        let saved_tail = std::mem::replace(
            &mut self.tail_want,
            declared.clone().filter(|t| *t != Type::Unit),
        );
        let saved_loops = std::mem::take(&mut self.loops);
        let saved_tails = std::mem::take(&mut self.fn_tails);
        let saved_name = std::mem::replace(&mut self.fn_name, "the closure".into());
        let saved_infer = std::mem::replace(&mut self.closure_infer, declared.is_none());
        tails(body, &mut self.fn_tails);
        if let Some(want) = &declared {
            self.keep_in_last(body, want);
        }
        self.frames.borrow_mut().push(Frame {
            floor: self.scopes.len(),
            captures: Vec::new(),
        });
        self.scopes.push(scope);
        self.num_want = declared.as_ref().and_then(|t| self.number_in(t));
        let body_ty = self.block(body, need_value)?;
        self.end_scope();
        let ret = match &declared {
            Some(d) => {
                let d = d.clone();
                self.finish_body(body, "the closure", e.span, body_ty, need_value)?;
                d
            }
            None if body_ty == Type::Never => Type::Unit,
            None => body_ty,
        };
        let captures = self.frames.borrow_mut().pop().expect("a frame").captures;
        self.ret = saved_ret;
        self.tail_want = saved_tail;
        self.loops = saved_loops;
        self.fn_tails = saved_tails;
        self.fn_name = saved_name;
        self.closure_infer = saved_infer;
        self.closures.insert(
            e.id,
            ClosureInfo {
                module: self.module.clone(),
                params: ptys.clone(),
                ret: ret.clone(),
                captures,
            },
        );
        Ok(Type::Func(ptys, Box::new(ret)))
    }

    /// The Int that `e` always gives, when it's a number, a `let` that holds
    /// one, or plain arithmetic on them that fits.
    fn known(&self, e: &Expr) -> Option<i64> {
        match &e.kind {
            ExprKind::Int(v) if self.types[e.id] == Type::Int => Some(*v),
            ExprKind::Var(name) => self.lookup_quiet(name)?.known,
            ExprKind::Binary(op, l, r) => {
                let (l, r) = (self.known(l)?, self.known(r)?);
                match op {
                    BinOp::Add => l.checked_add(r),
                    BinOp::Sub => l.checked_sub(r),
                    BinOp::Mul => l.checked_mul(r),
                    BinOp::Div => l.checked_div(r),
                    BinOp::Rem => l.checked_rem(r),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A value that `binx check --fix` may remove, once checked: working it
    /// out calls nothing and can't stop the program (`10 / n` can, and so
    /// can `a + b`, past what an Int holds).
    fn simple(&self, e: &Expr) -> bool {
        let float = matches!(self.types[e.id], Type::Float);
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::None => true,
            // One that holds a failure passes it up here: it has another type then.
            ExprKind::Var(name) => self
                .lookup_quiet(name)
                .is_none_or(|l| l.ty == self.types[e.id]),
            ExprKind::Unary(op, x) => (*op != UnOp::Neg || float) && self.simple(x),
            ExprKind::Binary(op, l, r) => {
                let safe = match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if self.types[e.id] == Type::Int {
                            return self.known(e).is_some();
                        }
                        float || matches!(self.types[e.id], Type::Str | Type::Bytes)
                    }
                    // A count outside 0 to 63 stops the program.
                    BinOp::Shl | BinOp::Shr => matches!(r.kind, ExprKind::Int(_)),
                    _ => true,
                };
                safe && self.simple(l) && self.simple(r)
            }
            // A number that doesn't fit in a `Byte` stops the program.
            ExprKind::List(items) => items.iter().all(|x| !self.to_byte[x.id] && self.simple(x)),
            ExprKind::Interp(parts) => parts.iter().all(|p| match p {
                InterpPart::Expr(x) => self.simple(x),
                _ => true,
            }),
            _ => false,
        }
    }

    /// Finds a variable without counting it as used (assigning to it).
    fn lookup_quiet(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// Ends a scope, reporting the variables it declared but never used.
    fn end_scope(&mut self) {
        let scope = self.scopes.pop().expect("a scope");
        let mut unused: Vec<(&String, &Local, Span)> = scope
            .iter()
            .filter_map(|(n, l)| l.decl.filter(|_| !l.used.get()).map(|s| (n, l, s)))
            .collect();
        unused.sort_by_key(|(_, _, s)| s.start);
        for (name, l, span) in unused {
            let assigns = l.assigns.borrow();
            let (stmt, simple_value) = l.stmt.expect("declared by a statement");
            let (msg, fix) = if assigns.is_empty() {
                let fix = if simple_value {
                    Fix::Delete(vec![stmt])
                } else {
                    // A name that nothing here can mean already.
                    let mut to = format!("_{name}");
                    while scope.contains_key(&to) || self.lookup_quiet(&to).is_some() {
                        to.insert(0, '_');
                    }
                    Fix::Rename { span, to }
                };
                (format!("`{name}` is declared but never used"), fix)
            } else {
                let fix = if simple_value && assigns.iter().all(|(_, s)| *s) {
                    Fix::Delete(
                        std::iter::once(stmt)
                            .chain(assigns.iter().map(|(s, _)| *s))
                            .collect(),
                    )
                } else {
                    Fix::Manual
                };
                (
                    format!("`{name}` is assigned but its value is never used"),
                    fix,
                )
            };
            let help = match fix {
                Fix::Manual => format!(
                    "its value calls a function or could stop the program, so this needs your decision: remove it, or rename it `_{name}` everywhere to keep it on purpose"
                ),
                _ => format!("remove it, or name it `_{name}` to keep it on purpose (`binx check --fix` can do this)"),
            };
            self.unused.push(Unused {
                module: self.module.clone(),
                diag: Diag::new(msg, span).help(help),
                fix,
            });
        }
    }

    /// Checks a block. Its type is `Never` if it always diverges, else the type of
    /// its last statement when that is an expression, else `Unit`.
    fn block(&mut self, block: &Block, need_value: bool) -> R<Type> {
        self.scopes.push(HashMap::new());
        let want = self.tail_want.take();
        let num = self.num_want.take();
        let mut result = Type::Unit;
        let mut diverged = false;
        let mut reported = false;
        for (i, stmt) in block.iter().enumerate() {
            let last = i + 1 == block.len();
            if let (true, Some(w), StmtKind::Expr(e)) = (last, &want, &stmt.kind) {
                // A closure returned by a function returning a function.
                if matches!(e.kind, ExprKind::Closure { .. }) {
                    self.closure_want = self.function_in(w);
                }
                if matches!(e.kind, ExprKind::List(_)) {
                    self.item_want = self.function_in_items(w);
                }
                self.literal_want = self.literal_in(e, w);
                if fill_call(e) || self.decodes_json(e) {
                    self.fill_want = Some(self.result_of(w).unwrap_or(w).clone());
                }
                self.want_rows(e, w);
                self.want_copy(e, w);
                self.into_interface(e, w, true);
                if let (Some(args), Type::Opt(x)) = (self.json_decode_call(e), w) {
                    if !matches!(**x, Type::Opt(_) | Type::Never) {
                        self.json_decode(e, args, w, x)?;
                        result = w.clone();
                        continue;
                    }
                }
            }
            // A statement the compiler wrote (zero-width) isn't code of
            // yours that never runs: the end of a `var fn` whose every way
            // out is a `return`.
            if diverged && !reported && stmt.span.start != stmt.span.end {
                // Code after a `return`, `break`, `continue` or `panic` (or an
                // `if` that returns in every branch) can never run: an error,
                // like an unused variable, so it can't hide a mistake.
                reported = true;
                let ends = match &block[i - 1].kind {
                    StmtKind::Return(_) => "the `return` above it",
                    StmtKind::Break => "the `break` above it",
                    StmtKind::Continue => "the `continue` above it",
                    StmtKind::While { .. } => "the `while true` loop above it, which has no `break` (only `return` leaves it)",
                    StmtKind::Expr(e) if matches!(&e.kind, ExprKind::Call { name, .. } if name == "panic") => {
                        "the `panic` above it"
                    }
                    _ => "the statement above it, which never finishes (every branch returns, breaks or panics)",
                };
                // `xs[n + 1] = 3` and `for i, x in xs` have a step of their own before them,
                // whose place is inside theirs.
                let dead: Vec<Span> = block[i..].iter().map(|s| s.span).collect();
                let holds = |a: &Span, b: &Span| {
                    a.start <= b.start && b.end <= a.end && (a.start, a.end) != (b.start, b.end)
                };
                let whole: Vec<Span> = dead
                    .iter()
                    .filter(|s| !dead.iter().any(|o| holds(o, s)))
                    .copied()
                    .collect();
                self.unused.push(Unused {
                    module: self.module.clone(),
                    diag: Diag::new("this code never runs", whole[0]).help(format!(
                        "it comes after {ends}: remove it, or move it before (`binx check --fix` removes it)"
                    )),
                    fix: Fix::Delete(whole),
                });
            }
            if last && need_value && matches!(stmt.kind, StmtKind::Expr(_)) {
                self.num_want = num.clone();
            }
            let t = self.stmt(stmt, last && need_value)?;
            if t == Type::Never {
                diverged = true;
            }
            result = if last { t } else { Type::Unit };
        }
        self.end_scope();
        Ok(if diverged { Type::Never } else { result })
    }

    fn declare(&mut self, name: &str, span: Span, ty: Type, mutable: bool) -> R<()> {
        self.declare_as(name, span, ty, mutable, false)
    }

    /// `for i, x in e`: what may stand after `in`, of type `t`.
    fn goes_in_pairs(&mut self, e: &Expr, t: &Type) -> Result<(), Diag> {
        match t {
            Type::List(_) | Type::Map(..) if contains_never(t) => {
                Err(Diag::new("nothing says what this holds, and it's empty", e.span)
                    .help("give it a name and a type first: `let list: List[Int] = []`"))
            }
            Type::List(_) | Type::Map(..) => Ok(()),
            Type::Chan(_) => Err(Diag::new("a loop over a channel has one name", e.span)
                .help("messages have no number: `for x in channel`, and count them in a `var`")),
            other => Err(self.perhaps_failed(other, e).unwrap_or_else(|| {
                Diag::new(format!("cannot loop over {} with two names", self.tn(other)), e.span)
                    .help("`for i, x in list` gives each item with its number, `for key, value in map` each key with its value")
            })),
        }
    }

    /// `warn`: warn if it is never used (`let` / `var`; names starting
    /// with `_` are exempt).
    fn declare_as(&mut self, name: &str, span: Span, ty: Type, mutable: bool, warn: bool) -> R<()> {
        self.not_a_constant(name, span)?;
        let scope = self.scopes.last_mut().unwrap();
        if scope.contains_key(name) {
            return Err(
                Diag::new(format!("`{name}` is already declared in this block"), span).help(
                    format!("to change it, declare it with `var` and assign: `{name} = ...`"),
                ),
            );
        }
        let decl = (warn && !name.starts_with('_')).then_some(span);
        scope.insert(name.to_string(), Local::new(ty, mutable, decl));
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt, need_value: bool) -> R<Type> {
        firsts_of(s, &mut self.firsts);
        match &s.kind {
            StmtKind::Let {
                name,
                name_span,
                mutable,
                ty,
                value,
            } => {
                // A closure's copy of a `Json` parameter (closures.rs).
                let is_json = matches!(&value.kind, ExprKind::Field { base, .. }
                    if matches!(&base.kind, ExprKind::Var(n) if n == "$env"))
                    && matches!(ty, Some(TypeExpr::Named(n, _)) if n == "Json");
                let declared = match ty.as_ref().filter(|_| !is_json) {
                    Some(t) => {
                        let d = self.resolve(t)?;
                        self.coerce(value, &d, &format!("the value of `{name}`"))?;
                        d
                    }
                    None => {
                        // The answer of a `var fn`: a failure in it passes up
                        // once the changed value is back in its place.
                        // And `for i, r in results` gives each as it is, like
                        // `for r in results`.
                        self.allow_result = name.starts_with(ANSWER)
                            || matches!(&value.kind, ExprKind::Index { base, .. } if is_pairs(base));
                        let mut vt = self.expr(value, true)?;
                        if name.starts_with(PAIRS) {
                            self.goes_in_pairs(value, &vt)?;
                        }
                        // A Map's value, in a loop over its keys: it's there.
                        if let (ExprKind::Index { base, .. }, Type::Opt(v)) = (&value.kind, &vt) {
                            if is_pairs(base) && matches!(self.types[base.id], Type::Map(..)) {
                                vt = (**v).clone();
                            }
                        }
                        // The loop itself reads its number to find the item:
                        // that isn't the program using it.
                        if let ExprKind::Index { base, index } = &value.kind {
                            if let (true, ExprKind::Var(i)) = (is_pairs(base), &index.kind) {
                                if let Some(l) = self.lookup_quiet(i) {
                                    l.used.set(false);
                                }
                            }
                        }
                        // `let why = Unavailable("...")`: an `Error`.
                        if self.made_kept(value) {
                            vt = self.types[value.id].clone();
                        }
                        if vt == Type::Unit && !name.starts_with(ANSWER) {
                            return Err(Diag::new(
                                "this expression produces no value to store",
                                value.span,
                            ).help("this function gives no result: declare one in its signature (`fn name() -> Int`), or don't store it"));
                        }
                        if vt != Type::Never && contains_never(&vt) {
                            let kw = if *mutable { "var" } else { "let" };
                            let example = match &vt {
                                Type::Map(..) => format!("`{kw} {name}: Map[String, Int] = {{}}`"),
                                Type::Opt(_) => format!("`{kw} {name}: Int? = none`"),
                                _ => format!("`{kw} {name}: List[Int] = []`"),
                            };
                            return Err(Diag::new(
                                format!("cannot tell what type `{name}` should have"),
                                value.span,
                            )
                            .help(format!("write the type, e.g. {example}")));
                        }
                        vt
                    }
                };
                let diverges = self.types[value.id] == Type::Never;
                // `some(n)` beside a `some("a")`: a name in a pattern, which
                // nobody has to use.
                let in_pattern = name.starts_with(ANSWER)
                    || matches!(&value.kind, ExprKind::Var(n) if n.starts_with(CAUGHT))
                    || matches!(&value.kind, ExprKind::Var(v) if v.starts_with(HELD));
                if in_pattern {
                    self.not_a_case(name, &declared, *name_span)?;
                }
                self.declare_as(name, *name_span, declared, *mutable, !in_pattern)?;
                let removable = self.simple(value);
                let known = if *mutable { None } else { self.known(value) };
                if let Some(l) = self.scopes.last_mut().unwrap().get_mut(name) {
                    l.known = known;
                    if !*mutable && matches!(value.kind, ExprKind::Interp(_)) {
                        l.text = Some(value.clone());
                    }
                    l.is_json = is_json;
                    l.stmt = Some((s.span, removable));
                }
                Ok(if diverges { Type::Never } else { Type::Unit })
            }
            StmtKind::Assign { target, value } => {
                // `x = x.m(...)` written by the lowering of a `var fn` call
                // (its target is the receiver itself, same id): still the
                // call's own statement.
                if let ExprKind::Method { recv, .. } = &value.kind {
                    if recv.id == target.id {
                        self.stmt_expr = Some(value.id);
                    }
                }
                // (`Self.size = 3` in a mark: a value by now.)
                let Some(place) = as_place(target) else {
                    return Err(Diag::new(
                        "this is a fixed value, so it can't change",
                        target.span,
                    )
                    .help("change a variable: `var copy = ...`, then `copy = ...`"));
                };
                if self.captured(place.root) {
                    return Err(self.captured_change(place.root, place.root_span));
                }
                if self.lookup_quiet(place.root).is_none()
                    && self
                        .consts
                        .contains(&(self.module.clone(), place.root.to_string()))
                {
                    return Err(Diag::new(format!("`{}` is a constant, and constants never change", place.root), place.root_span)
                        .help(format!("for a value that changes, use a variable inside the function: `var count = {}`", place.root)));
                }
                match self.lookup_quiet(place.root) {
                    None if !place.steps.is_empty() && self.imports_module(place.root) => {
                        return Err(Diag::new(
                            format!(
                                "this belongs to `{}`, and constants never change",
                                place.root
                            ),
                            target.span,
                        )
                        .help(
                            "for a value that changes, copy it to a variable: `var count = ...`",
                        ));
                    }
                    None => {
                        return Err(Diag::new(
                            format!("`{}` is not declared", place.root),
                            place.root_span,
                        )
                        .help(format!("declare it first: `var {} = ...`", place.root)))
                    }
                    Some(l)
                        if !l.mutable && place.root == "self" && self.method_owner.is_some() =>
                    {
                        return Err(Diag::new(
                            "`self` can't change in a plain method",
                            place.root_span,
                        )
                        .help("make it a `var fn` to change the value it's called on, or change a copy and return it: `var copy = self`, then `copy.x = ...` and `copy`"));
                    }
                    Some(l) if !l.mutable => {
                        let what = if place.steps.is_empty() {
                            "change"
                        } else {
                            "modify"
                        };
                        return Err(Diag::new(
                            format!("cannot {what} `{}`: it was declared with `let`", place.root),
                            place.root_span,
                        )
                        .help(format!(
                            "declare it with `var {} = ...` if it needs to change",
                            place.root
                        )));
                    }
                    _ => {}
                }
                // Assigning a new value to a variable doesn't use it (but
                // `x += 1` reads it: the value `x + 1` counts).
                let was_used = self.lookup_quiet(place.root).is_some_and(|l| l.used.get());
                // The variable itself may hold a failure (`var out: Int! = 0`):
                // it's written, not read, so nothing passes up here.
                let passed = self.auto_try.len();
                let mut tt = self.expr_result(target, true)?;
                let held = place.steps.iter().any(|s| match s {
                    Step::Field { base_id, .. } | Step::Index { base_id, .. } => {
                        self.auto_try[passed..].contains(base_id)
                    }
                });
                if held {
                    return Err(Diag::new(
                        format!("a part of `{}` can't change while it may be a failure", place.root),
                        target.span,
                    )
                    .help("take the value out into a `var`, which passes a failure up, change that one, and put it back"));
                }
                if let Some(Step::Index { id, base_id, .. }) = place.steps.last() {
                    if let Type::Map(_, v) = &self.types[*base_id] {
                        // `m[k] = v` stores a value; reading `m[k]` gives an optional.
                        tt = (**v).clone();
                        self.types[*id] = tt.clone();
                    } else if self.types[*base_id] == Type::List(Box::new(Type::Byte)) {
                        tt = Type::Byte; // read, it's an Int
                    }
                }
                if place.steps.is_empty() {
                    if let Some(l) = self.lookup_quiet(place.root) {
                        if !was_used {
                            l.used.set(false);
                        }
                    }
                }
                self.coerce(value, &tt, "the new value")?;
                if place.steps.is_empty() {
                    if let Some(l) = self.lookup_quiet(place.root) {
                        let removable = self.simple(value);
                        l.assigns.borrow_mut().push((s.span, removable));
                    }
                }
                Ok(Type::Unit)
            }
            StmtKind::While { cond, body } => {
                self.condition(cond, "a `while` condition")?;
                self.loops += 1;
                self.block(body, false)?;
                self.loops -= 1;
                // `while true` without a `break` never finishes: only a
                // `return` (or a panic) leaves it, so nothing is needed after it.
                if matches!(cond.kind, ExprKind::Bool(true)) && !crate::ast::may_break(body) {
                    Ok(Type::Never)
                } else {
                    Ok(Type::Unit)
                }
            }
            StmtKind::For {
                var,
                var_span,
                iter,
                body,
            } => {
                let item = match iter {
                    ForIter::Range(a, b) => {
                        self.coerce(a, &Type::Int, "the start of a range")?;
                        self.coerce(b, &Type::Int, "the end of a range")?;
                        // `for key, value in map`, until lists.rs writes it.
                        match &b.kind {
                            ExprKind::Method { recv, .. } if is_pairs(recv) => {
                                match &self.types[recv.id] {
                                    Type::Map(k, _) => (**k).clone(),
                                    _ => Type::Int,
                                }
                            }
                            _ => Type::Int,
                        }
                    }
                    ForIter::List(e) => match self.expr(e, true)? {
                        Type::List(t) | Type::Chan(t) => read_as(&t),
                        Type::Map(..) => {
                            return Err(Diag::new("cannot loop over a Map directly", e.span)
                                .help("name both the key and the value: `for key, value in m`; or loop over one of them: `for key in m.keys()`, `for value in m.values()`"))
                        }
                        other => {
                            if let Some(d) = self.perhaps_failed(&other, e) {
                                return Err(d);
                            }
                            return Err(Diag::new(format!("cannot loop over {}", self.tn(&other)), e.span)
                                .help("`for` loops over a list, a channel, or a range of numbers like `0..10`"))
                        }
                    },
                };
                self.scopes.push(HashMap::new());
                // Of two names, one that nobody uses has no reason to be there.
                let paired = matches!(iter, ForIter::Range(_, Expr { kind: ExprKind::Method { recv, .. }, .. }) if is_pairs(recv));
                self.declare_as(var, *var_span, item, false, paired)?;
                if let Some(l) = self.scopes.last_mut().unwrap().get_mut(var) {
                    l.stmt = Some((*var_span, false));
                }
                self.loops += 1;
                self.block(body, false)?;
                self.loops -= 1;
                self.end_scope();
                Ok(Type::Unit)
            }
            StmtKind::Spawn(call) => {
                self.expr_result(call, true)?;
                self.spawns_held(call);
                match &self.callees[call.id] {
                    Some(Callee::Func { ext: false, .. }) => Ok(Type::Unit),
                    // `spawn rule.test(5)`: a function by the next check.
                    None if self.asked.held.contains_key(&call.id) => Ok(Type::Unit),
                    _ => Err(Diag::new("only your own functions can be spawned", call.span)
                        .help("write a function for the process to run, then `spawn that_function(args)`")),
                }
            }
            StmtKind::Break | StmtKind::Continue => {
                if self.loops == 0 {
                    return Err(Diag::new(
                        "`break` and `continue` can only be used inside a loop",
                        s.span,
                    )
                    .help("to leave a function early, use `return`"));
                }
                Ok(Type::Never)
            }
            StmtKind::Return(value) => {
                if self.closure_infer {
                    return Err(Diag::new(
                        "a `return` in a closure needs the closure's result type written",
                        s.span,
                    )
                    .help("write it after the parameters: `fn(x: Int) -> Int { ... }`"));
                }
                match value {
                    None => {
                        let unit_result = self.result_of(&self.ret) == Some(&Type::Unit);
                        if self.ret != Type::Unit && !unit_result {
                            return Err(Diag::new(
                                format!(
                                    "`{}` must return {}, but this `return` has no value",
                                    self.fn_name,
                                    self.tn(&self.ret)
                                ),
                                s.span,
                            )
                            .help("give the `return` a value: `return 0`"));
                        }
                    }
                    Some(v) => {
                        if self.ret == Type::Unit {
                            let shown = match self.expr(v, true) {
                                Ok(t) if !matches!(t, Type::Unit | Type::Never) => self.tn(&t),
                                _ => "Int".into(),
                            };
                            return Err(Diag::new(
                                format!(
                                    "`{}` returns a value, but its first line doesn't say what type",
                                    self.fn_name
                                ),
                                v.span,
                            )
                            .help(format!("write `{} -> {shown} {{`", self.fn_head)));
                        }
                        let ret = self.ret.clone();
                        self.coerce(v, &ret, "the return value")?;
                    }
                }
                Ok(Type::Never)
            }
            StmtKind::Expr(e) => {
                let outer = self.stmt_expr.replace(e.id);
                let t = self.expr(e, need_value);
                self.stmt_expr = outer;
                let t = t?;
                // A `var fn` gives its changed value to the lowering only.
                let answers = self.answer_calls.last() == Some(&e.id);
                if self.var_calls.last() == Some(&e.id) && !answers {
                    return Ok(Type::Unit);
                }
                if !need_value && self.result_of(&t).is_some() {
                    return Err(self.ignored_result(e, &t));
                }
                // `error("...")` on a line of its own, where it isn't what
                // the function returns: it would make an error and drop it.
                if !need_value && t == Type::Enum(self.err_any) && !self.fn_tails.contains(&e.id) {
                    return Err(Diag::new(
                        "this makes an error and drops it: the function goes on as if nothing failed",
                        e.span,
                    )
                    .help("to fail here, return it: `return error(\"...\")`"));
                }
                if !need_value {
                    self.goes_nowhere(e);
                    self.answer_ignored(e, &t);
                }
                Ok(t)
            }
        }
    }

    /// A value calculated on a line of its own and used by nothing: a
    /// mistake, as in Go. A call is allowed: it may be there for what it does.
    fn goes_nowhere(&mut self, e: &Expr) {
        // `find(id) ?? panic("...")` stops the program or goes on.
        let acts = |x: &Expr| matches!(self.types[x.id], Type::Never | Type::Unit);
        let help = match &e.kind {
            ExprKind::Coalesce(_, b) | ExprKind::Elvis(_, b) if acts(b) => return,
            ExprKind::Unary(UnOp::Neg, _) => {
                "to go on with the calculation of the line above, put the whole calculation in parentheses: `let total = (`, one value per line, then `)`"
            }
            ExprKind::Binary(BinOp::Eq, ..) => {
                "`==` compares: to change the variable, write a single `=`"
            }
            ExprKind::Int(v) if *v < 0 => {
                "to go on with the calculation of the line above, put the whole calculation in parentheses: `let total = (`, one value per line, then `)`"
            }
            // `none -> false`, where there's nothing to do.
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::None => {
                "use the value, or remove the line; where there is nothing to do, like in a `match` case, write `{}`"
            }
            ExprKind::Float(_)
            | ExprKind::BigInt
            | ExprKind::Decimal(_)
            | ExprKind::Interp(_)
            | ExprKind::Var(_)
            | ExprKind::Unary(..)
            | ExprKind::Binary(..)
            | ExprKind::Coalesce(..)
            | ExprKind::Elvis(..)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::List(_)
            | ExprKind::Map(_) => {
                "keep it in a variable (`let total = ...`), use it (`print(...)`, `return ...`), or remove the line"
            }
            _ => return,
        };
        // The last line of a function that says it returns nothing.
        let ty = &self.types[e.id];
        let help = if self.fn_tails.contains(&e.id)
            && self.ret == Type::Unit
            && self.fn_name != "main"
            && !matches!(ty, Type::Unit | Type::Never)
            && !help.starts_with('t')
        {
            format!(
                "if it is what `{}` returns, say so in its first line: `{} -> {} {{`; if not, remove the line",
                self.fn_name,
                self.fn_head,
                self.tn(ty)
            )
        } else {
            help.to_string()
        };
        // Kept for the end: another error may say it better (an `if` without
        // its `else`, whose value was meant to be the function's result).
        self.nowhere
            .push(Diag::new("the result of this line goes nowhere", e.span).help(help));
    }

    /// `greet(user)` on a line of its own, when `greet` gives a text back: the
    /// answer is lost, often by mistake. Not when the call can fail (it's there
    /// for what it does, and its failure isn't lost), nor when the function is
    /// marked `@ignorable`.
    fn answer_ignored(&mut self, e: &Expr, t: &Type) {
        if !matches!(e.kind, ExprKind::Call { .. } | ExprKind::Method { .. })
            || matches!(t, Type::Unit | Type::Never)
            || self.result_of(t).is_some()
            || self.auto_try.last() == Some(&e.id)
        {
            return;
        }
        // `jobs.receive()` of a `Channel[Int!]`, `m.pop()`: what comes may be
        // a failure, which nobody would hear of.
        if matches!(t, Type::Opt(x) if self.result_of(x).is_some()) {
            let call = call_text(e);
            self.nowhere.push(
                Diag::new(
                    format!("`{call}` may give a failure ({}), and nothing looks at it", self.tn(t)),
                    e.span,
                )
                .help(format!(
                    "keep it and look at it: `match {call} {{` with `some(r) -> ...` and `none -> ...`; to ignore it on purpose, write `let _ = {call}`"
                )),
            );
            return;
        }
        let fine = match &self.callees[e.id] {
            // Removing, or waiting for a message, is something done.
            Some(Callee::MapRemove | Callee::ChanRecv) => true,
            Some(Callee::ListTool(i)) => LIST_TOOLS[*i].edits,
            Some(Callee::Func { sym, .. }) => self.ignorable.contains(sym),
            _ => false,
        };
        if fine {
            return;
        }
        let call = call_text(e);
        self.nowhere.push(
            Diag::new(
                format!("`{call}` gives {}, and nothing uses it", self.tn(t)),
                e.span,
            )
            .help(format!(
                "keep it (`let answer = {call}`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = {call}`"
            )),
        );
    }

    /// A `T!` result used as a statement: its error would be lost.
    fn ignored_result(&self, e: &Expr, t: &Type) -> Diag {
        let in_result = self.result_of(&self.ret).is_some();
        let call = call_text(e);
        let gives_value = self.result_of(t) != Some(&Type::Unit);
        let d = Diag::new(
            if gives_value {
                format!("`{call}` gives a value or a failure, and both are thrown away")
            } else {
                format!("`{call}` can fail, and nothing here handles that")
            },
            e.span,
        );
        if in_result {
            d.help(format!(
                "pass the failure on with `?`: `{call}?`; or handle it here: `{call} catch e {{ print(e.message) }}`"
            ))
        } else {
            d.help(format!(
                "simplest: change `{} {{` to `{}` and write `{call}?`; or handle it here: `{call} catch e {{ print(e.message) }}`",
                self.fn_head,
                self.with_failure_head()
            ))
        }
    }

    /// Something is asked of `e`, whose type `t` is a `T!` nobody looked at:
    /// `let w = way()` in a function that can't fail, then `w.nodes`.
    fn perhaps_failed(&self, t: &Type, e: &Expr) -> Option<Diag> {
        self.result_of(t)?;
        let d = Diag::new(
            format!("this value might be a failure ({})", self.tn(t)),
            e.span,
        );
        let here = "handle the failure where it comes from: `... catch e { ... }`";
        Some(if self.result_of(&self.ret).is_some() {
            d.help(format!(
                "look at it first: `match x` with `ok(v) -> ...` and `err(e) -> ...`; or {here}"
            ))
        } else if self.fn_name == "main" {
            d.help(format!("change `fn main() {{` to `fn main() -> ! {{`, so a failure stops the program with its message; or {here}"))
        } else {
            d.help(format!(
                "change the first line to `{}`, so a failure goes to the caller; or {here}",
                self.with_failure_head()
            ))
        })
    }

    /// The current function's first line declared so it can fail:
    /// `fn main() -> ! {`, `fn total(xs: List[Int]) -> Int! {`.
    fn with_failure_head(&self) -> String {
        let head = match &self.ret {
            Type::Unit => format!("{} -> ! {{", self.fn_head),
            // `fn(Int) -> Int!` is a function that can fail.
            t @ Type::Func(..) => format!("{} -> ({})! {{", self.fn_head, self.tn(t)),
            t => format!("{} -> {}! {{", self.fn_head, self.tn(t)),
        };
        self.as_written_here(head)
    }

    /// `text` with this file's own types by their name alone, as the file
    /// writes them: `News` in words.bx, not `words.News`.
    fn as_written_here(&self, text: String) -> String {
        let own = format!("{}.", bare(&self.module));
        if self.module.is_empty() || !text.contains(&own) {
            return text;
        }
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(&own) {
            out.push_str(&rest[..at]);
            let inside_a_name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
            if out.ends_with(inside_a_name) {
                out.push_str(&own);
            }
            rest = &rest[at + own.len()..];
        }
        out + rest
    }

    /// Checks `e` and requires it to fit `want`, marking an optional-wrap if needed.
    /// An `if` or `while` condition. PHP and JavaScript treat `0`, `""` and
    /// `null` as false; BinX doesn't, so say what to write instead.
    fn condition(&mut self, cond: &Expr, what: &str) -> R<()> {
        self.coerce(cond, &Type::Bool, what).map_err(|d| {
            let help = match self.types.get(cond.id) {
                Some(Type::Int | Type::Float | Type::Decimal) => {
                    "BinX has no \"truthy\" numbers: compare instead, like `if count > 0 {` or `if count != 0 {`"
                }
                Some(Type::Str) => {
                    "BinX has no \"truthy\" strings: compare instead, like `if name != \"\" {` or `if name.len() > 0 {`"
                }
                Some(Type::List(_) | Type::Map(..)) => {
                    "compare the length instead, like `if items.len() > 0 {`"
                }
                Some(Type::Opt(_)) => {
                    "to check for a value, use `match x { some(v) -> ...  none -> ... }`, or give a default with `??`"
                }
                _ => return d,
            };
            d.help(help)
        })
    }

    fn coerce(&mut self, e: &Expr, want: &Type, what: &str) -> R<()> {
        if let Some(mut t) = self.prechecked.remove(&e.id) {
            // It told what `T` is: `once(Order())`, for a `Visit[T]`.
            let into = if let Type::Opt(x) = want { x } else { want };
            if let Type::Enum(eid) = into {
                if self.interfaces.contains_key(eid) {
                    self.into.insert(e.id, (*eid, false));
                    t = self.in_interface(e, t);
                    self.types[e.id] = t.clone();
                }
            }
            return self.fits(e, t, want, what);
        }
        self.want_copy(e, want);
        self.keep_failures(e, want);
        self.into_interface(e, want, false);
        if matches!(e.kind, ExprKind::Closure { .. }) {
            self.closure_want = self.function_in(want);
        }
        // `let checks: List[fn(Int) -> Bool] = [fn(x) => x > 0, ...]`.
        if matches!(e.kind, ExprKind::List(_)) {
            self.item_want = self.function_in_items(want);
        }
        self.literal_want = self.literal_in(e, want);
        if let (Some(args), Type::Opt(x)) = (self.json_decode_call(e), want) {
            if !matches!(**x, Type::Opt(_) | Type::Never) {
                return self.json_decode(e, args, want, x);
            }
        }
        self.allow_result = self.result_of(want).is_some();
        self.num_want = self.number_in(want);
        if fill_call(e) || self.decodes_json(e) {
            self.fill_want = Some(self.result_of(want).unwrap_or(want).clone());
        }
        self.want_rows(e, want);
        let t = self.expr(e, true)?;
        self.fits(e, t, want, what)
    }

    /// The function type that a `want` asks for: itself, or what's inside a
    /// `(fn(Int) -> Int)?` or a `(fn(Int) -> Int)!`.
    fn function_in(&self, want: &Type) -> Option<Type> {
        let want = self.result_of(want).unwrap_or(want);
        let inner = if let Type::Opt(x) = want { x } else { want };
        matches!(inner, Type::Func(..)).then(|| inner.clone())
    }

    /// The type of `e`, which is `t` so far, where a `want` goes: some values learn from
    /// their place what they are. It's the same for an argument, a `return` and the last
    /// value of a function, and for a `want` that may be missing or may fail.
    fn settled(&mut self, e: &Expr, t: Type, want: &Type) -> Type {
        let result = self.result_of(want).cloned();
        let want = result.as_ref().unwrap_or(want);
        let into = if let Type::Opt(x) = want { x } else { want };
        // `channel_named(...)` takes its item type from here.
        if let (Some(Callee::ChanNamed(Type::Never)), Type::Chan(item)) =
            (&self.callees[e.id], into)
        {
            if !contains_never(item) {
                self.callees[e.id] = Some(Callee::ChanNamed((**item).clone()));
                self.types[e.id] = into.clone();
                return into.clone();
            }
        }
        // So does `channel()`: is it one that could hold itself?
        if let (Some(Callee::ChanNew(made)), Type::Chan(item)) = (&mut self.callees[e.id], into) {
            *made = (**item).clone();
        }
        // `let why: Error = Unavailable("...")`: a failure kept as a value. (Where a result
        // goes, it's the failure itself.)
        let error = Type::Struct(self.error_sid);
        let kept = result.is_none() && *into == error || *into == Type::List(Box::new(error));
        if kept && self.error_value(e) {
            return into.clone();
        }
        // `let scores: List[Int?] = [3, 5]`, and a function that can't fail.
        if self.holds_optionals(e, into) {
            self.make_optional(e, into);
            return into.clone();
        }
        if self.fits_function(e, &t, into) {
            return into.clone();
        }
        t
    }

    /// Is `e` a list as it's written, of plain values where a `List[Int?]` goes, or of such
    /// lists? An Int, a Float and a Bool take another form when they may be missing.
    fn holds_optionals(&self, e: &Expr, want: &Type) -> bool {
        let (ExprKind::List(items), Type::List(x), Type::List(has)) =
            (&e.kind, want, &self.types[e.id])
        else {
            return false;
        };
        match &**x {
            Type::Opt(inner) => needs_box(inner) && *has == *inner,
            Type::List(_) => {
                let fits = |i: &Expr| compat(&self.types[i.id], x) == Some(false);
                let some = items.iter().any(|i| self.holds_optionals(i, x));
                some && items.iter().all(|i| fits(i) || self.holds_optionals(i, x))
            }
            _ => false,
        }
    }

    fn make_optional(&mut self, e: &Expr, want: &Type) {
        let (ExprKind::List(items), Type::List(x)) = (&e.kind, want) else {
            return;
        };
        for i in items {
            match &**x {
                Type::Opt(_) => self.wrap[i.id] = true,
                _ if self.holds_optionals(i, x) => self.make_optional(i, x),
                _ => {}
            }
        }
        self.types[e.id] = want.clone();
    }

    /// What the List or Map literal `e` has to be, where a `want` goes.
    fn literal_in(&self, e: &Expr, want: &Type) -> Option<Type> {
        let want = self.result_of(want).unwrap_or(want);
        let inner = if let Type::Opt(x) = want { x } else { want };
        match (&e.kind, inner) {
            (ExprKind::List(_), Type::List(_)) | (ExprKind::Map(_), Type::Map(..)) => {
                Some(inner.clone())
            }
            _ => None,
        }
    }

    /// The type of `x`, which is `t` by itself, as an item where a `want` goes: a list of numbers
    /// can be one of numbers that may be missing.
    fn literal_as(&mut self, x: &Expr, t: Type, want: &Option<Type>) -> Type {
        let Some(want) = want.as_ref().and_then(|w| self.literal_in(x, w)) else {
            return t;
        };
        if self.holds_optionals(x, &want) {
            self.make_optional(x, &want);
        } else if t == want || compat(&t, &want) != Some(false) {
            return t;
        }
        want
    }

    /// The function type that the items of a list have, where a `want` goes.
    fn function_in_items(&self, want: &Type) -> Option<Type> {
        let want = self.result_of(want).unwrap_or(want);
        let inner = if let Type::Opt(x) = want { x } else { want };
        match inner {
            Type::List(item) => self.function_in(item),
            _ => None,
        }
    }

    /// The rest of `coerce`, for an expression already checked: `t` is its
    /// type. An expression is checked once: checking it again to compare its
    /// type would double the work at every level of `-(-(-x))`.
    fn fits(&mut self, e: &Expr, t: Type, want: &Type, what: &str) -> R<()> {
        let t = self.settled(e, t, want);
        if self.fit_result(&t, want, Some(e.id)) {
            return Ok(());
        }
        if self.result_of(&t).is_some_and(contains_never) && self.result_becomes(e, want) {
            return Ok(());
        }
        if *want == Type::Byte && t == Type::Int {
            return self.fits_byte(e);
        }
        match compat(&t, want) {
            Some(w) => {
                if w {
                    self.wrap[e.id] = true;
                }
                Ok(())
            }
            None if self.result_of(&t).is_some() && t != *want => {
                let d = Diag::new(
                    format!(
                        "{what} must be {}, but this is {}, which can be an error",
                        self.tn(want),
                        self.tn(&t)
                    ),
                    e.span,
                );
                let call = call_text(e);
                let default = default_for(want)
                    .map(|v| format!("`{call} ?? {v}`"))
                    .unwrap_or_else(|| format!("`{call} ?? ...`"));
                Err(if self.result_of(&self.ret).is_some() {
                    d.help(format!("`{call}?` gives the value and passes a failure on to the caller; or give a default: {default}"))
                } else {
                    d.help(format!("give a default for when it fails: {default}; or handle the failure: `{call} catch e {{ ... }}`"))
                })
            }
            None if self.wrong_text(e, &t, want).is_some() => {
                Err(self.wrong_text(e, &t, want).expect("just looked"))
            }
            None => {
                let d = Diag::new(
                    format!(
                        "{what} must be {}, but this is {}",
                        self.tn(want),
                        self.tn(&t)
                    ),
                    e.span,
                );
                // `return Unavailable("...")`, in a function without a `!`.
                if t == Type::Enum(self.err_any) {
                    let want = self.tn(want);
                    return Err(d.help(if what == "the return value" {
                        format!("a function that can fail says so in its type: `-> {want}!`")
                    } else {
                        format!("this makes a failure, and a {want} goes here: `return` it instead, from a function that can fail")
                    }));
                }
                let x = short_text(e).unwrap_or_else(|| "value".into());
                let literal_text = matches!(e.kind, ExprKind::Str(_));
                let help = match (&t, want) {
                    (Type::Func(..), _) if self.uncalled(e).is_some() => self.uncalled(e).unwrap_or_default(),
                    (Type::Opt(inner), w) if **inner == *w => match default_for(w) {
                        Some(v) => format!("`{x}` might be none: give a default, `{x} ?? {v}`, or check it with `match {x} {{ some(v) -> ...  none -> ... }}`"),
                        None => format!("`{x}` might be none: check it with `match {x} {{ some(v) -> ...  none -> ... }}`"),
                    },
                    (Type::Opt(_), _) => "this value might be none: give a default with `??`, or check it with `match`".into(),
                    (Type::Int | Type::Float | Type::Decimal | Type::Bool, Type::Str) => format!("turn it into text: `\"{{{x}}}\"`"),
                    (Type::Enum(_), Type::Str) if self.has_text(&t) => format!("its text is `{x}.text()`"),
                    (Type::Str, Type::Enum(eid)) if self.has_text(want) => self.from_text_help(*eid, e),
                    (Type::Str, Type::Int) if literal_text => "remove the quotes to write a number: `5`, not `\"5\"`".into(),
                    (Type::Str, Type::Int) => format!("read a number from the text: `{x}.to_int() ?? 0`"),
                    (Type::Str, Type::Float) => format!("read a number from the text: `{x}.to_float() ?? 0.0`"),
                    (Type::Float, Type::Int) => format!("`{x}.to_int() ?? 0` (it drops the decimals), or declare it as Float"),
                    (Type::Int, Type::Float) => format!("`{x}.to_float()`"),
                    (Type::Int, Type::Decimal) => format!("`{x}.to_decimal()`"),
                    (_, Type::Enum(eid)) if self.interfaces.contains_key(eid) => self.say_implements(&t, bare(&self.enums[*eid].name)),
                    (Type::List(x), Type::List(w)) if matches!(**w, Type::Enum(i) if self.has_interface(x, i)) => {
                        let (x, w) = (self.tn(x), self.tn(w));
                        format!("every {x} is a {w}, but this list only takes {x}: say what it's for where it's made, `let items: List[{w}] = [...]`; or let the function take a list of any one type, `[T: {w}](items: List[T])`")
                    }
                    _ => format!("BinX never converts types on its own: convert the value, or change the declared type to {}", self.tn(&t)),
                };
                Err(d.help(help))
            }
        }
    }

    /// `e` is a text literal, and an enum with texts is wanted: which it isn't.
    fn wrong_text(&self, e: &Expr, t: &Type, want: &Type) -> Option<Diag> {
        let want = self.result_of(want).unwrap_or(want);
        let want = if let Type::Opt(x) = want { x } else { want };
        match (&e.kind, t, want) {
            (ExprKind::Str(text), Type::Str, Type::Enum(eid)) if self.has_text(want) => {
                Some(self.no_such_text(*eid, text, e.span))
            }
            _ => None,
        }
    }

    /// The arguments of `json.decode(...)` or `json.decode_strict(...)`, if
    /// `e` is that call.
    fn json_decode_call<'e>(&self, e: &'e Expr) -> Option<&'e [Arg]> {
        let ExprKind::Method {
            recv, name, args, ..
        } = &e.kind
        else {
            return None;
        };
        let ExprKind::Var(m) = &recv.kind else {
            return None;
        };
        // `$json`: written by closures::lower, in any file.
        (matches!(name.as_str(), "decode" | "decode_strict")
            && (m == "$json"
                || self.lookup(m).is_none() && self.import_target(m).as_deref() == Some("json")))
        .then_some(args.as_slice())
    }

    /// Is `e` `json.decode(text)`, itself or under a `?`, `??` or `catch`?
    fn decodes_json(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Try(x) => self.decodes_json(x),
            ExprKind::Catch { value, .. } => self.decodes_json(value),
            ExprKind::Coalesce(value, _) => self.decodes_json(value),
            _ => self.json_decode_call(e).is_some(),
        }
    }

    /// Whether `inner` can be read from the JSON text in `args`.
    fn reads_json(&mut self, e: &Expr, args: &[Arg], inner: &Type) -> R<()> {
        if args.len() != 1 || args[0].name.is_some() {
            let name = if is_strict(e) {
                "decode_strict"
            } else {
                "decode"
            };
            return Err(Diag::new(
                format!("`json.{name}` takes one argument: the JSON text"),
                e.span,
            ).help("the type to read comes from where the value goes: `let user: User? = json.decode(text)`"));
        }
        self.coerce(&args[0].value, &Type::Str, "the JSON text")?;
        if let Err(bad) = self.encodable(inner, &mut Vec::new()) {
            return Err(
                Diag::new(format!("{bad} cannot be read from JSON"), e.span).help(json_help(&bad))
            );
        }
        if contains_never(inner) {
            return Err(Diag::new(
                format!("cannot read {} from JSON", self.tn(inner)),
                e.span,
            ));
        }
        Ok(())
    }

    /// `json.decode(text)` where a `T?` goes: none when it can't be read.
    fn json_decode(&mut self, e: &Expr, args: &[Arg], want: &Type, inner: &Type) -> R<()> {
        self.reads_json(e, args, inner)?;
        let mut defaults = Vec::new();
        self.field_defaults(inner, &mut HashSet::new(), &mut defaults);
        self.callees[e.id] = Some(Callee::JsonDecode(defaults));
        self.types[e.id] = want.clone();
        Ok(())
    }

    /// `json.decode(text)` where a `T` or a `T!` goes: a failure that says
    /// what is wrong. The call is written by closures::fill.
    fn json_fill(&mut self, e: &Expr, args: &[Arg]) -> R<Type> {
        let inner = match self.fill_want.take() {
            Some(t) if !matches!(t, Type::Unit | Type::Opt(_)) => t,
            Some(t) if !contains_never(&t) => {
                return Err(Diag::new(
                    format!("`json.decode` can't read {} here", self.tn(&t)),
                    e.span,
                )
                .help("read a `T?` straight from it: `let user: User? = json.decode(text)`"));
            }
            _ => {
                return Err(Diag::new("`json.decode` needs to know which type to read", e.span)
                    .help("say it where the value goes: `let user: User = json.decode(text)?` in a function that can fail, or `let user: User? = json.decode(text)`"));
            }
        };
        self.reads_json(e, args, &inner)?;
        let filled = Filled {
            module: self.module.clone(),
            request: None,
            shape: self.shape(&inner, &mut Vec::new()),
            ty: inner.clone(),
            query: false,
            strict: is_strict(e),
        };
        self.filled.insert(e.id, filled);
        Ok(self.result_type(inner))
    }

    /// `req.validated()`: a type of the program, filled with what was sent.
    fn fill(&mut self, e: &Expr, name: &str, span: Span, request: Type) -> R<Type> {
        let read = if name == "validated" {
            "a form or JSON"
        } else {
            "the values of the address"
        };
        let ty = match self.fill_want.take() {
            Some(t @ Type::Struct(sid)) if self.structs[sid].case_of.is_none() => t,
            Some(t) if !contains_never(&t) => {
                return Err(Diag::new(
                    format!("`{name}` fills a type of yours, but this must be {}", self.tn(&t)),
                    span,
                )
                .help(format!("declare a type with a field for each value, like `type NewOrder {{ city: String  pallets: Int }}`, and read it: `let order: NewOrder = req.{name}()`")));
            }
            _ => {
                return Err(Diag::new(format!("`{name}` needs to know which type to fill"), span)
                    .help(format!("say it where the value goes: `let order: NewOrder = req.{name}()`, with `NewOrder` a type of yours that has a field for each value")));
            }
        };
        if let Err(bad) = self.encodable(&ty, &mut Vec::new()) {
            return Err(Diag::new(format!("{bad} can't be filled from {read}"), span)
                .help("its fields can be text, numbers, Bool, time.Time, enums whose cases have no fields, other types made of those, and lists and optionals of them"));
        }
        self.filled.insert(
            e.id,
            Filled {
                module: self.module.clone(),
                request: Some(request),
                shape: self.shape(&ty, &mut Vec::new()),
                ty: ty.clone(),
                query: name != "validated",
                strict: false,
            },
        );
        Ok(self.result_type(ty))
    }

    /// The type `t` in the short form that `Filler` (std/http.bx) reads:
    /// `{!city s~page i!tags [s!note ?s}`. One letter per kind; a field has
    /// `~` before its name when it has a default value, `!` when not. An enum
    /// is `e32["a","b","must be one of a, b"]` (enums.rs). `m` is a Map with
    /// texts for its keys, `n` one with numbers.
    /// `inside`: the types around it, the outermost first; the second of them
    /// again is `r1.`.
    fn shape(&self, t: &Type, inside: &mut Vec<usize>) -> String {
        match t {
            Type::Str => "s".into(),
            Type::Int => "i".into(),
            Type::Float => "f".into(),
            Type::Decimal => "d".into(),
            Type::Bool => "b".into(),
            Type::List(x) => format!("[{}", self.shape(x, inside)),
            Type::Map(k, v) => {
                let kind = if **k == Type::Int { 'n' } else { 'm' };
                format!("{kind}{}", self.shape(v, inside))
            }
            Type::Opt(x) => format!("?{}", self.shape(x, inside)),
            Type::Enum(eid) => crate::enums::shape(&self.enums[*eid].texts),
            Type::Struct(sid) if is_time_struct(&self.structs[*sid].name) => "t".into(),
            Type::Struct(sid) if inside.contains(sid) => {
                let at = inside.iter().position(|s| s == sid).unwrap_or(0);
                format!("r{at}.")
            }
            Type::Struct(sid) => {
                inside.push(*sid);
                let ty = &self.structs[*sid];
                let short = ty.name.rsplit('.').next().unwrap_or(&ty.name);
                let mut out = String::from("{");
                for (name, ft) in &ty.fields {
                    let hidden = qualify(&ty.module, &crate::defaults::hidden(short, name));
                    out.push(if self.sigs.contains_key(&hidden) {
                        '~'
                    } else {
                        '!'
                    });
                    out.push_str(&format!("{name} {}", self.shape(ft, inside)));
                }
                inside.pop();
                out + "}"
            }
            _ => "x".into(),
        }
    }

    /// Every field with a default value inside `t`: in it, or in a type it
    /// holds. `seen`: the types already looked at (one can hold itself).
    fn field_defaults(&self, t: &Type, seen: &mut HashSet<usize>, out: &mut Vec<FieldDefault>) {
        match t {
            Type::List(x) | Type::Opt(x) => self.field_defaults(x, seen, out),
            Type::Map(_, v) => self.field_defaults(v, seen, out),
            Type::Struct(sid) if !is_time_struct(&self.structs[*sid].name) && seen.insert(*sid) => {
                let ty = &self.structs[*sid];
                for (i, (name, ft)) in ty.fields.iter().enumerate() {
                    let short = ty.name.rsplit('.').next().unwrap_or(&ty.name);
                    let hidden = crate::defaults::hidden(short, name);
                    if self.sigs.contains_key(&qualify(&ty.module, &hidden)) {
                        out.push(FieldDefault {
                            sid: *sid,
                            field: i,
                            sym: symbol(&ty.module, &hidden, false),
                        });
                    }
                    self.field_defaults(ft, seen, out);
                }
            }
            _ => {}
        }
    }

    /// `Unavailable("...")` where an `Error` goes, itself or at the end of
    /// each branch of `e`: it's made as that value, and not as a failure to
    /// give back. So is a list of them. False when `e` isn't one.
    fn error_value(&mut self, e: &Expr) -> bool {
        let error = Type::Struct(self.error_sid);
        let t = &self.types[e.id];
        if *t == error || *t == Type::Never {
            return true;
        }
        let any = Type::Enum(self.err_any);
        if let (ExprKind::List(items), Type::List(x)) = (&e.kind, t) {
            let all = **x == any && items.iter().all(|x| self.error_value(x));
            if all {
                self.types[e.id] = Type::List(Box::new(error));
            }
            return all;
        }
        if *t != any {
            return false;
        }
        let made = match &e.kind {
            ExprKind::If {
                then,
                els: Some(els),
                ..
            } => self.error_block(then) && self.error_block(els),
            ExprKind::Match { arms, .. } => arms.iter().all(|a| self.error_block(&a.body)),
            _ => match &mut self.callees[e.id] {
                Some(Callee::MakeError { kept, .. }) => {
                    *kept = true;
                    true
                }
                _ => false,
            },
        };
        if made {
            self.types[e.id] = error;
        }
        made
    }

    /// `e` makes a failure, or a list of them, and nothing says what for:
    /// it's an `Error` (`error_value`).
    fn made_kept(&mut self, e: &Expr) -> bool {
        let any = Type::Enum(self.err_any);
        let t = &self.types[e.id];
        (*t == any || *t == Type::List(Box::new(any))) && self.error_value(e)
    }

    /// The same for what a block gives. (One without a value leaves the
    /// function.)
    fn error_block(&mut self, b: &Block) -> bool {
        tail_of(b).is_none_or(|e| self.error_value(e))
    }

    /// `[1, 2.5]`, `ready ? 0.5 : price`: among several values of which one
    /// is a Decimal or a Float, the number literals are of that type too.
    /// `each` holds the expression of every one of `branches`.
    fn numbers_agree(&mut self, each: &[Option<&Expr>], branches: &mut [(Type, Option<usize>)]) {
        self.results_agree(each, branches);
        let has = |t: Type| branches.iter().any(|(b, _)| *b == t);
        // `lost ? Unavailable("...") : e`, with an `Error` caught earlier.
        let error = Type::Struct(self.error_sid);
        let made = Type::Enum(self.err_any);
        if has(error.clone()) && has(made.clone()) {
            for (e, b) in each.iter().zip(branches.iter_mut()) {
                if b.0 == made && e.is_some_and(|e| self.error_value(e)) {
                    b.0 = error.clone();
                }
            }
            return;
        }
        let (decimal, float) = (has(Type::Decimal), has(Type::Float));
        for (e, b) in each.iter().zip(branches.iter_mut()) {
            let Some(e) = e else { continue };
            // (Or the branches of one more `if`.)
            if decimal && b.0 != Type::Decimal && self.lits_as(e, &Type::Decimal) {
                b.0 = Type::Decimal;
            } else if !decimal && float && b.0 == Type::Int && self.lits_as(e, &Type::Float) {
                b.0 = Type::Float;
            }
        }
    }

    /// Joins the result types of branches; marks wraps on branch tails that need boxing.
    fn join(&mut self, branches: &[(Type, Option<usize>)], span: Span, what: &str) -> R<Type> {
        // Results: branches giving `error(...)`, a `T!`, or a plain T join
        // into `T!`; the plain values become its `ok` case.
        let err_any = Type::Enum(self.err_any);
        let has_err = branches.iter().any(|(t, _)| *t == err_any);
        let res = branches
            .iter()
            .find(|(t, _)| self.result_of(t).is_some())
            .map(|(t, _)| t.clone());
        if has_err || res.is_some() {
            let r = match res {
                Some(r) => r,
                None => {
                    let plain: Vec<(Type, Option<usize>)> = branches
                        .iter()
                        .filter(|(t, _)| *t != err_any)
                        .cloned()
                        .collect();
                    let j = self.join(&plain, span, what)?;
                    if j == Type::Never {
                        return Ok(err_any);
                    }
                    if j == Type::Unit {
                        return Err(Diag::new(
                            format!("{what} give an error in one branch and nothing in another"),
                            span,
                        )
                        .help("to fail from a function, write `return error(\"...\")`"));
                    }
                    self.result_type(j)
                }
            };
            for (t, tail) in branches {
                // `err(_) -> {}` beside `ok(_) -> save()`: it went well.
                if tail.is_none() && *t == Type::Unit && self.result_of(&r) == Some(&Type::Unit) {
                    self.ends_missing = true;
                    continue;
                }
                if !self.fit_result(t, &r, *tail) {
                    return Err(Diag::new(
                        format!(
                            "{what} have different types: {} and {}",
                            self.tn(&r),
                            self.tn(t)
                        ),
                        span,
                    )
                    .help("every branch must give a value of the same type"));
                }
            }
            return Ok(r);
        }
        let mut r = Type::Never;
        for (t, _) in branches {
            r = match join2(&r, t) {
                Some(j) => j,
                None => {
                    return Err(Diag::new(
                        format!(
                            "{what} have different types: {} and {}",
                            self.tn(&r),
                            self.tn(t)
                        ),
                        span,
                    ).help("every branch must give a value of the same type: convert one of them (text from a number: \"{n}\"; a number from text: `s.to_int()`)"))
                }
            };
        }
        for (t, tail) in branches {
            if let (Some(true), Some(id)) = (compat(t, &r), tail) {
                self.wrap[*id] = true;
            }
        }
        Ok(r)
    }

    /// The part of `want` that decides how literals are read (see
    /// `num_want`): `Decimal` for `Decimal`, `Decimal?` and `Decimal!`, the
    /// whole type for a List or Map of them, `None` for any other type.
    fn number_in(&self, want: &Type) -> Option<Type> {
        match want {
            Type::Float | Type::Decimal | Type::Byte => Some(want.clone()),
            Type::Opt(x) => self.number_in(x),
            Type::List(x) | Type::Map(_, x) => self.number_in(x).map(|_| want.clone()),
            Type::Enum(_) if self.has_text(want) => Some(want.clone()),
            Type::Enum(_) => self.result_of(want).and_then(|x| self.number_in(x)),
            _ => None,
        }
    }

    /// An Int stored as an item of a `List[Byte]`: 0 to 255, seen here or
    /// checked when the program runs.
    fn fits_byte(&mut self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Int(v) if !(0..=255).contains(v) => {
                return Err(Diag::new(format!("{v} doesn't fit in a byte"), e.span)
                    .help("a byte is 0 to 255; `n & 255` keeps the lowest 8 bits of any number"));
            }
            _ if self.always_byte(e) => {}
            _ => self.to_byte[e.id] = true,
        }
        Ok(())
    }

    /// Whether the Int `e` can only be 0 to 255: `n & 255`, `b.byte(i)`, an
    /// item of a `List[Byte]`.
    fn always_byte(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(v) => (0..=255).contains(v),
            ExprKind::Binary(BinOp::BitAnd, a, b) => self.always_byte(a) || self.always_byte(b),
            ExprKind::Binary(BinOp::BitOr | BinOp::BitXor, a, b) => {
                self.always_byte(a) && self.always_byte(b)
            }
            ExprKind::Index { base, .. } => {
                matches!(&self.types[base.id], Type::List(t) if **t == Type::Byte)
            }
            ExprKind::Method { recv, name, .. } => {
                name == "byte" && matches!(self.types[recv.id], Type::Bytes | Type::Str)
            }
            _ => false,
        }
    }

    /// `num_want` for the items of the List literal, or the values of the Map
    /// literal, about to be checked.
    fn item_number(&mut self) -> Option<Type> {
        match self.num_want.take() {
            Some(Type::List(x) | Type::Map(_, x)) => self.number_in(&x),
            _ => None,
        }
    }

    /// `e` is a whole-number literal that is exactly a Float (up to 2^53):
    /// it becomes one (`half(3)`, `r * 2`). Only literals: a variable needs
    /// `.to_float()`, so BinX never converts a value silently.
    fn lit_as_float(&mut self, e: &Expr) -> bool {
        match e.kind {
            ExprKind::Int(v) if v.unsigned_abs() <= 1 << 53 && self.types[e.id] == Type::Int => {
                self.types[e.id] = Type::Float;
                self.float_lits.push(e.id);
                true
            }
            _ => false,
        }
    }

    /// `e` is a text literal where the enum `eid` is expected, and it's the
    /// text of one of its cases: it becomes that case. Only literals: a text
    /// that arrives while the program runs needs `Status.from(text)`.
    fn lit_as_case(&mut self, e: &Expr, eid: usize) -> bool {
        let ExprKind::Str(text) = &e.kind else {
            return false;
        };
        let Some(sid) = self.case_with_text(eid, text) else {
            return false;
        };
        let key = qualify(&self.enums[eid].module, bare(&self.structs[sid].name));
        self.types[e.id] = Type::Enum(eid);
        self.callees[e.id] = Some(Callee::Ctor(sid));
        self.text_cases.insert(e.id, key);
        true
    }

    /// `e` is a list of literals compared with a `want`, a list of Decimals,
    /// Floats or an enum: `prices == [1.5, 2]`, `steps == ["paid"]`. When each
    /// item is one of those, so is the list.
    fn list_as(&mut self, e: &Expr, want: &Type) -> bool {
        let (ExprKind::List(items), Type::List(of)) = (&e.kind, want) else {
            return false;
        };
        if self.types[e.id] == *want || !items.iter().all(|x| self.is_one(x, of)) {
            return false;
        }
        for x in items {
            match **of {
                Type::Decimal => self.lit_as_decimal(x),
                Type::Float => self.lit_as_float(x),
                Type::Enum(eid) => self.lit_as_case(x, eid),
                _ => false,
            };
        }
        self.types[e.id] = want.clone();
        true
    }

    /// Can the literal `e` be a `want`?
    fn is_one(&self, e: &Expr, want: &Type) -> bool {
        match (&e.kind, want) {
            (ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::BigInt, Type::Decimal) => true,
            (ExprKind::Int(v), Type::Float) => v.unsigned_abs() <= 1 << 53,
            (ExprKind::Str(text), Type::Enum(eid)) => self.case_with_text(*eid, text).is_some(),
            _ => false,
        }
    }

    /// The enum in a `Status?`.
    fn optional_enum(&self, t: &Type) -> Option<usize> {
        match t {
            Type::Opt(x) => match **x {
                Type::Enum(eid) => Some(eid),
                _ => None,
            },
            _ => None,
        }
    }

    /// The case of `eid` whose text is `text`.
    fn case_with_text(&self, eid: usize, text: &str) -> Option<usize> {
        let en = &self.enums[eid];
        let at = en.texts.iter().position(|t| t == text)?;
        Some(en.cases[at])
    }

    /// `replies.Nil`, in a function where `replies` is a variable, and the
    /// file replies.bx is imported too: what to do about it.
    fn hides_a_file(&self, e: &Expr) -> Option<String> {
        let ExprKind::Var(name) = &e.kind else {
            return None;
        };
        let files = self.imports.get(&self.module)?;
        files.contains(name).then(|| {
            format!("`{name}` is the variable here, not the file: give the variable another name")
        })
    }

    /// The help for "this value might be none" on `e`: a value read from a
    /// Map (`m[k].x = 1`, `m[k].push(x)`) gets how to change it instead.
    fn none_help(&self, e: &Expr, default: &str) -> String {
        match &e.kind {
            ExprKind::Index { base, .. } if matches!(self.types[base.id], Type::Map(..)) => {
                "reading a Map gives an optional, so a value inside a Map can't be changed in place: \
                 read it, change the copy, then store it back: `var v = m[k] ?? default`, change `v`, `m[k] = v`"
                    .to_string()
            }
            _ => default.to_string(),
        }
    }

    /// `e` is a number literal where a Decimal is expected (`price * 2`,
    /// `total + 0.05`): it becomes a Decimal, read exactly from its text.
    /// Only literals, and calculations of nothing else (`0.1 + 0.2`): a
    /// variable needs `.to_decimal()`.
    fn lit_as_decimal(&mut self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::BigInt
                if matches!(self.types[e.id], Type::Int | Type::Float) =>
            {
                self.types[e.id] = Type::Decimal;
                self.float_lits.retain(|&id| id != e.id);
                self.dec_lits.push(e.id);
                true
            }
            // Whole numbers stay as they are: `1 / 4` is 0, not 0.25.
            ExprKind::Unary(UnOp::Neg, x) if self.types[e.id] == Type::Float && of_literals(e) => {
                self.lit_as_decimal(x);
                self.types[e.id] = Type::Decimal;
                true
            }
            ExprKind::Binary(_, l, r) if self.types[e.id] == Type::Float && of_literals(e) => {
                self.lit_as_decimal(l);
                self.lit_as_decimal(r);
                self.types[e.id] = Type::Decimal;
                true
            }
            _ => false,
        }
    }

    /// The literal `e` as a `want`, or the one at the end of each branch:
    /// `price * (member ? 0.25 : 1)`. (When one of them can't be, the
    /// calculation is an error, so what the others became doesn't matter.)
    fn lits_as(&mut self, e: &Expr, want: &Type) -> bool {
        let ends: Vec<&Block> = match &e.kind {
            ExprKind::If { then, els, .. } => match els {
                Some(els) => vec![then, els],
                None => return false,
            },
            ExprKind::Match { arms, .. } => arms.iter().map(|a| &a.body).collect(),
            _ => {
                return match want {
                    Type::Decimal => self.lit_as_decimal(e),
                    Type::Float => self.lit_as_float(e),
                    Type::Enum(eid) => self.lit_as_case(e, *eid),
                    _ => false,
                }
            }
        };
        for b in ends {
            match tail_of(b) {
                // (`some(n) -> n  none -> return 0`: that one gives nothing.)
                Some(x) if self.types[x.id] == Type::Never || self.types[x.id] == *want => {}
                Some(x) => {
                    if !self.lits_as(x, want) {
                        return false;
                    }
                }
                None => {}
            }
        }
        self.types[e.id] = want.clone();
        true
    }

    fn expr(&mut self, e: &Expr, need_value: bool) -> R<Type> {
        let allow = std::mem::take(&mut self.allow_result);
        // `let r: Int! = if a { f() } else { g() }`: what is kept is the value
        // of a branch, so its failure stays in `r` too.
        if allow {
            branch_tails(e, &mut self.fn_tails);
        }
        let num = match &e.kind {
            // These read `num_want` themselves, for the values inside them.
            ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Catch { .. }
            | ExprKind::List(_)
            | ExprKind::Map(_) => None,
            ExprKind::Method { recv, name, .. }
                if name == "filled"
                    && matches!(&recv.kind, ExprKind::Var(m) if m == "List" && self.lookup(m).is_none()) =>
            {
                None
            }
            _ => self.num_want.take(),
        };
        let mut t = self.expr_inner(e, need_value)?;
        if std::mem::take(&mut self.ends_missing) {
            self.asked.ends.insert(e.id);
        }
        if let Some(num) = num {
            self.types[e.id] = t.clone();
            let read = match num {
                Type::Decimal => self.lit_as_decimal(e),
                Type::Float => self.lit_as_float(e),
                Type::Enum(eid) => match &e.kind {
                    ExprKind::Str(text) if !self.lit_as_case(e, eid) => {
                        return Err(self.no_such_text(eid, text, e.span));
                    }
                    ExprKind::Str(_) => true,
                    _ => false,
                },
                _ => false,
            };
            if read {
                t = num;
            }
        }
        // In a function that can fail, a failure nobody handles here
        // passes up by itself: no `?` on every line.
        // What the function returns stays a result: the same type is
        // returned as it is, and another is a type error worth showing.
        let mut returned_as_is = self.fn_tails.contains(&e.id);
        // A `FileCache!` returned as a `Cache!`: the value goes in alone.
        if let (true, Some(&(eid, true))) = (returned_as_is, self.into.get(&e.id)) {
            let inner = self.result_of(&t).cloned();
            let held = inner.map(|t| if let Type::Opt(x) = t { *x } else { t });
            returned_as_is = !held.is_some_and(|t| self.has_interface(&t, eid));
        }
        if !allow && !returned_as_is && self.result_of(&self.ret).is_some() {
            if let Some(inner) = self.result_of(&t).cloned() {
                self.auto_try.push(e.id);
                t = inner;
            }
        }
        let t = self.in_interface(e, t);
        self.types[e.id] = t.clone();
        Ok(t)
    }

    /// The left of `l ?? r` when it gives a `T?!`: its type once the failure
    /// has passed up, `T?`. An error where nothing can pass up.
    fn only_missing(&mut self, l: &Expr, r: &Expr, lt: &Type) -> R<Type> {
        let inner = self.result_of(lt).cloned().expect("a result");
        let call = call_text(l);
        if self.result_of(&self.ret).is_none() {
            return Err(Diag::new(
                format!("`{call}` can fail, and `??` is only for a value that isn't there"),
                l.span,
            )
            .help(format!(
                "let the failure pass up: {}; or, to go on without the value when it fails, `({call} catch _ {{ none }}) ?? ...` (`catch e` names the failure, to look at it)",
                match &self.ret {
                    Type::Unit => "write `-> !` before this function's `{`".to_string(),
                    t => format!("this function then gives `{}!`, not `{0}`", self.tn(t)),
                }
            )));
        }
        if matches!(r.kind, ExprKind::None) {
            return Err(Diag::new(
                format!("`?? none` changes nothing: `{call}` gives none by itself when there is no value"),
                r.span,
            )
            .help(format!(
                "take `?? none` away, and a failure passes up; to go on without the value when it fails: `{call} catch _ {{ none }}`"
            )));
        }
        self.auto_try.push(l.id);
        self.types[l.id] = inner.clone();
        Ok(inner)
    }

    /// Checks `e` keeping its result type (`T!`): the caller handles it.
    fn expr_result(&mut self, e: &Expr, need_value: bool) -> R<Type> {
        self.allow_result = true;
        self.expr(e, need_value)
    }

    fn expr_inner(&mut self, e: &Expr, need_value: bool) -> R<Type> {
        Ok(match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Decimal(_) => Type::Decimal,
            ExprKind::BigInt => {
                self.big_ints.push((e.id, e.span));
                Type::Int
            }
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Str(text) => {
                for name in crate::quotes::names(text) {
                    if self.lookup_quiet(name).is_some() {
                        self.braces.push((e.span, name.to_string()));
                    }
                }
                Type::Str
            }
            ExprKind::None => Type::Opt(Box::new(Type::Never)),
            ExprKind::Var(name) => match self.lookup(name) {
                Some(l) => l.ty.clone(),
                None => {
                    // A constant of this file (consts.rs).
                    if self.consts.contains(&(self.module.clone(), name.clone())) {
                        self.const_uses.push(e.id);
                        return Ok(
                            self.sigs[&qualify(&self.module, &crate::consts::hidden(name))]
                                .ret
                                .clone(),
                        );
                    }
                    let key = qualify(&self.module, name);
                    if self.sigs.contains_key(&key) {
                        return self.fn_value(e, &key, name);
                    }
                    if self.templates.funcs.contains_key(&key) {
                        return self.generic_value(e, &key, name);
                    }
                    if let Some(&sid) = self.case_ids.get(&key) {
                        return self.case_value(e, sid, name);
                    }
                    if self.templates.cases.contains_key(&key) {
                        let copy = self.copy_for(e, &key, name, e.span, None, &[])?;
                        return self.case_value(e, self.case_ids[&copy], name);
                    }
                    let locals: Vec<String> =
                        self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
                    if let Some(files) = self.quiet.get(&self.module) {
                        let mut its = files.iter().filter(|(n, _)| n == name);
                        if let Some((_, line)) = its.next() {
                            let why = match its.next() {
                                Some(_) => "two files here have that name",
                                None => "it's also the name of something else here",
                            };
                            return Err(Diag::new(
                                format!("`{name}` could mean more than one thing here"),
                                e.span,
                            )
                            .help(format!(
                                "{why}. To use one with its name, import it by another, without braces: `{line}`"
                            )));
                        }
                    }
                    if crate::stdlib::STD.iter().any(|(m, _)| *m == name) {
                        return Err(
                            Diag::new(format!("module `{name}` is not imported"), e.span)
                                .help(format!("add `import {name}` at the top of the file")),
                        );
                    }
                    // In a type, a function without `self` that uses it.
                    if let ("self", Some(_)) = (name.as_str(), &self.method_owner) {
                        let f = self
                            .fn_name
                            .rsplit(['$', '.'])
                            .next()
                            .unwrap_or(&self.fn_name);
                        return Err(Diag::new(format!("`{f}` has no `self`"), e.span).help(format!(
                            "to use the value it's called on, give it `self` first: `fn {f}(self)`; without it, `{f}` is a function of the type"
                        )));
                    }
                    if FAILURE_KINDS.contains(&name.as_str()) {
                        return Err(Diag::new(
                            format!("`{name}` is a kind of failure: look at it with `match`"),
                            e.span,
                        )
                        .help(format!("`match e.kind {{ {name} -> ...  _ -> ... }}`, or handle only that kind where it happens: `find(id) catch {name} {{ ... }}`")));
                    }
                    let known = match name.as_str() {
                        "True" => Some("BinX writes `true` in lowercase"),
                        "False" => Some("BinX writes `false` in lowercase"),
                        "undefined" | "nil" | "None" | "NULL" | "Null" => {
                            Some("a missing value is `none`, and only optional types (like `String?`) can hold it")
                        }
                        "_" => Some("`_` throws a value away, so it can't be read: give it a name, like `let result = ...`"),
                        "this" | "self" => Some("only a method has `self` (and there's no `this`): write `fn describe(self) -> String { ... }` inside `type City { ... }`, and call it as `city.describe()`"),
                        _ => None,
                    };
                    if let Some(help) = known {
                        return Err(
                            Diag::new(format!("`{name}` is not a BinX name"), e.span).help(help)
                        );
                    }
                    // `Paid`, a case of an enum of another file.
                    let mut cases = self.enums.iter().filter_map(|e| {
                        let its = |&&s: &&usize| bare(&self.structs[s].name) == name;
                        e.cases.iter().find(its)?;
                        self.case_here(&e.module, name)
                    });
                    let close = did_you_mean(name, locals.iter().map(String::as_str));
                    let help = match (cases.next(), close) {
                        (Some(case), _) => format!("write `{case}`"),
                        (None, Some(close)) => format!("did you mean `{close}`?"),
                        (None, None) => {
                            let own = format!("declare it before using it: `let {name} = ...`");
                            match crate::official::how_to_get(name) {
                                Some(get) => format!("{own}; or, if you mean the official package, `import {name}` at the top of the file ({get} brings it)"),
                                None => own,
                            }
                        }
                    };
                    return Err(Diag::new(format!("`{name}` is not declared"), e.span).help(help));
                }
            },
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        let mut t = self
                            .expr(x, true)
                            .map_err(|d| path_in_quotes(parts, x, d))?;
                        // A copied literal reads as its original did:
                        // `assert_eq(price, 100.00)` says "expected 100.00".
                        let twin = self.twins.get(&x.id).copied();
                        if let Some(orig) = twin {
                            match self.types[orig] {
                                Type::Decimal => {
                                    self.lit_as_decimal(x);
                                }
                                Type::Float if t == Type::Int => {
                                    self.lit_as_float(x);
                                }
                                Type::Enum(eid) if t == Type::Str => {
                                    self.lit_as_case(x, eid);
                                }
                                Type::List(_) => {
                                    let want = self.types[orig].clone();
                                    self.list_as(x, &want);
                                }
                                _ => {}
                            }
                            t = self.types[x.id].clone();
                        }
                        // Its text (enums.rs); `assert_eq` shows its name.
                        if let (None, true, Type::Enum(eid)) = (twin, self.has_text(&t), &t) {
                            self.enum_texts.insert(x.id, *eid);
                            continue;
                        }
                        // `assert_eq` shows a list or a type as `dump` does.
                        if twin.is_none() && t.shown_whole() {
                            let forgot = self.uncalled(x).or_else(|| match &t {
                                Type::Enum(eid) => self.no_text_help(*eid),
                                _ => None,
                            });
                            let help = if let Some(help) = &forgot {
                                help
                            } else if t == Type::Bytes {
                                "Bytes may not be text: show them as hex with `{b.hex()}`, or as text with `{b.to_string_lossy()}`"
                            } else {
                                "only numbers, Bool and String values can go inside text; for a List of String: `{names.join(\", \")}`; for your own type, one field at a time: `{user.name}`"
                            };
                            return Err(Diag::new(
                                format!("cannot put {} into a string", self.tn(&t)),
                                x.span,
                            )
                            .help(help));
                        }
                    }
                }
                Type::Str
            }
            ExprKind::Map(entries) => {
                let num = self.item_number();
                let wanted = match self.literal_want.take() {
                    Some(Type::Map(_, v)) => Some(*v),
                    _ => None,
                };
                let (mut keys, mut vals) = (Vec::new(), Vec::new());
                for (k, v) in entries {
                    keys.push((self.expr(k, true)?, Some(k.id)));
                    self.num_want = num.clone();
                    self.literal_want = wanted.as_ref().and_then(|w| self.literal_in(v, w));
                    let vt = self.expr(v, true)?;
                    let vt = self.literal_as(v, vt, &wanted);
                    if vt == Type::Unit {
                        return Err(Diag::new("this produces no value to put in a Map", v.span).help("this function gives no result: declare one in its signature (`fn name() -> Int`), or put another value here"));
                    }
                    vals.push((vt, Some(v.id)));
                }
                if vals.iter().any(|(t, _)| *t == Type::Decimal) {
                    for ((_, v), b) in entries.iter().zip(vals.iter_mut()) {
                        if self.lit_as_decimal(v) {
                            b.0 = Type::Decimal;
                        }
                    }
                } else if vals.iter().any(|(t, _)| *t == Type::Float) {
                    for ((_, v), b) in entries.iter().zip(vals.iter_mut()) {
                        if b.0 == Type::Int && self.lit_as_float(v) {
                            b.0 = Type::Float;
                        }
                    }
                }
                let kt = self.join(&keys, e.span, "the keys of this Map")?;
                let vt = self.join(&vals, e.span, "the values of this Map")?;
                if !matches!(kt, Type::Int | Type::Str | Type::Never) {
                    return Err(Diag::new(
                        format!("a Map key can't be {}", self.tn(&kt)),
                        entries[0].0.span,
                    )
                    .help(match self.has_text(&kt) {
                        true => {
                            "Map keys are Int or String: use the enum's text, like `Paid.text()`"
                        }
                        false => "Map keys are Int or String",
                    }));
                }
                if matches!(vt, Type::Opt(_)) {
                    return Err(Diag::new("a Map can't hold optional values", e.span).help(
                        "leave the key out instead: reading a missing key already gives none",
                    ));
                }
                Type::Map(Box::new(kt), Box::new(vt))
            }
            ExprKind::List(items) => {
                let mut branches = Vec::new();
                let item_want = self.item_want.take();
                let num = self.item_number();
                let wanted = match self.literal_want.take() {
                    Some(Type::List(x)) => Some(*x),
                    _ => None,
                };
                // Those that know what a `T` is go first, and tell the others:
                // `[label("Hello"), button("Save", Save)]`.
                let waits: Vec<bool> = items
                    .iter()
                    .map(|x| !self.copy_want.contains_key(&x.id) && self.unsettled(x))
                    .collect();
                let mut order: Vec<usize> = (0..items.len()).collect();
                order.sort_by_key(|&i| waits[i]);
                for &i in &order {
                    let it = &items[i];
                    if let (true, Some((t, _))) = (waits[i], branches.first()) {
                        let t: &Type = t;
                        self.want_copy(it, &t.clone());
                    }
                    self.num_want = num.clone();
                    if matches!(it.kind, ExprKind::Closure { .. }) {
                        self.closure_want = item_want.clone();
                    }
                    self.literal_want = wanted.as_ref().and_then(|w| self.literal_in(it, w));
                    let t = self.expr(it, true)?;
                    let mut t = self.literal_as(it, t, &wanted);
                    // One that can't fail, among functions that may.
                    if let Some(want) = &item_want {
                        if self.fits_function(it, &t, want) {
                            t = want.clone();
                        }
                    }
                    if t == Type::Unit {
                        return Err(Diag::new(
                            "this produces no value to put in a list",
                            it.span,
                        ).help("this function gives no result: declare one in its signature (`fn name() -> Int`), or put another value here"));
                    }
                    branches.push((t, Some(it.id)));
                }
                if waits.contains(&true) {
                    let mut placed: Vec<_> = order.into_iter().zip(branches).collect();
                    placed.sort_by_key(|(i, _)| *i);
                    branches = placed.into_iter().map(|(_, b)| b).collect();
                }
                let each: Vec<Option<&Expr>> = items.iter().map(Some).collect();
                self.numbers_agree(&each, &mut branches);
                // Where a List[Byte] goes: `[72, 105]`.
                if num == Some(Type::Byte) && branches.iter().all(|(t, _)| *t == Type::Int) {
                    for it in items {
                        self.fits_byte(it)?;
                    }
                    return Ok(Type::List(Box::new(Type::Byte)));
                }
                let elem = self.join(&branches, e.span, "the items of this list")?;
                Type::List(Box::new(elem))
            }
            ExprKind::Unary(op, inner) => match op {
                UnOp::Neg => {
                    let t = self.expr(inner, true)?;
                    if matches!(t, Type::Float | Type::Decimal) {
                        t
                    } else {
                        self.fits(inner, t, &Type::Int, "the operand of `-`")?;
                        Type::Int
                    }
                }
                UnOp::Not => {
                    self.coerce(inner, &Type::Bool, "the operand of `not`")?;
                    Type::Bool
                }
                UnOp::BitNot => {
                    let t = self.expr(inner, true)?;
                    if t == Type::Bool {
                        return Err(Diag::new("`~` flips the bits of an Int", e.span)
                            .help("to negate a Bool, write `not`: `not done`"));
                    }
                    self.fits(inner, t, &Type::Int, "the operand of `~`")?;
                    Type::Int
                }
                UnOp::Case => {
                    self.expr(inner, true)?;
                    Type::Int
                }
            },
            ExprKind::Binary(op, l, r) => {
                let mut lt = self.expr(l, true)?;
                let mut rt = self.expr(r, true)?;
                let bits = matches!(
                    op,
                    BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
                );
                if bits {
                    // Bit operators take Ints only: no literal turns into a Float.
                } else if lt == Type::Decimal && rt != Type::Decimal && self.lits_as(r, &lt) {
                    rt = Type::Decimal;
                } else if rt == Type::Decimal && lt != Type::Decimal && self.lits_as(l, &rt) {
                    lt = Type::Decimal;
                } else if lt == Type::Float && rt == Type::Int && self.lits_as(r, &lt) {
                    rt = Type::Float;
                } else if rt == Type::Float && lt == Type::Int && self.lits_as(l, &rt) {
                    lt = Type::Float;
                } else if let (BinOp::Eq | BinOp::Ne, Type::Enum(_), Type::Str) = (op, &lt, &rt) {
                    // `order.status == "paid"`
                    if self.lits_as(r, &lt) {
                        rt = lt.clone();
                    }
                } else if let (BinOp::Eq | BinOp::Ne, Type::Str, Type::Enum(_)) = (op, &lt, &rt) {
                    if self.lits_as(l, &rt) {
                        lt = rt.clone();
                    }
                } else if matches!(op, BinOp::Eq | BinOp::Ne) && self.list_as(r, &lt) {
                    rt = lt.clone();
                } else if matches!(op, BinOp::Eq | BinOp::Ne) && self.list_as(l, &rt) {
                    lt = rt.clone();
                } else if matches!(op, BinOp::Eq | BinOp::Ne) && lt != rt {
                    // `words == []`: an empty list or Map is of the other's type.
                    if contains_never(&rt) && compat(&rt, &lt) == Some(false) {
                        rt = lt.clone();
                    } else if contains_never(&lt) && compat(&lt, &rt) == Some(false) {
                        lt = rt.clone();
                    }
                }
                // `assert_eq(find(7), none)`, `assert_eq(xs.first(), 5)`: an
                // optional and a value, or another optional.
                let optional = |t: &Type| matches!(t, Type::Opt(_));
                if self.twins.get(&e.id) == Some(&e.id)
                    && lt != rt
                    && (optional(&lt) || optional(&rt))
                {
                    let decimal = Type::Opt(Box::new(Type::Decimal));
                    let float = Type::Opt(Box::new(Type::Float));
                    if (lt == decimal && self.lit_as_decimal(r))
                        || (lt == float && self.lit_as_float(r))
                    {
                        rt = lt.clone();
                        self.wrap[r.id] = true;
                    } else if let Some(eid) = self.optional_enum(&lt).filter(|_| rt == Type::Str) {
                        if self.lit_as_case(r, eid) {
                            rt = lt.clone();
                            self.wrap[r.id] = true;
                        }
                    } else if optional(&lt) && compat(&rt, &lt).is_some() {
                        self.fits(r, rt, &lt, "what was expected")?;
                        rt = lt.clone();
                    } else if optional(&rt) && compat(&lt, &rt).is_some() {
                        self.fits(l, lt, &rt, "what it got")?;
                        lt = rt.clone();
                    }
                }
                let num = |t: &Type| matches!(t, Type::Int | Type::Float | Type::Decimal);
                let both =
                    |t: Type| compat(&lt, &t) == Some(false) && compat(&rt, &t) == Some(false);
                let (a, b) = (self.tn(&lt), self.tn(&rt));
                let bad = Diag::new(
                    if self.twins.get(&e.id) == Some(&e.id) {
                        format!("`assert_eq` cannot compare {a} and {b}")
                    } else {
                        format!("`{}` cannot be used with {a} and {b}", op.symbol())
                    },
                    e.span,
                );
                if let Some(help) = self.uncalled(l).or_else(|| self.uncalled(r)) {
                    return Err(bad.help(help));
                }
                match op {
                    BinOp::WrapAdd | BinOp::WrapSub | BinOp::WrapMul => {
                        if !both(Type::Int) {
                            let plain = &op.symbol()[..1];
                            return Err(bad.help(format!(
                                "`{}` wraps around on overflow, which only Int values do: for other numbers write `{plain}`",
                                op.symbol()
                            )));
                        }
                        Type::Int
                    }
                    BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                        if !both(Type::Int) {
                            return Err(if both(Type::Bool) && matches!(op, BinOp::BitAnd | BinOp::BitOr) {
                                let w = if *op == BinOp::BitAnd { "and" } else { "or" };
                                bad.help(format!("for Bool values, write `{w}`: `a {w} b`"))
                            } else {
                                bad.help("bit operators work on Int values")
                            });
                        }
                        if let (BinOp::Shl | BinOp::Shr, ExprKind::Int(k)) = (op, &r.kind) {
                            if !(0..=63).contains(k) {
                                return Err(Diag::new(
                                    format!("shifting by {k} is out of range"),
                                    r.span,
                                )
                                .help("an Int has 64 bits: shift by 0 to 63"));
                            }
                        }
                        Type::Int
                    }
                    BinOp::Add if both(Type::Str) => Type::Str,
                    BinOp::Add if both(Type::Bytes) => Type::Bytes,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div if both(Type::Float) => Type::Float,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div if both(Type::Decimal) => Type::Decimal,
                    BinOp::Rem if both(Type::Float) => {
                        return Err(bad.help("`%` works on Int values; for Float use `x - (x / y).trunc() * y`"))
                    }
                    BinOp::Rem if both(Type::Decimal) => {
                        return Err(bad.help("`%` works on Int values; for Decimal use `x - (x / y).trunc(0) * y`"))
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
                        if num(&lt) && num(&rt) && lt != rt && (lt == Type::Decimal || rt == Type::Decimal) =>
                    {
                        return Err(bad.help(
                            "BinX never mixes Decimal with Int or Float silently: convert one side, e.g. `n.to_decimal()` or `price.to_float()`",
                        ))
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                        if (lt == Type::Float && rt == Type::Int) || (lt == Type::Int && rt == Type::Float) =>
                    {
                        return Err(bad.help(
                            "BinX never mixes Int and Float silently: convert one side, e.g. `n.to_float()` or `x.round().to_int()`",
                        ))
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if !both(Type::Int) {
                            return Err(if *op == BinOp::Add && (lt == Type::Bytes || rt == Type::Bytes) {
                                bad.help("Bytes join only with Bytes: turn text into Bytes with `s.to_bytes()`, or Bytes into text with `b.to_string()`")
                            } else if *op == BinOp::Add && (lt == Type::Str || rt == Type::Str) {
                                bad.help("to combine text with other values, use interpolation: \"total: {n}\"")
                            } else if *op == BinOp::Add && matches!(lt, Type::List(_)) && matches!(rt, Type::List(_)) {
                                bad.help("lists don't join with `+`: `all.append(more)` puts one at the end of the other, with `all` a `var`")
                            } else if matches!(lt, Type::Opt(_)) || matches!(rt, Type::Opt(_)) {
                                bad.help("an optional might be none: unwrap it with `match` or `??` first")
                            } else {
                                bad.help("arithmetic works on Int values; BinX never converts types implicitly")
                            });
                        }
                        Type::Int
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if ![Type::Int, Type::Float, Type::Decimal, Type::Str, Type::Bytes].into_iter().any(&both) {
                            return Err(bad.help("ordering comparisons work on two numbers of the same type, two Strings or two Bytes"));
                        }
                        Type::Bool
                    }
                    BinOp::Eq | BinOp::Ne => {
                        let ok = [Type::Int, Type::Float, Type::Decimal, Type::Bool, Type::Str, Type::Bytes].into_iter().any(&both);
                        // Types, enums, lists and Maps: field by field, item
                        // by item (`lists::lower` writes the function).
                        let deep = lt == rt
                            && (matches!(lt, Type::Struct(_) | Type::Enum(_) | Type::List(_) | Type::Map(..))
                                || matches!(lt, Type::Opt(_)) && self.twins.get(&e.id) == Some(&e.id));
                        if deep {
                            if matches!(lt, Type::Opt(_)) && contains_never(&lt) {
                                return Err(bad.help("both sides are `none`, and nothing says what they would hold: compare with a value that has a type"));
                            }
                            if contains_never(&lt) {
                                return Err(bad.help("both sides are empty, and nothing says what they would hold: compare with a list or a Map that has a type"));
                            }
                            if let Some(inside) = self.no_equality(&lt, &mut HashSet::new()) {
                                let what = self.tn(&inside);
                                return Err(bad.help(if inside == lt {
                                    format!("values of type {what} can't be compared: use `match`")
                                } else {
                                    format!("{} holds a value of type {what}, which can't be compared: compare the fields you need", self.tn(&lt))
                                }));
                            }
                            self.deep_eqs.insert(e.id, lt.clone());
                        }
                        if !ok && !deep {
                            return Err(if lt == rt || (matches!(lt, Type::Opt(_)) && matches!(rt, Type::Opt(_))) {
                                bad.help("an optional isn't compared with `==`: use `match`, or give it a default first (`(a ?? 0) == (b ?? 0)`)")
                            } else if let (Type::Enum(_), Type::Str) | (Type::Str, Type::Enum(_)) = (&lt, &rt) {
                                let (side, text) = if lt == Type::Str { (r, l) } else { (l, r) };
                                let (t, x) = (if lt == Type::Str { &rt } else { &lt }, short_text(side).unwrap_or_else(|| "x".into()));
                                match (t, &text.kind) {
                                    (Type::Enum(eid), ExprKind::Str(s)) if self.has_text(t) => {
                                        self.no_such_text(*eid, s, text.span)
                                    }
                                    _ if self.has_text(t) => bad.help(format!("compare its text: `{x}.text()`")),
                                    _ => bad.help("an enum is compared with one of its cases, or read with `match`"),
                                }
                            } else {
                                bad.help("only values of the same type can be compared; `\"1\" == 1` is always an error in BinX")
                            });
                        }
                        Type::Bool
                    }
                    BinOp::And | BinOp::Or => {
                        if !both(Type::Bool) {
                            return Err(bad.help("`and` / `or` work on Bool values"));
                        }
                        Type::Bool
                    }
                }
            }
            ExprKind::Closure {
                params, ret, body, ..
            } => return self.closure(e, params, ret.as_ref(), body),
            ExprKind::CodeAddr(name) => {
                let sig = &self.sigs[&qualify(&self.module, name)];
                self.fnrefs[e.id] = Some(sig.sym.clone());
                Type::Int
            }
            ExprKind::AsFunc(inner, t) => {
                self.expr(inner, true)?;
                self.resolve(t)?
            }
            ExprKind::Spawn(call) => {
                self.expr_result(call, true)?;
                self.spawns_held(call);
                match &self.callees[call.id] {
                    Some(Callee::Func { ext: false, .. }) => Type::Proc,
                    None if self.asked.held.contains_key(&call.id) => Type::Proc,
                    None if self.asked.held.contains_key(&call.id) => Type::Proc,
                    _ => return Err(Diag::new(
                        "only your own functions can be spawned",
                        call.span,
                    )
                    .help(
                        "write a function for the process to run, then `spawn that_function(args)`",
                    )),
                }
            }
            ExprKind::Catch {
                value,
                kind,
                bind,
                body,
            } => {
                let num = self.num_want.take();
                let vt = self.expr_result(value, true)?;
                let Some(inner) = self.result_of(&vt).cloned() else {
                    let d = Diag::new(
                        format!(
                            "`catch` handles a failure, but this can't fail: it is {}",
                            self.tn(&vt)
                        ),
                        value.span,
                    );
                    return Err(match vt {
                        Type::Opt(_) => d.help("this is an optional: give a default with `??`, or handle none with `match`"),
                        _ => d.help("`catch` goes after something that can fail (`T!`), like `fs.read(path) catch e { ... }`"),
                    });
                };
                // (Several in a row are one, with a `match` on the kind.)
                let (each, passes_up) = match bind {
                    Some((n, _)) if n.starts_with(CAUGHT) => kinds_caught(body),
                    _ => (kind.iter().cloned().collect(), kind.is_some()),
                };
                for (i, (k, ks)) in each.iter().enumerate() {
                    if each[..i].iter().any(|(other, _)| other == k) {
                        return Err(Diag::new(
                            format!("another `catch` before this one handles `{k}` already"),
                            *ks,
                        )
                        .help("remove one of them"));
                    }
                    if !FAILURE_KINDS.contains(&k.as_str()) {
                        let d = Diag::new(format!("`{k}` is not a kind of failure"), *ks);
                        return Err(match did_you_mean(k, FAILURE_KINDS.iter().copied()) {
                            Some(close) => d.help(format!("did you mean `{close}`?")),
                            None => d.help(format!("the kinds are: {}", FAILURE_KINDS.join(", "))),
                        });
                    }
                    if passes_up && self.result_of(&self.ret).is_none() {
                        let d = Diag::new(
                            format!("`catch {k}` passes other kinds of failure on to the caller, but `{}` doesn't return a result", self.fn_name),
                            *ks,
                        );
                        return Err(if self.ret == Type::Unit {
                            d.help(format!("handle every kind here with `catch e {{ ... }}`, or make `{}` return one: `-> !`", self.fn_name))
                        } else {
                            d.help(format!("handle every kind here with `catch e {{ ... }}`, or make `{}` return `{}!`", self.fn_name, self.tn(&self.ret)))
                        });
                    }
                }
                self.scopes.push(HashMap::new());
                if let Some((b, bs)) = bind {
                    self.declare(b, *bs, Type::Struct(self.error_sid), false)?;
                }
                let unit = inner == Type::Unit;
                // `price(id) catch _ { 0.5 }`: a Decimal, like the price.
                self.num_want = num.or_else(|| self.number_in(&inner));
                let mut bt = self.block(body, need_value && !unit)?;
                self.end_scope();
                // `rule(1) catch twice`, which can't fail where one that may is wanted.
                if let Some(x) = tail_of(body).filter(|_| matches!(bt, Type::Func(..))) {
                    bt = self.settled(x, bt, &inner);
                }
                self.catches.push((e.id, unit));
                if unit && !matches!(bt, Type::Unit | Type::Never) {
                    let last = body.last().map_or(e.span, |s| s.span);
                    return Err(Diag::new(
                        format!("this can't give a value: what `catch` handles gives none, but this is {}", self.tn(&bt)),
                        last,
                    )
                    .help("after something that gives nothing (`-> !`), a `catch` only does something, like logging the error"));
                }
                if !need_value || unit {
                    return Ok(Type::Unit);
                }
                self.join(
                    &[(inner, Some(value.id)), (bt, tail_id(body))],
                    e.span,
                    "the value and its `catch`",
                )?
            }
            ExprKind::Try(x) => {
                let xt = self.expr_result(x, true)?;
                let Some(inner) = self.result_of(&xt).cloned() else {
                    let d = Diag::new(
                        format!(
                            "`?` needs a result (`T!`) on its left, but this is {}",
                            self.tn(&xt)
                        ),
                        e.span,
                    );
                    return Err(match xt {
                        Type::Opt(_) => d.help("this is an optional: give a default with `??`, or handle none with `match`"),
                        _ => d.help("`?` goes after something that can fail, like `fs.read(path)?`"),
                    });
                };
                if self.result_of(&self.ret).is_none() {
                    let d = Diag::new(
                        format!("`?` passes the error on to the caller, but `{}` doesn't return a result", self.fn_name),
                        e.span,
                    );
                    let call = match &e.kind {
                        ExprKind::Try(inner) => call_text(inner),
                        _ => "...".into(),
                    };
                    return Err(if self.fn_name == "main" {
                        d.help(format!("change `fn main() {{` to `fn main() -> ! {{`, so a failure stops the program with its message; or handle it here: `{call} catch e {{ print(e.message) }}`"))
                    } else {
                        d.help(format!(
                            "change the first line to `{}`, so the failure goes to the caller; or handle it here: `{call} catch e {{ ... }}`",
                            self.with_failure_head()
                        ))
                    });
                }
                inner
            }
            ExprKind::Elvis(l, r) => {
                // `name ?: "Anonymous"`: only text, Lists and Maps can be
                // empty. Numbers and Bools can't: 0 and false are values.
                let lt = self.expr(l, true)?;
                match &lt {
                    Type::Str | Type::Bytes | Type::List(_) | Type::Map(..) => {}
                    Type::Opt(_) => {
                        return Err(Diag::new(
                            format!("`?:` gives a default for empty text, Lists and Maps, but this is {}", self.tn(&lt)),
                            l.span,
                        )
                        .help("for a value that might be none, use `??`: `a ?? b` gives the value, or `b` when it is none"))
                    }
                    Type::Int | Type::Float | Type::Decimal | Type::Bool => {
                        return Err(Diag::new(
                            format!("`?:` gives a default for empty text, Lists and Maps, but this is {}", self.tn(&lt)),
                            l.span,
                        )
                        .help("in BinX 0 and false are real values, never \"empty\": say when to use the default, like `qty > 0 ? qty : 1`"))
                    }
                    _ => {
                        return Err(Diag::new(
                            format!("`?:` gives a default for empty text, Lists and Maps, but this is {}", self.tn(&lt)),
                            l.span,
                        )
                        .help("`a ?: b` is `a`, or `b` when `a` is \"\", [] or {}; for a value that might be none (or an error), use `??`"))
                    }
                }
                self.coerce(r, &lt, "the default after `?:`")?;
                lt
            }
            ExprKind::Coalesce(l, r) => {
                let mut lt = self.expr_result(l, true)?;
                // `find(id) ?? 0` where `find` gives a `T?!`: the default is
                // for "nothing there". The failure passes up, as from any
                // other call; it's never taken for a missing value.
                if let Some(Type::Opt(_)) = self.result_of(&lt) {
                    lt = self.only_missing(l, r, &lt)?;
                }
                let inner = match &lt {
                    Type::Opt(x) if **x != Type::Never => (**x).clone(),
                    t if self.result_of(t).is_some_and(|i| *i != Type::Unit) => {
                        self.result_of(t).unwrap().clone()
                    }
                    _ => {
                        return Err(Diag::new(
                            format!(
                                "`??` needs an optional on its left, but this is {}",
                                self.tn(&lt)
                            ),
                            l.span,
                        )
                        .help(if self.is_received(&lt) {
                            "add `.value()` first: `ch.receive_within(200).value() ?? 0` gives the default when the time is up and when the channel is closed; use `match` to tell them apart"
                        } else {
                            "`a ?? b` gives the value inside `a`, or `b` when `a` is none (or an error)"
                        }))
                    }
                };
                self.coerce(r, &inner, "the default after `??`")?;
                inner
            }
            ExprKind::Call {
                name,
                name_span,
                args,
            } => {
                // Written by interfaces.rs, for any module.
                if let Some(key) = name.strip_prefix(ABSOLUTE) {
                    let sig = self.sigs.get(key);
                    let answers = sig.filter(|s| s.method.as_ref().is_some_and(|m| m.answers));
                    let changes = answers.map(|s| s.params[0].clone());
                    let t = self.call_key(e, key, bare(key), *name_span, None, args)?;
                    if changes.is_some() {
                        self.last_changed = changes;
                    }
                    return Ok(t);
                }
                if name == CHANGED {
                    self.callees[e.id] = Some(Callee::Changed);
                    let t = self.last_changed.take();
                    return Ok(t.expect("right after the call that changed it"));
                }
                if name == "$main_failed" {
                    self.callees[e.id] = Some(Callee::MainFailed);
                    self.coerce(&args[0].value, &Type::Str, "the message")?;
                    self.coerce(&args[1].value, &Type::Int, "the exit code")?;
                    return Ok(Type::Unit);
                }
                if crate::lists::is_hidden(name) {
                    // Written by `lists::lower` only.
                    return self.call_key(e, name, name, *name_span, None, args);
                }
                if name == "$reraise" {
                    // Written by `lower_failures` only: an `Error` given
                    // back as the `err` case, to pass it up unchanged.
                    self.callees[e.id] = Some(Callee::Reraise);
                    self.coerce(&args[0].value, &Type::Struct(self.error_sid), "the error")?;
                    return Ok(Type::Enum(self.err_any));
                }
                if name == "error" && self.lookup(name).is_none() {
                    let kind = self.enums[self.failure_eid].cases[FAILED];
                    self.callees[e.id] = Some(Callee::MakeError {
                        kind,
                        fields: false,
                        kept: false,
                    });
                    if args.len() != 1 || args[0].name.is_some() {
                        return Err(Diag::new("`error` takes one message", *name_span)
                            .help("return error(\"user {id} not found\")"));
                    }
                    self.coerce(&args[0].value, &Type::Str, "the message of `error`")?;
                    return Ok(Type::Enum(self.err_any));
                }
                // `$failure$Invalid`: written by the compiler, always the
                // built-in one.
                let built_in = name.strip_prefix(crate::enums::FAILURE);
                let kind = built_in.unwrap_or(name);
                if let Some(tag) = FAILURE_KINDS.iter().position(|k| *k == kind) {
                    let key = qualify(&self.module, name);
                    if built_in.is_some()
                        || self.lookup(name).is_none()
                            && !self.sigs.contains_key(&key)
                            && !self.case_ids.contains_key(&key)
                            && !self.struct_ids.contains_key(&key)
                    {
                        let kind = self.enums[self.failure_eid].cases[tag];
                        let fields = args.len() == 2;
                        self.callees[e.id] = Some(Callee::MakeError {
                            kind,
                            fields,
                            kept: false,
                        });
                        if args.is_empty()
                            || args.len() > 2
                            || args.iter().any(|a| a.name.is_some())
                        {
                            return Err(Diag::new(
                                format!("`{name}` takes a message, and optionally the fields that are wrong"),
                                *name_span,
                            )
                            .help(format!(
                                "return {name}(\"order {{id}} not found\"), or {name}(\"check the form\", {{\"email\": \"required\"}})"
                            )));
                        }
                        self.coerce(
                            &args[0].value,
                            &Type::Str,
                            &format!("the message of `{name}`"),
                        )?;
                        if fields {
                            let map = Type::Map(Box::new(Type::Str), Box::new(Type::Str));
                            self.coerce(&args[1].value, &map, &format!("the fields of `{name}`"))?;
                        }
                        return Ok(Type::Enum(self.err_any));
                    }
                }
                if name == "panic" {
                    self.callees[e.id] = Some(Callee::Panic);
                    if args.len() != 1 || args[0].name.is_some() {
                        return Err(Diag::new("`panic` takes one message", *name_span)
                            .help("panic(\"the total can't be negative\")"));
                    }
                    self.coerce(&args[0].value, &Type::Str, "the message of `panic`")?;
                    return Ok(Type::Never);
                }
                if name == "print" {
                    self.callees[e.id] = Some(Callee::Print);
                    for a in args {
                        if let Some((_, s)) = &a.name {
                            return Err(Diag::new("`print` does not take named arguments", *s)
                                .help("pass the values in order: print(\"total: {n}\")"));
                        }
                        let t = self.expr(&a.value, true)?;
                        if let Type::Enum(eid) = t {
                            if self.has_text(&t) {
                                self.enum_texts.insert(a.value.id, eid);
                                continue;
                            }
                        }
                        if !matches!(
                            t,
                            Type::Int
                                | Type::Float
                                | Type::Decimal
                                | Type::Bool
                                | Type::Str
                                | Type::Never
                        ) {
                            let what = short_text(&a.value).unwrap_or_else(|| "...".into());
                            let help = match &t {
                                Type::Func(..) if self.uncalled(&a.value).is_some() => self.uncalled(&a.value).unwrap_or_default(),
                                Type::List(item) if **item == Type::Str => format!("to show it: `print({what}.join(\", \"))`; to look at it while debugging: `dump({what})`"),
                                Type::Struct(sid) => {
                                    let plain = |t: &Type| matches!(t, Type::Int | Type::Float | Type::Decimal | Type::Bool | Type::Str);
                                    let open = |n: &str| !n.contains('$') && self.private_fields.get(sid).is_none_or(|p| !p.iter().any(|x| x == n));
                                    match self.structs[*sid].fields.iter().find(|(n, t)| plain(t) && open(n)) {
                                        Some((field, _)) => format!("print one field: `print({what}.{field})`, or put several in a string: `print(\"{{{what}.{field}}}\")`; to see it all while debugging: `dump({what})`"),
                                        None => format!("to look at it while debugging: `dump({what})`"),
                                    }
                                }
                                Type::Enum(eid) => {
                                    let look = format!("to look at it while debugging: `dump({what})`");
                                    self.no_text_help(*eid).map_or(look.clone(), |why| format!("{why}; {look}"))
                                }
                                _ => format!("to look at it while debugging: `dump({what})`"),
                            };
                            return Err(Diag::new(
                                {
                                    let name = self.tn(&t);
                                    let an = if name.starts_with(['A', 'E', 'I', 'O']) {
                                        "an"
                                    } else {
                                        "a"
                                    };
                                    format!("{an} {name} can't be printed directly")
                                },
                                a.value.span,
                            )
                            .help(help));
                        }
                    }
                    return Ok(Type::Unit);
                }
                if name == "dump" || name == "dd" {
                    self.callees[e.id] = Some(Callee::Dump { stop: name == "dd" });
                    self.debug_calls.push(*name_span);
                    for a in args {
                        if let Some((_, s)) = &a.name {
                            return Err(Diag::new(
                                format!("`{name}` does not take named arguments"),
                                *s,
                            )
                            .help(format!("pass the values in order: {name}(user, cities)")));
                        }
                        // Any value can be dumped.
                        self.expr(&a.value, true)?;
                    }
                    // Unit even for `dd`, which stops the program: code below
                    // a temporary `dd` must not become "unreachable".
                    return Ok(Type::Unit);
                }
                if name == "channel" {
                    if args.len() > 1 || args.iter().any(|a| a.name.is_some()) {
                        return Err(Diag::new(
                            "`channel` takes at most one argument: how many messages it holds",
                            e.span,
                        )
                        .help("`channel()` has no limit; `channel(1000)` makes a sender wait while 1000 messages are waiting"));
                    }
                    if let Some(a) = args.first() {
                        self.coerce(&a.value, &Type::Int, "a channel's size")?;
                    } else {
                        self.unsized_chans.push((e.span, self.module.clone()));
                    }
                    self.callees[e.id] = Some(Callee::ChanNew(Type::Never));
                    return Ok(Type::Chan(Box::new(Type::Never)));
                }
                if name == "channel_named" {
                    self.unsized_chans.push((e.span, self.module.clone()));
                    if args.len() != 1 || args[0].name.is_some() {
                        return Err(
                            Diag::new("`channel_named` takes the channel's name", e.span).help(
                                "e.g. `let inbox: Channel[Email] = channel_named(\"mailer\")`",
                            ),
                        );
                    }
                    self.coerce(&args[0].value, &Type::Str, "the channel's name")?;
                    self.callees[e.id] = Some(Callee::ChanNamed(Type::Never));
                    self.named_chans.push((e.id, e.span));
                    return Ok(Type::Chan(Box::new(Type::Never)));
                }
                // A function stored in a variable or parameter.
                if let Some(Local {
                    ty: Type::Func(params, ret),
                    ..
                }) = self.lookup(name)
                {
                    let (params, ret) = (params.clone(), (**ret).clone());
                    // closures::lower passes the function value itself last:
                    // a closure reads what it copied from it.
                    let args = match args.last() {
                        Some(a) if a.name.as_ref().is_some_and(|(n, _)| n == "$env") => {
                            self.expr(&a.value, true)?;
                            &args[..args.len() - 1]
                        }
                        _ => &args[..],
                    };
                    self.value_args(name, &params, args, e.span)?;
                    self.callees[e.id] = Some(Callee::Indirect);
                    return Ok(ret);
                }
                if let Some(v) = self.lookup(name) {
                    if may_be_missing(&v.ty) {
                        return Err(uncallable_yet(name, *name_span));
                    }
                    return Err(Diag::new(
                        format!("`{name}` is a value, not a function"),
                        *name_span,
                    ).help("remove the `()` to use the value; if a function has this name too, the variable hides it: rename the variable"));
                }
                let key = qualify(&self.module, name);
                self.call_key(e, &key, name, *name_span, None, args)?
            }
            ExprKind::Method {
                recv,
                name,
                name_span,
                args,
            } => {
                if let Some(args) = self.json_decode_call(e) {
                    return self.json_fill(e, args);
                }
                // `List.filled(count, value)`
                if let ExprKind::Var(m) = &recv.kind {
                    if m == "List" && self.lookup(m).is_none() {
                        return self.list_filled(e, name, *name_span, args);
                    }
                    if m == "String" && self.lookup(m).is_none() {
                        return self.string_fn(e, name, *name_span, args);
                    }
                    if m == "Bytes" && self.lookup(m).is_none() {
                        return self.bytes_fn(e, name, *name_span, args);
                    }
                }
                // `module.function(...)` / `module.Type(...)`
                if let ExprKind::Var(m) = &recv.kind {
                    if let Some(target) = self.module_meant(m, recv.span) {
                        let shown = qualify(m, name);
                        let key = match self.added_by(&target, name, &shown, *name_span, args)? {
                            Some(key) => key,
                            None => qualify(&target, name),
                        };
                        return self.call_key(e, &key, &shown, *name_span, None, args);
                    }
                }
                // `Page.empty()`, `Page` being generic.
                if let Some(of) = self.template_meant(recv) {
                    let key = format!("{of}${name}");
                    if self.templates.get(&key).is_some() {
                        let shown = format!("{}.{name}", bare(&of));
                        let copy = self.copy_for(e, &key, &shown, *name_span, None, args)?;
                        return self.call_key(e, &copy, &shown, *name_span, None, args);
                    }
                }
                // `Order.find(1)`
                if let Some((t, on)) = self.type_meant(recv)? {
                    let key = self.type_fn(&t, &on, name, *name_span)?;
                    let shown = format!("{on}.{name}");
                    return self.call_key(e, &key, &shown, *name_span, None, args);
                }
                let rt = self.expr(recv, true)?;
                if fill_call(e) && self.tn(&rt) == "http.Request" {
                    return self.fill(e, name, *name_span, rt);
                }
                if let Some(held) = self.held(&rt, name) {
                    return self.held_call(e, recv, &held, args);
                }
                match (name.as_str(), &rt) {
                    ("len", Type::Str | Type::Bytes | Type::List(_) | Type::Map(..)) => {
                        if !args.is_empty() {
                            return Err(Diag::new("`len()` takes no arguments", e.span)
                                .help("write `.len()` with nothing between the parentheses"));
                        }
                        self.callees[e.id] = Some(Callee::Len);
                        Type::Int
                    }
                    ("has" | "remove" | "keys" | "values", Type::Map(kt, vt)) => {
                        no_named(args)?;
                        let (kt, vt) = ((**kt).clone(), (**vt).clone());
                        let want = if matches!(name.as_str(), "has" | "remove") {
                            1
                        } else {
                            0
                        };
                        if args.len() != want {
                            return Err(Diag::new(
                                format!("`{name}` takes {want} argument(s)"),
                                e.span,
                            )
                            .help(method_example(name)));
                        }
                        if want == 1 {
                            self.coerce(&args[0].value, &kt, "the key")?;
                        }
                        if name == "remove" {
                            let Some(place) = as_place(recv) else {
                                return Err(Diag::new(
                                    "`remove` needs a Map stored in a `var`",
                                    recv.span,
                                ).help("store the Map in a variable first: `var m = make()`, then `m.remove(key)`"));
                            };
                            if self.captured(place.root) {
                                return Err(self.captured_change(place.root, place.root_span));
                            }
                            match self.lookup(place.root) {
                                Some(l) if l.mutable => {}
                                _ => {
                                    return Err(Diag::new(
                                        format!(
                                            "cannot modify `{}`: it was declared with `let`",
                                            place.root
                                        ),
                                        place.root_span,
                                    )
                                    .help(format!(
                                        "declare it with `var {} = ...` to remove keys",
                                        place.root
                                    )))
                                }
                            }
                        }
                        let (callee, t) = match name.as_str() {
                            "has" => (Callee::MapHas, Type::Bool),
                            "remove" => (Callee::MapRemove, Type::Bool),
                            "keys" => (Callee::MapKeys, Type::List(Box::new(kt))),
                            _ => (Callee::MapValues, Type::List(Box::new(vt))),
                        };
                        self.callees[e.id] = Some(callee);
                        t
                    }
                    ("join", Type::List(item)) if **item == Type::Str => {
                        no_named(args)?;
                        if args.len() != 1 {
                            return Err(Diag::new(
                                format!("`join` takes 1 argument, but {} were given", args.len()),
                                e.span,
                            )
                            .help("give the text to put between the items: `names.join(\", \")`, or `\"\"` for none"));
                        }
                        self.coerce(&args[0].value, &Type::Str, "the separator")?;
                        self.callees[e.id] = Some(Callee::ListJoin);
                        Type::Str
                    }
                    ("push", Type::List(item)) => {
                        no_named(args)?;
                        let item = (**item).clone();
                        let Some(place) = as_place(recv) else {
                            return Err(Diag::new(
                                "`push` needs a list stored in a `var`",
                                recv.span,
                            ).help("store the list in a variable first: `var xs = make()`, then `xs.push(item)`"));
                        };
                        if self.captured(place.root) {
                            return Err(self.captured_change(place.root, place.root_span));
                        }
                        match self.lookup(place.root) {
                            Some(l) if l.mutable => {}
                            _ => {
                                return Err(Diag::new(
                                    format!(
                                        "cannot modify `{}`: it was declared with `let`",
                                        place.root
                                    ),
                                    place.root_span,
                                )
                                .help(format!(
                                    "declare it with `var {} = ...` to add items",
                                    place.root
                                )))
                            }
                        }
                        if args.len() != 1 {
                            return Err(Diag::new("`push` takes exactly one item", e.span).help(
                                "push items one at a time: `xs.push(a)`, then `xs.push(b)`",
                            ));
                        }
                        self.coerce(&args[0].value, &item, "the pushed item")?;
                        self.callees[e.id] = Some(Callee::Push);
                        Type::Unit
                    }
                    ("sort_by" | "sort_with", Type::List(item)) => {
                        let item = (**item).clone();
                        self.edited_list(recv, name)?;
                        self.list_order(e, name, &item, args)?
                    }
                    ("map" | "filter", Type::List(item)) => {
                        let item = (**item).clone();
                        self.list_each(e, name, &item, args)?
                    }
                    (_, Type::List(item))
                        if LIST_TOOLS.iter().any(|t| t.name == name)
                            && (**item == Type::Byte || !BYTE_TOOLS.contains(&name.as_str())) =>
                    {
                        let item = (**item).clone();
                        self.list_tool(e, recv, name, &item, args)?
                    }
                    (
                        "send" | "send_within" | "receive" | "receive_within" | "close",
                        Type::Chan(item),
                    ) => {
                        no_named(args)?;
                        let item = (**item).clone();
                        let (want, callee, ret) = match name.as_str() {
                            "send" => (1, Callee::ChanSend, Type::Unit),
                            "send_within" => (2, Callee::ChanSendWithin, Type::Bool),
                            "receive" => (0, Callee::ChanRecv, Type::Opt(Box::new(item.clone()))),
                            "receive_within" => {
                                (1, Callee::ChanRecvWithin, self.received_type(item.clone()))
                            }
                            _ => (0, Callee::ChanClose, Type::Unit),
                        };
                        if args.len() != want {
                            return Err(Diag::new(
                                format!("`{name}` takes {want} argument(s)"),
                                e.span,
                            )
                            .help(method_example(name)));
                        }
                        if name == "receive_within" {
                            self.coerce(
                                &args[0].value,
                                &Type::Int,
                                "the time limit (milliseconds)",
                            )?;
                        } else if want >= 1 {
                            self.coerce(&args[0].value, &item, "the message")?;
                        }
                        if want == 2 {
                            self.coerce(
                                &args[1].value,
                                &Type::Int,
                                "the time limit (milliseconds)",
                            )?;
                        }
                        self.callees[e.id] = Some(callee);
                        ret
                    }
                    ("$select_got", Type::Chan(item)) => {
                        self.callees[e.id] = Some(Callee::SelectGot);
                        Type::Opt(item.clone())
                    }
                    ("$select" | "$select_within", _) => {
                        let limited = name == "$select_within";
                        let (channels, ms) = args.split_at(args.len() - usize::from(limited));
                        let mut given = vec![(rt.clone(), recv.span)];
                        for c in channels {
                            given.push((self.expr(&c.value, true)?, c.value.span));
                        }
                        let other = given.iter().find(|(t, _)| !matches!(t, Type::Chan(_)));
                        if let Some((t, span)) = other {
                            return Err(Diag::new(
                                format!("`select` waits for channels, but this is {}", self.tn(t)),
                                *span,
                            )
                            .help("let a process send what comes from elsewhere to a channel: `spawn read(conn, lines)`, and here `lines.receive()`"));
                        }
                        for ms in ms {
                            let given = self.expr(&ms.value, true)?;
                            if given != Type::Int {
                                return Err(Diag::new(
                                    format!(
                                        "the time limit of a `select` must be Int, but this is {}",
                                        self.tn(&given)
                                    ),
                                    ms.value.span,
                                )
                                .help("it's a number of milliseconds: `after 5_000 -> ...` is 5 seconds"));
                            }
                        }
                        self.callees[e.id] = Some(Callee::Select(limited));
                        Type::Int
                    }
                    ("value", Type::Enum(eid)) if self.received_inner.contains_key(eid) => {
                        no_named(args)?;
                        if !args.is_empty() {
                            return Err(Diag::new("`value` takes no arguments", e.span)
                                .help("e.g. `jobs.receive_within(200).value() ?? 0`"));
                        }
                        self.callees[e.id] = Some(Callee::ReceivedValue);
                        Type::Opt(Box::new(self.received_inner[eid].clone()))
                    }
                    (_, Type::Int | Type::Float | Type::Decimal | Type::Str | Type::Bytes)
                        if builtin_table(&rt).iter().any(|m| m.name == name) =>
                    {
                        no_named(args)?;
                        let table = builtin_table(&rt);
                        // `text.find("é", 10)`: from there on.
                        let from = args.len() == 2 && takes_from(name);
                        let known = if from {
                            format!("${name}_from")
                        } else {
                            name.clone()
                        };
                        let (idx, m) = table
                            .iter()
                            .enumerate()
                            .find(|(_, m)| m.name == known)
                            .unwrap();
                        if args.len() != m.params.len() {
                            return Err(Diag::new(
                                format!(
                                    "`{name}` takes {} argument(s), but {} were given",
                                    m.params.len(),
                                    args.len()
                                ),
                                e.span,
                            )
                            .help(format!(
                                "call it as `.{name}({})`",
                                m.params
                                    .iter()
                                    .map(|p| self.tn(&p.ty()))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )));
                        }
                        for (i, (a, p)) in args.iter().zip(m.params).enumerate() {
                            self.coerce(
                                &a.value,
                                &p.ty(),
                                &format!("argument {} of `{name}`", i + 1),
                            )?;
                        }
                        self.callees[e.id] = Some(match rt {
                            Type::Int => Callee::IntMethod(idx),
                            Type::Float => Callee::FloatMethod(idx),
                            Type::Decimal => Callee::DecMethod(idx),
                            Type::Bytes => Callee::BytesMethod(idx),
                            _ => Callee::StrMethod(idx),
                        });
                        m.ret.ty()
                    }
                    (_, Type::Opt(_)) => {
                        return Err(Diag::new(
                            format!("this value might be none ({})", self.tn(&rt)),
                            recv.span,
                        )
                        .help(self.none_help(
                            recv,
                            "unwrap it first with `match`, or give a default with `??`",
                        )))
                    }
                    _ => {
                        // `x.f(args)`: a method of x's type, written inside
                        // it, and nothing else (no function of any module),
                        // so adding a method never changes what other code
                        // calls. `worker.wait()`: Process's own methods, in
                        // std/process.bx.
                        let found = match &rt {
                            Type::Proc
                                if self.module == "process" || self.imports_as("process") =>
                            {
                                Some(qualify("process", name)).filter(|k| self.sigs.contains_key(k))
                            }
                            _ => self.method_key(&rt, name, *name_span)?,
                        };
                        // A method with types of its own: `page.map(...)`.
                        let of = match &rt {
                            Type::Struct(sid) => format!("{}$", self.structs[*sid].name),
                            Type::Enum(eid) => format!("{}$", self.enums[*eid].name),
                            // `worker.watch_as(5, ended)`
                            Type::Proc if self.imports_as("process") => "process.".into(),
                            _ => String::new(),
                        };
                        let mut generic = Some(format!("{of}{name}"))
                            .filter(|_| !of.is_empty())
                            .filter(|k| found.is_none() && self.templates.funcs.contains_key(k));
                        if found.is_none() && generic.is_none() {
                            generic = self.added_template(&rt, name, *name_span)?;
                        }
                        let found = match generic {
                            Some(k) => {
                                let copy =
                                    self.copy_for(e, &k, name, *name_span, Some(recv), args)?;
                                // One that a part of the type adds is the type's.
                                let module = &self.sigs[&copy].module;
                                if self
                                    .home_of(&rt)
                                    .is_some_and(|h| self.import_of(&h, module).is_some())
                                {
                                    self.parts.insert(copy.clone(), self.tn(&rt));
                                }
                                Some(copy)
                            }
                            None => found,
                        };
                        let Some(key) = found else {
                            if let Some(d) = self.not_imported(&rt, name, *name_span) {
                                return Err(d);
                            }
                            let help = match rt {
                                Type::Str => format!(
                                    "String methods: len, {}",
                                    STR_METHODS
                                        .iter()
                                        .map(|m| m.name)
                                        .filter(|n| !n.starts_with('$'))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ),
                                Type::Int | Type::Float | Type::Decimal | Type::Bytes => format!(
                                    "{} methods: {}{}",
                                    self.tn(&rt),
                                    if rt == Type::Bytes { "len, " } else { "" },
                                    builtin_table(&rt)
                                        .iter()
                                        .map(|m| m.name)
                                        .filter(|n| !n.starts_with('$'))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ),
                                Type::List(_) if name == "to_bytes" => {
                                    "a `List[Byte]` has it; `Bytes.from_list(xs)` makes Bytes of a List[Int]".to_string()
                                }
                                Type::List(ref item) => {
                                    let tools: Vec<&str> = LIST_TOOLS
                                        .iter()
                                        .map(|t| t.name)
                                        .filter(|n| !n.starts_with('$'))
                                        .filter(|n| **item == Type::Byte || !BYTE_TOOLS.contains(n))
                                        .collect();
                                    format!("List methods: len, push, {}, sort_by, sort_with, map, filter, and join (for a List of String)", tools.join(", "))
                                }
                                Type::Map(..) => {
                                    "Map methods: len, has, remove, keys, values".to_string()
                                }
                                Type::Chan(_) => {
                                    "Channel methods: send, send_within, receive, receive_within, close".to_string()
                                }
                                Type::Proc => "`import process`: what a process can be asked, like `wait`, `stop` and `watch`, comes from that module".to_string(),
                                _ => self.no_method_help(&rt, name),
                            };
                            // A function of this name, which a dot doesn't reach.
                            let help = match self.plain_fn_for(&rt, name) {
                                Some(shown) => {
                                    let first = short_text(recv).unwrap_or_else(|| "value".into());
                                    let call = if args.is_empty() {
                                        format!("{shown}({first})")
                                    } else {
                                        format!("{shown}({first}, ...)")
                                    };
                                    // The type is written here: it can have the method.
                                    let own = match &rt {
                                        Type::Struct(sid) => {
                                            self.structs[*sid].module == self.module
                                                && self.structs[*sid].case_of.is_none()
                                        }
                                        Type::Enum(eid) => self.enums[*eid].module == self.module,
                                        _ => false,
                                    };
                                    if own {
                                        format!("`{name}` is a function, not a method: call it as `{call}`, or move it inside `type {}` as `fn {name}(self, ...)` to call it `{first}.{name}(...)`", bare(&self.tn(&rt)))
                                    } else {
                                        format!("`{name}` is a function, not a method of {}: call it as `{call}`", self.tn(&rt))
                                    }
                                }
                                None => help,
                            };
                            let help = match method_alias(&rt, name) {
                                _ if self.hides_a_file(recv).is_some() => {
                                    self.hides_a_file(recv).unwrap_or_default()
                                }
                                Some(m) => {
                                    format!("did you mean `{m}`? It's written `.{m}(...)` in BinX")
                                }
                                None => match web_help(&self.tn(&rt), name) {
                                    Some(web) => web.into(),
                                    None => help,
                                },
                            };
                            if let Some(d) = self.perhaps_failed(&rt, recv) {
                                return Err(d);
                            }
                            return Err(Diag::new(
                                format!("{} has no method `{name}`", self.tn(&rt)),
                                *name_span,
                            )
                            .help(help));
                        };
                        if crate::edition::reserved(name).is_some() {
                            self.reserved_calls.push((*name_span, key.clone()));
                        }
                        let method = self.sigs[&key].method.clone();
                        if let Some(m) = &method {
                            if m.private && !self.made && self.method_owner != self.owner_of(&key) {
                                return Err(Diag::new(
                                    format!("`{}` is a private method of `{}`", m.name, m.owner),
                                    *name_span,
                                )
                                .help(format!("only `{}`'s own methods can call it", m.owner)));
                            }
                        }
                        let t = self.call_key(e, &key, name, *name_span, Some(recv), args)?;
                        if let Some(m) = method.filter(|m| m.var) {
                            self.var_call(e, recv, &m)?;
                        }
                        t
                    }
                }
            }
            ExprKind::Field {
                base,
                name,
                name_span,
            } => {
                // `module.function` used as a value.
                if let ExprKind::Var(m) = &base.kind {
                    if let Some(target) = self.module_meant(m, base.span) {
                        let key = qualify(&target, name);
                        // `http.MAX`: a constant of that module.
                        if self.consts.contains(&(target.clone(), name.clone())) {
                            self.const_uses.push(e.id);
                            return Ok(self.sigs[&qualify(&target, &crate::consts::hidden(name))]
                                .ret
                                .clone());
                        }
                        if self.sigs.contains_key(&key) {
                            return self.fn_value(e, &key, &qualify(m, name));
                        }
                        self.may_name(&key, &qualify(m, name), *name_span)?;
                        if self.templates.funcs.contains_key(&key) {
                            return self.generic_value(e, &key, &qualify(m, name));
                        }
                        if let Some(&sid) = self.case_ids.get(&key) {
                            return self.case_value(e, sid, &qualify(m, name));
                        }
                        if self.templates.cases.contains_key(&key) {
                            let shown = qualify(m, name);
                            let copy = self.copy_for(e, &key, &shown, *name_span, None, &[])?;
                            return self.case_value(e, self.case_ids[&copy], &shown);
                        }
                        return Err(Diag::new(
                            format!("module `{m}` has no function `{name}`"),
                            *name_span,
                        )
                        .help(self.what_it_offers(m, name, false)));
                    }
                }
                // `Order.find`, used as a value.
                if let Some((t, on)) = self.type_meant(base)? {
                    let key = self.type_fn(&t, &on, name, *name_span)?;
                    return self.fn_value(e, &key, &format!("{on}.{name}"));
                }
                let bt = self.expr(base, true)?;
                if let Some(t) = self.method_value(e, &bt, name, *name_span)? {
                    return Ok(t);
                }
                match &bt {
                    Type::Struct(sid) => {
                        match self.structs[*sid].fields.iter().find(|(n, _)| n == name) {
                            Some(_) if self.closed(*sid, name) => {
                                return Err(self.private_field(*sid, name, *name_span))
                            }
                            Some((_, t)) => t.clone(),
                            None => {
                                return Err(Diag::new(
                                    format!("`{}` has no field `{name}`", self.structs[*sid].name),
                                    *name_span,
                                )
                                .help(match web_help(&self.structs[*sid].name, name) {
                                    Some(web) => web.into(),
                                    None => self.open_fields(*sid),
                                }));
                            }
                        }
                    }
                    Type::Opt(_) => {
                        return Err(Diag::new(format!("this value might be none ({})", self.tn(&bt)), base.span)
                            .help(self.none_help(
                                base,
                                "unwrap it first: `match x` with `some(v) -> ...` and `none -> ...`, or use `??`",
                            )))
                    }
                    _ => {
                        if let Some(d) = self.perhaps_failed(&bt, base) {
                            return Err(d);
                        }
                        let help = match method_alias(&bt, name).or(if is_builtin_method(&bt, name) { Some(name.as_str()) } else { None }) {
                            _ if self.hides_a_file(base).is_some() => self.hides_a_file(base).unwrap_or_default(),
                            Some(m) => format!("`{m}` is a method, so it needs parentheses: `.{m}()`"),
                            None => "only your own types (declared with `type`) have fields".into(),
                        };
                        return Err(Diag::new(format!("{} has no field `{name}`", self.tn(&bt)), *name_span).help(help));
                    }
                }
            }
            ExprKind::Index { base, index } => {
                let bt = self.expr(base, true)?;
                if let Type::Map(k, v) = &bt {
                    // A key that isn't there gives none.
                    let (k, v) = ((**k).clone(), (**v).clone());
                    self.coerce(index, &k, "a Map key")?;
                    return Ok(Type::Opt(Box::new(v)));
                }
                let Type::List(item) = &bt else {
                    let help = if matches!(&bt, Type::Opt(x) if matches!(**x, Type::Map(..) | Type::List(_)))
                    {
                        // `m["a"]["b"]`: the inner value might be missing.
                        "reading a Map gives an optional: take the inner value out first, \
                         e.g. `var inner = m[\"a\"] ?? {}`, change it, then put it back with `m[\"a\"] = inner`"
                    } else if bt == Type::Bytes {
                        "read one byte with `b.byte(i)` (a number from 0 to 255), or a range with `b.slice(from, to)`"
                    } else if bt == Type::Str {
                        "take a piece of text with `s.slice(from, to)` (positions count bytes)"
                    } else {
                        "lists and Maps can be indexed, like `items[0]` or `ages[\"Ana\"]`"
                    };
                    return Err(Diag::new(
                        format!("cannot index into {}", self.tn(&bt)),
                        base.span,
                    )
                    .help(help));
                };
                let item = read_as(item);
                self.coerce(index, &Type::Int, "a list index")?;
                item
            }
            ExprKind::If { cond, then, els } => {
                let num = self.num_want.take();
                self.condition(cond, "an `if` condition")?;
                self.num_want = num.clone();
                let tt = self.block(then, need_value && els.is_some())?;
                match els {
                    None => Type::Unit,
                    Some(eb) => {
                        self.num_want = num;
                        let et = self.block(eb, need_value)?;
                        if !need_value {
                            return Ok(if tt == Type::Never && et == Type::Never {
                                Type::Never
                            } else {
                                Type::Unit
                            });
                        }
                        let mut both = [(tt, tail_id(then)), (et, tail_id(eb))];
                        self.numbers_agree(&[tail_of(then), tail_of(eb)], &mut both);
                        self.join(&both, e.span, "the branches of this `if`")?
                    }
                }
            }
            ExprKind::Match { scrut, arms } => self.match_expr(e, scrut, arms, need_value)?,
        })
    }

    /// Checks a call to the function or type `key`. With `recv`, the receiver
    /// is the first argument (`x.f(a)` = `f(x, a)`); it has been checked already.
    fn call_key(
        &mut self,
        e: &Expr,
        key: &str,
        shown: &str,
        name_span: Span,
        recv: Option<&Expr>,
        args: &[Arg],
    ) -> R<Type> {
        if recv.is_none() {
            self.may_name(key, shown, name_span)?;
            if self.templates.has(key) {
                let copy = self.copy_for(e, key, shown, name_span, None, args)?;
                return self.call_key(e, &copy, shown, name_span, None, args);
            }
            if let Some(&sid) = self.struct_ids.get(key).or_else(|| self.case_ids.get(key)) {
                self.callees[e.id] = Some(Callee::Ctor(sid));
                return self.construct(sid, args, e.span);
            }
            if let Some(&eid) = self.enum_ids.get(key) {
                if self.interfaces.contains_key(&eid) {
                    return Err(Diag::new(
                        format!("`{shown}` is an interface: it has no values of its own"),
                        name_span,
                    )
                    .help(format!(
                        "create a value of a type that implements it, and say where it goes: `let x: {shown} = ...`"
                    )));
                }
                let cases: Vec<String> = self.enums[eid]
                    .cases
                    .iter()
                    .map(|&s| self.structs[s].name.clone())
                    .collect();
                return Err(Diag::new(
                    format!("`{shown}` is an enum: create one of its cases"),
                    name_span,
                )
                .help(format!("its cases are: {}", cases.join(", "))));
            }
        }
        let Some(sig) = self.sigs.get(key) else {
            // A typo of a function in the same module (or of a type)?
            let (module, bare) = key.rsplit_once('.').unwrap_or(("", key));
            // `total(order)` where `total` is a method: called on its value.
            let suffix = format!("${bare}");
            // (The first by name: the same message each time.)
            let owners = self.sigs.iter().filter_map(|(k, s)| {
                let m = s.method.as_ref()?;
                (s.module == module && k.ends_with(&suffix) && !m.private)
                    .then(|| (m.owner.clone(), m.on_type))
            });
            let owner = owners.min();
            if let Some((owner, true)) = &owner {
                return Err(Diag::new(
                    format!("`{bare}` is a function of the type `{owner}`"),
                    name_span,
                )
                .help(format!("say so: `{owner}.{bare}(...)`")));
            }
            if let Some((owner, _)) = owner {
                // `time.unix(5)`: the module may have a function for it.
                let ends = format!("_{bare}");
                // Or one that is nearly it: `http.with_header`, `with_headers`.
                let has = format!("{module}.");
                let own = self.sigs.iter().filter(|(_, s)| !s.private && !s.ext);
                let own = own.filter_map(|(k, _)| k.strip_prefix(&has));
                let own: Vec<&str> = own.filter(|n| !n.contains(['.', '$'])).collect();
                let more = format!("{bare}s");
                let meant = own
                    .iter()
                    .copied()
                    .filter(|n| n.ends_with(&ends) || **n == *more);
                let meant = meant.min();
                if let Some(meant) = meant.filter(|_| !args.is_empty()) {
                    return Err(Diag::new(
                        format!("`{bare}` is a method of `{owner}`, not a function"),
                        name_span,
                    )
                    .help(format!("did you mean `{module}.{meant}(...)`?")));
                }
                let first = args
                    .first()
                    .and_then(|a| short_text(&a.value))
                    .unwrap_or_else(|| owner.to_lowercase());
                let rest = if args.len() > 1 { "..." } else { "" };
                return Err(Diag::new(
                    format!("`{bare}` is a method of `{owner}`, not a function"),
                    name_span,
                )
                .help(format!("call it on a `{owner}`: `{first}.{bare}({rest})`")));
            }
            let names: Vec<&str> = self
                .sigs
                .keys()
                .chain(self.struct_ids.keys())
                .chain(self.case_ids.keys())
                .filter(|k| !k.contains('$'))
                .filter_map(|k| match k.rsplit_once('.') {
                    Some((m, n)) if m == module => Some(n),
                    None if module.is_empty() => Some(k.as_str()),
                    _ => None,
                })
                .filter(|n| !n.starts_with("bx_"))
                .collect();
            // Called without a module's name, in any file.
            let mine = *shown == *bare;
            let other_language = match (mine, bare) {
                (true, "some" | "ok") => {
                    Some(format!("write the value itself: where a `T?` or a `T!` is wanted, a plain value goes. `{bare}(x)` is only for the branches of a `match`"))
                }
                (true, "len" | "count" | "strlen" | "sizeof" | "length") => {
                    Some("length is a method: `cities.len()`, `name.len()`".to_string())
                }
                (true, "str" | "strval" | "String" | "toString") => {
                    Some("to turn a value into text, put it in a string: `\"{n}\"`".into())
                }
                (true, "int" | "intval" | "parseInt" | "Int") => {
                    Some("to read a whole number from text: `\"42\".to_int() ?? 0`; from a Float: `x.to_int() ?? 0`".into())
                }
                (true, "float" | "floatval" | "parseFloat" | "Float") => {
                    Some("to read a number from text: `\"4.5\".to_float() ?? 0.0`; from an Int: `n.to_float()`".into())
                }
                (true, "err") => Some("return the failure itself: `return NotFound(\"no order {id}\")`, or `return error(\"...\")` when no kind fits. `err(e)` is only for the branches of a `match`".into()),
                (true, "range") => Some("loop over numbers with `for i in 0..10 {`".into()),
                (true, "var_dump" | "print_r" | "dd" | "pprint" | "repr") => {
                    Some("to look at any value while debugging: `dump(value)`".into())
                }
                (true, "die" | "exit") => {
                    Some("to stop with a message: `panic(\"what went wrong\")`; to stop quietly, `return` from `main`".into())
                }
                (true, "isset") => Some("a value that may be missing has an optional type (`String?`): give a default with `x ?? \"\"`, or `match` it".into()),
                (true, "empty") => Some("for text or a list: `x.len() == 0`, or `x ?: \"default\"`".into()),
                (true, "sprintf" | "format") => Some("put values straight into the text: `\"{name} is {age}\"`".into()),
                (true, "implode" | "join") => Some("joining is a method of the list: `names.join(\", \")`".into()),
                (true, "explode" | "split") => Some("splitting is a method of the text: `line.split(\",\")`".into()),
                (true, _) if bare.starts_with("mb_") => Some(for_mb(bare)),
                _ => None,
            };
            // `Point(0)`, where the file imports `shapes`, which has it.
            let there = self.imports.get(&self.module).into_iter().flatten();
            let there = there.filter(|_| mine).find(|m| {
                let key = format!("{m}.{bare}");
                let own = |s: &Sig| !s.private && s.method.is_none();
                self.sigs.get(&key).is_some_and(own)
                    || (self.struct_ids.contains_key(&key) || self.case_ids.contains_key(&key))
                        && !self.private_types.contains_key(&key)
            });
            // (`cache.memory()` isn't the type `cache.Memo`.)
            let close = did_you_mean(bare, names.into_iter());
            let close = close.filter(|c| !mistaken_for_a_type(bare, c));
            let help = match (other_language, close) {
                (Some(h), _) => h,
                _ if there.is_some() => {
                    let m = there.map_or("", |m| m);
                    let key = format!("{m}.{bare}");
                    let is_case = self.case_ids.contains_key(&key) && !self.sigs.contains_key(&key);
                    in_import(bare, m, is_case)
                }
                (None, Some(close)) => format!("did you mean `{close}`?"),
                (None, None) if mine => format!(
                    "define it: `fn {bare}() {{ ... }}`, or, if it's in a module, call it with the module's name, like `math.sin(x)`"
                ),
                (None, None) => {
                    let written = shown.rsplit_once('.').map_or(module, |(m, _)| m);
                    self.what_it_offers(written, bare, false)
                }
            };
            return Err(
                Diag::new(format!("function `{shown}` is not defined"), name_span).help(help),
            );
        };
        if sig.private && !self.made && !self.may_call_private(&sig.module) {
            return Err(private_fn(&shown, &sig.module, name_span));
        }
        if sig.ext && sig.module != self.module {
            // Raw C functions stay behind their module's safe wrappers.
            return Err(Diag::new(
                format!("`{shown}` is internal to the `{}` module", sig.module),
                name_span,
            )
            .help(format!("use the functions `{}` offers instead", sig.module)));
        }
        let (params, ret) = (sig.params.clone(), sig.ret.clone());
        self.callees[e.id] = Some(Callee::Func {
            sym: sig.sym.clone(),
            ext: sig.ext,
            ufcs: recv.is_some(),
        });
        let given = args.len() + recv.is_some() as usize;
        if let (Some(r), true) = (recv, params.len() == given + 1) {
            if let Some(mark) = self.takes_values.get(key).cloned() {
                self.values_in_sql(e, r, args, &params, &ret, &mark, shown)?;
                self.query_written(e, key, r, args);
                return self.rows_as_wanted(e, key, ret);
            }
        }
        if params.len() != given {
            // A method counts what's in its parentheses, not `self`.
            if let Some(m) = sig.method.as_ref().filter(|m| !m.on_type) {
                let shown = format!("{}.{}", m.owner, m.name);
                let mut ps = vec!["self".to_string()];
                ps.extend(params[1..].iter().map(|p| self.tn(p)));
                // `db.execute("... {id}")`: others take the values like that.
                let in_text = args.first().is_some_and(|a| match &a.value.kind {
                    ExprKind::Interp(parts) => {
                        parts.iter().any(|p| matches!(p, InterpPart::Expr(_)))
                    }
                    _ => false,
                });
                if in_text && params.len() == given + 1 {
                    let family = &key[..key.len() - m.name.len()];
                    let mut others: Vec<&str> = self
                        .takes_values
                        .keys()
                        .filter_map(|k| k.strip_prefix(family))
                        .filter(|n| !n.contains(['.', '$']))
                        .collect();
                    others.sort_unstable();
                    if !others.is_empty() {
                        return Err(Diag::new(
                            format!("`{shown}` takes its values in a list, not inside the text"),
                            e.span,
                        )
                        .help(format!(
                            "these take them inside the text, and send them apart: {}",
                            others
                                .iter()
                                .map(|n| format!("`{n}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )));
                    }
                }
                return Err(Diag::new(
                    format!(
                        "`{shown}` takes {} argument(s), but {} were given",
                        params.len() - 1,
                        given - 1
                    ),
                    e.span,
                )
                .help(format!("it is declared as `fn {shown}({})`", ps.join(", "))));
            }
            return Err(Diag::new(
                format!(
                    "`{shown}` takes {} argument(s), but {given} were given",
                    params.len()
                ),
                e.span,
            )
            .help(format!(
                "it is declared as `fn {shown}({})`",
                params
                    .iter()
                    .map(|p| self.tn(p))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        if given > 8 {
            return Err(Diag::new(
                "functions with more than 8 parameters are not supported yet",
                e.span,
            ).help("group related values into a type (`type Options { ... }`) and pass one value of it"));
        }
        if let Some(r) = recv {
            let rt = self.types[r.id].clone();
            if let Type::Enum(eid) = params[0] {
                if self.has_interface(&rt, eid) {
                    self.put_in(r, &rt, eid, Inside::Nothing);
                }
            }
            if let Some(true) = compat(&rt, &params[0]) {
                self.wrap[r.id] = true;
            }
        }
        let skip = recv.is_some() as usize;
        for (i, (a, p)) in args.iter().zip(&params[skip..]).enumerate() {
            if let Some((_, s)) = &a.name {
                return Err(Diag::new(
                    "named arguments are only used when creating a type's value",
                    *s,
                )
                .help("pass the values in order, without names: names are for creating a value of a type, like User(name: \"Ana\")"));
            }
            if *p == Type::Json {
                let t = self.expr(&a.value, true)?;
                // One's own `Json` parameter goes on as it is: it was
                // written as JSON when this function was called.
                if matches!(&a.value.kind, ExprKind::Var(n) if self.lookup_quiet(n).is_some_and(|l| l.is_json))
                {
                    continue;
                }
                if let Err(bad) = self.encodable(&t, &mut Vec::new()) {
                    let d = if t == Type::Unit {
                        Diag::new("this produces no value to convert to JSON", a.value.span)
                    } else {
                        Diag::new(format!("{bad} cannot be converted to JSON"), a.value.span)
                    };
                    return Err(d.help(json_help(&bad)));
                }
                self.json[a.value.id] = Some(t);
                if key == "json.encode_with_secrets" {
                    self.json_reveal.insert(a.value.id);
                }
                continue;
            }
            self.coerce(
                &a.value,
                p,
                &format!("argument {} of `{shown}`", i + 1 + skip),
            )?;
        }
        if let Some(r) = recv {
            self.query_written(e, key, r, args);
        }
        self.rows_as_wanted(e, key, ret)
    }

    // ------------------------------------------------ database queries (rows.rs)

    /// `db.run("... {n} ...")`: no values are sent apart there, and a number is written into
    /// the SQL itself. `rows::lower` puts a space or quotes around the ones that need it.
    fn numbers_in_sql(&mut self, sql: &Expr, dialect: crate::sql::Dialect) {
        let ExprKind::Interp(parts) = &sql.kind else {
            return;
        };
        let mut text = String::new();
        let mut holes = Vec::new();
        for p in parts {
            match p {
                InterpPart::Lit(s) => text.push_str(&s.replace(crate::sql::HOLE, " ")),
                InterpPart::Expr(x) => {
                    text.push(crate::sql::HOLE);
                    holes.push(match self.types[x.id] {
                        Type::Decimal => crate::sql::Hole::Exact,
                        _ => crate::sql::Hole::One,
                    });
                }
            }
        }
        let needs = crate::sql::joined(&text, dialect, &holes);
        if needs.iter().any(|n| *n != crate::sql::Joined::AsItIs) {
            self.joined.insert(sql.id, needs);
        }
    }

    /// Keeps the SQL written in a call of a driver, to check it.
    fn query_written(&mut self, e: &Expr, key: &str, recv: &Expr, args: &[Arg]) {
        let Some(&at) = self.sql_params.get(key) else {
            return;
        };
        let on = &self.types[recv.id];
        let Some(&dialect) = self.speaks.get(on) else {
            return;
        };
        let Some(sql) = args.get(at) else { return };
        if !self.valued.contains_key(&e.id) {
            // (`let sql = "... {n} ..."` before it: the same.)
            let kept = match &sql.value.kind {
                ExprKind::Var(name) => self.lookup_quiet(name).and_then(|l| l.text.clone()),
                _ => None,
            };
            self.numbers_in_sql(kept.as_ref().unwrap_or(&sql.value), dialect);
        }
        let mut text = String::new();
        let mut holes = Vec::new();
        match &sql.value.kind {
            ExprKind::Str(s) => text.push_str(&s.replace(crate::sql::HOLE, " ")),
            ExprKind::Interp(parts) if self.valued.contains_key(&e.id) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => text.push_str(&s.replace(crate::sql::HOLE, " ")),
                        InterpPart::Expr(x) => {
                            text.push(crate::sql::HOLE);
                            holes.push((x.span, self.types[x.id].clone()));
                        }
                    }
                }
            }
            // Made of pieces: it isn't known here.
            _ => return,
        }
        self.queries.push(crate::rows::Query {
            id: e.id,
            module: self.module.clone(),
            mark: self.in_mark,
            dialect,
            text,
            span: sql.value.span,
            holes,
        });
    }

    /// Remembers that `e`, if it's a call, goes where a `want` does.
    fn want_rows(&mut self, e: &Expr, want: &Type) {
        if self.fills.is_empty() {
            return;
        }
        let mut calls = Vec::new();
        calls_in(e, &mut calls);
        let want = self.result_of(want).unwrap_or(want).clone();
        for id in calls {
            self.row_want.insert(id, want.clone());
        }
    }

    /// `@fills` and `@values(...)` above a driver's function: checked where
    /// they're written.
    fn driver_marks(&mut self, f: &Func, key: &str) -> R<()> {
        if let Some(a) = f.attr("fills") {
            let ret = self.sigs[key].ret.clone();
            let row = self.row_given(&ret).map(|(row, _)| row);
            if row.is_none() {
                return Err(Diag::new(format!("`@fills` is for a function that gives rows, and `{}` gives {}", f.shown(), self.tn(&ret)), a.span)
                    .help("it gives a `Row!` or a `List[Row]!`, with `Row` a type of yours: docs/databases.md shows a whole driver"));
            }
            // The method that gives the same rows in blocks: looked at once
            // every function is known.
            let method = a.args.first().cloned().unwrap_or_default();
            self.fill_marks.push((key.to_string(), f.shown(), a.span));
            self.fills.insert(key.to_string(), method);
        }
        let sql = f.attr("sql").and_then(|s| s.args.first());
        let sql = sql.and_then(|s| f.params.iter().position(|p| p.name == *s));
        if let (Some(at), Some(_)) = (sql, &f.method) {
            self.sql_params.insert(key.to_string(), at - 1);
        }
        let Some(a) = f.attr("values") else {
            return Ok(());
        };
        let bad = |why: String| {
            Diag::new(why, a.span).help("write `@values(params, postgres)`: the last parameter, a list of values, and whose placeholders to use (`postgres`, `mysql` or `sqlite`); then, if it's another one, the method that takes the values")
        };
        let [name, dialect, rest @ ..] = &a.args[..] else {
            return Err(bad("`@values` needs a parameter and a database".into()));
        };
        if f.params.last().is_none_or(|p| p.name != *name) {
            return Err(bad(format!(
                "`{name}` isn't the last parameter of `{}`",
                f.shown()
            )));
        }
        let Some(dialect) = crate::sql::Dialect::named(dialect) else {
            return Err(bad(format!(
                "`@values` doesn't know the database `{dialect}`"
            )));
        };
        let (Some(sql), true) = (sql, f.has_self()) else {
            return Err(bad(format!(
                "`@values` goes on a method that has `@sql(...)` too, and `{}` isn't one",
                f.shown()
            )));
        };
        let on = self.sigs[key].params[0].clone();
        self.speaks.insert(on, dialect);
        self.takes_values.insert(
            key.to_string(),
            ValueMark {
                dialect,
                sql: sql - 1,
                with: rest.first().cloned(),
            },
        );
        Ok(())
    }

    /// A driver's block type has what filling a type needs.
    fn row_types_are_whole(&self) -> R<()> {
        for (key, shown, span) in &self.fill_marks {
            let given = &self.sigs[key];
            let with = given
                .params
                .first()
                .and_then(|on| self.method_or_part(on, &self.fills[key]))
                .and_then(|k| self.sigs.get(&k))
                .filter(|s| s.params == given.params);
            let Some((row, true)) = with.and_then(|s| self.row_given(&s.ret)) else {
                return Err(Diag::new(format!("`@fills` needs the method that gives the rows of `{shown}` in blocks"), *span)
                    .help("write `@fills(blocks)` with a method `blocks` of the same type, that takes the same values and gives a `List[Block]!`: docs/databases.md shows a whole driver"));
            };
            for (name, params, ret) in crate::rows::NEEDS {
                let sig = self
                    .method_or_part(&row, name)
                    .and_then(|k| self.sigs.get(&k));
                if sig.is_some_and(|s| s.params[1..] == **params && self.tn(&s.ret) == *ret) {
                    continue;
                }
                let mut ps = vec!["self".to_string()];
                ps.extend(params.iter().enumerate().map(|(i, p)| match (p, i) {
                    (Type::Int, 0) if params.len() == 1 => "column: Int".to_string(),
                    (Type::Int, 0) => "row: Int".to_string(),
                    (Type::Int, _) => "column: Int".to_string(),
                    (_, 0) => "name: String".to_string(),
                    (_, 2) => "field: String".to_string(),
                    _ => "want: String".to_string(),
                }));
                return Err(Diag::new(
                    format!(
                        "`@fills` needs `{}` to have the method `{name}`",
                        self.tn(&row)
                    ),
                    *span,
                )
                .help(format!(
                    "add `fn {name}({}) -> {ret}`: docs/databases.md says what each one does",
                    ps.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// `Row!` or `List[Row]!`: the Row, and whether it's a list.
    fn row_given(&self, ret: &Type) -> Option<(Type, bool)> {
        match self.result_of(ret)? {
            Type::List(x) if matches!(**x, Type::Struct(_)) => Some(((**x).clone(), true)),
            x @ Type::Struct(_) => Some((x.clone(), false)),
            _ => None,
        }
    }

    /// What a call gives where a type is wanted: that type, when the
    /// function's rows can fill it.
    fn rows_as_wanted(&mut self, e: &Expr, key: &str, ret: Type) -> R<Type> {
        let want = self.row_want.remove(&e.id);
        let (Some(want), Some(blocks)) = (want, self.fills.get(key).cloned()) else {
            return Ok(ret);
        };
        let Some((row, many)) = self.row_given(&ret) else {
            return Ok(ret);
        };
        let given = if many {
            Type::List(Box::new(row.clone()))
        } else {
            row.clone()
        };
        // Its rows as they are; or a type that says nothing.
        let as_is = want == given || want == Type::Opt(Box::new(given)) || contains_never(&want);
        if as_is || want == Type::Unit {
            return Ok(ret);
        }
        let item = match (&want, many) {
            (Type::List(x), true) => (**x).clone(),
            (_, true) => {
                return Err(Diag::new(
                    format!(
                        "this gives a list of rows, and {} is wanted here",
                        self.tn(&want)
                    ),
                    e.span,
                )
                .help(format!(
                    "a list is `List[{}]`; for one row, call `one`",
                    self.tn(&want)
                )));
            }
            (Type::Opt(x), false) => (**x).clone(),
            (t, false) => t.clone(),
        };
        if let (Type::List(x), false) = (&item, many) {
            // (A list of moments is one column: an array.)
            let types =
                matches!(**x, Type::Struct(sid) if !is_time_struct(&self.structs[sid].name));
            if types {
                return Err(Diag::new(
                    format!("this gives one row, and {} is wanted here", self.tn(&want)),
                    e.span,
                )
                .help("for a list, call `query`"));
            }
        }
        let is_time = |sid: usize| is_time_struct(&self.structs[sid].name);
        let mut defaults = Vec::new();
        match &item {
            Type::Struct(sid) if !is_time(*sid) && self.structs[*sid].case_of.is_none() => {
                self.all_open(*sid).map_err(|bad| {
                    Diag::new(format!("a row can't be read as {bad}"), e.span)
                        .help("read a type with only the columns, and make yours from it")
                })?;
                let ty = &self.structs[*sid];
                let short = ty.name.rsplit('.').next().unwrap_or(&ty.name);
                for (name, t) in &ty.fields {
                    self.from_column(t).map_err(|bad| {
                        Diag::new(
                            format!("`{}.{name}` can't be read from a column: it's {bad}", self.tn(&item)),
                            e.span,
                        )
                        .help("a field can be text, a number, Bool, Bytes, time.Time, an enum whose cases have no fields, or an optional of those (`String?`); a list, a Map or another type of yours is read from a JSON column")
                    })?;
                    let hidden = qualify(&ty.module, &crate::defaults::hidden(short, name));
                    defaults.push(self.sigs.contains_key(&hidden));
                }
                if ty.fields.is_empty() {
                    return Err(Diag::new(format!("{} has no fields to fill", self.tn(&item)), e.span)
                        .help("give it a field for each column, with the column's name"));
                }
            }
            t => self.from_column(t).map_err(|bad| {
                Diag::new(format!("a row can't be read as {bad}"), e.span)
                    .help("ask for a type of yours with a field for each column, or, for a query with one column, its value: `let count: Int = db.one(\"select count(*) from orders\")`")
            })?,
        }
        // `@values(values, sqlite, query_with)`: that one's blocks.
        let with = self.valued.get(&e.id).and_then(|v| v.with.clone());
        let on = self.sigs[key].params[0].clone();
        let of = |m: &str| self.method_or_part(&on, m);
        let blocks = with
            .and_then(|m| self.fills.get(&of(&m)?).cloned())
            .unwrap_or(blocks);
        let got = match of(&blocks) {
            Some(k) => self.sigs[&k].ret.clone(),
            None => unreachable!("`@fills` names a method that's there"),
        };
        self.rows.insert(
            e.id,
            crate::rows::Filled {
                module: self.module.clone(),
                method: blocks,
                got,
                many,
                want: want.clone(),
                defaults,
            },
        );
        Ok(self.result_type(want))
    }

    /// The driver of the connection `recv` has the functions that write a `t`
    /// for the database (`rows::WRITERS`).
    fn written_by_driver(
        &self,
        recv: &Expr,
        t: &Type,
        dialect: crate::sql::Dialect,
        span: Span,
    ) -> R<()> {
        let on = &self.types[recv.id];
        let Some(home) = self.home_of(on) else {
            return Ok(());
        };
        let is_time = |sid: usize| is_time_struct(&self.structs[sid].name);
        let plain = |x: &Type| match x {
            Type::Str | Type::Int | Type::Float | Type::Decimal | Type::Bool => true,
            Type::Struct(sid) => is_time(*sid),
            x => self.has_text(x),
        };
        for name in crate::rows::writers(t, dialect, &is_time, &plain) {
            let from = brought(&self.brought, &home, name);
            let sig = self.sigs.get(&qualify(from, name));
            let (_, written) = crate::rows::WRITERS
                .iter()
                .find(|(n, _)| *n == name)
                .expect("it's in the list");
            let as_wanted = sig.is_some_and(|s| {
                let takes: Vec<String> = s.params.iter().map(|p| self.tn(p)).collect();
                let gives = self.tn(&s.ret);
                let gives = gives.rsplit('.').next().unwrap_or(&gives);
                let shape = format!("({}) -> {gives}", takes.join(", "));
                !s.private && shape == shape_of(written)
            });
            if !as_wanted {
                return Err(Diag::new(
                    format!("the driver of `{}` can't send {} yet", self.tn(on), self.tn(t)),
                    span,
                )
                .help(format!(
                    "in a driver, the file of the connection has `{written}`, or imports it by name: docs/databases.md, \"Writing a driver\""
                )));
            }
        }
        Ok(())
    }

    /// The method `name` of `t`, in its own file or in another one that's a
    /// part of the type.
    fn method_or_part(&self, t: &Type, name: &str) -> Option<String> {
        let own = self.method_name(t, name);
        own.filter(|k| self.sigs.contains_key(k)).or_else(|| {
            let added = self.extended.get(&(t.clone(), name.to_string()))?;
            added.iter().find(|k| self.parts.contains_key(*k)).cloned()
        })
    }

    /// Can one column's value be a `t`? Err says what `t` is.
    fn from_column(&self, t: &Type) -> Result<(), String> {
        let is_time = |sid: usize| is_time_struct(&self.structs[sid].name);
        let inner = match t {
            Type::Opt(x) => &**x,
            t => t,
        };
        if crate::rows::reader(inner, &is_time).is_some() || self.has_text(inner) {
            return Ok(());
        }
        match inner {
            Type::List(_) | Type::Map(..) | Type::Struct(_) => {
                self.encodable(inner, &mut Vec::new())
            }
            _ => Err(self.tn(t)),
        }
    }

    /// `db.query("... where city = {city}")`: the `{...}` are values, sent
    /// apart from the SQL.
    #[allow(clippy::too_many_arguments)]
    fn values_in_sql(
        &mut self,
        e: &Expr,
        recv: &Expr,
        args: &[Arg],
        params: &[Type],
        ret: &Type,
        mark: &ValueMark,
        shown: &str,
    ) -> R<()> {
        use crate::sql::Misplaced;
        for (i, (a, p)) in args.iter().zip(&params[1..]).enumerate() {
            if i != mark.sql {
                self.coerce(&a.value, p, &format!("argument {} of `{shown}`", i + 1))?;
            }
        }
        let sql = &args[mark.sql].value;
        let mut text = String::new();
        let mut given: Vec<&Expr> = Vec::new();
        // A zero byte marks the values here, and ends the SQL for a database.
        let written = match &sql.kind {
            ExprKind::Str(s) => s.contains(crate::sql::HOLE),
            ExprKind::Interp(parts) => parts
                .iter()
                .any(|p| matches!(p, InterpPart::Lit(s) if s.contains(crate::sql::HOLE))),
            _ => false,
        };
        if written {
            return Err(Diag::new("SQL can't have a zero byte in it", sql.span)
                .help("give the text apart from the SQL, as a value: `where name = {name}`"));
        }
        match &sql.kind {
            ExprKind::Str(s) => text.push_str(s),
            ExprKind::Interp(parts) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => text.push_str(s),
                        InterpPart::Expr(x) => {
                            text.push(crate::sql::HOLE);
                            given.push(x);
                        }
                    }
                }
            }
            _ => {
                self.coerce(sql, &Type::Str, &format!("the SQL of `{shown}`"))?;
                return Err(Diag::new(
                    format!("`{shown}` needs its list of values here, since the SQL isn't written in the call"),
                    e.span,
                )
                .help("add the list, `[]` if the SQL takes none; or write the SQL in the call, with its values in it: `where city = {city}`"));
            }
        }
        self.types[sql.id] = Type::Str;
        let mut holes = Vec::new();
        for x in &given {
            let t = self.expr(x, true)?;
            self.from_column(&t).map_err(|bad| {
                Diag::new(format!("{bad} can't be a value in SQL"), x.span)
                    .help("a value is text, a number, Bool, Bytes, time.Time, an enum whose cases have no fields, an optional of those, or a list of them for `in ({ids})`; other types are sent as JSON text")
            })?;
            self.written_by_driver(recv, &t, mark.dialect, x.span)?;
            holes.push(t);
        }
        let list = match mark.dialect {
            crate::sql::Dialect::Postgres => "$1",
            _ => "?",
        };
        match crate::sql::misplaced(&text, mark.dialect) {
            None => {}
            Some(Misplaced::Param(..)) => {
                return Err(Diag::new(format!("the SQL has a `{list}`, but `{shown}` got no list of values"), sql.span)
                    .help("put the value where it goes, `where city = {city}`, or give the list after the SQL"));
            }
            Some(Misplaced::Quoted(n)) => {
                return Err(Diag::new("this value is inside quotes, where the database reads only text", given[n].span)
                    .help("take the quotes away: `where city = {city}`; for a part of a text, build it first: `let start = \"{name}%\"`, then `where name like {start}`"));
            }
            Some(Misplaced::Comment(n)) => {
                return Err(Diag::new("this value is inside a comment, which begins with `--` or `/*`: it would never be sent", given[n].span)
                    .help("take the comment out, or the value: `-- and city = ...`"));
            }
            Some(Misplaced::Name(n, place)) => {
                return Err(Diag::new(format!("a value can't go {place}: the database needs a name there"), given[n].span)
                    .help(format!("write the name in the SQL. To choose between some, take a text of your own for each (`let order = if newest {{ \"id desc\" }} else {{ \"id\" }}`) and give the list of values too: then every `{{...}}` is part of the SQL, and the values go in the list (`{list}`)")));
            }
        }
        let on = self.types[recv.id].clone();
        let driver = match &on {
            Type::Struct(sid) => self.structs[*sid].module.clone(),
            _ => String::new(),
        };
        self.valued.insert(
            e.id,
            crate::rows::Valued {
                module: self.module.clone(),
                dialect: mark.dialect,
                driver,
                with: mark.with.clone(),
                sql: mark.sql,
                holes,
                on,
                ret: ret.clone(),
            },
        );
        Ok(())
    }

    /// Code here may call `module`'s `private fn`s: its own, or the ones of
    /// the module this test file tests.
    /// Is the field `name` of the type `sid` closed to the code being checked:
    /// private, and this isn't the type's file, a part of the type (`extend`)
    /// or a test of the same project?
    fn closed(&self, sid: usize, name: &str) -> bool {
        let Some(names) = self.private_fields.get(&sid) else {
            return false;
        };
        let t = &self.structs[sid];
        let own = qualify(&t.module, bare(&t.name));
        names.iter().any(|n| n == name)
            && !self.made
            && !self.may_call_private(&t.module)
            && self.method_owner.as_ref() != Some(&own)
    }

    /// The fields of `sid` that this code may use, for a help line.
    fn open_fields(&self, sid: usize) -> String {
        let names = self.structs[sid].fields.iter().map(|(n, _)| n.as_str());
        let open: Vec<_> = names.filter(|n| !self.closed(sid, n)).collect();
        match open.len() {
            0 => "it has none that other files can use: call its functions".into(),
            _ => format!("its fields are: {}", open.join(", ")),
        }
    }

    /// An error when it has a private field: nothing but its own file makes
    /// such a value, or takes it apart.
    fn all_open(&self, sid: usize) -> Result<(), String> {
        match self.private_fields.get(&sid) {
            Some(names) => Err(format!(
                "`{}` (its field `{}` is private)",
                self.structs[sid].name, names[0]
            )),
            None => Ok(()),
        }
    }

    /// `account.cents` in another file, when the field `cents` is private.
    fn private_field(&self, sid: usize, field: &str, span: Span) -> Diag {
        let t = &self.structs[sid];
        let of = match t.module.rsplit('/').next().unwrap_or(&t.module) {
            "" => "the file that declares it".to_string(),
            m => format!("the `{m}` module"),
        };
        let shown = format!("the field `{field}` of `{}` is private to {of}", t.name);
        Diag::new(shown, span).help(format!(
            "it's a part that may change without notice: use the functions `{}` offers",
            bare(&t.name)
        ))
    }

    /// Another file can't give a private field its value, nor leave out one
    /// without a default (defaults.rs wrote those that have one).
    fn only_open_given(&self, sid: usize, args: &[Arg], span: Span) -> R<()> {
        let fields = &self.structs[sid].fields;
        if !fields.iter().any(|(n, _)| self.closed(sid, n)) {
            return Ok(());
        }
        let mut given = HashSet::new();
        for (i, a) in args.iter().enumerate() {
            let field = match (&a.name, fields.get(i)) {
                (Some((n, _)), _) | (None, Some((n, _))) => n.as_str(),
                (None, None) => break, // too many: said later
            };
            given.insert(field);
            let by_default = match &a.value.kind {
                ExprKind::Call { name, .. } | ExprKind::Method { name, .. } => {
                    crate::defaults::is_hidden(name)
                }
                _ => false,
            };
            if self.closed(sid, field) && !by_default {
                let at = a.name.as_ref().map_or(a.value.span, |(_, s)| *s);
                return Err(self.private_field(sid, field, at));
            }
        }
        let mut names = fields.iter().map(|(n, _)| n.as_str());
        let Some(n) = names.find(|n| self.closed(sid, n) && !given.contains(n)) else {
            return Ok(());
        };
        let shown = &self.structs[sid].name;
        Err(Diag::new(
            format!("a `{shown}` can't be made here: its field `{n}` is private"),
            span,
        )
        .help(format!(
            "only its own file gives `{n}` a value: use a function there that makes one, or give the field a default, `private {n}: Type = value`"
        )))
    }

    fn may_call_private(&self, module: &str) -> bool {
        module == self.module || (self.module.is_empty() && self.open_privates.contains(module))
    }

    /// An error when `key` is a `private` type of another file, or a case of
    /// one.
    fn may_name(&self, key: &str, shown: &str, span: Span) -> R<()> {
        match self.private_types.get(key) {
            Some(module) if !self.may_call_private(module) => Err(private_fn(shown, module, span)),
            _ => Ok(()),
        }
    }

    /// The function behind method `name` of a value of type `t`: one of its
    /// own, or one that this file, or a module it imports, adds with `extend`.
    fn method_key(&self, t: &Type, name: &str, span: Span) -> R<Option<String>> {
        let key = self.any_key(t, name, span)?.or_else(|| {
            // One that an interface brings, or that a `T: Cache` must have.
            let mine = self.implements.iter().filter(|(x, ..)| x == t);
            mine.filter_map(|(_, eid, _)| self.own_fn(&Type::Enum(*eid), name))
                .next()
        });
        let method = key.as_ref().and_then(|k| self.sigs[k].method.as_ref());
        if let Some(m) = method.filter(|m| m.on_type) {
            return Err(Diag::new(
                format!("`{name}` is a function of the type `{}`, not of a value", m.owner),
                span,
            )
            .help(format!(
                "call it on the type: `{}.{name}(...)`; to use the value inside it, give it `self` first: `fn {name}(self, ...)`",
                m.owner
            )));
        }
        Ok(key)
    }

    /// `Order` in `Order.find(1)`, or `models.Order`: the type it names, and
    /// how it's written.
    fn type_meant(&self, e: &Expr) -> R<Option<(Type, String)>> {
        let (key, shown, span) = match &e.kind {
            ExprKind::Var(n) if self.lookup(n).is_none() => {
                (qualify(&self.module, n), n.clone(), e.span)
            }
            ExprKind::Field {
                base,
                name,
                name_span,
            } => match &base.kind {
                ExprKind::Var(m) => match self.module_meant(m, base.span) {
                    // A listed name is shown as the file writes it.
                    Some(target) if base.span.start == base.span.end => {
                        (qualify(&target, name), name.clone(), *name_span)
                    }
                    Some(target) => (qualify(&target, name), qualify(m, name), *name_span),
                    None => return Ok(None),
                },
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let t = match (self.struct_ids.get(&key), self.enum_ids.get(&key)) {
            (Some(&sid), _) if self.structs[sid].case_of.is_none() => Type::Struct(sid),
            (_, Some(&eid)) => Type::Enum(eid),
            _ => return Ok(None),
        };
        self.may_name(&key, &shown, span)?;
        Ok(Some((t, shown)))
    }

    /// The function `name` of type `t`, for `Order.find`.
    fn type_fn(&mut self, t: &Type, shown: &str, name: &str, span: Span) -> R<String> {
        let found = self.any_key(t, name, span)?;
        let method = found.as_ref().and_then(|k| self.sigs[k].method.as_ref());
        if let (Some(key), Some(m)) = (&found, method.filter(|m| m.on_type)) {
            if m.private && !self.made && self.method_owner != self.owner_of(key) {
                return Err(Diag::new(
                    format!("`{shown}.{name}` is private to `{}`", m.owner),
                    span,
                )
                .help(format!(
                    "only the functions and methods of `{}` can call it",
                    m.owner
                )));
            }
            let key = key.clone();
            if crate::edition::reserved(name).is_some() {
                self.reserved_calls.push((span, key.clone()));
            }
            return Ok(key);
        }
        let value = bare(shown).to_lowercase();
        if method.is_some() {
            return Err(Diag::new(
                format!("`{name}` is a method: it's called on a value, not on the type `{shown}`"),
                span,
            )
            .help(format!(
                "call it on a `{shown}` you have, like `{value}.{name}(...)`"
            )));
        }
        if let Type::Enum(eid) = t {
            let cases = &self.enums[*eid].cases;
            if cases.iter().any(|&s| bare(&self.structs[s].name) == name) {
                let written = self.case_here(&self.enums[*eid].module, name);
                let written = written.unwrap_or(name.to_string());
                return Err(
                    Diag::new(format!("a case is written without `{shown}.`"), span)
                        .help(format!("write `{written}`")),
                );
            }
        }
        let has = self.type_fns(t);
        let d = Diag::new(format!("the type `{shown}` has no function `{name}`"), span);
        let no_text = match (t, name) {
            (Type::Enum(eid), "from" | "all") => self.no_text_help(*eid),
            _ => None,
        };
        if let Some(why) = no_text {
            return Err(d.help(why.replace("has a text", "has `from` and `all`")));
        }
        Err(
            if let Some(close) = did_you_mean(name, has.iter().map(String::as_str)) {
                d.help(format!("did you mean `{shown}.{close}`?"))
            } else if !has.is_empty() {
                d.help(format!("it has: {}", has.join(", ")))
            } else {
                d.help(format!(
                    "write it inside `{shown}`, without `self`: `fn {name}(...) -> {} {{ ... }}`",
                    bare(shown)
                ))
            },
        )
    }

    /// The functions a type offers, by name.
    fn type_fns(&self, t: &Type) -> Vec<String> {
        let mut has: Vec<(usize, String)> = self
            .sigs
            .iter()
            .filter_map(|(k, s)| {
                let m = s.method.as_ref().filter(|m| m.on_type && !m.private)?;
                let added = self.extended.get(&(t.clone(), m.name.clone()));
                let own = self.method_name(t, &m.name);
                let its = own.as_ref() == Some(k)
                    || self.enum_key(t, &m.name).as_ref() == Some(k)
                        && !own.is_some_and(|o| self.sigs.contains_key(&o))
                    || m.mark.is_some() && added.is_some_and(|a| a.contains(k));
                its.then(|| (s.order, m.name.clone()))
            })
            .collect();
        has.sort();
        has.into_iter().map(|(_, n)| n).collect()
    }

    /// `status.text()`, `Status.from(text)`, `Status.all()`: what every enum
    /// with a text has (enums.rs), when nothing else has that name.
    fn enum_key(&self, t: &Type, name: &str) -> Option<String> {
        let Type::Enum(eid) = t else { return None };
        let key = crate::enums::hidden(&self.enums[*eid].name, name);
        let sig = self.sigs.get(&key)?;
        sig.method.is_some().then_some(key)
    }

    fn any_key(&self, t: &Type, name: &str, span: Span) -> R<Option<String>> {
        let found = self.written_key(t, name, span)?;
        Ok(found.or_else(|| self.enum_key(t, name)))
    }

    /// The function called `name` that `t` has, or that this file sees added.
    fn written_key(&self, t: &Type, name: &str, span: Span) -> R<Option<String>> {
        if let Some(key) = self.method_name(t, name) {
            if self.sigs.contains_key(&key) {
                return Ok(Some(key));
            }
        }
        let Some(all) = self.extended.get(&(t.clone(), name.to_string())) else {
            return Ok(None);
        };
        let here: Vec<&String> = all
            .iter()
            .filter(|k| {
                let (module, method) = (&self.sigs[*k].module, &self.sigs[*k].method);
                let private = method.as_ref().is_some_and(|m| m.private);
                let marked = method.as_ref().is_some_and(|m| m.mark.is_some());
                let part = self.parts.contains_key(*k);
                *module == self.module || marked || part || !private && self.imports_as(module)
            })
            .collect();
        if let [one, two, ..] = here[..] {
            let named = |k: &String| match self.sigs[k].module.as_str() {
                "" => "this file".to_string(),
                m => format!("`{m}`"),
            };
            return Err(Diag::new(
                format!(
                    "`{name}` could be two methods: {} and {} both add one to {}",
                    named(one),
                    named(two),
                    self.tn(t)
                ),
                span,
            )
            .help(match self.sigs[two].module.as_str() {
                "" => "rename this file's own".to_string(),
                m => {
                    let m = self.written_as(m);
                    format!("say which one: `{m}.{name}(...)`, with the value first inside the parentheses")
                }
            }));
        }
        Ok(here.first().map(|k| k.to_string()))
    }

    /// The file that declares `t`.
    fn home_of(&self, t: &Type) -> Option<String> {
        match t {
            Type::Struct(sid) => Some(self.structs[*sid].module.clone()),
            Type::Enum(eid) => Some(self.enums[*eid].module.clone()),
            _ => None,
        }
    }

    /// The method `name`, with types of its own, that an `extend` this file
    /// sees adds to `t`. (Its copies are found as the others are: this is for
    /// the first call with these types.)
    fn added_template(&mut self, t: &Type, name: &str, span: Span) -> R<Option<String>> {
        let templates = self.templates.clone();
        let home = self.home_of(t);
        let mut found: Vec<&String> = Vec::new();
        let mut unseen = None;
        for (key, f) in &templates.funcs {
            let Some(m) = f.method.as_ref() else { continue };
            if !m.extends || m.on_type || m.name != name {
                continue;
            }
            let part = home
                .as_ref()
                .is_some_and(|h| self.import_of(h, &f.module).is_some());
            let seen = f.module == self.module || part || !m.private && self.imports_as(&f.module);
            if !seen && (m.private || f.module.is_empty()) {
                continue;
            }
            let unknown = vec![Type::Never; f.generics.len()];
            let on = self.in_template(&f.module, &f.generics, &unknown, |c| {
                c.resolve(&f.params[0].ty)
            })?;
            if on != *t {
                continue;
            }
            if seen {
                found.push(key);
            } else {
                unseen = unseen.max(Some(&f.module));
            }
        }
        if let (true, Some(m)) = (found.is_empty(), unseen) {
            let d = Diag::new(format!("{} has no method `{name}` here", self.tn(t)), span);
            return Err(d.help(format!(
                "`{m}` adds one: `import {m}` at the top of this file"
            )));
        }
        found.sort();
        if let [one, two, ..] = found[..] {
            let of = |k: &String| match templates.funcs[k].module.as_str() {
                "" => "this file".to_string(),
                m => format!("`{m}`"),
            };
            return Err(Diag::new(
                format!(
                    "`{name}` could be two methods: {} and {} both add one to {}",
                    of(one),
                    of(two),
                    self.tn(t)
                ),
                span,
            )
            .help("import only one of the two in this file, or rename one of the methods"));
        }
        Ok(found.first().map(|k| k.to_string()))
    }

    /// `web.wants_json(req)`: the method that `module` adds with `extend`,
    /// said with the module's name. It's how to choose when two add one
    /// under the same name.
    fn added_by(
        &mut self,
        module: &str,
        name: &str,
        shown: &str,
        span: Span,
        args: &[Arg],
    ) -> R<Option<String>> {
        let adds = |k: &String| {
            let sig = &self.sigs[k];
            let method = sig.method.as_ref();
            sig.module == module && method.is_some_and(|m| m.extends && !m.private && !m.on_type)
        };
        let known = self.sigs.contains_key(&qualify(module, name));
        let any = self
            .extended
            .iter()
            .find_map(|((_, n), all)| all.iter().find(|k| n == name && adds(k)))
            .cloned();
        let (Some(any), false) = (any, known) else {
            return Ok(None);
        };
        let Some(first) = args.first() else {
            let owner = &self.sigs[&any].method.as_ref().unwrap().owner;
            return Err(
                Diag::new(format!("`{shown}` needs the value it's for"), span).help(format!(
                    "`{shown}` is a method added to {owner}: put the {owner} first, inside the parentheses"
                )),
            );
        };
        let t = self.expr(&first.value, true)?;
        let found = self
            .extended
            .get(&(t.clone(), name.to_string()))
            .and_then(|all| all.iter().find(|k| self.sigs[*k].module == module))
            .cloned();
        let Some(key) = found else {
            let owner = &self.sigs[&any].method.as_ref().unwrap().owner;
            return Err(Diag::new(
                format!("`{shown}` is for a {owner}, but this is {}", self.tn(&t)),
                first.value.span,
            )
            .help(format!("`{shown}` is a method added to {owner}")));
        };
        if self.sigs[&key].method.as_ref().unwrap().var {
            return Err(Diag::new(
                format!("`{shown}` is a `var fn`: it changes the value it's called on"),
                span,
            )
            .help(format!("call it on the value: `x.{name}(...)`")));
        }
        Ok(Some(key))
    }

    /// The error for a method that some module adds to `t`, but none that
    /// this file imports.
    fn not_imported(&self, t: &Type, name: &str, span: Span) -> Option<Diag> {
        let all = self.extended.get(&(t.clone(), name.to_string()))?;
        let private = |k: &String| self.sigs[k].method.as_ref().is_some_and(|m| m.private);
        let key = all.iter().find(|k| !private(k))?;
        let module = &self.sigs[key].module;
        let d = Diag::new(format!("{} has no method `{name}` here", self.tn(t)), span);
        Some(match module.as_str() {
            "" => d.help("the program's main file adds one, which only that file can use: move it to a file of its own, and import that"),
            m => d.help(format!("`{m}` adds one: `import {m}` at the top of this file")),
        })
    }

    /// The name of the function behind a method written inside `t` itself.
    fn method_name(&self, t: &Type, name: &str) -> Option<String> {
        let (module, owner) = match t {
            Type::Struct(sid) => (&self.structs[*sid].module, &self.structs[*sid].name),
            Type::Enum(eid) => (&self.enums[*eid].module, &self.enums[*eid].name),
            _ => return None,
        };
        Some(qualify(module, &format!("{}${name}", bare(owner))))
    }

    /// What `module` calls `global`, if it imports it.
    fn import_of(&self, module: &str, global: &str) -> Option<String> {
        let of = |w: &&String| {
            let g = self.aliases.get(module).and_then(|a| a.get(*w));
            g.unwrap_or(w) == global
        };
        self.imports.get(module)?.iter().find(of).cloned()
    }

    /// Whose private methods the method behind `key` may call: the type's,
    /// for a method in the type or in a part of it.
    fn owner_of(&self, key: &str) -> Option<String> {
        let sig = self.sigs.get(key)?;
        let m = sig.method.as_ref()?;
        let part = self.parts.get(key).cloned();
        Some(part.unwrap_or_else(|| owner_key(&sig.module, m)))
    }

    /// Notes `f`, a method that `extend` adds to `t`. It only adds: a name
    /// the type has already stays what it is.
    fn extension(&mut self, f: &Func, m: &Method, t: &Type, key: &str) -> R<()> {
        let (home, shown) = match t {
            Type::Struct(sid) => (
                Some(&self.structs[*sid].module),
                &self.structs[*sid].fields[..],
            ),
            Type::Enum(eid) => (Some(&self.enums[*eid].module), &[][..]),
            _ => (None, &[][..]),
        };
        if home == Some(&f.module) && m.mark.is_some() {
            return Ok(()); // found as the type's own
        }
        if home == Some(&f.module) {
            return Err(Diag::new(
                format!("`{}` is a type of this file", m.owner),
                f.params.first().map_or(f.name_span, |p| p.ty.span()),
            )
            .help(format!(
                "write `{}` inside it: `extend` is for the types of other files",
                m.name
            )));
        }
        // (`plus`, of the copy `plus[Int]`.)
        let name = m.name.split('[').next().unwrap_or_default();
        let field = shown.iter().any(|(n, _)| n == name);
        let own = is_builtin_method(t, name)
            || match t {
                Type::List(_) => {
                    matches!(name, "sort_by" | "sort_with" | "map" | "filter")
                        || LIST_TOOLS.iter().any(|tool| tool.name == name)
                }
                Type::Chan(_) => matches!(
                    name,
                    "send" | "send_within" | "receive" | "receive_within" | "close"
                ),
                Type::Proc => self.own_methods.contains(&format!("process.{name}")),
                _ => self
                    .method_name(t, name)
                    .is_some_and(|k| self.own_methods.contains(&k)),
            };
        if field || own {
            return Err(Diag::new(
                format!("`{}` has a {} named `{name}` already", m.owner, if field { "field" } else { "method" }),
                f.name_span,
            )
            .help("`extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name"));
        }
        let added = (t.clone(), m.name.clone());
        // A type over several files: its own imports those with the rest.
        if let Some((home, w)) = home.and_then(|h| Some((h, self.import_of(h, &f.module)?))) {
            let twin = |k: &&String| self.parts.contains_key(*k);
            let before = self.extended.get(&added).into_iter().flatten().find(twin);
            if let Some(k) = before {
                return Err(Diag::new(
                    format!("`{}` has a method named `{}` already", m.owner, m.name),
                    f.name_span,
                )
                .help(format!(
                    "`{}` adds it, and both files are parts of the type: rename one of the two",
                    self.sigs[k].module
                )));
            }
            self.used_imports.borrow_mut().insert((home.clone(), w));
            let owner = self.tn(t);
            self.parts.insert(key.to_string(), owner);
        }
        self.extended
            .entry(added)
            .or_default()
            .push(key.to_string());
        Ok(())
    }

    /// `orders.show` without parentheses: a function that calls the method on
    /// this value, copied now as a closure copies what it uses. None when
    /// `name` isn't a method.
    fn method_value(&mut self, e: &Expr, base: &Type, name: &str, span: Span) -> R<Option<Type>> {
        let Some(key) = self.method_key(base, name, span)? else {
            return Ok(None);
        };
        let sig = &self.sigs[&key];
        let m = sig.method.clone().expect("a method");
        if m.private && !self.made && self.method_owner != self.owner_of(&key) {
            return Err(Diag::new(
                format!("`{}` is a private method of `{}`", m.name, m.owner),
                span,
            )
            .help(format!("only `{}`'s own methods can use it", m.owner)));
        }
        if m.var {
            return Err(Diag::new(
                format!("`{name}` changes its value (`var fn`), so it can't be used as a value"),
                span,
            )
            .help(format!("a function value works on a copy, and the change would be lost: call it, `.{name}(...)`")));
        }
        if sig.params.contains(&Type::Json) {
            return Err(Diag::new(
                format!("`{name}` takes a `Json` parameter, so it can't be used as a value"),
                span,
            )
            .help(format!("call it: `.{name}(value)`")));
        }
        let (params, ret) = (sig.params[1..].to_vec(), sig.ret.clone());
        // One with its body in an interface: the value goes in it, as in a call.
        if let (Type::Enum(eid), ExprKind::Field { base: on, .. }) =
            (sig.params[0].clone(), &e.kind)
        {
            if self.has_interface(base, eid) {
                self.put_in(on, base, eid, Inside::Nothing);
            }
        }
        let sig = &self.sigs[&key];
        // So that owntext.rs sees a function with a parameter that is code.
        self.fnrefs[e.id] = Some(sig.sym.clone());
        self.adapted.insert(
            e.id,
            Adapted {
                module: self.module.clone(),
                params: params.clone(),
                ret: ret.clone(),
                method: true,
            },
        );
        Ok(Some(Type::Func(params, Box::new(ret))))
    }

    /// The help for a method used as a value where its answer was meant:
    /// `order.total` without its `()`.
    fn uncalled(&self, e: &Expr) -> Option<String> {
        let (ExprKind::Field { name, .. }, Some(a)) = (&e.kind, self.adapted.get(&e.id)) else {
            return None;
        };
        let gives = if a.params.is_empty() { "()" } else { "(...)" };
        a.method
            .then(|| format!("`{name}` is a method: call it with parentheses, `.{name}{gives}`"))
    }

    /// A function that can't fail, where one that may is wanted: it fits, in
    /// a function that gives its answer as a success.
    fn fits_function(&mut self, e: &Expr, t: &Type, want: &Type) -> bool {
        let (Type::Func(params, ret), Type::Func(wanted, may_fail)) = (t, want) else {
            return false;
        };
        if params != wanted || self.result_of(may_fail) != Some(&**ret) {
            return false;
        }
        let module = self.module.clone();
        let a = self.adapted.entry(e.id).or_insert(Adapted {
            module,
            params: params.clone(),
            ret: Type::Unit,
            method: false,
        });
        a.ret = (**may_fail).clone();
        true
    }

    /// What `rule.test(5)` calls, `test` being a field of the type of `rule`
    /// that holds a function, or `checks[0](5)`: its type.
    fn held(&self, recv: &Type, name: &str) -> Option<Type> {
        if name == held::CALL {
            return Some(recv.clone());
        }
        let Type::Struct(sid) = recv else {
            return None;
        };
        let fields = &self.structs[*sid].fields;
        let (_, t) = fields.iter().find(|(n, _)| n == name)?;
        (matches!(t, Type::Func(..)) || may_be_missing(t)).then(|| t.clone())
    }

    /// Calls a function that isn't in a variable (held.rs).
    fn held_call(&mut self, e: &Expr, recv: &Expr, held: &Type, args: &[Arg]) -> R<Type> {
        let ExprKind::Method { name, .. } = &e.kind else {
            unreachable!("only methods hold one")
        };
        let before = short_text(recv);
        let shown = match before {
            Some(b) if name == held::CALL => b,
            Some(b) => format!("{b}.{name}"),
            None if name == held::CALL => "this function".into(),
            None => name.clone(),
        };
        let at = Span::to(
            recv.span,
            if name == held::CALL {
                recv.span
            } else {
                e.span
            },
        );
        if may_be_missing(held) {
            return Err(uncallable_yet(&shown, at));
        }
        let Type::Func(params, ret) = held else {
            return Err(Diag::new(
                format!(
                    "this is {}, not a function: it can't be called",
                    self.tn(held)
                ),
                recv.span,
            )
            .help("remove the last `(...)` to use the value"));
        };
        if params.len() == 8 {
            return Err(Diag::new(
                format!(
                    "`{shown}` has 8 parameters: that's one too many to call it where it's kept"
                ),
                at,
            )
            .help("put it in a variable first: `let f = ...`, then `f(...)`"));
        }
        self.value_args(&shown, params, args, e.span)?;
        let written = self.as_written(held, e.span);
        self.asked.held.insert(e.id, written);
        Ok((**ret).clone())
    }

    /// `spawn f(3)`, `f` being a variable: a call as `rule.test(3)` is.
    fn spawns_held(&mut self, call: &Expr) {
        let ExprKind::Call { name, .. } = &call.kind else {
            return;
        };
        if matches!(self.callees[call.id], Some(Callee::Indirect)) {
            if let Some(t) = self.lookup(name).map(|l| l.ty.clone()) {
                let written = self.as_written(&t, call.span);
                self.asked.held.insert(call.id, written);
                self.callees[call.id] = None;
            }
        }
    }

    /// The arguments of a call through a function value: in order, unnamed.
    fn value_args(&mut self, name: &str, params: &[Type], args: &[Arg], span: Span) -> R<()> {
        no_named(args)?;
        if args.len() != params.len() {
            return Err(Diag::new(
                format!(
                    "`{name}` takes {} argument(s), but {} were given",
                    params.len(),
                    args.len()
                ),
                span,
            )
            .help("pass exactly the values its type lists, in order"));
        }
        for (i, (a, p)) in args.iter().zip(params).enumerate() {
            self.coerce(&a.value, p, &format!("argument {} of `{name}`", i + 1))?;
        }
        Ok(())
    }

    /// A function named as a value (`http.serve(8080, route)`).
    fn fn_value(&mut self, e: &Expr, key: &str, shown: &str) -> R<Type> {
        let sig = &self.sigs[key];
        if sig.private && !self.may_call_private(&sig.module) {
            return Err(private_fn(shown, &sig.module, e.span));
        }
        if sig.ext {
            return Err(Diag::new(
                format!("`{shown}` is implemented in C and cannot be used as a value"),
                e.span,
            )
            .help(format!("call it directly: `{shown}(...)`")));
        }
        if sig.params.contains(&Type::Json) {
            return Err(Diag::new(
                format!("`{shown}` takes a `Json` parameter, so it cannot be used as a value"),
                e.span,
            )
            .help(format!("call it directly: `{shown}(value)`")));
        }
        let t = Type::Func(sig.params.clone(), Box::new(sig.ret.clone()));
        self.fnrefs[e.id] = Some(sig.sym.clone());
        Ok(t)
    }

    fn construct(&mut self, sid: usize, args: &[Arg], span: Span) -> R<Type> {
        let fields = self.structs[sid].fields.clone();
        let name = self.structs[sid].name.clone();
        self.only_open_given(sid, args, span)?;
        let named = args.iter().filter(|a| a.name.is_some()).count();
        if named != 0 && named != args.len() {
            return Err(Diag::new("the values with a name come last", span)
                .help("first the ones in order, then the named ones: `User(\"Ana\", age: 31)`"));
        }
        if named > 0 && args.len() < fields.len() {
            let missing: Vec<&str> = fields
                .iter()
                .map(|(n, _)| n.as_str())
                .filter(|n| {
                    !args
                        .iter()
                        .any(|a| a.name.as_ref().is_some_and(|(g, _)| g == n))
                })
                .collect();
            let given_all = args.iter().all(|a| {
                a.name
                    .as_ref()
                    .is_some_and(|(g, _)| fields.iter().any(|(f, _)| f == g))
            });
            if given_all && !missing.is_empty() {
                return Err(Diag::new(
                    format!(
                        "`{name}` needs a value for {}",
                        missing
                            .iter()
                            .map(|m| format!("`{m}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    span,
                )
                .help(format!(
                    "add {}, or give {} a default in the type: `{}: Type = value`",
                    missing
                        .iter()
                        .map(|m| format!("`{m}: ...`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    if missing.len() == 1 { "it" } else { "them" },
                    missing[0]
                )));
            }
        }
        // Which field each value is for: a wrong name is said before a wrong count.
        let mut seen = vec![false; fields.len()];
        let mut places = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let fi = match &a.name {
                None if i < fields.len() => i,
                None => break,
                Some((n, s)) => match fields.iter().position(|(f, _)| f == n) {
                    Some(fi) => fi,
                    None => {
                        return Err(Diag::new(format!("`{name}` has no field `{n}`"), *s)
                            .help(self.open_fields(sid)))
                    }
                },
            };
            if seen[fi] {
                return Err(Diag::new(
                    format!("field `{}` is given twice", fields[fi].0),
                    a.value.span,
                )
                .help("give each field one value"));
            }
            seen[fi] = true;
            places.push(fi);
        }
        if args.len() != fields.len() {
            let list: Vec<_> = fields.iter().map(|(n, _)| n.as_str()).collect();
            return Err(Diag::new(
                format!(
                    "`{name}` has {} field(s), but {} value(s) were given",
                    fields.len(),
                    args.len()
                ),
                span,
            )
            .help(format!(
                "give every field a value: {name}({}); fields with a default can be left out: the last ones, or any when the others are named",
                list.iter()
                    .map(|n| format!("{n}: ..."))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        for (a, fi) in args.iter().zip(places) {
            self.coerce(
                &a.value,
                &fields[fi].1,
                &format!("field `{}`", fields[fi].0),
            )?;
        }
        Ok(match self.structs[sid].case_of {
            Some((eid, _)) => Type::Enum(eid),
            None => Type::Struct(sid),
        })
    }

    /// The first type inside `t` that has no `==`: a function, a channel, a
    /// process, a result.
    fn no_equality(&self, t: &Type, seen: &mut HashSet<Type>) -> Option<Type> {
        match t {
            Type::Int
            | Type::Float
            | Type::Decimal
            | Type::Bool
            | Type::Byte
            | Type::Str
            | Type::Bytes
            | Type::Never => None,
            Type::Opt(x) | Type::List(x) => self.no_equality(x, seen),
            Type::Map(_, v) => self.no_equality(v, seen),
            Type::Enum(_) if self.is_received(t) || self.result_of(t).is_some() => Some(t.clone()),
            Type::Struct(_) | Type::Enum(_) => {
                if !seen.insert(t.clone()) {
                    return None;
                }
                let sids = match t {
                    Type::Struct(sid) => vec![*sid],
                    Type::Enum(eid) => self.enums[*eid].cases.clone(),
                    _ => unreachable!(),
                };
                sids.iter()
                    .flat_map(|s| self.structs[*s].fields.iter())
                    .find_map(|(_, ft)| self.no_equality(ft, seen))
            }
            _ => Some(t.clone()),
        }
    }

    /// A list that a method changes is in a `var` of this function.
    fn edited_list(&mut self, recv: &Expr, name: &str) -> R<()> {
        let Some(place) = as_place(recv) else {
            return Err(Diag::new(
                format!("`{name}` needs a list stored in a `var`"),
                recv.span,
            )
            .help(format!(
                "store the list in a variable first: `var xs = make()`, then `xs.{name}(...)`"
            )));
        };
        if self.captured(place.root) {
            return Err(self.captured_change(place.root, place.root_span));
        }
        match self.lookup(place.root) {
            Some(l) if l.mutable => Ok(()),
            _ => Err(Diag::new(
                format!("cannot modify `{}`: it was declared with `let`", place.root),
                place.root_span,
            )
            .help(format!(
                "`{name}` changes the list itself: declare it with `var {} = ...`",
                place.root
            ))),
        }
    }

    /// `xs.sort()`, `xs.contains(v)`...: a method of `LIST_TOOLS`.
    fn list_tool(
        &mut self,
        e: &Expr,
        recv: &Expr,
        name: &str,
        item: &Type,
        args: &[Arg],
    ) -> R<Type> {
        no_named(args)?;
        // `out.append(...)` of a List[Byte] takes Bytes as well.
        let mut tool = name;
        if let ("append", [a]) = (name, args) {
            if *item == Type::Byte || matches!(a.value.kind, ExprKind::Str(_) | ExprKind::Int(_)) {
                // `[72, 105]` is a List[Byte] here.
                self.num_want = self.number_in(&Type::List(Box::new(item.clone())));
                let t = self.expr(&a.value, true)?;
                if t == read_as(item) {
                    return Err(Diag::new(
                        "`append` adds a whole list, and this is one item",
                        a.value.span,
                    )
                    .help(format!(
                        "for one item: `{}.push({})`",
                        short_text(recv).unwrap_or("xs".into()),
                        short_text(&a.value).unwrap_or("item".into())
                    )));
                }
                if *item == Type::Byte && !matches!(t, Type::List(_)) {
                    tool = "$append_bytes";
                }
                self.prechecked.insert(a.value.id, t);
            }
        }
        let idx = LIST_TOOLS
            .iter()
            .position(|t| t.name == tool)
            .expect("a tool");
        let tool = &LIST_TOOLS[idx];
        if tool.edits {
            self.edited_list(recv, name)?;
        }
        if args.len() != tool.params.len() {
            return Err(Diag::new(
                format!(
                    "`{name}` takes {} argument(s), but {} were given",
                    tool.params.len(),
                    args.len()
                ),
                e.span,
            )
            .help(format!("e.g. `{}`", tool.example)));
        }
        if name == "sort" && order_of(item).is_none() {
            return Err(Diag::new(
                format!("`sort` doesn't know the order of {} values", self.tn(item)),
                e.span,
            )
            .help("say what to sort by: `trucks.sort_by(fn(t) => t.name)`, or which of two goes first: `trucks.sort_with(fn(a, b) => a.stops < b.stops)`"));
        }
        if matches!(name, "contains" | "find") {
            if let Some(inside) = self.no_equality(item, &mut HashSet::new()) {
                return Err(Diag::new(
                    format!("`{name}` can't compare {} values", self.tn(item)),
                    e.span,
                )
                .help(format!(
                    "a value of type {} has no `==`: write the loop, and compare the fields you need",
                    self.tn(&inside)
                )));
            }
        }
        if tool.ret == LR::OptItem && matches!(item, Type::Opt(_)) {
            return Err(Diag::new(
                format!(
                    "`{name}` gives none for an empty list, and these items can be none themselves"
                ),
                e.span,
            )
            .help(format!(
                "check `len()`, then read the item by its position: `xs[{}]`",
                if name == "first" { "0" } else { "xs.len() - 1" }
            )));
        }
        for (a, p) in args.iter().zip(tool.params) {
            match p {
                LP::Int => self.coerce(&a.value, &Type::Int, "the position")?,
                LP::Number => self.coerce(&a.value, &Type::Int, "the number")?,
                // Looking for 300 among bytes finds nothing; it's no error.
                LP::Item if !tool.edits => self.coerce(&a.value, &read_as(item), "the item")?,
                LP::Item => self.coerce(&a.value, item, "the item")?,
                LP::Items => {
                    let list = Type::List(Box::new(item.clone()));
                    self.coerce(&a.value, &list, "what to add")?
                }
                LP::Bytes => self.coerce(&a.value, &Type::Bytes, "what to add")?,
                // Written by `lists::lower`: a list of keys.
                LP::Keys => {
                    self.expr(&a.value, true)?;
                }
            }
        }
        self.callees[e.id] = Some(Callee::ListTool(idx));
        Ok(match tool.ret {
            LR::Unit => Type::Unit,
            LR::Bool => Type::Bool,
            LR::OptInt => Type::Opt(Box::new(Type::Int)),
            LR::Item => read_as(item),
            LR::OptItem => Type::Opt(Box::new(read_as(item))),
            LR::List => Type::List(Box::new(item.clone())),
            LR::Bytes => Type::Bytes,
        })
    }

    /// `xs.sort_by(key)` and `xs.sort_with(before)`.
    fn list_order(&mut self, e: &Expr, name: &str, item: &Type, args: &[Arg]) -> R<Type> {
        no_named(args)?;
        let by_key = name == "sort_by";
        let item = &read_as(item);
        let what = self.tn(item);
        let help = if by_key {
            format!("give a function from an item to what it's sorted by, a number or a text: `xs.sort_by(fn(x) => ...)`, where `x` is of type {what}")
        } else {
            format!("give a function that says if its first item goes before its second: `xs.sort_with(fn(a, b) => ...)`, where `a` and `b` are of type {what}")
        };
        if args.len() != 1 {
            return Err(Diag::new(format!("`{name}` takes 1 function"), e.span).help(help));
        }
        // The items say what a function written here takes.
        let takes = vec![item.clone(); if by_key { 1 } else { 2 }];
        if let ExprKind::Closure { params, .. } = &args[0].value.kind {
            if params.len() != takes.len() {
                return Err(Diag::new(
                    format!(
                        "`{name}` gives its function {} item(s) at a time, but this one takes {}",
                        takes.len(),
                        params.len()
                    ),
                    args[0].value.span,
                )
                .help(help));
            }
            if by_key {
                self.closure_takes = Some(takes);
            } else {
                self.closure_want = Some(Type::Func(takes, Box::new(Type::Bool)));
            }
        }
        let t = self.expr(&args[0].value, true)?;
        let fits = match &t {
            Type::Func(ps, r) if by_key => ps[..] == [item.clone()] && order_of(r).is_some(),
            Type::Func(ps, r) => ps[..] == [item.clone(), item.clone()] && **r == Type::Bool,
            _ => false,
        };
        if !fits {
            return Err(Diag::new(
                format!("`{name}` can't use this: it is {}", self.tn(&t)),
                args[0].value.span,
            )
            .help(help));
        }
        self.callees[e.id] = Some(if by_key {
            let i = LIST_TOOLS.iter().position(|t| t.name == "$sort_by");
            Callee::ListTool(i.expect("a tool"))
        } else {
            Callee::ListSortWith
        });
        Ok(Type::Unit)
    }

    /// `xs.map(change)`, a list of what `change` gives for each item, and
    /// `xs.filter(keep)`, the items for which `keep` says true. When the
    /// function can fail, so can the call: the first failure comes out.
    fn list_each(&mut self, e: &Expr, name: &str, item: &Type, args: &[Arg]) -> R<Type> {
        no_named(args)?;
        let keeps = name == "filter";
        let given = &read_as(item);
        let what = self.tn(given);
        let help = if keeps {
            format!("give a function that says which items stay: `xs.filter(fn(x) => ...)`, where `x` is of type {what} and the answer is a Bool")
        } else {
            format!("give a function from an item to what takes its place: `xs.map(fn(x) => ...)`, where `x` is of type {what}")
        };
        if args.len() != 1 {
            return Err(Diag::new(format!("`{name}` takes 1 function"), e.span).help(help));
        }
        let f = &args[0].value;
        if let ExprKind::Closure { params, body, .. } = &f.kind {
            if params.len() != 1 {
                return Err(Diag::new(
                    format!(
                        "`{name}` gives its function 1 item at a time, but this one takes {}",
                        params.len()
                    ),
                    f.span,
                )
                .help(help));
            }
            // `fn(x) => open(x)`: the answer may be a `Bool!`, as `open`'s.
            let one = matches!(&body[..], [s] if matches!(s.kind, StmtKind::Expr(_)));
            if keeps && !one {
                let want = Type::Func(vec![given.clone()], Box::new(Type::Bool));
                self.closure_want = Some(want);
            } else {
                self.closure_takes = Some(vec![given.clone()]);
            }
        }
        let t = self.expr(f, true)?;
        let gives = match &t {
            Type::Func(ps, r) if ps[..] == [given.clone()] => Some((**r).clone()),
            _ => None,
        };
        // What it gives when all goes well, and whether it can fail.
        let (value, fails) = match &gives {
            Some(r) => match self.result_of(r) {
                Some(ok) => (Some(ok.clone()), true),
                None => (Some(r.clone()), false),
            },
            None => (None, false),
        };
        let nothing = matches!(value, Some(Type::Unit | Type::Never));
        let value = value.filter(|v| !nothing && (!keeps || *v == Type::Bool));
        let Some(value) = value.filter(|v| !contains_never(v)) else {
            let said = if nothing && !keeps {
                "`map` makes a list of what its function gives, and this one gives nothing".into()
            } else {
                format!("`{name}` can't use this: it is {}", self.tn(&t))
            };
            let help = if nothing && !keeps {
                "to do something with each item, write the loop: `for x in xs { ... }`".into()
            } else {
                help
            };
            return Err(Diag::new(said, f.span).help(help));
        };
        self.callees[e.id] = Some(if keeps {
            Callee::ListFilter
        } else {
            Callee::ListMap
        });
        let list = Type::List(Box::new(if keeps { item.clone() } else { value }));
        Ok(if fails { self.result_type(list) } else { list })
    }

    /// `List.filled(count, value)`: `count` copies of `value`, made in one
    /// go (one allocation, one fill) instead of growing a list with `push`.
    fn list_filled(&mut self, e: &Expr, name: &str, name_span: Span, args: &[Arg]) -> R<Type> {
        if name != "filled" {
            return Err(Diag::new(format!("`List` has no function `{name}`"), name_span)
                .help("`List.filled(count, value)` makes a list of `count` copies of `value`; other list functions are methods, like `items.len()`"));
        }
        no_named(args)?;
        if args.len() != 2 {
            return Err(Diag::new(
                format!(
                    "`List.filled` takes 2 arguments, but {} were given",
                    args.len()
                ),
                e.span,
            )
            .help("give the number of items and the value of each: `List.filled(10, 0)`"));
        }
        let num = self.item_number();
        self.coerce(&args[0].value, &Type::Int, "the number of items")?;
        self.num_want = num.clone();
        let t = self.expr(&args[1].value, true)?;
        if num == Some(Type::Byte) && t == Type::Int {
            self.fits_byte(&args[1].value)?;
            self.callees[e.id] = Some(Callee::ListFilled);
            return Ok(Type::List(Box::new(Type::Byte)));
        }
        if t == Type::Unit {
            return Err(Diag::new(
                "this produces no value to fill the list with",
                args[1].value.span,
            )
            .help("give the value every item starts with, like `List.filled(10, 0)`"));
        }
        if contains_never(&t) {
            return Err(Diag::new(
                format!("cannot tell the item type from {}", self.tn(&t)),
                args[1].value.span,
            )
            .help("fill it with a value of a known type, or a variable declared with one: `let empty: List[Int] = []`"));
        }
        self.callees[e.id] = Some(Callee::ListFilled);
        Ok(Type::List(Box::new(t)))
    }

    /// `Bytes.from_list(list)`: these bytes, or `none` if one isn't 0 to 255.
    fn bytes_fn(&mut self, e: &Expr, name: &str, name_span: Span, args: &[Arg]) -> R<Type> {
        if name != "from_list" {
            return Err(Diag::new(format!("`Bytes` has no function `{name}`"), name_span)
                .help("`Bytes.from_list([0x48, 0x69])` makes Bytes from a list of numbers; text becomes Bytes with `\"Hi\".to_bytes()`"));
        }
        if args.len() != 1 {
            return Err(Diag::new(
                format!(
                    "`Bytes.from_list` takes 1 argument, but {} were given",
                    args.len()
                ),
                e.span,
            )
            .help("give a list of numbers, each from 0 to 255: `Bytes.from_list([72, 105])`"));
        }
        self.coerce(
            &args[0].value,
            &Type::List(Box::new(Type::Int)),
            "the bytes",
        )?;
        self.callees[e.id] = Some(Callee::BytesFromList);
        Ok(Type::Opt(Box::new(Type::Bytes)))
    }

    /// `String.from_bytes(bytes)`: the string made of these bytes, or
    /// `none` if one isn't 0 to 255 or they aren't valid UTF-8 text.
    fn string_fn(&mut self, e: &Expr, name: &str, name_span: Span, args: &[Arg]) -> R<Type> {
        if name != "from_bytes" {
            return Err(Diag::new(format!("`String` has no function `{name}`"), name_span)
                .help("`String.from_bytes(bytes)` makes a string from a list of bytes; other string functions are methods, like `name.len()`"));
        }
        no_named(args)?;
        if args.len() != 1 {
            return Err(Diag::new(
                format!(
                    "`String.from_bytes` takes 1 argument, but {} were given",
                    args.len()
                ),
                e.span,
            )
            .help("give a list of bytes, each from 0 to 255: `String.from_bytes([72, 105])` is `\"Hi\"`"));
        }
        self.coerce(
            &args[0].value,
            &Type::List(Box::new(Type::Int)),
            "the bytes",
        )?;
        self.callees[e.id] = Some(Callee::StrFromBytes);
        Ok(Type::Opt(Box::new(Type::Str)))
    }

    /// The case `name` of enum `eid`.
    fn case_of(&self, eid: usize, name: &str, span: Span) -> R<usize> {
        let cases = &self.enums[eid].cases;
        if let Some(&sid) = cases.iter().find(|&&s| self.structs[s].name == name) {
            return Ok(sid);
        }
        let names: Vec<&str> = cases
            .iter()
            .map(|&s| self.structs[s].name.as_str())
            .collect();
        let d = Diag::new(
            format!("`{name}` is not a case of `{}`", self.enums[eid].name),
            span,
        );
        Err(match did_you_mean(name, names.iter().copied()) {
            Some(close) => d.help(format!("did you mean `{close}`?")),
            None => d.help(format!("its cases are: {}", names.join(", "))),
        })
    }

    /// The cases of enum `eid` that no arm names, as patterns to add.
    /// As their texts (`"paid"`) in a `match` whose arms are written so.
    fn missing_cases(&self, eid: usize, pats: &[Pattern], as_texts: bool) -> Vec<String> {
        self.enums[eid]
            .cases
            .iter()
            .filter(|&&s| {
                let n = &self.structs[s].name;
                !pats
                    .iter()
                    .any(|p| matches!(p, Pattern::Case(p, _) if p == n))
            })
            .map(|&s| {
                let st = &self.structs[s];
                let at = self.enums[eid].cases.iter().position(|c| *c == s);
                let text = at.and_then(|i| self.enums[eid].texts.get(i));
                if let (true, Some(text)) = (as_texts, text) {
                    format!("\"{text}\"")
                } else if st.fields.is_empty() {
                    st.name.clone()
                } else {
                    let fs: Vec<&str> = st.fields.iter().map(|(n, _)| n.as_str()).collect();
                    format!("{}({})", st.name, fs.join(", "))
                }
            })
            .collect()
    }

    /// A case written without parentheses: `Empty`, or `shapes.Empty`.
    fn case_value(&mut self, e: &Expr, sid: usize, shown: &str) -> R<Type> {
        let fields = &self.structs[sid].fields;
        if !fields.is_empty() {
            let list: Vec<String> = fields.iter().map(|(n, _)| format!("{n}: ...")).collect();
            return Err(
                Diag::new(format!("`{shown}` needs a value for its fields"), e.span)
                    .help(format!("write {shown}({})", list.join(", "))),
            );
        }
        self.callees[e.id] = Some(Callee::Ctor(sid));
        self.case_values.push(e.id);
        let (eid, _) = self.structs[sid].case_of.unwrap();
        Ok(Type::Enum(eid))
    }

    /// `Moved(Waiting)` reads as "when it's this one", but a name inside a
    /// case is a new variable: it would take every value.
    fn not_a_case(&self, name: &str, t: &Type, span: Span) -> R<()> {
        let error = matches!(t, Type::Struct(sid) if self.structs[*sid].name == "Error");
        let help = if error && FAILURE_KINDS.contains(&name) {
            format!("give the error a name and look at its kind inside: `e -> match e.kind {{ {name} -> ...  _ -> ... }}`")
        } else if matches!(t, Type::Enum(eid) if self.case_of(*eid, name, span).is_ok()) {
            format!("give the value a name and look at it inside: `x -> match x {{ {name} -> ...  _ -> ... }}`")
        } else {
            return Ok(());
        };
        Err(Diag::new(
            format!("`{name}` here would be a new variable that takes every value, not the case `{name}`"),
            span,
        )
        .help(help))
    }

    fn match_expr(&mut self, e: &Expr, scrut: &Expr, arms: &[Arm], need_value: bool) -> R<Type> {
        let num = self.num_want.take();
        let st = self.expr_result(scrut, true)?;
        if st == Type::Opt(Box::new(Type::Never)) {
            return Err(Diag::new("this value is always none", scrut.span).help(
                "`match` on a value that can hold something, like a variable of type `Int?`",
            ));
        }
        // (`$list0` compares two values: written by lists.rs.)
        let own = self.fn_name.starts_with("$list");
        if let (Type::Enum(eid), false) = (&st, own) {
            let hidden = arms
                .iter()
                .any(|a| matches!(&a.pat, Pattern::Case(_, n) if n.iter().any(|n| n == "$v")));
            if self.interfaces.contains_key(eid) && !hidden {
                let i = bare(&self.enums[*eid].name);
                return Err(Diag::new(
                    format!("a `{i}` can be any type that implements it, so `match` can't list them"),
                    scrut.span,
                )
                .help(format!("add a function to `{i}`, and let each type give its own answer; or use an `enum`, whose cases are all known")));
            }
        }
        // A text in an arm stands for the case it is: `"paid" -> ...`.
        let mut pats: Vec<Pattern> = arms.iter().map(|a| a.pat.clone()).collect();
        if let Type::Enum(eid) = st {
            for (i, arm) in arms.iter().enumerate() {
                let Pattern::Str(text) = &arm.pat else {
                    continue;
                };
                let Some(sid) = self.case_with_text(eid, text) else {
                    if self.has_text(&st) {
                        return Err(self.no_such_text(eid, text, arm.pat_span));
                    }
                    continue;
                };
                let case = self.structs[sid].name.clone();
                self.text_arms.insert((e.id, i), case.clone());
                pats[i] = Pattern::Case(case, Vec::new());
            }
        }
        // What a `some(...)`, `ok(...)` or `err(...)` holds, looked at one
        // pattern after the other: `$held$ok$some$12` is in an `ok(some(...))`.
        let within: Vec<&str> = match &scrut.kind {
            ExprKind::Var(v) => v.strip_prefix(HELD),
            ExprKind::Field { base, .. } => match &base.kind {
                ExprKind::Var(v) => v.strip_prefix(HELD),
                _ => None,
            },
            _ => None,
        }
        .map(|v| v.split('$').filter(|p| p.starts_with(char::is_alphabetic)))
        .map_or(Vec::new(), |parts| parts.collect());
        let in_some = !within.is_empty();
        let whole = |p: &str| {
            let around = within.iter().rev();
            around.fold(p.to_string(), |inner, of| format!("{of}({inner})"))
        };
        let mut branches = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            let pat = &pats[i];
            let ok = match (pat, &st) {
                (Pattern::Wildcard, _) => true,
                (Pattern::None | Pattern::Some(_), Type::Opt(_)) => true,
                (Pattern::Int(_), Type::Int)
                | (Pattern::Str(_), Type::Str)
                | (Pattern::Bool(_), Type::Bool)
                | (Pattern::Case(..), Type::Enum(_)) => true,
                _ => false,
            };
            if !ok {
                if let Pattern::Case(name, binds) = pat {
                    if let Some(d) = the_rest(name, binds, scrut, arm.pat_span) {
                        return Err(d);
                    }
                    return Err(Diag::new(
                        format!("`{name}` cannot match a value of type {}", self.tn(&st)),
                        arm.pat_span,
                    )
                    .help("a name followed by its fields, like `Circle(r)`, matches a case of an enum; for other values use a number, a string, true, false, some(x), none or _"));
                }
                let d = Diag::new(
                    format!("this pattern cannot match a value of type {}", self.tn(&st)),
                    arm.pat_span,
                );
                return Err(if self.is_received(&st) {
                    d.help("`receive_within` answers `Message(x)`, `TimedOut` or `Closed`; for a value or none, add `.value()`")
                } else if matches!(pat, Pattern::Some(_) | Pattern::None) {
                    d.help("`some(...)` and `none` match optional values (like `User?`)")
                } else if let Type::Enum(eid) = st {
                    let en = &self.enums[eid];
                    let names: Vec<&str> = en
                        .cases
                        .iter()
                        .map(|&s| bare(&self.structs[s].name))
                        .collect();
                    d.help(format!(
                        "it's one of its cases, by name: {}",
                        names.join(", ")
                    ))
                } else if let Type::Opt(_) = st {
                    d.help("it may be none: `some(x) -> ...` gives the value in it, and `none -> ...` is for when there's none")
                } else {
                    d.help(format!(
                        "each pattern is a {}, or `_` for everything else",
                        self.tn(&st)
                    ))
                });
            }
            if let (Pattern::Case(name, binds), Type::Enum(eid)) = (pat, &st) {
                let cases = &self.enums[*eid].cases;
                if !cases.iter().any(|&s| self.structs[s].name == *name) {
                    if let Some(d) = the_rest(name, binds, scrut, arm.pat_span) {
                        return Err(d);
                    }
                }
            }
            if let Some(mut d) = never_runs(&pats[..i], pat, arm.pat_span) {
                if in_some {
                    d.help = d.help.map(|h| {
                        h.replace(
                            "`_`, which",
                            &format!("an arm for any `{}`, which", whole("...")),
                        )
                    });
                }
                return Err(d);
            }
            self.scopes.push(HashMap::new());
            if let (Pattern::Some(name), Type::Opt(inner)) = (pat, &st) {
                if name != "_" {
                    self.not_a_case(name, inner, arm.pat_span)?;
                    self.declare(name, arm.pat_span, (**inner).clone(), false)?;
                }
            }
            if let (Pattern::Case(name, binds), Type::Enum(eid)) = (pat, &st) {
                let sid = self.case_of(*eid, name, arm.pat_span)?;
                if !self.made {
                    let key = qualify(&self.enums[*eid].module, name);
                    self.may_name(&key, name, arm.pat_span)?;
                }
                let fields = self.structs[sid].fields.clone();
                if !binds.is_empty() && binds.len() != fields.len() {
                    let list: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
                    return Err(Diag::new(
                        format!("`{name}` has {} field(s), but the pattern names {}", fields.len(), binds.len()),
                        arm.pat_span,
                    )
                    .help(if fields.is_empty() {
                        format!("write just `{name}`")
                    } else {
                        format!("name each field in order, like `{name}({})`, using `_` for ones you don't need, or write just `{name}` to match without them", list.join(", "))
                    }));
                }
                for (b, (_, ft)) in binds.iter().zip(&fields) {
                    if b != "_" {
                        self.not_a_case(b, ft, arm.pat_span)?;
                        self.declare(b, arm.pat_span, ft.clone(), false)?;
                    }
                }
            }
            self.num_want = num.clone();
            let t = self.block(&arm.body, need_value)?;
            self.end_scope();
            branches.push((t, tail_id(&arm.body)));
        }

        let has = |f: &dyn Fn(&Pattern) -> bool| pats.iter().any(f);
        let wild = has(&|p| *p == Pattern::Wildcard);
        let exhaustive = wild
            || match st {
                Type::Opt(_) => {
                    has(&|p| matches!(p, Pattern::Some(_))) && has(&|p| *p == Pattern::None)
                }
                Type::Bool => {
                    has(&|p| *p == Pattern::Bool(true)) && has(&|p| *p == Pattern::Bool(false))
                }
                Type::Enum(eid) => self.missing_cases(eid, &pats, false).is_empty(),
                _ => false,
            };
        if !exhaustive {
            let missing;
            let help = match st {
                Type::Opt(_) => {
                    missing = format!(
                        "handle both `{} -> ...` and `{} -> ...`",
                        whole("some(value)"),
                        whole("none")
                    );
                    &missing
                }
                Type::Bool => {
                    missing = format!("handle both `{}` and `{}`", whole("true"), whole("false"));
                    &missing
                }
                Type::Enum(eid) => {
                    let as_texts = arms.iter().any(|a| matches!(a.pat, Pattern::Str(_)));
                    let mut names = self.missing_cases(eid, &pats, as_texts);
                    names.iter_mut().for_each(|n| *n = whole(n));
                    let rest = whole("_");
                    missing = format!(
                        "add the missing case(s): {}, or `{rest} -> ...` for every other case",
                        names.join(", ")
                    );
                    &missing
                }
                _ if in_some => {
                    missing = format!(
                        "add `{} -> ...` to handle every other value it can hold",
                        whole("_")
                    );
                    &missing
                }
                _ => "add `_ -> ...` to handle every other value",
            };
            return Err(
                Diag::new("this `match` does not handle every possible value", e.span).help(help),
            );
        }

        if !need_value {
            return Ok(if branches.iter().all(|(t, _)| *t == Type::Never) {
                Type::Never
            } else {
                Type::Unit
            });
        }
        let each: Vec<Option<&Expr>> = arms.iter().map(|a| tail_of(&a.body)).collect();
        self.numbers_agree(&each, &mut branches);
        let caught = matches!(&scrut.kind, ExprKind::Field { base, .. }
            if matches!(&base.kind, ExprKind::Var(n) if n.starts_with(CAUGHT)));
        let what = if caught {
            "the values these `catch` give"
        } else {
            "the arms of this `match`"
        };
        self.join(&branches, e.span, what)
    }
}

/// An arm of a `match` that an arm above it leaves nothing to: the same case
/// again, or anything after `_`.
fn never_runs(above: &[Pattern], pat: &Pattern, at: Span) -> Option<Diag> {
    let what = above.iter().find_map(|a| match (a, pat) {
        (Pattern::Wildcard, _) => Some("`_`, which takes every value,".to_string()),
        (Pattern::Some(_), Pattern::Some(_)) => Some("another `some(...)`".into()),
        (Pattern::Case(x, _), Pattern::Case(y, _)) if x == y => Some(format!("another `{x}`")),
        (Pattern::Case(..), _) => None,
        (x, y) if x == y => Some("the same value".into()),
        _ => None,
    })?;
    Some(
        Diag::new("this arm never runs", at).help(format!(
            "{what} is above it, and the first arm that fits is the one that runs: remove one of them, or join the two with an `if`"
        )),
    )
}

/// The built-in failure kinds, in the order of the `Failure` enum. Web
/// servers turn them into HTTP statuses (see std/http.bx).
pub const FAILURE_KINDS: [&str; 7] = [
    "NotFound",
    "Invalid",
    "Unauthorized",
    "Forbidden",
    "Conflict",
    "Unavailable",
    "Failed",
];
/// `error(message)` is a `Failed`.
const FAILED: usize = 6;

/// The help line when a type can't be converted to or from JSON (`bad`
/// names the part that can't).
fn json_help(bad: &str) -> String {
    if bad.starts_with("enum ") {
        "an enum goes to and from JSON as the text of its case, so only when none of its cases has fields: convert this one to a type with fields first, using `match`".into()
    } else if bad.starts_with("interface ") {
        "it can be any type that implements it: give the interface a function for this, like `fn to_json(self) -> String`, and let each type answer with `json.encode(self)`".into()
    } else if bad.ends_with(" is private)") {
        "only its own file makes such a value or looks inside: write or read a type with what others may see, and make one from the other".into()
    } else {
        "JSON works with Int, Bool, String, lists, optionals and your own types made of those"
            .into()
    }
}

/// `v -> ...` in a `match`: other languages give a name to everything else.
fn the_rest(name: &str, binds: &[String], scrut: &Expr, at: Span) -> Option<Diag> {
    let plain = binds.is_empty() && !matches!(name, "ok" | "err" | "some");
    if !plain || !name.starts_with(|c: char| c.is_lowercase()) {
        return None;
    }
    let value = match &scrut.kind {
        ExprKind::Var(v) => format!(", and the value itself is still `{v}`"),
        _ => format!("; to use the value there, keep it first: `let {name} = ...`"),
    };
    Some(
        Diag::new(format!("`{name}` is not a pattern"), at)
            .help(format!("everything else is `_ -> ...`{value}")),
    )
}

fn no_named(args: &[Arg]) -> R<()> {
    match args.iter().find_map(|a| a.name.as_ref()) {
        Some((_, s)) => Err(Diag::new(
            "named arguments are only used when creating a type's value",
            *s,
        )
        .help("pass the values in order, without names: names are for creating a value of a type, like User(name: \"Ana\")")),
        None => Ok(()),
    }
}

/// Id of a block's final expression (its value), if any.
/// The expressions whose value block `b` gives: its last expression, or
/// theirs when that is an `if` or a `match`.
pub fn tails(b: &Block, out: &mut HashSet<usize>) {
    if let Some(StmtKind::Expr(e)) = b.last().map(|s| &s.kind) {
        out.insert(e.id);
        branch_tails(e, out);
    }
}

/// The expressions that give the value of `e`, when it's an `if` or a `match`.
pub fn branch_tails(e: &Expr, out: &mut HashSet<usize>) {
    match &e.kind {
        // Without an `else`, an `if` gives no value: a failure in it
        // isn't returned, so it must pass up like on any other line.
        ExprKind::If { then, els, .. } => {
            if let Some(els) = els {
                tails(then, out);
                tails(els, out);
            }
        }
        ExprKind::Match { arms, .. } => arms.iter().for_each(|a| tails(&a.body, out)),
        _ => {}
    }
}

/// The expression each branch of an `if` or a `match` ends with.
fn each_tail<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    match &e.kind {
        ExprKind::If {
            then,
            els: Some(els),
            ..
        } => [then, els]
            .into_iter()
            .filter_map(|b| tail_of(b))
            .for_each(f),
        ExprKind::Match { arms, .. } => arms.iter().filter_map(|a| tail_of(&a.body)).for_each(f),
        _ => {}
    }
}

pub fn tail_id(b: &Block) -> Option<usize> {
    tail_of(b).map(|e| e.id)
}

/// The expression whose value a block gives.
fn tail_of(b: &Block) -> Option<&Expr> {
    match b.last().map(|s| &s.kind) {
        Some(StmtKind::Expr(e)) => Some(e),
        _ => None,
    }
}

/// A built-in method that this type really has.
fn is_builtin_method(t: &Type, name: &str) -> bool {
    match t {
        Type::Str => name == "len" || STR_METHODS.iter().any(|m| m.name == name),
        Type::List(_) => matches!(name, "len" | "push" | "join"),
        Type::Map(..) => matches!(name, "len" | "has" | "remove" | "keys" | "values"),
        Type::Int | Type::Float | Type::Decimal | Type::Bytes => {
            (name == "len" && *t == Type::Bytes) || builtin_table(t).iter().any(|m| m.name == name)
        }
        _ => false,
    }
}

/// What other languages call a method that BinX has under another name:
/// `length` → `len`, `toUpperCase` → `upper`, `append` → `push`.
fn method_alias(t: &Type, name: &str) -> Option<&'static str> {
    let candidates: &[&'static str] = match name {
        "length" | "size" | "count" | "strlen" | "Length" | "Count" => &["len"],
        "toUpperCase" | "upcase" | "strtoupper" | "uppercase" | "to_upper" | "ToUpper" => {
            &["upper"]
        }
        "toLowerCase" | "downcase" | "strtolower" | "lowercase" | "to_lower" | "ToLower" => {
            &["lower"]
        }
        "strip" | "trimmed" | "Trim" => &["trim"],
        "ltrim" | "trimStart" | "trimLeft" | "trim_left" | "lstrip" | "TrimLeft" => &["trim_start"],
        "rtrim" | "trimEnd" | "trimRight" | "trim_right" | "rstrip" | "TrimRight" | "chop"
        | "chomp" => &["trim_end"],
        "str_repeat" | "times" | "Repeat" => &["repeat"],
        "padLeft" | "padStart" | "str_pad" | "PadLeft" | "rjust" | "zfill" => &["pad_left"],
        "padRight" | "padEnd" | "PadRight" | "ljust" => &["pad_right"],
        "substr" | "substring" | "Substring" => &["slice"],
        "includes" | "Contains" | "str_contains" => &["contains"],
        "indexOf" | "index" | "strpos" | "IndexOf" => &["find"],
        "lastIndexOf" | "rindex" | "strrpos" | "LastIndex" | "rfind" | "find_from" => {
            if name == "find_from" {
                &["find"]
            } else {
                &["find_last"]
            }
        }
        "indexOfAny" | "IndexAny" | "find_first_of" | "strpbrk" | "contains_any" => &["find_any"],
        "startsWith" | "startswith" | "StartsWith" | "str_starts_with" => &["starts_with"],
        "endsWith" | "endswith" | "EndsWith" | "str_ends_with" => &["ends_with"],
        "replaceAll" | "str_replace" | "Replace" => &["replace"],
        "append" | "add" | "Add" | "array_push" => &["push"],
        "array_merge" | "concat" | "extend" | "addAll" | "merge" | "extend_from_slice" => {
            &["append"]
        }
        "has_key" | "containsKey" | "ContainsKey" | "key_exists" | "array_key_exists"
        | "hasOwnProperty" => &["has"],
        "delete" | "unset" | "Remove" => &["remove"],
        "implode" | "Join" => &["join"],
        "explode" | "Split" => &["split"],
        "toString" | "to_s" | "ToString" | "__str__" => &[],
        _ => &[],
    };
    candidates.iter().copied().find(|m| is_builtin_method(t, m))
}

/// The code of a small expression, for messages that show the fix with
/// the user's own words: `cities`, `m["a"]`, `fs.write("notes.txt", text)`.
/// `None` when it's too big or not simple.
fn short_text(e: &Expr) -> Option<String> {
    let t = match &e.kind {
        ExprKind::Var(n) => n.clone(),
        ExprKind::Int(i) => i.to_string(),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Str(t) if t.len() <= 30 && !t.contains(['"', '\\', '\n', '{', '}']) => {
            format!("\"{t}\"")
        }
        ExprKind::Field { base, name, .. } => format!("{}.{name}", short_text(base)?),
        ExprKind::Index { base, index } => {
            format!("{}[{}]", short_text(base)?, short_text(index)?)
        }
        ExprKind::List(items) if items.len() <= 4 => {
            let parts: Option<Vec<String>> = items.iter().map(short_text).collect();
            format!("[{}]", parts?.join(", "))
        }
        // `rule.test(5)`, as it was written.
        ExprKind::Call { name, args, .. } if held::made(name) => {
            format!("{}({})", short_text(&args[0].value)?, args_text(&args[1..]))
        }
        ExprKind::Call { name, args, .. } => format!("{name}({})", args_text(args)),
        ExprKind::Method {
            recv, name, args, ..
        } if name == held::CALL => format!("{}({})", short_text(recv)?, args_text(args)),
        ExprKind::Method {
            recv, name, args, ..
        } => format!("{}.{name}({})", short_text(recv)?, args_text(args)),
        _ => return None,
    };
    (t.len() <= 60).then_some(t)
}

fn args_text(args: &[Arg]) -> String {
    let parts: Option<Vec<String>> = args
        .iter()
        .map(|a| match &a.name {
            None => short_text(&a.value),
            Some(_) => None,
        })
        .collect();
    match parts {
        Some(p) => p.join(", "),
        None => "...".into(),
    }
}

/// A short text for a call, for messages: `fs.write("notes.txt", text)`,
/// `save(order)`, or `save(...)` when the arguments are long.
fn call_text(e: &Expr) -> String {
    if let Some(t) = short_text(e) {
        return t;
    }
    match &e.kind {
        ExprKind::Call { name, .. } => format!("{name}(...)"),
        ExprKind::Method { name, .. } => format!("{name}(...)"),
        _ => "this".into(),
    }
}

/// A natural default for a type, for `?? default` suggestions.
fn default_for(t: &Type) -> Option<&'static str> {
    match t {
        Type::Int => Some("0"),
        Type::Float => Some("0.0"),
        Type::Str => Some("\"\""),
        Type::Bool => Some("false"),
        Type::List(_) => Some("[]"),
        _ => None,
    }
}

/// The variable that holds the answer of a `var fn` until its changed value
/// is back in its place: `let $answer7 = r.next()`, `r = $changed()`.
pub const ANSWER: &str = "$answer";

/// Gives the value that the call right before it changed (`Callee::Changed`).
pub const CHANGED: &str = "$changed";

/// What `e` calculates before anything else, `e` itself included.
fn first_of(e: &Expr, out: &mut HashSet<usize>) {
    out.insert(e.id);
    match &e.kind {
        ExprKind::Try(x)
        | ExprKind::Unary(_, x)
        | ExprKind::Coalesce(x, _)
        | ExprKind::Catch { value: x, .. }
        | ExprKind::Match { scrut: x, .. }
        | ExprKind::If { cond: x, .. }
        | ExprKind::Method { recv: x, .. }
        | ExprKind::Field { base: x, .. } => first_of(x, out),
        _ => {}
    }
}

/// The `r.next()` of `sum += r.next()`, which the parser wrote as
/// `sum = sum + r.next()`. (It can't change `sum`: calc.rs.)
fn added<'e>(target: &Expr, value: &'e Expr) -> Option<&'e Expr> {
    match &value.kind {
        ExprKind::Binary(_, l, r) if l.span == target.span => Some(r),
        _ => None,
    }
}

/// What a statement calculates before anything else.
fn firsts_of(s: &Stmt, out: &mut HashSet<usize>) {
    match &s.kind {
        // (A key, or an index, is read before the value.)
        StmtKind::Assign { target, value } => {
            let indexed = |s: &crate::ast::Step| matches!(s, crate::ast::Step::Index { .. });
            if as_place(target).is_some_and(|p| !p.steps.iter().any(indexed)) {
                first_of(added(target, value).unwrap_or(value), out);
            }
        }
        StmtKind::Let { value: e, .. }
        | StmtKind::Expr(e)
        | StmtKind::Return(Some(e))
        | StmtKind::For {
            iter: ForIter::List(e),
            ..
        } => first_of(e, out),
        _ => {}
    }
}

/// `return r.next() ?? 0`, where `next` is a `var fn` with an answer, becomes
/// `let $answer7 = r.next()`, `r = $changed()`, `return $answer7 ?? 0`.
fn answers_first(prog: &mut Program, calls: &HashSet<usize>, next_id: &mut usize) {
    fn fresh(next_id: &mut usize) -> usize {
        *next_id += 1;
        *next_id - 1
    }
    /// The call among what `e` calculates first, and the name that now
    /// stands for it.
    fn take(e: &mut Expr, calls: &HashSet<usize>, next_id: &mut usize) -> Option<(Expr, String)> {
        if calls.contains(&e.id) {
            // What is known about the answer is known by the old id.
            let name = format!("{ANSWER}{}", e.id);
            // Rows that fill a type: the call is in `rows$1(walk.next())`.
            if let ExprKind::Call { name: f, args, .. } = &mut e.kind {
                if f.starts_with(crate::rows::MADE) {
                    let call = &mut args[0].value;
                    let kind = std::mem::replace(&mut call.kind, ExprKind::Var(name.clone()));
                    let (id, span) = (fresh(next_id), call.span);
                    return Some((Expr { id, kind, span }, name));
                }
            }
            let kind = std::mem::replace(&mut e.kind, ExprKind::Var(name.clone()));
            let (id, span) = (fresh(next_id), e.span);
            return Some((Expr { id, kind, span }, name));
        }
        match &mut e.kind {
            ExprKind::Try(x)
            | ExprKind::Unary(_, x)
            | ExprKind::Coalesce(x, _)
            | ExprKind::Catch { value: x, .. }
            | ExprKind::Match { scrut: x, .. }
            | ExprKind::If { cond: x, .. }
            | ExprKind::Method { recv: x, .. }
            | ExprKind::Field { base: x, .. } => take(x, calls, next_id),
            _ => None,
        }
    }
    /// `self.reader`, to be written after it was read.
    fn renewed(place: &Expr, next_id: &mut usize) -> Expr {
        let mut e = place.clone();
        let mut at = &mut e;
        loop {
            at.id = fresh(next_id);
            match &mut at.kind {
                ExprKind::Field { base, .. } => at = base,
                _ => return e,
            }
        }
    }
    let mut lines = |b: &mut Block| {
        let mut i = 0;
        while i < b.len() {
            let first = match &mut b[i].kind {
                StmtKind::Assign { target, value } => match &mut value.kind {
                    ExprKind::Binary(_, l, r) if l.span == target.span => take(r, calls, next_id),
                    _ => take(value, calls, next_id),
                },
                StmtKind::Let { value: e, .. }
                | StmtKind::Expr(e)
                | StmtKind::Return(Some(e))
                | StmtKind::For {
                    iter: ForIter::List(e),
                    ..
                } => take(e, calls, next_id),
                _ => None,
            };
            i += 1;
            let Some((call, name)) = first else {
                continue;
            };
            let ExprKind::Method { recv, .. } = &call.kind else {
                unreachable!("a method's call");
            };
            // Zero-width: not in the source.
            let span = Span::new(call.span.start, call.span.start);
            let target = renewed(recv, next_id);
            let kind = ExprKind::Call {
                name: CHANGED.into(),
                name_span: call.span,
                args: Vec::new(),
            };
            let value = Expr {
                id: fresh(next_id),
                kind,
                span: call.span,
            };
            let answer = StmtKind::Let {
                name,
                name_span: call.span,
                mutable: false,
                ty: None,
                value: call,
            };
            let changed = StmtKind::Assign { target, value };
            let made = [answer, changed].map(|kind| Stmt { kind, span });
            b.splice(i - 1..i - 1, made);
            i += 2;
        }
    };
    for f in &mut prog.funcs {
        crate::ast::each_block_mut(&mut f.body, true, &mut lines);
    }
}

/// `x = f(x, ...)`, which `x.m(...)` of a `var fn` is too, where the function
/// called is BinX's own: the argument that is `x`. `x` is a variable or a
/// field of one. The call's result replaces it, so the caller can let go of
/// it for the call, and the function changes it in place instead of copying.
pub fn handed_over<'e>(chk: &Checked, target: &Expr, value: &'e Expr) -> Option<&'e Expr> {
    fn same(a: &Expr, b: &Expr) -> bool {
        match (&a.kind, &b.kind) {
            (ExprKind::Var(a), ExprKind::Var(b)) => a == b,
            (
                ExprKind::Field {
                    base: a, name: x, ..
                },
                ExprKind::Field {
                    base: b, name: y, ..
                },
            ) => x == y && same(a, b),
            _ => false,
        }
    }
    if !matches!(chk.callees[value.id], Some(Callee::Func { .. })) {
        return None;
    }
    let (recv, args) = match &value.kind {
        ExprKind::Call { args, .. } => (None, args),
        ExprKind::Method { recv, args, .. } => (Some(&**recv), args),
        _ => return None,
    };
    recv.into_iter()
        .chain(args.iter().map(|a| &a.value))
        .find(|a| same(target, a))
}

/// A calculation written with numbers only: `0.1 + 0.2`, `-(1.5 * 3)`.
fn of_literals(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::BigInt => true,
        ExprKind::Unary(UnOp::Neg, x) => of_literals(x),
        ExprKind::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, l, r) => {
            of_literals(l) && of_literals(r)
        }
        _ => false,
    }
}

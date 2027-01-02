//! `binx protoc`: BinX code from `.proto` files (Protocol Buffers).
//!
//! `binx protoc shop/order.proto -I proto -o src` writes `src/order_pb.bx`,
//! and the code for every file it imports: for each message a BinX type
//! (fields with their protobuf defaults), its `encode()` method and a
//! `decode_<message>(bytes)` function; for each enum a BinX enum with a case
//! for numbers the file doesn't list. The code uses the `protobuf` package
//! for the wire format.
//!
//! How: the `.proto` files (proto2 and proto3) are read into a model, with
//! every name resolved the way `protoc` resolves it; the code is written
//! from that model. No `protoc` needs to be installed.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

mod options;
use options::{Opt, Options, Part, Text, Value};

// ---------------------------------------------------------------- the model

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Proto2,
    Proto3,
}

/// One `.proto` file.
#[derive(Debug, Clone)]
pub struct File {
    /// As imported: `shop/v1/order.proto`.
    pub name: String,
    pub syntax: Syntax,
    /// `shop.v1`, or "".
    pub package: String,
    pub imports: Vec<String>,
    /// Indexes in `imports` of `import public` and `import weak` lines.
    pub public_imports: Vec<usize>,
    pub weak_imports: Vec<usize>,
    /// Every message and enum of the file, nested ones included, in the
    /// order they're written: parents before what they contain.
    pub messages: Vec<Message>,
    pub enums: Vec<Enum>,
    pub services: Vec<Service>,
    /// proto2 extensions (`extend Money { ... }`): only in the descriptor,
    /// the generated code keeps their fields as unknown fields.
    pub extensions: Vec<Extension>,
    pub options: Options,
}

#[derive(Debug, Clone)]
pub struct Extension {
    /// Where it's declared: the package, or a message's full name.
    pub scope: String,
    /// The message it extends, by full name once resolved.
    pub extendee: String,
    pub field: Field,
}

#[derive(Debug, Clone)]
pub struct Message {
    /// With its package and the messages it's in: `shop.v1.Order.Line`.
    pub full: String,
    pub fields: Vec<Field>,
    /// The `oneof`s, by name; a field's `oneof` is an index in here.
    pub oneofs: Vec<String>,
    /// A `map<K, V>` field's entry, which protoc makes a message of.
    pub map_entry: bool,
    /// Where it's declared: nested types are listed in this order.
    pub line: usize,
    /// `extensions` and `reserved` ranges, end excluded, and reserved names.
    pub extension_ranges: Vec<(i64, i64, Options)>,
    pub reserved_ranges: Vec<(i64, i64)>,
    pub reserved_names: Vec<String>,
    pub options: Options,
    /// Each `oneof`'s options, as in `oneofs`.
    pub oneof_options: Vec<Options>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// proto3 without a label: the value 0, "" or false isn't written.
    Plain,
    /// proto2 `optional`, and proto3 `optional`: the field may be absent.
    Optional,
    Required,
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Double,
    Float,
    Int32,
    Int64,
    Uint32,
    Uint64,
    Sint32,
    Sint64,
    Fixed32,
    Fixed64,
    Sfixed32,
    Sfixed64,
    Bool,
    String,
    Bytes,
}

impl Scalar {
    pub fn named(s: &str) -> Option<Scalar> {
        Some(match s {
            "double" => Scalar::Double,
            "float" => Scalar::Float,
            "int32" => Scalar::Int32,
            "int64" => Scalar::Int64,
            "uint32" => Scalar::Uint32,
            "uint64" => Scalar::Uint64,
            "sint32" => Scalar::Sint32,
            "sint64" => Scalar::Sint64,
            "fixed32" => Scalar::Fixed32,
            "fixed64" => Scalar::Fixed64,
            "sfixed32" => Scalar::Sfixed32,
            "sfixed64" => Scalar::Sfixed64,
            "bool" => Scalar::Bool,
            "string" => Scalar::String,
            "bytes" => Scalar::Bytes,
            _ => return None,
        })
    }

    /// Numbers, booleans and enums can be packed; text and bytes can't.
    pub fn packable(self) -> bool {
        !matches!(self, Scalar::String | Scalar::Bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Scalar(Scalar),
    /// A message, by its full name (after names are resolved).
    Message(String),
    Enum(String),
    /// A `map<K, V>`: the key's and the value's kinds.
    Map(Box<Kind>, Box<Kind>),
    /// As written, before names are resolved.
    Unresolved(String),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub number: i64,
    pub label: Label,
    pub kind: Kind,
    /// The `oneof` it's in, as an index in its message's `oneofs`.
    pub oneof: Option<usize>,
    /// `[packed = ...]`, if written.
    pub packed: Option<bool>,
    /// proto2's `[default = ...]`, as written.
    pub default: Option<String>,
    /// When that default is a string: its exact bytes.
    pub default_raw: Option<Vec<u8>>,
    pub json_name: Option<String>,
    /// A proto2 group: its message is written between start and end markers.
    pub group: bool,
    pub line: usize,
    pub options: Options,
}

#[derive(Debug, Clone)]
pub struct Enum {
    pub name: String,
    pub full: String,
    /// The file's package: what `full` starts with.
    pub package: String,
    pub values: Vec<(String, i64)>,
    /// `reserved` numbers (both ends included, as protoc keeps them for
    /// enums) and names.
    pub reserved_ranges: Vec<(i64, i64)>,
    pub reserved_names: Vec<String>,
    /// proto3 enums are open: a number the file doesn't list is kept.
    /// proto2 enums are closed: one is treated as an unknown field.
    pub closed: bool,
    pub options: Options,
    /// Each value's options, as in `values`.
    pub value_options: Vec<Options>,
}

#[derive(Debug, Clone)]
pub struct Service {
    pub name: String,
    pub methods: Vec<Method>,
    pub options: Options,
}

#[derive(Debug, Clone)]
pub struct Method {
    pub name: String,
    pub input: String,
    pub output: String,
    /// `rpc X(stream A)`: the client sends many messages.
    pub client_streams: bool,
    /// `returns (stream B)`: the server sends many.
    pub server_streams: bool,
    pub options: Options,
}

// ---------------------------------------------------------------- reading text

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(String),
    Float(String),
    /// A string's bytes, exactly as its escapes say (a bytes default may
    /// hold any byte).
    Str(Vec<u8>),
    Sym(char),
    End,
}

struct Lexer<'a> {
    src: &'a [u8],
    at: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn error(&self, msg: impl Into<String>) -> String {
        format!("{}:{}: {}", self.line, self.col, msg.into())
    }

    fn bump(&mut self) -> u8 {
        let c = self.src[self.at];
        self.at += 1;
        if c == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        c
    }

    fn peek(&self, ahead: usize) -> u8 {
        self.src.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn skip_space(&mut self) -> Result<(), String> {
        loop {
            match self.peek(0) {
                b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0x0b => {
                    self.bump();
                }
                b'/' if self.peek(1) == b'/' => {
                    while self.at < self.src.len() && self.peek(0) != b'\n' {
                        self.bump();
                    }
                }
                b'/' if self.peek(1) == b'*' => {
                    let (line, col) = (self.line, self.col);
                    self.bump();
                    self.bump();
                    loop {
                        if self.at >= self.src.len() {
                            return Err(format!("{line}:{col}: a /* comment that never ends"));
                        }
                        if self.peek(0) == b'*' && self.peek(1) == b'/' {
                            self.bump();
                            self.bump();
                            break;
                        }
                        self.bump();
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// The next token, and the line and column it starts at.
    fn next(&mut self) -> Result<(Tok, usize, usize), String> {
        self.skip_space()?;
        let (line, col) = (self.line, self.col);
        if self.at >= self.src.len() {
            return Ok((Tok::End, line, col));
        }
        let c = self.peek(0);
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = self.at;
            while self.peek(0).is_ascii_alphanumeric() || self.peek(0) == b'_' {
                self.bump();
            }
            let s = String::from_utf8_lossy(&self.src[start..self.at]).into_owned();
            return Ok((Tok::Ident(s), line, col));
        }
        if c.is_ascii_digit() || (c == b'.' && self.peek(1).is_ascii_digit()) {
            let start = self.at;
            let mut float = false;
            if c == b'0' && matches!(self.peek(1), b'x' | b'X') {
                self.bump();
                self.bump();
                while self.peek(0).is_ascii_hexdigit() {
                    self.bump();
                }
            } else {
                while self.peek(0).is_ascii_digit() {
                    self.bump();
                }
                if self.peek(0) == b'.' {
                    float = true;
                    self.bump();
                    while self.peek(0).is_ascii_digit() {
                        self.bump();
                    }
                }
                if matches!(self.peek(0), b'e' | b'E') {
                    float = true;
                    self.bump();
                    if matches!(self.peek(0), b'+' | b'-') {
                        self.bump();
                    }
                    while self.peek(0).is_ascii_digit() {
                        self.bump();
                    }
                }
            }
            if self.peek(0).is_ascii_alphabetic() || self.peek(0) == b'_' {
                return Err(self.error("a number with letters straight after it"));
            }
            let s = String::from_utf8_lossy(&self.src[start..self.at]).into_owned();
            return Ok((if float { Tok::Float(s) } else { Tok::Int(s) }, line, col));
        }
        if c == b'"' || c == b'\'' {
            let mut out = Vec::new();
            // Strings next to each other join, as in C: "a" "b" is "ab".
            loop {
                let quote = self.bump();
                loop {
                    if self.at >= self.src.len() || self.peek(0) == b'\n' {
                        return Err(format!("{line}:{col}: a string that never ends"));
                    }
                    let ch = self.bump();
                    if ch == quote {
                        break;
                    }
                    if ch != b'\\' {
                        out.push(ch);
                        continue;
                    }
                    self.escape(&mut out)?;
                }
                self.skip_space()?;
                if !matches!(self.peek(0), b'"' | b'\'') {
                    break;
                }
            }
            return Ok((Tok::Str(out), line, col));
        }
        if c >= 0x80 {
            let rest = String::from_utf8_lossy(&self.src[self.at..]);
            let letter = rest.chars().next().unwrap_or('?');
            return Err(format!(
                "{line}:{col}: unexpected `{letter}` (only comments and strings may have such letters)"
            ));
        }
        self.bump();
        Ok((Tok::Sym(c as char), line, col))
    }

    /// After a backslash in a string.
    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        if self.at >= self.src.len() {
            return Err(self.error("a string that never ends"));
        }
        let e = self.bump();
        match e {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'\\' | b'\'' | b'"' | b'?' => out.push(e),
            b'x' | b'X' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 && self.peek(0).is_ascii_hexdigit() {
                    v = v * 16 + (self.bump() as char).to_digit(16).unwrap_or(0);
                    n += 1;
                }
                if n == 0 {
                    return Err(self.error("\\x with no hex digits after it"));
                }
                out.push(v as u8);
            }
            b'0'..=b'7' => {
                let mut v = (e - b'0') as u32;
                let mut n = 1;
                while n < 3 && (b'0'..=b'7').contains(&self.peek(0)) {
                    v = v * 8 + (self.bump() - b'0') as u32;
                    n += 1;
                }
                if v > 255 {
                    return Err(self.error("an octal escape above \\377"));
                }
                out.push(v as u8);
            }
            b'u' | b'U' => {
                let len = if e == b'u' { 4 } else { 8 };
                let mut v = 0u32;
                for _ in 0..len {
                    if !self.peek(0).is_ascii_hexdigit() {
                        return Err(self.error(format!("\\{} needs {len} hex digits", e as char)));
                    }
                    v = v * 16 + (self.bump() as char).to_digit(16).unwrap_or(0);
                }
                let ch = char::from_u32(v)
                    .ok_or_else(|| self.error("a \\u escape that isn't a character"))?;
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            _ => return Err(self.error(format!("unknown escape \\{}", e as char))),
        }
        Ok(())
    }
}

/// Number ranges, names, and options: `100 to 199, "old" [...]`.
type Ranges = (Vec<(i64, i64)>, Vec<String>, Options);

struct Parser<'a> {
    lex: Lexer<'a>,
    tok: Tok,
    line: usize,
    col: usize,
    syntax: Syntax,
    package: String,
    /// How deep in an option's nested messages.
    depth: usize,
    messages: Vec<Message>,
    enums: Vec<Enum>,
    extensions: Vec<Extension>,
    /// What each full name is, of those read so far.
    names: HashMap<String, &'static str>,
}

/// Parses one file's text. `name` is how it's imported (for messages).
pub fn parse(name: &str, text: &str) -> Result<File, String> {
    let mut lex = Lexer {
        src: text.as_bytes(),
        at: 0,
        line: 1,
        col: 1,
    };
    let (tok, line, col) = lex.next().map_err(|e| format!("{name}:{e}"))?;
    let mut p = Parser {
        lex,
        tok,
        line,
        col,
        syntax: Syntax::Proto2,
        package: String::new(),
        depth: 0,
        messages: Vec::new(),
        enums: Vec::new(),
        extensions: Vec::new(),
        names: HashMap::new(),
    };
    p.file(name).map_err(|e| format!("{name}:{e}"))
}

impl<'a> Parser<'a> {
    fn error(&self, msg: impl Into<String>) -> String {
        format!("{}:{}: {}", self.line, self.col, msg.into())
    }

    fn advance(&mut self) -> Result<Tok, String> {
        let (t, line, col) = self.lex.next()?;
        self.line = line;
        self.col = col;
        Ok(std::mem::replace(&mut self.tok, t))
    }

    fn is_sym(&self, c: char) -> bool {
        self.tok == Tok::Sym(c)
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(&self.tok, Tok::Ident(s) if s == w)
    }

    fn expect_sym(&mut self, c: char) -> Result<(), String> {
        if self.is_sym(c) {
            self.advance()?;
            Ok(())
        } else {
            Err(self.error(format!("expected `{c}`, found {}", self.describe())))
        }
    }

    fn eat_sym(&mut self, c: char) -> Result<bool, String> {
        if self.is_sym(c) {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn describe(&self) -> String {
        match &self.tok {
            Tok::Ident(s) => format!("`{s}`"),
            Tok::Int(s) | Tok::Float(s) => format!("the number {s}"),
            Tok::Str(s) => format!("the string {:?}", String::from_utf8_lossy(s)),
            Tok::Sym(c) => format!("`{c}`"),
            Tok::End => "the end of the file".into(),
        }
    }

    /// The next word, as the name of something in `scope`: each is there once. (Two types with
    /// one name are found later, with those of other files.)
    fn new_name(&mut self, scope: &str, what: &'static str) -> Result<String, String> {
        let (line, col) = (self.line, self.col);
        let name = self.ident()?;
        self.define(scope, &name, what)
            .map_err(|e| format!("{line}:{col}: {e}"))?;
        Ok(name)
    }

    fn define(&mut self, scope: &str, name: &str, what: &'static str) -> Result<(), String> {
        let full = self.full_name(scope, name);
        let is_type = |w: &str| matches!(w, "a message" | "an enum");
        match self.names.insert(full.clone(), what) {
            Some(before) if !(is_type(before) && is_type(what)) => {
                let why = match "a value of an enum" {
                    w if w == what || w == before => {
                        " (an enum's values have their names beside the enum, not inside it)"
                    }
                    _ => "",
                };
                Err(format!(
                    "`{name}` is already the name of {before} here{why}"
                ))
            }
            _ => Ok(()),
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        match &self.tok {
            Tok::Ident(s) => {
                let s = s.clone();
                self.advance()?;
                Ok(s)
            }
            _ => Err(self.error(format!("expected a name, found {}", self.describe()))),
        }
    }

    /// A name with dots, as in a type or a package: `google.protobuf.Any`,
    /// or `.shop.Order` (the leading dot means from the top).
    fn full_ident(&mut self) -> Result<String, String> {
        let mut s = String::new();
        if self.eat_sym('.')? {
            s.push('.');
        }
        s.push_str(&self.ident()?);
        while self.is_sym('.') {
            self.advance()?;
            s.push('.');
            s.push_str(&self.ident()?);
        }
        Ok(s)
    }

    fn string(&mut self) -> Result<String, String> {
        match &self.tok {
            Tok::Str(s) => {
                let s = String::from_utf8(s.clone())
                    .map_err(|_| self.error("this string isn't valid UTF-8 text"))?;
                self.advance()?;
                Ok(s)
            }
            _ => Err(self.error(format!(
                "expected a string in quotes, found {}",
                self.describe()
            ))),
        }
    }

    /// A whole number, maybe negative: decimal, hex (0x) or octal (0...).
    fn int(&mut self) -> Result<i64, String> {
        let neg = self.eat_sym('-')?;
        let (line, col) = (self.line, self.col);
        let text = match &self.tok {
            Tok::Int(s) => s.clone(),
            _ => {
                return Err(self.error(format!(
                    "expected a whole number, found {}",
                    self.describe()
                )))
            }
        };
        self.advance()?;
        let v =
            parse_int(&text).ok_or_else(|| format!("{line}:{col}: {text} isn't a whole number"))?;
        let v = if neg { -v } else { v };
        i64::try_from(v).map_err(|_| format!("{line}:{col}: {text} is too big"))
    }

    fn end_statement(&mut self) -> Result<(), String> {
        self.expect_sym(';')
    }

    fn full_name(&self, scope: &str, name: &str) -> String {
        if scope.is_empty() {
            name.to_string()
        } else {
            format!("{scope}.{name}")
        }
    }

    fn file(&mut self, name: &str) -> Result<File, String> {
        let mut imports = Vec::new();
        let mut public_imports = Vec::new();
        let mut weak_imports = Vec::new();
        let mut services = Vec::new();
        let mut options = Options::default();
        let mut saw_syntax = false;
        if self.is_word("syntax") || self.is_word("edition") {
            if self.is_word("edition") {
                return Err(self.error(
                    "editions (`edition = \"2023\"`) aren't supported yet: use `syntax = \"proto3\"` or \"proto2\"",
                ));
            }
            self.advance()?;
            self.expect_sym('=')?;
            let (line, col) = (self.line, self.col);
            let s = self.string()?;
            self.syntax = match s.as_str() {
                "proto2" => Syntax::Proto2,
                "proto3" => Syntax::Proto3,
                _ => {
                    return Err(format!(
                        "{line}:{col}: unknown syntax {s:?}: it's \"proto2\" or \"proto3\""
                    ))
                }
            };
            self.end_statement()?;
            saw_syntax = true;
        }
        let _ = saw_syntax; // no syntax line means proto2, as in protoc
        let mut saw_package = false;
        loop {
            if self.tok == Tok::End {
                break;
            }
            if self.eat_sym(';')? {
                continue;
            }
            let (line, col) = (self.line, self.col);
            let word = self.ident()?;
            match word.as_str() {
                "import" => {
                    if self.is_word("public") {
                        public_imports.push(imports.len());
                        self.advance()?;
                    } else if self.is_word("weak") {
                        weak_imports.push(imports.len());
                        self.advance()?;
                    }
                    imports.push(self.string()?);
                    self.end_statement()?;
                }
                "package" => {
                    if saw_package {
                        return Err(format!("{line}:{col}: a second `package` line"));
                    }
                    saw_package = true;
                    self.package = self.full_ident()?;
                    self.end_statement()?;
                }
                "option" => options.written.push(self.option_statement()?),
                "message" => {
                    let scope = self.package.clone();
                    self.message(&scope)?;
                }
                "enum" => {
                    let scope = self.package.clone();
                    self.enum_(&scope, line)?;
                }
                "service" => services.push(self.service()?),
                "extend" => {
                    let scope = self.package.clone();
                    self.extend(&scope)?;
                }
                "syntax" => return Err(format!("{line}:{col}: `syntax` must be the first line")),
                _ => return Err(format!("{line}:{col}: unexpected `{word}` (expected message, enum, service, import, package or option)")),
            }
        }
        Ok(File {
            name: name.to_string(),
            syntax: self.syntax,
            package: self.package.clone(),
            imports,
            public_imports,
            weak_imports,
            messages: std::mem::take(&mut self.messages),
            enums: std::mem::take(&mut self.enums),
            services,
            extensions: std::mem::take(&mut self.extensions),
            options,
        })
    }

    /// `option name = value;`, after its first word.
    fn option_statement(&mut self) -> Result<Opt, String> {
        let o = self.option()?;
        self.end_statement()?;
        Ok(o)
    }

    /// `name = value`.
    fn option(&mut self) -> Result<Opt, String> {
        let (line, col) = (self.line, self.col);
        let path = self.option_name()?;
        self.expect_sym('=')?;
        Ok(Opt {
            path,
            value: self.constant()?,
            line,
            col,
        })
    }

    /// `[name = value, name = value]`, if it's there.
    fn bracket_options(&mut self) -> Result<Options, String> {
        let mut out = Options::default();
        if !self.eat_sym('[')? {
            return Ok(out);
        }
        loop {
            out.written.push(self.option()?);
            if self.eat_sym(']')? {
                return Ok(out);
            }
            self.expect_sym(',')?;
        }
    }

    /// `java_package`, `(my.ext).field`.
    fn option_name(&mut self) -> Result<Vec<Part>, String> {
        let mut path = Vec::new();
        loop {
            if self.eat_sym('(')? {
                path.push(Part {
                    name: self.full_ident()?,
                    extension: true,
                });
                self.expect_sym(')')?;
            } else {
                path.push(Part {
                    name: self.ident()?,
                    extension: false,
                });
            }
            if !self.eat_sym('.')? {
                return Ok(path);
            }
        }
    }

    /// An option's value: a word, a number, a string, or a message in
    /// braces (protobuf's text format).
    fn constant(&mut self) -> Result<Value, String> {
        if self.eat_sym('{')? {
            return Ok(Value::Message(self.text_message('}')?));
        }
        let neg = self.eat_sym('-')?;
        if !neg {
            self.eat_sym('+')?;
        }
        let sign = if neg { "-" } else { "" };
        Ok(match self.advance()? {
            Tok::Ident(w) => Value::Word(format!("{sign}{w}")),
            Tok::Int(n) => Value::Int(format!("{sign}{n}")),
            Tok::Float(n) => Value::Float(format!("{sign}{n}")),
            Tok::Str(b) => Value::Str(b),
            other => {
                return Err(self.error(format!(
                    "expected a value, found {}",
                    match other {
                        Tok::Sym(c) => format!("`{c}`"),
                        _ => "the end of the file".into(),
                    }
                )))
            }
        })
    }

    /// The fields of a message in text format, up to `close`:
    /// `max: 3, tags: ["a", "b"] inner { safe: true }`.
    fn text_message(&mut self, close: char) -> Result<Vec<Text>, String> {
        let mut out = Vec::new();
        self.depth += 1;
        if self.depth > 100 {
            return Err(self.error("messages more than 100 deep in an option"));
        }
        while !self.eat_sym(close)? {
            // `[my.ext]` is an extension, `[type.googleapis.com/a.B]` a
            // google.protobuf.Any holding an a.B.
            let name = if self.eat_sym('[')? {
                let mut name = self.full_ident()?;
                while self.eat_sym('/')? {
                    name = format!("{name}/{}", self.full_ident()?);
                }
                self.expect_sym(']')?;
                Part {
                    name,
                    extension: true,
                }
            } else {
                Part {
                    name: self.ident()?,
                    extension: false,
                }
            };
            let colon = self.eat_sym(':')?;
            let value = if self.eat_sym('[')? {
                let mut list = Vec::new();
                while !self.eat_sym(']')? {
                    if !list.is_empty() {
                        self.expect_sym(',')?;
                    }
                    list.push(self.text_value()?);
                }
                Value::List(list)
            } else if colon || self.is_sym('{') || self.is_sym('<') {
                self.text_value()?
            } else {
                return Err(self.error(format!("expected `:`, found {}", self.describe())));
            };
            out.push(Text { name, value });
            if !self.eat_sym(',')? {
                self.eat_sym(';')?;
            }
        }
        self.depth -= 1;
        Ok(out)
    }

    fn text_value(&mut self) -> Result<Value, String> {
        if self.eat_sym('<')? {
            return Ok(Value::Message(self.text_message('>')?));
        }
        self.constant()
    }

    /// `[packed = true, default = 3, json_name = "x"]`, after a field.
    /// `default` and `json_name` are the field's own, not options.
    fn field_options(&mut self, f: &mut Field) -> Result<(), String> {
        for o in self.bracket_options()?.written {
            let (line, col) = (o.line, o.col);
            let name = match &o.path[..] {
                [p] if !p.extension => p.name.as_str(),
                _ => "",
            };
            match name {
                "default" => {
                    if self.syntax == Syntax::Proto3 {
                        return Err(format!("{line}:{col}: proto3 has no `default` values (every field's default is 0, \"\" or false)"));
                    }
                    f.default = Some(o.value.text());
                    if let Value::Str(b) = o.value {
                        f.default_raw = Some(b);
                    }
                    continue;
                }
                "json_name" => {
                    f.json_name = Some(o.value.text());
                    continue;
                }
                "packed" => {
                    f.packed = Some(match o.value.text().as_str() {
                        "true" => true,
                        "false" => false,
                        _ => return Err(format!("{line}:{col}: `packed` is true or false")),
                    })
                }
                _ => {}
            }
            f.options.written.push(o);
        }
        Ok(())
    }

    fn message(&mut self, scope: &str) -> Result<(), String> {
        let line = self.line;
        let name = self.new_name(scope, "a message")?;
        let full = self.full_name(scope, &name);
        let at = self.messages.len();
        self.messages.push(Message {
            full: full.clone(),
            fields: Vec::new(),
            oneofs: Vec::new(),
            map_entry: false,
            line,
            extension_ranges: Vec::new(),
            reserved_ranges: Vec::new(),
            reserved_names: Vec::new(),
            options: Options::default(),
            oneof_options: Vec::new(),
        });
        self.expect_sym('{')?;
        self.message_body(at, &full, None)?;
        Ok(())
    }

    /// Fields, nested types and the rest, up to the closing `}`. `oneof`:
    /// the `oneof` the fields go in, while reading one.
    fn message_body(&mut self, at: usize, full: &str, oneof: Option<usize>) -> Result<(), String> {
        loop {
            if self.eat_sym('}')? {
                return Ok(());
            }
            if self.eat_sym(';')? {
                continue;
            }
            if self.tok == Tok::End {
                return Err(self.error(format!("message {full} has no closing `}}`")));
            }
            let (line, col) = (self.line, self.col);
            let word = match &self.tok {
                Tok::Ident(s) => s.clone(),
                // `.shop.Money total = 1;`: a type by its whole name.
                Tok::Sym('.') => String::new(),
                _ => return Err(self.error(format!("expected a field, found {}", self.describe()))),
            };
            match word.as_str() {
                "message" if oneof.is_none() => {
                    self.advance()?;
                    self.message(full)?;
                }
                "enum" if oneof.is_none() => {
                    self.advance()?;
                    self.enum_(full, line)?;
                }
                "option" => {
                    self.advance()?;
                    let o = self.option_statement()?;
                    let m = &mut self.messages[at];
                    match oneof {
                        Some(i) => m.oneof_options[i].written.push(o),
                        None => m.options.written.push(o),
                    }
                }
                "reserved" if oneof.is_none() => {
                    self.advance()?;
                    let (ranges, names, _) = self.ranges(536870911)?;
                    for (a, b) in ranges {
                        self.messages[at].reserved_ranges.push((a, b + 1));
                    }
                    self.messages[at].reserved_names.extend(names);
                }
                "extensions" if oneof.is_none() => {
                    self.advance()?;
                    let (ranges, _, options) = self.ranges(536870911)?;
                    for (a, b) in ranges {
                        let r = (a, b + 1, options.clone());
                        self.messages[at].extension_ranges.push(r);
                    }
                }
                "extend" if oneof.is_none() => {
                    self.advance()?;
                    self.extend(full)?;
                }
                "oneof" if oneof.is_none() => {
                    self.advance()?;
                    let name = self.new_name(full, "a oneof")?;
                    let index = self.messages[at].oneofs.len();
                    self.messages[at].oneofs.push(name);
                    self.messages[at].oneof_options.push(Options::default());
                    self.expect_sym('{')?;
                    self.message_body(at, full, Some(index))?;
                }
                "map" if matches!(self.lex.peek_after_space(), b'<') => {
                    self.advance()?;
                    if oneof.is_some() {
                        return Err(format!("{line}:{col}: a map can't be in a oneof"));
                    }
                    self.map_field(at, line)?;
                }
                _ => self.field(at, full, oneof, line, col)?,
            }
        }
    }

    /// `2, 15, 9 to 11, 100 to max` or `"foo", "bar"`, up to the `;`
    /// (maybe with options in brackets before it): the ranges, both ends
    /// included, the names, and the options.
    fn ranges(&mut self, max: i64) -> Result<Ranges, String> {
        let mut ranges = Vec::new();
        let mut names = Vec::new();
        loop {
            if matches!(self.tok, Tok::Str(_)) {
                names.push(self.string()?);
            } else {
                let start = self.int()?;
                let mut end = start;
                if self.is_word("to") {
                    self.advance()?;
                    if self.is_word("max") {
                        self.advance()?;
                        end = max;
                    } else {
                        end = self.int()?;
                    }
                }
                if end < start {
                    return Err(self.error(format!("a range from {start} down to {end}")));
                }
                ranges.push((start, end));
            }
            if !self.eat_sym(',')? {
                break;
            }
        }
        let options = self.bracket_options()?;
        self.end_statement()?;
        Ok((ranges, names, options))
    }

    fn label(&mut self, oneof: Option<usize>) -> Result<Label, String> {
        let (line, col) = (self.line, self.col);
        let label = if self.is_word("optional") {
            Label::Optional
        } else if self.is_word("required") {
            Label::Required
        } else if self.is_word("repeated") {
            Label::Repeated
        } else {
            if self.syntax == Syntax::Proto2 && oneof.is_none() {
                // `optional` is required in proto2 outside a oneof, unless
                // the next word is a type followed by a name (a group or
                // a field written without one is an error in protoc too).
                return Err(format!(
                    "{line}:{col}: proto2 fields need a label: optional, required or repeated"
                ));
            }
            return Ok(Label::Plain);
        };
        if oneof.is_some() {
            return Err(format!("{line}:{col}: fields in a oneof have no label"));
        }
        if label == Label::Required && self.syntax == Syntax::Proto3 {
            return Err(format!("{line}:{col}: proto3 has no `required` fields"));
        }
        self.advance()?;
        Ok(label)
    }

    fn field(
        &mut self,
        at: usize,
        full: &str,
        oneof: Option<usize>,
        line: usize,
        col: usize,
    ) -> Result<(), String> {
        let mut label = self.label(oneof)?;
        if oneof.is_some() {
            label = Label::Optional;
        }
        let ty = self.full_ident()?;
        if ty == "group" {
            return self.group(at, full, label, oneof, line);
        }
        let name = self.new_name(full, "a field")?;
        self.expect_sym('=')?;
        let (nline, ncol) = (self.line, self.col);
        let number = self.int()?;
        check_number(number).map_err(|e| format!("{nline}:{ncol}: {e}"))?;
        let kind = match Scalar::named(&ty) {
            Some(s) => Kind::Scalar(s),
            None => Kind::Unresolved(ty),
        };
        let mut f = Field {
            name,
            number,
            label,
            kind,
            oneof,
            packed: None,
            default: None,
            default_raw: None,
            json_name: None,
            group: false,
            line,
            options: Options::default(),
        };
        self.field_options(&mut f)?;
        if f.packed.is_some() && label != Label::Repeated {
            return Err(format!("{line}:{col}: only repeated fields can be packed"));
        }
        self.end_statement()?;
        self.messages[at].fields.push(f);
        Ok(())
    }

    /// proto2's `optional group Place = 2 { ... }`: a message type named
    /// `Place`, and a field `place` holding one, written as a group.
    fn group(
        &mut self,
        at: usize,
        full: &str,
        label: Label,
        oneof: Option<usize>,
        line: usize,
    ) -> Result<(), String> {
        let (gline, gcol) = (self.line, self.col);
        if self.syntax == Syntax::Proto3 {
            return Err(format!(
                "{gline}:{gcol}: proto3 has no groups: use a message field"
            ));
        }
        let name = self.ident()?;
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(format!(
                "{gline}:{gcol}: a group's name starts with a capital letter"
            ));
        }
        for (name, what) in [(&name, "a message"), (&name.to_lowercase(), "a field")] {
            self.define(full, name, what)
                .map_err(|e| format!("{gline}:{gcol}: {e}"))?;
        }
        self.expect_sym('=')?;
        let number = self.int()?;
        check_number(number).map_err(|e| format!("{gline}:{gcol}: {e}"))?;
        let mut f = Field {
            name: name.to_lowercase(),
            number,
            label,
            kind: Kind::Message(self.full_name(full, &name)),
            oneof,
            packed: None,
            default: None,
            default_raw: None,
            json_name: None,
            group: true,
            line,
            options: Options::default(),
        };
        self.field_options(&mut f)?;
        self.messages[at].fields.push(f);
        let gfull = self.full_name(full, &name);
        let gat = self.messages.len();
        self.messages.push(Message {
            full: gfull.clone(),
            fields: Vec::new(),
            oneofs: Vec::new(),
            map_entry: false,
            line,
            extension_ranges: Vec::new(),
            reserved_ranges: Vec::new(),
            reserved_names: Vec::new(),
            options: Options::default(),
            oneof_options: Vec::new(),
        });
        self.expect_sym('{')?;
        self.message_body(gat, &gfull, None)
    }

    /// `map<string, int64> stock = 5;`
    fn map_field(&mut self, at: usize, line: usize) -> Result<(), String> {
        self.expect_sym('<')?;
        let (kline, kcol) = (self.line, self.col);
        let key = self.full_ident()?;
        let key_kind = match Scalar::named(&key) {
            Some(Scalar::Double | Scalar::Float | Scalar::Bytes) | None => {
                return Err(format!(
                    "{kline}:{kcol}: a map's key is a whole number, a bool or a string, not `{key}`"
                ))
            }
            Some(s) => Kind::Scalar(s),
        };
        self.expect_sym(',')?;
        let value = self.full_ident()?;
        self.expect_sym('>')?;
        let full = self.messages[at].full.clone();
        let name = self.new_name(&full, "a field")?;
        self.expect_sym('=')?;
        let (nline, ncol) = (self.line, self.col);
        let number = self.int()?;
        check_number(number).map_err(|e| format!("{nline}:{ncol}: {e}"))?;
        let value_kind = match Scalar::named(&value) {
            Some(s) => Kind::Scalar(s),
            None => Kind::Unresolved(value),
        };
        let mut f = Field {
            name,
            number,
            label: Label::Repeated,
            kind: Kind::Map(Box::new(key_kind), Box::new(value_kind)),
            oneof: None,
            packed: None,
            default: None,
            default_raw: None,
            json_name: None,
            group: false,
            line,
            options: Options::default(),
        };
        self.field_options(&mut f)?;
        self.end_statement()?;
        self.messages[at].fields.push(f);
        Ok(())
    }

    fn enum_(&mut self, scope: &str, line: usize) -> Result<(), String> {
        let name = self.new_name(scope, "an enum")?;
        let full = self.full_name(scope, &name);
        self.expect_sym('{')?;
        let mut values: Vec<(String, i64)> = Vec::new();
        let mut reserved_ranges = Vec::new();
        let mut reserved_names: Vec<String> = Vec::new();
        let mut places = Vec::new();
        let mut alias = false;
        let mut options = Options::default();
        let mut value_options = Vec::new();
        loop {
            if self.eat_sym('}')? {
                break;
            }
            if self.eat_sym(';')? {
                continue;
            }
            let (vline, vcol) = (self.line, self.col);
            if self.is_word("option") {
                self.advance()?;
                let o = self.option_statement()?;
                if o.path[0].name == "allow_alias" && o.value.text() == "true" {
                    alias = true;
                }
                options.written.push(o);
                continue;
            }
            if self.is_word("reserved") {
                self.advance()?;
                let (ranges, names, _) = self.ranges(2147483647)?;
                reserved_ranges.extend(ranges);
                reserved_names.extend(names);
                continue;
            }
            if self.tok == Tok::End {
                return Err(self.error(format!("enum {full} has no closing `}}`")));
            }
            let vname = self.ident()?;
            self.expect_sym('=')?;
            let n = self.int()?;
            if n < i32::MIN as i64 || n > i32::MAX as i64 {
                return Err(format!("{vline}:{vcol}: enum values are 32-bit numbers"));
            }
            let opts = self.bracket_options()?;
            self.end_statement()?;
            if values.iter().any(|(v, _)| *v == vname) {
                return Err(format!(
                    "{vline}:{vcol}: `{vname}` is already in enum {full}"
                ));
            }
            if !alias {
                if let Some((other, _)) = values.iter().find(|(_, m)| *m == n) {
                    return Err(format!(
                        "{vline}:{vcol}: `{vname}` and `{other}` both have the number {n} (add `option allow_alias = true;` if that's meant)"
                    ));
                }
            }
            self.define(scope, &vname, "a value of an enum")
                .map_err(|e| format!("{vline}:{vcol}: {e}"))?;
            places.push((vline, vcol));
            values.push((vname, n));
            value_options.push(opts);
        }
        if values.is_empty() {
            return Err(format!("{line}:1: enum {full} has no values"));
        }
        for ((v, n), (line, col)) in values.iter().zip(places) {
            let kept = |&(a, b): &(i64, i64)| (a..=b).contains(n);
            if reserved_ranges.iter().any(kept) {
                return Err(format!(
                    "{line}:{col}: `{v}` has the number {n}, which is reserved in {full}"
                ));
            }
            if reserved_names.contains(v) {
                return Err(format!("{line}:{col}: `{v}` is a reserved name in {full}"));
            }
        }
        if self.syntax == Syntax::Proto3 && values[0].1 != 0 {
            return Err(format!(
                "{line}:1: enum {full}: in proto3, the first value must be 0 (it's the default)"
            ));
        }
        self.enums.push(Enum {
            name,
            full,
            package: self.package.clone(),
            values,
            reserved_ranges,
            reserved_names,
            closed: self.syntax == Syntax::Proto2,
            options,
            value_options,
        });
        Ok(())
    }

    fn service(&mut self) -> Result<Service, String> {
        let name = self.ident()?;
        self.expect_sym('{')?;
        let mut methods = Vec::new();
        let mut service_options = Options::default();
        loop {
            if self.eat_sym('}')? {
                break;
            }
            if self.eat_sym(';')? {
                continue;
            }
            if self.is_word("option") {
                self.advance()?;
                service_options.written.push(self.option_statement()?);
                continue;
            }
            let (line, col) = (self.line, self.col);
            let word = self.ident()?;
            if word != "rpc" {
                return Err(format!("{line}:{col}: expected `rpc`, found `{word}`"));
            }
            let mname = self.ident()?;
            self.expect_sym('(')?;
            let client_streams = self.stream_word()?;
            let input = self.full_ident()?;
            self.expect_sym(')')?;
            if self.ident()? != "returns" {
                return Err(self.error("expected `returns`"));
            }
            self.expect_sym('(')?;
            let server_streams = self.stream_word()?;
            let output = self.full_ident()?;
            self.expect_sym(')')?;
            let mut options = Options::default();
            if self.eat_sym('{')? {
                // Braces alone are options too, empty ones, as for protoc.
                options.braces = true;
                loop {
                    if self.eat_sym('}')? {
                        break;
                    }
                    if self.eat_sym(';')? {
                        continue;
                    }
                    if self.ident()? != "option" {
                        return Err(self.error("only options go in a method's braces"));
                    }
                    options.written.push(self.option_statement()?);
                }
            } else {
                self.end_statement()?;
            }
            methods.push(Method {
                name: mname,
                input,
                output,
                client_streams,
                server_streams,
                options,
            });
        }
        Ok(Service {
            name,
            methods,
            options: service_options,
        })
    }

    /// `stream` before a method's message type, if it's there.
    fn stream_word(&mut self) -> Result<bool, String> {
        // `stream` is also a valid type name: it's the word only if a name follows.
        if self.is_word("stream")
            && matches!(self.lex.peek_after_space(), b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'.')
        {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// `extend Foo { ... }`: proto2 extensions, declared in `scope`.
    /// Read like a message's fields, then kept apart.
    fn extend(&mut self, scope: &str) -> Result<(), String> {
        let (line, col) = (self.line, self.col);
        let extendee = self.full_ident()?;
        self.expect_sym('{')?;
        let at = self.messages.len();
        let holder = format!("{scope}.<extend {extendee}>");
        self.messages.push(Message {
            full: holder.clone(),
            fields: Vec::new(),
            oneofs: Vec::new(),
            map_entry: false,
            line,
            extension_ranges: Vec::new(),
            reserved_ranges: Vec::new(),
            reserved_names: Vec::new(),
            options: Options::default(),
            oneof_options: Vec::new(),
        });
        self.message_body(at, &holder, None)?;
        if self.messages.len() != at + 1 {
            return Err(format!(
                "{line}:{col}: only plain fields go in an `extend` block (groups and messages in one aren't supported)"
            ));
        }
        let held = self.messages.pop().expect("pushed above");
        if !held.oneofs.is_empty() {
            return Err(format!("{line}:{col}: an `extend` block has no oneofs"));
        }
        for field in held.fields {
            self.extensions.push(Extension {
                scope: scope.to_string(),
                extendee: extendee.clone(),
                field,
            });
        }
        Ok(())
    }
}

impl<'a> Lexer<'a> {
    /// The first byte after spaces, without reading anything.
    fn peek_after_space(&self) -> u8 {
        let mut i = self.at;
        while i < self.src.len() && self.src[i].is_ascii_whitespace() {
            i += 1;
        }
        self.src.get(i).copied().unwrap_or(0)
    }
}

/// A field number protobuf allows: 1 to 2^29 - 1, not 19000 to 19999.
fn check_number(n: i64) -> Result<(), String> {
    if !(1..=536_870_911).contains(&n) {
        return Err(format!("field numbers are 1 to 536870911, not {n}"));
    }
    if (19000..=19999).contains(&n) {
        return Err(format!(
            "field numbers 19000 to 19999 are kept for protobuf itself, not {n}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- names

/// Every file a program's `.proto` files import, read and with names
/// resolved: the files asked for first, then their imports.
pub struct Set {
    pub files: Vec<File>,
    /// The module each file's code goes in, by the file's name.
    pub modules: HashMap<String, String>,
}

/// Reads `paths` and everything they import, looking for imports in
/// `include` folders (`-I`), then among the files protobuf itself ships
/// (google/protobuf/*.proto). `full_names`: every module is named after its
/// file's whole path.
pub fn load(paths: &[PathBuf], include: &[PathBuf], full_names: bool) -> Result<Set, String> {
    let mut files: Vec<File> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut todo: Vec<(String, Option<PathBuf>)> = Vec::new();
    for p in paths {
        // Named relative to the include folder it's in, as protoc does.
        let p = p.strip_prefix(".").unwrap_or(p);
        let name = include
            .iter()
            .find_map(|i| {
                p.strip_prefix(i.strip_prefix(".").unwrap_or(i))
                    .ok()
                    .filter(|r| !r.as_os_str().is_empty())
            })
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        todo.push((name, Some(p.to_path_buf())));
    }
    while let Some((name, path)) = todo.pop() {
        if by_name.contains_key(&name) {
            continue;
        }
        let text = match path {
            Some(p) => {
                fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?
            }
            None => find_import(&name, include)?,
        };
        // (Windows' Notepad begins a file with a mark.)
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let f = parse(&name, text)?;
        for i in &f.imports {
            todo.push((i.clone(), None));
        }
        by_name.insert(name, files.len());
        files.push(f);
    }
    resolve(&mut files)?;
    options::encode(&mut files)?;
    let modules = modules(&files, full_names)?;
    Ok(Set { files, modules })
}

fn find_import(name: &str, include: &[PathBuf]) -> Result<String, String> {
    for dir in include {
        let p = dir.join(name);
        if p.is_file() {
            return fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()));
        }
    }
    if let Some(text) = well_known(name) {
        return Ok(text.to_string());
    }
    let looked: Vec<String> = include.iter().map(|p| p.display().to_string()).collect();
    Err(format!(
        "cannot find the import {name:?} (looked in {}; add the folder it's in with -I)",
        if looked.is_empty() {
            "no folders".to_string()
        } else {
            looked.join(", ")
        }
    ))
}

/// The files protobuf itself ships, whose types every program can import.
pub fn well_known(name: &str) -> Option<&'static str> {
    WELL_KNOWN.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

pub const WELL_KNOWN: &[(&str, &str)] = &[
    (
        "google/protobuf/any.proto",
        include_str!("protoc/any.proto"),
    ),
    (
        "google/protobuf/api.proto",
        include_str!("protoc/api.proto"),
    ),
    (
        "google/protobuf/descriptor.proto",
        include_str!("protoc/descriptor.proto"),
    ),
    (
        "google/protobuf/duration.proto",
        include_str!("protoc/duration.proto"),
    ),
    (
        "google/protobuf/empty.proto",
        include_str!("protoc/empty.proto"),
    ),
    (
        "google/protobuf/field_mask.proto",
        include_str!("protoc/field_mask.proto"),
    ),
    (
        "google/protobuf/source_context.proto",
        include_str!("protoc/source_context.proto"),
    ),
    (
        "google/protobuf/struct.proto",
        include_str!("protoc/struct.proto"),
    ),
    (
        "google/protobuf/timestamp.proto",
        include_str!("protoc/timestamp.proto"),
    ),
    (
        "google/protobuf/type.proto",
        include_str!("protoc/type.proto"),
    ),
    (
        "google/protobuf/wrappers.proto",
        include_str!("protoc/wrappers.proto"),
    ),
];

/// Every type name in the set, resolved to a message or an enum, by
/// protobuf's scoping rules: a name is looked up in the scope it's written
/// in, then each enclosing one (`a.b.C`, then `a.C`, then `C`).
fn resolve(files: &mut [File]) -> Result<(), String> {
    let mut kinds: BTreeMap<String, bool> = BTreeMap::new(); // full name -> is a message
    for f in files.iter() {
        for m in &f.messages {
            kinds.insert(m.full.clone(), true);
        }
        for e in &f.enums {
            kinds.insert(e.full.clone(), false);
        }
    }
    let find = |scope: &str, name: &str| -> Option<(String, bool)> {
        if let Some(abs) = name.strip_prefix('.') {
            return kinds.get(abs).map(|&m| (abs.to_string(), m));
        }
        // The first part of the name decides the scope; the rest must be
        // in it (protoc's rule).
        let first = name.split('.').next().unwrap_or(name);
        let mut s = scope.to_string();
        loop {
            let candidate_first = if s.is_empty() {
                first.to_string()
            } else {
                format!("{s}.{first}")
            };
            let has_first = kinds.contains_key(&candidate_first)
                || kinds
                    .keys()
                    .any(|k| k.starts_with(&format!("{candidate_first}.")));
            if has_first {
                let full = if s.is_empty() {
                    name.to_string()
                } else {
                    format!("{s}.{name}")
                };
                return kinds.get(&full).map(|&m| (full, m));
            }
            if s.is_empty() {
                return None;
            }
            s = match s.rfind('.') {
                Some(i) => s[..i].to_string(),
                None => String::new(),
            };
        }
    };
    for file in files.iter_mut() {
        let fname = file.name.clone();
        for mi in 0..file.messages.len() {
            let scope = file.messages[mi].full.clone();
            for fd in 0..file.messages[mi].fields.len() {
                let field = &file.messages[mi].fields[fd];
                let line = field.line;
                let kind = field.kind.clone();
                let resolved = resolve_kind(&kind, &scope, &find)
                    .map_err(|n| format!("{fname}:{line}: unknown type `{n}` (not a message or an enum this file or its imports define)"))?;
                file.messages[mi].fields[fd].kind = resolved;
            }
        }
        for ei in 0..file.extensions.len() {
            let x = &file.extensions[ei];
            let line = x.field.line;
            let scope = x.scope.clone();
            let resolved = resolve_kind(&x.field.kind, &scope, &find)
                .map_err(|n| format!("{fname}:{line}: unknown type `{n}` (not a message or an enum this file or its imports define)"))?;
            let extendee = match find(&scope, &x.extendee) {
                Some((full, true)) => full,
                _ => {
                    return Err(format!(
                        "{fname}:{line}: `extend {}`: no such message",
                        x.extendee
                    ))
                }
            };
            file.extensions[ei].field.kind = resolved;
            file.extensions[ei].extendee = extendee;
        }
        let package = file.package.clone();
        for si in 0..file.services.len() {
            for mi in 0..file.services[si].methods.len() {
                for input in [true, false] {
                    let m = &file.services[si].methods[mi];
                    let name = if input {
                        m.input.clone()
                    } else {
                        m.output.clone()
                    };
                    match find(&package, &name) {
                        Some((full, true)) => {
                            let m = &mut file.services[si].methods[mi];
                            if input {
                                m.input = full;
                            } else {
                                m.output = full;
                            }
                        }
                        _ => {
                            let s = &file.services[si];
                            return Err(format!(
                                "{fname}: {}.{} uses `{name}`, which isn't a message",
                                s.name, s.methods[mi].name
                            ));
                        }
                    }
                }
            }
        }
    }
    // A map's value can be a message or an enum, but its key is a scalar;
    // and a field's number is used once per message.
    for f in files.iter() {
        for m in &f.messages {
            let mut seen: HashMap<i64, &str> = HashMap::new();
            let mut in_json: HashMap<String, &str> = HashMap::new();
            for fd in &m.fields {
                let inside = |a: i64, b: i64| (a..b).contains(&fd.number);
                let why = if m.reserved_ranges.iter().any(|&(a, b)| inside(a, b)) {
                    format!("has the number {}, which is reserved", fd.number)
                } else if m.reserved_names.contains(&fd.name) {
                    "is a reserved name".to_string()
                } else if m.extension_ranges.iter().any(|r| inside(r.0, r.1)) {
                    format!("has the number {}, which is kept for extensions", fd.number)
                } else {
                    String::new()
                };
                if !why.is_empty() {
                    return Err(format!(
                        "{}:{}: `{}` {why} in {}",
                        f.name, fd.line, fd.name, m.full
                    ));
                }
                let json = fd.json_name.clone().unwrap_or_else(|| json_name(&fd.name));
                if let Some(other) = in_json.insert(json.clone(), &fd.name) {
                    if f.syntax == Syntax::Proto3 {
                        return Err(format!(
                            "{}:{}: `{}` and `{other}` are both called `{json}` in JSON, in {} (`json_name = \"...\"` gives one another)",
                            f.name, fd.line, fd.name, m.full
                        ));
                    }
                }
                if let Some(other) = seen.insert(fd.number, &fd.name) {
                    return Err(format!(
                        "{}:{}: `{}` and `{other}` both have the number {} in {}",
                        f.name, fd.line, fd.name, fd.number, m.full
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Finds a type's full name from where it's used: the name, and whether
/// it's a message (an enum otherwise).
type Finder<'a> = dyn Fn(&str, &str) -> Option<(String, bool)> + 'a;

fn resolve_kind(kind: &Kind, scope: &str, find: &Finder) -> Result<Kind, String> {
    Ok(match kind {
        Kind::Unresolved(n) => match find(scope, n) {
            Some((full, true)) => Kind::Message(full),
            Some((full, false)) => Kind::Enum(full),
            None => return Err(n.clone()),
        },
        Kind::Map(k, v) => Kind::Map(k.clone(), Box::new(resolve_kind(v, scope, find)?)),
        other => other.clone(),
    })
}

impl Set {
    pub fn enum_(&self, full: &str) -> Option<(&File, &Enum)> {
        self.files
            .iter()
            .find_map(|f| f.enums.iter().find(|e| e.full == full).map(|e| (f, e)))
    }
}

// ---------------------------------------------------------------- writing BinX

/// BinX's words, which a field can't be named: `type` becomes `type_`.
const RESERVED: &[&str] = &[
    "fn",
    "extern",
    "import",
    "let",
    "var",
    "if",
    "else",
    "while",
    "return",
    "true",
    "false",
    "and",
    "or",
    "not",
    "type",
    "enum",
    "for",
    "in",
    "match",
    "none",
    "nil",
    "break",
    "continue",
    "spawn",
    "self",
    "some",
    "private",
    "catch",
    "as",
    // The generated methods.
    "encode",
    "unknown_fields",
];

fn field_ident(name: &str) -> String {
    if RESERVED.contains(&name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// The same for a function or a type, which can't have a name that BinX keeps for later
/// either (a field can): `rpc Select` becomes `select_`.
fn declared_ident(name: &str) -> String {
    match crate::edition::reserved(name) {
        Some(_) => format!("{name}_"),
        None => field_ident(name),
    }
}

/// `SHIPPING_FREE` -> `ShippingFree`, `line_item` -> `LineItem`.
fn camel(s: &str) -> String {
    let mut out = String::new();
    for part in s.split('_').filter(|p| !p.is_empty()) {
        let mut cs = part.chars();
        if let Some(c) = cs.next() {
            out.extend(c.to_uppercase());
            // ALL_CAPS words become Capitalized; mixedCase keeps its humps.
            if part.chars().all(|c| !c.is_ascii_lowercase()) {
                out.extend(cs.flat_map(|c| c.to_lowercase()));
            } else {
                out.extend(cs);
            }
        }
    }
    out
}

/// `OrderLine` -> `order_line`.
fn snake(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The module each file's code goes in: `shop/order.proto` -> `order_pb`.
/// Files with the same name in different folders get as many of their
/// folders as it takes to tell them apart: `billing/v1/events.proto` and
/// `shop/v1/events.proto` -> `billing_v1_events_pb` and `shop_v1_events_pb`.
fn modules(files: &[File], full_names: bool) -> Result<HashMap<String, String>, String> {
    let parts: Vec<Vec<&str>> = files
        .iter()
        .map(|f| {
            let name = f.name.strip_suffix(".proto").unwrap_or(&f.name);
            name.split('/')
                .filter(|p| !matches!(*p, "" | "." | ".."))
                .collect()
        })
        .collect();
    let named = |i: usize, n: usize| module_name(&parts[i][parts[i].len().saturating_sub(n)..]);
    let longest = parts.iter().map(Vec::len).max().unwrap_or(0);

    let mut out = HashMap::new();
    let mut taken: HashMap<String, &str> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        let same: Vec<usize> = (0..files.len())
            .filter(|&j| named(j, 1) == named(i, 1))
            .collect();
        let depth = (1..longest)
            .find(|&n| {
                let names: std::collections::HashSet<String> =
                    same.iter().map(|&j| named(j, n)).collect();
                names.len() == same.len()
            })
            .unwrap_or(longest);
        let module = named(i, if full_names { longest } else { depth });
        if let Some(other) = taken.insert(module.clone(), &f.name) {
            return Err(format!(
                "{} and {other} would both be written to {module}.bx: rename one of them",
                f.name
            ));
        }
        out.insert(f.name.clone(), module);
    }
    Ok(out)
}

/// `["shop", "order"]` -> `shop_order_pb`.
fn module_name(parts: &[&str]) -> String {
    let mut m: String = parts
        .join("_")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if m.starts_with(|c: char| c.is_ascii_digit()) {
        m.insert(0, '_');
    }
    format!("{m}_pb")
}

struct Gen<'a> {
    set: &'a Set,
    file: &'a File,
    out: String,
    /// Modules of other files this one uses.
    uses: std::collections::BTreeSet<String>,
    uses_math: bool,
}

impl<'a> Gen<'a> {
    /// A message's or enum's BinX name, as written in this file:
    /// `Order.Line` -> `OrderLine`, or `common_pb.Money` from another file.
    fn name(&mut self, full: &str) -> String {
        let file = self
            .set
            .files
            .iter()
            .find(|f| {
                f.messages.iter().any(|m| m.full == full) || f.enums.iter().any(|e| e.full == full)
            })
            .expect("resolved names exist");
        let local = local_name(file, full);
        if file.name == self.file.name {
            local
        } else {
            let m = self.set.modules[&file.name].clone();
            self.uses.insert(m.clone());
            format!("{m}.{local}")
        }
    }

    fn enum_of(&self, full: &str) -> &'a Enum {
        self.set.enum_(full).expect("resolved").1
    }

    /// The BinX type of one value of `kind`.
    fn value_type(&mut self, kind: &Kind) -> String {
        match kind {
            Kind::Scalar(s) => match s {
                Scalar::Double | Scalar::Float => "Float".into(),
                Scalar::Bool => "Bool".into(),
                Scalar::String => "String".into(),
                Scalar::Bytes => "Bytes".into(),
                _ => "Int".into(),
            },
            Kind::Message(m) | Kind::Enum(m) => self.name(m),
            Kind::Map(k, v) => {
                let k = self.value_type(k);
                let v = self.value_type(v);
                format!("Map[{k}, {v}]")
            }
            Kind::Unresolved(_) => unreachable!("names are resolved before writing"),
        }
    }

    /// A value of `kind` when nothing was stored: 0, "", false, the
    /// enum's first value, an empty message.
    fn zero(&mut self, kind: &Kind) -> String {
        match kind {
            Kind::Scalar(s) => match s {
                Scalar::Double | Scalar::Float => "0.0".into(),
                Scalar::Bool => "false".into(),
                Scalar::String => "\"\"".into(),
                Scalar::Bytes => "\"\".to_bytes()".into(),
                _ => "0".into(),
            },
            Kind::Enum(e) => {
                let en = self.enum_of(e);
                let case = case_name(en, &en.values[0].0);
                self.qualify_case(e, &case)
            }
            Kind::Message(m) => format!("{}()", self.name(m)),
            Kind::Map(..) => "{}".into(),
            Kind::Unresolved(_) => unreachable!(),
        }
    }

    /// An enum case as a value, from this file: `StatusPaid` or
    /// `common_pb.StatusPaid`.
    fn qualify_case(&mut self, enum_full: &str, case: &str) -> String {
        let n = self.name(enum_full);
        match n.split_once('.') {
            Some((m, _)) => format!("{m}.{case}"),
            None => case.to_string(),
        }
    }

    fn line(&mut self, indent: usize, s: &str) {
        if s.is_empty() {
            self.out.push('\n');
            return;
        }
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }
}

/// Types that every BinX program has: a message or an enum with one of these
/// names gets a `_`, like a field named with a keyword.
const BUILT_IN_TYPES: &[&str] = &[
    "Int", "Float", "Decimal", "Bool", "String", "Bytes", "List", "Map", "Channel", "Received",
    "Json", "Error", "Process", "Byte",
];

/// Names in small letters that the code written here uses for something else, or BinX does.
const TAKEN_NAMES: &[&str] = &[
    "data",
    "print",
    "panic",
    "dump",
    "assert",
    "assert_eq",
    "error",
    "channel",
    "channel_named",
    "protobuf",
    "math",
    "grpc",
];

/// `shop.v1.Order.Line` in a file of package `shop.v1` -> `OrderLine`;
/// `Int` -> `Int_`.
fn local_name(file: &File, full: &str) -> String {
    let rest = if file.package.is_empty() {
        full
    } else {
        full.strip_prefix(&format!("{}.", file.package))
            .unwrap_or(full)
    };
    let name = rest.split('.').collect::<String>();
    // (`Invalid` and `Failed` only where the code written here uses BinX's: they have always
    // been free.)
    let fails = || {
        let required = |m: &Message| m.fields.iter().any(|f| f.label == Label::Required);
        !file.services.is_empty() || file.messages.iter().any(required)
    };
    let one_answer = || {
        let mut methods = file.services.iter().flat_map(|s| &s.methods);
        methods.any(|m| m.client_streams && !m.server_streams)
    };
    let taken = BUILT_IN_TYPES.contains(&name.as_str())
        || TAKEN_NAMES.contains(&name.as_str())
        || name == "Invalid" && fails()
        || name == "Failed" && one_answer();
    if taken {
        format!("{name}_")
    } else {
        declared_ident(&name)
    }
}

/// The BinX case for enum value `value`: `Status` + `STATUS_PAID` -> `StatusPaid`.
fn case_name(e: &Enum, value: &str) -> String {
    let prefix = format!("{}_", snake(&e.name).to_uppercase());
    let rest = value
        .strip_prefix(&prefix)
        .filter(|r| !r.is_empty())
        .unwrap_or(value);
    // `OrderStatus` + `Paid`: the enum's name first keeps cases of
    // different enums apart, and keeps a name that starts with a digit a name.
    format!("{}{}", e_local(e), camel(rest))
}

/// An enum's BinX name, which its cases start with: the messages it's in,
/// then its own (`Order.Status` -> `OrderStatus`).
fn e_local(e: &Enum) -> String {
    let rest = if e.package.is_empty() {
        e.full.as_str()
    } else {
        e.full
            .strip_prefix(&format!("{}.", e.package))
            .unwrap_or(&e.full)
    };
    rest.split('.').collect()
}

/// The case for numbers the .proto file doesn't list.
fn unlisted_case(e: &Enum) -> String {
    format!("{}Unlisted", e_local(e))
}

/// Whether a repeated field of this kind is written packed.
fn packed(file: &File, f: &Field) -> bool {
    let packable = match &f.kind {
        Kind::Scalar(s) => s.packable(),
        Kind::Enum(_) => true,
        _ => false,
    };
    packable && f.packed.unwrap_or(file.syntax == Syntax::Proto3)
}

/// The wire type a value of this kind is stored with.
fn wire_of(kind: &Kind, group: bool) -> &'static str {
    if group {
        return "protobuf.GROUP_START";
    }
    match kind {
        Kind::Scalar(Scalar::Double | Scalar::Fixed64 | Scalar::Sfixed64) => "protobuf.FIXED64",
        Kind::Scalar(Scalar::Float | Scalar::Fixed32 | Scalar::Sfixed32) => "protobuf.FIXED32",
        Kind::Scalar(Scalar::String | Scalar::Bytes) | Kind::Message(_) | Kind::Map(..) => {
            "protobuf.LENGTH"
        }
        _ => "protobuf.VARINT",
    }
}

/// The Writer method that writes one value: `w.<method>(number, value)`.
fn write_method(s: Scalar) -> &'static str {
    match s {
        Scalar::Double => "double",
        Scalar::Float => "float",
        Scalar::Int32 | Scalar::Int64 | Scalar::Uint32 | Scalar::Uint64 => "int",
        Scalar::Sint32 | Scalar::Sint64 => "sint",
        Scalar::Fixed32 | Scalar::Sfixed32 => "fixed32",
        Scalar::Fixed64 | Scalar::Sfixed64 => "fixed64",
        Scalar::Bool => "bool",
        Scalar::String => "string",
        Scalar::Bytes => "bytes",
    }
}

/// The Field method that reads one value.
fn read_method(s: Scalar) -> &'static str {
    match s {
        Scalar::Double => "double()",
        Scalar::Float => "float()",
        Scalar::Int32 | Scalar::Sfixed32 => "int32()",
        Scalar::Uint32 => "uint32()",
        Scalar::Int64 | Scalar::Uint64 | Scalar::Fixed64 | Scalar::Sfixed64 => "int()",
        Scalar::Sint32 => "sint32()",
        Scalar::Sint64 => "sint()",
        Scalar::Fixed32 => "fixed32()",
        Scalar::Bool => "bool()",
        Scalar::String => "string()",
        Scalar::Bytes => "bytes()",
    }
}

/// The Field method that reads every value of a repeated number field,
/// packed or not.
fn read_list_method(s: Scalar) -> &'static str {
    match s {
        Scalar::Double => "doubles()",
        Scalar::Float => "floats()",
        Scalar::Int32 => "int32s()",
        Scalar::Uint32 => "uint32s()",
        Scalar::Int64 | Scalar::Uint64 => "ints()",
        Scalar::Sint32 => "sint32s()",
        Scalar::Sint64 => "sints()",
        Scalar::Fixed32 => "fixed32s()",
        Scalar::Sfixed32 => "sfixed32s()",
        Scalar::Fixed64 | Scalar::Sfixed64 => "fixed64s()",
        Scalar::Bool => "bools()",
        Scalar::String | Scalar::Bytes => unreachable!("not packable"),
    }
}

/// The Writer method for a packed list.
fn packed_method(s: Scalar) -> &'static str {
    match s {
        Scalar::Double => "packed_double",
        Scalar::Float => "packed_float",
        Scalar::Int32 | Scalar::Int64 | Scalar::Uint32 | Scalar::Uint64 => "packed_int",
        Scalar::Sint32 | Scalar::Sint64 => "packed_sint",
        Scalar::Fixed32 | Scalar::Sfixed32 => "packed_fixed32",
        Scalar::Fixed64 | Scalar::Sfixed64 => "packed_fixed64",
        Scalar::Bool => "packed_bool",
        Scalar::String | Scalar::Bytes => unreachable!("not packable"),
    }
}

/// The BinX code for one `.proto` file of `set`.
pub fn generate(set: &Set, file: &File) -> Result<String, String> {
    let mut g = Gen {
        set,
        file,
        out: String::new(),
        uses: Default::default(),
        uses_math: false,
    };

    // Names must stay apart once joined: `Order.Line` and `OrderLine`.
    let mut names: HashMap<String, String> = HashMap::new();
    let mut claim = |name: String, what: String| -> Result<(), String> {
        if let Some(other) = names.insert(name.clone(), what.clone()) {
            return Err(format!(
                "{}: {what} and {other} would both be called `{name}` in BinX: rename one of them",
                file.name
            ));
        }
        Ok(())
    };
    for m in &file.messages {
        if m.map_entry {
            continue;
        }
        let n = local_name(file, &m.full);
        claim(n.clone(), format!("message {}", m.full))?;
        claim(
            format!("decode_{}", snake(&n)),
            format!("message {}", m.full),
        )?;
        for (i, o) in m.oneofs.iter().enumerate() {
            let on = format!("{n}{}", camel(o));
            claim(on.clone(), format!("oneof {}.{o}", m.full))?;
            for f in m.fields.iter().filter(|f| f.oneof == Some(i)) {
                claim(
                    format!("{on}{}", camel(&f.name)),
                    format!("field {}.{}", m.full, f.name),
                )?;
            }
        }
    }
    for e in &file.enums {
        let n = local_name(file, &e.full);
        claim(n.clone(), format!("enum {}", e.full))?;
        claim(
            format!("{}_from_number", snake(&n)),
            format!("enum {}", e.full),
        )?;
        let mut seen_numbers = std::collections::HashSet::new();
        for (v, num) in &e.values {
            if seen_numbers.insert(*num) {
                claim(case_name(e, v), format!("value {}.{v}", e.full))?;
            }
        }
        claim(
            unlisted_case(e),
            format!("the unlisted numbers of {}", e.full),
        )?;
    }
    for sv in &file.services {
        let n = camel(&sv.name);
        let what = format!("service {}", sv.name);
        claim(format!("{n}Client"), what.clone())?;
        claim(format!("{}_client", snake(&n)), what.clone())?;
        claim(format!("{n}Server"), what.clone())?;
        claim(format!("add_{}", snake(&n)), what.clone())?;
        let mut methods = std::collections::HashSet::new();
        for m in &sv.methods {
            let mn = declared_ident(&snake(&camel(&m.name)));
            if ["with_timeout", "with_metadata", "with_call", "call"].contains(&mn.as_str()) {
                return Err(format!(
                    "{}: method {}.{} would be `{mn}`, which the generated client uses for its settings: rename the method",
                    file.name, sv.name, m.name
                ));
            }
            if !methods.insert(mn.clone()) {
                return Err(format!(
                    "{}: two methods of {} would both be `{mn}` in BinX: rename one of them",
                    file.name, sv.name
                ));
            }
            if m.client_streams || m.server_streams {
                let mw = format!("method {}.{}", sv.name, m.name);
                claim(format!("{n}{}Stream", camel(&m.name)), mw.clone())?;
                claim(format!("{n}{}ServerStream", camel(&m.name)), mw)?;
            }
        }
    }
    // `type` and `type_` are both `type_` here.
    for m in &file.messages {
        let alone = m.fields.iter().filter(|f| f.oneof.is_none());
        let names = alone.map(|f| &f.name).chain(&m.oneofs);
        let mut seen: HashMap<String, &String> = HashMap::new();
        for name in names {
            if let Some(other) = seen.insert(field_ident(name), name) {
                return Err(format!(
                    "{}:{}: `{other}` and `{name}` of {} would both be `{}` in BinX: rename one of them",
                    file.name, m.line, m.full, field_ident(name)
                ));
            }
        }
    }
    // A default gives its field a function, `get_a`: no other field can be called so.
    for m in &file.messages {
        let alone = m.fields.iter().filter(|f| f.oneof.is_none());
        let fields: Vec<&str> = alone.map(|f| f.name.as_str()).collect();
        for f in m.fields.iter().filter(|f| f.default.is_some()) {
            let get = format!("get_{}", f.name);
            if fields.contains(&get.as_str()) || m.oneofs.contains(&get) {
                return Err(format!(
                    "{}:{}: the function that gives {}.{} or its default, and the field {get}, would both be called `{get}` in BinX: rename one of them",
                    file.name, f.line, m.full, f.name
                ));
            }
        }
    }
    for m in &file.messages {
        for f in &m.fields {
            if let Kind::Map(k, _) = &f.kind {
                if **k == Kind::Scalar(Scalar::Bool) {
                    return Err(format!(
                        "{}:{}: maps with bool keys aren't supported yet (BinX maps have Int or String keys)",
                        file.name, f.line
                    ));
                }
            }
        }
    }

    let mut body = std::mem::take(&mut g.out);
    for e in &file.enums {
        g.enum_code(e);
        g.line(0, "");
    }
    for m in &file.messages {
        g.message_code(m)?;
        g.line(0, "");
    }
    for sv in &file.services {
        g.service_code(sv);
    }
    g.descriptor_code();
    body.push_str(&g.out);

    let mut out = String::new();
    out.push_str(&format!(
        "/*\n  Written by `binx protoc` from {}. Don't change it here: change the\n  .proto file, then run `binx protoc` again.\n*/\n\n",
        file.name
    ));
    out.push_str("import base64\n");
    if !file.services.is_empty() {
        out.push_str("import grpc\n");
    }
    if file.messages.iter().any(|m| !m.map_entry) {
        out.push_str("import protobuf\n");
    }
    if g.uses_math {
        out.push_str("import math\n");
    }
    for m in &g.uses {
        out.push_str(&format!("import {m}\n"));
    }
    out.push('\n');
    out.push_str(body.trim_end());
    out.push('\n');
    Ok(out)
}

impl Gen<'_> {
    fn enum_code(&mut self, e: &Enum) {
        let name = local_name(self.file, &e.full);
        self.line(0, &format!("// enum {}", e.full));
        self.line(0, &format!("enum {name} {{"));
        let mut cases: Vec<(String, i64)> = Vec::new();
        for (v, n) in &e.values {
            if cases.iter().any(|(_, m)| m == n) {
                continue; // an alias: the first name of a number is its case
            }
            cases.push((case_name(e, v), *n));
        }
        for (c, _) in &cases {
            self.line(1, c);
        }
        self.line(
            1,
            "// A number this .proto file doesn't list (a newer one may).",
        );
        self.line(1, &format!("{}(number: Int)", unlisted_case(e)));
        self.line(0, "");
        self.line(1, "fn number(self) -> Int {");
        self.line(2, "match self {");
        for (c, n) in &cases {
            self.line(3, &format!("{c} -> {n}"));
        }
        self.line(3, &format!("{}(n) -> n", unlisted_case(e)));
        self.line(2, "}");
        self.line(1, "}");
        self.line(0, "}");
        self.line(0, "");
        self.line(
            0,
            &format!("fn {}_from_number(n: Int) -> {name} {{", snake(&name)),
        );
        self.line(1, "match n {");
        for (c, n) in &cases {
            self.line(2, &format!("{n} -> {c}"));
        }
        self.line(2, &format!("_ -> {}(n)", unlisted_case(e)));
        self.line(1, "}");
        self.line(0, "}");
    }

    /// The declared type of a field in its BinX type.
    fn field_type(&mut self, f: &Field) -> (String, String) {
        let file = self.file;
        let vt = self.value_type(&f.kind);
        match (&f.kind, f.label) {
            (Kind::Map(..), _) => (vt, "{}".into()),
            (_, Label::Repeated) => (format!("List[{vt}]"), "[]".into()),
            (Kind::Message(_), _) => (format!("{vt}?"), "none".into()),
            (_, Label::Optional | Label::Required) => (format!("{vt}?"), "none".into()),
            (_, Label::Plain) => {
                let _ = file;
                (vt, self.zero(&f.kind))
            }
        }
    }

    fn message_code(&mut self, m: &Message) -> Result<(), String> {
        if m.map_entry {
            return Ok(());
        }
        let name = local_name(self.file, &m.full);
        self.line(0, &format!("// message {}", m.full));

        // Each oneof: an enum of its fields.
        for (i, o) in m.oneofs.iter().enumerate() {
            let on = format!("{name}{}", camel(o));
            self.line(0, &format!("enum {on} {{"));
            for f in m.fields.iter().filter(|f| f.oneof == Some(i)) {
                let vt = self.value_type(&f.kind);
                self.line(1, &format!("{on}{}(value: {vt})", camel(&f.name)));
            }
            self.line(0, "}");
            self.line(0, "");
        }

        self.line(0, &format!("type {name} {{"));
        let mut oneofs_written = vec![false; m.oneofs.len()];
        for f in &m.fields {
            if let Some(i) = f.oneof {
                if !oneofs_written[i] {
                    oneofs_written[i] = true;
                    let o = &m.oneofs[i];
                    self.line(
                        1,
                        &format!("{}: {name}{}? = none", field_ident(o), camel(o)),
                    );
                }
                continue;
            }
            let (ty, zero) = self.field_type(f);
            self.line(1, &format!("{}: {ty} = {zero}", field_ident(&f.name)));
        }
        self.line(
            1,
            "// Fields this .proto file doesn't know, kept to be written back.",
        );
        self.line(1, "unknown_fields: Bytes = \"\".to_bytes()");
        self.line(0, "");

        // Defaults written in a proto2 file: `get_<field>()`.
        for f in &m.fields {
            let Some(d) = &f.default else { continue };
            let vt = self.value_type(&f.kind);
            let value = self.default_value(f, d)?;
            self.line(
                1,
                &format!("// {}, or its default when it isn't set.", f.name),
            );
            self.line(1, &format!("fn get_{}(self) -> {vt} {{", f.name));
            self.line(2, &format!("self.{} ?? {value}", field_ident(&f.name)));
            self.line(1, "}");
            self.line(0, "");
        }

        self.line(1, "fn encode(self) -> Bytes {");
        self.line(2, "var w = protobuf.writer()");
        let mut order: Vec<&Field> = m.fields.iter().collect();
        order.sort_by_key(|f| f.number);
        let mut oneof_done = vec![false; m.oneofs.len()];
        for (at, f) in order.iter().enumerate() {
            let Some(i) = f.oneof else {
                self.encode_field(f);
                continue;
            };
            if oneof_done[i] {
                continue;
            }
            // Those with another field between them are each written at their own place.
            let its = |o: &&Field| o.oneof == Some(i);
            let first = order.iter().position(its).unwrap_or(at);
            let last = order.iter().rposition(its).unwrap_or(at);
            if order[first..=last].iter().all(|o| o.oneof == Some(i)) {
                oneof_done[i] = true;
                self.encode_oneof(m, i, None, &name);
            } else {
                self.encode_oneof(m, i, Some(f.number), &name);
            }
        }
        self.line(2, "w.raw(self.unknown_fields)");
        self.line(2, "w.done()");
        self.line(1, "}");
        self.line(0, "}");
        self.line(0, "");

        // Decoding.
        let snake_name = snake(&name);
        self.line(
            0,
            &format!("fn decode_{snake_name}(data: Bytes) -> {name}! {{"),
        );
        self.line(1, &format!("var m = {name}()"));
        self.line(1, "var unknown: List[Byte] = []");
        // A message field may come in several parts, which are one message together. Read
        // once, at the end: reading again for each part would take a stranger's message of
        // many parts the square of their number.
        let in_parts: Vec<(String, String)> = m
            .fields
            .iter()
            .filter(|f| f.oneof.is_none() && f.label != Label::Repeated)
            .filter(|f| matches!(f.kind, Kind::Message(_)))
            .map(|f| (field_ident(&f.name), self.read_value(&f.kind, "f")))
            .collect();
        for (field, _) in &in_parts {
            self.line(1, &format!("var first_{field}: Bytes? = none"));
            self.line(1, &format!("var all_{field}: List[Byte] = []"));
        }
        self.line(1, "for f in protobuf.fields(data) {");
        self.line(2, "match f.number {");
        for f in &m.fields {
            self.line(3, &format!("{} -> {{", f.number));
            self.decode_field(m, f, &name);
            self.line(3, "}");
        }
        self.line(3, "_ -> {");
        self.line(4, "unknown.append(f.raw())");
        self.line(3, "}");
        self.line(2, "}");
        self.line(1, "}");
        self.line(1, "m.unknown_fields = unknown.to_bytes()");
        for (field, read) in &in_parts {
            let of = |bytes: &str| read.replace("f.bytes()", bytes);
            self.line(1, &format!("match first_{field} {{"));
            self.line(2, "some(first) -> {");
            self.line(3, &format!("if all_{field}.len() == 0 {{"));
            self.line(4, &format!("m.{field} = {}", of("first")));
            self.line(3, "} else {");
            self.line(
                4,
                &format!("m.{field} = {}", of(&format!("all_{field}.to_bytes()"))),
            );
            self.line(3, "}");
            self.line(2, "}");
            self.line(2, "none -> {}");
            self.line(1, "}");
        }
        for f in m.fields.iter().filter(|f| f.label == Label::Required) {
            self.line(1, &format!("match m.{} {{", field_ident(&f.name)));
            self.line(2, "some(_) -> {}");
            self.line(
                2,
                &format!(
                    "none -> return Invalid(\"protobuf: {} is missing its required field {}\")",
                    m.full, f.name
                ),
            );
            self.line(1, "}");
        }
        self.line(1, "m");
        self.line(0, "}");
        Ok(())
    }

    /// A proto2 `[default = ...]` as a BinX value.
    fn default_value(&mut self, f: &Field, d: &str) -> Result<String, String> {
        let bad = || {
            format!(
                "{}:{}: the default of {} isn't a valid value for its type",
                self.file.name, f.line, f.name
            )
        };
        Ok(match &f.kind {
            Kind::Scalar(Scalar::String) => {
                let raw = f.default_raw.as_ref().ok_or_else(bad)?;
                let text = std::str::from_utf8(raw).map_err(|_| bad())?;
                binx_text(text)
            }
            Kind::Scalar(Scalar::Bytes) => binx_bytes(f.default_raw.as_ref().ok_or_else(bad)?),
            Kind::Scalar(Scalar::Bool) if f.default_raw.is_none() => match d {
                "true" | "false" => d.to_string(),
                _ => return Err(bad()),
            },
            Kind::Scalar(s @ (Scalar::Double | Scalar::Float)) if f.default_raw.is_none() => {
                match d {
                    "inf" => {
                        self.uses_math = true;
                        // Infinity and NaN by their bits: BinX has no literal for them.
                        "math.float_from_bits(9218868437227405312)".into()
                    }
                    "-inf" => {
                        self.uses_math = true;
                        "math.float_from_bits(-4503599627370496)".into()
                    }
                    "-nan" => {
                        self.uses_math = true;
                        "math.float_from_bits(-2251799813685248)".into()
                    }
                    "nan" => {
                        self.uses_math = true;
                        "math.float_from_bits(9221120237041090560)".into()
                    }
                    _ => {
                        let v = parse_float(d).ok_or_else(bad)?;
                        // More than it can hold is infinity, as in C.
                        if v.is_infinite() || *s == Scalar::Float && (v as f32).is_infinite() {
                            return self.default_value(f, if v > 0.0 { "inf" } else { "-inf" });
                        }
                        let s = format!("{v:?}");
                        if s.contains('.') || s.contains('e') {
                            s
                        } else {
                            format!("{s}.0")
                        }
                    }
                }
            }
            Kind::Scalar(_) => {
                if f.default_raw.is_some() {
                    return Err(bad());
                }
                let v = parse_int(d).ok_or_else(bad)?;
                use Scalar::*;
                let fits = match &f.kind {
                    Kind::Scalar(Uint32 | Fixed32 | Uint64 | Fixed64) if d.starts_with('-') => {
                        false
                    }
                    Kind::Scalar(Int32 | Sint32 | Sfixed32) => i32::try_from(v).is_ok(),
                    Kind::Scalar(Uint32 | Fixed32) => u32::try_from(v).is_ok(),
                    Kind::Scalar(Uint64 | Fixed64) => u64::try_from(v).is_ok(),
                    _ => i64::try_from(v).is_ok(),
                };
                if !fits {
                    return Err(bad());
                }
                // uint64 above 2^63 - 1 is stored as a negative Int.
                (v as u64 as i64).to_string()
            }
            Kind::Enum(e) if f.default_raw.is_none() => {
                let en = self.enum_of(e);
                if !en.values.iter().any(|(v, _)| v == d) {
                    return Err(bad());
                }
                let c = case_name(en, d);
                self.qualify_case(e, &c)
            }
            _ => return Err(bad()),
        })
    }

    /// Writes one field in `encode`.
    fn encode_field(&mut self, f: &Field) {
        let n = f.number;
        let me = format!("self.{}", field_ident(&f.name));
        match (&f.kind, f.label) {
            (Kind::Map(k, v), _) => {
                self.line(2, &format!("for k in {me}.keys() {{"));
                self.line(3, "var e = protobuf.writer()");
                self.write_value(3, "e", 1, k, "k", false);
                let vt = self.zero(v);
                self.line(3, &format!("let v = {me}[k] ?? {vt}"));
                self.write_value(3, "e", 2, v, "v", false);
                self.line(3, &format!("w.message({n}, e.done())"));
                self.line(2, "}");
            }
            (kind, Label::Repeated) => {
                if packed(self.file, f) {
                    match kind {
                        Kind::Scalar(s) => {
                            self.line(2, &format!("w.{}({n}, {me})", packed_method(*s)));
                        }
                        _ => {
                            // Enums: their numbers, packed.
                            // The field's number keeps the names of a
                            // message's several enum lists apart.
                            self.line(2, &format!("var numbers{n}: List[Int] = []"));
                            self.line(2, &format!("for x in {me} {{"));
                            self.line(3, &format!("numbers{n}.push(x.number())"));
                            self.line(2, "}");
                            self.line(2, &format!("w.packed_int({n}, numbers{n})"));
                        }
                    }
                } else {
                    self.line(2, &format!("for x in {me} {{"));
                    self.write_value(3, "w", n, kind, "x", f.group);
                    self.line(2, "}");
                }
            }
            (kind, Label::Plain) if !matches!(kind, Kind::Message(_)) => {
                // proto3: a value equal to its zero isn't written.
                let cond = match kind {
                    Kind::Scalar(Scalar::String) => format!("{me} != \"\""),
                    Kind::Scalar(Scalar::Bytes) => format!("{me}.len() > 0"),
                    Kind::Scalar(Scalar::Bool) => me.clone(),
                    Kind::Scalar(Scalar::Double | Scalar::Float) => {
                        // -0.0 is written: only the bits of +0.0 are zero.
                        self.uses_math = true;
                        format!("math.float_bits({me}) != 0")
                    }
                    Kind::Enum(_) => format!("{me}.number() != 0"),
                    _ => format!("{me} != 0"),
                };
                self.line(2, &format!("if {cond} {{"));
                self.write_value(3, "w", n, kind, &me, f.group);
                self.line(2, "}");
            }
            (kind, _) => {
                self.line(2, &format!("match {me} {{"));
                self.line(3, "some(x) -> {");
                self.write_value(4, "w", n, kind, "x", f.group);
                self.line(3, "}");
                self.line(3, "none -> {}");
                self.line(2, "}");
            }
        }
    }

    /// `only`: the field with this number, if it's the one chosen.
    fn encode_oneof(&mut self, m: &Message, i: usize, only: Option<i64>, name: &str) {
        let o = &m.oneofs[i];
        let on = format!("{name}{}", camel(o));
        self.line(2, &format!("match self.{} {{", field_ident(o)));
        self.line(3, "some(chosen) -> {");
        self.line(4, "match chosen {");
        let fields: Vec<&Field> = m.fields.iter().filter(|f| f.oneof == Some(i)).collect();
        for f in fields {
            if only.is_some_and(|n| n != f.number) {
                continue;
            }
            self.line(5, &format!("{on}{}(x) -> {{", camel(&f.name)));
            self.write_value(6, "w", f.number, &f.kind, "x", f.group);
            self.line(5, "}");
        }
        if only.is_some() {
            self.line(5, "_ -> {}");
        }
        self.line(4, "}");
        self.line(3, "}");
        self.line(3, "none -> {}");
        self.line(2, "}");
    }

    /// `w.<method>(number, value)` for one value.
    fn write_value(&mut self, indent: usize, w: &str, n: i64, kind: &Kind, v: &str, group: bool) {
        let s = match kind {
            Kind::Scalar(s) => format!("{w}.{}({n}, {v})", write_method(*s)),
            Kind::Enum(_) => format!("{w}.int({n}, {v}.number())"),
            Kind::Message(_) if group => format!("{w}.group({n}, {v}.encode())"),
            Kind::Message(_) => format!("{w}.message({n}, {v}.encode())"),
            _ => unreachable!("maps hold single values"),
        };
        self.line(indent, &s);
    }

    /// The BinX expression reading one value of `kind` from field `f`.
    fn read_value(&mut self, kind: &Kind, f: &str) -> String {
        match kind {
            Kind::Scalar(s) => format!("{f}.{}", read_method(*s)),
            Kind::Enum(e) => {
                let n = self.name(e);
                let call = match n.split_once('.') {
                    Some((module, local)) => format!("{module}.{}_from_number", snake(local)),
                    None => format!("{}_from_number", snake(&n)),
                };
                format!("{call}({f}.int32())")
            }
            Kind::Message(m) => {
                let n = self.name(m);
                let call = match n.split_once('.') {
                    Some((module, local)) => format!("{module}.decode_{}", snake(local)),
                    None => format!("decode_{}", snake(&n)),
                };
                format!("{call}({f}.bytes())")
            }
            _ => unreachable!("maps hold single values"),
        }
    }

    /// `target = value`, in an arm of `decode_...`. A closed enum (proto2) that doesn't
    /// list the number read stays as it is, and the number is an unknown field.
    fn set_listed(
        &mut self,
        kind: &Kind,
        read: &str,
        target: &str,
        value: impl Fn(&str) -> String,
    ) {
        let unlisted = match kind {
            Kind::Enum(e) if self.enum_of(e).closed => unlisted_case(self.enum_of(e)),
            _ => {
                self.line(5, &format!("{target} = {}", value(read)));
                return;
            }
        };
        self.line(5, &format!("let x = {read}"));
        self.line(5, "match x {");
        self.line(6, &format!("{unlisted}(_) -> {{"));
        self.line(7, "unknown.append(f.raw())");
        self.line(6, "}");
        self.line(6, "_ -> {");
        self.line(7, &format!("{target} = {}", value("x")));
        self.line(6, "}");
        self.line(5, "}");
    }

    /// One arm of `decode_...`: reads field `f` into `m`.
    fn decode_field(&mut self, msg: &Message, f: &Field, name: &str) {
        let me = format!("m.{}", field_ident(&f.name));
        let wire = wire_of(&f.kind, f.group);
        let unknown = "unknown.append(f.raw())";
        match (&f.kind, f.label) {
            (Kind::Map(k, v), _) => {
                self.line(4, "if f.wire == protobuf.LENGTH {");
                let kz = self.zero(k);
                let vz = self.zero(v);
                self.line(5, &format!("var k = {kz}"));
                self.line(5, &format!("var v = {vz}"));
                self.line(5, "for e in protobuf.fields(f.bytes()) {");
                let kw = wire_of(k, false);
                let vw = wire_of(v, false);
                let kr = self.read_value(k, "e");
                let vr = self.read_value(v, "e");
                self.line(6, &format!("if e.number == 1 and e.wire == {kw} {{"));
                self.line(7, &format!("k = {kr}"));
                self.line(
                    6,
                    &format!("}} else if e.number == 2 and e.wire == {vw} {{"),
                );
                self.line(7, &format!("v = {vr}"));
                self.line(6, "}");
                self.line(5, "}");
                self.line(5, &format!("{me}[k] = v"));
                self.line(4, "} else {");
                self.line(5, unknown);
                self.line(4, "}");
            }
            (kind, Label::Repeated) => {
                let packable = matches!(kind, Kind::Scalar(s) if s.packable())
                    || matches!(kind, Kind::Enum(_));
                if packable {
                    // Packed or one by one: both are read, as protobuf requires.
                    self.line(
                        4,
                        &format!("if f.wire == {wire} or f.wire == protobuf.LENGTH {{"),
                    );
                    match kind {
                        Kind::Scalar(s) => {
                            self.line(5, &format!("for x in f.{} {{", read_list_method(*s)));
                            self.line(6, &format!("{me}.push(x)"));
                        }
                        Kind::Enum(e) => {
                            let call = self.read_value(&Kind::Enum(e.clone()), "f");
                            let call = call.split('(').next().unwrap_or("").to_string();
                            self.line(5, "for x in f.int32s() {");
                            self.line(6, &format!("{me}.push({call}(x))"));
                        }
                        _ => unreachable!(),
                    }
                    self.line(5, "}");
                } else {
                    self.line(4, &format!("if f.wire == {wire} {{"));
                    let r = self.read_value(kind, "f");
                    self.line(5, &format!("{me}.push({r})"));
                }
                self.line(4, "} else {");
                self.line(5, unknown);
                self.line(4, "}");
            }
            (kind, _) => {
                self.line(4, &format!("if f.wire == {wire} {{"));
                let r = self.read_value(kind, "f");
                if let Some(i) = f.oneof {
                    let o = &msg.oneofs[i];
                    let case = format!("{name}{}{}", camel(o), camel(&f.name));
                    let target = format!("m.{}", field_ident(o));
                    // The last field of a oneof read is the one set.
                    self.set_listed(kind, &r, &target, |x| format!("{case}({x})"));
                } else if let Kind::Message(_) = kind {
                    let field = field_ident(&f.name);
                    self.line(5, &format!("match first_{field} {{"));
                    self.line(6, "some(first) -> {");
                    self.line(7, &format!("if all_{field}.len() == 0 {{"));
                    self.line(8, &format!("all_{field}.append(first)"));
                    self.line(7, "}");
                    self.line(7, &format!("all_{field}.append(f.bytes())"));
                    self.line(6, "}");
                    self.line(6, "none -> {");
                    self.line(7, &format!("first_{field} = f.bytes()"));
                    self.line(6, "}");
                    self.line(5, "}");
                } else {
                    self.set_listed(kind, &r, &me, str::to_string);
                }
                self.line(4, "} else {");
                self.line(5, unknown);
                self.line(4, "}");
            }
        }
    }
}

// ---------------------------------------------------------------- the command

pub fn run(args: &[String]) {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut include: Vec<PathBuf> = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut full_names = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let value = |i: usize| -> PathBuf {
            match args.get(i + 1) {
                Some(v) => PathBuf::from(v),
                None => crate::fail(format!("`{a}` needs a folder after it")),
            }
        };
        if a == "-I" || a == "--include" {
            include.push(value(i));
            i += 2;
        } else if let Some(p) = a.strip_prefix("-I").filter(|p| !p.is_empty()) {
            include.push(PathBuf::from(p));
            i += 1;
        } else if a == "-o" || a == "--out" {
            out = Some(value(i));
            i += 2;
        } else if a == "--full-names" {
            full_names = true;
            i += 1;
        } else if a.starts_with('-') {
            crate::fail(format!(
                "`binx protoc` takes .proto files, `-I folder` (where imports are found), `-o folder` (where the code goes) and `--full-names` (modules named after the whole path), not `{a}`"
            ));
        } else {
            files.push(PathBuf::from(a));
            i += 1;
        }
    }
    if files.is_empty() {
        crate::fail("`binx protoc` needs a .proto file: `binx protoc order.proto -o src`");
    }
    // With no -I, imports are found from the current folder, as protoc does.
    if include.is_empty() {
        include.push(PathBuf::from("."));
    }
    let set = load(&files, &include, full_names).unwrap_or_else(|e| crate::fail(e));
    let out = out.unwrap_or_else(|| PathBuf::from("."));
    if let Err(e) = fs::create_dir_all(&out) {
        crate::fail(format!("cannot create {}: {e}", out.display()));
    }
    for f in &set.files {
        let module = &set.modules[&f.name];
        let code = generate(&set, f).unwrap_or_else(|e| crate::fail(e));
        let code = crate::fmt::format(&code).unwrap_or(code);
        let path = out.join(format!("{module}.bx"));
        if let Err(e) = fs::write(&path, code) {
            crate::fail(format!("cannot write {}: {e}", path.display()));
        }
        println!("wrote {} (from {})", path.display(), f.name);
    }
}

/// A whole number as protobuf writes them: decimal, hex (`0x1F`) or octal
/// (`017`), maybe with a minus.
fn parse_int(text: &str) -> Option<i128> {
    let (neg, t) = match text.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, text),
    };
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i128::from_str_radix(h, 16).ok()?
    } else if t.len() > 1 && t.starts_with('0') {
        i128::from_str_radix(&t[1..], 8).ok()?
    } else {
        t.parse::<i128>().ok()?
    };
    Some(if neg { -v } else { v })
}

/// A number with a point or not: `1.5`, `1e10`, and the whole ones also in hex and octal.
fn parse_float(text: &str) -> Option<f64> {
    let digits = text.trim_start_matches('-');
    let other_base = digits.len() > 1 && digits.starts_with('0');
    let whole = digits.starts_with("0x") || digits.starts_with("0X");
    if other_base && (whole || digits.bytes().all(|b| b.is_ascii_digit())) {
        return parse_int(text).map(|n| n as f64);
    }
    text.parse().ok()
}

/// Text as a BinX string literal. BinX strings know `\n \t \r \0 \\ \" \{ \}`:
/// text with another control character is written as its bytes.
fn binx_text(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r' | '\0'))
    {
        return format!("{}.to_string() ?? \"\"", binx_bytes(s.as_bytes()));
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Bytes as a BinX value.
fn binx_bytes(b: &[u8]) -> String {
    if b.is_empty() {
        return "\"\".to_bytes()".into();
    }
    let list: Vec<String> = b.iter().map(|x| x.to_string()).collect();
    format!(
        "(Bytes.from_list([{}]) ?? \"\".to_bytes())",
        list.join(", ")
    )
}

// ---------------------------------------------------------------- descriptors

/*
  The file's google.protobuf.FileDescriptorProto, as protoc writes it for
  `--descriptor_set_out`: what gRPC reflection serves, so grpcurl and
  Postman can describe and call a server's methods. Options, custom ones
  included, are in it as protoc writes them.
*/
pub fn descriptor(file: &File) -> Vec<u8> {
    let mut out = Vec::new();
    pb_str(&mut out, 1, &file.name);
    if !file.package.is_empty() {
        pb_str(&mut out, 2, &file.package);
    }
    for i in &file.imports {
        pb_str(&mut out, 3, i);
    }
    for m in top_level(
        file,
        file.messages
            .iter()
            .filter(|m| !m.map_entry)
            .map(|m| m.full.as_str()),
    ) {
        let msg = file.messages.iter().find(|x| x.full == m).expect("listed");
        pb_msg(&mut out, 4, &message_descriptor(file, msg));
    }
    for e in top_level(file, file.enums.iter().map(|e| e.full.as_str())) {
        let en = file.enums.iter().find(|x| x.full == e).expect("listed");
        pb_msg(&mut out, 5, &enum_descriptor(en));
    }
    for s in &file.services {
        pb_msg(&mut out, 6, &service_descriptor(file, s));
    }
    for x in file.extensions.iter().filter(|x| x.scope == file.package) {
        pb_msg(&mut out, 7, &extension_descriptor(file, x));
    }
    pb_options(&mut out, 8, &file.options);
    for i in &file.public_imports {
        pb_int(&mut out, 10, *i as i64);
    }
    for i in &file.weak_imports {
        pb_int(&mut out, 11, *i as i64);
    }
    if file.syntax == Syntax::Proto3 {
        pb_str(&mut out, 12, "proto3");
    }
    out
}

/// Of `names`, those declared at the file's top level (not in a message).
fn top_level<'a>(file: &File, names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    names
        .filter(|n| parent_message(file, n).is_none())
        .collect()
}

/// The message a type is declared in, if any.
fn parent_message<'a>(file: &'a File, full: &str) -> Option<&'a Message> {
    let (parent, _) = full.rsplit_once('.')?;
    file.messages.iter().find(|m| m.full == parent)
}

/// A map field's entry message: `stock_count` -> `StockCountEntry`, as protoc names it.
fn map_entry_name(field: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in field.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out + "Entry"
}

/// protoc's json_name: `line_item` -> `lineItem`.
fn json_name(field: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in field.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn message_descriptor(file: &File, m: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    let name = m.full.rsplit('.').next().unwrap_or(&m.full);
    pb_str(&mut out, 1, name);

    // proto3 `optional` fields each get a oneof of their own, after the real ones.
    let mut synthetic: Vec<String> = Vec::new();
    for f in &m.fields {
        let own_oneof =
            if file.syntax == Syntax::Proto3 && f.label == Label::Optional && f.oneof.is_none() {
                synthetic.push(format!("_{}", f.name));
                Some(m.oneofs.len() + synthetic.len() - 1)
            } else {
                None
            };
        pb_msg(&mut out, 2, &field_descriptor(file, m, f, None, own_oneof));
    }

    // Nested messages and the entries of map fields, in the order
    // they're written, as protoc lists them.
    let mut nested: Vec<(usize, Vec<u8>)> = Vec::new();
    for n in &file.messages {
        if n.map_entry
            || parent_message(file, &n.full).map(|p| p.full.as_str()) != Some(m.full.as_str())
        {
            continue;
        }
        nested.push((n.line, message_descriptor(file, n)));
    }
    for f in &m.fields {
        if let Kind::Map(k, v) = &f.kind {
            let mut entry = Vec::new();
            pb_str(&mut entry, 1, &map_entry_name(&f.name));
            for (num, name, kind) in [(1, "key", k), (2, "value", v)] {
                let kf = Field {
                    name: name.into(),
                    number: num,
                    label: Label::Optional,
                    kind: (**kind).clone(),
                    oneof: None,
                    packed: None,
                    default: None,
                    default_raw: None,
                    json_name: None,
                    group: false,
                    line: f.line,
                    options: Options::default(),
                };
                pb_msg(&mut entry, 2, &field_descriptor(file, m, &kf, None, None));
            }
            // MessageOptions.map_entry = true
            pb_msg(&mut entry, 7, &[7 << 3, 1]);
            nested.push((f.line, entry));
        }
    }
    nested.sort_by_key(|(line, _)| *line);
    for (_, n) in &nested {
        pb_msg(&mut out, 3, n);
    }
    for e in &file.enums {
        if parent_message(file, &e.full).map(|p| p.full.as_str()) == Some(m.full.as_str()) {
            pb_msg(&mut out, 4, &enum_descriptor(e));
        }
    }
    for (a, b, options) in &m.extension_ranges {
        let mut r = Vec::new();
        pb_int(&mut r, 1, *a);
        pb_int(&mut r, 2, *b);
        pb_options(&mut r, 3, options);
        pb_msg(&mut out, 5, &r);
    }
    for x in file.extensions.iter().filter(|x| x.scope == m.full) {
        pb_msg(&mut out, 6, &extension_descriptor(file, x));
    }
    pb_options(&mut out, 7, &m.options);
    for (i, o) in m.oneofs.iter().chain(synthetic.iter()).enumerate() {
        let mut od = Vec::new();
        pb_str(&mut od, 1, o);
        if let Some(options) = m.oneof_options.get(i) {
            pb_options(&mut od, 2, options);
        }
        pb_msg(&mut out, 8, &od);
    }
    for &(a, b) in &m.reserved_ranges {
        let mut r = Vec::new();
        pb_int(&mut r, 1, a);
        pb_int(&mut r, 2, b);
        pb_msg(&mut out, 9, &r);
    }
    for n in &m.reserved_names {
        pb_str(&mut out, 10, n);
    }
    out
}

/// A field's FieldDescriptorProto, its fields in number order as protoc
/// writes them: an extension's `extendee`, and the oneof a proto3
/// `optional` field gets, are passed in.
fn field_descriptor(
    file: &File,
    m: &Message,
    f: &Field,
    extendee: Option<&str>,
    own_oneof: Option<usize>,
) -> Vec<u8> {
    let mut out = Vec::new();
    pb_str(&mut out, 1, &f.name);
    if let Some(e) = extendee {
        pb_str(&mut out, 2, &format!(".{e}"));
    }
    pb_int(&mut out, 3, f.number);
    let label = match f.label {
        Label::Required => 2,
        Label::Repeated => 3,
        Label::Plain | Label::Optional => 1,
    };
    pb_int(&mut out, 4, label);
    let (ty, type_name) = match &f.kind {
        Kind::Scalar(s) => (
            match s {
                Scalar::Double => 1,
                Scalar::Float => 2,
                Scalar::Int64 => 3,
                Scalar::Uint64 => 4,
                Scalar::Int32 => 5,
                Scalar::Fixed64 => 6,
                Scalar::Fixed32 => 7,
                Scalar::Bool => 8,
                Scalar::String => 9,
                Scalar::Bytes => 12,
                Scalar::Uint32 => 13,
                Scalar::Sfixed32 => 15,
                Scalar::Sfixed64 => 16,
                Scalar::Sint32 => 17,
                Scalar::Sint64 => 18,
            },
            None,
        ),
        Kind::Message(t) => (if f.group { 10 } else { 11 }, Some(format!(".{t}"))),
        Kind::Enum(t) => (14, Some(format!(".{t}"))),
        Kind::Map(..) => (11, Some(format!(".{}.{}", m.full, map_entry_name(&f.name)))),
        Kind::Unresolved(t) => (11, Some(t.clone())),
    };
    pb_int(&mut out, 5, ty);
    if let Some(t) = type_name {
        pb_str(&mut out, 6, &t);
    }
    if let Some(d) = default_text(file, f) {
        pb_str(&mut out, 7, &d);
    }
    pb_options(&mut out, 8, &f.options);
    if let Some(i) = f.oneof.or(own_oneof) {
        pb_int(&mut out, 9, i as i64);
    }
    pb_str(
        &mut out,
        10,
        f.json_name.as_deref().unwrap_or(&json_name(&f.name)),
    );
    if own_oneof.is_some() {
        // proto3_optional
        pb_int(&mut out, 17, 1);
    }
    out
}

/// C's `%.{digits}g`, which protoc writes numbers with: `1e+22`, `0.0001`, `1e-05`.
fn shortest(v: f64, digits: usize) -> String {
    if v.is_infinite() {
        return if v > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    let text = format!("{v:.*e}", digits - 1);
    let (number, exponent) = text.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a number");
    let without_zeros = |t: &str| match t.contains('.') {
        true => t.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => t.to_string(),
    };
    if exponent < -4 || exponent >= digits as i32 {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!(
            "{}e{sign}{:02}",
            without_zeros(number),
            exponent.unsigned_abs()
        );
    }
    let places = (digits as i32 - 1 - exponent) as usize;
    without_zeros(&format!("{v:.places$}"))
}

/// A proto2 default as protoc stores it: numbers in decimal, floats
/// as `inf`, `-inf` and `nan` or their shortest form, strings as their
/// text, bytes C-escaped, enums by value name.
fn default_text(_file: &File, f: &Field) -> Option<String> {
    let d = f.default.as_ref()?;
    Some(match &f.kind {
        Kind::Scalar(Scalar::String) => {
            String::from_utf8_lossy(f.default_raw.as_deref().unwrap_or(d.as_bytes())).into_owned()
        }
        Kind::Scalar(Scalar::Bytes) => {
            let raw = f.default_raw.as_deref().unwrap_or(d.as_bytes());
            let mut out = String::new();
            for &b in raw {
                match b {
                    b'\n' => out.push_str("\\n"),
                    b'\r' => out.push_str("\\r"),
                    b'\t' => out.push_str("\\t"),
                    b'"' => out.push_str("\\\""),
                    b'\'' => out.push_str("\\'"),
                    b'\\' => out.push_str("\\\\"),
                    0x20..=0x7e => out.push(b as char),
                    _ => out.push_str(&format!("\\{b:03o}")),
                }
            }
            out
        }
        Kind::Scalar(Scalar::Double | Scalar::Float) => {
            let t = d.trim();
            let lower = t.to_ascii_lowercase();
            if lower == "inf" || lower == "+inf" {
                "inf".into()
            } else if lower == "-inf" {
                "-inf".into()
            } else if lower == "nan" || lower == "-nan" {
                "nan".into()
            } else {
                match parse_float(t).ok_or(()) {
                    Ok(v) if f.kind == Kind::Scalar(Scalar::Float) => {
                        let short = shortest(f64::from(v as f32), 6);
                        match short.parse::<f32>() {
                            // (C reads none of the tiniest without a complaint, so protoc writes those in full.)
                            Ok(same) if same == v as f32 && !(v as f32).is_subnormal() => short,
                            _ => shortest(f64::from(v as f32), 9),
                        }
                    }
                    Ok(v) => {
                        let short = shortest(v, 15);
                        match short.parse::<f64>() {
                            Ok(same) if same == v => short,
                            _ => shortest(v, 17),
                        }
                    }
                    Err(_) => t.to_string(),
                }
            }
        }
        Kind::Scalar(Scalar::Bool) | Kind::Enum(_) => d.clone(),
        Kind::Scalar(_) => match parse_int(d) {
            Some(v) => v.to_string(),
            None => d.clone(),
        },
        _ => d.clone(),
    })
}

fn extension_descriptor(file: &File, x: &Extension) -> Vec<u8> {
    // An extension's field names no message of its own as its container:
    // a stand-in for map entries' names, which extensions can't be.
    let holder = Message {
        full: x.scope.clone(),
        fields: Vec::new(),
        oneofs: Vec::new(),
        map_entry: false,
        line: 0,
        extension_ranges: Vec::new(),
        reserved_ranges: Vec::new(),
        reserved_names: Vec::new(),
        options: Options::default(),
        oneof_options: Vec::new(),
    };
    field_descriptor(file, &holder, &x.field, Some(&x.extendee), None)
}

fn enum_descriptor(e: &Enum) -> Vec<u8> {
    let mut out = Vec::new();
    pb_str(&mut out, 1, &e.name);
    for ((name, number), options) in e.values.iter().zip(&e.value_options) {
        let mut v = Vec::new();
        pb_str(&mut v, 1, name);
        pb_int(&mut v, 2, *number);
        pb_options(&mut v, 3, options);
        pb_msg(&mut out, 2, &v);
    }
    pb_options(&mut out, 3, &e.options);
    for &(a, b) in &e.reserved_ranges {
        let mut r = Vec::new();
        pb_int(&mut r, 1, a);
        pb_int(&mut r, 2, b);
        pb_msg(&mut out, 4, &r);
    }
    for n in &e.reserved_names {
        pb_str(&mut out, 5, n);
    }
    out
}

fn service_descriptor(file: &File, s: &Service) -> Vec<u8> {
    let _ = file;
    let mut out = Vec::new();
    pb_str(&mut out, 1, &s.name);
    for m in &s.methods {
        let mut md = Vec::new();
        pb_str(&mut md, 1, &m.name);
        pb_str(&mut md, 2, &format!(".{}", m.input));
        pb_str(&mut md, 3, &format!(".{}", m.output));
        pb_options(&mut md, 4, &m.options);
        if m.client_streams {
            pb_int(&mut md, 5, 1);
        }
        if m.server_streams {
            pb_int(&mut md, 6, 1);
        }
        pb_msg(&mut out, 2, &md);
    }
    pb_options(&mut out, 3, &s.options);
    out
}

/// An element's options, when it has any.
fn pb_options(out: &mut Vec<u8>, number: u32, options: &Options) {
    if options.braces || !options.written.is_empty() {
        pb_msg(out, number, &options.bytes);
    }
}

fn pb_varint(out: &mut Vec<u8>, v: u64) {
    let mut v = v;
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// A varint field; negative numbers take ten bytes, as int32 and int64 do.
fn pb_int(out: &mut Vec<u8>, number: u32, v: i64) {
    pb_varint(out, (number as u64) << 3);
    pb_varint(out, v as u64);
}

fn pb_msg(out: &mut Vec<u8>, number: u32, body: &[u8]) {
    pb_varint(out, ((number as u64) << 3) | 2);
    pb_varint(out, body.len() as u64);
    out.extend_from_slice(body);
}

fn pb_str(out: &mut Vec<u8>, number: u32, text: &str) {
    pb_msg(out, number, text.as_bytes());
}

// ---------------------------------------------------------------- services

impl Gen<'_> {
    /// `decode_order` for a message, or `common_pb.decode_money` from another file.
    fn decoder(&mut self, full: &str) -> String {
        let n = self.name(full);
        match n.split_once('.') {
            Some((module, local)) => format!("{module}.decode_{}", snake(local)),
            None => format!("decode_{}", snake(&n)),
        }
    }

    /// `file_descriptor()`: the file's descriptor, for gRPC reflection.
    fn descriptor_code(&mut self) {
        let b64 = base64(&descriptor(self.file));
        self.line(0, "/*");
        self.line(1, &format!("{}'s descriptor (a serialized", self.file.name));
        self.line(
            1,
            "google.protobuf.FileDescriptorProto), for gRPC reflection:",
        );
        self.line(1, "`grpc.server().reflection([file_descriptor()])`.");
        self.line(0, "*/");
        self.line(0, "fn file_descriptor() -> Bytes {");
        self.line(1, "base64.decode(");
        let chunks: Vec<&str> = b64
            .as_bytes()
            .chunks(76)
            .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
            .collect();
        for (i, c) in chunks.iter().enumerate() {
            let plus = if i + 1 < chunks.len() { " +" } else { "" };
            self.line(2, &format!("\"{c}\"{plus}"));
        }
        self.line(1, ") ?? \"\".to_bytes()");
        self.line(0, "}");
    }

    fn service_code(&mut self, sv: &Service) {
        let n = camel(&sv.name);
        let full = if self.file.package.is_empty() {
            sv.name.clone()
        } else {
            format!("{}.{}", self.file.package, sv.name)
        };
        let path = |m: &Method| format!("/{full}/{}", m.name);

        // The client.
        self.line(0, "/*");
        self.line(1, &format!("Calls {full} on a server:"));
        self.line(0, "");
        self.line(
            2,
            &format!(
                "let api = {}_client(grpc.connect(\"localhost:50051\")?)",
                snake(&n)
            ),
        );
        self.line(0, "");
        self.line(
            1,
            "`with_timeout`, `with_metadata` and `with_call` give a copy whose calls",
        );
        self.line(1, "use those settings.");
        self.line(0, "*/");
        self.line(0, &format!("type {n}Client {{"));
        self.line(1, "call: grpc.Call");
        self.line(0, "");
        self.line(
            1,
            &format!("fn with_timeout(self, ms: Int) -> {n}Client {{"),
        );
        self.line(2, &format!("{n}Client(self.call.timeout(ms))"));
        self.line(1, "}");
        self.line(0, "");
        self.line(
            1,
            &format!("fn with_metadata(self, name: String, value: String) -> {n}Client {{"),
        );
        self.line(2, &format!("{n}Client(self.call.metadata(name, value))"));
        self.line(1, "}");
        self.line(0, "");
        self.line(1, "// Any of grpc.Call's settings: `api.with_call(client.compress().retry(3, [grpc.UNAVAILABLE]))`.");
        self.line(
            1,
            &format!("fn with_call(self, call: grpc.Call) -> {n}Client {{"),
        );
        self.line(2, &format!("{n}Client(call)"));
        self.line(1, "}");
        for m in &sv.methods {
            let mn = declared_ident(&snake(&camel(&m.name)));
            let input = self.name(&m.input);
            let output = self.name(&m.output);
            let decode = self.decoder(&m.output);
            let st = format!("{n}{}Stream", camel(&m.name));
            self.line(0, "");
            match (m.client_streams, m.server_streams) {
                (false, false) => {
                    self.line(
                        1,
                        &format!("fn {mn}(self, request: {input}) -> {output}! {{"),
                    );
                    self.line(
                        2,
                        &format!(
                            "{decode}(self.call.call(\"{}\", request.encode())?)",
                            path(m)
                        ),
                    );
                    self.line(1, "}");
                }
                (false, true) => {
                    self.line(
                        1,
                        &format!(
                            "// Sends the request; read the answers with `receive` until none."
                        ),
                    );
                    self.line(1, &format!("fn {mn}(self, request: {input}) -> {st}! {{"));
                    self.line(2, &format!("let s = self.call.stream(\"{}\")?", path(m)));
                    self.line(2, "s.send(request.encode())?");
                    self.line(2, "s.close_send()?");
                    self.line(2, &format!("{st}(s)"));
                    self.line(1, "}");
                }
                _ => {
                    self.line(1, &format!("fn {mn}(self) -> {st}! {{"));
                    self.line(2, &format!("{st}(self.call.stream(\"{}\")?)", path(m)));
                    self.line(1, "}");
                }
            }
        }
        self.line(0, "}");
        self.line(0, "");
        self.line(
            0,
            &format!("fn {}_client(c: grpc.Client) -> {n}Client {{", snake(&n)),
        );
        self.line(1, &format!("{n}Client(c.options())"));
        self.line(0, "}");
        self.line(0, "");

        // Each streaming method's stream, on the client.
        for m in sv
            .methods
            .iter()
            .filter(|m| m.client_streams || m.server_streams)
        {
            let input = self.name(&m.input);
            let output = self.name(&m.output);
            let decode = self.decoder(&m.output);
            let st = format!("{n}{}Stream", camel(&m.name));
            self.line(0, &format!("// {full}.{}, as the client sees it.", m.name));
            self.line(0, &format!("type {st} {{"));
            self.line(1, "stream: grpc.Stream");
            if m.client_streams {
                self.line(0, "");
                self.line(1, &format!("fn send(self, message: {input}) -> ! {{"));
                self.line(2, "self.stream.send(message.encode())?");
                self.line(1, "}");
            }
            if m.client_streams && !m.server_streams {
                self.line(0, "");
                self.line(1, "// No more messages: the server's one answer.");
                self.line(1, &format!("fn close_and_receive(self) -> {output}! {{"));
                self.line(2, "self.stream.close_send()?");
                self.line(2, "match self.stream.receive()? {");
                self.line(3, &format!("some(b) -> {decode}(b)"));
                self.line(3, "none -> Failed(\"the server ended the call without its answer\", grpc.code(grpc.INTERNAL))");
                self.line(2, "}");
                self.line(1, "}");
            } else {
                if m.client_streams {
                    self.line(0, "");
                    self.line(1, "// No more messages from this side.");
                    self.line(1, "fn close_send(self) -> ! {");
                    self.line(2, "self.stream.close_send()?");
                    self.line(1, "}");
                }
                self.line(0, "");
                self.line(1, "// The next answer; none once the call ended well.");
                self.line(1, &format!("fn receive(self) -> {output}?! {{"));
                self.line(2, "match self.stream.receive()? {");
                self.line(3, "some(b) -> {");
                self.line(4, &format!("let m = {decode}(b)?"));
                self.line(4, "return m");
                self.line(3, "}");
                self.line(3, "none -> return none");
                self.line(2, "}");
                self.line(1, "}");
            }
            for (f, t) in [("headers", "grpc.Metadata"), ("trailers", "grpc.Metadata")] {
                self.line(0, "");
                self.line(1, &format!("fn {f}(self) -> {t} {{"));
                self.line(2, &format!("self.stream.{f}()"));
                self.line(1, "}");
            }
            self.line(0, "");
            self.line(1, "fn cancel(self) {");
            self.line(2, "self.stream.cancel()");
            self.line(1, "}");
            self.line(0, "}");
            self.line(0, "");
        }

        // The server: one function per method.
        self.line(0, "/*");
        self.line(
            1,
            &format!("{full}'s methods, each a function, for a server:"),
        );
        self.line(0, "");
        self.line(
            2,
            &format!(
                "{}(grpc.server(), {n}Server(...)).serve(50051)?",
                format!("add_{}", snake(&n))
            ),
        );
        self.line(0, "*/");
        self.line(0, &format!("type {n}Server {{"));
        for m in &sv.methods {
            let mn = declared_ident(&snake(&camel(&m.name)));
            let input = self.name(&m.input);
            let output = self.name(&m.output);
            let sst = format!("{n}{}ServerStream", camel(&m.name));
            let ty = match (m.client_streams, m.server_streams) {
                (false, false) => format!("fn(grpc.Context, {input}) -> {output}!"),
                (false, true) => format!("fn(grpc.Context, {input}, {sst}) -> !"),
                (true, false) => format!("fn({sst}) -> {output}!"),
                (true, true) => format!("fn({sst}) -> !"),
            };
            self.line(1, &format!("{mn}: {ty}"));
        }
        self.line(0, "}");
        self.line(0, "");
        self.line(
            0,
            &format!(
                "fn add_{}(s: grpc.Server, h: {n}Server) -> grpc.Server {{",
                snake(&n)
            ),
        );
        for m in &sv.methods {
            let mn = declared_ident(&snake(&camel(&m.name)));
            // (A name of its own: `print` and `c` mean something else in what follows.)
            self.line(1, &format!("let on_{mn} = h.{mn}"));
        }
        self.line(1, "s");
        for m in &sv.methods {
            let mn = declared_ident(&snake(&camel(&m.name)));
            let decode_in = self.decoder(&m.input);
            let sst = format!("{n}{}ServerStream", camel(&m.name));
            match (m.client_streams, m.server_streams) {
                (false, false) => {
                    self.line(
                        2,
                        &format!(
                            ".unary(\"{}\", fn(c: grpc.Context, b: Bytes) -> Bytes! {{",
                            path(m)
                        ),
                    );
                    self.line(3, &format!("let out = on_{mn}(c, {decode_in}(b)?)?"));
                    self.line(3, "out.encode()");
                    self.line(2, "})");
                }
                (false, true) => {
                    self.line(
                        2,
                        &format!(".stream(\"{}\", fn(st: grpc.ServerStream) -> ! {{", path(m)),
                    );
                    self.line(3, "match st.receive()? {");
                    self.line(
                        4,
                        &format!("some(b) -> on_{mn}(st.context, {decode_in}(b)?, {sst}(st))"),
                    );
                    self.line(4, "none -> Invalid(\"the call has no request\")");
                    self.line(3, "}");
                    self.line(2, "})");
                }
                (true, false) => {
                    self.line(
                        2,
                        &format!(".stream(\"{}\", fn(st: grpc.ServerStream) -> ! {{", path(m)),
                    );
                    self.line(3, &format!("let out = on_{mn}({sst}(st))?"));
                    self.line(3, "st.send(out.encode())?");
                    self.line(2, "})");
                }
                (true, true) => {
                    self.line(
                        2,
                        &format!(".stream(\"{}\", fn(st: grpc.ServerStream) -> ! {{", path(m)),
                    );
                    self.line(3, &format!("on_{mn}({sst}(st))?"));
                    self.line(2, "})");
                }
            }
        }
        self.line(0, "}");
        self.line(0, "");

        // Each streaming method's stream, on the server.
        for m in sv
            .methods
            .iter()
            .filter(|m| m.client_streams || m.server_streams)
        {
            let input = self.name(&m.input);
            let output = self.name(&m.output);
            let decode_in = self.decoder(&m.input);
            let sst = format!("{n}{}ServerStream", camel(&m.name));
            self.line(0, &format!("// {full}.{}, as the server sees it.", m.name));
            self.line(0, &format!("type {sst} {{"));
            self.line(1, "stream: grpc.ServerStream");
            self.line(0, "");
            self.line(1, "fn context(self) -> grpc.Context {");
            self.line(2, "self.stream.context");
            self.line(1, "}");
            if m.client_streams {
                self.line(0, "");
                self.line(
                    1,
                    "// The client's next message; none once it sent them all.",
                );
                self.line(1, &format!("fn receive(self) -> {input}?! {{"));
                self.line(2, "match self.stream.receive()? {");
                self.line(3, "some(b) -> {");
                self.line(4, &format!("let m = {decode_in}(b)?"));
                self.line(4, "return m");
                self.line(3, "}");
                self.line(3, "none -> return none");
                self.line(2, "}");
                self.line(1, "}");
            }
            if m.server_streams {
                self.line(0, "");
                self.line(1, &format!("fn send(self, message: {output}) -> ! {{"));
                self.line(2, "self.stream.send(message.encode())?");
                self.line(1, "}");
                self.line(0, "");
                self.line(1, "fn send_headers(self) -> ! {");
                self.line(2, "self.stream.send_headers()?");
                self.line(1, "}");
            }
            self.line(0, "");
            self.line(1, "fn set_header(self, name: String, value: String) -> ! {");
            self.line(2, "self.stream.set_header(name, value)?");
            self.line(1, "}");
            self.line(0, "");
            self.line(
                1,
                "fn set_trailer(self, name: String, value: String) -> ! {",
            );
            self.line(2, "self.stream.set_trailer(name, value)?");
            self.line(1, "}");
            self.line(0, "}");
            self.line(0, "");
        }
    }
}

/// Standard base64, with padding, as BinX's base64.decode reads it.
fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

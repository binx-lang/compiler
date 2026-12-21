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
use std::path::{Path, PathBuf};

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
    /// Every message and enum of the file, nested ones included, in the
    /// order they're written: parents before what they contain.
    pub messages: Vec<Message>,
    pub enums: Vec<Enum>,
    pub services: Vec<Service>,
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
}

#[derive(Debug, Clone)]
pub struct Enum {
    pub name: String,
    pub full: String,
    /// The file's package: what `full` starts with.
    pub package: String,
    pub values: Vec<(String, i64)>,
    /// proto3 enums are open: a number the file doesn't list is kept.
    /// proto2 enums are closed: one is treated as an unknown field.
    pub closed: bool,
}

#[derive(Debug, Clone)]
pub struct Service {
    pub name: String,
    pub methods: Vec<Method>,
}

#[derive(Debug, Clone)]
pub struct Method {
    pub name: String,
    pub input: String,
    pub output: String,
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

struct Parser<'a> {
    lex: Lexer<'a>,
    tok: Tok,
    line: usize,
    col: usize,
    syntax: Syntax,
    package: String,
    messages: Vec<Message>,
    enums: Vec<Enum>,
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
        messages: Vec::new(),
        enums: Vec::new(),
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
        let mut services = Vec::new();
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
                    if self.is_word("public") || self.is_word("weak") {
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
                "option" => self.option_statement()?,
                "message" => {
                    let scope = self.package.clone();
                    self.message(&scope)?;
                }
                "enum" => {
                    let scope = self.package.clone();
                    self.enum_(&scope, line)?;
                }
                "service" => services.push(self.service()?),
                "extend" => self.extend()?,
                "syntax" => return Err(format!("{line}:{col}: `syntax` must be the first line")),
                _ => return Err(format!("{line}:{col}: unexpected `{word}` (expected message, enum, service, import, package or option)")),
            }
        }
        Ok(File {
            name: name.to_string(),
            syntax: self.syntax,
            package: self.package.clone(),
            imports,
            messages: std::mem::take(&mut self.messages),
            enums: std::mem::take(&mut self.enums),
            services,
        })
    }

    /// `option name = value;`: read and set aside (none of them change the
    /// wire format at this level).
    fn option_statement(&mut self) -> Result<(), String> {
        self.option_name()?;
        self.expect_sym('=')?;
        self.constant()?;
        self.end_statement()
    }

    /// `java_package`, `(my.ext).field`.
    fn option_name(&mut self) -> Result<String, String> {
        let mut s = String::new();
        loop {
            if self.eat_sym('(')? {
                s.push('(');
                s.push_str(&self.full_ident()?);
                self.expect_sym(')')?;
                s.push(')');
            } else {
                s.push_str(&self.ident()?);
            }
            if !self.eat_sym('.')? {
                break;
            }
            s.push('.');
        }
        Ok(s)
    }

    /// An option's value: a word, a number, a string, or a message in
    /// braces (text format), which is skipped whole. Returned as text.
    fn constant(&mut self) -> Result<String, String> {
        if self.is_sym('{') {
            let mut depth = 0;
            loop {
                match self.advance()? {
                    Tok::Sym('{') => depth += 1,
                    Tok::Sym('}') => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(String::new());
                        }
                    }
                    Tok::End => return Err(self.error("an option's `{` never ends")),
                    _ => {}
                }
            }
        }
        let neg = self.eat_sym('-')?;
        let sign = if neg {
            "-"
        } else {
            self.eat_sym('+')?;
            ""
        };
        let v = match self.advance()? {
            Tok::Ident(s) => s,
            Tok::Int(s) | Tok::Float(s) => s,
            Tok::Str(s) => return Ok(String::from_utf8_lossy(&s).into_owned()),
            other => {
                return Err(self.error(format!(
                    "expected a value, found {}",
                    match other {
                        Tok::Sym(c) => format!("`{c}`"),
                        _ => "the end of the file".into(),
                    }
                )))
            }
        };
        Ok(format!("{sign}{v}"))
    }

    /// `[packed = true, default = 3, json_name = "x"]`, after a field.
    fn field_options(&mut self, f: &mut Field) -> Result<(), String> {
        if !self.eat_sym('[')? {
            return Ok(());
        }
        loop {
            let (line, col) = (self.line, self.col);
            let name = self.option_name()?;
            self.expect_sym('=')?;
            let raw = match &self.tok {
                Tok::Str(b) => Some(b.clone()),
                _ => None,
            };
            let value = self.constant()?;
            match name.as_str() {
                "packed" => {
                    f.packed = Some(match value.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => return Err(format!("{line}:{col}: `packed` is true or false")),
                    })
                }
                "default" => {
                    if self.syntax == Syntax::Proto3 {
                        return Err(format!("{line}:{col}: proto3 has no `default` values (every field's default is 0, \"\" or false)"));
                    }
                    f.default = Some(value);
                    f.default_raw = raw;
                }
                "json_name" => f.json_name = Some(value),
                _ => {}
            }
            if self.eat_sym(']')? {
                return Ok(());
            }
            self.expect_sym(',')?;
        }
    }

    fn message(&mut self, scope: &str) -> Result<(), String> {
        let name = self.ident()?;
        let full = self.full_name(scope, &name);
        let at = self.messages.len();
        self.messages.push(Message {
            full: full.clone(),
            fields: Vec::new(),
            oneofs: Vec::new(),
            map_entry: false,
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
                    self.option_statement()?;
                }
                "reserved" if oneof.is_none() => {
                    self.advance()?;
                    self.skip_statement()?;
                }
                "extensions" if oneof.is_none() => {
                    self.advance()?;
                    self.skip_statement()?;
                }
                "extend" if oneof.is_none() => {
                    self.advance()?;
                    self.extend()?;
                }
                "oneof" if oneof.is_none() => {
                    self.advance()?;
                    let name = self.ident()?;
                    let index = self.messages[at].oneofs.len();
                    self.messages[at].oneofs.push(name);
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

    fn skip_statement(&mut self) -> Result<(), String> {
        while !self.is_sym(';') {
            if self.tok == Tok::End {
                return Err(self.error("expected `;`"));
            }
            self.advance()?;
        }
        self.advance()?;
        Ok(())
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
        let name = self.ident()?;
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
        let name = self.ident()?;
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
        };
        self.field_options(&mut f)?;
        self.end_statement()?;
        self.messages[at].fields.push(f);
        Ok(())
    }

    fn enum_(&mut self, scope: &str, line: usize) -> Result<(), String> {
        let name = self.ident()?;
        let full = self.full_name(scope, &name);
        self.expect_sym('{')?;
        let mut values: Vec<(String, i64)> = Vec::new();
        let mut alias = false;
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
                let opt = self.option_name()?;
                self.expect_sym('=')?;
                let v = self.constant()?;
                if opt == "allow_alias" && v == "true" {
                    alias = true;
                }
                self.end_statement()?;
                continue;
            }
            if self.is_word("reserved") {
                self.advance()?;
                self.skip_statement()?;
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
            if self.eat_sym('[')? {
                loop {
                    self.option_name()?;
                    self.expect_sym('=')?;
                    self.constant()?;
                    if self.eat_sym(']')? {
                        break;
                    }
                    self.expect_sym(',')?;
                }
            }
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
            values.push((vname, n));
        }
        if values.is_empty() {
            return Err(format!("{line}:1: enum {full} has no values"));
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
            closed: self.syntax == Syntax::Proto2,
        });
        Ok(())
    }

    fn service(&mut self) -> Result<Service, String> {
        let name = self.ident()?;
        self.expect_sym('{')?;
        let mut methods = Vec::new();
        loop {
            if self.eat_sym('}')? {
                break;
            }
            if self.eat_sym(';')? {
                continue;
            }
            if self.is_word("option") {
                self.advance()?;
                self.option_statement()?;
                continue;
            }
            let (line, col) = (self.line, self.col);
            let word = self.ident()?;
            if word != "rpc" {
                return Err(format!("{line}:{col}: expected `rpc`, found `{word}`"));
            }
            let mname = self.ident()?;
            self.expect_sym('(')?;
            self.stream_word()?;
            let input = self.full_ident()?;
            self.expect_sym(')')?;
            if self.ident()? != "returns" {
                return Err(self.error("expected `returns`"));
            }
            self.expect_sym('(')?;
            self.stream_word()?;
            let output = self.full_ident()?;
            self.expect_sym(')')?;
            if self.eat_sym('{')? {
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
                    self.option_statement()?;
                }
            } else {
                self.end_statement()?;
            }
            methods.push(Method {
                name: mname,
                input,
                output,
            });
        }
        Ok(Service { name, methods })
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

    /// `extend Foo { ... }`: proto2 extensions. Their fields stay unknown
    /// fields of the message they extend (kept byte for byte), as in a
    /// program that doesn't import them.
    fn extend(&mut self) -> Result<(), String> {
        self.full_ident()?;
        self.expect_sym('{')?;
        let mut depth = 1;
        while depth > 0 {
            match self.advance()? {
                Tok::Sym('{') => depth += 1,
                Tok::Sym('}') => depth -= 1,
                Tok::End => return Err(self.error("an `extend` block never ends")),
                _ => {}
            }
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
}

/// Reads `paths` and everything they import, looking for imports in
/// `include` folders (`-I`), then among the files protobuf itself ships
/// (google/protobuf/*.proto).
pub fn load(paths: &[PathBuf], include: &[PathBuf]) -> Result<Set, String> {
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
        let f = parse(&name, &text)?;
        for i in &f.imports {
            todo.push((i.clone(), None));
        }
        by_name.insert(name, files.len());
        files.push(f);
    }
    resolve(&mut files)?;
    Ok(Set { files })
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
        "google/protobuf/struct.proto",
        include_str!("protoc/struct.proto"),
    ),
    (
        "google/protobuf/timestamp.proto",
        include_str!("protoc/timestamp.proto"),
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
            for fd in &m.fields {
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

/// The module a file's code goes in: `shop/order.proto` -> `order_pb`.
pub fn module_name(proto_name: &str) -> String {
    let stem = Path::new(proto_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut m: String = stem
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
            let m = module_name(&file.name);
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

/// `shop.v1.Order.Line` in a file of package `shop.v1` -> `OrderLine`.
fn local_name(file: &File, full: &str) -> String {
    let rest = if file.package.is_empty() {
        full
    } else {
        full.strip_prefix(&format!("{}.", file.package))
            .unwrap_or(full)
    };
    rest.split('.').collect::<String>()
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
    body.push_str(&g.out);

    let mut out = String::new();
    out.push_str(&format!(
        "/*\n  Written by `binx protoc` from {}. Don't change it here: change the\n  .proto file, then run `binx protoc` again.\n*/\n\n",
        file.name
    ));
    out.push_str("import protobuf\n");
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
        for f in order {
            if let Some(i) = f.oneof {
                if !oneof_done[i] {
                    oneof_done[i] = true;
                    self.encode_oneof(m, i, &name);
                }
                continue;
            }
            self.encode_field(f);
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
        self.line(1, "for f in protobuf.fields(data) {");
        self.line(2, "match f.number {");
        for f in &m.fields {
            self.line(3, &format!("{} -> {{", f.number));
            self.decode_field(m, f, &name);
            self.line(3, "}");
        }
        self.line(3, "_ -> {");
        self.line(4, "m.unknown_fields = m.unknown_fields + f.raw()");
        self.line(3, "}");
        self.line(2, "}");
        self.line(1, "}");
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
            Kind::Scalar(Scalar::Double | Scalar::Float) if f.default_raw.is_none() => match d {
                "inf" => {
                    self.uses_math = true;
                    // Infinity and NaN by their bits: BinX has no literal for them.
                    "math.float_from_bits(9218868437227405312)".into()
                }
                "-inf" => {
                    self.uses_math = true;
                    "math.float_from_bits(-4503599627370496)".into()
                }
                "nan" => {
                    self.uses_math = true;
                    "math.float_from_bits(9221120237041090560)".into()
                }
                _ => {
                    let v: f64 = d.parse().map_err(|_| bad())?;
                    let s = format!("{v:?}");
                    if s.contains('.') || s.contains('e') {
                        s
                    } else {
                        format!("{s}.0")
                    }
                }
            },
            Kind::Scalar(_) => {
                if f.default_raw.is_some() {
                    return Err(bad());
                }
                let v = parse_int(d).ok_or_else(bad)?;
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
                            self.line(2, "var numbers: List[Int] = []");
                            self.line(2, &format!("for x in {me} {{"));
                            self.line(3, "numbers.push(x.number())");
                            self.line(2, "}");
                            self.line(2, &format!("w.packed_int({n}, numbers)"));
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

    fn encode_oneof(&mut self, m: &Message, i: usize, name: &str) {
        let o = &m.oneofs[i];
        let on = format!("{name}{}", camel(o));
        self.line(2, &format!("match self.{} {{", field_ident(o)));
        self.line(3, "some(chosen) -> {");
        self.line(4, "match chosen {");
        let fields: Vec<&Field> = m.fields.iter().filter(|f| f.oneof == Some(i)).collect();
        for f in fields {
            self.line(5, &format!("{on}{}(x) -> {{", camel(&f.name)));
            self.write_value(6, "w", f.number, &f.kind, "x", f.group);
            self.line(5, "}");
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

    /// One arm of `decode_...`: reads field `f` into `m`.
    fn decode_field(&mut self, msg: &Message, f: &Field, name: &str) {
        let me = format!("m.{}", field_ident(&f.name));
        let wire = wire_of(&f.kind, f.group);
        let unknown = "m.unknown_fields = m.unknown_fields + f.raw()";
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
                    self.line(5, &format!("{target} = {case}({r})"));
                } else if let Kind::Message(_) = kind {
                    self.line(5, &format!("match {me} {{"));
                    let again = r.replace("f.bytes()", "prev.encode() + f.bytes()");
                    self.line(6, "some(prev) -> {");
                    self.line(7, &format!("{me} = {again}"));
                    self.line(6, "}");
                    self.line(6, "none -> {");
                    self.line(7, &format!("{me} = {r}"));
                    self.line(6, "}");
                    self.line(5, "}");
                } else if matches!(kind, Kind::Enum(e) if self.enum_of(e).closed) {
                    // A closed enum (proto2): a number it doesn't list is an unknown field.
                    let Kind::Enum(e) = kind else { unreachable!() };
                    let unlisted = unlisted_case(self.enum_of(e));
                    self.line(5, &format!("let x = {r}"));
                    self.line(5, "match x {");
                    self.line(6, &format!("{unlisted}(_) -> {{"));
                    self.line(7, unknown);
                    self.line(6, "}");
                    self.line(6, "_ -> {");
                    self.line(7, &format!("{me} = x"));
                    self.line(6, "}");
                    self.line(5, "}");
                } else {
                    self.line(5, &format!("{me} = {r}"));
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
        } else if a.starts_with('-') {
            crate::fail(format!(
                "`binx protoc` takes .proto files, `-I folder` (where imports are found) and `-o folder` (where the code goes), not `{a}`"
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
    let set = load(&files, &include).unwrap_or_else(|e| crate::fail(e));
    let out = out.unwrap_or_else(|| PathBuf::from("."));
    if let Err(e) = fs::create_dir_all(&out) {
        crate::fail(format!("cannot create {}: {e}", out.display()));
    }
    let mut written: HashMap<String, String> = HashMap::new();
    for f in &set.files {
        let module = module_name(&f.name);
        if let Some(other) = written.insert(module.clone(), f.name.clone()) {
            crate::fail(format!(
                "{} and {other} would both be written to {module}.bx: rename one of them",
                f.name
            ));
        }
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

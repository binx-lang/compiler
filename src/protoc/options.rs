//! Options (`option deprecated = true;`, `[(my.policy).max = 3]`): what the
//! .proto files say in them, as the bytes protoc keeps in a file's
//! descriptor.
//!
//! An option is a field of a message in google/protobuf/descriptor.proto
//! (`MethodOptions.idempotency_level`), or of an `extend` of one (a custom
//! option). They're looked up there and written with those types, exactly
//! as protoc does: a file's descriptor has the same bytes.

use super::{
    e_local, packed, parse, parse_int, pb_msg, pb_varint, resolve, well_known, Enum, Field, File,
    Kind, Label, Message, Scalar, Syntax,
};
use std::collections::BTreeMap;

/// The options of one element.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub written: Vec<Opt>,
    /// A method with braces, maybe empty: protoc gives it options either way.
    pub braces: bool,
    /// `written` as its options message, once names are resolved.
    pub bytes: Vec<u8>,
}

/// `(my.policy).max = 3`.
#[derive(Debug, Clone)]
pub struct Opt {
    pub path: Vec<Part>,
    pub value: Value,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Part {
    pub name: String,
    /// In parentheses (or brackets, inside a value): an extension's name.
    pub extension: bool,
}

/// A value as written. Numbers and words keep their minus.
#[derive(Debug, Clone)]
pub enum Value {
    Word(String),
    Int(String),
    Float(String),
    Str(Vec<u8>),
    Message(Vec<Text>),
    List(Vec<Value>),
}

impl Value {
    pub fn text(&self) -> String {
        match self {
            Value::Word(s) | Value::Int(s) | Value::Float(s) => s.clone(),
            Value::Str(b) => String::from_utf8_lossy(b).into_owned(),
            Value::Message(_) | Value::List(_) => String::new(),
        }
    }
}

/// One field of a message in text format.
#[derive(Debug, Clone)]
pub struct Text {
    pub name: Part,
    pub value: Value,
}

/// Writes the bytes of every option in `files`, whose names are resolved.
pub fn encode(files: &mut [File]) -> Result<(), String> {
    // The options' own definitions: the program's descriptor.proto if it
    // imports one, or the one binx has.
    let mut known = files.to_vec();
    let name = "google/protobuf/descriptor.proto";
    if !known.iter().any(|f| f.name == name) {
        let text = well_known(name).expect("binx has it");
        let mut standard = vec![parse(name, text)?];
        resolve(&mut standard)?;
        known.append(&mut standard);
    }
    let names = Names { files: &known };

    for f in files.iter_mut() {
        let fname = f.name.clone();
        let package = f.package.clone();
        let set = |o: &mut Options, kind: &str, scope: &str| -> Result<(), String> {
            o.bytes = names
                .options(&format!("google.protobuf.{kind}"), scope, &o.written)
                .map_err(|e| format!("{fname}:{e}"))?;
            Ok(())
        };
        set(&mut f.options, "FileOptions", &package)?;
        for m in &mut f.messages {
            set(&mut m.options, "MessageOptions", &m.full)?;
            for x in &mut m.fields {
                set(&mut x.options, "FieldOptions", &m.full)?;
            }
            for o in &mut m.oneof_options {
                set(o, "OneofOptions", &m.full)?;
            }
            for (_, _, o) in &mut m.extension_ranges {
                set(o, "ExtensionRangeOptions", &m.full)?;
            }
        }
        for e in &mut f.enums {
            set(&mut e.options, "EnumOptions", &e.full)?;
            for o in &mut e.value_options {
                set(o, "EnumValueOptions", &e.full)?;
            }
        }
        for s in &mut f.services {
            let scope = format!("{package}.{}", s.name);
            set(&mut s.options, "ServiceOptions", &scope)?;
            for m in &mut s.methods {
                set(&mut m.options, "MethodOptions", &scope)?;
            }
        }
        for x in &mut f.extensions {
            set(&mut x.field.options, "FieldOptions", &x.scope)?;
        }
    }
    Ok(())
}

/// Where option names are looked up.
struct Names<'a> {
    files: &'a [File],
}

impl<'a> Names<'a> {
    fn message(&self, full: &str) -> (&'a File, &'a Message) {
        self.files
            .iter()
            .find_map(|f| f.messages.iter().find(|m| m.full == full).map(|m| (f, m)))
            .expect("resolved")
    }

    fn enum_(&self, full: &str) -> &'a Enum {
        self.files
            .iter()
            .find_map(|f| f.enums.iter().find(|e| e.full == full))
            .expect("resolved")
    }

    /// The field `part` names in message `target`, seen from `scope`, and
    /// the file that declares it.
    fn field(
        &self,
        target: &str,
        scope: &str,
        part: &Part,
    ) -> Result<(&'a File, &'a Field), String> {
        if !part.extension {
            let (file, m) = self.message(target);
            // A group's field is written with its name in a path, and with
            // its message's in a value.
            let is = |f: &&Field| {
                f.name == part.name
                    || matches!(&f.kind, Kind::Message(k)
                        if f.group && k.rsplit('.').next() == Some(&part.name))
            };
            return m
                .fields
                .iter()
                .find(is)
                .map(|f| (file, f))
                .ok_or_else(|| format!("{target} has no `{}`", part.name));
        }
        // An extension: its name is looked up like a type's, from the
        // innermost scope out.
        let mut at = scope;
        loop {
            let full = match part.name.strip_prefix('.') {
                Some(absolute) => absolute.to_string(),
                None if at.is_empty() => part.name.clone(),
                None => format!("{at}.{}", part.name),
            };
            for file in self.files {
                for x in &file.extensions {
                    let name = if x.scope.is_empty() {
                        x.field.name.clone()
                    } else {
                        format!("{}.{}", x.scope, x.field.name)
                    };
                    if name == full {
                        if x.extendee != target {
                            return Err(format!("`{full}` extends {}, not {target}", x.extendee));
                        }
                        return Ok((file, &x.field));
                    }
                }
            }
            if at.is_empty() {
                return Err(format!(
                    "unknown option `({})` (no imported file has an `extend {target}` with it)",
                    part.name
                ));
            }
            at = at.rsplit_once('.').map(|(a, _)| a).unwrap_or("");
        }
    }

    /// `written` as the options message `target`: its own fields by number,
    /// then the custom ones in the order they're written.
    fn options(&self, target: &str, scope: &str, written: &[Opt]) -> Result<Vec<u8>, String> {
        let mut own: Vec<(i64, Vec<u8>)> = Vec::new();
        let mut custom = Vec::new();
        let mut seen: Vec<Vec<i64>> = Vec::new();
        for o in written {
            let at = |e: String| format!("{}:{}: {e}", o.line, o.col);

            // Follow the path: every step but the last is a message.
            let mut holder = target.to_string();
            let mut steps: Vec<(&File, &Field)> = Vec::new();
            for (i, part) in o.path.iter().enumerate() {
                let (file, f) = self.field(&holder, scope, part).map_err(at)?;
                if i + 1 < o.path.len() {
                    match &f.kind {
                        Kind::Message(m) if f.label != Label::Repeated => holder = m.clone(),
                        _ => return Err(at(format!("`{}` isn't a single message", f.name))),
                    }
                }
                steps.push((file, f));
            }
            let numbers: Vec<i64> = steps.iter().map(|(_, f)| f.number).collect();
            let (_, last) = steps.pop().expect("a path has a name");
            if last.label != Label::Repeated && seen.contains(&numbers) {
                return Err(at(format!("option `{}` is set twice", last.name)));
            }
            seen.push(numbers);

            let mut bytes = Vec::new();
            self.value(last, scope, &o.value, &mut bytes).map_err(at)?;
            for (_, f) in steps.iter().rev() {
                let inner = std::mem::take(&mut bytes);
                message(f, &inner, &mut bytes);
            }
            if o.path[0].extension {
                custom.extend(bytes);
            } else {
                let number = steps.first().map_or(last.number, |(_, f)| f.number);
                own.push((number, bytes));
            }
        }
        own.sort_by_key(|(n, _)| *n);
        let mut out: Vec<u8> = own.into_iter().flat_map(|(_, b)| b).collect();
        out.extend(custom);
        Ok(out)
    }

    /// Field `f` holding `v`, with its number in front.
    fn value(&self, f: &Field, scope: &str, v: &Value, out: &mut Vec<u8>) -> Result<(), String> {
        let wrong = |want: &str| format!("`{}` is {want}", f.name);
        match (&f.kind, v) {
            (Kind::Message(m), Value::Message(fields)) => {
                let inner = self.text(m, scope, fields)?;
                message(f, &inner, out);
                Ok(())
            }
            (Kind::Message(_), _) => Err(wrong("a message: `{ ... }`")),
            (Kind::Map(..), Value::Message(fields)) => {
                let inner = self.entry(f, scope, fields)?;
                message(f, &inner, out);
                Ok(())
            }
            (Kind::Map(..), _) => Err(wrong("a map: `{ key: ..., value: ... }`")),
            (kind, v) => {
                pb_varint(out, ((f.number as u64) << 3) | wire(kind));
                self.scalar(f, kind, v, out)
            }
        }
    }

    /// A single value with nothing in front, as in a packed list.
    fn scalar(&self, f: &Field, kind: &Kind, v: &Value, out: &mut Vec<u8>) -> Result<(), String> {
        let wrong = |want: &str| format!("`{}` is {want}", f.name);
        let s = match kind {
            Kind::Scalar(s) => *s,
            Kind::Enum(e) => {
                let e = self.enum_(e);
                let n = match v {
                    Value::Word(w) => e.values.iter().find(|(n, _)| n == w).map(|(_, n)| *n),
                    Value::Int(n) => {
                        parse_int(n).and_then(|n| i32::try_from(n).ok().map(i64::from))
                    }
                    _ => None,
                };
                let n = n.ok_or_else(|| wrong(&format!("one of {}'s values", e_local(e))))?;
                pb_varint(out, n as u64);
                return Ok(());
            }
            _ => unreachable!("messages and maps are written whole"),
        };
        let int = |min: i128, max: i128| -> Result<i64, String> {
            match v {
                Value::Int(n) => parse_int(n)
                    .filter(|n| (min..=max).contains(n))
                    .map(|n| n as i64),
                _ => None,
            }
            .ok_or_else(|| wrong(&format!("a whole number from {min} to {max}")))
        };
        let (i32s, i64s) = (
            (i32::MIN.into(), i32::MAX.into()),
            (i64::MIN.into(), i64::MAX.into()),
        );
        match s {
            Scalar::Int32 => pb_varint(out, int(i32s.0, i32s.1)? as u64),
            Scalar::Int64 => pb_varint(out, int(i64s.0, i64s.1)? as u64),
            Scalar::Uint32 => pb_varint(out, int(0, u32::MAX.into())? as u64),
            Scalar::Uint64 => pb_varint(out, int(0, u64::MAX.into())? as u64),
            Scalar::Sint32 | Scalar::Sint64 => {
                let r = if s == Scalar::Sint32 { i32s } else { i64s };
                let n = int(r.0, r.1)?;
                pb_varint(out, ((n << 1) ^ (n >> 63)) as u64);
            }
            Scalar::Fixed32 => out.extend((int(0, u32::MAX.into())? as u32).to_le_bytes()),
            Scalar::Sfixed32 => out.extend((int(i32s.0, i32s.1)? as i32).to_le_bytes()),
            Scalar::Fixed64 => out.extend((int(0, u64::MAX.into())? as u64).to_le_bytes()),
            Scalar::Sfixed64 => out.extend(int(i64s.0, i64s.1)?.to_le_bytes()),
            Scalar::Float | Scalar::Double => {
                // Rust reads `inf` and `nan` as protobuf writes them; a
                // whole number may be in hex.
                let n = match v {
                    Value::Int(n) => parse_int(n).map(|n| n as f64),
                    Value::Float(n) => n.parse().ok(),
                    Value::Word(w) if w.ends_with("inf") || w.ends_with("nan") => w.parse().ok(),
                    _ => None,
                };
                let n = n.ok_or_else(|| wrong("a number"))?;
                if s == Scalar::Float {
                    out.extend((n as f32).to_le_bytes());
                } else {
                    out.extend(n.to_le_bytes());
                }
            }
            Scalar::Bool => match v.text().as_str() {
                "true" => out.push(1),
                "false" => out.push(0),
                _ => return Err(wrong("true or false")),
            },
            Scalar::String | Scalar::Bytes => match v {
                Value::Str(b) => {
                    pb_varint(out, b.len() as u64);
                    out.extend(b);
                }
                _ => return Err(wrong("text in quotes")),
            },
        }
        Ok(())
    }

    /// A message in text format, its fields by number.
    fn text(&self, full: &str, scope: &str, written: &[Text]) -> Result<Vec<u8>, String> {
        // `[type.googleapis.com/a.B] { ... }`: an Any holding an a.B.
        if let [t] = written {
            if let Some((_, name)) = t.name.name.rsplit_once('/') {
                let (Value::Message(fields), true) = (&t.value, full == "google.protobuf.Any")
                else {
                    return Err(format!("`[{}]` goes in a google.protobuf.Any", t.name.name));
                };
                let known = |f: &File| f.messages.iter().any(|m| m.full == name);
                if !self.files.iter().any(known) {
                    return Err(format!("no imported file has the message {name}"));
                }
                let mut out = Vec::new();
                pb_msg(&mut out, 1, t.name.name.as_bytes());
                pb_msg(&mut out, 2, &self.text(name, scope, fields)?);
                return Ok(out);
            }
        }

        let mut fields: BTreeMap<i64, (&File, &Field, Vec<&Value>)> = BTreeMap::new();
        for t in written {
            let (file, f) = self.field(full, scope, &t.name)?;
            let values = &mut fields.entry(f.number).or_insert((file, f, Vec::new())).2;
            match &t.value {
                Value::List(list) if f.label == Label::Repeated => values.extend(list),
                Value::List(_) => return Err(format!("`{}` holds one value, not a list", f.name)),
                v => values.push(v),
            }
            if f.label != Label::Repeated && values.len() > 1 {
                return Err(format!("`{}` is set twice", f.name));
            }
        }

        let mut out = Vec::new();
        for (file, f, values) in fields.into_values() {
            if f.label == Label::Repeated && packed(file, f) {
                let mut list = Vec::new();
                for v in &values {
                    self.scalar(f, &f.kind, v, &mut list)?;
                }
                if !values.is_empty() {
                    pb_msg(&mut out, f.number as u32, &list);
                }
                continue;
            }
            for v in values {
                let mut one = Vec::new();
                self.value(f, scope, v, &mut one)?;
                if f.label == Label::Plain
                    && file.syntax == Syntax::Proto3
                    && is_zero(&f.kind, &one)
                {
                    continue; // proto3 doesn't write a 0, "" or false
                }
                out.extend(one);
            }
        }
        Ok(out)
    }

    /// `{ key: "a", value: 1 }`: a map's entry, which always has both.
    fn entry(&self, f: &Field, scope: &str, written: &[Text]) -> Result<Vec<u8>, String> {
        let Kind::Map(k, v) = &f.kind else {
            unreachable!("asked for a map's entry")
        };
        let mut out = Vec::new();
        for (number, name, kind) in [(1, "key", k), (2, "value", v)] {
            let field = Field {
                name: name.into(),
                number,
                label: Label::Optional,
                kind: (**kind).clone(),
                ..f.clone()
            };
            let zero = match &field.kind {
                Kind::Message(_) => Value::Message(Vec::new()),
                Kind::Enum(e) => Value::Word(self.enum_(e).values[0].0.clone()),
                Kind::Scalar(Scalar::String | Scalar::Bytes) => Value::Str(Vec::new()),
                Kind::Scalar(Scalar::Bool) => Value::Word("false".into()),
                _ => Value::Int("0".into()),
            };
            let given = written.iter().rev().find(|t| t.name.name == name);
            self.value(&field, scope, given.map_or(&zero, |t| &t.value), &mut out)?;
        }
        match written
            .iter()
            .find(|t| !matches!(t.name.name.as_str(), "key" | "value"))
        {
            Some(t) => Err(format!(
                "a map has a `key` and a `value`, not `{}`",
                t.name.name
            )),
            None => Ok(out),
        }
    }
}

/// `inner` as field `f`: a message, or a group between its two markers.
fn message(f: &Field, inner: &[u8], out: &mut Vec<u8>) {
    if f.group {
        pb_varint(out, ((f.number as u64) << 3) | 3);
        out.extend(inner);
        pb_varint(out, ((f.number as u64) << 3) | 4);
    } else {
        pb_msg(out, f.number as u32, inner);
    }
}

/// The wire type of one value.
fn wire(kind: &Kind) -> u64 {
    match kind {
        Kind::Scalar(Scalar::Double | Scalar::Fixed64 | Scalar::Sfixed64) => 1,
        Kind::Scalar(Scalar::Float | Scalar::Fixed32 | Scalar::Sfixed32) => 5,
        Kind::Scalar(Scalar::String | Scalar::Bytes) => 2,
        _ => 0,
    }
}

/// Whether a field's bytes, its number included, hold its type's zero.
fn is_zero(kind: &Kind, field: &[u8]) -> bool {
    let number = field.iter().position(|b| b & 0x80 == 0).unwrap_or(0) + 1;
    !matches!(kind, Kind::Message(_)) && field[number..].iter().all(|b| *b == 0)
}

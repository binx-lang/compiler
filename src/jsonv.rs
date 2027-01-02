//! A small JSON reader and writer for `binx.json` and `binx.lock`.
//! Objects keep their keys in order, so files are rewritten the way people
//! wrote them.

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    /// A whole number that a `Num` would round, as it's written: a request's `id` goes back
    /// as it came.
    Big(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    pub fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn obj(&self) -> Option<&[(String, J)]> {
        match self {
            J::Obj(kv) => Some(kv),
            _ => None,
        }
    }
    /// Sets `key`, keeping its place if it is already there.
    pub fn set(&mut self, key: &str, v: J) {
        if let J::Obj(kv) = self {
            match kv.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = v,
                None => kv.push((key.to_string(), v)),
            }
        }
    }
    pub fn remove(&mut self, key: &str) -> bool {
        if let J::Obj(kv) = self {
            let n = kv.len();
            kv.retain(|(k, _)| k != key);
            return kv.len() != n;
        }
        false
    }

    /// Pretty-printed with two-space indents and a final newline.
    /// On one line, with no spaces: one message of a line-based protocol.
    pub fn compact(&self) -> String {
        let mut out = String::new();
        self.write_compact(&mut out);
        out
    }

    fn write_compact(&self, out: &mut String) {
        match self {
            J::Arr(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    x.write_compact(out);
                }
                out.push(']');
            }
            J::Obj(kv) => {
                out.push('{');
                for (i, (k, v)) in kv.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(k, out);
                    out.push(':');
                    v.write_compact(out);
                }
                out.push('}');
            }
            other => other.write(out, 0),
        }
    }

    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, ind: usize) {
        let pad = |n: usize| "  ".repeat(n);
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => {
                out.push_str(&format!("{}", *n as i64))
            }
            J::Num(n) => out.push_str(&format!("{n}")),
            J::Big(n) => out.push_str(n),
            J::Str(s) => quote(s, out),
            J::Arr(items) if items.is_empty() => out.push_str("[]"),
            J::Arr(items) => {
                out.push_str("[\n");
                for (i, x) in items.iter().enumerate() {
                    out.push_str(&pad(ind + 1));
                    x.write(out, ind + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(ind));
                out.push(']');
            }
            J::Obj(kv) if kv.is_empty() => out.push_str("{}"),
            J::Obj(kv) => {
                out.push_str("{\n");
                for (i, (k, v)) in kv.iter().enumerate() {
                    out.push_str(&pad(ind + 1));
                    quote(k, out);
                    out.push_str(": ");
                    v.write(out, ind + 1);
                    out.push_str(if i + 1 < kv.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(ind));
                out.push('}');
            }
        }
    }
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parses JSON text. Err: a message with the line number.
pub fn parse(text: &str) -> Result<J, String> {
    parse_with(text, false)
}

/// The same, but half a character (`\ud83d` alone) is `\u{fffd}`. Editors count text in
/// halves, so one may send just that while somebody types.
pub fn parse_any(text: &str) -> Result<J, String> {
    parse_with(text, true)
}

fn parse_with(text: &str, halves: bool) -> Result<J, String> {
    let mut p = P {
        b: text.as_bytes(),
        i: 0,
        halves,
    };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.i != p.b.len() {
        return Err(p.err("unexpected text after the end"));
    }
    Ok(v)
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
    halves: bool,
}

impl P<'_> {
    fn err(&self, what: &str) -> String {
        let line = self.b[..self.i.min(self.b.len())]
            .iter()
            .filter(|&&c| c == b'\n')
            .count()
            + 1;
        format!("line {line}: {what}")
    }
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Result<(), String> {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected `{}`", c as char)))
        }
    }
    fn value(&mut self, depth: u32) -> Result<J, String> {
        if depth > 100 {
            return Err(self.err("nested too deeply"));
        }
        match self.b.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut kv = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(kv));
                }
                loop {
                    self.ws();
                    let at = self.i;
                    let k = self.string()?;
                    // Written twice, only one would apply, and which one
                    // isn't obvious: in binx.json, a "permissions" list
                    // silently ignored. Refused instead.
                    if kv.iter().any(|(seen, _)| *seen == k) {
                        self.i = at;
                        return Err(
                            self.err(&format!("\"{k}\" is written twice in the same object"))
                        );
                    }
                    self.ws();
                    self.eat(b':')?;
                    self.ws();
                    let v = self.value(depth + 1)?;
                    kv.push((k, v));
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(kv));
                        }
                        _ => return Err(self.err("expected `,` or `}`")),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(items));
                }
                loop {
                    self.ws();
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(items));
                        }
                        _ => return Err(self.err("expected `,` or `]`")),
                    }
                }
            }
            Some(b'"') => Ok(J::Str(self.string()?)),
            Some(b't') if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(J::Bool(true))
            }
            Some(b'f') if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(J::Bool(false))
            }
            Some(b'n') if self.b[self.i..].starts_with(b"null") => {
                self.i += 4;
                Ok(J::Null)
            }
            Some(c) if *c == b'-' || c.is_ascii_digit() => {
                let start = self.i;
                self.i += 1;
                while self.i < self.b.len()
                    && matches!(
                        self.b[self.i],
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                    )
                {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.b[start..self.i]).expect("ascii");
                let n: f64 = t.parse().map_err(|_| self.err("invalid number"))?;
                let whole = t
                    .trim_start_matches('-')
                    .bytes()
                    .all(|c| c.is_ascii_digit());
                Ok(match whole && n.abs() >= 9_007_199_254_740_992.0 {
                    true => J::Big(t.to_string()),
                    false => J::Num(n),
                })
            }
            _ => Err(self.err("expected a value")),
        }
    }

    /// The character of `\uXXXX`. One beyond the first 65,536, as an emoji, is
    /// written in two halves (`\ud83d\ude80`): the second is read here.
    fn whole_char(&mut self, n: u32) -> Option<char> {
        if !(0xD800..0xDC00).contains(&n) {
            return char::from_u32(n);
        }
        let next = self.b.get(self.i..self.i + 6)?.strip_prefix(b"\\u")?;
        let low = u32::from_str_radix(std::str::from_utf8(next).ok()?, 16).ok()?;
        if !(0xDC00..0xE000).contains(&low) {
            return None;
        }
        self.i += 6;
        char::from_u32(0x10000 + ((n - 0xD800) << 10) + (low - 0xDC00))
    }

    fn string(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let mut out = Vec::new();
        loop {
            match self.b.get(self.i) {
                None | Some(b'\n') => return Err(self.err("unterminated string")),
                Some(b'"') => {
                    self.i += 1;
                    return String::from_utf8(out).map_err(|_| self.err("invalid UTF-8"));
                }
                Some(b'\\') => {
                    let e = *self
                        .b
                        .get(self.i + 1)
                        .ok_or_else(|| self.err("unterminated string"))?;
                    self.i += 2;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e),
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = self
                                .b
                                .get(self.i..self.i + 4)
                                .ok_or_else(|| self.err("bad \\u escape"))?;
                            let n =
                                u32::from_str_radix(std::str::from_utf8(hex).unwrap_or("x"), 16)
                                    .map_err(|_| self.err("bad \\u escape"))?;
                            self.i += 4;
                            let c = self
                                .whole_char(n)
                                .or(self.halves.then_some('\u{fffd}'))
                                .ok_or_else(|| self.err("half a character: \\ud83d needs its other half, as in \\ud83d\\ude80"))?;
                            out.extend_from_slice(c.to_string().as_bytes());
                        }
                        _ => return Err(self.err("unknown escape")),
                    }
                }
                Some(&c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let text = "{\n  \"name\": \"app\",\n  \"dependencies\": {\n    \"money\": \"github.com/acme/money@1.2.0\"\n  },\n  \"n\": [1, 2.5, true, null]\n}\n";
        let v = parse(text).unwrap();
        assert_eq!(v.get("name").and_then(J::str), Some("app"));
        let again = parse(&v.pretty()).unwrap();
        assert_eq!(v, again);
        assert!(parse("{\"a\": }").is_err());
        assert!(parse("{\"a\": 1} x").is_err());
    }

    #[test]
    fn a_key_written_twice_is_refused() {
        let e = parse(
            "{\n  \"name\": \"app\",\n  \"permissions\": {},\n  \"permissions\": {\"pg\": []}\n}",
        )
        .unwrap_err();
        assert_eq!(
            e,
            "line 4: \"permissions\" is written twice in the same object"
        );
        // The same key in different objects is fine.
        assert!(parse("{\"a\": {\"x\": 1}, \"b\": {\"x\": 2}}").is_ok());
    }

    #[test]
    fn strings_and_escapes() {
        let v = parse(r#""q\" b\\ s\/ n\n t\t r\r b\b f\f u\u00e9""#).unwrap();
        assert_eq!(
            v.str(),
            Some("q\" b\\ s/ n\n t\t r\r b\u{8} f\u{c} u\u{e9}")
        );
        // Written back with escapes, and read back the same.
        let s = J::Str("q\" b\\ n\n t\t r\r \u{1}".into());
        assert_eq!(s.pretty(), "\"q\\\" b\\\\ n\\n t\\t r\\r \\u0001\"\n");
        assert_eq!(parse(&s.pretty()).unwrap(), s);
        for (bad, why) in [
            ("\"abc", "unterminated string"),
            ("\"a\nb\"", "unterminated string"),
            ("\"\\", "unterminated string"),
            ("\"\\x\"", "unknown escape"),
            ("\"\\u12\"", "bad \\u escape"),
            ("\"\\uzzzz\"", "bad \\u escape"),
            ("\"\\ud800\"", "half a character"),
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    /// Python's `json.dumps` writes an emoji like this, and editors too.
    #[test]
    fn a_character_in_two_halves() {
        let j = parse(r#"{"a": "caf\u00e9 \ud83d\ude80!"}"#).unwrap();
        assert_eq!(j.get("a").unwrap().str().unwrap(), "caf\u{e9} \u{1f680}!");
        for wrong in [
            r#""\ud83d""#,
            r#""\ud83dx""#,
            r#""\ud83d\u0041""#,
            r#""\ude80""#,
            r#""\ud83d\ud""#,
        ] {
            assert!(
                parse(wrong).unwrap_err().contains("half a character"),
                "{wrong}"
            );
        }
    }

    #[test]
    fn values_and_errors() {
        let v = parse("[false, true, null, -3, 1.5e2, [], {}]").unwrap();
        assert_eq!(
            v,
            J::Arr(vec![
                J::Bool(false),
                J::Bool(true),
                J::Null,
                J::Num(-3.0),
                J::Num(150.0),
                J::Arr(vec![]),
                J::Obj(vec![])
            ])
        );
        assert_eq!(J::Num(0.25).pretty(), "0.25\n");
        assert_eq!(v.get("x"), None);
        assert_eq!(v.str(), None);
        assert_eq!(v.obj(), None);
        let mut not_obj = J::Null;
        not_obj.set("a", J::Null);
        assert!(!not_obj.remove("a"));
        assert_eq!(not_obj, J::Null);
        let mut o = parse("{\"a\": 1, \"b\": 2}").unwrap();
        o.set("a", J::Num(3.0));
        assert!(o.remove("b"));
        assert!(!o.remove("b"));
        assert_eq!(o.pretty(), "{\n  \"a\": 3\n}\n");
        for (bad, why) in [
            ("{\"a\" 1}", "expected `:`"),
            ("{\"a\": 1 \"b\"}", "expected `,` or `}`"),
            ("[1 2]", "expected `,` or `]`"),
            ("nope", "line 1"),
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(parse(&deep).unwrap_err().contains("nested too deeply"));
    }
}

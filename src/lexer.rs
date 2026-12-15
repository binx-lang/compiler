//! Lexer: turns source text into tokens.
//!
//! Newlines end statements. A newline is ignored inside `( )` and `[ ]`, and
//! after a token that cannot end a line (an operator, `,`, `=`, ...), so long
//! expressions can be split naturally across lines. Inside `{ }` (a block, or
//! a Map written over several lines) newlines count again: the parser skips
//! the ones it doesn't need.

use crate::diag::{Diag, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// Integer literal magnitude. Up to 2^63 so that `-9223372036854775808` works.
    Int(u64),
    /// A whole number too large for an Int: only valid as a Decimal.
    BigInt,
    /// Float literal (`1.5`, `2e9`, `3.0e-4`): its value as f64 bits.
    Float(u64),
    Str(String),
    /// A string with `{expr}` parts.
    Interp(Vec<IPart>),
    Ident(String),
    // keywords
    Fn,
    Extern,
    Import,
    Let,
    Var,
    If,
    Else,
    While,
    Return,
    True,
    False,
    And,
    Or,
    Not,
    Type,
    Enum,
    For,
    In,
    Match,
    None,
    Break,
    Continue,
    Spawn,
    // punctuation
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Dot,
    DotDot,
    Question,
    /// `!` after a type: `Int!` (a value or an error).
    Bang,
    Coalesce,
    Comma,
    Colon,
    Arrow,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    /// `++` / `--`: statements only (`i++`), never inside an expression.
    PlusPlus,
    MinusMinus,
    Newline,
    Eof,
}

/// After the `{` of an interpolation at `k`: the position after its
/// matching `}`, skipping strings inside it. None if the line ends first.
fn skip_code(b: &[u8], mut k: usize, n: usize) -> Option<usize> {
    let mut depth = 1;
    while k < n && b[k] != b'\n' {
        match b[k] {
            b'"' => k = skip_str(b, k, n)?,
            b'\'' => {
                // A literal string: only \' and \\ escapes.
                k += 1;
                while k < n && b[k] != b'\'' && b[k] != b'\n' {
                    k += if b[k] == b'\\' { 2 } else { 1 };
                }
                if k >= n || b[k] != b'\'' {
                    return None;
                }
                k += 1;
            }
            b'{' => {
                depth += 1;
                k += 1;
            }
            b'}' => {
                depth -= 1;
                k += 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => k += 1,
        }
    }
    None
}

/// At the `"` of a string at `k`: the position after its closing `"`.
fn skip_str(b: &[u8], mut k: usize, n: usize) -> Option<usize> {
    k += 1;
    while k < n && b[k] != b'\n' {
        match b[k] {
            b'\\' => k += 2,
            b'"' => return Some(k + 1),
            b'{' => k = skip_code(b, k + 1, n)?,
            _ => k += 1,
        }
    }
    None
}

impl Tok {
    /// Tokens after which a line break does not end the statement.
    fn continues_line(&self) -> bool {
        use Tok::*;
        matches!(
            self,
            Plus | Minus
                | Star
                | Slash
                | Percent
                | EqEq
                | NotEq
                | Lt
                | Le
                | Gt
                | Ge
                | And
                | Or
                | Not
                | Assign
                | PlusAssign
                | MinusAssign
                | StarAssign
                | SlashAssign
                | PercentAssign
                | Comma
                | LParen
                | LBracket
                | Coalesce
                | DotDot
        )
    }

    pub fn describe(&self) -> String {
        use Tok::*;
        match self {
            Int(v) => format!("number `{v}`"),
            BigInt => "number".into(),
            Float(b) => format!("number `{:?}`", f64::from_bits(*b)),
            Str(_) | Interp(_) => "string".into(),
            Ident(n) => format!("`{n}`"),
            Newline => "end of line".into(),
            Eof => "end of file".into(),
            Fn => "`fn`".into(),
            Extern => "`extern`".into(),
            Import => "`import`".into(),
            Let => "`let`".into(),
            Var => "`var`".into(),
            If => "`if`".into(),
            Else => "`else`".into(),
            While => "`while`".into(),
            Return => "`return`".into(),
            True => "`true`".into(),
            False => "`false`".into(),
            And => "`and`".into(),
            Or => "`or`".into(),
            Not => "`not`".into(),
            Type => "`type`".into(),
            Enum => "`enum`".into(),
            For => "`for`".into(),
            In => "`in`".into(),
            Match => "`match`".into(),
            None => "`none`".into(),
            Break => "`break`".into(),
            Continue => "`continue`".into(),
            Spawn => "`spawn`".into(),
            LBracket => "`[`".into(),
            RBracket => "`]`".into(),
            LBrace => "`{`".into(),
            RBrace => "`}`".into(),
            Dot => "`.`".into(),
            DotDot => "`..`".into(),
            Question => "`?`".into(),
            Bang => "`!`".into(),
            Coalesce => "`??`".into(),
            LParen => "`(`".into(),
            RParen => "`)`".into(),
            Comma => "`,`".into(),
            Colon => "`:`".into(),
            Arrow => "`->`".into(),
            Plus => "`+`".into(),
            Minus => "`-`".into(),
            Star => "`*`".into(),
            Slash => "`/`".into(),
            Percent => "`%`".into(),
            EqEq => "`==`".into(),
            NotEq => "`!=`".into(),
            Lt => "`<`".into(),
            Le => "`<=`".into(),
            Gt => "`>`".into(),
            Ge => "`>=`".into(),
            Assign => "`=`".into(),
            PlusAssign => "`+=`".into(),
            MinusAssign => "`-=`".into(),
            StarAssign => "`*=`".into(),
            SlashAssign => "`/=`".into(),
            PercentAssign => "`%=`".into(),
            PlusPlus => "`++`".into(),
            MinusMinus => "`--`".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum IPart {
    Lit(String),
    /// Tokens of the embedded expression, ending with `Eof`.
    Code(Vec<Token>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

/// Lexes a whole file whose spans start at `base` in the source map.
pub fn lex(src: &str, base: usize) -> Result<Vec<Token>, Diag> {
    let mut toks = lex_range(src, 0, src.len(), true).map_err(|mut d| {
        d.span = Span::new(d.span.start + base, d.span.end + base);
        d
    })?;
    shift(&mut toks, base);
    Ok(toks)
}

fn shift(toks: &mut [Token], base: usize) {
    for t in toks {
        t.span = Span::new(t.span.start + base, t.span.end + base);
        if let Tok::Interp(parts) = &mut t.tok {
            for p in parts {
                if let IPart::Code(inner) = p {
                    shift(inner, base);
                }
            }
        }
    }
}

/// Lexes `src[from..to]`; spans stay relative to the whole source.
/// `top` is false for the code inside a string's `{...}`.
fn lex_range(src: &str, from: usize, to: usize, top: bool) -> Result<Vec<Token>, Diag> {
    let b = &src.as_bytes()[..to];
    let n = to;
    let mut i = from;
    let mut out: Vec<Token> = Vec::new();
    // The brackets open here, innermost last: newlines are ignored when it
    // is `(` or `[`.
    let mut open: Vec<u8> = Vec::new();

    while i < n {
        let c = b[i];
        let start = i;
        match c {
            b' ' | b'\t' | b'\r' => i += 1,
            b'#' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'\n' => {
                i += 1;
                if matches!(open.last(), Some(b'(' | b'[')) {
                    continue;
                }
                let skip = match out.last() {
                    None => true,
                    Some(t) => t.tok == Tok::Newline || t.tok.continues_line(),
                };
                if !skip {
                    out.push(Token {
                        tok: Tok::Newline,
                        span: Span::new(start, start + 1),
                    });
                }
            }
            b'0'..=b'9' => {
                let mut v: u64 = 0;
                let mut too_big = false;
                while i < n && (b[i].is_ascii_digit() || b[i] == b'_') {
                    if b[i] != b'_' {
                        match v
                            .checked_mul(10)
                            .and_then(|v| v.checked_add((b[i] - b'0') as u64))
                        {
                            Some(nv) => v = nv,
                            None => too_big = true,
                        }
                    }
                    i += 1;
                }
                // A fraction (`1.5`, but not `0..10` or `xs.0`) and/or an
                // exponent (`2e9`, `1.5E-3`) make it a Float.
                let frac = i + 1 < n && b[i] == b'.' && b[i + 1].is_ascii_digit();
                if frac {
                    i += 1;
                    while i < n && (b[i].is_ascii_digit() || b[i] == b'_') {
                        i += 1;
                    }
                }
                let exp = i < n
                    && (b[i] == b'e' || b[i] == b'E')
                    && (i + 1 < n && b[i + 1].is_ascii_digit()
                        || i + 2 < n
                            && (b[i + 1] == b'+' || b[i + 1] == b'-')
                            && b[i + 2].is_ascii_digit());
                if exp {
                    i += 2;
                    while i < n && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < n && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
                    while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        i += 1;
                    }
                    return Err(Diag::new("invalid number", Span::new(start, i)).help("numbers are written like 42, 1_000 or 3.14, and names can't start with a digit"));
                }
                if frac || exp {
                    let text: String = src[start..i].chars().filter(|&c| c != '_').collect();
                    let v: f64 = text
                        .parse()
                        .map_err(|_| Diag::new("invalid number", Span::new(start, i)))?;
                    if !v.is_finite() {
                        return Err(Diag::new(
                            "number is too large for Float",
                            Span::new(start, i),
                        )
                        .help("the largest Float is about 1.8e308"));
                    }
                    out.push(Token {
                        tok: Tok::Float(v.to_bits()),
                        span: Span::new(start, i),
                    });
                    continue;
                }
                if too_big || v > (i64::MAX as u64) + 1 {
                    // Fine as a Decimal (up to 38 digits); the checker reports
                    // it if it's used as an Int.
                    out.push(Token {
                        tok: Tok::BigInt,
                        span: Span::new(start, i),
                    });
                    continue;
                }
                out.push(Token {
                    tok: Tok::Int(v),
                    span: Span::new(start, i),
                });
            }
            b'"' => {
                i += 1;
                let mut parts: Vec<IPart> = Vec::new();
                let mut bytes: Vec<u8> = Vec::new();
                loop {
                    if i >= n || b[i] == b'\n' {
                        return Err(Diag::new("unterminated string", Span::new(start, i))
                            .help("close the string with `\"` on the same line"));
                    }
                    match b[i] {
                        b'"' => {
                            i += 1;
                            break;
                        }
                        b'\\' => {
                            let esc = if i + 1 < n { b[i + 1] } else { 0 };
                            let ch = match esc {
                                b'n' => b'\n',
                                b't' => b'\t',
                                b'r' => b'\r',
                                b'0' => 0,
                                b'\\' => b'\\',
                                b'"' => b'"',
                                b'{' => b'{',
                                b'}' => b'}',
                                _ => {
                                    return Err(Diag::new(
                                        "unknown escape sequence",
                                        Span::new(i, i + 2),
                                    )
                                    .help("valid escapes: \\n \\t \\r \\0 \\\\ \\\" \\{ \\}"))
                                }
                            };
                            bytes.push(ch);
                            i += 2;
                        }
                        b'{' => {
                            // Find the matching `}` on this line (strings inside
                            // it may hold their own `{...}`: `"{ages["Ana"]}"`).
                            let open = i;
                            let Some(close) = skip_code(b, i + 1, n) else {
                                return Err(Diag::new(
                                    "`{` in a string is never closed",
                                    Span::new(open, open + 1),
                                )
                                .help("close it with `}`, or write `\\{` for a literal brace"));
                            };
                            let j = close - 1;
                            let inner = lex_range(src, open + 1, j, false)?;
                            if inner.len() == 1 {
                                return Err(Diag::new("empty `{}` in string", Span::new(open, j + 1))
                                    .help("put a value inside, like {name}, or write `\\{` for a literal brace"));
                            }
                            if !bytes.is_empty() {
                                parts.push(IPart::Lit(
                                    String::from_utf8(std::mem::take(&mut bytes)).expect("utf-8"),
                                ));
                            }
                            parts.push(IPart::Code(inner));
                            i = j + 1;
                        }
                        other => {
                            bytes.push(other);
                            i += 1;
                        }
                    }
                }
                // Source is valid UTF-8 and we only split at ASCII bytes, so this cannot fail.
                let lit = String::from_utf8(bytes).expect("utf-8 string literal");
                let tok = if parts.is_empty() {
                    Tok::Str(lit)
                } else {
                    if !lit.is_empty() {
                        parts.push(IPart::Lit(lit));
                    }
                    Tok::Interp(parts)
                };
                out.push(Token {
                    tok,
                    span: Span::new(start, i),
                });
            }
            b'\'' => {
                // A literal string, as in PHP: no interpolation, and the only
                // escapes are \' and \\. Handy for JSON: '{"name": "Ana"}'.
                i += 1;
                let mut bytes: Vec<u8> = Vec::new();
                loop {
                    if i >= n || b[i] == b'\n' {
                        return Err(Diag::new("unterminated string", Span::new(start, i))
                            .help("close the string with `'` on the same line"));
                    }
                    match b[i] {
                        b'\'' => {
                            i += 1;
                            break;
                        }
                        b'\\' if i + 1 < n && (b[i + 1] == b'\'' || b[i + 1] == b'\\') => {
                            bytes.push(b[i + 1]);
                            i += 2;
                        }
                        c => {
                            bytes.push(c);
                            i += 1;
                        }
                    }
                }
                let lit = String::from_utf8(bytes).expect("source is UTF-8");
                out.push(Token {
                    tok: Tok::Str(lit),
                    span: Span::new(start, i),
                });
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &src[start..i];
                let tok = match word {
                    "fn" => Tok::Fn,
                    "extern" => Tok::Extern,
                    "import" => Tok::Import,
                    "let" => Tok::Let,
                    "var" => Tok::Var,
                    "if" => Tok::If,
                    "else" => Tok::Else,
                    "while" => Tok::While,
                    "return" => Tok::Return,
                    "true" => Tok::True,
                    "false" => Tok::False,
                    "and" => Tok::And,
                    "or" => Tok::Or,
                    "not" => Tok::Not,
                    "type" => Tok::Type,
                    "enum" => Tok::Enum,
                    "for" => Tok::For,
                    "in" => Tok::In,
                    "match" => Tok::Match,
                    "none" => Tok::None,
                    "null" | "nil" => {
                        return Err(Diag::new(format!("BinX has no `{word}`"), Span::new(start, i))
                            .help("a missing value is `none`, and only optional types (like `User?`) can hold it"))
                    }
                    "break" => Tok::Break,
                    "continue" => Tok::Continue,
                    "spawn" => Tok::Spawn,
                    _ => Tok::Ident(word.to_string()),
                };
                out.push(Token {
                    tok,
                    span: Span::new(start, i),
                });
            }
            _ => {
                let two = if i + 1 < n { &src[i..i + 2] } else { "" };
                let (tok, len) = match two {
                    "->" => (Tok::Arrow, 2),
                    "==" => (Tok::EqEq, 2),
                    "!=" => (Tok::NotEq, 2),
                    "<=" => (Tok::Le, 2),
                    ">=" => (Tok::Ge, 2),
                    "+=" => (Tok::PlusAssign, 2),
                    "-=" => (Tok::MinusAssign, 2),
                    "*=" => (Tok::StarAssign, 2),
                    "/=" => (Tok::SlashAssign, 2),
                    "%=" => (Tok::PercentAssign, 2),
                    "++" => (Tok::PlusPlus, 2),
                    "--" => (Tok::MinusMinus, 2),
                    ".." => (Tok::DotDot, 2),
                    "??" => (Tok::Coalesce, 2),
                    _ => match c {
                        b'(' => (Tok::LParen, 1),
                        b'[' => (Tok::LBracket, 1),
                        b']' => (Tok::RBracket, 1),
                        b'{' => (Tok::LBrace, 1),
                        b'}' => (Tok::RBrace, 1),
                        b'.' => (Tok::Dot, 1),
                        b'?' => (Tok::Question, 1),
                        b'!' => (Tok::Bang, 1),
                        b')' => (Tok::RParen, 1),
                        b',' => (Tok::Comma, 1),
                        b':' => (Tok::Colon, 1),
                        b'+' => (Tok::Plus, 1),
                        b'-' => (Tok::Minus, 1),
                        b'*' => (Tok::Star, 1),
                        b'/' => (Tok::Slash, 1),
                        b'%' => (Tok::Percent, 1),
                        b'<' => (Tok::Lt, 1),
                        b'>' => (Tok::Gt, 1),
                        b'=' => (Tok::Assign, 1),
                        _ => {
                            let ch = src[i..].chars().next().unwrap();
                            let mut d = Diag::new(
                                format!("unexpected character `{ch}`"),
                                Span::new(i, i + ch.len_utf8()),
                            );
                            if ch == '$' {
                                d = d.help("BinX variables have no `$`: write `name`, not `$name`");
                            } else if ch == ';' {
                                d = d.help("BinX needs no semicolons: each statement ends at the end of the line");
                            } else if ch == '&' || ch == '|' {
                                d = d.help("use `and` / `or`");
                            } else {
                                d = d.help("this character isn't part of BinX code: it can only appear inside a string or a comment");
                            }
                            return Err(d);
                        }
                    },
                };
                match tok {
                    Tok::LParen => open.push(b'('),
                    Tok::LBracket => open.push(b'['),
                    Tok::LBrace => open.push(b'{'),
                    Tok::RParen | Tok::RBracket | Tok::RBrace => {
                        open.pop();
                    }
                    _ => {}
                }
                out.push(Token {
                    tok,
                    span: Span::new(i, i + len),
                });
                i += len;
            }
        }
    }

    if top
        && !matches!(
            out.last(),
            None | Some(Token {
                tok: Tok::Newline,
                ..
            })
        )
    {
        out.push(Token {
            tok: Tok::Newline,
            span: Span::new(n, n),
        });
    }
    out.push(Token {
        tok: Tok::Eof,
        span: Span::new(n, n),
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::lex;

    /// Every token names itself in error messages ("expected `)`, found ...").
    #[test]
    fn every_token_describes_itself() {
        let src = "fn extern import let var if else while return true false and or not type for in match none break continue spawn [ ] { } . .. ? ?? ( ) , : -> + - * / % == != < <= > >= = += -= *= /= %= ++ -- name 42 99999999999999999999 1.5 \"s\" \"a{1}\"";
        let names: Vec<String> = lex(src, 0)
            .unwrap()
            .iter()
            .map(|t| t.tok.describe())
            .collect();
        assert_eq!(
            names.join(" "),
            "`fn` `extern` `import` `let` `var` `if` `else` `while` `return` `true` `false` `and` `or` `not` `type` `for` `in` `match` `none` `break` `continue` `spawn` `[` `]` `{` `}` `.` `..` `?` `??` `(` `)` `,` `:` `->` `+` `-` `*` `/` `%` `==` `!=` `<` `<=` `>` `>=` `=` `+=` `-=` `*=` `/=` `%=` `++` `--` `name` number `42` number number `1.5` string string end of line end of file"
        );
    }
}

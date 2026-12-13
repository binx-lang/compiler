//! Lexer: turns source text into tokens.
//!
//! Newlines end statements. A newline is ignored inside parentheses and
//! after a token that cannot end a line (an operator, `,`, `=`, ...), so long
//! expressions can be split naturally across lines.

use crate::diag::{Diag, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// Integer literal magnitude. Up to 2^63 so that `-9223372036854775808` works.
    Int(u64),
    Str(String),
    Ident(String),
    // keywords
    Fn,
    End,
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
    // punctuation
    LParen,
    RParen,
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
    Newline,
    Eof,
}

impl Tok {
    /// Tokens after which a line break does not end the statement.
    fn continues_line(&self) -> bool {
        use Tok::*;
        matches!(
            self,
            Plus | Minus | Star | Slash | Percent | EqEq | NotEq | Lt | Le | Gt | Ge | And | Or
                | Not | Assign | PlusAssign | MinusAssign | StarAssign | Comma | LParen | Arrow
        )
    }

    pub fn describe(&self) -> String {
        use Tok::*;
        match self {
            Int(v) => format!("number `{v}`"),
            Str(_) => "string".into(),
            Ident(n) => format!("`{n}`"),
            Newline => "end of line".into(),
            Eof => "end of file".into(),
            Fn => "`fn`".into(),
            End => "`end`".into(),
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
        }
    }
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diag> {
    let b = src.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut out: Vec<Token> = Vec::new();
    let mut depth: i32 = 0;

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
                if depth > 0 {
                    continue;
                }
                let skip = match out.last() {
                    None => true,
                    Some(t) => t.tok == Tok::Newline || t.tok.continues_line(),
                };
                if !skip {
                    out.push(Token { tok: Tok::Newline, span: Span::new(start, start + 1) });
                }
            }
            b'0'..=b'9' => {
                let mut v: u64 = 0;
                let mut too_big = false;
                while i < n && (b[i].is_ascii_digit() || b[i] == b'_') {
                    if b[i] != b'_' {
                        match v.checked_mul(10).and_then(|v| v.checked_add((b[i] - b'0') as u64)) {
                            Some(nv) => v = nv,
                            None => too_big = true,
                        }
                    }
                    i += 1;
                }
                if i < n && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
                    while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        i += 1;
                    }
                    return Err(Diag::new("invalid number", Span::new(start, i)));
                }
                if too_big || v > (i64::MAX as u64) + 1 {
                    return Err(Diag::new("number is too large for Int", Span::new(start, i))
                        .help("Int is a 64-bit signed integer: -9223372036854775808 to 9223372036854775807"));
                }
                out.push(Token { tok: Tok::Int(v), span: Span::new(start, i) });
            }
            b'"' => {
                i += 1;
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
                                    return Err(Diag::new("unknown escape sequence", Span::new(i, i + 2))
                                        .help("valid escapes: \\n \\t \\r \\0 \\\\ \\\" \\{ \\}"))
                                }
                            };
                            bytes.push(ch);
                            i += 2;
                        }
                        b'{' => {
                            return Err(Diag::new("string interpolation is not available yet", Span::new(i, i + 1))
                                .help("it arrives in milestone 2; for now pass values to print separately: print(\"a = \", a), or write \\{ for a literal brace"));
                        }
                        other => {
                            bytes.push(other);
                            i += 1;
                        }
                    }
                }
                // Source is valid UTF-8 and we only split at ASCII bytes, so this cannot fail.
                let s = String::from_utf8(bytes).expect("utf-8 string literal");
                out.push(Token { tok: Tok::Str(s), span: Span::new(start, i) });
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &src[start..i];
                let tok = match word {
                    "fn" => Tok::Fn,
                    "end" => Tok::End,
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
                    _ => Tok::Ident(word.to_string()),
                };
                out.push(Token { tok, span: Span::new(start, i) });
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
                    _ => match c {
                        b'(' => (Tok::LParen, 1),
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
                            let mut d = Diag::new(format!("unexpected character `{ch}`"), Span::new(i, i + ch.len_utf8()));
                            if ch == '!' {
                                d = d.help("use `not` for negation");
                            } else if ch == '$' {
                                d = d.help("BinX variables have no `$`: write `name`, not `$name`");
                            } else if ch == ';' {
                                d = d.help("BinX needs no semicolons: each statement ends at the end of the line");
                            } else if ch == '&' || ch == '|' {
                                d = d.help("use `and` / `or`");
                            }
                            return Err(d);
                        }
                    },
                };
                match tok {
                    Tok::LParen => depth += 1,
                    Tok::RParen => depth -= 1,
                    _ => {}
                }
                out.push(Token { tok, span: Span::new(i, i + len) });
                i += len;
            }
        }
    }

    if !matches!(out.last(), None | Some(Token { tok: Tok::Newline, .. })) {
        out.push(Token { tok: Tok::Newline, span: Span::new(n, n) });
    }
    out.push(Token { tok: Tok::Eof, span: Span::new(n, n) });
    Ok(out)
}

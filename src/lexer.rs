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
    /// `?` with a space before it: the short `if`, `cond ? a : b`. A `?`
    /// stuck to a value (`load(path)?`) is the error operator instead.
    Ternary,
    /// `!` after a type: `Int!` (a value or an error).
    Bang,
    Coalesce,
    /// `?:`: a value, or a default when it is empty (`name ?: "Anonymous"`).
    Elvis,
    Comma,
    Colon,
    Arrow,
    /// `=>`, only between a closure's parameters and its body.
    FatArrow,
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
    /// Bit operators: `&`, `|`, `^`, `~`, `<<`, `>>` and their `op=` forms.
    Amp,
    Pipe,
    Caret,
    Tilde,
    Shl,
    Shr,
    AmpAssign,
    PipeAssign,
    CaretAssign,
    ShlAssign,
    ShrAssign,
    /// `++` / `--`: statements only (`i++`), never inside an expression.
    PlusPlus,
    MinusMinus,
    Newline,
    Eof,
    /// `@` before a function: a setting, like `@inline` or `@unchecked(overflow)`.
    At,
    /// An attribute, `#[Sensitive]`: its name.
    /// `#[Name]`, or `#[Name(...)]` with the tokens of its parentheses.
    Attr(String, Vec<Token>),
    /// `+%`, `-%`, `*%`: arithmetic that wraps around on purpose.
    PlusWrap,
    MinusWrap,
    StarWrap,
}

/// How many strings may be inside one another, `"{f("{g("...")}")}"`.
const MAX_INSIDE: usize = 100;

/// After the `{` of an interpolation at `k`: the position after its
/// matching `}`, skipping strings inside it. None if the line ends first,
/// or if they are inside one another too many times (`inside`, how many now).
fn skip_code(b: &[u8], mut k: usize, n: usize, inside: &mut usize) -> Option<usize> {
    let mut depth = 1;
    while k < n && b[k] != b'\n' {
        match b[k] {
            b'"' => k = skip_str(b, k, n, inside)?,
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

/// `\u{e9}` at `i`: the character with that number, in hexadecimal, and the
/// position after its `}`.
fn by_number(b: &[u8], i: usize, end: usize) -> Result<(char, usize), Diag> {
    let digits = i + 3;
    let open = digits <= end && b[i + 2] == b'{';
    let len = |from: usize| {
        let rest = b[from..end].iter();
        rest.take_while(|c| c.is_ascii_hexdigit()).count()
    };
    let n = if open { len(digits) } else { 0 };
    let close = digits + n;
    if n == 0 || close >= end || b[close] != b'}' {
        let to = if open { (close + 1).min(end) } else { i + 2 };
        return Err(Diag::new("`\\u` needs a number in braces", Span::new(i, to))
            .help("write the character's number in hexadecimal: `\\u{e9}` is é, `\\u{a0}` a space that doesn't break the line"));
    }
    let text = std::str::from_utf8(&b[digits..close]).expect("hex digits");
    let c = u32::from_str_radix(text, 16).ok().and_then(char::from_u32);
    let Some(c) = c else {
        return Err(
            Diag::new(format!("no character has the number {text}"), Span::new(i, close + 1))
                .help("they go from 0 to 10ffff, without d800 to dfff, which UTF-16 uses in pairs: one `\\u{1f341}` here"),
        );
    };
    Ok((c, close + 1))
}

/// The text of a string from `i`, into `parts` (interpolations) and `bytes`
/// (literal text not yet in `parts`). With `quoted`, it ends at the closing
/// `"`, whose next position is returned, on this line or a later one;
/// without, it's one line of a `"""` text, read up to `end`, where `"` is a
/// character like any other.
#[allow(clippy::too_many_arguments)]
fn string_body(
    src: &str,
    b: &[u8],
    mut i: usize,
    end: usize,
    quoted: bool,
    start: usize,
    parts: &mut Vec<IPart>,
    bytes: &mut Vec<u8>,
) -> Result<usize, Diag> {
    let n = b.len();
    loop {
        if quoted && i >= end {
            return Err(unfinished(b, start));
        }
        if !quoted && i >= end {
            return Ok(i);
        }
        match b[i] {
            b'"' if quoted => return Ok(i + 1),
            // A line break is one byte, whatever the file's own are.
            b'\r' if quoted && b.get(i + 1) == Some(&b'\n') => i += 1,
            b'\\' => {
                let esc = if i + 1 < end { b[i + 1] } else { 0 };
                if esc == b'u' {
                    let (c, after) = by_number(b, i, end)?;
                    bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                    i = after;
                    continue;
                }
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
                            .help("valid escapes: \\n \\t \\r \\0 \\\\ \\\" \\{ \\}, and \\u{e9} for a character by its number"))
                    }
                };
                bytes.push(ch);
                i += 2;
            }
            b'{' => {
                // Find the matching `}` on this line (strings inside it may
                // hold their own `{...}`: `"{ages["Ana"]}"`).
                let open = i;
                let mut inside = 0;
                let close = skip_code(b, i + 1, n, &mut inside).filter(|&c| c <= end);
                if inside > MAX_INSIDE {
                    return Err(Diag::new(
                        format!("strings are inside one another more than {MAX_INSIDE} times here"),
                        Span::new(open, open + 1),
                    )
                    .help(
                        "store the inner text in a variable first, then use its name: `\"{name}\"`",
                    ));
                }
                let Some(close) = close else {
                    return Err(Diag::new(
                        "`{` in a string is never closed",
                        Span::new(open, open + 1),
                    )
                    .help("close it with `}`, or write `\\{` for a literal brace"));
                };
                let j = close - 1;
                let inner = lex_range(src, open + 1, j, false, &mut Vec::new())?;
                if inner.len() == 1 {
                    return Err(
                        Diag::new("empty `{}` in string", Span::new(open, j + 1)).help(
                            "put a value inside, like {name}, or write `\\{` for a literal brace",
                        ),
                    );
                }
                if !bytes.is_empty() {
                    parts.push(IPart::Lit(
                        String::from_utf8(std::mem::take(bytes)).expect("utf-8"),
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
}

/// The end of the line that `i` is on.
fn line_end(b: &[u8], i: usize) -> usize {
    let rest = b[i..].iter().position(|&c| c == b'\n');
    rest.map_or(b.len(), |p| i + p)
}

/// The text that starts at `start` is never closed, or only by a quote that
/// was meant to open another one.
fn unfinished(b: &[u8], start: usize) -> Diag {
    let q = b[start] as char;
    let mut end = line_end(b, start);
    if b[end - 1] == b'\r' {
        end -= 1;
    }
    Diag::new("unterminated string", Span::new(start, end)).help(format!(
        "close it with `{q}`: a text can go on over several lines, but this one has no `{q}` where it seems to end"
    ))
}

/// Does the line that `start` is on end as code does, `hello)`? Then the text
/// that starts there was meant to end there.
fn ends_as_code(b: &[u8], start: usize) -> bool {
    let line = b[start + 1..line_end(b, start)].trim_ascii_end();
    matches!(line.last(), Some(b')' | b',' | b'{' | b'[' | b']' | b'}'))
}

/// A text over several lines ends before `i`. Was the quote that ends it
/// meant to open the next text? `print("hello)` and then `print("bye")`: what
/// follows the text is `bye")`.
fn took_the_next(b: &[u8], i: usize, quote: u8) -> bool {
    let rest = b[i..line_end(b, i)].trim_ascii_end();
    let Some(&next) = rest.first() else {
        return false;
    };
    if next.is_ascii_alphanumeric() || next >= 128 || matches!(next, b'_' | b'"' | b'\'') {
        return true;
    }
    // Another quote on the line that has no pair, and isn't the start of
    // another text over several lines.
    let quotes = rest.iter().filter(|&&c| c == quote).count();
    let first = rest.trim_ascii_start()[0];
    quotes % 2 == 1 && rest.last() != Some(&quote) && !b"),.;:]}+=!?".contains(&first)
}

/// Where the text whose quote is at `start` ends, if it's closed on a later
/// line: for editors, whose code is often unfinished.
pub fn text_over_lines(b: &[u8], start: usize) -> Option<usize> {
    let quote = b[start];
    let mut i = start + 1;
    while i < b.len() && b[i] != quote {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    (i < b.len() && !took_the_next(b, i + 1, quote)).then_some(i + 1)
}

/// A string's token: plain text, or text with `{values}`.
fn string_tok(mut parts: Vec<IPart>, bytes: Vec<u8>) -> Tok {
    // Source is valid UTF-8 and it's only split at ASCII bytes.
    let lit = String::from_utf8(bytes).expect("utf-8 string literal");
    if parts.is_empty() {
        return Tok::Str(lit);
    }
    if !lit.is_empty() {
        parts.push(IPart::Lit(lit));
    }
    Tok::Interp(parts)
}

/// A text over several lines, from the `"""` at `start`:
///
/// ```text
/// let sql = """
///   select name
///   from cities
///   """
/// ```
///
/// The text starts on the line after the opening `"""` and ends with the
/// line before the closing one, which stands on a line of its own; the
/// closing `"""`'s indentation is removed from every line. `{values}` and
/// escapes work as in `"..."`, and `"` is a character like any other.
/// Gives the token and the position after the closing `"""`.
fn multiline(src: &str, b: &[u8], start: usize, n: usize) -> Result<(Tok, usize), Diag> {
    let line_end = |from: usize| {
        b[from..n]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(n, |p| from + p)
    };
    let never_closed = || {
        Diag::new(
            "this `\"\"\"` text is never closed",
            Span::new(start, start + 3),
        )
        .help("end it with `\"\"\"` on a line of its own")
    };

    // Nothing after the opening `"""` but blank space.
    let after = start + 3;
    let first_end = line_end(after);
    let rest = &src[after..first_end];
    if !rest.trim().is_empty() {
        let lead = rest.len() - rest.trim_start().len();
        return Err(Diag::new(
            "the text of a `\"\"\"` starts on the next line",
            Span::new(after + lead, first_end),
        )
        .help(
            "break the line after `\"\"\"`; for text on one line, write it between `\"` and `\"`",
        ));
    }
    if first_end >= n {
        return Err(never_closed());
    }

    // The lines of text, up to the one that starts with `"""`.
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut k = first_end + 1;
    let (close_line, close_at) = loop {
        let e = line_end(k);
        let text = &src[k..e];
        let lead = text.len() - text.trim_start().len();
        if text[lead..].starts_with("\"\"\"") {
            break (k, k + lead);
        }
        lines.push((k, e));
        if e >= n {
            return Err(never_closed());
        }
        k = e + 1;
    };

    // Each line without the closing `"""`'s indentation.
    let prefix = &b[close_line..close_at];
    let mut parts = Vec::new();
    let mut bytes = Vec::new();
    for (idx, &(from, mut to)) in lines.iter().enumerate() {
        if idx > 0 {
            bytes.push(b'\n');
        }
        if to > from && b[to - 1] == b'\r' {
            to -= 1;
        }
        let text = &src[from..to];
        if text.trim().is_empty() {
            continue;
        }
        if !b[from..to].starts_with(prefix) {
            let lead = text.len() - text.trim_start().len();
            let msg = if lead < prefix.len() {
                "this line is indented less than the closing `\"\"\"`"
            } else {
                "this line is indented with other characters than the closing `\"\"\"`"
            };
            return Err(Diag::new(msg, Span::new(from, from + lead.max(1))).help(
                "each line starts with the closing `\"\"\"`'s indentation, which is removed from it: move the line right, or the closing `\"\"\"` left (and use the same spaces or tabs)",
            ));
        }
        string_body(
            src,
            b,
            from + prefix.len(),
            to,
            false,
            start,
            &mut parts,
            &mut bytes,
        )?;
    }
    Ok((string_tok(parts, bytes), close_at + 3))
}

/// At the `"` of a string at `k`: the position after its closing `"`.
fn skip_str(b: &[u8], mut k: usize, n: usize, inside: &mut usize) -> Option<usize> {
    k += 1;
    while k < n && b[k] != b'\n' {
        match b[k] {
            b'\\' => k += 2,
            b'"' => return Some(k + 1),
            b'{' => {
                *inside += 1;
                if *inside > MAX_INSIDE {
                    return None;
                }
                k = skip_code(b, k + 1, n, inside)?;
                *inside -= 1;
            }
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
                | PlusWrap
                | MinusWrap
                | StarWrap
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
                | Amp
                | Pipe
                | Caret
                | Tilde
                | Shl
                | Shr
                | AmpAssign
                | PipeAssign
                | CaretAssign
                | ShlAssign
                | ShrAssign
                | Comma
                | LParen
                | LBracket
                | Coalesce
                | Elvis
                | DotDot
                | Ternary
        )
    }

    /// The word of a keyword that can also name a field, a method or a label
    /// (`type: String`, `event.type`): there it can't be read as anything
    /// else. Not `true`, `false` and `none`, which are values.
    pub fn as_name(&self) -> Option<&'static str> {
        use Tok::*;
        Some(match self {
            Fn => "fn",
            Extern => "extern",
            Import => "import",
            Let => "let",
            Var => "var",
            If => "if",
            Else => "else",
            While => "while",
            Return => "return",
            And => "and",
            Or => "or",
            Not => "not",
            Type => "type",
            Enum => "enum",
            For => "for",
            In => "in",
            Match => "match",
            Break => "break",
            Continue => "continue",
            Spawn => "spawn",
            _ => return Option::None,
        })
    }

    /// The operators of calculations and conditions: one at the end of a line
    /// needs parentheses around the calculation (`Token::split`).
    fn calculates(&self) -> bool {
        self.continues_line() && (matches!(self, Tok::Not | Tok::Tilde) || self.joins_values())
    }

    /// Operators written between two values.
    pub fn joins_values(&self) -> bool {
        use Tok::*;
        matches!(
            self,
            Plus | Minus
                | PlusWrap
                | MinusWrap
                | StarWrap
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
                | Amp
                | Pipe
                | Caret
                | Shl
                | Shr
                | Coalesce
                | Elvis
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
            At => "`@`".into(),
            Attr(name, _) => format!("attribute `#[{name}]`"),
            PlusWrap => "`+%`".into(),
            MinusWrap => "`-%`".into(),
            StarWrap => "`*%`".into(),
            Ternary => "`?`".into(),
            Bang => "`!`".into(),
            Coalesce => "`??`".into(),
            Elvis => "`?:`".into(),
            LParen => "`(`".into(),
            RParen => "`)`".into(),
            Comma => "`,`".into(),
            Colon => "`:`".into(),
            Arrow => "`->`".into(),
            FatArrow => "`=>`".into(),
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
            Amp => "`&`".into(),
            Pipe => "`|`".into(),
            Caret => "`^`".into(),
            Tilde => "`~`".into(),
            Shl => "`<<`".into(),
            Shr => "`>>`".into(),
            AmpAssign => "`&=`".into(),
            PipeAssign => "`|=`".into(),
            CaretAssign => "`^=`".into(),
            ShlAssign => "`<<=`".into(),
            ShrAssign => "`>>=`".into(),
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
    /// An operator of a calculation with a line break after it, outside `( )`
    /// and `[ ]`: the parser says where the parentheses go.
    pub split: bool,
}

/// Lexes a whole file whose spans start at `base` in the source map.
pub fn lex(src: &str, base: usize) -> Result<Vec<Token>, Diag> {
    let mut toks = lex_range(src, 0, src.len(), true, &mut Vec::new()).map_err(|mut d| {
        d.span = Span::new(d.span.start + base, d.span.end + base);
        d
    })?;
    shift(&mut toks, base);
    Ok(toks)
}

/// Lexes `src` and also gives where each comment is (`#`, `//` or `/* */`),
/// for `binx fmt`, which keeps them.
pub fn lex_with_comments(src: &str) -> Result<(Vec<Token>, Vec<Span>), Diag> {
    let mut comments = Vec::new();
    let toks = lex_range(src, 0, src.len(), true, &mut comments)?;
    Ok((toks, comments))
}

fn shift(toks: &mut [Token], base: usize) {
    for t in toks {
        t.span = Span::new(t.span.start + base, t.span.end + base);
        match &mut t.tok {
            Tok::Interp(parts) => {
                for p in parts {
                    if let IPart::Code(inner) = p {
                        shift(inner, base);
                    }
                }
            }
            Tok::Attr(_, inner) => shift(inner, base),
            _ => {}
        }
    }
}

/// Where the `(` at `open` is closed, passing over the texts in between.
fn closing(b: &[u8], open: usize) -> Option<usize> {
    let (mut depth, mut i) = (0, open);
    while i < b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Lexes `src[from..to]`; spans stay relative to the whole source.
/// `top` is false for the code inside a string's `{...}`.
fn lex_range(
    src: &str,
    from: usize,
    to: usize,
    top: bool,
    comments: &mut Vec<Span>,
) -> Result<Vec<Token>, Diag> {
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
            // Comments: `# ...` and `// ...` to the end of the line, `/* ... */`
            // anywhere (not nested, as in C, PHP and JavaScript).
            // `#[...]` is kept for attributes (as in PHP 8 and Rust), so it
            // can never quietly be a comment.
            b'#' if i + 1 < n && b[i + 1] == b'[' => {
                // An attribute: `#[Name]`, one token, so the formatter keeps
                // it exactly as written.
                let mut j = i + 2;
                while j < n && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'_' | b'.')) {
                    j += 1;
                }
                // `#[Tag(...)]` changes nothing in the program: checked here,
                // then kept as a comment, so it can mark any line and
                // `binx fmt` keeps it as written (see tags.rs).
                let word = &src[i + 2..j];
                if word.eq_ignore_ascii_case("tag") {
                    if word != "Tag" {
                        return Err(Diag::new(
                            format!("BinX has no attribute `#[{word}]`"),
                            Span::new(i, j),
                        )
                        .help("write it `#[Tag(...)]`, like `#[Tag(sql)]`"));
                    }
                    let (_, end) = crate::tags::parse(src, i)?;
                    let in_brackets = matches!(open.last(), Some(b'(' | b'['));
                    crate::tags::check_place(src, i, end, in_brackets)?;
                    comments.push(Span::new(i, end));
                    i = end;
                    continue;
                }
                let name = src[i + 2..j].to_string();
                // `#[Model(table: "orders")]`: its values, as in a call.
                let mut values = Vec::new();
                if j > i + 2 && j < n && b[j] == b'(' {
                    let Some(end) = closing(b, j) else {
                        return Err(Diag::new(
                            format!("the `(` of `#[{name}(` is never closed"),
                            Span::new(j, j + 1),
                        )
                        .help(format!("close it before the `]`: `#[{name}(...)]`")));
                    };
                    values = lex_range(src, j, end + 1, false, comments)?;
                    j = end + 1;
                }
                if j == i + 2 || j >= n || b[j] != b']' {
                    return Err(Diag::new(
                        "an attribute is written `#[Name]`",
                        Span::new(i, j.max(i + 2)),
                    )
                    .help(
                        "like `#[Sensitive]` on the line above a field; for a comment, write `//`",
                    ));
                }
                out.push(Token {
                    tok: Tok::Attr(name, values),
                    span: Span::new(i, j + 1),
                    split: false,
                });
                i = j + 1;
                continue;
            }
            b'#' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
                comments.push(Span::new(start, i));
            }
            b'/' if i + 1 < n && b[i + 1] == b'/' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
                comments.push(Span::new(start, i));
            }
            b'/' if i + 1 < n && b[i + 1] == b'*' => {
                let Some(len) = src[i + 2..n].find("*/") else {
                    return Err(Diag::new(
                        "this `/*` comment is never closed",
                        Span::new(i, i + 2),
                    )
                    .help("end it with `*/`"));
                };
                i += 2 + len + 2;
                comments.push(Span::new(start, i));
                // A comment over several lines ends a statement as a line break
                // does (as in Go): `x = 1 /* ... */ y = 2` on two lines is two
                // statements.
                if src[start..i].contains('\n') && !matches!(open.last(), Some(b'(' | b'[')) {
                    let skip = match out.last_mut() {
                        None => true,
                        Some(t) => {
                            t.split |= t.tok.calculates();
                            t.tok == Tok::Newline || t.tok.continues_line()
                        }
                    };
                    if !skip {
                        out.push(Token {
                            tok: Tok::Newline,
                            span: Span::new(start, start + 1),
                            split: false,
                        });
                    }
                }
            }
            b'\n' => {
                i += 1;
                if matches!(open.last(), Some(b'(' | b'[')) {
                    continue;
                }
                let skip = match out.last_mut() {
                    None => true,
                    Some(t) => {
                        t.split |= t.tok.calculates();
                        // To the start of the next line with code: what
                        // begins right where it ends isn't indented.
                        if t.tok == Tok::Newline {
                            t.span.end = i;
                        }
                        t.tok == Tok::Newline || t.tok.continues_line()
                    }
                };
                if !skip {
                    out.push(Token {
                        tok: Tok::Newline,
                        span: Span::new(start, start + 1),
                        split: false,
                    });
                }
            }
            // Hexadecimal and binary: 0xFF, 0b1010, with `_` allowed between digits.
            b'0' if i + 1 < n && matches!(b[i + 1], b'x' | b'X' | b'b' | b'B') => {
                let hex = matches!(b[i + 1], b'x' | b'X');
                let (base, name) = if hex {
                    (16u64, "hexadecimal")
                } else {
                    (2, "binary")
                };
                i += 2;
                let mut v: u64 = 0;
                let mut digits = 0;
                let mut too_big = false;
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    if b[i] != b'_' {
                        let d = (b[i] as char).to_digit(base as u32);
                        let Some(d) = d else {
                            let ch = b[i] as char;
                            return Err(Diag::new(
                                format!("`{ch}` is not a {name} digit"),
                                Span::new(i, i + 1),
                            )
                            .help(if hex {
                                "hexadecimal numbers use 0-9 and A-F, like 0xFF or 0x4002_0014"
                            } else {
                                "binary numbers use only 0 and 1, like 0b1010"
                            }));
                        };
                        match v.checked_mul(base).and_then(|v| v.checked_add(d as u64)) {
                            Some(nv) => v = nv,
                            None => too_big = true,
                        }
                        digits += 1;
                    }
                    i += 1;
                }
                if digits == 0 {
                    return Err(Diag::new(
                        format!("a {name} number needs at least one digit"),
                        Span::new(start, i),
                    )
                    .help(if hex {
                        "for example 0xFF"
                    } else {
                        "for example 0b1010"
                    }));
                }
                if too_big || v > i64::MAX as u64 {
                    return Err(Diag::new("number is too large for Int", Span::new(start, i))
                        .help("the largest Int is 0x7FFF_FFFF_FFFF_FFFF; for the top bit alone, write `1 << 63`"));
                }
                out.push(Token {
                    tok: Tok::Int(v),
                    span: Span::new(start, i),
                    split: false,
                });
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
                        split: false,
                    });
                    continue;
                }
                if too_big || v > (i64::MAX as u64) + 1 {
                    // Fine as a Decimal (up to 38 digits); the checker reports
                    // it if it's used as an Int.
                    out.push(Token {
                        tok: Tok::BigInt,
                        span: Span::new(start, i),
                        split: false,
                    });
                    continue;
                }
                out.push(Token {
                    tok: Tok::Int(v),
                    span: Span::new(start, i),
                    split: false,
                });
            }
            b'"' if i + 2 < n && b[i + 1] == b'"' && b[i + 2] == b'"' => {
                // A text over several lines.
                let (tok, end) = multiline(src, b, start, n)?;
                out.push(Token {
                    tok,
                    span: Span::new(start, end),
                    split: false,
                });
                i = end;
            }
            b'"' => {
                let mut parts: Vec<IPart> = Vec::new();
                let mut bytes: Vec<u8> = Vec::new();
                // Only the text itself is looked at: a line can hold many.
                let over_lines = |to: usize| b[start..to].contains(&b'\n');
                i = string_body(src, b, i + 1, n, true, start, &mut parts, &mut bytes)
                    .and_then(|i| match over_lines(i) && took_the_next(b, i, c) {
                        true => Err(unfinished(b, start)),
                        false => Ok(i),
                    })
                    // A mistake on a later line of a text that seems to end
                    // on its first one: it's code, not text.
                    .map_err(
                        |d| match over_lines(d.span.start) && ends_as_code(b, start) {
                            true => unfinished(b, start),
                            false => d,
                        },
                    )?;
                out.push(Token {
                    tok: string_tok(parts, bytes),
                    span: Span::new(start, i),
                    split: false,
                });
            }
            b'\'' => {
                // A literal string, as in PHP: no interpolation, and the only
                // escapes are \' and \\. Handy for JSON: '{"name": "Ana"}'.
                i += 1;
                let mut bytes: Vec<u8> = Vec::new();
                loop {
                    if i >= n {
                        return Err(unfinished(b, start));
                    }
                    match b[i] {
                        b'\'' => {
                            i += 1;
                            if b[start..i].contains(&b'\n') && took_the_next(b, i, c) {
                                return Err(unfinished(b, start));
                            }
                            break;
                        }
                        b'\r' if b.get(i + 1) == Some(&b'\n') => i += 1,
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
                    split: false,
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
                // After a dot only a name can come: `event.type`, `m.match(s)`.
                let after_dot = matches!(out.last(), Some(t) if t.tok == Tok::Dot);
                let tok = if after_dot && tok.as_name().is_some() {
                    Tok::Ident(word.to_string())
                } else {
                    tok
                };
                out.push(Token {
                    tok,
                    span: Span::new(start, i),
                    split: false,
                });
            }
            _ => {
                // Operators are ASCII: compare bytes, so a following `é`
                // (two bytes) is never cut in half.
                let ascii = |len: usize| {
                    if i + len <= n && b[i..i + len].is_ascii() {
                        &src[i..i + len]
                    } else {
                        ""
                    }
                };
                let (two, three) = (ascii(2), ascii(3));
                // `=>` and `=<`: `>=` and `<=` with the signs swapped, or PHP's
                // `=>` for arrays and `match`.
                if two == "=<" {
                    return Err(Diag::new("BinX has no `=<`", Span::new(i, i + 2))
                        .help("to compare, the `<` comes first: `if age <= 18 {`"));
                }
                if two == "&&" || two == "||" {
                    let word = if two == "&&" { "and" } else { "or" };
                    return Err(Diag::new(format!("unexpected `{two}`"), Span::new(i, i + 2))
                        .help(format!("BinX writes `{word}`: `if a {word} b {{`. A single `{}` is the bit operator.", &two[..1])));
                }
                let (tok, len) = match three {
                    "<<=" => (Tok::ShlAssign, 3),
                    ">>=" => (Tok::ShrAssign, 3),
                    _ => match two {
                        "<<" => (Tok::Shl, 2),
                        ">>" => (Tok::Shr, 2),
                        "&=" => (Tok::AmpAssign, 2),
                        "|=" => (Tok::PipeAssign, 2),
                        "^=" => (Tok::CaretAssign, 2),
                        "->" => (Tok::Arrow, 2),
                        // A closure's body: `fn(x) => x * 2`. Anywhere else
                        // the parser explains (`>=`, a map, a match case).
                        "=>" => (Tok::FatArrow, 2),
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
                        "+%" => (Tok::PlusWrap, 2),
                        "-%" => (Tok::MinusWrap, 2),
                        "*%" => (Tok::StarWrap, 2),
                        "?:" => (Tok::Elvis, 2),
                        _ => match c {
                            b'(' => (Tok::LParen, 1),
                            b'[' => (Tok::LBracket, 1),
                            b']' => (Tok::RBracket, 1),
                            b'{' => (Tok::LBrace, 1),
                            b'}' => (Tok::RBrace, 1),
                            b'.' => (Tok::Dot, 1),
                            b'?' if i > 0 && matches!(b[i - 1], b' ' | b'\t' | b'\n' | b'\r') => {
                                (Tok::Ternary, 1)
                            }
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
                            b'&' => (Tok::Amp, 1),
                            b'|' => (Tok::Pipe, 1),
                            b'^' => (Tok::Caret, 1),
                            b'~' => (Tok::Tilde, 1),
                            b'@' => (Tok::At, 1),
                            _ => {
                                let ch = src[i..].chars().next().unwrap();
                                let unseen = match ch {
                                    '\u{feff}' => Some("a byte order mark"),
                                    '\u{a0}' | '\u{202f}' | '\u{2007}' => Some("a no-break space"),
                                    '\u{200b}'..='\u{200f}' | '\u{2060}' => {
                                        Some("an invisible character")
                                    }
                                    _ => None,
                                };
                                let mut d = Diag::new(
                                    match unseen {
                                        Some(what) => {
                                            format!("{what} (U+{:04X}) is in the code", ch as u32)
                                        }
                                        None => format!("unexpected character `{ch}`"),
                                    },
                                    Span::new(i, i + ch.len_utf8()),
                                );
                                if unseen.is_some() {
                                    d = d.help("it can't be seen, and often comes with text that was copied: delete it, or write this line again (an editor saves a file without a byte order mark as \"UTF-8\")");
                                } else if ch == '$' {
                                    d = d.help(
                                        "BinX variables have no `$`: write `name`, not `$name`",
                                    );
                                } else if ch == ';' {
                                    d = d.help("BinX needs no semicolons: each statement ends at the end of the line");
                                } else {
                                    d = d.help("this character isn't part of BinX code: it can only appear inside a string or a comment");
                                }
                                return Err(d);
                            }
                        },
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
                // A short `if` split over lines, with `?` and `:` leading
                // the next lines, is one statement: neither can start one.
                // Nor can `.`: a line starting with `.name` continues a
                // chain (`queue.job(...)` then `.delay(1000)` below it).
                if matches!(tok, Tok::Ternary | Tok::Colon | Tok::Dot)
                    && out.last().is_some_and(|t| t.tok == Tok::Newline)
                {
                    out.pop();
                }
                out.push(Token {
                    tok,
                    span: Span::new(i, i + len),
                    split: false,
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
            split: false,
        });
    }
    out.push(Token {
        tok: Tok::Eof,
        span: Span::new(n, n),
        split: false,
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{lex, Tok};

    /// Every token names itself in error messages ("expected `)`, found ...").
    #[test]
    fn every_token_describes_itself() {
        let src = "fn extern import let var if else while return true false and or not type for in match none break continue spawn [ ] { } . .. ? ?? ( ) , : -> + - * / % == != < <= > >= = += -= *= /= %= & | ^ ~ << >> &= |= ^= <<= >>= ++ -- name 42 99999999999999999999 1.5 \"s\" \"a{1}\"";
        let names: Vec<String> = lex(src, 0)
            .unwrap()
            .iter()
            .map(|t| t.tok.describe())
            .collect();
        assert_eq!(
            names.join(" "),
            "`fn` `extern` `import` `let` `var` `if` `else` `while` `return` `true` `false` `and` `or` `not` `type` `for` `in` `match` `none` `break` `continue` `spawn` `[` `]` `{` `}` `.` `..` `?` `??` `(` `)` `,` `:` `->` `+` `-` `*` `/` `%` `==` `!=` `<` `<=` `>` `>=` `=` `+=` `-=` `*=` `/=` `%=` `&` `|` `^` `~` `<<` `>>` `&=` `|=` `^=` `<<=` `>>=` `++` `--` `name` number `42` number number `1.5` string string end of line end of file"
        );
    }

    /// A line that starts with `.` continues the one before (a chain); one
    /// that starts with `..` doesn't.
    #[test]
    fn dot_lines_continue_a_chain() {
        let toks = lex("a\n  .b()\n\n  // note\n  .c\nd\n..e", 0).unwrap();
        let v: Vec<String> = toks.iter().map(|t| t.tok.describe()).collect();
        assert_eq!(
            v.join(" "),
            "`a` `.` `b` `(` `)` `.` `c` end of line `d` end of line `..` `e` end of line end of file"
        );
    }

    /// `"""` text: lines without the closing indentation, joined with LF,
    /// with values; `"` is an ordinary character in it.
    #[test]
    fn triple_quoted_text() {
        let toks = lex(
            "x = \"\"\"\n    a \"b\"\r\n\n      c {1}\n    \"\"\".len()",
            0,
        )
        .unwrap();
        match &toks[2].tok {
            Tok::Interp(parts) => {
                assert_eq!(parts[0], super::IPart::Lit("a \"b\"\n\n  c ".into()));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(toks[3].tok, Tok::Dot);
    }

    /// A `?` with a space before it is the short `if`; one stuck to a value
    /// is the error operator. A short `if` may continue on lines that start
    /// with `?` or `:`.
    #[test]
    fn short_if_question_marks() {
        let toks = lex("a? b ? c : d\nx\n  ? y\n  : z", 0).unwrap();
        let v: Vec<&Tok> = toks.iter().map(|t| &t.tok).collect();
        assert_eq!(v[1], &Tok::Question);
        assert_eq!(v[3], &Tok::Ternary);
        assert_eq!(v[5], &Tok::Colon);
        // `x ? y : z` over three lines: no line ends inside it.
        assert_eq!(v[7], &Tok::Newline);
        assert_eq!(
            v[8..13],
            [
                &Tok::Ident("x".into()),
                &Tok::Ternary,
                &Tok::Ident("y".into()),
                &Tok::Colon,
                &Tok::Ident("z".into())
            ]
        );
        // A line that ends with the short `if`'s `?` continues too.
        let toks = lex("x ?\n y : z", 0).unwrap();
        assert!(!toks[..4].iter().any(|t| t.tok == Tok::Newline));
    }

    /// `?:` is one token, written with or without spaces, and a line that
    /// ends with it continues on the next.
    #[test]
    fn elvis_token() {
        for src in ["a ?: b", "a?:b", "a ?:\n b"] {
            let toks = lex(src, 0).unwrap();
            let v: Vec<&Tok> = toks.iter().map(|t| &t.tok).collect();
            assert_eq!(
                v[..3],
                [
                    &Tok::Ident("a".into()),
                    &Tok::Elvis,
                    &Tok::Ident("b".into())
                ],
                "{src}"
            );
        }
    }

    /// Hex and binary numbers become plain Ints.
    #[test]
    fn hex_and_binary_numbers() {
        let toks = lex("0xFF 0b1010 0x4002_0014 0B11", 0).unwrap();
        let v: Vec<String> = toks.iter().map(|t| t.tok.describe()).collect();
        assert_eq!(
            v[..4],
            [
                "number `255`",
                "number `10`",
                "number `1073872916`",
                "number `3`"
            ]
        );
    }

    /// An operator next to a character of several bytes doesn't cut it.
    #[test]
    fn operators_next_to_multibyte_characters() {
        for src in ["(é", "x <é", "a <<é", "\"é\".len()", "~é"] {
            let _ = lex(src, 0);
        }
    }
}

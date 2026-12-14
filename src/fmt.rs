//! `binx fmt`: the code formatter.
//!
//! It works on tokens, line by line, so it keeps your line breaks, comments
//! and (single) blank lines, and only normalizes:
//! - indentation: 2 spaces per block (`fn`, `type`, `if`, `while`, `for`,
//!   `match` and match arms), `else` and `end` lined up with their opener,
//!   and continuation lines of a long statement one level deeper;
//! - spacing: one space around operators and after commas and colons; none
//!   inside brackets, before `(` of a call, around `.` and `..`, after a
//!   unary `-`, or before `?`, `++` and `--`;
//! - blank lines: at most one in a row, none at the start or end;
//! - trailing whitespace, and exactly one newline at the end of the file.
//!
//! Safety net: the result must lex to exactly the same tokens as the input,
//! or nothing is changed and an internal error is reported.

use crate::diag::{Diag, Span};
use crate::lexer::{lex, Tok, Token};

const INDENT: &str = "  ";

struct Frame {
    /// Indentation level of the match arms.
    arm: i32,
    /// The current arm's body is on its own lines (`pattern ->` then lines).
    body_open: bool,
}

/// Formats BinX source. Code that doesn't parse is refused (with the
/// parser's error), so formatting never rearranges a half-written program.
pub fn format(src: &str) -> Result<String, Diag> {
    let toks = lex(src, 0)?;
    // Syntax only: the standard library's `extern fn` is allowed too.
    crate::parser::parse(toks.clone(), 0, "", true)?;
    let out = format_tokens(src, &toks)?;
    // The safety net: same tokens, in the same order.
    let again = lex(&out, 0).map_err(|_| internal())?;
    if signature(src, &toks) != signature(&out, &again) {
        return Err(internal());
    }
    Ok(out)
}

fn internal() -> Diag {
    Diag::new(
        "the formatter would have changed what this code means; nothing was changed",
        Span::new(0, 0),
    )
    .help("this is a bug in `binx fmt`: please report it with this file")
}

/// Tokens as comparable text: kinds and literal text, without positions.
/// A run of line ends counts as one (blank lines don't change meaning).
fn signature(src: &str, toks: &[Token]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in toks {
        let s = match &t.tok {
            Tok::Interp(_) => format!("interp {}", &src[t.span.start..t.span.end]),
            Tok::Newline if out.last().is_none_or(|l| l == "Newline") => continue,
            other => format!("{other:?}"),
        };
        out.push(s);
    }
    out
}

fn line_starts(src: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(src.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

fn line_of(starts: &[usize], off: usize) -> usize {
    starts.partition_point(|&s| s <= off) - 1
}

fn format_tokens(src: &str, toks: &[Token]) -> Result<String, Diag> {
    let starts = line_starts(src);
    let nlines = starts.len();
    // Code tokens per line, and whether each line starts a new statement.
    let mut lines: Vec<Vec<&Token>> = vec![Vec::new(); nlines];
    let mut new_stmt = vec![true; nlines];
    let mut saw_newline = true;
    let mut last_line = usize::MAX;
    for t in toks {
        match t.tok {
            Tok::Newline => saw_newline = true,
            Tok::Eof => {}
            _ => {
                let l = line_of(&starts, t.span.start);
                if line_of(&starts, t.span.end.saturating_sub(1).max(t.span.start)) != l {
                    return Err(Diag::new(
                        "can't format a token that spans several lines",
                        t.span,
                    ));
                }
                if l != last_line {
                    new_stmt[l] = saw_newline;
                    saw_newline = false;
                    last_line = l;
                }
                lines[l].push(t);
            }
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut level: i32 = 0;
    let mut stmt_level: i32 = 0;
    let mut frames: Vec<Frame> = Vec::new();
    let mut pending_blank = false;

    for (i, toks) in lines.iter().enumerate() {
        let start = starts[i];
        let end = starts.get(i + 1).map_or(src.len(), |e| e - 1);
        let text = &src[start..end];
        let code_end = toks.last().map_or(start, |t| t.span.end);
        let comment = src[code_end..end]
            .find('#')
            .map(|p| (code_end + p, src[code_end + p..end].trim_end()));

        if toks.is_empty() {
            match comment {
                None => {
                    if text.trim().is_empty() {
                        pending_blank = !out.is_empty();
                    }
                }
                Some((_, c)) => {
                    flush_blank(&mut out, &mut pending_blank);
                    out.push(format!("{}{c}", indent(level)));
                }
            }
            continue;
        }

        let first = &toks[0].tok;
        let mut arm_line = false;
        let this_indent = if !new_stmt[i] {
            // A long statement continued on this line.
            if matches!(first, Tok::RParen | Tok::RBracket | Tok::RBrace) {
                stmt_level
            } else {
                stmt_level + 1
            }
        } else {
            if let Some(f) = frames.last_mut() {
                let inside = level == f.arm || (f.body_open && level == f.arm + 1);
                if inside && is_arm(toks) {
                    if f.body_open {
                        level -= 1;
                        f.body_open = false;
                    }
                    arm_line = true;
                }
            }
            let ind = match first {
                Tok::End => {
                    let closes_match = frames
                        .last()
                        .is_some_and(|f| level == f.arm + i32::from(f.body_open) && !arm_line);
                    if closes_match {
                        let f = frames.pop().unwrap();
                        level = f.arm - 1;
                    } else {
                        level -= 1;
                    }
                    level
                }
                Tok::Else => level - 1,
                _ => level,
            };
            stmt_level = ind;
            ind
        };

        // Blocks opened (and closed) on this line.
        let extern_line = matches!(first, Tok::Extern);
        for (k, t) in toks.iter().enumerate() {
            let prev = k.checked_sub(1).map(|p| &toks[p].tok);
            match &t.tok {
                Tok::Fn
                    if !extern_line
                        && matches!(toks.get(k + 1).map(|t| &t.tok), Some(Tok::Ident(_))) =>
                {
                    level += 1
                }
                Tok::Type if k == 0 => level += 1,
                Tok::If if !matches!(prev, Some(Tok::Else)) => level += 1,
                Tok::While | Tok::For => level += 1,
                Tok::Match => {
                    level += 1;
                    frames.push(Frame {
                        arm: level,
                        body_open: false,
                    });
                }
                Tok::End if k > 0 => level -= 1,
                _ => {}
            }
        }
        if arm_line && matches!(toks.last().map(|t| &t.tok), Some(Tok::Arrow)) {
            level += 1;
            if let Some(f) = frames.last_mut() {
                f.body_open = true;
            }
        }
        level = level.max(0);

        let mut line = indent(this_indent.max(0));
        line.push_str(&join(src, toks));
        if let Some((pos, c)) = comment {
            // Keep the author's gap before a trailing comment (comments are
            // often lined up in a column), but at least one space.
            let gap = src[code_end..pos].len().max(1);
            line.push_str(&" ".repeat(gap));
            line.push_str(c);
        }
        flush_blank(&mut out, &mut pending_blank);
        out.push(line);
    }
    let mut s = out.join("\n");
    s.push('\n');
    Ok(s)
}

fn flush_blank(out: &mut Vec<String>, pending: &mut bool) {
    if *pending && !out.is_empty() {
        out.push(String::new());
    }
    *pending = false;
}

fn indent(level: i32) -> String {
    INDENT.repeat(level.max(0) as usize)
}

/// Is this line a `match` arm: a pattern, then `->`?
fn is_arm(toks: &[&Token]) -> bool {
    let t: Vec<&Tok> = toks.iter().map(|t| &t.tok).collect();
    let after = match t.as_slice() {
        [Tok::Int(_) | Tok::Str(_) | Tok::Interp(_) | Tok::True | Tok::False | Tok::None, ..] => 1,
        [Tok::Minus, Tok::Int(_), ..] => 2,
        [Tok::Ident(n), Tok::LParen, Tok::Ident(_), Tok::RParen, ..] if n == "some" => 4,
        [Tok::Ident(n), ..] if n == "_" => 1,
        _ => return false,
    };
    matches!(t.get(after), Some(Tok::Arrow))
}

/// Ends a value: a following `-` is binary, and `(`/`[` is a call/index.
fn ends_value(t: &Tok) -> bool {
    matches!(
        t,
        Tok::Int(_)
            | Tok::BigInt
            | Tok::Float(_)
            | Tok::Str(_)
            | Tok::Interp(_)
            | Tok::Ident(_)
            | Tok::RParen
            | Tok::RBracket
            | Tok::RBrace
            | Tok::True
            | Tok::False
            | Tok::None
            | Tok::Question
    )
}

/// The tokens of one line, spaced the standard way.
fn join(src: &str, toks: &[&Token]) -> String {
    let mut s = String::new();
    for (k, t) in toks.iter().enumerate() {
        if k > 0 {
            let prev = &toks[k - 1].tok;
            let before = k.checked_sub(2).map(|p| &toks[p].tok);
            if space_between(before, prev, &t.tok) {
                s.push(' ');
            }
        }
        s.push_str(&src[t.span.start..t.span.end]);
    }
    s
}

fn space_between(before: Option<&Tok>, prev: &Tok, cur: &Tok) -> bool {
    use Tok::*;
    if matches!(
        cur,
        RParen
            | RBracket
            | RBrace
            | Comma
            | Dot
            | Colon
            | Question
            | PlusPlus
            | MinusMinus
            | DotDot
    ) {
        return false;
    }
    if matches!(prev, LParen | LBracket | LBrace | Dot | DotDot) {
        return false;
    }
    // A unary minus sticks to its operand: `-1`, `f(-x)`, `a * -b`.
    if *prev == Minus && !before.is_some_and(ends_value) {
        return false;
    }
    match cur {
        LParen => !matches!(prev, Ident(_) | RParen | RBracket | Fn),
        LBracket => !matches!(prev, Ident(_) | RParen | RBracket),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::format;

    fn f(s: &str) -> String {
        format(s).unwrap()
    }

    #[test]
    fn spacing_and_indent() {
        let src = "fn  add( a:Int,b : Int )->Int\n      a+b*-1\nend\n\n\n\nfn main()\nlet xs=[1,2,3]\nprint( add(xs[0],xs.len()))\nfor i in 0 .. 10\nprint(i)\nend\nend";
        assert_eq!(
            f(src),
            "fn add(a: Int, b: Int) -> Int\n  a + b * -1\nend\n\nfn main()\n  let xs = [1, 2, 3]\n  print(add(xs[0], xs.len()))\n  for i in 0..10\n    print(i)\n  end\nend\n"
        );
    }

    #[test]
    fn match_arms_and_else() {
        let src = "fn g(x: Int?) -> Int\nmatch x\nsome(v) ->\nif v > 0\nreturn v\nelse if v < 0\nreturn -v\nelse\nreturn 0\nend\nnone -> 0\nend\nend\n";
        assert_eq!(
            f(src),
            "fn g(x: Int?) -> Int\n  match x\n    some(v) ->\n      if v > 0\n        return v\n      else if v < 0\n        return -v\n      else\n        return 0\n      end\n    none -> 0\n  end\nend\n"
        );
    }

    #[test]
    fn comments_and_continuations() {
        let src = "# top\nfn main()   # entry\n    # inside\n  let t = 1 +\n  2\n  var i = 0\n  i ++\nend\n";
        assert_eq!(f(src), "# top\nfn main()   # entry\n  # inside\n  let t = 1 +\n    2\n  var i = 0\n  i++\nend\n");
    }

    #[test]
    fn float_literals() {
        // Kept as written; a `-` after a Float is binary.
        let src = "fn main()\nlet x = 1.0-2.5e3*1_000.25\nprint((1.0 -x)*-0.5, 2E-3)\nend\n";
        assert_eq!(
            f(src),
            "fn main()\n  let x = 1.0 - 2.5e3 * 1_000.25\n  print((1.0 - x) * -0.5, 2E-3)\nend\n"
        );
    }

    #[test]
    fn idempotent() {
        let src = "type User\nname: String\nend\nfn main()\nlet u = User(name: \"a {1 + 2}\")\nlet f: fn(Int) -> Int = h\nend\n";
        let once = f(src);
        assert_eq!(f(&once), once);
    }
}

//! `binx fmt`: the code formatter.
//!
//! It works on tokens, line by line, so it keeps your line breaks, comments
//! and (single) blank lines, and only normalizes:
//! - indentation: 2 spaces per open `{` (blocks, and Maps written over
//!   several lines), and per `(` or `[` left open at the end of a line; a
//!   closing bracket lined up with the line that opened it, and continuation
//!   lines of a long statement one level deeper;
//! - spacing: one space around operators and after commas and colons; none
//!   inside brackets, before `(` of a call, around `.` and `..`, after a
//!   unary `-`, or before `?`, `++` and `--`;
//! - blank lines: at most one in a row, none at the start or end;
//! - trailing whitespace, and exactly one newline at the end of the file.
//!
//! Comments (`#`, `//` and `/* */`) stay where they are: the lines inside a
//! `/* */` over several lines are kept exactly as written.
//!
//! Safety net: the result must lex to exactly the same tokens and the same
//! comments as the input, or nothing is changed and an internal error is
//! reported.

use std::collections::HashSet;

use crate::diag::{Diag, Span};
use crate::lexer::{lex, lex_with_comments, Tok, Token};

const INDENT: &str = "  ";

/// Formats BinX source. Code that doesn't parse is refused (with the
/// parser's error), so formatting never rearranges a half-written program.
pub fn format(src: &str) -> Result<String, Diag> {
    let toks = lex_names(src)?;
    // Syntax only: the standard library's `extern fn` is allowed too.
    let parse = |toks: &[Token]| crate::parser::parse(toks.to_vec(), 0, "", true).map(|(m, _)| m);
    let low = parse(&toks)?.low_braces;
    // A `{` or `else` on a line of its own moves up to the line before:
    // `if x > 3 {` and `} else {`, the one BinX style.
    let joined = join_braces(src, &toks, &low);
    let (joined, joined_toks) = match lex_names(&joined) {
        Ok(t) if parse(&t).is_ok() => (joined, t),
        _ => (src.to_string(), toks.clone()),
    };
    // A type's fields and an enum's cases go one per line, without commas.
    let spread = spread_types(&joined, &joined_toks);
    let (from, from_toks) = match lex_names(&spread) {
        Ok(t) if parse(&t).is_ok() => (spread.as_str(), t),
        _ => (joined.as_str(), joined_toks),
    };
    let (_, from_comments) = lex_with_comments(from)?;
    let out = format_tokens(from, &from_toks, &from_comments)?;
    // The safety net: same tokens, in the same order, and the same comments.
    let again = lex_names(&out).map_err(|_| internal())?;
    let (_, out_comments) = lex_with_comments(&out).map_err(|_| internal())?;
    let (_, src_comments) = lex_with_comments(src)?;
    // A block's `{` that a comment keeps on its own line.
    let out_low = parse(&again).map_err(|_| internal())?.low_braces;
    if signature(src, &toks, &low) != signature(&out, &again, &out_low)
        || comment_texts(src, &src_comments) != comment_texts(&out, &out_comments)
    {
        return Err(internal());
    }
    Ok(out)
}

/// The tokens, with each keyword that names a field, a method or a label
/// (`type: String`, `fn match(self)`) as the name it is, so it's spaced and
/// laid out like one.
fn lex_names(src: &str) -> Result<Vec<Token>, Diag> {
    let mut toks = lex(src, 0)?;
    for k in 0..toks.len().saturating_sub(1) {
        let Some(word) = toks[k].tok.as_name() else {
            continue;
        };
        let names = match (k.checked_sub(1).map(|p| &toks[p].tok), &toks[k + 1].tok) {
            (Some(Tok::Fn), Tok::LParen) => true,
            (Some(Tok::LParen | Tok::Comma | Tok::LBrace | Tok::Newline), Tok::Colon) => true,
            _ => false,
        };
        if names {
            toks[k].tok = Tok::Ident(word.to_string());
        }
    }
    Ok(toks)
}

/// Each comment's text, without the spaces that end its lines (the
/// formatter removes trailing spaces everywhere).
fn comment_texts(src: &str, comments: &[Span]) -> Vec<String> {
    comments
        .iter()
        .map(|c| {
            src[c.start..c.end]
                .lines()
                .map(str::trim_end)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

fn internal() -> Diag {
    Diag::new(
        "the formatter would have changed what this code means; nothing was changed",
        Span::new(0, 0),
    )
    .help("this is a bug in `binx fmt`: please report it with this file")
}

/// `src` with each block's `{`, and each `else`, that starts a line moved up
/// to the end of the line before (when nothing but blank space is between).
/// `low` says which `{` are a block's: a Map can start a line too, after
/// `let n = load() catch 0` for example.
fn join_braces(src: &str, toks: &[Token], low: &[usize]) -> String {
    let mut out = String::with_capacity(src.len());
    let mut from = 0;
    let mut prev: Option<&Tok> = None;
    for (k, t) in toks.iter().enumerate() {
        if t.tok == Tok::Newline {
            continue;
        }
        let starts_line = k > 0 && toks[k - 1].tok == Tok::Newline;
        let moves = starts_line
            && match &t.tok {
                Tok::LBrace => low.binary_search(&t.span.start).is_ok(),
                Tok::Else => prev == Some(&Tok::RBrace),
                _ => false,
            };
        if moves {
            // The previous real token ends where the gap starts.
            let end = toks[..k]
                .iter()
                .rev()
                .find(|p| p.tok != Tok::Newline)
                .map_or(0, |p| p.span.end);
            if src[end..t.span.start].trim().is_empty() {
                out.push_str(&src[from..end]);
                out.push(' ');
                from = t.span.start;
            }
        }
        prev = Some(&t.tok);
    }
    out.push_str(&src[from..]);
    out
}

/// Tokens as comparable text: kinds and literal text, without positions.
/// A run of line ends counts as one (blank lines don't change meaning), and
/// so does a line end before `else` or a block's `{` (`binx fmt` moves those
/// up).
fn signature(src: &str, toks: &[Token], low: &[usize]) -> Vec<String> {
    let body = type_bodies(toks);
    let is_line_end = |k: usize| toks[k].tok == Tok::Newline || body.commas.contains(&k);
    let mut out: Vec<String> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let next = toks.get(k + 1).map(|n| &n.tok);
        // The next token that isn't a line end, for a type's closing brace.
        let next_real = (k + 1..toks.len()).find(|&j| !is_line_end(j));
        let s = match &t.tok {
            _ if is_line_end(k) && out.last().is_none_or(|l| l == "Newline" || l == "TypeOpen") => {
                continue
            }
            _ if is_line_end(k) && next_real.is_some_and(|j| body.closes.contains(&j)) => continue,
            _ if body.commas.contains(&k) => "Newline".to_string(),
            _ if body.opens.contains(&k) => "TypeOpen".to_string(),
            Tok::Interp(_) => format!("interp {}", &src[t.span.start..t.span.end]),
            // Without the places of what's in it, which move with the mark.
            Tok::Attr(name, inner) => {
                let low: Vec<usize> = Vec::new();
                format!("mark {name} {:?}", signature(src, inner, &low))
            }
            Tok::Newline if next == Some(&Tok::Else) => continue,
            Tok::Newline
                if next == Some(&Tok::LBrace)
                    && low.binary_search(&toks[k + 1].span.start).is_ok() =>
            {
                continue
            }
            other => format!("{other:?}"),
        };
        out.push(s);
    }
    out
}

/// Where the fields of each `type` and the cases of each `enum` are: their
/// braces, and the commas between them (not those inside a default, a
/// field's type or a method).
struct TypeBodies {
    opens: HashSet<usize>,
    closes: HashSet<usize>,
    commas: HashSet<usize>,
}

fn type_bodies(toks: &[Token]) -> TypeBodies {
    let mut b = TypeBodies {
        opens: HashSet::new(),
        closes: HashSet::new(),
        commas: HashSet::new(),
    };
    let real: Vec<usize> = (0..toks.len())
        .filter(|&k| toks[k].tok != Tok::Newline)
        .collect();
    for (r, &k) in real.iter().enumerate() {
        if !matches!(toks[k].tok, Tok::Type | Tok::Enum) {
            continue;
        }
        let (Some(&name), Some(&open)) = (real.get(r + 1), real.get(r + 2)) else {
            continue;
        };
        if !matches!(toks[name].tok, Tok::Ident(_)) || toks[open].tok != Tok::LBrace {
            continue;
        }
        let mut depth = 0;
        for (j, t) in toks.iter().enumerate().skip(open + 1) {
            match t.tok {
                Tok::LBrace | Tok::LParen | Tok::LBracket => depth += 1,
                Tok::RParen | Tok::RBracket => depth -= 1,
                Tok::RBrace if depth == 0 => {
                    // A type with no fields (`type Empty {}`) stays as written.
                    if toks[open + 1..j].iter().any(|t| t.tok != Tok::Newline) {
                        b.opens.insert(open);
                        b.closes.insert(j);
                    }
                    break;
                }
                Tok::RBrace => depth -= 1,
                Tok::Comma if depth == 0 => {
                    b.commas.insert(j);
                }
                _ => {}
            }
        }
    }
    b
}

/// A type's fields and an enum's cases, one per line: a line break after
/// `{` and before `}`, and the commas between them made line breaks (a
/// trailing one dropped). `type User { id: Int, name: String }` becomes
/// three lines and the `}`.
fn spread_types(src: &str, toks: &[Token]) -> String {
    let body = type_bodies(toks);
    if body.opens.is_empty() {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len() + 16);
    let mut from = 0;
    for (k, t) in toks.iter().enumerate() {
        let next = toks.get(k + 1).map(|n| &n.tok);
        let prev = if k > 0 { Some(&toks[k - 1].tok) } else { None };
        if body.opens.contains(&k) && next != Some(&Tok::Newline) {
            out.push_str(&src[from..t.span.end]);
            out.push('\n');
            from = t.span.end;
        } else if body.closes.contains(&k)
            && prev != Some(&Tok::Newline)
            && !(k > 0 && body.commas.contains(&(k - 1)))
        {
            out.push_str(src[from..t.span.start].trim_end());
            out.push('\n');
            from = t.span.start;
        } else if body.commas.contains(&k) {
            out.push_str(&src[from..t.span.start]);
            // The comma goes; a line break takes its place, unless one
            // follows (the lexer gives none after a comma: look at the text).
            let gap = toks
                .get(k + 1)
                .map_or("", |n| &src[t.span.end..n.span.start]);
            if next != Some(&Tok::Newline) && !gap.contains('\n') {
                out.push('\n');
            }
            from = t.span.end;
        }
    }
    out.push_str(&src[from..]);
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

/// A bracket that is open: where the lines inside it go, and the one that
/// starts with its closing bracket.
struct Open {
    brace: bool,
    inside: i32,
    close: i32,
    /// The line it's on.
    line: usize,
}

/// The level of a statement here: inside the innermost open `{`.
fn block_level(open: &[Open]) -> i32 {
    open.iter().rev().find(|o| o.brace).map_or(0, |o| o.inside)
}

/// Follows the brackets of a line, which is at `level`.
fn track(open: &mut Vec<Open>, t: &Tok, level: i32, line: usize) {
    let brace = match t {
        Tok::LBrace => true,
        Tok::LParen | Tok::LBracket => false,
        Tok::RParen | Tok::RBracket | Tok::RBrace => {
            open.pop();
            return;
        }
        _ => return,
    };
    // A block belongs to its statement, wherever in it the `{` is. Inside
    // parentheses opened on a line above, it belongs to its own line.
    let own_line = !brace
        || open
            .iter()
            .rev()
            .take_while(|o| !o.brace)
            .any(|o| o.line < line);
    let close = if own_line { level } else { block_level(open) };
    open.push(Open {
        brace,
        inside: close + 1,
        close,
        line,
    });
}

fn format_tokens(src: &str, toks: &[Token], comments: &[Span]) -> Result<String, Diag> {
    let ternary = ternary_colons(toks);
    let minuses = leading_minuses(toks);
    let starts = line_starts(src);
    let nlines = starts.len();
    // Code tokens per line, and whether each line starts a new statement.
    let mut lines: Vec<Vec<&Token>> = vec![Vec::new(); nlines];
    let mut new_stmt = vec![true; nlines];
    // A `"""` text spans lines: its line takes the lines it covers, kept as
    // written, and the tokens after it on its last line. `last[l]` is the
    // last line line `l` stands for, `covered[l]` a line that's part of an
    // earlier one.
    let mut last: Vec<usize> = (0..nlines).collect();
    let mut covered = vec![false; nlines];
    let mut saw_newline = true;
    let mut last_line = usize::MAX;
    for t in toks {
        match t.tok {
            Tok::Newline => saw_newline = true,
            Tok::Eof => {}
            _ => {
                let mut l = line_of(&starts, t.span.start);
                let end_line = line_of(&starts, t.span.end.saturating_sub(1).max(t.span.start));
                if covered[l] {
                    // After a `"""` text, on its closing line.
                    l = last_line;
                    // And it may be such a text itself.
                    for c in covered.iter_mut().take(end_line + 1).skip(last[l] + 1) {
                        *c = true;
                    }
                    last[l] = last[l].max(end_line);
                } else if end_line != l {
                    for c in covered.iter_mut().take(end_line + 1).skip(l + 1) {
                        *c = true;
                    }
                    last[l] = end_line;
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
    // Brackets open at the start of the current line, innermost last.
    let mut open: Vec<Open> = Vec::new();
    let mut stmt_level: i32 = 0;
    let mut prev_comma = false;
    let mut pending_blank = false;

    for (i, toks) in lines.iter().enumerate() {
        if covered[i] {
            continue;
        }
        let start = starts[i];
        let end = starts.get(last[i] + 1).map_or(src.len(), |e| e - 1);
        let text = &src[start..end];
        let code_end = toks.last().map_or(start, |t| t.span.end);
        // Where a statement goes: blocks, and Maps written over several lines.
        let depth = block_level(&open);

        // A line inside a `/* */` that began on an earlier line: kept as
        // written (only its brackets are counted).
        if comments.iter().any(|c| c.start < start && c.end > start) {
            for t in toks.iter() {
                track(&mut open, &t.tok, depth, i);
            }
            flush_blank(&mut out, &mut pending_blank);
            out.push(text.trim_end().to_string());
            continue;
        }
        let here: Vec<&Span> = comments
            .iter()
            .filter(|c| c.start >= start && c.start < end.max(start + 1))
            .collect();
        // The comment after the code, to the end of the line.
        let comment = here
            .iter()
            .find(|c| c.start >= code_end)
            .map(|c| (c.start, src[c.start..end].trim_end()));
        // A `/* */` before or between tokens: the line keeps its text, only
        // re-indented.
        let inline = !toks.is_empty() && here.iter().any(|c| c.start < code_end);

        if toks.is_empty() {
            match comment {
                None => {
                    if text.trim().is_empty() {
                        pending_blank = !out.is_empty();
                    }
                }
                Some((_, c)) => {
                    // Inside a chain (the next code line starts with `.`
                    // and continues it), the comment lines up with the chain.
                    let next = (i + 1..nlines).find(|&j| !lines[j].is_empty() && !covered[j]);
                    let level = match next {
                        Some(j) if !new_stmt[j] && lines[j][0].tok == Tok::Dot => stmt_level + 1,
                        _ => open.last().map_or(0, |o| o.inside),
                    };
                    flush_blank(&mut out, &mut pending_blank);
                    out.push(format!("{}{c}", indent(level)));
                }
            }
            continue;
        }

        let first = &toks[0].tok;
        let in_parens = open.last().filter(|o| !o.brace);
        let this_indent = if *first == Tok::RBrace {
            // `}` and `} else {` line up with the line that opened the block.
            stmt_level = open.last().map_or(0, |o| o.close);
            stmt_level
        } else if let Some(o) = in_parens {
            // Inside `( )` or `[ ]` over several lines: one level deeper than
            // the line that opened it, and the closing bracket back at its
            // level.
            if matches!(first, Tok::RParen | Tok::RBracket) {
                o.close
            } else {
                o.inside
            }
        } else if new_stmt[i] || prev_comma {
            // A new statement, or the next entry of a Map.
            stmt_level = depth;
            depth
        } else {
            // A long statement continued after an operator.
            stmt_level + 1
        };

        for t in toks.iter() {
            track(&mut open, &t.tok, this_indent, i);
        }
        prev_comma = matches!(toks.last().map(|t| &t.tok), Some(Tok::Comma))
            && open.last().is_some_and(|o| o.brace);

        let mut line = indent(this_indent.max(0));
        if inline {
            line.push_str(text.trim());
            flush_blank(&mut out, &mut pending_blank);
            out.push(line);
            continue;
        }
        line.push_str(&join(src, toks, &ternary, &minuses));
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
            | Tok::Bang
    )
}

/// Does a `{` after `prev` open a block (rather than a Map)? A block follows
/// a condition, a signature, `else` or a match arm's `->`; a Map follows an
/// operator, `=`, `(`, `,` and the like.
fn opens_block(prev: Option<&Tok>) -> bool {
    match prev {
        None => true,
        Some(t) => ends_value(t) || matches!(t, Tok::Else | Tok::Arrow),
    }
}

/// Every `-` between two values, by where it starts: one that starts a line
/// inside parentheses is spaced like the `+` of the next line, not like a sign.
fn leading_minuses(toks: &[Token]) -> HashSet<usize> {
    toks.windows(2)
        .filter(|w| w[1].tok == Tok::Minus && ends_value(&w[0].tok))
        .map(|w| w[1].span.start)
        .collect()
}

/// The tokens of one line, spaced the standard way. A block written on one
/// line gets spaces inside its braces (`if ok { "yes" } else { "no" }`); a
/// Map doesn't (`{"a": 1}`).
/// The `:` of each short `if` (`cond ? a : b`), by where it starts. Its `?`
/// and `:` are spaced like operators; other colons (`age: Int`, `{"a": 1}`)
/// stick to the name before them. A short `if` may span several lines.
fn ternary_colons(toks: &[Token]) -> HashSet<usize> {
    let mut found = HashSet::new();
    let mut depth = 0usize;
    // The bracket depth of each `?` still waiting for its `:`.
    let mut waiting: Vec<usize> = Vec::new();
    for t in toks {
        match t.tok {
            Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
            Tok::RParen | Tok::RBracket | Tok::RBrace => {
                depth = depth.saturating_sub(1);
                waiting.retain(|&d| d <= depth);
            }
            // A `?` with no `:` before the next `,` or line was the optional
            // mark of a type written with a space (`x: Int ?`).
            Tok::Comma => waiting.retain(|&d| d < depth),
            Tok::Newline => waiting.clear(),
            Tok::Ternary => waiting.push(depth),
            Tok::Colon if waiting.last() == Some(&depth) => {
                waiting.pop();
                found.insert(t.span.start);
            }
            _ => {}
        }
    }
    found
}

fn join(src: &str, toks: &[&Token], ternary: &HashSet<usize>, minuses: &HashSet<usize>) -> String {
    let mut s = String::new();
    // For each `{` open on this line: does it open a block?
    let mut braces: Vec<bool> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let prev = k.checked_sub(1).map(|p| &toks[p].tok);
        if let Some(prev) = prev {
            let before = k.checked_sub(2).map(|p| &toks[p].tok);
            let block_edge = match (prev, &t.tok) {
                (Tok::LBrace, Tok::RBrace) => false,
                (Tok::LBrace, _) => braces.last() == Some(&true),
                (_, Tok::RBrace) => braces.last() == Some(&true),
                _ => false,
            };
            let short_if = t.tok == Tok::Colon && ternary.contains(&t.span.start);
            // `- discount` on a line of its own, in a calculation in parentheses.
            let minus = k == 1 && minuses.contains(&toks[0].span.start);
            if block_edge || short_if || minus || space_between(before, prev, &t.tok) {
                s.push(' ');
            }
        }
        match &t.tok {
            Tok::LBrace => braces.push(opens_block(prev)),
            Tok::RBrace => {
                braces.pop();
            }
            _ => {}
        }
        s.push_str(&src[t.span.start..t.span.end]);
    }
    s
}

fn space_between(before: Option<&Tok>, prev: &Tok, cur: &Tok) -> bool {
    use Tok::*;
    // `Int!` sticks to its type; `-> !` (nothing, or an error) doesn't.
    if *cur == Bang {
        return matches!(prev, Arrow | Colon | Comma);
    }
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
    // `~` always sticks to its operand: `~mask`; `@` to its setting: `@inline`.
    if matches!(prev, Tilde | At) {
        return false;
    }
    // A unary minus sticks to its operand: `-1`, `f(-x)`, `a * -b`.
    // Not to another one: `--5` would read as the `--` of `i--`.
    if *prev == Minus && !before.is_some_and(ends_value) {
        return *cur == Minus;
    }
    match cur {
        LParen => !matches!(prev, Ident(_) | RParen | RBracket | Fn),
        // `f()?[0]`: an index after the `?` that passes an error up.
        LBracket => !matches!(prev, Ident(_) | RParen | RBracket | Question),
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
    fn multiline_text_is_kept_as_written() {
        // The text and its closing line stay exactly as written; the code
        // around it is formatted as usual.
        let src = "fn main() {\nlet sql=\"\"\"\n    select  name\n      from cities\n    \"\"\" // the query\nprint(  sql)\nprint(f(\"\"\"\n  a\n  \"\"\",1))\n}\n";
        assert_eq!(
            f(src),
            "fn main() {\n  let sql = \"\"\"\n    select  name\n      from cities\n    \"\"\" // the query\n  print(sql)\n  print(f(\"\"\"\n  a\n  \"\"\", 1))\n}\n"
        );
    }

    #[test]
    fn a_mark_with_values_moves() {
        // The places of what's in a mark counted as its meaning: the file was
        // refused ("the formatter would have changed what this code means").
        assert_eq!(
            f("type Order {\n\n\n      #[Show(label: \"ville\",kind: \"{1+1}\")]\n      city: String\n}\n"),
            "type Order {\n\n  #[Show(label: \"ville\",kind: \"{1+1}\")]\n  city: String\n}\n"
        );
    }

    #[test]
    fn chains_continued_on_dot_lines() {
        assert_eq!(
            f("fn main() {\nlet j = queue.job(\"a\", \"\")\n.delay(5)\n    .tries(3)\nprint(j.kind)\n}\n"),
            "fn main() {\n  let j = queue.job(\"a\", \"\")\n    .delay(5)\n    .tries(3)\n  print(j.kind)\n}\n"
        );
    }

    #[test]
    fn calculations_in_parentheses() {
        // Signs at the start of a line, and parentheses in parentheses.
        let done = "fn main() {\n  let t = (\n    price\n    + shipping\n    - discount\n    - (\n      tax\n      - credit\n    )\n    + (if vip {\n      -1\n    } else {\n      f(-2, -tax)\n    })\n  )\n  if (\n    a > -1\n    and (\n      b\n      or c\n    )\n  ) {\n    print(t)\n  }\n  let xs = [\n    -1,\n    // the second\n    -tax,\n    f(\n      a\n      - b,\n      fn(x: Int) -> Int {\n        x\n      },\n    ),\n  ]\n  f(g(\n    1,\n  ))\n}\n";
        assert_eq!(f(done), done);
        let flat: String = done
            .lines()
            .map(|l| l.trim_start().to_string() + "\n")
            .collect();
        assert_eq!(f(&flat), done);
        assert_eq!(f(&flat.replace("- ", "-")), done);
    }

    #[test]
    fn index_after_a_question_mark() {
        // The `?` that passes an error up sticks to its index; a short
        // if's `?` keeps its spaces.
        assert_eq!(
            f("fn main() {\nlet a = f()? [0]\nlet b = ok ? [1] : [2]\n}\n"),
            "fn main() {\n  let a = f()?[0]\n  let b = ok ? [1] : [2]\n}\n"
        );
    }

    #[test]
    fn fields_and_cases_one_per_line() {
        // One line, commas, a trailing comma: one field per line, no commas.
        assert_eq!(
            f("type User { id: Int, name: String = \"Ana\", }\nenum Color {Red,Green(level:Int),Blue}\n"),
            "type User {\n  id: Int\n  name: String = \"Ana\"\n}\nenum Color {\n  Red\n  Green(level: Int)\n  Blue\n}\n"
        );
        // The texts of the cases stay with them, and nothing lines them up.
        assert_eq!(
            f("enum Status { Pending=\"pending\", Lost, InTransit  =  \"in transit\" }\n"),
            "enum Status {\n  Pending = \"pending\"\n  Lost\n  InTransit = \"in transit\"\n}\n"
        );
        // Fields after the `{`, the `}` after the last one.
        assert_eq!(
            f("type User {id: Int\n    name: String}\n"),
            "type User {\n  id: Int\n  name: String\n}\n"
        );
        // Commas at line ends go; those inside a default, a type or a
        // method stay, and so do comments and the methods.
        assert_eq!(
            f("type Opts {\n  tags: List[String] = [\"a\", \"b\"],\n  m: Map[String, Int] = {\"x\": 1},  // counts\n  f: Int,\n\n  fn add(self, a: Int, b: Int) -> Int {\n    a + b\n  }\n}\n"),
            "type Opts {\n  tags: List[String] = [\"a\", \"b\"]\n  m: Map[String, Int] = {\"x\": 1}  // counts\n  f: Int\n\n  fn add(self, a: Int, b: Int) -> Int {\n    a + b\n  }\n}\n"
        );
        // Already laid out: unchanged, and so is a type with no fields.
        let done = "type P {\n  a: Int\n}\n\ntype Empty {\n}\n\ntype None {}\n";
        assert_eq!(f(done), done);
    }

    #[test]
    fn spacing_and_indent() {
        let src = "fn  add( a:Int,b : Int )->Int{\n      a+b*-1\n}\n\n\n\nfn main() {\nlet xs=[1,2,3]\nprint( add(xs[0],xs.len()))\nfor i in 0 .. 10 {\nprint(i)\n}\n}";
        assert_eq!(
            f(src),
            "fn add(a: Int, b: Int) -> Int {\n  a + b * -1\n}\n\nfn main() {\n  let xs = [1, 2, 3]\n  print(add(xs[0], xs.len()))\n  for i in 0..10 {\n    print(i)\n  }\n}\n"
        );
    }

    #[test]
    fn settings_and_wrapping() {
        assert_eq!(
            f("@ inline\n@unchecked( overflow,bounds )\nfn h(x:Int)->Int{\nx*%31+%7-%1\n}\n"),
            "@inline\n@unchecked(overflow, bounds)\nfn h(x: Int) -> Int {\n  x *% 31 +% 7 -% 1\n}\n"
        );
    }

    #[test]
    fn bit_operators() {
        assert_eq!(
            f("fn main() {\nlet m=(x&0xFF)|~y<<2^0b1010>>1\nm|=1\nm<<=3\n}\n"),
            "fn main() {\n  let m = (x & 0xFF) | ~y << 2 ^ 0b1010 >> 1\n  m |= 1\n  m <<= 3\n}\n"
        );
    }

    #[test]
    fn match_arms_and_else() {
        let src = "fn g(x: Int?) -> Int {\nmatch x {\nsome(v) -> {\nif v > 0 {\nreturn v\n} else if v < 0 {\nreturn -v\n} else {\nreturn 0\n}\n}\nnone -> 0\n}\n}\n";
        assert_eq!(
            f(src),
            "fn g(x: Int?) -> Int {\n  match x {\n    some(v) -> {\n      if v > 0 {\n        return v\n      } else if v < 0 {\n        return -v\n      } else {\n        return 0\n      }\n    }\n    none -> 0\n  }\n}\n"
        );
    }

    #[test]
    fn comments_and_continuations() {
        let src = "# top\nfn main() {   # entry\n    # inside\n  let t = 1 +\n  2\n  var i = 0\n  i ++\n  print(t,\n  i)\n}\n";
        assert_eq!(
            f(src),
            "# top\nfn main() {   # entry\n  # inside\n  let t = 1 +\n    2\n  var i = 0\n  i++\n  print(t,\n    i)\n}\n"
        );
    }

    #[test]
    fn every_kind_of_comment_is_kept() {
        let src = "// top\n/*\n   kept\n     as written\n*/\nfn main() {   // entry\n      # inside\n    let t = 1 /* inline */ + 2\n  /* one line */\n  print(t) // done\n}\n";
        let out = f(src);
        assert_eq!(
            out,
            "// top\n/*\n   kept\n     as written\n*/\nfn main() {   // entry\n  # inside\n  let t = 1 /* inline */ + 2\n  /* one line */\n  print(t) // done\n}\n"
        );
        assert_eq!(f(&out), out);
    }

    #[test]
    fn braces_move_to_the_same_line() {
        let src = "fn sign(n: Int) -> Int\n{\n  if n < 0\n  {\n    return -1\n  }\n  else\n  {\n    return 1\n  }\n}\n";
        assert_eq!(
            f(src),
            "fn sign(n: Int) -> Int {\n  if n < 0 {\n    return -1\n  } else {\n    return 1\n  }\n}\n"
        );
    }

    #[test]
    fn one_line_blocks_and_maps() {
        let src = "fn main() {\nlet label = if n > 1 {\"many\"} else {  \"few\" }\nlet m = { \"a\": 1 }\nlet e: Map[String, Int] = {}\nprint(label, m, e)\n}\n";
        assert_eq!(
            f(src),
            "fn main() {\n  let label = if n > 1 { \"many\" } else { \"few\" }\n  let m = {\"a\": 1}\n  let e: Map[String, Int] = {}\n  print(label, m, e)\n}\n"
        );
    }

    #[test]
    fn maps_over_several_lines() {
        let src = "fn main() {\nlet m = {\n\"a\": 1,\n\"b\": 2,\n}\nprint(m.len())\n}\n";
        assert_eq!(
            f(src),
            "fn main() {\n  let m = {\n    \"a\": 1,\n    \"b\": 2,\n  }\n  print(m.len())\n}\n"
        );
    }

    #[test]
    fn float_literals() {
        // Kept as written; a `-` after a Float is binary.
        let src = "fn main() {\nlet x = 1.0-2.5e3*1_000.25\nprint((1.0 -x)*-0.5, 2E-3)\n}\n";
        assert_eq!(
            f(src),
            "fn main() {\n  let x = 1.0 - 2.5e3 * 1_000.25\n  print((1.0 - x) * -0.5, 2E-3)\n}\n"
        );
    }

    /// The short `if`'s `?` and `:` are spaced like operators, also when it
    /// spans lines; other colons stay stuck to the name before them.
    #[test]
    fn short_if() {
        let src = "fn main() {\nlet n = 1\nlet a = n>0 ?\"y\":\"n\"\nlet b = n > 0 ?\n-n:n\nlet m: Map[String, Int] = {\"k\":n>0 ?1:2}\nprint(\"{a}{b}{m.len()}\")\n}\n";
        assert_eq!(
            f(src),
            "fn main() {\n  let n = 1\n  let a = n > 0 ? \"y\" : \"n\"\n  let b = n > 0 ?\n    -n : n\n  let m: Map[String, Int] = {\"k\": n > 0 ? 1 : 2}\n  print(\"{a}{b}{m.len()}\")\n}\n"
        );
    }

    /// `?:` is spaced like `??`.
    #[test]
    fn elvis() {
        assert_eq!(
            f("fn main() {\nlet n = \"\"\nprint(n?:\"x\")\nprint(n   ?:  \"y\" ?:\"z\")\n}\n"),
            "fn main() {\n  let n = \"\"\n  print(n ?: \"x\")\n  print(n ?: \"y\" ?: \"z\")\n}\n"
        );
    }

    #[test]
    fn idempotent() {
        let src = "type User {\nname: String\n}\nfn main() {\nlet u = User(name: \"a {1 + 2}\")\nlet f: fn(Int) -> Int = h\n}\n";
        let once = f(src);
        assert_eq!(f(&once), once);
    }

    /// A Map on a line of its own, after a line that ends with a value, is
    /// not the block of that line.
    #[test]
    fn a_map_that_starts_a_line_stays_there() {
        let src = "fn saved(w: Int) -> Map[String, Int] {\n  let _ = save() catch w\n  {}\n}\n\nfn two() -> Map[String, Int] {\n  var n = 1\n  n = n + one()\n\n  { \"n\": n }\n}\n";
        assert_eq!(f(src), src);
        // A block's `{` still moves up, past blank lines too, unless a
        // comment is in between.
        assert_eq!(
            f("fn f(x: Int)\n{\n  if x > 1\n\n  {\n    print(x)\n  }\n  else\n  {\n    print(2)\n  }\n}\n"),
            "fn f(x: Int) {\n  if x > 1 {\n    print(x)\n  } else {\n    print(2)\n  }\n}\n"
        );
        let kept = f("fn f(x: Int) {\n  if x > 1 // why\n  {\n    print(x)\n  }\n}\n");
        assert!(kept.contains("if x > 1 // why\n"), "{kept}");
        assert_eq!(f(&kept), kept);
    }

    #[test]
    fn two_minus_signs_stay_apart() {
        assert_eq!(
            f("fn main() {\nvar x = 1\nprint(- -5, - - -x, 3 -  - -x, -(-x), ~ - -x)\nx--\n}\n"),
            "fn main() {\n  var x = 1\n  print(- -5, - - -x, 3 - - -x, -(-x), ~- -x)\n  x--\n}\n"
        );
    }
}

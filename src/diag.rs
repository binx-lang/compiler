//! Diagnostics: source spans and friendly, Rust-style error rendering.

use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub msg: String,
    pub span: Span,
    pub help: Option<String>,
}

impl Diag {
    pub fn new(msg: impl Into<String>, span: Span) -> Self {
        Diag {
            msg: msg.into(),
            span,
            help: None,
        }
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// 1-based line and column (in characters) of a byte offset, by scanning:
/// what `SourceFile::line_of` must agree with. The playground's compiler
/// (wasm/src/lib.rs) uses it too.
#[allow(dead_code)]
pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(src.len());
    let before = &src[..offset];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map(|p| p + 1).unwrap_or(0);
    let col = src[line_start..offset].chars().count() + 1;
    (line, col)
}

pub fn render(d: &Diag, path: &str, src: &str, color: bool) -> String {
    let start = d.span.start.min(src.len());
    let before = &src.as_bytes()[..start];
    let line_start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |p| p + 1);
    let line = src[..line_start].matches('\n').count() + 1;
    render_at(d, path, src, line, line_start, color)
}

/// `render`, given the line `d` starts on and where that line starts.
fn render_at(
    d: &Diag,
    path: &str,
    src: &str,
    line: usize,
    line_start: usize,
    color: bool,
) -> String {
    let (red, blue, bold, reset) = if color {
        ("\x1b[1;31m", "\x1b[1;34m", "\x1b[1m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };

    // Never inside a letter such as `é`, wherever a mistake was seen.
    let mut start = d.span.start.min(src.len());
    while !src.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = d.span.end.min(src.len()).max(start);
    while !src.is_char_boundary(end) {
        end += 1;
    }
    let col = src[line_start..start].chars().count() + 1;
    let line_text = src[line_start..].lines().next().unwrap_or("");
    let width = src[start..end]
        .chars()
        .take_while(|c| *c != '\n')
        .count()
        .max(1);
    // Keep tabs so the caret lines up with the source line.
    let pad: String = src[line_start..start]
        .chars()
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let g = line.to_string().len();

    let mut s = String::new();
    let _ = writeln!(s, "{red}error{reset}{bold}: {}{reset}", d.msg);
    let _ = writeln!(s, "{blue}{:g$}-->{reset} {path}:{line}:{col}", "");
    let _ = writeln!(s, "{blue}{:g$} |{reset}", "");
    let _ = writeln!(s, "{blue}{line} |{reset} {line_text}");
    let _ = writeln!(
        s,
        "{blue}{:g$} |{reset} {pad}{red}{}{reset}",
        "",
        "^".repeat(width)
    );
    if let Some(h) = &d.help {
        let _ = writeln!(s, "{blue}{:g$} ={reset} {bold}help{reset}: {h}", "");
    }
    s
}

/// The message for a bad list index, with the values: what the runtime's
/// `bx_bounds_message` prints too.
pub fn bounds_message(index: i64, len: i64) -> String {
    match len {
        0 => format!("list index out of bounds: the index is {index}, but the list is empty"),
        1 => format!("list index out of bounds: the index is {index}, but the list has 1 item (index 0)"),
        _ => format!(
            "list index out of bounds: the index is {index}, but the list has {len} items (indexes 0 to {})",
            len - 1
        ),
    }
}

/// All source files of a program, laid out in one offset space so a plain
/// `Span` identifies both the file and the position.
pub struct SourceFile {
    pub path: String,
    pub text: String,
    pub base: usize,
    /// Where each line starts (byte offsets in `text`), so finding the line
    /// of a position is a binary search, not a scan from the top: a big
    /// function asks for thousands of them.
    line_starts: Vec<usize>,
}

impl SourceFile {
    /// The 1-based line of a byte offset in this file.
    pub fn line_of(&self, local: usize) -> usize {
        self.line_starts
            .partition_point(|&s| s <= local.min(self.text.len()))
    }

    /// `render` for a diagnostic in this file (spans relative to it),
    /// without scanning the file for its line.
    pub fn render(&self, d: &Diag, path: &str, color: bool) -> String {
        let line = self.line_of(d.span.start);
        render_at(d, path, &self.text, line, self.line_starts[line - 1], color)
    }
}

#[derive(Default)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
    /// For each offset where an expression starts, where the longest one
    /// starting there ends: what a runtime error underlines.
    ends: std::collections::HashMap<usize, usize>,
}

impl SourceMap {
    /// Adds a file and returns the base offset of its spans.
    pub fn add(&mut self, path: String, text: String) -> usize {
        let base = self
            .files
            .last()
            .map(|f| f.base + f.text.len() + 1)
            .unwrap_or(0);
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        self.files.push(SourceFile {
            path,
            text,
            base,
            line_starts,
        });
        base
    }

    pub fn file_at(&self, offset: usize) -> &SourceFile {
        self.files
            .iter()
            .rev()
            .find(|f| f.base <= offset)
            .expect("offset inside the source map")
    }

    /// `file.bx:line` for runtime error messages.
    /// The full path of the file holding `offset`, and the line (from 1).
    pub fn file_line(&self, offset: usize) -> (String, usize) {
        let f = self.file_at(offset);
        (f.path.clone(), f.line_of(offset - f.base))
    }

    /// The source text of `span` (for `dd`/`dump`, which show each expression).
    pub fn text(&self, span: Span) -> &str {
        let f = self.file_at(span.start);
        let (a, b) = (span.start - f.base, span.end.saturating_sub(f.base));
        f.text.get(a..b.min(f.text.len())).unwrap_or("")
    }

    pub fn location(&self, offset: usize) -> String {
        let f = self.file_at(offset);
        let line = f.line_of(offset - f.base);
        let name = std::path::Path::new(&f.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&f.path);
        format!("{name}:{line}")
    }

    /// Where a runtime error happened, for its message: the file, line and
    /// column, the line of code with the spot underlined, and a help line.
    /// Built when the program is compiled, so it costs nothing at run time.
    pub fn snippet(&self, offset: usize, help: Option<&str>) -> String {
        let f = self.file_at(offset);
        let local = offset - f.base;
        let word = match self.ends.get(&offset) {
            Some(&end) => end - offset,
            None => f.text[local..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .map(char::len_utf8)
                .sum::<usize>(),
        }
        .max(1);
        let d = Diag {
            msg: String::new(),
            span: Span::new(local, local + word),
            help: help.map(str::to_string),
        };
        let name = std::path::Path::new(&f.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&f.path);
        let text = f.render(&d, name, false);
        // Without the "error: ..." line: the runtime prints its own.
        text.split_once('\n')
            .map_or(text.clone(), |(_, rest)| rest.to_string())
    }

    pub fn add_spans(&mut self, spans: &[Span]) {
        for s in spans {
            let end = self.ends.entry(s.start).or_insert(s.end);
            *end = (*end).max(s.end);
        }
    }

    /// The text after "panic: <message>" for a runtime error at `offset`:
    /// " (at file.bx:line)", then the code with the spot underlined and, for
    /// the built-in checks, how to fix it.
    pub fn runtime_where(&self, offset: usize, msg: &str) -> String {
        let help = if msg.starts_with("integer overflow") {
            Some("the result is beyond what an Int holds (about ±9.2 quintillion): check the values that go in, or use a Decimal (38 digits) for bigger exact numbers")
        } else if msg.starts_with("shift out of range") {
            Some("an Int has 64 bits, so the number after `<<` or `>>` must be 0 to 63: check it first, like `if n >= 0 and n < 64 { ... }`")
        } else if msg.starts_with("division by zero") {
            Some("the number after `/` or `%` is 0 here: check it first, like `if count != 0 { ... }`")
        } else if msg.starts_with("byte index out of bounds: reading") {
            Some("a read of several bytes from `at` needs them all inside: check `at + 4 <= b.len()` first (2 for int16, 8 for int64)")
        } else if msg.starts_with("byte index out of bounds") {
            Some("the bytes of a String or Bytes go from 0 to `len() - 1`: check `i < s.len()` first")
        } else if msg.contains("index out of bounds") {
            Some("a list's indexes go from 0 to `len() - 1`: check `i < xs.len()` first, or loop with `for x in xs`")
        } else if msg.starts_with("record size must be at least 1") {
            Some("`records(size)` splits the bytes into records of `size` bytes, so the size must be 1 or more: check it first, like `if size > 0 { ... }`")
        } else if msg.starts_with("Decimal overflow") {
            Some("a Decimal holds at most 38 digits: round the values first with `round(2)`")
        } else {
            None
        };
        format!(
            " (at {})\n{}",
            self.location(offset),
            self.snippet(offset, help)
        )
    }

    /// The same, as the runtime receives it: "file.bx:line" on the first line,
    /// the code and help after it.
    pub fn runtime_loc(&self, offset: usize, msg: &str) -> String {
        self.runtime_where(offset, msg)
            .trim_start_matches(" (at ")
            .replacen(")\n", "\n", 1)
    }

    pub fn render(&self, d: &Diag, color: bool) -> String {
        let f = self.file_at(d.span.start);
        let local = Diag {
            msg: d.msg.clone(),
            span: Span::new(d.span.start - f.base, d.span.end.saturating_sub(f.base)),
            help: d.help.clone(),
        };
        f.render(&local, &f.path, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_of_agrees_with_line_col() {
        let mut sm = SourceMap::default();
        let texts = [
            "fn main() {\n\n  print(\"Montréal ✓\")\n}\n",
            "",
            "x",
            "\n\n\nend",
        ];
        for (i, t) in texts.iter().enumerate() {
            sm.add(format!("f{i}.bx"), t.to_string());
        }
        for f in &sm.files {
            for off in 0..=f.text.len() + 2 {
                if off <= f.text.len() && !f.text.is_char_boundary(off) {
                    continue;
                }
                let want = line_col(&f.text, off).0;
                assert_eq!(f.line_of(off), want, "{} at {off}", f.path);
            }
        }
        let f = &sm.files[0];
        assert_eq!(sm.file_line(f.base + 14), ("f0.bx".to_string(), 3));
        assert_eq!(sm.location(sm.files[3].base + 3), "f3.bx:4");
        // Rendering with the line table gives exactly what scanning gives.
        for f in &sm.files {
            for off in 0..f.text.len() {
                if !f.text.is_char_boundary(off) {
                    continue;
                }
                let end = off + f.text[off..].chars().next().map_or(1, char::len_utf8);
                let d = Diag::new("m", Span::new(off, end)).help("h");
                assert_eq!(
                    f.render(&d, "p.bx", false),
                    render(&d, "p.bx", &f.text, false)
                );
            }
        }
    }

    /// A mistake seen in the middle of a letter: shown at the letter, never
    /// a crash (`"\\é"` was one).
    #[test]
    fn spans_inside_a_letter() {
        let text = "let s = \"\\é 🙂\"\nlet t = 1\n";
        for start in 0..text.len() + 2 {
            for end in start..text.len() + 2 {
                let d = Diag::new("m", Span::new(start, end));
                assert!(render(&d, "p.bx", text, false).contains("error: m"));
            }
        }
    }
}

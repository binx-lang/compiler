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

#[derive(Debug)]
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

/// 1-based line and column (in characters) of a byte offset.
pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(src.len());
    let before = &src[..offset];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map(|p| p + 1).unwrap_or(0);
    let col = src[line_start..offset].chars().count() + 1;
    (line, col)
}

pub fn render(d: &Diag, path: &str, src: &str, color: bool) -> String {
    let (red, blue, bold, reset) = if color {
        ("\x1b[1;31m", "\x1b[1;34m", "\x1b[1m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };

    let start = d.span.start.min(src.len());
    let end = d.span.end.min(src.len()).max(start);
    let (line, col) = line_col(src, start);
    let line_start = src[..start].rfind('\n').map(|p| p + 1).unwrap_or(0);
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

/// All source files of a program, laid out in one offset space so a plain
/// `Span` identifies both the file and the position.
pub struct SourceFile {
    pub path: String,
    pub text: String,
    pub base: usize,
}

#[derive(Default)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    /// Adds a file and returns the base offset of its spans.
    pub fn add(&mut self, path: String, text: String) -> usize {
        let base = self
            .files
            .last()
            .map(|f| f.base + f.text.len() + 1)
            .unwrap_or(0);
        self.files.push(SourceFile { path, text, base });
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
        let (line, _) = line_col(&f.text, offset - f.base);
        (f.path.clone(), line)
    }

    pub fn location(&self, offset: usize) -> String {
        let f = self.file_at(offset);
        let (line, _) = line_col(&f.text, offset - f.base);
        let name = std::path::Path::new(&f.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&f.path);
        format!("{name}:{line}")
    }

    pub fn render(&self, d: &Diag, color: bool) -> String {
        let f = self.file_at(d.span.start);
        let local = Diag {
            msg: d.msg.clone(),
            span: Span::new(d.span.start - f.base, d.span.end.saturating_sub(f.base)),
            help: d.help.clone(),
        };
        render(&local, &f.path, &f.text, color)
    }
}

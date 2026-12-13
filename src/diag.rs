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
        Diag { msg: msg.into(), span, help: None }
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
    let width = src[start..end].chars().take_while(|c| *c != '\n').count().max(1);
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
    let _ = writeln!(s, "{blue}{:g$} |{reset} {pad}{red}{}{reset}", "", "^".repeat(width));
    if let Some(h) = &d.help {
        let _ = writeln!(s, "{blue}{:g$} ={reset} {bold}help{reset}: {h}", "");
    }
    s
}

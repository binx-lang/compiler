//! Diagnostics: source spans and friendly, Rust-style error rendering.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// The first error of each other function that has one.
    pub more: Vec<Diag>,
}

/// How many errors the terminal shows at once.
const SHOWN: usize = 10;

thread_local! {
    /// Names that a file offers from another (exports.rs): the whole name of
    /// each, `mail$parts$$message.Message`, and the one people write,
    /// `mail.Message`.
    static KNOWN_AS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// From here on, messages about these names say them the second way. Of two
/// ways to say one, the first of the alphabet: the same at each build.
pub fn known_as(names: impl IntoIterator<Item = (String, String)>) {
    let mut known: HashMap<String, String> = HashMap::new();
    for (whole, short) in names {
        match known.get_mut(&whole) {
            Some(other) if *other <= short => {}
            Some(other) => *other = short,
            None => {
                known.insert(whole, short);
            }
        }
    }
    KNOWN_AS.with(|k| *k.borrow_mut() = known);
}

/// `mail.Message` for `mail$parts$$message.Message`. The compiler makes many
/// messages that nobody sees, and a package can offer thousands of names: so
/// it looks up the words around each dot, and not each name in the text.
fn by_known_names(text: String) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    KNOWN_AS.with(|k| {
        let known = k.borrow();
        if known.is_empty() {
            return text;
        }
        let mut out = String::new();
        let mut done = 0;
        for (dot, _) in text.match_indices('.') {
            if dot < done {
                continue;
            }
            // From after the last character that isn't of a word, to the next one.
            let start = text[done..dot]
                .char_indices()
                .rfind(|(_, c)| !word(*c))
                .map_or(done, |(i, c)| done + i + c.len_utf8());
            let end = text[dot + 1..]
                .find(|c| !word(c))
                .map_or(text.len(), |i| dot + 1 + i);
            if let Some(short) = known.get(&text[start..end]) {
                out.push_str(&text[done..start]);
                out.push_str(short);
                done = end;
            }
        }
        if done == 0 {
            return text;
        }
        out.push_str(&text[done..]);
        out
    })
}

impl Diag {
    pub fn new(msg: impl Into<String>, span: Span) -> Self {
        Diag {
            msg: without_folders(msg.into(), ""),
            span,
            help: None,
            more: Vec::new(),
        }
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(without_folders(help.into(), &self.msg));
        self
    }
}

/// The modules in folders that a message names, by its short name for each:
/// `order` for `models$$order`, as the file that imports it calls it. When
/// two would read the same, with their folders: `models.order` and
/// `old.order` (or when `before`, the message this help follows, has it so).
pub fn without_folders(text: String, before: &str) -> String {
    const IN_FOLDER: &str = "$$"; // imports::IN_FOLDER
    let mut text = by_known_names(text.replace(crate::generics::DOT, "."));
    // A `T` standing for a type nothing is known about (generics.rs).
    const UNSHOWN: char = crate::generics::UNSHOWN;
    while let Some((before, rest)) = text.split_once(UNSHOWN) {
        let after = rest.split_once(UNSHOWN).map_or("", |(_, after)| after);
        text = format!("{before}{after}");
    }
    if !text.contains(IN_FOLDER) {
        return text;
    }
    // How a mark's functions reach the marked type (marks.rs).
    let text = text.replace("mark$$main.", "").replace("mark$$", "");
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let inside = rest.starts_with(|c| word(c) || c == '$');
        let end = rest
            .find(|c| (word(c) || c == '$') != inside)
            .unwrap_or(rest.len());
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    // (PostgreSQL quotes with `$$` too, never between two letters.)
    let is_module = |p: &str| {
        p.split_once(IN_FOLDER)
            .is_some_and(|(a, b)| a.ends_with(word) && b.starts_with(word))
    };
    fn short(p: &str) -> &str {
        p.rsplit(IN_FOLDER).next().unwrap_or(p)
    }
    let mut out = String::with_capacity(text.len());
    for p in &parts {
        if !is_module(p) {
            out.push_str(p);
            continue;
        }
        let whole = p.replace(IN_FOLDER, ".");
        let same = |q: &&str| q != p && is_module(q) && short(q) == short(p);
        if parts.iter().any(same) || before.contains(&whole) {
            out.push_str(&whole);
        } else {
            out.push_str(short(p));
        }
    }
    out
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
        .map(columns)
        .sum::<usize>()
        .max(1);
    // Keep tabs so the caret lines up with the source line.
    let mut pad = String::new();
    for c in src[line_start..start].chars() {
        match c {
            '\t' => pad.push('\t'),
            _ => pad.extend(std::iter::repeat_n(' ', columns(c))),
        }
    }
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

/// How many columns of a terminal a letter takes: none for an accent that joins the
/// letter before it, two for Chinese, Japanese and Korean and for emojis.
fn columns(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x064B..=0x065F => 0,
        0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F => 0,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFE00..=0xFE0F | 0xFEFF => 0,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF => 2,
        0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3 => 2,
        0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 => 2,
        0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F900..=0x1F9FF | 0x1FA70..=0x1FAFF => 2,
        0x20000..=0x3FFFD => 2,
        _ => 1,
    }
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
    /// The project's folder, if there is one.
    pub top: Option<std::path::PathBuf>,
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

    /// A file as a program that's running names it: `models/order.bx`, from
    /// the folder of the main file or the project's, and never this
    /// computer's own folders.
    fn short_path(&self, f: &SourceFile) -> String {
        let path = std::path::Path::new(&f.path);
        let main = self.files.first().map(|m| std::path::Path::new(&m.path));
        let bases = [main.and_then(|m| m.parent()), self.top.as_deref()];
        let inside = bases.into_iter().flatten().find_map(|b| {
            path.strip_prefix(b).ok().filter(|p| {
                p.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            })
        });
        let name = path.file_name().map_or(path, std::path::Path::new);
        inside.unwrap_or(name).display().to_string()
    }

    pub fn location(&self, offset: usize) -> String {
        let f = self.file_at(offset);
        let line = f.line_of(offset - f.base);
        let name = self.short_path(f);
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
            more: Vec::new(),
        };
        let name = self.short_path(f);
        let text = f.render(&d, &name, false);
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

    /// The error, and those of other functions that come with it.
    pub fn render(&self, d: &Diag, color: bool) -> String {
        let mut text = self.render_one(d, color);
        for other in d.more.iter().take(SHOWN - 1) {
            text.push('\n');
            text.push_str(&self.render_one(other, color));
        }
        let left = (d.more.len() + 1).saturating_sub(SHOWN);
        if left > 0 {
            let s = if left == 1 { "" } else { "s" };
            text.push_str(&format!("\n{left} more function{s} with an error\n"));
        }
        text
    }

    fn render_one(&self, d: &Diag, color: bool) -> String {
        let f = self.file_at(d.span.start);
        let local = Diag {
            msg: d.msg.clone(),
            span: Span::new(d.span.start - f.base, d.span.end.saturating_sub(f.base)),
            help: d.help.clone(),
            more: Vec::new(),
        };
        f.render(&local, &f.path, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole names only, wherever they stand, and always the same of two ways to say one.
    #[test]
    fn names_as_people_write_them() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        known_as([
            pair("mail$parts$$message.Message", "post.Message"),
            pair("mail$parts$$message.Message", "mail.Message"),
            pair("inner.T1", "door.T1"),
        ]);
        for (text, want) in [
            ("", ""),
            ("no name. None", "no name. None"),
            (
                "`mail$parts$$message.Message`, not inner.T1",
                "`mail.Message`, not door.T1",
            ),
            ("inner.T1 é inner.T1.", "door.T1 é door.T1."),
            (
                "inner.T12 xinner.T1 éinner.T1",
                "inner.T12 xinner.T1 éinner.T1",
            ),
            ("List[inner.T1]? — 1.5 ...", "List[door.T1]? — 1.5 ..."),
        ] {
            assert_eq!(by_known_names(text.to_string()), want);
        }
        known_as([]);
        assert_eq!(by_known_names("inner.T1".into()), "inner.T1");
    }

    #[test]
    fn ten_errors_at_once_and_how_many_are_left() {
        let mut sm = SourceMap::default();
        sm.add("a.bx".into(), "x\n".repeat(20));
        let one = |i: usize| Diag::new(format!("wrong {i}"), Span::new(2 * i, 2 * i + 1));
        let mut d = one(0);
        assert_eq!(sm.render(&d, false).matches("error: wrong").count(), 1);

        d.more = (1..10).map(one).collect();
        let text = sm.render(&d, false);
        assert_eq!(text.matches("error: wrong").count(), 10);
        assert!(!text.contains("more function"));

        d.more.push(one(10));
        assert!(sm
            .render(&d, false)
            .ends_with("\n1 more function with an error\n"));
        d.more.push(one(11));
        let text = sm.render(&d, false);
        assert_eq!(text.matches("error: wrong").count(), 10);
        assert!(text.ends_with("\n2 more functions with an error\n"));
    }

    #[test]
    fn a_module_in_a_folder_is_named_shortly() {
        let say = |t: &str, before: &str| without_folders(t.to_string(), before);
        assert_eq!(say("`models$$order.Order`", ""), "`order.Order`");
        assert_eq!(say("a$$b$$c.f and a$$b$$c.g", ""), "c.f and c.g");
        assert_eq!(say("a$$x.T, not b$$x.T", ""), "a.x.T, not b.x.T");
        assert_eq!(say("use b$$x.T", "a.x.T, not b.x.T"), "use b.x.T");
        assert_eq!(
            say("costs $$5, é$$ or $$body$$", ""),
            "costs $$5, é$$ or $$body$$"
        );
    }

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

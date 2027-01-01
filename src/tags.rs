//! `#[Tag(...)]`: labels on parts of the code, listed by `binx tags`.
//!
//! ```text
//! #[Tag(sql)]
//! let rows = db.query("select * from orders where city = $1", ["Montreal"])?
//!
//! #[Tag(sql, payments, title: "Refund an order", description: "Runs in the refund job")]
//! fn refund(db: postgres.Conn, id: Int) -> ! { ... }
//! ```
//!
//! A tag changes nothing in the program: the lexer checks it and keeps it as
//! a comment, so it can mark any line of code (a function, a type, a field, a
//! constant or one statement), `binx fmt` keeps it exactly as written, and it
//! costs nothing when the program runs. `binx tags` reads them back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::diag::{Diag, Span};

/// One `#[Tag(...)]`, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// Its names, in order: `sql`, `payments`.
    pub names: Vec<String>,
    pub title: String,
    pub description: String,
}

/// Where a tag is, and what it marks, for `binx tags`.
#[derive(Debug, Clone)]
pub struct Mark {
    pub tag: Tag,
    pub file: String,
    /// The tag's line, and the marked code's line (1 for the first).
    pub line: usize,
    pub code_line: usize,
    /// The line of code it marks, trimmed.
    pub marks: String,
    /// The function (or method) the marked line is in, if any.
    pub inside: String,
}

/// The options a tag takes besides its names.
const OPTIONS: &[&str] = &["title", "description"];

/// Reads `#[Tag(...)]` starting at `at` (the `#`) in `src`: the tag and the
/// index just past its `]`. Every check that doesn't need the code around it
/// is here: the names, the options, the brackets.
pub fn parse(src: &str, at: usize) -> Result<(Tag, usize), Diag> {
    let b = src.as_bytes();
    let open = at + "#[Tag".len();
    let err = |msg: String, s: usize, e: usize, help: &str| {
        Err(Diag::new(msg, Span::new(s, e.max(s + 1))).help(help.to_string()))
    };
    const SHAPE: &str = "a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: \"Refund an order\", description: \"...\")]`";
    if open >= b.len() || b[open] != b'(' {
        return err(
            "a tag needs at least one name in parentheses".into(),
            at,
            open,
            SHAPE,
        );
    }

    let mut tag = Tag {
        names: Vec::new(),
        title: String::new(),
        description: String::new(),
    };
    let mut seen_option: Vec<String> = Vec::new();
    let mut i = open + 1;
    let skip = |i: &mut usize| {
        while *i < b.len() && (b[*i] == b' ' || b[*i] == b'\t') {
            *i += 1;
        }
    };
    loop {
        skip(&mut i);
        let start = i;
        while i < b.len()
            && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'-' || b[i] == b'.')
        {
            i += 1;
        }
        let word = &src[start..i];
        if word.is_empty() {
            if i < b.len() && b[i] == b')' && tag.names.is_empty() {
                return err("a tag needs at least one name".into(), at, i + 1, SHAPE);
            }
            let what = if i >= b.len() || b[i] == b'\n' {
                "the line ends first".to_string()
            } else {
                format!(
                    "`{}` comes first",
                    &src[i..i + src[i..].chars().next().map_or(1, |c| c.len_utf8())]
                )
            };
            return err(
                format!("a tag name or option was expected here, but {what}"),
                i,
                i + 1,
                SHAPE,
            );
        }
        skip(&mut i);
        if i < b.len() && b[i] == b':' {
            // An option: `title: "..."`.
            if !OPTIONS.contains(&word) {
                return err(
                    format!("a tag has no option `{word}`"),
                    start,
                    i,
                    "a tag takes `title:` and `description:`, each once, after its names",
                );
            }
            if seen_option.iter().any(|o| o == word) {
                return err(
                    format!("`{word}:` is written twice in this tag"),
                    start,
                    i,
                    "once is enough: remove one",
                );
            }
            seen_option.push(word.to_string());
            i += 1;
            skip(&mut i);
            if i >= b.len() || b[i] != b'"' {
                return err(
                    format!("`{word}:` takes text in quotes"),
                    i,
                    i + 1,
                    "like `title: \"Orders by city\"`",
                );
            }
            let (text, end) = quoted(src, i)?;
            if text.trim().is_empty() {
                return err(
                    format!("`{word}:` is empty"),
                    i,
                    end,
                    "write something, or leave the option out",
                );
            }
            i = end;
            if word == "title" {
                tag.title = text;
            } else {
                tag.description = text;
            }
        } else {
            if !seen_option.is_empty() {
                return err(
                    format!("the tag name `{word}` comes after an option"),
                    start,
                    i,
                    "write the names first, then `title:` and `description:`: `#[Tag(sql, payments, title: \"...\")]`",
                );
            }
            let first_ok = word.as_bytes()[0].is_ascii_lowercase();
            let rest_ok = word.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-' || c == b'.'
            });
            if !first_ok || !rest_ok {
                return err(
                    format!("`{word}` isn't a tag name"),
                    start,
                    i,
                    "a tag name is in lowercase letters, digits, `_`, `-` and `.`, and starts with a letter: `sql`, `payments`, `db.read`",
                );
            }
            if tag.names.iter().any(|n| n == word) {
                return err(
                    format!("the tag `{word}` is written twice"),
                    start,
                    i,
                    "once is enough: remove one",
                );
            }
            tag.names.push(word.to_string());
        }
        skip(&mut i);
        if i < b.len() && b[i] == b',' {
            i += 1;
            continue;
        }
        if i + 1 < b.len() && b[i] == b')' && b[i + 1] == b']' {
            return Ok((tag, i + 2));
        }
        if i < b.len() && b[i] == b')' {
            return err("a tag ends with `)]`".into(), i, i + 1, SHAPE);
        }
        return err("a comma or `)]` was expected here".into(), i, i + 1, SHAPE);
    }
}

/// A string in double quotes at `at`: its text (with `\"` and `\\` read)
/// and the index past its closing quote. On one line.
fn quoted(src: &str, at: usize) -> Result<(String, usize), Diag> {
    let b = src.as_bytes();
    let mut out = String::new();
    let mut i = at + 1;
    let mut from = i;
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'"' => {
                out.push_str(&src[from..i]);
                return Ok((out, i + 1));
            }
            b'\\' if i + 1 < b.len() && (b[i + 1] == b'"' || b[i + 1] == b'\\') => {
                out.push_str(&src[from..i]);
                out.push(b[i + 1] as char);
                i += 2;
                from = i;
            }
            _ => i += 1,
        }
    }
    Err(
        Diag::new("this text is never closed", Span::new(at, i.max(at + 1)))
            .help("end it with `\"` on the same line"),
    )
}

/// The checks that need the code around a tag at `at` ending at `end`: on
/// its own line, and above a line of code in the same block.
pub fn check_place(src: &str, at: usize, end: usize, in_brackets: bool) -> Result<(), Diag> {
    let b = src.as_bytes();
    let line_start = src[..at].rfind('\n').map_or(0, |p| p + 1);
    let own_line = src[line_start..at].bytes().all(|c| c == b' ' || c == b'\t');
    let line_end = src[end..].find('\n').map_or(src.len(), |p| end + p);
    let after = src[end..line_end].trim();
    if !own_line || !(after.is_empty() || after.starts_with("//")) {
        return Err(Diag::new("a tag goes on its own line", Span::new(at, end))
            .help("put what it marks on the next line: `#[Tag(sql)]`, then the code"));
    }
    if in_brackets {
        return Err(Diag::new(
            "a tag can't go inside `(...)` or `[...]`",
            Span::new(at, end),
        )
        .help("put it above the whole statement or declaration"));
    }
    // What comes next, past blank lines, comments and other attributes.
    let mut i = line_end;
    loop {
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\r' || b[i] == b'\n') {
            i += 1;
        }
        let rest = &src[i..];
        if rest.starts_with("//") || (rest.starts_with('#') && !rest.starts_with("#[")) {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |p| p + 2);
        } else if rest.starts_with("#[") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else {
            break;
        }
    }
    if i >= b.len() || b[i] == b'}' {
        return Err(
            Diag::new("this tag marks nothing", Span::new(at, end)).help(
                "a tag goes on the line above what it marks: a function, a type, a field, a constant or a statement",
            ),
        );
    }
    Ok(())
}

/// Every tag in `src` (which lexes), with what it marks.
pub fn marks_in(file: &str, src: &str) -> Result<Vec<Mark>, Diag> {
    let (_, comments) = crate::lexer::lex_with_comments(src)?;
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for c in comments {
        if !src[c.start..].starts_with("#[Tag") {
            continue;
        }
        let (tag, end) = parse(src, c.start)?;
        let line = src[..c.start].matches('\n').count() + 1;
        // The marked line: the first after it that is code.
        let mut n = src[..end].matches('\n').count() + 1;
        let mut marks = String::new();
        let mut code_line = 0;
        let mut in_block_comment = false;
        while n < lines.len() {
            let t = lines[n].trim();
            n += 1;
            if in_block_comment {
                in_block_comment = !t.contains("*/");
                continue;
            }
            if t.is_empty() || t.starts_with("//") || t.starts_with('#') {
                continue;
            }
            if t.starts_with("/*") {
                in_block_comment = !t.contains("*/");
                continue;
            }
            marks = short(t);
            code_line = n;
            break;
        }
        let indent = lines[line - 1].len() - lines[line - 1].trim_start().len();
        out.push(Mark {
            tag,
            file: file.to_string(),
            line,
            code_line,
            marks,
            inside: enclosing_fn(&lines, line - 1, indent),
        });
    }
    Ok(out)
}

/// A line cut to 80 characters.
fn short(line: &str) -> String {
    if line.chars().count() <= 80 {
        return line.to_string();
    }
    let cut: String = line.chars().take(77).collect();
    format!("{cut}...")
}

/// The name of the function a line at `indent` is inside: the nearest line
/// above, less indented, declaring one.
fn enclosing_fn(lines: &[&str], at: usize, indent: usize) -> String {
    if indent == 0 {
        return String::new();
    }
    let mut want = indent;
    let mut i = at;
    while i > 0 {
        i -= 1;
        let l = lines[i];
        let t = l.trim_start();
        if t.is_empty() {
            continue;
        }
        let ind = l.len() - t.len();
        if ind >= want {
            continue;
        }
        want = ind;
        let t = t.strip_prefix("private ").unwrap_or(t);
        let t = t.strip_prefix("var ").unwrap_or(t);
        if let Some(rest) = t.strip_prefix("fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            // A method: its type is the nearest `type` above, less indented.
            if ind > 0 {
                for j in (0..i).rev() {
                    let u = lines[j].trim_start();
                    if !u.is_empty() && lines[j].len() - u.len() < ind {
                        if let Some(r) = u.strip_prefix("type ") {
                            let ty: String = r
                                .chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            return format!("{ty}.{name}");
                        }
                        break;
                    }
                }
            }
            return name;
        }
        // Right inside a type: a field or a method of it.
        if let Some(r) = t.strip_prefix("type ") {
            if want + 2 > indent || ind == 0 {
                let ty: String = r
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                return ty;
            }
        }
        if ind == 0 {
            return String::new();
        }
    }
    String::new()
}

/// The `.bx` files under `dir`, sorted; `all` also looks in downloaded
/// packages (`.binx/`). Hidden folders, `target` and `node_modules` are
/// skipped.
fn files(dir: &Path, all: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if crate::is_folder(&e) {
                let skip = matches!(name.as_str(), "target" | "node_modules" | "vendor")
                    || (name.starts_with('.') && !(all && name == ".binx"));
                if !skip {
                    stack.push(p);
                }
            } else if name.ends_with(".bx") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// `binx tags`: what `run` prints, or its failure and exit code 1.
pub fn cmd(args: &[String]) {
    if let Err(e) = run(args) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// `binx tags [names...] [--json] [--all] [--in folder]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut names: Vec<String> = Vec::new();
    let mut json = false;
    let mut all = false;
    let mut dir = PathBuf::from(".");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--in" => {
                i += 1;
                let Some(d) = args.get(i) else {
                    return Err("binx tags: --in needs a folder: binx tags --in src".into());
                };
                dir = PathBuf::from(d);
                if !dir.is_dir() {
                    return Err(format!("binx tags: {d} isn't a folder"));
                }
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            a if a.starts_with('-') => {
                crate::mistyped(format!("binx tags: no option {a}\n\n{HELP}"));
            }
            a => names.push(a.to_string()),
        }
        i += 1;
    }

    let mut marks = Vec::new();
    for f in files(&dir, all) {
        let Ok(src) = std::fs::read_to_string(&f) else {
            continue;
        };
        if !src.contains("#[Tag") {
            continue;
        }
        let shown = f
            .strip_prefix(&dir)
            .unwrap_or(&f)
            .to_string_lossy()
            .to_string();
        match marks_in(&shown, &src) {
            Ok(m) => marks.extend(m),
            Err(d) => {
                let line = src[..d.span.start.min(src.len())].matches('\n').count() + 1;
                return Err(format!(
                    "binx tags: {shown}:{line}: {} (run `binx check {shown}` for the details)",
                    d.msg
                ));
            }
        }
    }

    let chosen: Vec<&Mark> = marks
        .iter()
        .filter(|m| names.iter().all(|n| m.tag.names.contains(n)))
        .collect();

    if json {
        let items: Vec<String> = chosen.iter().map(|m| mark_json(m)).collect();
        println!("[{}]", items.join(","));
        return Ok(());
    }

    if names.is_empty() {
        if marks.is_empty() {
            println!("No tags in this project. Mark code with `#[Tag(sql)]` on the line above it.");
            return Ok(());
        }
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for m in &marks {
            for n in &m.tag.names {
                *count.entry(n.as_str()).or_default() += 1;
            }
        }
        let width = count.keys().map(|k| k.len()).max().unwrap_or(0);
        println!("Tags in this project:");
        for (n, c) in &count {
            let places = if *c == 1 { "place" } else { "places" };
            println!("  {n:<width$}  {c} {places}");
        }
        let first = count.keys().next().copied().unwrap_or("sql");
        println!("\nWhere one is used: binx tags {first}");
        return Ok(());
    }

    let wanted = names.join(" and ");
    if chosen.is_empty() {
        let known: Vec<String> = {
            let mut k: Vec<String> = marks.iter().flat_map(|m| m.tag.names.clone()).collect();
            k.sort();
            k.dedup();
            k
        };
        if known.is_empty() {
            println!("No code is tagged {wanted}: this project has no tags.");
        } else {
            println!(
                "No code is tagged {wanted}. Tags used: {}.",
                known.join(", ")
            );
        }
        return Ok(());
    }
    let places = if chosen.len() == 1 { "place" } else { "places" };
    println!("Tagged {wanted}: {} {places}\n", chosen.len());
    for m in &chosen {
        let at = format!("{}:{}", m.file, m.code_line);
        let inside = if m.inside.is_empty() {
            String::new()
        } else {
            format!("   (in {})", m.inside)
        };
        println!("  {at}  {}{inside}", m.marks);
        let others: Vec<&String> = m.tag.names.iter().filter(|n| !names.contains(n)).collect();
        if !m.tag.title.is_empty() {
            println!("      {}", m.tag.title);
        }
        if !m.tag.description.is_empty() {
            println!("      {}", m.tag.description);
        }
        if !others.is_empty() {
            let o: Vec<&str> = others.iter().map(|s| s.as_str()).collect();
            println!("      also tagged {}", o.join(", "));
        }
    }
    Ok(())
}

const HELP: &str =
    "binx tags                  every tag in this project, with how many places use it
binx tags sql              where code is tagged sql: file:line, the line, its title and description
binx tags sql payments     code tagged with all of these
  --json                   the same as JSON, for tools and editors
  --all                    look in downloaded packages (.binx/) too
  --in <folder>            look in another folder than this one

Mark code with #[Tag(name)] on the line above it, as in
  #[Tag(sql, title: \"Orders by city\")]
  let rows = db.query(\"select * from orders where city = $1\", [city])?";

fn mark_json(m: &Mark) -> String {
    let names: Vec<String> = m.tag.names.iter().map(|n| json_str(n)).collect();
    format!(
        "{{\"tags\":[{}],\"title\":{},\"description\":{},\"file\":{},\"line\":{},\"tag_line\":{},\"marks\":{},\"in\":{}}}",
        names.join(","),
        json_str(&m.tag.title),
        json_str(&m.tag.description),
        json_str(&m.file),
        m.code_line,
        m.line,
        json_str(&m.marks),
        json_str(&m.inside)
    )
}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

//! `binx explain <error>`: an error message explained, from the errors page
//! (docs/errors.md, built into binx so it works offline). Each entry shows a
//! small program that causes the error, what binx prints, and the fix.
//!
//! The error can be given as its text, or part of it, as printed:
//! `binx explain "a closure can't change"`. Names in backquotes are your own
//! (a variable, a type), so they're matched loosely.

use crate::fail;

/// The errors page, as built into binx.
const ERRORS: &str = include_str!("../docs/errors.md");

/// Where the page is online.
const ONLINE: &str = "https://binx-lang.org/docs/errors";

struct Entry<'a> {
    group: &'a str,
    title: &'a str,
    body: &'a str,
}

fn entries() -> Vec<Entry<'static>> {
    let mut out = Vec::new();
    let mut group = "";
    let mut current: Option<(&str, usize)> = None;
    let mut offset = 0;
    let close = |current: &mut Option<(&'static str, usize)>,
                 end: usize,
                 group: &'static str,
                 out: &mut Vec<Entry<'static>>| {
        if let Some((title, start)) = current.take() {
            out.push(Entry {
                group,
                title,
                body: ERRORS[start..end].trim(),
            });
        }
    };
    for line in ERRORS.split_inclusive('\n') {
        if let Some(g) = line.strip_prefix("## ") {
            close(&mut current, offset, group, &mut out);
            group = g.trim();
        } else if let Some(t) = line.strip_prefix("### ") {
            close(&mut current, offset, group, &mut out);
            current = Some((t.trim(), offset + line.len()));
        }
        offset += line.len();
    }
    close(&mut current, ERRORS.len(), group, &mut out);
    out
}

/// Lower case, and every name in backquotes replaced by one marker: the
/// page's `total` and your `count` are the same message.
fn shape(s: &str) -> String {
    let mut out = String::new();
    let mut in_name = false;
    for c in s.chars() {
        match c {
            '`' => {
                in_name = !in_name;
                if in_name {
                    out.push('#');
                }
            }
            _ if in_name => {}
            _ => out.extend(c.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '#')
        .filter(|w| w.len() > 1)
        .map(str::to_string)
        .collect()
}

/// How well an entry's title matches what was asked: the whole message
/// beats most of its words, and the page's own names (`time.zone`) count
/// when they're typed too.
fn score(title: &str, query: &str) -> usize {
    let raw = |s: &str| {
        s.replace('`', "")
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let exact = score_shaped(&raw(title), &raw(query));
    let loose = score_shaped(&shape(title), &shape(query));
    // An exact name beats a loosened one by a little.
    (exact + exact / 100).max(loose)
}

fn score_shaped(t: &str, q: &str) -> usize {
    let (t, q) = (t.to_string(), q.to_string());
    if t == q {
        return 10_000;
    }
    if t.contains(&q) || q.contains(&t) {
        return 5_000 + q.len().min(t.len());
    }
    let tw = words(&t);
    let qw = words(&q);
    if qw.is_empty() {
        return 0;
    }
    let found = qw.iter().filter(|w| tw.contains(w)).count();
    // Most of the words, or nothing.
    if found * 10 < qw.len() * 6 {
        return 0;
    }
    found * 100 / qw.len()
}

/// Whether the errors page has this message.
pub fn has_entry(msg: &str) -> bool {
    entries().iter().any(|e| score(e.title, msg) >= 5_000)
}

macro_rules! outln {
    ($out:ident, $($t:tt)*) => {{
        use std::fmt::Write as _;
        let _ = writeln!($out, $($t)*);
    }};
}

pub fn run(args: &[String]) {
    let mut out = String::new();
    explain(args, &mut out);
    use std::io::Write as _;
    let _ = std::io::stdout().write_all(out.as_bytes());
}

fn explain(args: &[String], out: &mut String) {
    let query = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let list = args.iter().any(|a| a == "--list");
    let all = entries();
    if list {
        let mut group = "";
        for e in &all {
            if e.group != group {
                group = e.group;
                outln!(out, "\n{group}");
            }
            outln!(out, "  {}", e.title.replace('`', ""));
        }
        return;
    }
    let query = query.trim().trim_start_matches("error:").trim();
    if query.is_empty() {
        crate::mistyped("`binx explain` needs an error message, or part of one: binx explain \"a closure can't change\" (`binx explain --list` lists them all)");
    }
    let mut scored: Vec<(usize, &Entry)> = all
        .iter()
        .map(|e| (score(e.title, query), e))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    let Some(&(best, _)) = scored.first() else {
        fail(format!(
            "no error matches \"{query}\": try a few words from it, or see them all with `binx explain --list` or at {ONLINE}"
        ));
    };
    // Only some words in common: it may be another error, so it says so.
    if best < 5_000 {
        outln!(
            out,
            "No entry has this message. The closest one, which may be about something else:\n"
        );
    }
    // The best match, and others as good (one message with several causes).
    let shown: Vec<&Entry> = scored
        .iter()
        .take_while(|(s, _)| *s == best)
        .take(3)
        .map(|(_, e)| *e)
        .collect();
    for (i, e) in shown.iter().enumerate() {
        if i > 0 {
            outln!(out, "\n{}\n", "-".repeat(60));
        }
        outln!(out, "{} ({})\n", e.title.replace('`', ""), e.group);
        outln!(out, "{}", plain(e.body));
    }
    let others: Vec<&str> = scored
        .iter()
        .skip(shown.len())
        .take(5)
        .map(|(_, e)| e.title)
        .collect();
    if !others.is_empty() {
        outln!(
            out,
            "\nAlso close (`binx explain \"...\"` with one of these):"
        );
        for t in others {
            outln!(out, "  {}", t.replace('`', ""));
        }
    }
    outln!(out, "\nOnline: {ONLINE}");
}

/// The entry's Markdown for a terminal: code fences become indented blocks.
fn plain(md: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in md.lines() {
        if line.starts_with("```") {
            code = !code;
            if code {
                let lang = line.trim_start_matches('`');
                out.push_str(if lang == "binx" {
                    "This program:\n\n"
                } else {
                    "gives:\n\n"
                });
            } else {
                out.push('\n');
            }
            continue;
        }
        if code {
            out.push_str("    ");
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_has_a_program_and_its_output() {
        let all = entries();
        assert!(all.len() > 300, "{}", all.len());
        for e in &all {
            assert!(
                e.body.contains("```binx") && e.body.contains("```text"),
                "{}",
                e.title
            );
        }
    }

    #[test]
    fn names_are_matched_loosely() {
        assert_eq!(
            score(
                "a closure can't change `total`: it works",
                "a closure can't change `count`: it works"
            ),
            10_000
        );
        assert!(
            score(
                "a closure can't change `total`: it works on its own copy",
                "closure can't change"
            ) > 5_000
        );
        assert_eq!(
            score("a closure can't change `total`", "time zone parentheses"),
            0
        );
    }
}

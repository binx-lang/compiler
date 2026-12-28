//! The standard library's public functions, types and constants, one by one,
//! as listed in tests/std_api.txt: none disappears or changes by accident.
//! docs/stability.md promises it.
//!
//! A new function adds a line; that's always fine. A line that goes or
//! changes breaks somebody's code: after the first release, it needs a new
//! edition and a rewrite in `binx upgrade --fix`. To write the list again:
//!
//!   BINX_UPDATE_DOCS=1 cargo test --release --test std_api

use std::fs;

/// The public declarations of a module, in the order they're written (the
/// order of a type's fields matters: they can be given by position).
fn public(module: &str, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    // The type or enum around a line, and whether it's private.
    let mut inside: Option<(String, bool)> = None;
    let mut settings = String::new();
    let mut lines = src.lines();
    let mut comment = false;
    while let Some(line) = lines.next() {
        let text = line.trim();
        if comment || text.starts_with("/*") {
            comment = !text.contains("*/");
            continue;
        }
        let depth = line.len() - line.trim_start().len();
        if depth == 0 && text == "}" {
            inside = None;
            continue;
        }
        if depth > 2 || (depth == 2 && inside.is_none()) {
            continue;
        }
        if text.starts_with('@') {
            settings = format!("{text} ");
            continue;
        }
        if text.is_empty() || text.starts_with("//") || text.starts_with(['}', ')']) {
            continue;
        }
        let with = std::mem::take(&mut settings);
        // `@ignorable` is part of the promise; `@inline` is only speed.
        let with = if with.contains("@ignorable") {
            "@ignorable "
        } else {
            ""
        };
        let bare = text.strip_prefix("private ").unwrap_or(text);
        let private = bare != text;
        let word = |w: &str| bare.starts_with(w);
        let full = |name: &str| match &inside {
            Some((t, _)) => format!("{module}.{t}.{name}"),
            None => format!("{module}.{name}"),
        };
        if word("fn ") || word("var fn ") {
            // The whole head, over as many lines as it takes.
            let mut head = bare.to_string();
            while !head.contains('{') {
                let Some(more) = lines.next() else { break };
                head = format!("{head} {}", more.trim());
            }
            let head = head.split('{').next().unwrap().trim().to_string();
            let (kind, rest) = head.split_once("fn ").unwrap();
            if !private && !inside.as_ref().is_some_and(|(_, p)| *p) {
                out.push(format!("{with}{kind}fn {}", full(rest)));
            }
        } else if depth == 0 && (word("type ") || word("enum ")) {
            let (kind, rest) = bare.split_once(' ').unwrap();
            let name = rest.split([' ', '{', '[']).next().unwrap();
            if !private {
                out.push(format!("{kind} {module}.{name}"));
            }
            if !text.ends_with('}') {
                inside = Some((name.to_string(), private));
            }
        } else if word("let ") && depth == 0 {
            if !private {
                let name = bare[4..].split(['=', ':']).next().unwrap().trim();
                out.push(format!("let {module}.{name}"));
            }
        } else if matches!(&inside, Some((_, false))) && !private {
            // A field, or an enum's case.
            let what = text
                .split("//")
                .next()
                .unwrap()
                .trim()
                .trim_end_matches(',');
            out.push(format!("  {}", full(what)));
        }
    }
    out
}

#[test]
fn nothing_public_disappears() {
    let mut files: Vec<_> = fs::read_dir("std")
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bx"))
        .collect();
    files.sort();
    let mut now = Vec::new();
    for f in &files {
        let module = f.file_stem().unwrap().to_string_lossy().into_owned();
        now.extend(public(&module, &fs::read_to_string(f).unwrap()));
    }
    assert!(
        now.len() > 300,
        "only {} found: is the reader wrong?",
        now.len()
    );
    let path = "tests/std_api.txt";
    if std::env::var("BINX_UPDATE_DOCS").is_ok() {
        fs::write(path, now.join("\n") + "\n").unwrap();
    }
    let known = fs::read_to_string(path).unwrap_or_default();
    let known: Vec<&str> = known.lines().collect();
    let gone: Vec<&&str> = known
        .iter()
        .filter(|l| !now.iter().any(|n| n == **l))
        .collect();
    assert!(
        gone.is_empty(),
        "these changed or are gone from the standard library, which breaks the code that uses them (docs/stability.md):\n{gone:#?}\nif that's meant, run `BINX_UPDATE_DOCS=1 cargo test --release --test std_api` and say it in CHANGELOG.md"
    );
    assert!(
        now == known,
        "the standard library has something new: run `BINX_UPDATE_DOCS=1 cargo test --release --test std_api`"
    );
}

#[test]
fn the_reader_sees_what_is_public() {
    let src = "/*\n  fn not_this() {}\n*/\nextern fn bx_x(a: Int) -> Int\n\nlet MOST = 5\nprivate let LEAST = 1\n\ntype Car {\n  city: String = \"Laval\"  // where\n\n  fn go(self, to: String) -> Bool {\n    true\n  }\n\n  private fn stop(self) {\n  }\n}\n\nprivate type Hidden {\n  a: Int\n\n  fn b(self) {\n  }\n}\n\n@ignorable\nfn drive(\n  c: Car,\n  km: Int,\n) -> Bool {\n  let x = 1\n  true\n}\n\nprivate fn inner() {\n}\n";
    assert_eq!(
        public("m", src),
        [
            "let m.MOST",
            "type m.Car",
            "  m.Car.city: String = \"Laval\"",
            "fn m.Car.go(self, to: String) -> Bool",
            "@ignorable fn m.drive( c: Car, km: Int, ) -> Bool",
        ]
    );
}

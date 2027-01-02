//! The examples in docs/*.md compile, and every function of the standard
//! library the docs name exists: a page can't teach what BinX refuses.
//!
//! Many examples are a few lines that use a `price` or a `User` from around
//! them. What an example lacks comes from an earlier one on its page, or
//! from tests/docs/context.txt.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Examples that don't compile here on purpose: the page, some text from the
/// example, and why.
const APART: &[(&str, &str, &str)] = &[
    (
        "attributes.md",
        "fn query(self, sql: String",
        "a method shown without its type",
    ),
    ("attributes.md", "import postgres", "uses a package"),
    ("web.md", "import quic", "uses a package"),
    ("language.md", "// error:", "shows an error"),
    ("language.md", "queue.job(", "uses a package"),
    ("language.md", "payments.charge(", "uses a package"),
    ("language.md", "cobol.packed(", "uses a package"),
    ("language.md", "shapes", "a module of two files"),
    (
        "language.md",
        "return r.next()",
        "lines shown one by one (tests/regressions/changing_answers.bx)",
    ),
    (
        "language.md",
        "import mail",
        "a package with inner files (tests/exports.rs)",
    ),
    (
        "language.md",
        "import models.{Order, OrderLine}",
        "files in folders (tests/folders.rs)",
    ),
    (
        "attributes.md",
        "import framework.{Model}",
        "a mark from a package (tests/marks.rs)",
    ),
    (
        "language.md",
        "observability_helpers",
        "a module of two files",
    ),
    (
        "language.md",
        "\"/\" -> http.text(\"home\")",
        "a `match` that is a function's result",
    ),
    (
        "generics-and-interfaces.md",
        "import shipping",
        "a type of another file (tests/interfaces.rs)",
    ),
    ("packages.md", "import money", "uses a package"),
    ("packages.md", "import rui_payments", "uses two packages"),
    ("protobuf.md", "_pb", "uses generated code"),
    ("protobuf.md", "import protobuf", "uses a package"),
    ("speed.md", "import report", "a module of two files"),
    ("testing.md", "import money", "a module of two files"),
    ("testing.md", "import order", "a module of two files"),
    ("testing.md", "cobol.packed(", "uses a package"),
    ("testing.md", "postgres.connect(", "uses a package"),
];

// ------------------------------------------------------------------ pages

fn pages() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = fs::read_dir("docs")
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            (name, fs::read_to_string(&p).unwrap())
        })
        // errors.md is written by tests/errors.rs, the two specs' examples
        // are run by tests/spec.rs, those with C code by tests/native.rs,
        // and the roadmap speaks of the past.
        .filter(|(n, _)| {
            !["errors.md", "roadmap.md", "c-libraries.md"].contains(&n.as_str())
                && !n.starts_with("spec-")
        })
        .collect();
    out.sort();
    out
}

/// The blocks of BinX code of a page, with their line.
fn blocks(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((n, line)) = lines.next() {
        let Some(lang) = line.strip_prefix("```") else {
            continue;
        };
        let code: Vec<&str> = lines
            .by_ref()
            .map(|(_, l)| l)
            .take_while(|l| !l.starts_with("```"))
            .collect();
        if (lang.is_empty() || lang == "binx") && is_code(&code) {
            out.push((n + 1, code.join("\n") + "\n"));
        }
    }
    out
}

/// BinX, and not a command, what a program prints, or a diff.
fn is_code(code: &[&str]) -> bool {
    let starts = |l: &str, words: &[&str]| words.iter().any(|w| l.trim_start().starts_with(w));
    code.iter().any(|l| {
        starts(
            l,
            &[
                "fn ",
                "private fn ",
                "let ",
                "var ",
                "import ",
                "type ",
                "enum ",
                "interface ",
                "extend ",
                "print(",
                "spawn ",
                "match ",
                "for ",
                "if ",
                "while ",
            ],
        )
    }) && !code.iter().any(|l| {
        l.starts_with(['{', '-', '+'])
            || starts(
                l,
                &[
                    "$ ", "binx ", "✓", "✗", "error:", "warning:", "panic", "--> ", "curl ",
                    "docker ",
                ],
            )
    })
}

// ----------------------------------------------------------- declarations

/// The name a line at the left margin declares.
fn declares(line: &str) -> Option<String> {
    // `extend http.Request {` declares methods, under no name of its own.
    if line.starts_with("extend ") {
        return Some(line.trim_end_matches([' ', '{']).to_string());
    }
    let line = line.strip_prefix("private ").unwrap_or(line);
    let rest = ["fn ", "type ", "enum ", "interface ", "let "]
        .iter()
        .find_map(|w| line.strip_prefix(w))?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    // `let price = 1` is a line of a function; `let MAX = 50` a constant.
    let small = line.starts_with("let ") && name.chars().any(|c| c.is_lowercase());
    (!small).then_some(name)
}

/// An example's declarations, by name ("" for its imports), and the lines
/// that belong in a function.
fn split(code: &str) -> (Vec<(String, String)>, Vec<String>) {
    let (mut top, mut body) = (Vec::new(), Vec::new());
    let mut before = String::new();
    let mut lines = code.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("import ") {
            top.push((String::new(), format!("{line}\n")));
        } else if line.starts_with(['@', '#']) {
            before += &format!("{line}\n");
        } else if let Some(name) = declares(line) {
            let mut text = std::mem::take(&mut before) + line + "\n";
            let bare = line.split("//").next().unwrap().trim_end();
            if bare.ends_with(['{', '(', '[']) {
                for l in lines.by_ref() {
                    text += &format!("{l}\n");
                    // `) -> T {` goes on.
                    if l.starts_with(['}', ')', ']']) && !l.trim_end().ends_with('{') {
                        break;
                    }
                }
            }
            top.push((name, text));
        } else {
            body.push(std::mem::take(&mut before) + line);
        }
    }
    (top, body)
}

fn context() -> HashMap<String, String> {
    let text = fs::read_to_string("tests/docs/context.txt").unwrap();
    let mut out = HashMap::new();
    for part in text.split("\n=== ").skip(1) {
        let (names, code) = part.split_once('\n').unwrap();
        for n in names.split_whitespace() {
            out.insert(n.to_string(), code.trim_end().to_string() + "\n");
        }
    }
    out
}

// -------------------------------------------------------------- compiling

fn check(file: &Path) -> Option<String> {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["check", file.to_str().unwrap()])
        .output()
        .unwrap();
    (!o.status.success()).then(|| String::from_utf8_lossy(&o.stderr).to_string())
}

/// The name an error says is missing.
fn missing(error: &str) -> Option<String> {
    let quoted = |s: &str| s.split('`').nth(1).map(str::to_string);
    if error.starts_with("a field's default must be a fixed value")
        || error.starts_with("unknown type `")
        || error.ends_with("is not declared")
        || error.ends_with("is not defined")
        || error.ends_with("is not imported")
    {
        return quoted(error);
    }
    None
}

/// Compiles an example, adding what it lacks until nothing is missing.
/// Gives what's wrong with it.
fn problem(
    file: &Path,
    page: &str,
    code: &str,
    earlier: &HashMap<String, String>,
    context: &HashMap<String, String>,
) -> Option<String> {
    // `...` stands for code left out.
    let code: String = code
        .lines()
        .map(|l| {
            let bare = l.split("//").next().unwrap().trim();
            match bare {
                "..." => l.replacen("...", "panic(\"...\")", 1) + "\n",
                _ => l.replace("{ ... }", "{ panic(\"...\") }") + "\n",
            }
        })
        .collect();
    let (top, mut body) = split(&code);
    let has = |n: &str| top.iter().any(|(name, _)| name == n);
    let test = top.iter().any(|(n, _)| n.starts_with("test_")) && !has("main");
    let loose = body
        .iter()
        .any(|l| !l.trim().is_empty() && !l.starts_with("//") && !l.starts_with("/*"));
    if !loose {
        body.clear();
    }
    let file = file.with_file_name(format!(
        "{}{}.bx",
        file.file_stem().unwrap().to_string_lossy(),
        if test { "_test" } else { "" }
    ));

    let mut imports = BTreeMap::new();
    let mut given: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    loop {
        let mut src: String = imports.keys().map(|m| format!("import {m}\n")).collect();
        src.extend(top.iter().map(|(_, t)| format!("{t}\n")));
        src.extend(given.iter().map(|t| format!("{t}\n")));
        let inside: String = lines
            .iter()
            .chain(&body)
            .flat_map(|t| t.lines())
            .map(|l| format!("  {l}\n"))
            .collect();
        if loose || (!has("main") && !test) {
            let name = if has("main") { "also" } else { "main" };
            src += &format!("fn {name}() -> ! {{\n{inside}  print(\"\")\n}}\n");
        }
        fs::write(&file, &src).unwrap();
        let out = check(&file)?;
        let errors: Vec<&str> = out
            .lines()
            .filter_map(|l| l.strip_prefix("error: "))
            .collect();
        let Some(name) = errors.iter().find_map(|e| missing(e)) else {
            // A few lines needn't use every variable they show.
            let wrong: Vec<&&str> = errors
                .iter()
                .filter(|e| !e.ends_with("never used"))
                .collect();
            return (errors.is_empty() || !wrong.is_empty()).then(|| out.clone());
        };
        if Path::new(&format!("std/{name}.bx")).exists() && !imports.contains_key(&name) {
            imports.insert(name, ());
            continue;
        }
        let Some(text) = context
            .get(&format!("{page}:{name}"))
            .or_else(|| earlier.get(&name))
            .or_else(|| context.get(&name))
        else {
            return Some(out);
        };
        let small = text.starts_with("var ")
            || text
                .strip_prefix("let ")
                .is_some_and(|r| r.starts_with(|c: char| c.is_lowercase()));
        let list = if small { &mut lines } else { &mut given };
        if list.contains(text) {
            return Some(out);
        }
        list.insert(0, text.clone());
    }
}

#[test]
fn examples_compile() {
    let dir: PathBuf = std::env::temp_dir().join(format!("binx-docs-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let context = context();
    let mut jobs = Vec::new();
    let mut used = HashSet::new();
    for (page, text) in pages() {
        let mut earlier: HashMap<String, String> = HashMap::new();
        for (line, code) in blocks(&text) {
            let apart = APART
                .iter()
                .position(|(p, t, _)| *p == page && code.contains(t));
            match apart {
                Some(i) => {
                    used.insert(i);
                }
                None => jobs.push((page.clone(), line, code.clone(), earlier.clone())),
            }
            earlier.extend(
                split(&code)
                    .0
                    .into_iter()
                    .filter(|(n, _)| !n.is_empty() && n != "main"),
            );
        }
    }
    for (i, (page, text, _)) in APART.iter().enumerate() {
        assert!(
            used.contains(&i),
            "no example of docs/{page} has `{text}` anymore: take it out of APART"
        );
    }
    assert!(jobs.len() > 150, "only {} examples found", jobs.len());

    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((page, line, code, earlier)) =
                    jobs.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let file = dir.join(format!("{}_{line}", page.replace(['.', '-'], "_")));
                    if let Some(e) = problem(&file, page, code, earlier, &context) {
                        wrong
                            .lock()
                            .unwrap()
                            .push(format!("docs/{page}:{line}\n{e}"));
                    }
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "{} examples don't compile. A name from around an example goes in tests/docs/context.txt.\n\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    let _ = fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ names

/// `module.name(` in the docs and the skills is a function that exists.
#[test]
fn library_functions_in_the_docs_exist() {
    let mut library: HashMap<String, HashSet<String>> = HashMap::new();
    for e in fs::read_dir("std").unwrap() {
        let p = e.unwrap().path();
        let module = p.file_stem().unwrap().to_string_lossy().to_string();
        let src = fs::read_to_string(&p).unwrap();
        let names = src
            .lines()
            .filter_map(|l| match l.strip_prefix("  ") {
                // A case of an enum: `Graceful(seconds: Int)`.
                Some(case) if case.starts_with(char::is_uppercase) => {
                    case.split('(').next().map(str::to_string)
                }
                Some(_) => None,
                None => declares(l.strip_prefix("extern ").unwrap_or(l)),
            })
            .collect();
        library.insert(module, names);
    }
    // The compiler makes these for the type they're given.
    library.get_mut("env").unwrap().insert("settings".into());
    library.get_mut("json").unwrap().insert("decode".into());
    library
        .get_mut("json")
        .unwrap()
        .insert("decode_strict".into());

    let mut texts = pages();
    for skill in ["binx", "binx-tuning", "binx-from-php"] {
        let file = format!("skills/{skill}/SKILL.md");
        let text = fs::read_to_string(&file).unwrap();
        texts.push((file, text));
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut wrong = Vec::new();
    for (page, text) in &texts {
        for (n, line) in text.lines().enumerate() {
            for (at, _) in line.match_indices('.') {
                let module = line[..at].rsplit(|c| !word(c)).next().unwrap();
                let name = line[at + 1..].split(|c| !word(c)).next().unwrap();
                let start = at - module.len();
                // `req.json.x(`, `/env.x(` and `$json.x(` are something else.
                let part = line[..start].ends_with(['.', '/', '$', '-']);
                let call = line[at + 1 + name.len()..].starts_with('(');
                let Some(names) = library.get(module) else {
                    continue;
                };
                if call && !part && !name.is_empty() && !names.contains(name) {
                    wrong.push(format!(
                        "{page}:{}: {module}.{name}: {}",
                        n + 1,
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "not in the standard library:\n{}",
        wrong.join("\n")
    );
}

//! The specification's examples are tests (docs/spec*.md). Every ```binx
//! block is a file `binx check` accepts; one ending in `// prints:` prints
//! exactly the lines after it, and one ending in `// panics:` stops with a
//! failure and that text on standard error. Every ```binx-error block starts
//! with `// error: text` and is refused with that text in the error.
//!
//! So the specification can't drift from the compiler: a change to either
//! that makes them disagree fails here.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const PAGES: &[&str] = &[
    "docs/spec.md",
    "docs/spec-grammar.md",
    "docs/spec-semantics.md",
];

struct Example {
    page: &'static str,
    line: usize,
    error: bool,
    code: String,
}

fn examples() -> Vec<Example> {
    let mut out = Vec::new();
    for page in PAGES {
        let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(page)).unwrap();
        let mut lines = text.lines().enumerate();
        while let Some((i, l)) = lines.next() {
            let error = match l {
                "```binx" => false,
                "```binx-error" => true,
                _ => continue,
            };
            let mut code = String::new();
            for (_, l) in lines.by_ref() {
                if l == "```" {
                    break;
                }
                code.push_str(l);
                code.push('\n');
            }
            out.push(Example {
                page,
                line: i + 1,
                error,
                code,
            });
        }
    }
    out
}

fn binx(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

/// The comment lines after the last `marker` line, if only comments follow it.
fn expected(code: &str, marker: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = code.lines().collect();
    let at = lines.iter().rposition(|l| *l == marker)?;
    let tail = &lines[at + 1..];
    if !tail.iter().all(|l| l.starts_with("//")) {
        return None;
    }
    Some(
        tail.iter()
            .map(|l| l.strip_prefix("// ").unwrap_or(&l[2..]).to_string())
            .collect(),
    )
}

/// Ok, or what went wrong with this example.
fn check(ex: &Example, dir: &Path) -> Result<(), String> {
    let file = dir.join("example.bx");
    fs::write(&file, &ex.code).unwrap();
    let checked = binx(dir, &["check", "example.bx"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
    if ex.error {
        let first = ex.code.lines().next().unwrap_or("");
        let Some(want) = first.strip_prefix("// error: ") else {
            return Err("a binx-error block must start with `// error: text`".into());
        };
        if checked.status.success() {
            return Err(format!("accepted, but should be refused with: {want}"));
        }
        if !said.contains(want) {
            return Err(format!("refused, but without `{want}`:\n{said}"));
        }
        return Ok(());
    }
    if !checked.status.success() {
        return Err(format!("refused:\n{said}"));
    }
    if !ex.code.contains("fn main") {
        return Ok(());
    }
    if let Some(want) = expected(&ex.code, "// prints:") {
        let run = binx(dir, &["run", "example.bx"]);
        let got = String::from_utf8_lossy(&run.stdout).into_owned();
        let want = if want.is_empty() {
            String::new()
        } else {
            want.join("\n") + "\n"
        };
        if !run.status.success() || got != want {
            return Err(format!(
                "prints:\n{got}\nexpected:\n{want}\n{}",
                String::from_utf8_lossy(&run.stderr)
            ));
        }
        // The interpreter (the playground) means the same.
        let interp = binx(dir, &["interp", "example.bx"]);
        let got = String::from_utf8_lossy(&interp.stdout).into_owned();
        if !interp.status.success() || got != want {
            return Err(format!(
                "the interpreter prints:\n{got}\nexpected:\n{want}\n{}",
                String::from_utf8_lossy(&interp.stderr)
            ));
        }
    }
    if let Some(want) = expected(&ex.code, "// panics:") {
        let run = binx(dir, &["run", "example.bx"]);
        let err = String::from_utf8_lossy(&run.stderr);
        if run.status.success() || !want.iter().all(|w| err.contains(w.as_str())) {
            return Err(format!("expected a panic with {want:?}, got:\n{err}"));
        }
        let interp = binx(dir, &["interp", "example.bx"]);
        let err = String::from_utf8_lossy(&interp.stderr);
        if interp.status.success() || !want.iter().all(|w| err.contains(w.as_str())) {
            return Err(format!(
                "expected the interpreter to panic with {want:?}, got:\n{err}"
            ));
        }
    }
    Ok(())
}

#[test]
fn every_example_in_the_specification_is_true() {
    let all = examples();
    // A floor that only rises: examples are never quietly lost.
    assert!(all.len() >= 131, "only {} examples found", all.len());
    // In parallel: over a hundred small programs.
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8);
    let chunks: Vec<Vec<Example>> = {
        let mut cs: Vec<Vec<Example>> = (0..threads).map(|_| Vec::new()).collect();
        for (i, ex) in all.into_iter().enumerate() {
            cs[i % threads].push(ex);
        }
        cs
    };
    let handles: Vec<_> = chunks
        .into_iter()
        .enumerate()
        .map(|(t, exs)| {
            std::thread::spawn(move || {
                let dir: PathBuf =
                    std::env::temp_dir().join(format!("binx-spec-{}-{t}", std::process::id()));
                let _ = fs::remove_dir_all(&dir);
                fs::create_dir_all(&dir).unwrap();
                let mut failed = Vec::new();
                for ex in &exs {
                    if let Err(why) = check(ex, &dir) {
                        failed.push(format!("{}:{}: {why}", ex.page, ex.line));
                    }
                }
                let _ = fs::remove_dir_all(&dir);
                failed
            })
        })
        .collect();
    let failed: Vec<String> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    assert!(
        failed.is_empty(),
        "{} examples are wrong:\n\n{}",
        failed.len(),
        failed.join("\n\n")
    );
}

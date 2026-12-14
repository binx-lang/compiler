//! Every compile error BinX can report, shown by a test.
//!
//! Each file in `tests/errors/` holds small cases. A case starts with a line
//! `# case: <text>` and runs to the next one; its code must fail
//! `binx check` with an error containing `<text>` and a `help:` line saying
//! how to fix it, and `binx interp` (the playground's path through the
//! compiler) must refuse it the same way.
//! A case can be a whole program or just the lines the error needs.

use std::fs;
use std::process::Command;

struct Case {
    file: String,
    line: usize,
    expect: String,
    src: String,
}

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut files: Vec<_> = fs::read_dir("tests/errors")
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bx"))
        .collect();
    files.sort();
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let mut cur: Option<Case> = None;
        for (i, line) in text.lines().enumerate() {
            if let Some(expect) = line.strip_prefix("# case: ") {
                out.extend(cur.take());
                cur = Some(Case {
                    file: path.display().to_string(),
                    line: i + 1,
                    expect: expect.trim().to_string(),
                    src: String::new(),
                });
            } else if let Some(c) = cur.as_mut() {
                c.src.push_str(line);
                c.src.push('\n');
            }
        }
        out.extend(cur);
    }
    out
}

#[test]
fn every_error_has_a_test() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-errors-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let all = cases();
    assert!(!all.is_empty(), "no cases in tests/errors");
    let mut failures = Vec::new();
    for (n, case) in all.iter().enumerate() {
        let file = dir.join(format!("case{n}.bx"));
        fs::write(&file, &case.src).unwrap();
        for cmd in ["check", "interp"] {
            let out = Command::new(binx).arg(cmd).arg(&file).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            // Every error says how to fix it, not only what is wrong.
            let helped = err.contains("= help:");
            if out.status.success() || !err.contains(&case.expect) || !helped {
                failures.push(format!(
                    "{}:{} (binx {cmd}): expected an error containing {:?}, with a help line; got:\n{}",
                    case.file,
                    case.line,
                    case.expect,
                    if out.status.success() {
                        "success".into()
                    } else {
                        err.to_string()
                    }
                ));
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

/// docs/errors.md lists every case: the code, and the error BinX gives for
/// it, exactly as printed. It's generated from `tests/errors/`, so it can't
/// fall out of date: after changing a case or a message, regenerate it with
/// `BINX_UPDATE_DOCS=1 cargo test --release --test errors`.
#[test]
fn errors_doc_is_current() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-errors-doc-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut doc = String::from(
        "# Error messages\n\n\
         Every error BinX reports when it checks your code, with a small program that causes it \
         and exactly what BinX prints. Each message says where the problem is and, on the \
         `help:` line, how to fix it.\n\n\
         This page is generated from the compiler's tests (`tests/errors/`), so it always \
         matches what BinX prints. Errors that happen while a program runs (like a list index \
         out of range) are described in [the language guide](language.md).\n",
    );
    let mut section = String::new();
    for case in cases() {
        let name = std::path::Path::new(&case.file)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if name != section {
            let title = match name.as_str() {
                "lexer" => "Characters, numbers and strings",
                "parser" => "Code structure",
                "declarations" => "Types and functions",
                "statements" => "Variables, loops and returns",
                "expressions" => "Values, operators and calls",
                other => other,
            };
            doc.push_str(&format!("\n## {title}\n"));
            section = name;
        }
        let file = dir.join("app.bx");
        fs::write(&file, &case.src).unwrap();
        let out = Command::new(binx)
            .args(["check", "app.bx"])
            .current_dir(&dir)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err
            .lines()
            .next()
            .unwrap_or("")
            .trim_start_matches("error: ");
        doc.push_str(&format!(
            "\n### {first}\n\n```binx\n{}```\n\n```text\n{}```\n",
            format!("{}\n", case.src.trim()),
            err
        ));
    }
    let _ = fs::remove_dir_all(&dir);
    let path = "docs/errors.md";
    if std::env::var_os("BINX_UPDATE_DOCS").is_some() {
        fs::write(path, &doc).unwrap();
    }
    let current = fs::read_to_string(path).unwrap_or_default();
    assert!(
        current == doc,
        "docs/errors.md is out of date: run `BINX_UPDATE_DOCS=1 cargo test --release --test errors`"
    );
}

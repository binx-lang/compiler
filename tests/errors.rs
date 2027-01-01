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
            if let Some(expect) = line
                .strip_prefix("// case: ")
                .or_else(|| line.strip_prefix("# case: "))
            {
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

/// The first mistake of each function, generic or not, and what an error
/// left half read (a loop, a closure) doesn't change the next function.
#[test]
fn the_mistakes_of_every_function_at_once() {
    let case = cases()
        .into_iter()
        .find(|c| c.file.ends_with("many.bx"))
        .expect("tests/errors/many.bx");
    let file = std::env::temp_dir().join(format!("binx-many-{}.bx", std::process::id()));
    fs::write(&file, &case.src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("check")
        .arg(&file)
        .output()
        .unwrap();
    let _ = fs::remove_file(&file);
    let err = String::from_utf8_lossy(&out.stderr);
    let said: Vec<&str> = err.lines().filter(|l| l.starts_with("error: ")).collect();
    assert_eq!(
        said,
        [
            "error: Int has no method `twice` (in `doubled[Int]`)",
            "error: `Order` has no field `town`",
            "error: `price` is not declared",
            "error: `+` cannot be used with Int and String",
            "error: field `city` must be String, but this is Int",
        ],
        "{err}"
    );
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
        // `binx check` checks a file without `main` as a module (it has no
        // program to start), so a missing `main` is `binx build`'s error.
        let first = if case.src.contains("fn main(") {
            "check"
        } else {
            "build"
        };
        for cmd in [first, "interp"] {
            let mut c = Command::new(binx);
            c.arg(cmd).arg(&file);
            if cmd == "build" {
                c.arg("-o").arg(dir.join(format!("case{n}")));
            }
            let out = c.output().unwrap();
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
         The errors BinX reports when it checks your code, each with a small program that causes it \
         and exactly what BinX prints. Each message says where the problem is and, on the \
         `help:` line, how to fix it.\n\n\
         This page is generated from the compiler's tests (`tests/errors/`), so it always \
         matches what BinX prints. Errors that happen while a program runs (like a list index \
         out of range) are described in [Safety and security](security.md).\n\n\
         The same explanations are built into binx, so they work offline: `binx explain` with \
         an error message, or a few words of it, shows its entry here \
         (`binx explain \"a closure can't change\"`), and an error in your terminal ends with \
         the exact command. `binx explain --list` lists them all.\n",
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
                "closures" => "Closures",
                "database" => "Databases",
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

/// A runtime error shows the line of code with the failing part underlined
/// and, for the built-in checks, how to fix it: the same natively, with
/// `--unchecked` (division is still checked), and in the playground's
/// interpreter.
#[test]
fn runtime_errors_show_the_code_and_a_fix() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-runtime-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cases = [
        (
            "fn main() {\n  let cities = [\"Montreal\", \"Laval\"]\n  let i = 2\n  print(cities[i])\n}\n",
            "panic: list index out of bounds: the index is 2, but the list has 2 items (indexes 0 to 1) (at app.bx:4)\n --> app.bx:4:16\n  |\n4 |   print(cities[i])\n  |                ^\n  = help: a list's indexes go from 0",
            false,
        ),
        (
            "fn main() {\n  let b = \"Montreal\".to_bytes()\n  print(b.int32_be(6))\n}\n",
            "panic: byte index out of bounds: reading 4 bytes from index 6, but there are 8 bytes (indexes 0 to 7) (at app.bx:3)\n --> app.bx:3:20\n  |\n3 |   print(b.int32_be(6))\n  |                    ^\n  = help: a read of several bytes from `at` needs them all inside",
            false,
        ),
        // Loops over fixed-size records: a read reaching past its record
        // isn't proven safe and stays checked; a counter that starts
        // negative fails the test before the loop, so the checked loop runs.
        (
            "fn main() {\n  let b = \"Montreal, QC\".to_bytes()\n  var at = 0\n  var sum = 0\n  while at + 4 <= b.len() {\n    sum += b.int32_be(at + 2)\n    at += 4\n  }\n  print(sum)\n}\n",
            "panic: byte index out of bounds: reading 4 bytes from index 10, but there are 12 bytes (indexes 0 to 11) (at app.bx:6)\n --> app.bx:6:23\n  |\n6 |     sum += b.int32_be(at + 2)",
            false,
        ),
        (
            "fn main() {\n  let b = \"Montreal\".to_bytes()\n  var at = -4\n  var sum = 0\n  while at + 4 <= b.len() {\n    sum += b.byte(at)\n    at += 4\n  }\n  print(sum)\n}\n",
            "panic: byte index out of bounds: the index is -4, but there are 8 bytes (indexes 0 to 7) (at app.bx:6)\n --> app.bx:6:19\n  |\n6 |     sum += b.byte(at)",
            false,
        ),
        (
            "fn split(total: Int, people: Int) -> Int {\n  total / people\n}\n\nfn main() {\n  print(split(100, 0))\n}\n",
            "panic: division by zero (at app.bx:2)\n --> app.bx:2:3\n  |\n2 |   total / people\n  |   ^^^^^^^^^^^^^^\n  = help: the number after `/` or `%` is 0 here",
            true,
        ),
        (
            "fn main() {\n  var big = 9_000_000_000_000_000_000\n  big = big * 2\n  print(big)\n}\n",
            "panic: integer overflow (at app.bx:3)\n --> app.bx:3:9\n  |\n3 |   big = big * 2\n  |         ^^^^^^^\n  = help: the result is beyond what an Int holds",
            false,
        ),
        (
            "fn mask(bits: Int) -> Int {\n  let top = 1 << bits\n  top - 1\n}\n\nfn main() {\n  print(mask(8))\n  print(mask(64))\n}\n",
            "panic: shift out of range (at app.bx:2)\n --> app.bx:2:13\n  |\n2 |   let top = 1 << bits\n  |             ^^^^^^^^^\n  = help: an Int has 64 bits",
            false,
        ),
        (
            "fn main() {\n  let dna = \"ACGT\"\n  print(dna.byte(4))\n}\n",
            "panic: byte index out of bounds: the index is 4, but there are 4 bytes (indexes 0 to 3) (at app.bx:3)",
            false,
        ),
        (
            "fn main() {\n  let id = 23\n  panic(\"user {id} not found\")\n}\n",
            "panic: user 23 not found (at app.bx:3)\n --> app.bx:3:3\n  |\n3 |   panic(\"user {id} not found\")\n  |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n",
            true,
        ),
            // Decimals in a loop LLVM compiles: an addition past 38 digits,
        (
            "fn main() {\n  var x: Decimal = 9999999999999999999999999999999999999.9\n  for i in 0..5 {\n    x = x + 1000\n  }\n  print(x)\n}\n",
            "panic: Decimal overflow: the result needs more than 38 digits (at app.bx:4)\n --> app.bx:4:9",
            true,
        ),
        // a product too big for 64-bit operands (the runtime's path),
        (
            "fn main() {\n  var x: Decimal = 12345678901234567890.5\n  for i in 0..5 {\n    x = x * 12345678901.25\n  }\n  print(x)\n}\n",
            "panic: Decimal overflow: the result needs more than 38 digits (at app.bx:4)\n --> app.bx:4:9",
            true,
        ),
        // rounding that pads past 38 digits,
        (
            "fn main() {\n  var x: Decimal = 1234567890123456789012345678901234567.5\n  var y: Decimal = 0\n  for i in 0..5 {\n    y = x.round(i)\n  }\n  print(y)\n}\n",
            "panic: Decimal overflow: the result needs more than 38 digits (at app.bx:5)\n --> app.bx:5:9",
            true,
        ),
        // and a division by zero: the same error and line as natively.
        (
            "fn main() {\n  var x: Decimal = 10\n  for i in 0..5 {\n    x = x / (2 - i).to_decimal()\n  }\n  print(x)\n}\n",
            "panic: division by zero (at app.bx:4)\n --> app.bx:4:9",
            true,
        ),
];
    let file = dir.join("app.bx");
    for (src, want, also_unchecked) in cases {
        fs::write(&file, src).unwrap();
        let mut runs = vec![vec!["run", "app.bx"], vec!["interp", "app.bx"]];
        if also_unchecked {
            runs.push(vec!["run", "--unchecked", "app.bx"]);
        }
        for args in runs {
            let out = Command::new(binx)
                .args(&args)
                .current_dir(&dir)
                .env("NO_COLOR", "1")
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(101), "binx {args:?}: {err}");
            assert!(
                err.contains(want),
                "binx {args:?} should print\n{want}\ngot:\n{err}"
            );
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

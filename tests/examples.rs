//! Compiles and runs every program in `examples/` (and `examples/science/`)
//! and compares its output with the matching `.out` file; runs them again
//! with the playground's interpreter, which must give the same results.
//! Run with `cargo test`.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "share/mod.rs"]
mod share;

#[test]
fn examples_produce_expected_output() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let mut checked = 0;
    for path in example_programs() {
        let expected_path = path.with_extension("out");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("missing {}", expected_path.display()));
        // Directives are comments: `// test-...` or `# test-...`.
        let src = fs::read_to_string(&path)
            .unwrap()
            .replace("// test-", "# test-");
        let panic_msg = src
            .lines()
            .find_map(|l| l.strip_prefix("# test-panic: "))
            .map(str::trim);
        let should_panic =
            Path::new(&path).file_stem().unwrap() == "overflow" || panic_msg.is_some();
        // Every program runs as is, and again on BinX's own back end only
        // (no LLVM), which must not change anything. One that must not
        // panic also runs with --unchecked and with --no-preempt (unless it
        // relies on the checks or on preemption), with the same output.
        let mut modes: Vec<(&str, Option<&str>)> =
            vec![("", None), (" (BINX_LLVM=0)", Some("BINX_LLVM"))];
        if !should_panic && !src.contains("# test-checked-only") {
            modes.push((" (--unchecked)", None));
        }
        if !should_panic && !src.contains("# test-needs-preempt") {
            modes.push((" (--no-preempt)", None));
        }
        for (mode, env) in modes {
            let mut cmd = Command::new(binx);
            cmd.arg("run");
            match mode {
                " (--unchecked)" => {
                    cmd.arg("--unchecked");
                }
                " (--no-preempt)" => {
                    cmd.arg("--no-preempt");
                }
                _ => {}
            }
            if let Some(var) = env {
                cmd.env(var, "0");
            }
            cmd.arg(&path);
            // `# test-env: NAME=value` lines set environment variables.
            for line in src.lines() {
                if let Some((k, v)) = line
                    .strip_prefix("# test-env: ")
                    .and_then(|kv| kv.split_once('='))
                {
                    cmd.env(k.trim(), v.trim());
                }
            }
            // A hung program (say, broken preemption) fails instead of hanging.
            let mut child = cmd
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while child.try_wait().unwrap().is_none() {
                if start.elapsed() > Duration::from_secs(60) {
                    let _ = child.kill();
                    panic!("{} did not finish within 60 s", path.display());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let out = child.wait_with_output().unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert_eq!(stdout, expected, "output of {}{mode}", path.display());
            // A `.err` file next to it: what the program writes to stderr
            // (`dump`, warnings), exactly.
            if let Ok(err) = fs::read_to_string(path.with_extension("err")) {
                assert_eq!(
                    String::from_utf8_lossy(&out.stderr),
                    err,
                    "stderr of {}{mode}",
                    path.display()
                );
            }

            // Programs that are meant to panic say so in their name, or with a
            // `# test-panic: message` line naming the error they must stop with.
            let code = out.status.code();
            if should_panic {
                assert_eq!(code, Some(101), "{} should panic", path.display());
                if let Some(m) = panic_msg {
                    let err = String::from_utf8_lossy(&out.stderr);
                    assert!(
                        err.contains(m),
                        "{} should stop with `{m}`, got: {err}",
                        path.display()
                    );
                }
            } else {
                assert_eq!(
                    code,
                    Some(0),
                    "{}{mode} failed: {}",
                    path.display(),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 5);
}

/// The example programs (with a `main`; modules imported by others have none).
fn example_programs() -> Vec<std::path::PathBuf> {
    let mut all = Vec::new();
    // tests/runtime: small programs that run the runtime's rarer paths.
    for dir in [
        "examples",
        "examples/science",
        "examples/math",
        "tests/runtime",
    ] {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("bx")
                && fs::read_to_string(&path).unwrap().contains("fn main()")
            {
                all.push(path);
            }
        }
    }
    all.sort();
    share::mine(all)
}

/// The playground's interpreter (`binx interp`) gives the same output, exit
/// code and panic message as native code, for every single-file example.
#[test]
fn interpreter_matches_native() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let mut checked = 0;
    for path in example_programs() {
        // Directives are comments: `// test-...` or `# test-...`.
        let src = fs::read_to_string(&path)
            .unwrap()
            .replace("// test-", "# test-");
        // The playground runs one file, with no files or environment:
        // examples importing their own modules (a file next to them that
        // isn't in the standard library), or
        // marked `# test-native-only`, are skipped.
        let dir = path.parent().unwrap();
        let local_import = src.lines().any(|l| {
            l.strip_prefix("import ").is_some_and(|m| {
                // `import units`, `import units as u`, `import units.{Money}`.
                let name = m.split(['.', ' ']).next().unwrap_or("").trim();
                let file = format!("{name}.bx");
                // A standard library module isn't local, even when an
                // example shares its name (examples/json.bx).
                dir.join(&file).is_file() && !Path::new("std").join(&file).is_file()
            })
        });
        if local_import || src.contains("# test-native-only") {
            continue;
        }
        let expected = fs::read_to_string(path.with_extension("out")).unwrap();
        let out = Command::new(binx)
            .arg("interp")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            expected,
            "interpreter output of {}",
            path.display()
        );
        if let Ok(err) = fs::read_to_string(path.with_extension("err")) {
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                err,
                "interpreter stderr of {}",
                path.display()
            );
        }
        let panic_msg = src
            .lines()
            .find_map(|l| l.strip_prefix("# test-panic: "))
            .map(str::trim);
        let should_panic = path.file_stem().unwrap() == "overflow" || panic_msg.is_some();
        assert_eq!(
            out.status.code(),
            Some(if should_panic { 101 } else { 0 }),
            "interpreter exit code of {}",
            path.display()
        );
        if let Some(m) = panic_msg {
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains(m),
                "{} should stop with `{m}` in the interpreter, got: {err}",
                path.display()
            );
        }
        checked += 1;
    }
    assert!(checked >= 30);
}

/// Every BinX file in the repository is formatted with `binx fmt`.
#[test]
fn everything_is_formatted() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let out = std::process::Command::new(binx)
        .args([
            "fmt",
            "--check",
            "examples",
            "bench",
            "std",
            "tests/runtime",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run binx fmt");
    assert!(
        out.status.success(),
        "files need `binx fmt`:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Unused variables and imports stop the build, as in Go, and
/// `binx check --fix --yes` removes them.
#[test]
fn unused_code_is_an_error_and_fixable() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-unused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.bx");
    std::fs::write(
        &file,
        "import json\n\nfn main() {\n  let a = 1\n  let b = a + 1\n  print(\"hi\")\n}\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(binx)
            .args(args)
            .arg(&file)
            .output()
            .unwrap()
    };
    let out = run(&["check"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("module `json` is imported but never used"),
        "{err}"
    );
    assert!(err.contains("`b` is declared but never used"), "{err}");
    let out = run(&["check", "--fix", "--yes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "fn main() {\n  print(\"hi\")\n}\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

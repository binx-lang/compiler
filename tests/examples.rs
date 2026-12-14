//! Compiles and runs every program in `examples/` and compares its output
//! with the matching `.out` file. Run with `cargo test`.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn examples_produce_expected_output() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let mut checked = 0;
    for entry in fs::read_dir("examples").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("bx") {
            continue;
        }
        // Modules imported by other examples have no `main`.
        if !fs::read_to_string(&path).unwrap().contains("fn main()") {
            continue;
        }
        let expected_path = path.with_extension("out");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("missing {}", expected_path.display()));
        let src = fs::read_to_string(&path).unwrap();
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
        let mut modes: Vec<(&str, Option<&str>)> = vec![("", None), (" (BINX_LLVM=0)", Some("BINX_LLVM"))];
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

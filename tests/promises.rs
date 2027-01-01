//! What docs/cli.md and docs/settings.md promise about the command line, settings and
//! exit statuses, where it wasn't so. (What the standard library promises:
//! tests/std/promises_test.bx.)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-promises-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

/// "2: wrong command-line usage", and the message names what was wrong.
#[test]
fn what_is_typed_wrong_ends_with_2() {
    let d = temp("usage");
    fs::write(d.join("x.bx"), "fn main() {}\n").unwrap();
    for (args, word) in [
        (&["fmt", "--chek", "x.bx"][..], "--chek"),
        (&["test", "--nope"], "--nope"),
        (&["test", "--timeout", "abc"], "abc"),
        (&["test", "--seeds", "0"], "--seeds"),
        (&["guard", "--nope", "ls"], "--nope"),
        (&["guard"], "binx guard"),
        (&["top", "nope"], "nope"),
        (&["top", "--process", "x"], "--process"),
        (&["build", "--fast"], "--fast"),
        (&["build", "--fast", "x.bx"], "--fast"),
        (&["build", "--sanitize", "bogus", "x.bx"], "bogus"),
        (&["run", "--profile", "bogus", "x.bx"], "bogus"),
        (&["run", "--target", "linux-arm64", "x.bx"], "--target"),
        (&["test", "--min", "101"], "from 0 to 100"),
        (&["test", "--seeds", "2", "--faults", "bogus"], "bogus"),
        (
            &["test", "--seeds", "2", "--faults", "reset:101"],
            "reset:101",
        ),
        (&["explain"], "binx explain"),
        (&["repl", "x"], "takes nothing"),
    ] {
        let o = binx(&d, args, &[]);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", said(&o));
        assert!(said(&o).contains(word), "{args:?}: {}", said(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// A name that no test has: a script that ran none of them went on as if all had passed.
#[test]
fn a_filter_without_tests_is_not_a_success() {
    let d = temp("nofilter");
    fs::write(
        d.join("a_test.bx"),
        "fn test_taxes() {\n  assert(true)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "--filter", "taxs"], &[]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(said(&o).contains("no tests matched"), "{}", said(&o));
    let o = binx(&d, &["test", "--filter", "taxes"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let _ = fs::remove_dir_all(&d);
}

/// "A typo never silently does nothing": also in a setting that only one command uses.
#[test]
fn a_wrong_setting_stops_every_command() {
    let d = temp("settings");
    fs::write(d.join("x.bx"), "fn main() {}\n").unwrap();
    for (setting, word) in [
        (r#""packages": {"wait_days": 366}"#, "wait_days"),
        (r#""packages": {"wait_days": -1}"#, "wait_days"),
        (r#""packages": {"wait_days": "seven"}"#, "wait_days"),
        (r#""tasks": {"deploy": 5}"#, "deploy"),
        (r#""tasks": ["deploy"]"#, "tasks"),
    ] {
        fs::write(
            d.join("binx.json"),
            format!("{{\"name\": \"shop\", {setting}}}"),
        )
        .unwrap();
        let o = binx(&d, &["check", "x.bx"], &[]);
        assert!(!o.status.success(), "{setting}");
        assert!(said(&o).contains(word), "{setting}: {}", said(&o));
    }
    fs::write(
        d.join("binx.json"),
        r#"{"name": "shop", "packages": {"wait_days": 365}, "tasks": {"deploy": "ls"}}"#,
    )
    .unwrap();
    let o = binx(&d, &["check", "x.bx"], &[]);
    assert!(o.status.success(), "{}", said(&o));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_wrong_variable_of_binx_is_said() {
    let d = temp("variables");
    fs::write(d.join("x.bx"), "fn main() {\n  dump([1])\n}\n").unwrap();
    for (name, value, good) in [
        ("BINX_WORKERS", "abc", false),
        ("BINX_WORKERS", "8x", false),
        ("BINX_WORKERS", "0", false),
        ("BINX_WORKERS", "257", false),
        ("BINX_WORKERS", "256", true),
        ("BINX_WORKERS", "", true),
        ("BINX_DUMP_DEPTH", "0", false),
        ("BINX_DUMP_DEPTH", "1001", false),
        ("BINX_DUMP_DEPTH", "3", true),
        ("BINX_DUMP_DEPTH", "", true),
    ] {
        for command in ["run", "interp"] {
            if command == "interp" && name == "BINX_WORKERS" {
                continue; // it has one
            }
            let o = binx(&d, &[command, "x.bx"], &[(name, value)]);
            assert_eq!(
                o.status.success(),
                good,
                "{command} {name}={value}: {}",
                said(&o)
            );
            assert_eq!(said(&o).contains(name), !good, "{}", said(&o));
        }
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_task_that_a_signal_stopped_says_which() {
    let d = temp("task");
    fs::write(
        d.join("binx.json"),
        r#"{"name": "shop", "tasks": {"killed": "kill -9 $$", "failed": "exit 7"}}"#,
    )
    .unwrap();
    for (task, code) in [("killed", 137), ("failed", 7)] {
        let o = binx(&d, &["task", task], &[]);
        assert_eq!(o.status.code(), Some(code), "{}", said(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// The system keeps 8 bits of an exit status: 256 was a success.
#[test]
fn a_failure_is_never_a_success() {
    let d = temp("exit");
    fs::write(
        d.join("end.bx"),
        "import os\n\nfn main() {\n  os.exit(os.args()[0].to_int() ?? 9)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "end.bx", "-o", "end"], &[]);
    assert!(o.status.success(), "{}", said(&o));
    for (code, seen) in [
        ("0", 0),
        ("3", 3),
        ("256", 1),
        ("-256", 1),
        ("300", 44),
        ("-1", 255),
    ] {
        let status = Command::new(d.join("end")).arg(code).status().unwrap();
        assert_eq!(status.code(), Some(seen), "os.exit({code})");
    }
    let _ = fs::remove_dir_all(&d);
}

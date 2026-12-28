//! Shared tables (std/shared.bx, runtime/table.c): what tests/regressions'
//! shared_table can't show: many processes at once, memory limits, and what
//! a table refuses.

use std::path::PathBuf;
use std::process::{Command, Output};

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Runs tests/shared/<name>.bx on so many cores.
fn run(name: &str, workers: &str) -> Output {
    let d = std::env::temp_dir().join(format!(
        "binx-shared-{name}-{workers}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&d).unwrap();
    let exe: PathBuf = d.join(name);
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", &format!("tests/shared/{name}.bx"), "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = Command::new(&exe)
        .env("BINX_WORKERS", workers)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&d).unwrap();
    out
}

/// Eight processes write, read and take out the same keys: no reader ever
/// sees half a value, or one that was freed.
#[test]
fn values_are_whole() {
    for workers in ["1", "2", "8"] {
        let out = run("busy", workers);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout),
            "0 broken, 0 left, 0 bytes\n0 broken, true\n0 broken, true\n1000 tables\n",
            "{workers} cores"
        );
    }
}

/// What a table holds counts for no process, neither when it's written nor
/// when somebody else takes it out.
#[test]
fn entries_are_nobodys_memory() {
    let out = run("limits", "4");
    assert_eq!(
        text(&out.stdout),
        "one key: finished\na hundred keys: finished, 100\nemptied, then its own: stopped, 0\n",
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn what_a_table_refuses() {
    for (name, why) in [
        (
            "connection",
            "a connection or an open file can't be in a shared table: it belongs to one process",
        ),
        ("negative", "shared: an entry can't last -5 ms"),
    ] {
        let out = run(name, "2");
        assert_eq!(out.status.code(), Some(101), "{name}");
        assert!(
            text(&out.stderr).contains(why),
            "{name}: {}",
            text(&out.stderr)
        );
    }
}

/// Under a seed, another process can run between any two steps: still no
/// change is lost, and a version is taken out, written over or given once.
#[test]
fn under_seeds() {
    seeds("updates_test");
    seeds("versions_test");
    seeds("limit_test");
}

fn seeds(name: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["test", "--seeds", "60"])
        .arg(format!("tests/shared/{name}.bx"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

//! The `sqlite` module (std/sqlite.bx, runtime/sqlite.c, SQLite itself in
//! runtime/sqlite/): every value type, every failure as its kind, settings,
//! transactions and savepoints, prepared statements, backups, time limits,
//! cancelling, and pools shared by many processes. Each program gives its
//! `.out` with LLVM, with BinX's own code generator, unchecked, and with
//! the c profile; reading a column as the wrong type stops the program
//! with a message naming the column.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sqlite")
}

/// A fresh folder for one run: the programs make database files.
fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sqlite-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn check(name: &str) {
    let want = fs::read_to_string(dir().join(format!("{name}.out"))).unwrap();
    let modes: [(&str, &[&str], bool); 4] = [
        ("llvm", &["run"], true),
        ("own code generator", &["run"], false),
        ("unchecked", &["run", "--unchecked"], true),
        ("c profile", &["run", "--profile", "c"], true),
    ];
    for (label, args, llvm) in modes {
        let d = temp(&format!("{name}-{}", label.replace(' ', "-")));
        fs::copy(
            dir().join(format!("{name}.bx")),
            d.join(format!("{name}.bx")),
        )
        .unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(args)
            .arg(format!("{name}.bx"))
            .current_dir(&d)
            .env("NO_COLOR", "1");
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        let got = String::from_utf8_lossy(&o.stdout);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(got, want, "{name}.bx ({label}) gave something else:\n{err}");
        // Only the c profile's note about its settings, and the first build's about itself.
        let kept: Vec<&str> = err
            .lines()
            .filter(|l| !l.is_empty() && !l.contains("compiling its runtime"))
            .collect();
        assert!(
            kept.first().is_none_or(|l| l.starts_with("settings:")),
            "{name}.bx ({label}): {err}"
        );
        assert!(o.status.success(), "{name}.bx ({label}) failed");
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn values_rows_and_built_in_extensions() {
    check("basics");
}

#[test]
fn blocks_of_rows_and_kept_statements() {
    check("blocks");
}

#[test]
fn failures_and_settings() {
    check("failures");
}

#[test]
fn transactions_statements_backups_limits_and_pools() {
    check("flow");
}

#[test]
fn a_column_read_as_the_wrong_type_stops_the_program() {
    let d = temp("wrong-type");
    fs::copy(dir().join("wrong_type.bx"), d.join("wrong_type.bx")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "wrong_type.bx", "-o", "wt"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let cases = [
        ("int_of_float", "column \"f\" holds 2.5, not a whole number"),
        (
            "int_of_text",
            "column \"t\" holds Laval, not a whole number",
        ),
        (
            "int_of_bytes",
            "column \"b\" holds bytes, not a whole number",
        ),
        (
            "int_of_huge",
            "column \"h\" holds 1e300, not a whole number",
        ),
        ("float_of_text", "column \"t\" holds Laval, not a number"),
        ("float_of_bytes", "column \"b\" holds bytes, not a number"),
        (
            "decimal_of_text",
            "column \"t\" holds Laval, not a decimal number",
        ),
        ("bool_of_int", "column \"n\" holds 3, not 0 or 1"),
        (
            "string_of_bytes",
            "column \"b\" holds bytes that aren't UTF-8 text, not text (read it with bytes)",
        ),
        (
            "string_of_latin1",
            "column \"l\" holds bytes that aren't UTF-8 text, not text (read it with bytes)",
        ),
        (
            "time_of_text",
            "column \"w\" holds maybe, not a date and time",
        ),
        (
            "time_of_float",
            "column \"f\" holds 2.5, not a date and time",
        ),
        (
            "time_of_bytes",
            "column \"b\" holds bytes, not a date and time",
        ),
        (
            "no_column",
            "no column \"city\" in this row (its columns: f, t, b, l, n, w)",
        ),
    ];
    for (arg, want) in cases {
        let o = Command::new(d.join("wt")).arg(arg).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "{arg}: the program went on");
        assert!(
            err.contains(&format!("panic: sqlite: {want}")),
            "{arg}: {err}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_playground_says_it_needs_the_operating_system() {
    let d = temp("interp");
    fs::write(
        d.join("main.bx"),
        "import sqlite\n\nfn main() {\n  print(sqlite.version())\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success());
    assert!(
        err.contains("the `sqlite` module can't run in the playground"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn many_processes_opening_a_new_file_at_once() {
    check("many_open");
}

/// SQLite's locks are BinX's own (runtime/sqlite.c): one that a thread holds
/// is only counted when it takes it again, and others wait for it.
#[test]
fn eight_processes_on_one_connection() {
    check("shared_connection");
}

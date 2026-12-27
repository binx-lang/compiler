//! Interfaces (docs/generics-and-interfaces.md):
//! the programs in tests/interfaces print their `.out` with every back end.
//! The mistakes are in tests/errors/interfaces.bx.

use std::process::Command;

fn binx(args: &[&str], llvm: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn prints(name: &str, playground: bool) {
    let file = format!("tests/interfaces/{name}.bx");
    let expected = std::fs::read_to_string(format!("tests/interfaces/{name}.out")).unwrap();
    for llvm in ["1", "0"] {
        let (out, err) = binx(&["run", &file], llvm);
        assert_eq!(out, expected, "{name}, BINX_LLVM={llvm}: {err}");
    }
    if playground {
        let (out, err) = binx(&["interp", &file], "1");
        assert_eq!(out, expected, "{name}, interp: {err}");
    }
}

#[test]
fn drivers_that_can_be_swapped() {
    prints("caches", true);
}

#[test]
fn generic_ones_and_bounds() {
    prints("generic", true);
}

#[test]
fn values_compared_changed_and_sorted() {
    prints("corners", true);
}

/// Types of other files, private ones, and `extend other.Type implements`.
#[test]
fn across_files() {
    prints("files/main", false);
}

/// `dump` shows the value itself, the same in the playground.
#[test]
fn dump_shows_what_is_inside() {
    let (_, native) = binx(&["run", "tests/interfaces/corners.bx"], "1");
    let (_, interp) = binx(&["interp", "tests/interfaces/corners.bx"], "1");
    let shows = "held = [Quiet {}, Happy, Sad { why: \"rain\" }, [1, 2]]";
    assert!(native.contains(shows), "{native}");
    assert_eq!(native, interp);
}

//! Bugs that were found and fixed, one program each, so none comes back.
//!
//! Every `tests/regressions/NAME.bx` must print its `NAME.out` with LLVM,
//! with BinX's own code generator and in the interpreter. A program whose
//! first line is `// native` uses something the interpreter doesn't have.
//! One that must stop with an error has a `NAME.err`: a text its error
//! must hold.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[path = "share/mod.rs"]
mod share;

fn programs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/regressions");
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "bx"))
        .collect();
    found.sort();
    share::mine(found)
}

#[test]
fn every_fixed_bug_stays_fixed() {
    let wrong = Mutex::new(Vec::new());
    let (all, next) = (programs(), AtomicUsize::new(0));
    // Some measure time: only half of the cores.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..cores.div_ceil(2).min(4) {
            s.spawn(|| {
                while let Some(p) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    wrong.lock().unwrap().extend(mistakes(p));
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// What is wrong in the three ways of running this program.
fn mistakes(p: &Path) -> Vec<String> {
    let mut wrong = Vec::new();
    let name = p.file_stem().unwrap().to_string_lossy().into_owned();
    let want = fs::read_to_string(p.with_extension("out")).unwrap();
    let error = fs::read_to_string(p.with_extension("err")).ok();
    let native = fs::read_to_string(p).unwrap().starts_with("// native");
    for (how, command, llvm) in [
        ("LLVM", "run", "1"),
        ("own code generator", "run", "0"),
        ("interpreter", "interp", "1"),
    ] {
        if native && command == "interp" {
            continue;
        }
        // A folder of its own: some programs write files.
        let tmp = std::env::temp_dir().join(format!(
            "binx-regression-{name}-{command}{llvm}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.arg(command).arg(p).current_dir(&tmp).env("NO_COLOR", "1");
        if llvm == "0" {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        let _ = fs::remove_dir_all(&tmp);
        let got = String::from_utf8_lossy(&o.stdout);
        let err = String::from_utf8_lossy(&o.stderr);
        let ended_right = match &error {
            Some(e) => !o.status.success() && err.contains(e.trim()),
            None => o.status.success(),
        };
        if got != want || !ended_right {
            wrong.push(format!(
                "{name} ({how}), {}\n--- expected\n{want}--- got\n{got}--- errors\n{err}",
                o.status
            ));
        }
    }
    wrong
}

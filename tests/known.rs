//! Enum cases known when the program compiles (src/known.rs): the arms of a
//! `match` that no call reaches aren't in the program, and those that one
//! may reach are.

use std::path::Path;
use std::process::Command;

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Builds tests/known/words.bx, runs it, and gives what it printed and the
/// program itself.
fn built(dir: &Path, llvm: &str) -> (String, Vec<u8>) {
    let exe = dir.join(format!("words{llvm}"));
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "tests/known/words.bx", "-o"])
        .arg(&exe)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let run = Command::new(&exe).output().unwrap();
    assert!(run.status.success(), "{}", text(&run.stderr));
    (text(&run.stdout), std::fs::read(&exe).unwrap())
}

fn holds(exe: &[u8], what: &str) -> bool {
    exe.windows(what.len()).any(|w| w == what.as_bytes())
}

#[test]
fn arms_nobody_reaches_are_left_out() {
    let source = std::fs::read_to_string("tests/known/words.bx").unwrap();
    // Every text of the program, up to a `{`.
    let texts = |begin: &str| -> Vec<String> {
        let begin = format!("\"{begin}: ");
        let found = source.match_indices(&begin).map(|(at, _)| {
            let rest = &source[at + 1..];
            rest[..rest.find(['"', '{']).unwrap()].to_string()
        });
        found.collect()
    };
    let (stays, goes) = (texts("stays"), texts("goes"));
    assert!(stays.len() > 10 && goes.len() > 6, "{stays:?} {goes:?}");

    let interp = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", "tests/known/words.bx"])
        .output()
        .unwrap();
    let wanted = text(&interp.stdout);
    assert!(!wanted.is_empty() && !wanted.contains("goes"), "{wanted}");

    let dir = std::env::temp_dir().join(format!("binx-known-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for llvm in ["1", "0"] {
        let (printed, exe) = built(&dir, llvm);
        assert_eq!(printed, wanted, "BINX_LLVM={llvm}");
        for t in &stays {
            assert!(holds(&exe, t), "`{t}` should be in the program");
        }
        for t in &goes {
            assert!(!holds(&exe, t), "`{t}` shouldn't be in the program");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

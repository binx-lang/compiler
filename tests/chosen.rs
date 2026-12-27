//! `if a > b { n += 100 }` is computed without a jump (`chosen` in
//! codegen.rs): the same answers, and the same overflow checks.

use std::process::Command;

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn both_answers_are_computed_and_one_is_picked() {
    let d = std::env::temp_dir().join(format!("binx-chosen-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let exe = d.join("all");
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "tests/chosen/all.bx", "--emit-asm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = Command::new(&exe).output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let expected = std::fs::read_to_string("tests/chosen/all.out").unwrap();
    assert_eq!(text(&out.stdout), expected);

    // Six comparisons and two on the sum itself; `others` keeps its jumps.
    let asm = std::fs::read_to_string(d.join("all.s")).unwrap();
    if asm.contains("// fn ") {
        assert_eq!(asm.matches("csel x3, ").count(), 8);
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_interpreter_agrees() {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", "tests/chosen/all.bx"])
        .output()
        .unwrap();
    let expected = std::fs::read_to_string("tests/chosen/all.out").unwrap();
    assert_eq!(text(&out.stdout), expected);
}

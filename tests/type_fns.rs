//! Functions of a type, `Order.find(1)`: in types, enums and `extend`, in the
//! same file or another, called or used as a value, with every back end.

use std::process::Command;

const SAYS: &str = "7 Montreal 8
3 8 36
-1 2 99 /x
16
10
order -5 not found
open 3
";

#[test]
fn both_code_generators_agree() {
    for llvm in ["1", "0"] {
        let out = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "tests/type_fns/main.bx"])
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(said, SAYS, "BINX_LLVM={llvm}: {err}");
    }
}

#[test]
fn the_playground_too() {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", "tests/type_fns/order.bx"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "8 paid\nno status\n",
        "{err}"
    );
}

/// The words of other languages get the same help in any file.
#[test]
fn help_reaches_files_that_are_imported() {
    let d = std::env::temp_dir().join(format!("binx-type-fns-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    for (call, help) in [
        ("range(5)", "for i in 0..10"),
        ("some(1)", "write the value itself"),
        ("ok(1)", "write the value itself"),
        ("err(1)", "return the failure itself"),
        ("helo()", "did you mean `hello`?"),
        ("other()", "define it: `fn other()"),
    ] {
        let text = format!("fn hello() -> Int {{\n  let n = {call}\n  n\n}}\n");
        std::fs::write(d.join("part.bx"), text).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["check", "part.bx"])
            .current_dir(&d)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(help), "{call}: {err}");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

//! Strings holding `??>` and the other C trigraphs compile without a word
//! from clang (its assembler read them in `.ascii` and warned "trigraph
//! ignored"), and print unchanged, with both back ends.

use std::fs;
use std::process::Command;

#[test]
fn trigraphs_compile_quietly_and_print_unchanged() {
    let dir = std::env::temp_dir().join(format!("binx-trigraphs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let line = "??> ??< ??( ??) ??= ??/ ??' ??! ??- what??";
    fs::write(
        dir.join("main.bx"),
        format!("fn main() {{\n  print(\"{line}\")\n  print(\"?\")\n}}\n"),
    )
    .unwrap();
    for llvm in [true, false] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["build", "main.bx", "-o", "main"]).current_dir(&dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert!(o.status.success());
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(!said.contains("trigraph"), "llvm {llvm}: {said}");
        assert!(!said.contains("warning"), "llvm {llvm}: {said}");
        let run = Command::new(dir.join("main")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stdout), format!("{line}\n?\n"));
    }
    let _ = fs::remove_dir_all(&dir);
}

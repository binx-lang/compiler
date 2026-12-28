//! A long constant text is in a program once, whichever of the two code
//! generators reads it (src/tables.rs). It was there twice: 190 KB too much
//! for a list of the internet's name endings.

use std::path::Path;
use std::process::Command;

/// `n` bytes with nothing in them that comes again.
fn text(n: usize) -> String {
    (0..n / 8).map(|i| format!("{i:06x}, ")).collect()
}

fn times(data: &[u8], what: &[u8]) -> usize {
    data.windows(what.len()).filter(|w| *w == what).count()
}

#[test]
fn a_long_text_is_in_the_program_once() {
    let d = std::env::temp_dir().join(format!("binx-long-texts-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    for (n, main) in [
        // Both kinds of code read it.
        (56_000, "{sum(1)} {TABLE.len()} {TABLE.slice(3, 9)}"),
        // Only the fast one does.
        (56_000, "{sum(1)}"),
        (200_000, "{sum(1)} {TABLE.slice(3, 9)}"),
        // Too short to share: it still works.
        (800, "{sum(1)} {TABLE.slice(3, 9)}"),
    ] {
        let t = text(n);
        std::fs::write(
            d.join("main.bx"),
            format!(
                "let TABLE = '{t}'\n\nprivate fn sum(from: Int) -> Int {{\n  var n = from\n  for i in 0..{n} {{\n    n += TABLE.byte(i)\n  }}\n  n\n}}\n\n\
                 fn main() {{\n  print(\"{main}\")\n}}\n"
            ),
        )
        .unwrap();
        let sum = 1 + t.bytes().map(u64::from).sum::<u64>();
        let want = main
            .replace("{sum(1)}", &sum.to_string())
            .replace("{TABLE.len()}", &n.to_string())
            .replace("{TABLE.slice(3, 9)}", &t[3..9]);
        for llvm in ["1", "0"] {
            let o = binx(&d, llvm);
            let said = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{said}");
            let o = Command::new(d.join("app")).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), want);
            let app = std::fs::read(d.join("app")).unwrap();
            let middle = &t.as_bytes()[n / 2..n / 2 + 64];
            if n >= 1024 {
                assert_eq!(times(&app, middle), 1, "{n} bytes, BINX_LLVM={llvm}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn binx(d: &Path, llvm: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "app"])
        .current_dir(d)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap()
}

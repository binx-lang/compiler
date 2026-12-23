//! Compiling stays fast however deeply code nests: a pass that copied or
//! re-walked nested blocks at every level once made a 25-branch `else if`
//! chain take half a minute to check (and every program importing `time`
//! or `http` took seconds).

use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn a_long_else_if_chain_checks_in_moments() {
    let mut src = String::from("fn name(n: Int) -> String {\n");
    for i in 0..60 {
        let kw = if i == 0 { "if" } else { "} else if" };
        src.push_str(&format!(
            "  {kw} n == {i} {{\n    let x = {i}\n    return \"n{{x}}\"\n"
        ));
    }
    src.push_str("  }\n  \"many\"\n}\n\nfn main() {\n  print(name(42))\n}\n");
    let dir = std::env::temp_dir().join(format!("binx-compile-speed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("chain.bx");
    std::fs::write(&file, src).unwrap();
    for args in [&["check"][..], &["run"]] {
        let start = Instant::now();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .arg(&file)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let took = start.elapsed();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        if args[0] == "run" {
            assert_eq!(String::from_utf8_lossy(&o.stdout), "n42\n");
        }
        assert!(
            took < Duration::from_secs(10),
            "binx {args:?} took {took:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Short loops inside a function that's called from another short loop:
/// LLVM was asked to copy every one of them in full, and took a minute.
#[test]
fn nested_short_loops_compile_in_moments() {
    let dir = std::env::temp_dir().join(format!("binx-compile-loops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, inside) in [
        (
            "while",
            "var c = 3\n    while c < 19 {\n      c += 1\n      v |= xs.len()\n    }",
        ),
        (
            "branches",
            "for c in 0..16 {\n      if v % 3 == c % 5 {\n        v += xs[c % 3]\n      } else {\n        v = v % 1000 + c\n      }\n    }",
        ),
        (
            "two",
            "for c in 0..16 {\n      v |= xs.len() + c\n    }\n    for d in 0..16 {\n      if d > v % 9 {\n        v += d % 3\n      }\n    }",
        ),
    ] {
        let src = format!(
            "fn count(xs: List[Int]) -> Int {{\n  var v = 1\n  for _i in 0..33 {{\n    {inside}\n  }}\n  v\n}}\n\nfn main() {{\n  let xs = [1, 2, 3]\n  var t = 0\n  for _i in 0..30 {{\n    t += count(xs)\n  }}\n  print(t)\n}}\n"
        );
        let file = dir.join(format!("{name}.bx"));
        std::fs::write(&file, src).unwrap();
        let mut printed = Vec::new();
        for llvm in ["1", "0"] {
            let start = Instant::now();
            let o = Command::new(env!("CARGO_BIN_EXE_binx"))
                .arg("run")
                .arg(&file)
                .env("BINX_LLVM", llvm)
                .output()
                .unwrap();
            let took = start.elapsed();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            assert!(took < Duration::from_secs(10), "{name} took {took:?}");
            printed.push(o.stdout);
        }
        assert_eq!(printed[0], printed[1], "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

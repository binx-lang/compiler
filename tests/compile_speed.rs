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

//! Compiles and runs every program in `examples/` and compares its output
//! with the matching `.out` file. Run with `cargo test`.

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn examples_produce_expected_output() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let mut checked = 0;
    for entry in fs::read_dir("examples").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("bx") {
            continue;
        }
        // Modules imported by other examples have no `main`.
        if !fs::read_to_string(&path).unwrap().contains("fn main()") {
            continue;
        }
        let expected_path = path.with_extension("out");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("missing {}", expected_path.display()));
        let out = Command::new(binx).arg("run").arg(&path).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout, expected, "output of {}", path.display());

        // Programs that are meant to panic say so in their name.
        let should_panic = Path::new(&path).file_stem().unwrap() == "overflow";
        let code = out.status.code();
        if should_panic {
            assert_eq!(code, Some(101), "{} should panic", path.display());
        } else {
            assert_eq!(code, Some(0), "{} failed: {}", path.display(), String::from_utf8_lossy(&out.stderr));
        }
        checked += 1;
    }
    assert!(checked >= 5);
}

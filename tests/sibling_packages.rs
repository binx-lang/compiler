//! The BinX packages kept next to the compiler (`../postgres`, `../cobol`,
//! `../bio`) still compile with it: a change to the language that breaks
//! them shows up here, not in a user's build. A package that isn't checked
//! out next to the compiler (as in CI) is skipped.

use std::path::Path;
use std::process::Command;

#[test]
fn the_packages_next_to_the_compiler_still_compile() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut checked = 0;
    for pkg in ["postgres", "cobol", "bio"] {
        let dir = root.join(pkg);
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "bx") {
                let out = Command::new(env!("CARGO_BIN_EXE_binx"))
                    .arg("check")
                    .arg(&p)
                    .current_dir(&dir)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}:\n{}",
                    p.display(),
                    String::from_utf8_lossy(&out.stderr)
                );
                checked += 1;
            }
        }
    }
    eprintln!("checked {checked} package files");
}

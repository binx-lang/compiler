//! BINX_STD_COVERAGE=folder (ci/std-coverage.sh): programs count which lines of
//! the standard library they run, however they end, and all runs of a program
//! share one file.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The lines of std/url.bx that ran, by the text they have there.
fn ran(counts: &Path) -> Vec<String> {
    let source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/std/url.bx")).unwrap();
    let source: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    for e in fs::read_dir(counts).unwrap().flatten() {
        let map = e.path();
        if map.extension().is_none_or(|x| x != "map") {
            continue;
        }
        let hits = fs::read(map.with_extension("hits")).unwrap_or_default();
        for (k, line) in fs::read_to_string(&map).unwrap().lines().enumerate() {
            assert!(line.starts_with("<std>/"), "only the library's: {line}");
            let Some(n) = line.strip_prefix("<std>/url.bx:") else {
                continue;
            };
            if hits.get(k) == Some(&1) {
                out.push(source[n.parse::<usize>().unwrap() - 1].trim().to_string());
            }
        }
    }
    out
}

#[test]
fn every_run_of_a_program_adds_its_lines() {
    let d = Dir(std::env::temp_dir().join(format!("binx-stdcov-{}", std::process::id())));
    fs::create_dir_all(&d.0).unwrap();
    let counts = d.0.join("counts");
    fs::write(
        d.0.join("main.bx"),
        "import os\nimport url\n\nfn main() {\n  if os.args().len() > 0 {\n    print(url.encode(\"a b\"))\n    panic(\"the end\")\n  }\n  print(\"nothing\")\n}\n",
    )
    .unwrap();
    let exe = d.0.join("main");
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o"])
        .arg(&exe)
        .current_dir(&d.0)
        .env("BINX_STD_COVERAGE", &counts)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(ran(&counts).is_empty(), "it didn't run yet");

    assert!(Command::new(&exe).output().unwrap().status.success());
    let before = ran(&counts);

    // It ends with a crash, and its lines are there.
    let crash = Command::new(&exe).arg("encode").output().unwrap();
    assert!(!crash.status.success());
    let after = ran(&counts);
    assert!(
        after.len() > before.len(),
        "before: {before:?}, after: {after:?}"
    );

    // A run without them takes nothing away.
    assert!(Command::new(&exe).output().unwrap().status.success());
    assert_eq!(ran(&counts), after);
}

//! The `time` module (std/time.bx): calendar arithmetic, durations, parsing
//! and formatting give the same results as Go's time package (the expected
//! output was checked against it), in every back end; JSON writes and reads
//! a `time.Time` as ISO 8601 text; `time.now()` is the computer's clock.

use std::path::Path;
use std::process::Command;

fn binx(args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("binx runs");
    assert!(
        o.status.success(),
        "binx {args:?} failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn check(name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/time");
    let file = dir.join(format!("{name}.bx"));
    let file = file.to_str().unwrap();
    let want = std::fs::read_to_string(dir.join(format!("{name}.out"))).unwrap();
    for mode in [
        &["run"][..],
        &["run", "--unchecked"],
        &["run", "--profile", "c"],
        &["interp"],
    ] {
        let mut args = mode.to_vec();
        args.push(file);
        assert_eq!(binx(&args), want, "{name}.bx with {mode:?}");
    }
}

#[test]
fn calendar_matches_go() {
    check("calendar");
}

#[test]
fn json_writes_and_reads_iso_text() {
    check("json");
}

#[test]
fn helpers_match_carbon() {
    check("carbon");
}

#[test]
fn helpers_that_read_the_clock() {
    check("clock");
}

#[test]
fn now_is_the_computers_clock() {
    let dir = std::env::temp_dir().join(format!("binx-time-now-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("now.bx");
    std::fs::write(
        &file,
        "import time\n\nfn main() {\n  print(time.now().unix())\n}\n",
    )
    .unwrap();
    let file = file.to_str().unwrap();
    for mode in ["run", "interp"] {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let got: i64 = binx(&[mode, file]).trim().parse().unwrap();
        let after = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(
            before <= got && got <= after,
            "{mode}: {before} <= {got} <= {after}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

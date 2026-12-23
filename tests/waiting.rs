//! Long waits say what they're for: `binx: still ... (10 s)`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-waiting-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run(dir: &Path, after: &str, args: &[&str]) -> String {
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("PATH", path)
        .env("BINX_HOME", dir.join("home"))
        .env("BINX_STILL_AFTER", after)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn a_download_that_hangs_says_so_without_the_password() {
    let dir = temp("git");
    let git = dir.join("git");
    fs::write(&git, "#!/bin/sh\nsleep 3\nexit 1\n").unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        dir.join("binx.json"),
        r#"{"name": "app", "dependencies": {"shop": "https://me:hunter2@example.com/shop@main"}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("app.bx"),
        "import shop\n\nfn main() {\n  shop.open()\n}\n",
    )
    .unwrap();
    let e = run(&dir, "1", &["check", "app.bx"]);
    let note = e
        .lines()
        .find(|l| l.starts_with("binx: still"))
        .unwrap_or(&e);
    assert!(
        note.starts_with("binx: still waiting for https://example.com/shop"),
        "{e}"
    );
    assert!(note.ends_with("(1 s)"), "{e}");
    let quiet = run(&dir, "0", &["check", "app.bx"]);
    assert!(!quiet.contains("still"), "{quiet}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_long_test_says_its_name() {
    let dir = temp("test");
    fs::write(
        dir.join("slow_test.bx"),
        "import time\n\nfn test_the_big_import() {\n  time.sleep(2_500)\n}\n",
    )
    .unwrap();
    let e = run(&dir, "1", &["test", "slow_test.bx"]);
    let notes: Vec<&str> = e
        .lines()
        .filter(|l| l.contains("running the test"))
        .collect();
    assert_eq!(notes.len(), 1, "{e}");
    assert!(
        notes[0].contains("big") && notes[0].ends_with("(1 s)"),
        "{e}"
    );
    let _ = fs::remove_dir_all(&dir);
}

//! `file.sync` and `fs.sync`: waiting until what was written is really on
//! the disk (runtime/fs.c, "really on the disk").

use std::path::PathBuf;
use std::process::{Command, Output};

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sync-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn binx(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .output()
        .unwrap()
}

fn build(file: &str, d: &std::path::Path) -> PathBuf {
    let exe = d.join("program");
    let out = binx(&["build", file, "-o", exe.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    exe
}

#[test]
fn what_works_and_what_is_refused() {
    let out = binx(&["test", "tests/sync/works_test.bx"]);
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let out = binx(&["test", "--seeds", "10", "tests/sync/works_test.bx"]);
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// Linux tells of a lost write once: the next sync must not say all is well.
#[test]
fn a_failed_sync_goes_on_failing() {
    let d = dir("fails");
    let out = Command::new(build("tests/sync/fails.bx", &d))
        .output()
        .unwrap();
    let said = text(&out.stdout);
    let not_a_disk = "could not sync \"/dev/stdout\": it isn't kept on a disk\n";
    let earlier =
        "could not sync \"/dev/stdout\": an earlier sync failed, and part of it may be lost\n";
    assert_eq!(said.matches(not_a_disk).count(), 1, "{said}");
    assert_eq!(said.matches(earlier).count(), 2, "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_free_file_number() {
    let d = dir("full");
    let exe = build("tests/sync/full.bx", &d);
    let out = Command::new("sh")
        .args(["-c", "ulimit -n 64; exec \"$0\""])
        .arg(&exe)
        .output()
        .unwrap();
    let no = "could not sync \"/a.txt\": too many files are open\n";
    assert_eq!(
        text(&out.stdout),
        format!("{no}{no}{no}synced\n"),
        "{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// On one core, the others go on while the disk is busy.
#[test]
fn others_run_meanwhile() {
    let d = dir("meanwhile");
    let exe = build("tests/sync/meanwhile.bx", &d);
    let out = Command::new(&exe)
        .env("BINX_WORKERS", "1")
        .output()
        .unwrap();
    assert_eq!(text(&out.stdout), "they did\n", "{}", text(&out.stderr));
    let _ = std::fs::remove_dir_all(&d);
}

/// A folder the sandbox lets it write to can be synced; another can't.
#[test]
fn in_a_sandbox() {
    let d = dir("sandbox");
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("private")).unwrap();
    std::fs::write(d.join("private/a.txt"), "x").unwrap();
    std::fs::copy("tests/sync/sandboxed.bx", d.join("main.bx")).unwrap();
    std::fs::write(
        d.join("binx.json"),
        "{\"name\": \"a\", \"edition\": \"2027\", \"sandbox\": {\"write\": [\"data\"]}}",
    )
    .unwrap();
    let exe = build(d.join("main.bx").to_str().unwrap(), &d);
    let out = Command::new(&exe).current_dir(&d).output().unwrap();
    let said = text(&out.stdout);
    assert!(
        said.starts_with("synced\ncould not sync \"private/a.txt\": not allowed"),
        "{said}{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A seed can't cut the power, so it doesn't wait for the real disk: on a
/// Mac these would take 15 seconds.
#[test]
fn a_seed_does_not_wait_for_the_disk() {
    let d = dir("many");
    let exe = build("tests/sync/many.bx", &d);
    let start = std::time::Instant::now();
    let out = Command::new(&exe).env("BINX_SEED", "1").output().unwrap();
    assert_eq!(text(&out.stdout), "done\n", "{}", text(&out.stderr));
    let took = start.elapsed().as_millis();
    assert!(took < 5_000, "{took} ms");
    let _ = std::fs::remove_dir_all(&d);
}

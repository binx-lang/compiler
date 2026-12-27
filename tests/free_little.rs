//! Big values are freed little by little (runtime/sched.c, "big values"):
//! other processes get their turn meanwhile, the memory all comes back, and
//! no limit stops a process for what it already let go of.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

/// Tests run side by side, except the one that measures time: it runs alone.
static MEASURING: RwLock<()> = RwLock::new(());

fn beside_others() -> RwLockReadGuard<'static, ()> {
    MEASURING.read().unwrap_or_else(|e| e.into_inner())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-frees-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Builds tests/frees/<name>.bx, in a project with these process settings.
fn build(name: &str, settings: &str) -> PathBuf {
    let d = dir(&format!("{name}-{}", settings.len()));
    let file = d.join(format!("{name}.bx"));
    std::fs::copy(format!("tests/frees/{name}.bx"), &file).unwrap();
    std::fs::write(
        d.join("binx.json"),
        format!("{{\"name\": \"frees\", \"edition\": \"2027\", \"processes\": {{{settings}}}}}"),
    )
    .unwrap();
    let exe = d.join(name);
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("build")
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    exe
}

fn run(exe: &PathBuf, workers: &str) -> Output {
    // Frozen is worse than wrong: stopped after 60 seconds.
    let mut p = Command::new(exe)
        .env("BINX_WORKERS", workers)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while p.try_wait().unwrap().is_none() {
        if start.elapsed().as_secs() > 60 {
            p.kill().unwrap();
            panic!("{} is frozen, on {workers} cores", exe.display());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    out
}

/// The same answer on one core and on eight, however little is freed at once.
fn prints(name: &str, expected: &str) {
    for settings in ["", "\"free_at_once\": 1", "\"free_at_once\": 100"] {
        let exe = build(name, settings);
        for workers in ["1", "8"] {
            let out = run(&exe, workers);
            assert_eq!(text(&out.stdout), expected, "{settings}, {workers} cores");
        }
        let _ = std::fs::remove_dir_all(exe.parent().unwrap());
    }
}

#[test]
fn every_shape_gives_its_memory_back() {
    let _guard = beside_others();
    let round = "[60000,59999,60000,60000,10,300,60000,60005]\n".repeat(5);
    prints("shapes", &format!("{round}all of it came back\n"));
}

/// A core can free before its first turn. (It had no counter yet: what it
/// freed stayed on the process's account, and could get it stopped. On Linux,
/// one run in ten showed it: hence 60.)
#[test]
fn a_core_that_ran_nothing_yet_counts_what_it_frees() {
    let _guard = beside_others();
    let exe = build("first", "\"free_at_once\": 1");
    for _ in 0..60 {
        let out = run(&exe, "8");
        assert_eq!(text(&out.stdout), "3000 blocks came back\n");
    }
    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn a_limit_only_counts_what_is_still_held() {
    let _guard = beside_others();
    prints("limit", "alone: finished\ntogether: finished, finished\n");
}

#[test]
fn what_ended_processes_held_does_not_pile_up() {
    let _guard = beside_others();
    prints("many", "3000000\n");
}

/// What's freed can hold values that its process still uses. Two cores changed
/// the count of one at once: it was freed while in use, and the program
/// crashed.
#[test]
fn what_is_freed_shares_its_items_with_what_is_used() {
    let _guard = beside_others();
    prints("shared_items", "16000000\n");
}

#[test]
fn letting_go_faster_than_freeing() {
    let _guard = beside_others();
    prints(
        "owes",
        "1800000\nit never piled up\n90000\nstopped: asked to stop\n",
    );
}

/// The longest another process waited, in microseconds, on one core: the best
/// of a few tries, since this computer may be busy.
fn longest_wait(settings: &str) -> i64 {
    let exe = build("wait", settings);
    let one = || -> i64 { text(&run(&exe, "1").stdout).trim().parse().unwrap() };
    let best = (0..5).map(|_| one()).min().unwrap();
    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
    best
}

/// Freed all at once, a million values made a quick process wait 14 ms; little
/// by little, 0.1. Compared on the same computer: a slow one, or one that
/// counts coverage, is slower at both.
#[test]
fn another_process_gets_its_turn() {
    let _alone = MEASURING.write().unwrap_or_else(|e| e.into_inner());
    let at_once = longest_wait("\"free_at_once\": 1000000000");
    let little = longest_wait("");
    assert!(
        little * 4 < at_once,
        "it waited {little} us, and {at_once} us when all is freed at once"
    );
}

#[test]
fn the_setting_is_checked() {
    let _guard = beside_others();
    let d = dir("setting");
    std::fs::write(d.join("a.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let run = |value: &str| {
        std::fs::write(
            d.join("binx.json"),
            format!("{{\"name\": \"a\", \"processes\": {{\"free_at_once\": {value}}}}}"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("run")
            .arg(d.join("a.bx"))
            .output()
            .unwrap();
        (out.status.success(), text(&out.stderr))
    };
    for bad in ["0", "-1", "1.5", "\"4096\"", "true", "2000000000"] {
        let (ok, err) = run(bad);
        assert!(!ok, "{bad}");
        assert!(
            err.contains("\"free_at_once\" must be how many values are freed"),
            "{bad}: {err}"
        );
    }
    assert!(run("1").0);
    let _ = std::fs::remove_dir_all(&d);
}

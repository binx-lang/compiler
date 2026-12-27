//! Urgent processes (`process.High`) wake in time while every core computes
//! (the lookout, runtime/sched.c): from a sleep, a wait with a time limit and
//! a socket. Without it they wait for the end of a turn: 9 to 20 ms.
//! A Linux virtual machine on a Mac wakes every program up to 4 ms late, one
//! in C too: so the limits start from what a plain thread gets here.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// The middle delays of tests/urgent/wakes.bx, in microseconds: a sleep, a
/// wait with a limit, a question over a socket.
fn delays(exe: &Path, workers: usize, load: &str) -> Vec<i64> {
    let o = Command::new(exe)
        .args([&workers.to_string(), load])
        .env("BINX_WORKERS", workers.to_string())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    let all: Vec<i64> = text
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(all.len(), 3, "{text}{}", String::from_utf8_lossy(&o.stderr));
    all
}

/// How late a plain thread wakes on this computer, in microseconds: the middle
/// one of 200, with nothing else to do.
fn plain_thread() -> i64 {
    let mut late: Vec<i64> = (0..200)
        .map(|_| {
            let start = Instant::now();
            std::thread::sleep(Duration::from_millis(2));
            start.elapsed().as_micros() as i64 - 2000
        })
        .collect();
    late.sort();
    late[100]
}

#[test]
fn urgent_work_wakes_in_time_on_a_busy_computer() {
    let d = std::env::temp_dir().join(format!("binx-urgent-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let exe = d.join("wakes");
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "tests/urgent/wakes.bx", "-o"])
        .arg(&exe)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let plain = plain_thread();
    // One wake-up for a sleep; a question over a socket takes several.
    let (one, several) = (plain * 2 + 3_000, plain * 6 + 8_000);
    // One worker that hashes can't be interrupted: no "hash" with one.
    // With two, several times: which one hashes changes from run to run.
    let hash = (2, "hash");
    for (workers, load) in [
        (1, "cpu"),
        (2, "cpu"),
        (4, "cpu"),
        hash,
        hash,
        hash,
        hash,
        (3, "hash"),
    ] {
        // Other tests may run on this computer: the best of a few.
        let mut seen = Vec::new();
        let fine = (0..4).any(|_| {
            let us = delays(&exe, workers, load);
            let fine = us[0] < one && us[1] < one && us[2] < several;
            seen.push(us);
            fine
        });
        assert!(
            fine,
            "{workers} workers, {load}: {seen:?}, a plain thread: {plain}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

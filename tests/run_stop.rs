//! `binx run` stops its program when it is stopped: a TERM sent to binx
//! (kill, docker stop, systemd, a CI time limit) goes on to the program,
//! which can finish its work; nothing is left running. Nor when binx is killed
//! outright (src/child.rs).

use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

fn alive(pid: i32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_term_to_binx_run_reaches_the_program() {
    let dir = std::env::temp_dir().join(format!("binx-run-stop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // The program writes its process id, then waits for TERM and says so.
    fs::write(
        dir.join("main.bx"),
        r#"import fs
import os

fn main() -> ! {
  let stop = os.signals()
  fs.write("pid.txt", "{os.pid()}")?
  let sig = stop.receive() ?? ""
  fs.write("stopped.txt", sig)?
  os.exit(3)
}
"#,
    )
    .unwrap();
    let mut binx = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&dir)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let pid = loop {
        if let Ok(p) = fs::read_to_string(dir.join("pid.txt")) {
            if let Ok(p) = p.trim().parse::<i32>() {
                break p;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the program never started"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_ne!(pid, binx.id() as i32, "the program is a process of its own");
    assert!(Command::new("kill")
        .args(["-TERM", &binx.id().to_string()])
        .status()
        .unwrap()
        .success());
    let status = binx.wait().unwrap();
    // The program got TERM, finished, and its exit code came back.
    assert_eq!(fs::read_to_string(dir.join("stopped.txt")).unwrap(), "TERM");
    assert_eq!(status.code(), Some(3));
    let gone = Instant::now();
    while alive(pid) {
        assert!(
            gone.elapsed() < Duration::from_secs(5),
            "the program is still running"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_program_ended_by_a_signal_gives_128_plus_it() {
    let dir = std::env::temp_dir().join(format!("binx-run-signal-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // No handler: TERM ends it, as a shell reports, 128 + 15.
    fs::write(
        dir.join("main.bx"),
        r#"import fs
import os
import time

fn main() -> ! {
  fs.write("pid.txt", "{os.pid()}")?
  time.sleep(60000)
}
"#,
    )
    .unwrap();
    let mut binx = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&dir)
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !dir.join("pid.txt").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the program never started"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Command::new("kill")
        .args(["-TERM", &binx.id().to_string()])
        .status()
        .unwrap();
    assert_eq!(binx.wait().unwrap().code(), Some(143));
    let _ = fs::remove_dir_all(&dir);
}

/// `kill -9` of binx: the program it started ends too, a test in an endless
/// loop included. (Two of those kept a processor busy for hours.)
#[test]
fn a_killed_binx_leaves_nothing_running() {
    let dir = std::env::temp_dir().join(format!("binx-run-killed-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let busy = "  var n = 0\n  while true {\n    n = (n * 31 + 7) & 1048575\n  }\n";
    let program = format!(
        "import fs\nimport os\n\nfn main() -> ! {{\n  fs.write(\"pid.txt\", \"{{os.pid()}}\")?\n{busy}}}\n"
    );
    fs::write(dir.join("main.bx"), &program).unwrap();
    fs::write(
        dir.join("busy_test.bx"),
        program.replace("fn main()", "fn test_busy()"),
    )
    .unwrap();
    for args in [
        &["run", "main.bx"][..],
        &["test", "--timeout", "600", "busy_test.bx"],
    ] {
        let _ = fs::remove_file(dir.join("pid.txt"));
        let mut binx = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let pid = loop {
            let text = fs::read_to_string(dir.join("pid.txt")).unwrap_or_default();
            if let Ok(p) = text.trim().parse::<i32>() {
                break p;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the program never started"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(alive(pid));
        binx.kill().unwrap();
        binx.wait().unwrap();
        let gone = Instant::now();
        while alive(pid) {
            if gone.elapsed() > Duration::from_secs(10) {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
                panic!("{args:?}: the program is still running");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

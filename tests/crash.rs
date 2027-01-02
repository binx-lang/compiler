//! A memory error the checks didn't catch (in C code, or anything in a
//! `--like-c` build): the program says what it means and how to report
//! it, instead of dying with a bare "segmentation fault". The test sends
//! the signal the system sends for one.

use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

fn crash_message(extra: &[&str], signal: &str) -> (String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "binx-crash-{}-{signal}-{}",
        std::process::id(),
        extra.len()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Says it's ready, then waits.
    fs::write(
        dir.join("wait.bx"),
        "import time\n\nfn main() {\n  print(\"ready\")\n  time.sleep(30000)\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("build")
        .args(extra)
        .args(["wait.bx", "-o", "wait"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut child = Command::new(dir.join("wait"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 6];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
    assert_eq!(&first, b"ready\n");
    let ok = Command::new("kill")
        .args([&format!("-{signal}"), &child.id().to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut err = String::new();
    child
        .stderr
        .as_mut()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait_timeout_or_kill();
    let _ = fs::remove_dir_all(&dir);
    (err, status)
}

trait WaitOrKill {
    fn wait_timeout_or_kill(&mut self) -> Option<i32>;
}

impl WaitOrKill for std::process::Child {
    fn wait_timeout_or_kill(&mut self) -> Option<i32> {
        for _ in 0..200 {
            if let Some(s) = self.try_wait().unwrap() {
                return s.code();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.kill();
        None
    }
}

#[test]
fn a_memory_error_says_what_it_means() {
    for sig in ["SEGV", "BUS"] {
        let (err, code) = crash_message(&[], sig);
        assert_eq!(code, Some(1), "{err}");
        assert!(
            err.starts_with(&format!(
                "crash: a memory error inside C code (SIG{sig} at 0x"
            )) && err.contains("BinX code can't cause this")
                && err.contains("binx report"),
            "{err}"
        );
    }
}

#[test]
fn a_like_c_crash_names_the_likely_cause() {
    let (err, code) = crash_message(&["--like-c"], "SEGV");
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.starts_with("crash: the program touched memory it doesn't own (built with --like-c)")
            && err.contains("run it without --like-c"),
        "{err}"
    );
}

/// An index outside a list in such a build isn't a mistake of C code: the
/// message said that BinX code can't cause it.
#[test]
fn an_unchecked_crash_names_the_likely_cause() {
    let (err, code) = crash_message(&["--unchecked"], "BUS");
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains(
            "crash: the program touched memory it doesn't own (some of its code is unchecked)"
        ) && err.contains("build it without --unchecked")
            && !err.contains("BinX code can't cause this"),
        "{err}"
    );
}

/// Crashes at the same moment wrote their messages into each other, and some lines looked
/// right with the other one's place in them.
#[test]
fn crashes_at_the_same_moment_keep_their_own_lines() {
    let dir = std::env::temp_dir().join(format!("binx-crowd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = "import process\n\nfn pay(order: Int) {\n  panic(\"the payment of {order} failed\")\n}\n\n\
        fn ship(order: Int) {\n  panic(\"no address for {order}\")\n}\n\n\
        fn main() {\n  var all: List[Process] = []\n  for i in 0..1_000 {\n    all.push(spawn pay(i))\n    \
        all.push(spawn ship(i))\n  }\n  for p in all { p.wait() }\n}\n";
    std::fs::write(dir.join("crowd.bx"), src).unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "crowd.bx"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    let lines: std::collections::HashSet<&str> = said.lines().collect();
    for i in 0..1_000 {
        for line in [
            format!("panic: the payment of {i} failed (at crowd.bx:4)"),
            format!("panic: no address for {i} (at crowd.bx:8)"),
        ] {
            assert!(lines.contains(line.as_str()), "{line} isn't there");
        }
    }
    let on = said
        .lines()
        .filter(|l| *l == "       this process stopped; the rest of the program goes on")
        .count();
    assert_eq!(on, 2_000);
    let _ = std::fs::remove_dir_all(&dir);
}

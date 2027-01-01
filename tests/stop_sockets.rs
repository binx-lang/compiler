//! `p.stop()` reaches a process that waits on a socket at once
//! (tests/stop_sockets/): it used to stop only when that wait ended.

use std::path::Path;
use std::process::Command;

fn passes(args: &[&str], workers: Option<&str>) {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stop_sockets");
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.arg("test").args(args).current_dir(d);
    c.env_remove("BINX_WORKERS");
    if let Some(n) = workers {
        c.env("BINX_WORKERS", n);
    }
    let o = c.output().unwrap();
    let said =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?} {workers:?}\n{said}");
}

#[test]
fn on_real_sockets() {
    for workers in ["1", "2", "8"] {
        passes(&["stops_test.bx"], Some(workers));
        passes(&["writes_test.bx"], Some(workers));
    }
}

#[test]
fn on_the_simulated_network() {
    passes(&["--seeds", "200", "stops_test.bx"], None);
}

/// Who asked for signals is stopped at the very moment their reader is about to
/// wait. The reader looked up its pipe once, so with the pipe closed it tried
/// again for ever: a core kept busy, and a channel that never ended. The runtime
/// is built with that moment stretched: without the repair, the first round hangs.
#[test]
#[cfg(unix)]
fn a_signal_reader_sees_that_its_pipe_closed() {
    readers_end("closed", "-DBX_STRETCH_WAITS");
}

/// The same when its pipe's number is another file's by then, which the system won't
/// watch. That ended the whole program: "cannot wait for I/O". It happened once in many
/// runs, on GitHub's Mac; here the runtime is built to have one of three waits refused.
#[test]
#[cfg(unix)]
fn a_wait_that_is_refused_is_tried_again() {
    readers_end("refused", "-DBX_REFUSE_WAITS");
}

#[cfg(unix)]
fn readers_end(name: &str, flag: &str) {
    use std::os::unix::fs::PermissionsExt;
    let d = std::env::temp_dir().join(format!("binx-signal-reader-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let real = std::env::var("CC").ok().filter(|c| !c.trim().is_empty());
    let real = real.unwrap_or_else(|| "cc".to_string());
    let cc = d.join("cc");
    std::fs::write(&cc, format!("#!/bin/sh\nexec {real} {flag} \"$@\"\n")).unwrap();
    std::fs::set_permissions(&cc, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        d.join("main.bx"),
        r#"import os
import process
import time

fn listen(give: Channel[Channel[String]]) {
  give.send(os.signals())
  time.sleep(60_000)
}

fn main() {
  let give: Channel[Channel[String]] = channel()
  for round in 0..40 {
    let asking = spawn listen(give)
    let signals = give.receive() ?? panic("nothing")
    time.sleep(round % 4)
    asking.stop()
    match signals.receive_within(5_000) {
      Closed -> {}
      Message(s) -> print("round {round}: a signal that nobody sent: {s}")
      TimedOut -> {
        print("round {round}: the reader never ended")
        return
      }
    }
  }
  print("every reader ended")
}
"#,
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .env("CC", &cc)
        .env("BINX_STILL_AFTER", "0") // no word about the first build
        .env("BINX_HOME", d.join("home"))
        .env("BINX_WORKERS", "4")
        .output()
        .unwrap();
    let said =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert_eq!(said, "every reader ended\n");
    let _ = std::fs::remove_dir_all(&d);
}

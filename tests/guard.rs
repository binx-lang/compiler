//! `binx guard`: a program watched from outside is told as frozen, as back, as
//! crashed; `--tell` gets every message, and `--restart` starts it again.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const BINX: &str = env!("CARGO_BIN_EXE_binx");

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-guard-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn build(dir: &Path, src: &str) {
    fs::write(dir.join("shop.bx"), src).unwrap();
    let o = Command::new(BINX)
        .args(["build", "shop.bx", "-o", "shop"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn guard(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(BINX);
    c.arg("guard").args(args).current_dir(dir);
    c
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

fn kill(signal: &str, pid: &str) {
    let done = Command::new("kill").args([signal, pid]).status().unwrap();
    assert!(done.success());
}

/// Did starting `program` fail, and was it said? (Emulated Intel starts a
/// missing program, which then ends at once with status 127.)
fn missing(said: &str, program: &str) -> bool {
    said.contains(&format!("cannot run ./{program}")) || said.contains("(exit status: 127)")
}

/// Starts a guard, and gives everything it and its program print, by line.
fn follow(mut c: Command) -> (Child, Receiver<String>) {
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    let e = child.stderr.take().unwrap();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        BufReader::new(out)
            .lines()
            .map_while(Result::ok)
            .for_each(|l| drop(tx.send(l)))
    });
    std::thread::spawn(move || {
        BufReader::new(e)
            .lines()
            .map_while(Result::ok)
            .for_each(|l| drop(tx2.send(l)))
    });
    (child, rx)
}

/// The next line that starts with `start`, without it.
fn wait_for(lines: &Receiver<String>, start: &str) -> String {
    let mut seen = Vec::new();
    loop {
        match lines.recv_timeout(Duration::from_secs(60)) {
            Ok(l) => match l.strip_prefix(start) {
                Some(rest) => return rest.to_string(),
                None => seen.push(l),
            },
            Err(_) => panic!("no line starts with {start:?}, only {seen:#?}"),
        }
    }
}

const PRINTS_ITS_PID: &str = r#"import command
import process
import time

fn main() -> ! {
  // A program it starts isn't the watched one: it must not see the pipe.
  let sh = command.new("sh").args(["-c", "echo $PPID $\{BINX_GUARD:-unseen\}"]).run()?
  let mark = process.landmark("nightly report", 1_000)
  print("pid {sh.output()}")
  time.sleep(120_000)
  mark.done()
}
"#;

#[test]
fn a_frozen_program_is_told_and_then_its_return() {
    let dir = temp("frozen");
    build(&dir, PRINTS_ITS_PID);
    let tell = dir.join("tell.sh");
    fs::write(&tell, "#!/bin/sh\necho \"told: $# $1\"\n").unwrap();
    fs::set_permissions(&tell, fs::Permissions::from_mode(0o755)).unwrap();
    let (mut g, lines) = follow(guard(
        &dir,
        &["--within", "2", "--tell", "./tell.sh", "./shop"],
    ));
    let first = wait_for(&lines, "pid ");
    let (pid, seen) = first.split_once(' ').unwrap();
    assert_eq!(seen, "unseen");
    // Its landmark's warning is passed on, as one argument.
    let late = wait_for(&lines, "told: 1 ");
    assert!(
        late.starts_with("shop: \"nightly report\" is stuck"),
        "{late}"
    );

    kill("-STOP", pid);
    let frozen = wait_for(&lines, "told: 1 ");
    assert!(
        frozen.starts_with("shop is frozen: no sign of life for"),
        "{frozen}"
    );
    kill("-CONT", pid);
    let back = wait_for(&lines, "told: 1 ");
    assert!(back.starts_with("shop responds again, after"), "{back}");

    // Stopping the guard stops the program.
    kill("-TERM", &g.id().to_string());
    assert!(g.wait().unwrap().success());
    assert!(!Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_frozen_program_starts_again() {
    let dir = temp("restart");
    build(&dir, PRINTS_ITS_PID);
    let (mut g, lines) = follow(guard(&dir, &["--within", "2", "--restart", "./shop"]));
    let first = wait_for(&lines, "pid ");
    let pid = first.split(' ').next().unwrap();
    kill("-STOP", pid);
    wait_for(&lines, "binx guard: shop is frozen");
    wait_for(&lines, "binx guard: starting shop again in 1 s");
    let second = wait_for(&lines, "pid ");
    assert_ne!(first, second);
    kill("-INT", &g.id().to_string());
    assert!(g.wait().unwrap().success());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_crash_is_told_and_the_pauses_grow() {
    let dir = temp("crash");
    build(&dir, "fn main() {\n  panic(\"no more paper\")\n}\n");
    let o = guard(&dir, &["--tell", "./missing.sh", "./shop"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(101));
    assert!(
        err(&o).contains("binx guard: shop ended by itself (exit status: 101)"),
        "{}",
        err(&o)
    );
    assert!(missing(&err(&o), "missing.sh"), "{}", err(&o));

    let o = guard(&dir, &["--tell", "false", "./shop"])
        .output()
        .unwrap();
    assert!(
        err(&o).contains("binx guard: false failed (exit status: 1)"),
        "{}",
        err(&o)
    );

    let (mut g, lines) = follow(guard(&dir, &["--restart", "./shop"]));
    for pause in ["1 s", "2 s", "4 s"] {
        assert_eq!(
            wait_for(&lines, "binx guard: starting shop again in "),
            pause
        );
    }
    // Asked to stop during a pause, it doesn't start it again.
    kill("-TERM", &g.id().to_string());
    assert!(g.wait().unwrap().success());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_program_that_ends_well_or_gives_no_signs() {
    let dir = temp("quiet");
    build(
        &dir,
        "import os\n\nfn main() {\n  print(os.args().join(\" \"))\n}\n",
    );
    let o = guard(&dir, &["--restart", "./shop", "--port", "80"])
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout), "--port 80\n");
    assert_eq!(err(&o), "");

    let o = guard(&dir, &["--within", "2", "--", "sleep", "4"])
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(err(&o).lines().count(), 1, "{}", err(&o));
    assert!(
        err(&o).contains("sleep gives no signs of life"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The guard's own end isn't the program's: macOS sends the signal of a pipe
/// nobody reads to the whole program, not to the thread that wrote.
#[test]
fn a_program_outlives_its_guard() {
    let dir = temp("outlives");
    build(
        &dir,
        "import time\n\nfn main() {\n  for _ in 0..25 {\n    time.sleep(100)\n  }\n  print(\"done\")\n}\n",
    );
    // The shell keeps the pipe's writing end for the program, and the reader
    // leaves after the first sign of life.
    let o = Command::new("sh")
        .args([
            "-c",
            "{ BINX_GUARD=9 ./shop 9>&1 >&3; echo $? >&3; } 3>said | head -c 1",
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "+");
    assert_eq!(fs::read_to_string(dir.join("said")).unwrap(), "done\n0\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mistakes_are_explained() {
    let dir = temp("mistakes");
    for (args, want) in [
        (&[][..], "binx guard needs a program to watch"),
        (&["--within"], "--within needs a number of seconds"),
        (
            &["--within", "1", "./shop"],
            "--within 1: expected a whole number of seconds, 2 or more",
        ),
        (&["--within", "soon", "./shop"], "--within soon: expected"),
        (&["--tell"], "--tell needs a program to run"),
        (&["--often", "./shop"], "unknown option `--often`"),
        (
            &["shop.bx"],
            "`binx build shop.bx -o app`, then `binx guard ./app`",
        ),
    ] {
        let o = guard(&dir, args).output().unwrap();
        assert!(!o.status.success());
        assert!(err(&o).contains(want), "{args:?}: {}", err(&o));
    }
    let o = guard(&dir, &["./nothing"]).output().unwrap();
    assert!(!o.status.success());
    assert!(missing(&err(&o), "nothing"), "{}", err(&o));
    let _ = fs::remove_dir_all(&dir);
}

/// Killed by a signal, a program has no code of its own: the guard's was 1, as of a program
/// that ended with 1.
#[test]
fn a_signal_is_told_as_a_shell_does() {
    let dir = temp("signal");
    build(&dir, "fn main() {\n  print(1)\n}\n");
    for (signal, code) in [("KILL", 137), ("ABRT", 134)] {
        let o = guard(&dir, &["/bin/sh", "-c", &format!("kill -{signal} $$")])
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(code), "{}", err(&o));
    }
    let _ = fs::remove_dir_all(&dir);
}

//! The `command` module (std/command.bx, runtime/command.c): running other
//! programs with arguments that never pass through a shell, input and both
//! outputs at once, exit codes and signals, time limits (a program that
//! ignores SIGTERM included), the environment and the folder, programs
//! that can't start, writing to and stopping one while it runs, waiting
//! twice, and 200 at once. The program gives its `.out` with LLVM, with
//! BinX's own code generator, unchecked, and with the c profile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/command")
}

/// A fresh folder for one run: the program writes files next to itself.
fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-command-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn running_other_programs() {
    let want = fs::read_to_string(dir().join("run.out")).unwrap();
    let modes: [(&str, &[&str], bool); 4] = [
        ("llvm", &["run"], true),
        ("own code generator", &["run"], false),
        ("unchecked", &["run", "--unchecked"], true),
        ("c profile", &["run", "--profile", "c"], true),
    ];
    for (label, args, llvm) in modes {
        let d = temp(&label.replace(' ', "-"));
        fs::copy(dir().join("run.bx"), d.join("run.bx")).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(args)
            .arg("run.bx")
            .current_dir(&d)
            .env("NO_COLOR", "1");
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        let got = String::from_utf8_lossy(&o.stdout);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(got, want, "run.bx ({label}) gave something else:\n{err}");
        // Only the c profile's note about its settings.
        assert!(
            err.is_empty() || err.starts_with("settings:"),
            "run.bx ({label}): {err}"
        );
        assert!(o.status.success(), "run.bx ({label}) failed");
        let _ = fs::remove_dir_all(&d);
    }
}

/// A limit that would allow nothing is a mistake in the program.
#[test]
fn a_limit_of_nothing() {
    let d = temp("nothing");
    fs::write(
        d.join("main.bx"),
        "import command\n\nfn main() -> ! {\n  let out = command.new(\"true\").output_limit(0).run()\n  print(out.code)\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("command: output_limit needs at least 1 byte, not 0"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&d);
}

/// The playground and `binx repl` have no operating system to start
/// programs in: they say so instead of failing strangely.
#[test]
fn the_interpreter_says_it_cant() {
    let d = temp("interp");
    fs::write(
        d.join("main.bx"),
        "import command\n\nfn main() -> ! {\n  print(command.new(\"echo\").run()?.output())\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", "main.bx"])
        .current_dir(&d)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let t = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!o.status.success(), "{t}");
    assert!(
        t.contains("the `command` module can't run in the playground or `binx repl`"),
        "{t}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "command.new(program)",
        ".args(list)",
        ".arg(a)",
        ".input(text)",
        ".input_bytes(b)",
        ".within(ms)",
        ".env(name, value)",
        ".clean_env()",
        ".dir(path)",
        ".run() -> Output!",
        ".start() -> Running!",
        "out.code",
        "out.signal",
        "out.output()",
        "out.errors()",
        "out.stdout",
        "out.stderr",
        "out.successful()",
        "out.failed()",
        "out.check() -> Output!",
        "r.write(text)",
        "r.write_bytes(b)",
        "r.close_input()",
        "r.running()",
        "r.wait() -> Output!",
        "r.stop()",
        "r.id()",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

/// `binx check --permissions` names it as "programs", the module column
/// lined up with the longer name; a program reaching nothing says so,
/// other programs included.
#[test]
fn the_permissions_list_names_it() {
    let d = temp("permissions");
    fs::write(
        d.join("main.bx"),
        "import command\nimport net\n\nfn main() -> ! {\n  let _ = net.connect(\"127.0.0.1\", 1)\n  print(command.new(\"true\").run()?.code)\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["check", "--permissions", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        o.status.success(),
        "{list}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(list.contains("your code: network, programs\n"), "{list}");
    assert!(
        list.contains("  network      import net     main.bx:2\n"),
        "{list}"
    );
    assert!(
        list.contains("  programs     import command main.bx:1\n"),
        "{list}"
    );

    fs::write(d.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["check", "--permissions", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        list.contains("Nothing reaches the network, files, the environment or other programs."),
        "{list}"
    );
    let _ = fs::remove_dir_all(&d);
}

/// Waiting for a program must leave the thread to the others: with a single
/// worker, time limits hold, and long input goes in while output comes out.
/// (A wait that kept the thread went unnoticed on computers with many cores.)
#[test]
fn one_worker_is_enough() {
    let f =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/regressions/command_limit_with_input.bx");
    let want = fs::read_to_string(f.with_extension("out")).unwrap();
    for llvm in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("run")
            .arg(&f)
            .env("BINX_WORKERS", "1")
            .env("BINX_LLVM", llvm)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            want,
            "BINX_LLVM={llvm}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

/// A program that uses `command` is still shared fairly: on Intel Linux, the
/// thread that makes busy processes give up their turn didn't start in it
/// (this module's buffer didn't fit in that thread's stack).
#[test]
fn a_busy_process_still_gives_up_its_turn() {
    let d = std::env::temp_dir().join(format!("binx-cmd-turns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let src = r#"import command
import time

fn busy(ready: Channel[Bool]) {
  ready.send(true)
  let from = time.now_ms()
  var n = 0
  while time.now_ms() - from < 8_000 {
    n = (n + 1) % 1000
  }
  print("the busy one ended first")
}

fn main() -> ! {
  print(command.new("echo").arg("started").run()?.output().trim())
  let ready: Channel[Bool] = channel()
  spawn busy(ready)
  let _ = ready.receive()
  time.sleep(50)
  print("main had its turn")
}
"#;
    std::fs::write(d.join("main.bx"), src).unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .env("BINX_WORKERS", "1")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "started\nmain had its turn\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A program started with `command` gets its three standard files and no
/// socket of the program that starts it: neither the listener (its port
/// would stay taken after a restart), nor accepted connections, nor those
/// it made, whichever of a name's addresses answered.
#[test]
fn a_started_program_inherits_no_sockets() {
    let d = temp("sockets");
    // On 127.0.0.1 only: `localhost` is often ::1 first, which refuses, and
    // the next address takes its place on the same descriptor number.
    let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let src = r#"import command
import net

fn main() -> ! {
  let l = net.listen(PORT) ?? panic("port taken")
  let made = net.connect("127.0.0.1", PORT)
  let accepted = l.accept() ?? panic("no accept")
  let other = net.connect("localhost", OTHER)
  let look = "n=0; i=3; while [ $i -lt 200 ]; do if [ -S /dev/fd/$i ]; then n=$((n+1)); fi; i=$((i+1)); done; echo $n sockets"
  let out = command.new("sh").args(["-c", look]).run()
  print(out.output().trim())
  other.close()
  accepted.close()
  made.close()
  l.close_listener()
}
"#
    .replace("PORT", "28471")
    .replace("OTHER", &v4.local_addr().unwrap().port().to_string());
    let file = d.join("sockets.bx");
    fs::write(&file, src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "0 sockets\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&d);
}

/// A program that is stopped may leave another behind that holds its outputs: nobody reads
/// on for that one.
#[test]
fn a_stopped_command_leaves_nothing_reading() {
    let d = temp("left");
    fs::write(
        d.join("main.bx"),
        r#"import command
import os
import process
import time

fn main() {
  // (The first one of all opens what the next ones share.)
  let _ = command.new("true").run()
  time.sleep(300)
  let files = os.usage().open_files
  let processes = process.stats().processes
  for _ in 0..10 {
    match command.new("sh").args(["-c", "sleep 8 & sleep 8"]).within(30).run() {
      ok(_) -> print("?")
      err(_) -> {}
    }
  }
  let r = command.new("sh").args(["-c", "sleep 8 & sleep 8"]).start() catch _ { panic("start") }
  r.stop()
  // (A busy machine takes its time. The ones left behind hold their ends for 8 seconds.)
  for _ in 0..40 {
    time.sleep(100)
    if os.usage().open_files == files and process.stats().processes == processes {
      break
    }
  }
  print("{os.usage().open_files - files} files, {process.stats().processes - processes} processes")
}
"#,
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "0 files, 0 processes\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// A process that is stopped just as `run` or `start` starts its program takes the program
/// with it, whatever the moment. It went on with nobody waiting for it, and its files
/// stayed open: here 1 to 61 of the 300, since a big environment makes the start slow.
#[test]
fn a_process_stopped_while_it_starts_a_program() {
    let d = temp("starting");
    fs::write(
        d.join("main.bx"),
        r#"import command
import os
import process
import time

fn work(how: Int, big: String) {
  var c = command.new("/bin/sleep").args(["NUMBER"])
  for i in 0..8 {
    c = c.env("BIG_{i}", big)
  }
  if how == 0 {
    let _ = c.run()
  } else if how == 1 {
    let _ = c.input("for its input").run()
  } else {
    let _ = c.start() catch _ { return }
    // (It was given, so it's no longer a part of this process: see below.)
    time.sleep(60_000)
  }
}

fn left() -> Int! {
  let out = command.new("/bin/sh").args(["-c", "ps -axo command | grep -c '^/bin/sleep NUMBER$'"]).run()?
  out.output().trim().to_int() ?? -1
}

fn main() -> ! {
  let _ = command.new("true").run()?
  time.sleep(300)
  let files = os.usage().open_files
  let processes = process.stats().processes
  let big = "x".repeat(100_000)
  for i in 0..300 {
    let p = spawn work(i % 2, big)
    time.sleep(i % 5)
    p.stop()
    let _ = p.wait()
  }
  var programs = -1
  for _ in 0..100 {
    programs = left()?
    time.sleep(50)  // (what `left` itself started is over too)
    if programs == 0 and process.stats().processes == processes and os.usage().open_files <= files {
      break
    }
  }
  print("{programs} programs, {os.usage().open_files - files} files, {process.stats().processes - processes} processes")

  // One that `start` gave goes on when its process is stopped: others may have it.
  let p = spawn work(2, big)
  while left()? == 0 {
    time.sleep(5)
  }
  time.sleep(100)
  p.stop()
  time.sleep(200)
  print("{left()?} that was given")
  let _ = command.new("/bin/sh").args(["-c", "kill $(ps -axo pid,command | grep '/bin/slee[p] NUMBER$' | sed 's/^ *//;s/ .*//')"]).run()?
}
"#
        // A number that no other test's `sleep` has.
        .replace("NUMBER", &format!("37.{}", std::process::id())),
    )
    .unwrap();
    for llvm in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            // (Without binx top: its socket is a file that opens when a program has lived
            // for a moment, on a slow computer after the files were counted.)
            .args(["run", "--no-top", "main.bx"])
            .current_dir(&d)
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "0 programs, 0 files, 0 processes\n1 that was given\n",
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// `command.collect` reads the outputs of a program that was started, and no other file of
/// this program: it took any number, read that file to its end, and closed it.
#[test]
fn only_a_programs_outputs_are_collected() {
    let d = temp("collect");
    fs::write(
        d.join("main.bx"),
        r#"import command
import fs

fn main() -> ! {
  fs.write("notes.txt", "mine")
  let file = fs.open("notes.txt")
  let got: Channel[Bytes!] = channel(1)
  for fd in [file.fd & 4_294_967_295, 77_000_000, -1] {
    command.collect("nobody", 100, 1, fd, "output", got)
    let bytes = got.receive() ?? panic("nothing came")
    print("{bytes.len()} bytes")
  }
  print(file.read_line() ?? "closed")
}
"#,
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "0 bytes\n0 bytes\n0 bytes\nmine\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&d);
}

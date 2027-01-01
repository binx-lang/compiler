//! `binx run` stops its program when it is stopped: a TERM sent to binx
//! (kill, docker stop, systemd, a CI time limit) goes on to the program,
//! which can finish its work; nothing is left running. Nor when binx is killed
//! outright (src/child.rs).

#[cfg(target_os = "linux")]
mod skip;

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

/// Builds `code` and starts it by `sh -c "<before> exec ./main"`, then waits
/// until it has written the file `ready`.
fn started(name: &str, code: &str, before: &str) -> (std::path::PathBuf, std::process::Child) {
    let dir = std::env::temp_dir().join(format!("binx-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.bx"), code).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let program = Command::new("sh")
        .args(["-c", &format!("{before} exec ./main")])
        .current_dir(&dir)
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !dir.join("ready").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the program never got ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    (dir, program)
}

/// The process that listened for signals was stopped: the first TERM ends the
/// program, as if nobody had ever listened. It was taken and forgotten.
#[test]
fn a_term_that_nobody_hears_ends_the_program() {
    use std::os::unix::process::ExitStatusExt;
    let (dir, mut program) = started(
        "nobody-hears",
        r#"import fs
import os
import process
import time

fn listen(ready: Channel[Bool]) {
  let stop = os.signals()
  ready.send(true)
  let _ = stop.receive()
}

fn main() -> ! {
  let ready: Channel[Bool] = channel()
  let p = spawn listen(ready)
  let _ = ready.receive()
  p.stop()
  let _ = p.wait()
  time.sleep(100)
  fs.write("ready", "")?
  time.sleep(20_000)
}
"#,
        "",
    );
    Command::new("kill")
        .args(["-TERM", &program.id().to_string()])
        .status()
        .unwrap();
    let start = Instant::now();
    let status = program.wait().unwrap();
    assert_eq!(status.signal(), Some(15), "{status:?}");
    assert!(start.elapsed() < Duration::from_secs(10));
    let _ = fs::remove_dir_all(&dir);
}

/// A server without room for one more connection (too many open files) waits a
/// little for some to close. It asked again and again, with a core of its own.
/// (On Linux: macOS drops the connections that it has no room for.)
#[test]
fn a_server_without_room_does_not_keep_a_core_busy() {
    let (dir, mut program) = started(
        "no-room",
        r#"import fs
import http
import net
import os
import time

fn main() -> ! {
  let web = net.listen(0) ?? panic("no port")
  // The clients are here too: they come first, and take all that the program
  // may open. Then a little is free again, for the server and two of them.
  var clients: List[net.Conn] = []
  while clients.len() < 200 {
    match net.connect("127.0.0.1", web.port) {
      ok(c) -> clients.push(c)
      err(_) -> break
    }
  }
  for i in 0..4 {
    clients[i].close()
  }
  spawn http.serve_on(web, 0, fn(_r) => http.text("hello"), http.Graceful(1), http.start_plain)
  time.sleep(200)
  let before = os.usage()
  time.sleep(1000)
  let after = os.usage()
  let ms = (after.cpu_user_ns + after.cpu_system_ns - before.cpu_user_ns - before.cpu_system_ns) / 1_000_000
  for c in clients {
    c.close()
  }
  time.sleep(300)
  let page = http.get("http://127.0.0.1:{web.port}/")?.body
  fs.write("ready", "{clients.len() < 200} {ms} {page}")?
}
"#,
        "ulimit -n 64;",
    );
    assert!(program.wait().unwrap().success());
    let said = fs::read_to_string(dir.join("ready")).unwrap();
    let parts: Vec<&str> = said.split(' ').collect();
    assert_eq!((parts[0], parts[2]), ("true", "hello"), "{said}");
    let ms: u32 = parts[1].parse().unwrap();
    assert!(ms < 300, "{ms} ms of work in a second of waiting");
    let _ = fs::remove_dir_all(&dir);
}

/// A stop that goes to the whole group (Ctrl+C, systemd, `timeout`) reaches the program,
/// and `binx run` or `binx guard` too, which pass it on. Two signals, one stop: the second
/// counted as "stop at once", and cut the work that was being finished.
#[test]
fn a_stop_for_the_whole_group_is_one_stop() {
    use std::os::unix::process::CommandExt;
    let d = std::env::temp_dir().join(format!("binx-group-stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("t.bx"),
        "import os\nimport time\n\nfn main() {\n  let stop = os.signals()\n  print(\"ready\")\n  let _ = stop.receive()\n  time.sleep(700)\n  print(\"finished\")\n}\n",
    )
    .unwrap();
    let binx = env!("CARGO_BIN_EXE_binx");
    let o = std::process::Command::new(binx)
        .args(["build", "t.bx", "-o", "t"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    for (what, sig) in [
        (vec![binx, "run", "t.bx"], "-TERM"),
        (vec![binx, "guard", "./t"], "-TERM"),
        (vec![binx, "guard", "./t"], "-INT"),
        (vec!["./t"], "twice"),
    ] {
        let mut p = std::process::Command::new(what[0])
            .args(&what[1..])
            .current_dir(&d)
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(p.stdout.take().unwrap());
        let mut line = String::new();
        std::io::BufRead::read_line(&mut out, &mut line).unwrap();
        assert_eq!(line, "ready\n", "{what:?}");
        let group = format!("-{}", p.id());
        for s in if sig == "twice" {
            vec!["-TERM", "-TERM"]
        } else {
            vec![sig]
        } {
            let k = std::process::Command::new("kill")
                .args([s, "--", &group])
                .status();
            assert!(k.unwrap().success());
        }
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut out, &mut rest).unwrap();
        let mut errs = String::new();
        std::io::Read::read_to_string(&mut p.stderr.take().unwrap(), &mut errs).unwrap();
        let _ = p.wait();
        assert!(rest.contains("finished"), "{what:?} {sig}: {rest}{errs}");
        assert!(
            !errs.contains("second stop signal"),
            "{what:?} {sig}: {errs}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The first program of a container (process 1) ends when it's asked to: the system lets
/// that one ignore the signal, and `docker stop` waited ten seconds and killed it.
#[cfg(target_os = "linux")]
#[test]
fn the_first_program_of_a_container_stops() {
    let d = std::env::temp_dir().join(format!("binx-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("t.bx"),
        "import time\n\nfn main() {\n  print(\"ready\")\n  time.sleep(20_000)\n}\n",
    )
    .unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "t.bx", "-o", "t"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    // A process 1 of its own, if this computer lets us make one.
    let Some(with) = ["unshare -pf", "unshare -Urpf", "sudo -n unshare -pf"]
        .into_iter()
        .find(|w| {
            std::process::Command::new("sh")
                .args(["-c", &format!("{w} true 2>/dev/null")])
                .status()
                .is_ok_and(|s| s.success())
        })
    else {
        skip::skip("process-1", "no process 1 of our own here");
        return;
    };
    let script = format!(
        "{with} sh -c 'exec ./t' > out & for i in $(seq 100); do grep -q ready out && break; sleep 0.1; done; \
         S=${{SUDO:-}}; case '{with}' in sudo*) S='sudo -n';; esac; \
         P=$(pgrep -n -x t); b=$(date +%s); $S kill -TERM $P; wait $!; echo \"status $? after $(( $(date +%s) - b ))\""
    );
    let o = std::process::Command::new("sh")
        .args(["-c", &script])
        .current_dir(&d)
        .output()
        .unwrap();
    let all = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        all.contains("status 143 after 0") || all.contains("status 143 after 1"),
        "{all}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

//! `binx top`: a program (unless it's built with `--no-top`, or binx.json's
//! `"build": {"top": false}`) answers on a socket in
//! /tmp/binx-<user id>/ with its processes; a plain `binx build` has none.

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-top-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

extern "C" {
    fn getuid() -> u32;
}

fn socket(pid: u32) -> PathBuf {
    PathBuf::from(format!("/tmp/binx-{}/{pid}.sock", unsafe { getuid() }))
}

/// Named processes, a named channel with two messages waiting, and five
/// workers; it runs until killed.
const PROGRAM: &str = r#"import process
import time

fn worker(n: Int) {
  var total = 0
  for i in 0..n {
    total += i
    time.sleep(20)
  }
  print(total)
}

fn listener(inbox: Channel[String]) {
  while true {
    let m = inbox.receive() ?? "none"
    print(m)
  }
}

fn main() {
  let mail: Channel[String] = channel_named("mailer")
  mail.send("a")
  mail.send("b")
  let l = spawn listener(channel())
  let _ = process.register(l, "listener")
  for i in 0..5 {
    spawn worker(1000000)
  }
  print("started")
  time.sleep(60000)
}
"#;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(exe: &Path) -> Running {
    let mut c = Command::new(exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Wait for "started": every process exists by then.
    let mut out = c.stdout.take().unwrap();
    let mut buf = [0u8; 8];
    use std::io::Read;
    let _ = out.read(&mut buf);
    Running(c)
}

fn snapshot(d: &Path, pid: u32) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let o = binx(d, &["top", "--once", &pid.to_string()]);
        if o.status.success() || Instant::now() > deadline {
            return text(&o);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn with_top_shows_the_processes() {
    let d = dir("with");
    fs::write(d.join("app.bx"), PROGRAM).unwrap();
    let o = binx(&d, &["build", "--with-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let p = start(&d.join("app"));
    let pid = p.0.id();
    // The workers may still be on their way to sleep when "started" is
    // printed: look again until they're all there (a busy machine).
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut t = snapshot(&d, pid);
    while !(t.contains("6 sleeping") && t.contains("1 receiving")) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        t = snapshot(&d, pid);
    }
    assert!(t.contains(&format!("app (pid {pid})")), "{t}");
    assert!(t.contains("7 processes"), "{t}");
    assert!(t.contains("6 sleeping") && t.contains("1 receiving"), "{t}");
    for want in ["main", "worker", "listener", "mailer"] {
        assert!(t.contains(want), "{want} missing:\n{t}");
    }
    // The listener's line shows its registered name.
    assert!(
        t.lines()
            .any(|l| l.contains("receiving") && l.trim_end().ends_with("listener")),
        "{t}"
    );
    // The named channel's two waiting messages.
    assert!(
        t.lines()
            .any(|l| l.starts_with("mailer") && l.split_whitespace().nth(1) == Some("2")),
        "{t}"
    );

    // A viewer that hangs up at once, again and again, doesn't stop it.
    for _ in 0..20 {
        let mut s = UnixStream::connect(socket(pid)).unwrap();
        let _ = s.flush();
        drop(s);
    }
    std::thread::sleep(Duration::from_millis(200));
    let t = snapshot(&d, pid);
    assert!(t.contains("7 processes"), "{t}");

    // Killed: its socket is left behind, and `binx top` cleans it up.
    drop(p);
    let o = binx(&d, &["top", "--once", &pid.to_string()]);
    assert!(!o.status.success());
    assert!(
        text(&o).contains(&format!("there is no program with pid {pid}")),
        "{}",
        text(&o)
    );
    let _ = binx(&d, &["top", "--once"]);
    assert!(!socket(pid).exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn without_it_there_is_no_socket() {
    let d = dir("plain");
    fs::write(d.join("app.bx"), PROGRAM).unwrap();
    let o = binx(&d, &["build", "--no-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    // Sockets of programs killed long ago go first: this one may get the
    // process number of one of them.
    let _ = binx(&d, &["top", "--once"]);
    let p = start(&d.join("app"));
    let pid = p.0.id();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!socket(pid).exists());
    let o = binx(&d, &["top", "--once", &pid.to_string()]);
    assert!(!o.status.success());
    assert!(text(&o).contains("can't be watched"), "{}", text(&o));
    drop(p);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_program_that_ends_removes_its_socket() {
    let d = dir("ends");
    fs::write(
        d.join("app.bx"),
        "import time\n\nfn main() {\n  time.sleep(300)\n  print(\"done\")\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "--with-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let mut c = Command::new(d.join("app"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = c.id();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !socket(pid).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(socket(pid).exists());
    assert!(c.wait().unwrap().success());
    assert!(!socket(pid).exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn every_build_has_it_and_binx_json_turns_it_off() {
    let d = dir("json");
    fs::write(d.join("app.bx"), PROGRAM).unwrap();
    let json = |top: &str| {
        let build = format!(r#"{{"name": "app", "version": "0.1.0"{top}}}"#);
        fs::write(d.join("binx.json"), build).unwrap();
    };
    let watched = |args: &[&str], out: &str| {
        let o = binx(&d, &[&["build", "app.bx", "-o", out], args].concat());
        assert!(o.status.success(), "{}", text(&o));
        let p = start(&d.join(out));
        // Well after the moment it opens at.
        std::thread::sleep(Duration::from_millis(600));
        let there = socket(p.0.id()).exists();
        assert!(!there || snapshot(&d, p.0.id()).contains("7 processes"));
        (there, text(&o))
    };
    json("");
    assert!(watched(&[], "app").0);
    assert!(!watched(&["--no-top"], "app1").0);
    json(r#", "build": {"top": false}"#);
    let (there, said) = watched(&[], "app2");
    assert!(!there);
    assert!(said.contains("`binx top` can't look into it"), "{said}");
    // The command's word wins.
    assert!(watched(&["--with-top"], "app3").0);
    json(r#", "build": {"top": "yes"}"#);
    let o = binx(&d, &["build", "app.bx", "-o", "app4"]);
    assert!(!o.status.success());
    assert!(
        text(&o).contains("\"top\" is true or false"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_critical_program_has_only_what_it_was_asked_for() {
    let d = dir("critical");
    fs::write(
        d.join("app.bx"),
        "import time\n\nfn main() {\n  print(\"started\")\n  time.sleep(20_000)\n}\n",
    )
    .unwrap();
    fs::write(d.join("binx.json"), r#"{"name": "pump", "edition": "2027", "critical": true, "processes": {"memory": {"each": "16 MB", "together": "64 MB"}}, "sandbox": true}"#).unwrap();
    let args = ["build", "app.bx", "-o", "app", "--with-top"];
    for there in [false, true] {
        let o = binx(&d, &args[..if there { 5 } else { 4 }]);
        assert!(o.status.success(), "{}", text(&o));
        let p = start(&d.join("app"));
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(socket(p.0.id()).exists(), there);
    }
    let _ = fs::remove_dir_all(&d);
}

/// Most tools end within milliseconds: they don't open anything.
#[test]
fn a_program_opens_its_socket_only_after_a_moment() {
    let d = dir("moment");
    fs::write(d.join("app.bx"), "import fs\nimport os\n\nfn main() {\n  let folder = (os.args().last() ?? \"\")\n  print(fs.exists(\"{folder}/{os.pid()}.sock\"))\n}\n").unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let folder = socket(0).parent().unwrap().to_path_buf();
    // (A computer that stands still for so long right then: not every time.)
    let early = (0..5).any(|_| {
        let o = Command::new(d.join("app")).arg(&folder).output().unwrap();
        text(&o).trim() == "false"
    });
    assert!(early);
    let _ = fs::remove_dir_all(&d);
}

/// The sockets of all the user's programs are in one folder: one that somebody
/// broke into can't take the others' away. (It used to be allowed to write
/// there, to remove its own at the end.)
#[test]
fn a_sandboxed_program_can_t_touch_the_sockets() {
    let d = dir("boxed");
    fs::write(
        d.join("app.bx"),
        r#"import fs
import os
import time

fn main() {
  let folder = os.args().last() ?? ""
  var broken = 2
  fs.remove("{folder}/{os.pid()}.sock") catch _ { broken -= 1 }
  fs.write("{folder}/another", "x") catch _ { broken -= 1 }
  print(broken > 0 ? "broken" : "safe")
  time.sleep(60_000)
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("binx.json"),
        r#"{"name": "app", "version": "0.1.0", "sandbox": {"write": ["data"]}}"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));

    // One that was left behind, by a program that can't exist.
    let left = socket(2_147_483_646);
    fs::create_dir_all(left.parent().unwrap()).unwrap();
    fs::write(&left, "").unwrap();
    let mut c = Command::new(d.join("app"))
        .arg(left.parent().unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = c.stdout.take().unwrap();
    let mut said = [0u8; 5];
    use std::io::Read;
    out.read_exact(&mut said).unwrap();
    let p = Running(c);
    assert_eq!(&said, b"safe\n");
    assert!(!left.exists(), "it wasn't swept");
    assert!(socket(p.0.id()).exists());
    assert!(snapshot(&d, p.0.id()).contains("1 process: 1 sleeping"));
    let pid = p.0.id();
    drop(p);
    let _ = binx(&d, &["top", "--once"]);
    assert!(!socket(pid).exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn bad_arguments() {
    let d = dir("args");
    let o = binx(&d, &["top", "--fast"]);
    assert!(!o.status.success());
    assert!(text(&o).contains("not `--fast`"), "{}", text(&o));
    let o = binx(&d, &["top", "--once", "999999999"]);
    assert!(!o.status.success());
    assert!(
        text(&o).contains("there is no program with pid 999999999"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn binx_run_includes_it_named_after_the_file() {
    let d = dir("run");
    fs::write(
        d.join("watched_by_run.bx"),
        "import time\n\nfn main() {\n  time.sleep(3000)\n}\n",
    )
    .unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(&d)
        .args(["run", "watched_by_run.bx"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Its socket is named after the program's pid, not `binx run`'s: find
    // it by the name it reports.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut found = String::new();
    while found.is_empty() && Instant::now() < deadline {
        if let Ok(rd) = fs::read_dir(socket(0).parent().unwrap()) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let Some(pid) = name.strip_suffix(".sock") else {
                    continue;
                };
                let o = binx(&d, &["top", "--once", pid]);
                if text(&o).contains("watched_by_run (pid") {
                    found = text(&o);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(found.contains("1 process: 1 sleeping"), "{found}");
    let _ = c.wait();
    let _ = fs::remove_dir_all(&d);
}

/// Several programs: `binx top` lists them. One watched live until it ends,
/// and one with more processes than fit, cut unless `--all`.
#[test]
fn lists_watches_and_cuts() {
    let d = dir("many");
    let crowd = PROGRAM.replace("for i in 0..5 {", "for i in 0..60 {");
    fs::write(d.join("crowd.bx"), crowd).unwrap();
    fs::write(
        d.join("short.bx"),
        // Alive until the test is about to watch it, then 3 s more: never
        // gone before `binx top` draws a page, however busy the machine.
        format!(
            "import fs\nimport time\n\nfn main() {{\n  print(\"started\")\n  while not fs.exists(\"{}\") {{\n    time.sleep(20)\n  }}\n  time.sleep(3000)\n}}\n",
            d.join("go").display()
        ),
    )
    .unwrap();
    for (src, exe) in [("crowd.bx", "crowd"), ("short.bx", "short")] {
        let o = binx(&d, &["build", "--with-top", src, "-o", exe]);
        assert!(o.status.success(), "{}", text(&o));
    }
    let crowd = start(&d.join("crowd"));
    let short = start(&d.join("short"));
    let (cpid, spid) = (crowd.0.id(), short.0.id());

    // Every program that can be watched (other tests' too, so at least 2).
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut t = text(&binx(&d, &["top"]));
    while !(t.contains(&cpid.to_string()) && t.contains(&spid.to_string()))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(100));
        t = text(&binx(&d, &["top"]));
    }
    assert!(t.contains("BinX programs can be watched:"), "{t}");
    assert!(t.contains("Watch one with `binx top <pid>`."), "{t}");

    // 62 processes: 50 shown, the rest counted; `--all` shows every one.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut t = snapshot(&d, cpid);
    while !t.contains("62 processes") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        t = snapshot(&d, cpid);
    }
    assert!(t.contains("... and 12 more"), "{t}");
    let all = text(&binx(&d, &["top", "--once", "--all", &cpid.to_string()]));
    assert!(!all.contains("more (the most memory first"), "{all}");

    // Watched live: a page a second, until the program ends.
    fs::write(d.join("go"), "").unwrap();
    let o = binx(&d, &["top", &spid.to_string()]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("refreshed every second"), "{t}");
    assert!(
        t.contains(&format!("The program (pid {spid}) has ended.")),
        "{t}"
    );
    drop(short);
    drop(crowd);
    let _ = fs::remove_dir_all(&d);
}

/// A process that waits for a message takes 256 bytes. When functions got a
/// second entrance, one that was started with a channel ran two functions
/// deep: it took 1 KB, and a million of them 1.1 GB instead of 370 MB.
/// Nothing noticed.
///
/// One that needs a little more takes 512 bytes: it used to be 1 KB at once.
#[test]
fn a_small_process_stays_small() {
    let d = dir("small");
    fs::write(
        d.join("app.bx"),
        "import time\n\nfn waiter(go: Channel[Int], done: Channel[Int], i: Int) {\n  let _ = go.receive()\n  done.send(i)\n}\n\n// Also called, not only started.\nfn both(go: Channel[Int], name: String) -> Int {\n  let _ = go.receive()\n  name.len()\n}\n\n// The answer in two registers is a second entrance too.\nfn number(go: Channel[Int], name: String) -> Bool? {\n  let _ = go.receive()\n  name == \"a\"\n}\n\n// Needs a little more than 256 bytes: 512, not 1 KB.\nfn player(go: Channel[Int], name: String) -> ! {\n  var points = 0\n  while true {\n    match go.receive() {\n      some(n) -> {\n        points += n\n        if points < 0 {\n          return error(\"{name} lost\")\n        }\n      }\n      none -> break\n    }\n  }\n}\n\nfn main() {\n  let go: Channel[Int] = channel()\n  let done: Channel[Int] = channel()\n  for i in 0..100 {\n    spawn waiter(go, done, i)\n    spawn both(go, \"Montreal\")\n    spawn number(go, \"Montreal\")\n    spawn player(go, \"Montreal\")\n  }\n  time.sleep(300)\n  print(\"ready\")\n  time.sleep(20_000)\n  print(both(go, \"Laval\"))\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "--with-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let run = start(&d.join("app"));
    let pid = run.0.id().to_string();
    snapshot(&d, run.0.id()); // waits until it answers
    let shot = text(&binx(&d, &["top", "--once", "--all", &pid]));
    for (name, room) in [
        ("waiter", 256),
        ("both", 256),
        ("number", 256),
        ("player", 512),
    ] {
        let of: Vec<i64> = shot
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .filter(|f| f.len() >= 5 && f[4] == name)
            .map(|f| {
                let n: f64 = f[2].parse().unwrap();
                (n * if f[3] == "B" { 1.0 } else { 1024.0 }) as i64
            })
            .collect();
        assert_eq!(of.len(), 100, "{name}:\n{shot}");
        let most = of.iter().max().unwrap();
        assert!(*most <= room, "a process of `{name}` takes {most} bytes");
    }
    let _ = fs::remove_dir_all(&d);
}

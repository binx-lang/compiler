//! `binx top`: a program (unless it's built with `--no-top`, or binx.json's
//! `"build": {"top": false}`) answers on a socket in
//! /tmp/binx-<user id>/ with its processes; a plain `binx build` has none.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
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
        .reads()
        .unwrap()
}

/// On macOS a program that starts at the same moment as another one may get the other's
/// pipes too: whoever reads those then waits until both have ended. Two tests waited like
/// that for each other's program, until GitHub stopped them. So one starts at a time.
static STARTS: Mutex<()> = Mutex::new(());

trait OneAtATime {
    fn starts(&mut self) -> std::io::Result<Child>;
    fn reads(&mut self) -> std::io::Result<Output>;
}

impl OneAtATime for Command {
    fn starts(&mut self) -> std::io::Result<Child> {
        let _alone = STARTS.lock().unwrap_or_else(|e| e.into_inner());
        self.spawn()
    }

    fn reads(&mut self) -> std::io::Result<Output> {
        self.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .starts()?
            .wait_with_output()
    }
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
  // As the standard library names its own: binx top leaves those out.
  let idle: Channel[Int] = channel_named("binx.http.idle:http://laval.example")
  idle.send(1)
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
        .starts()
        .unwrap();
    // Wait for "started": every process exists by then.
    let mut out = c.stdout.take().unwrap();
    let mut buf = [0u8; 8];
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
    assert!(!t.contains("binx.http"), "{t}");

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
    // Long enough for a machine that pauses for half a second.
    fs::write(
        d.join("app.bx"),
        "import time\n\nfn main() {\n  time.sleep(3_000)\n  print(\"done\")\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "--with-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let mut c = Command::new(d.join("app"))
        .stdout(Stdio::null())
        .starts()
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
        let o = Command::new(d.join("app")).arg(&folder).reads().unwrap();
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
        .starts()
        .unwrap();
    let mut out = c.stdout.take().unwrap();
    let mut said = [0u8; 5];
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
        // Long: other tests' programs are asked too, and one that has every file open is
        // slow to answer. It ends when the test has seen it.
        "import fs\nimport time\n\nfn main() {\n  while not fs.exists(\"seen\") {\n    time.sleep(50)\n  }\n}\n",
    )
    .unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(&d)
        .args(["run", "watched_by_run.bx"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .starts()
        .unwrap();
    // Its socket is named after the program's pid, not `binx run`'s: find
    // it by the name it reports.
    let deadline = Instant::now() + Duration::from_secs(60);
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
    fs::write(d.join("seen"), "").unwrap();
    let _ = c.wait();
    assert!(found.contains("1 process: 1 sleeping"), "{found}");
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

/// A shop where some orders ask for a line that isn't there, a tax divides by
/// zero, and a card is refused, with its number in the message.
const SHOP: &str = r#"import process
import time

fn price(line: List[Int], at: Int) -> Int {
  line[at]
}

fn order(n: Int) {
  print(price([525, 725], n % 3))
}

fn tax(total: Int, parts: Int) {
  print(total / parts)
}

fn card(number: String) {
  panic("card {number} refused")
}

fn closed() {
  panic("the shop is closed")
}

fn visitor(go: Channel[Int], cart: List[Int]) {
  let _ = go.receive()
  print(cart.len())
}

fn main() {
  let go: Channel[Int] = channel()
  for i in 0..30 {
    spawn order(i)
  }
  spawn tax(1437, 0)
  spawn card("4000-1234")
  spawn closed()
  for _ in 0..3_000 {
    spawn visitor(go, [])
  }
  let big = spawn visitor(go, List.filled(9_000, 1))
  let _ = process.register(big, "big cart")
  time.sleep(500)
  print("started")
  time.sleep(1_000)
  for _ in 0..500 {
    spawn visitor(go, [])
  }
  time.sleep(120_000)
}
"#;

/// The output of the shop's own `print`s goes nowhere: it has to go on.
fn shop(d: &Path) -> Running {
    fs::write(d.join("shop.bx"), SHOP).unwrap();
    let o = binx(d, &["build", "shop.bx", "-o", "shop"]);
    assert!(o.status.success(), "{}", text(&o));
    let run = Running(
        Command::new(d.join("shop"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .starts()
            .unwrap(),
    );
    // The visitors who come at the end are there.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !snapshot(d, run.0.id()).contains("3,502 processes") {
        assert!(Instant::now() < deadline, "{}", snapshot(d, run.0.id()));
        std::thread::sleep(Duration::from_millis(100));
    }
    run
}

/// Whether one line has all of these words, in this order.
fn has_line(text: &str, words: &str) -> bool {
    text.lines()
        .any(|l| l.split_whitespace().collect::<Vec<_>>().join(" ") == words)
}

/// What crashed, how often and on which line, and where the memory is: never
/// the values that the program works with.
#[test]
fn shows_crashes_and_the_biggest_functions() {
    let d = dir("shop");
    let run = shop(&d);
    let pid = run.0.id().to_string();
    let t = snapshot(&d, run.0.id());
    for want in [
        "3,502 processes: 3,501 receiving, 1 sleeping",
        "list index out of bounds 10",
        "division by zero 1",
        "the shop is closed 1",
        "panic 1",
    ] {
        assert!(
            t.lines().any(|l| l
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .starts_with(want)),
            "{want}:\n{t}"
        );
    }
    for place in ["shop.bx:5", "shop.bx:13", "shop.bx:17", "shop.bx:21"] {
        assert!(t.contains(place), "{place}:\n{t}");
    }
    assert!(!t.contains("4000") && !t.contains("1437"), "{t}");
    assert!(
        t.lines()
            .any(|l| l.starts_with("visitor ") && l.contains("3,501")),
        "{t}"
    );
    // The biggest is found among all of them, though it came last.
    assert!(
        t.lines()
            .any(|l| l.contains("KB") && l.ends_with("big cart")),
        "{t}"
    );
    assert!(t.contains("... and 3,452 more"), "{t}");

    // For another program to read.
    let j = text(&binx(&d, &["top", "--json", &pid]));
    for want in [
        "\"processes\": 3502,",
        "\"crashed\": 13,",
        "\"what\": \"division by zero\", \"where\": \"shop.bx:13\", \"times\": 1,",
        "\"function\": \"visitor\", \"processes\": 3501,",
        "\"name\": \"big cart\"}",
    ] {
        assert!(j.contains(want), "{want}:\n{j}");
    }
    assert!(!j.contains("4000"), "{j}");
    assert_eq!(j.matches("\"id\": ").count(), 200);
    let all = text(&binx(&d, &["top", "--json", "--all", &pid]));
    assert_eq!(all.matches("\"id\": ").count(), 3502);

    // A viewer that asks for everything and never reads it: the next one waits
    // for its turn, not for ever.
    let mut stuck = UnixStream::connect(socket(run.0.id())).unwrap();
    stuck.write_all(b"all\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let from = Instant::now();
    let o = binx(&d, &["top", "--once", &pid]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        from.elapsed() < Duration::from_secs(15),
        "{:?}",
        from.elapsed()
    );
    drop(stuck);
    let _ = fs::remove_dir_all(&d);
}

/// The place of a crash in a function that only computes was a text that had been freed: what
/// another process wrote there since was shown in its place, and it went on counting wrongly.
#[test]
fn the_place_of_a_crash_stays_what_it_was() {
    let d = dir("place");
    fs::write(
        d.join("till.bx"),
        r#"import process
import time

fn total(xs: List[Int], n: Int) -> Int {
  var sum = 0
  for i in 0..n {
    sum += xs[i] * 3
  }
  sum
}

fn job(n: Int) {
  print(total([1, 2, 3], n))
}

fn cards(n: Int) -> List[String] {
  var all: List[String] = []
  for i in 0..n {
    all.push("the card of customer {i} is 4111-1111-1111-1111 ".repeat(1 + i % 8))
  }
  all
}

fn holder() {
  let mine = cards(4_000)
  time.sleep(60_000)
  print(mine.len())
}

fn main() {
  for _ in 0..5 {
    (spawn job(10)).wait()
  }
  for _ in 0..16 {
    spawn holder()
  }
  let mine = cards(4_000)
  time.sleep(1_000)
  print("started")
  time.sleep(60_000)
  print(mine.len())
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "till.bx", "-o", "till"]);
    assert!(o.status.success(), "{}", text(&o));
    let run = start(&d.join("till"));
    let t = snapshot(&d, run.0.id());
    assert!(
        t.lines().any(|l| l
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .starts_with("list index out of bounds 5 ")),
        "{t}"
    );
    assert!(t.contains("till.bx:7") && !t.contains("4111"), "{t}");
    drop(run);
    let _ = fs::remove_dir_all(&d);
}

/// A program busy with a viewer that never reads leaves it after ten seconds. Who comes
/// after that one waits for its turn: it gave up after five.
#[test]
fn waits_longer_than_a_viewer_that_never_reads() {
    let d = dir("patient");
    fs::write(d.join("app.bx"), PROGRAM).unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let run = start(&d.join("app"));
    snapshot(&d, run.0.id()); // (its socket is there)
    let mut real = UnixStream::connect(socket(run.0.id())).unwrap();
    real.write_all(b"top\n").unwrap();
    let mut says = Vec::new();
    real.read_to_end(&mut says).unwrap();

    // A program that says nothing to the first who asks, and then what a real one says.
    let busy = Running(Command::new("sleep").arg("60").starts().unwrap());
    let place = socket(busy.0.id());
    let door = std::os::unix::net::UnixListener::bind(&place).unwrap();
    let answers = std::thread::spawn(move || {
        let _first = door.accept().unwrap();
        loop {
            let (mut next, _) = door.accept().unwrap();
            // The question is read first, as a program does: on Linux, closing with
            // something unread is a broken connection to the one who asks.
            let _ = next.read(&mut [0; 64]);
            let _ = next.write_all(&says);
        }
    });
    let o = binx(&d, &["top", "--once", &busy.0.id().to_string()]);
    let _ = fs::remove_file(&place);
    assert!(o.status.success(), "{}", text(&o));
    assert!(!answers.is_finished());
    let _ = fs::remove_dir_all(&d);
}

/// The places of each server: how many are inside, the most that may be, the
/// most that ever were, and how many were turned away.
#[test]
fn shows_the_places_of_servers() {
    let d = dir("places");
    fs::write(
        d.join("app.bx"),
        r#"import http
import net
import os

fn hello(_req: http.Request) -> http.Response {
  http.text("hello")
}

fn echo(c: net.Conn) {
  while true {
    match c.read() {
      some(_) -> {}
      none -> return
    }
  }
}

fn web(port: Int) {
  http.serve(port, hello) catch e { print(e.message) }
}

fn main() -> ! {
  http.set_limits(http.Limits(connections: 4, per_visitor: 4, private_addresses: true))
  spawn web(os.args()[0].to_int() ?? 0)
  let doors = net.listen(os.args()[1].to_int() ?? 0) ?? panic("no port")
  print("started")
  doors.serve(echo, net.Limits(connections: 100, per_visitor: 2, private_addresses: true))
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let free = || {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let (web, other) = (free(), free());
    let run = Running(
        Command::new(d.join("app"))
            .args([web.to_string(), other.to_string()])
            .stdout(Stdio::null())
            .starts()
            .unwrap(),
    );
    let pid = run.0.id();
    let connect = |port: u16| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Ok(c) => return c,
                Err(e) => assert!(Instant::now() < deadline, "{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let wait_for = |line: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let t = snapshot(&d, pid);
            if has_line(&t, line) {
                return t;
            }
            assert!(Instant::now() < deadline, "{line}:\n{t}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // Before anybody came, both already say their port: it was 0 until the first visitor.
    wait_for(&format!("web server, port {web} 0 4 0 0"));
    wait_for(&format!("server, port {other} 0 100 0 0"));

    // Every place of the web server; and three of one visitor at the other,
    // which lets each in twice.
    let inside: Vec<_> = (0..4).map(|_| connect(web)).collect();
    let visitor: Vec<_> = (0..3).map(|_| connect(other)).collect();
    wait_for(&format!("web server, port {web} 4 4 4 0 FULL"));
    let t = wait_for(&format!("server, port {other} 2 100 2 1"));
    assert!(t.contains("uploads in memory"), "{t}");

    // They leave: the places are free, and the highest stays.
    drop(inside);
    drop(visitor);
    wait_for(&format!("web server, port {web} 0 4 4 0"));
    wait_for(&format!("server, port {other} 0 100 2 1"));
    let _ = fs::remove_dir_all(&d);
}

/// A request that waits for a slow server, inside of a web server: that's where one looks
/// at night. Its stack has grown, so it isn't where small ones are.
#[test]
fn looks_inside_a_request_that_waits() {
    let d = dir("inside");
    fs::write(
        d.join("app.bx"),
        r#"import http
import os

fn ask_the_bank(port: String) -> String! {
  let res = http.get("http://127.0.0.1:{port}/pay")
  res.body
}

fn checkout(req: http.Request) -> http.Response! {
  http.text(ask_the_bank(os.args()[1]) + req.path)
}

fn main() -> ! {
  http.routes().get('/pay', checkout).serve(os.args()[0].to_int() ?? 0)
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let bank = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bank_port = bank.local_addr().unwrap().port();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let run = Running(
        Command::new(d.join("app"))
            .args([port.to_string(), bank_port.to_string()])
            .stdout(Stdio::null())
            .starts()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut c = loop {
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(c) => break c,
            Err(e) => assert!(Instant::now() < deadline, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    write!(c, "GET /pay HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let _asked = bank.accept().unwrap();
    std::thread::sleep(Duration::from_millis(500));

    let pid = run.0.id();
    let t = snapshot(&d, pid);
    let line = t
        .lines()
        .find(|l| l.starts_with(&format!("127.0.0.1:{bank_port} ")))
        .expect(&t);
    let id = line.split_whitespace().nth(4).unwrap();
    let o = binx(&d, &["top", "--once", &pid.to_string(), "--process", id]);
    let one = text(&o);
    assert!(one.contains("IT'S IN"), "{one}");
    assert!(
        one.contains(&format!("(waits for 127.0.0.1:{bank_port}, ")),
        "{one}"
    );
    // Which function of the program asked, and for whom.
    let at = |name: &str| one.lines().position(|l| l.contains(name)).expect(&one);
    assert!(
        at("ask_the_bank") < at("checkout") && at("checkout") < at("serve_conn"),
        "{one}"
    );
    let _ = fs::remove_dir_all(&d);
}

/// Every file that the program may have was open when somebody looked: nobody got an answer
/// any more, until it started again.
#[test]
fn answers_again_after_files_ran_out() {
    let d = dir("files");
    fs::write(
        d.join("t.bx"),
        r#"import fs
import time

fn main() -> ! {
  time.sleep(500)
  var held: List[fs.File] = []
  while true {
    let f: fs.File! = fs.open("/etc/hosts")
    match f {
      ok(f) -> held.push(f)
      err(_) -> break
    }
  }
  time.sleep(4_000)
  for f in held {
    f.close()
  }
  time.sleep(60_000)
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "t.bx", "-o", "t"]);
    assert!(o.status.success(), "{}", text(&o));
    let mut child = Command::new("sh")
        .args(["-c", "ulimit -n 100; exec ./t"])
        .current_dir(&d)
        .starts()
        .unwrap();
    let pid = child.id();
    let path = socket(pid);
    std::thread::sleep(Duration::from_millis(1_500));
    let waits = std::os::unix::net::UnixStream::connect(&path);
    std::thread::sleep(Duration::from_millis(3_500));
    drop(waits);
    let mut c = std::os::unix::net::UnixStream::connect(&path).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    std::io::Write::write_all(&mut c, b"all").unwrap();
    let mut b = [0; 16];
    let n = std::io::Read::read(&mut c, &mut b).unwrap_or(0);
    let _ = child.kill();
    let _ = child.wait();
    assert!(n > 0, "nobody answers");
}

#[test]
fn says_how_it_is_used() {
    for ask in ["--help", "-h"] {
        let o = binx(Path::new("."), &["top", ask]);
        assert!(o.status.success(), "{}", text(&o));
        let t = text(&o);
        for want in ["binx top PID", "--process ID", "--once", "--all", "--json"] {
            assert!(t.contains(want), "{want} missing: {t}");
        }
    }
}

/// How long a web server takes for its answers: most of them, and the slow ones that
/// an average would hide.
#[test]
fn shows_how_long_answers_take() {
    let d = dir("answers");
    fs::write(
        d.join("app.bx"),
        r#"import http
import os
import time

fn route(req: http.Request) -> http.Response {
  if req.path == "/slow" {
    time.sleep(300)
  }
  http.text("ok")
}

fn main() -> ! {
  http.serve(os.args()[0].to_int() ?? 0, route)
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let run = Running(
        Command::new(d.join("app"))
            .arg(port.to_string())
            .stdout(Stdio::null())
            .starts()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut c = loop {
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(c) => break c,
            Err(e) => assert!(Instant::now() < deadline, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // 3 of 100 are slow: 95 of 100 aren't, and 99 of 100 are.
    use std::io::{Read, Write};
    for i in 0..100 {
        let path = if i % 40 == 7 { "/slow" } else { "/" };
        write!(c, "GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let mut got = Vec::new();
        let mut part = [0; 512];
        while !got.ends_with(b"\r\n\r\nok") {
            let n = c.read(&mut part).unwrap();
            assert!(n > 0, "closed");
            got.extend_from_slice(&part[..n]);
        }
    }
    let o = binx(&d, &["top", "--json", &run.0.id().to_string()]);
    let j = text(&o);
    let of = |name: &str| -> f64 {
        let at = j.find(&format!("\"{name}\": ")).expect(&j) + name.len() + 4;
        let end = j[at..].find([',', '}']).unwrap();
        j[at..at + end].parse().unwrap()
    };
    assert!(j.contains("\"answers\": [{\"last_ms\": "), "{j}");
    assert_eq!(of("count"), 100.0, "{j}");
    assert!(of("p50_ns") < 100e6 && of("p95_ns") < 290e6, "{j}");
    assert!((300e6..2e9).contains(&of("p99_ns")), "{j}");
    assert!(of("slowest_ns") >= of("p99_ns"), "{j}");
    let t = snapshot(&d, run.0.id());
    assert!(t.contains("\nANSWERS "), "{t}");
    let head = t.lines().find(|l| l.starts_with("ANSWERS ")).unwrap();
    assert_eq!(
        head.split("  ")
            .filter(|w| !w.is_empty())
            .map(str::trim)
            .collect::<Vec<_>>(),
        ["ANSWERS", "HOW MANY", "50% IN", "95% IN", "99% IN", "SLOWEST"]
    );
    assert!(t.contains("\nsince the start  "), "{t}");
    let _ = fs::remove_dir_all(&d);
}

/// Which server outside processes wait for, how many, and for how long. A visitor of
/// this program isn't one: an address is personal data.
#[test]
fn shows_the_servers_that_processes_wait_for() {
    let d = dir("outside");
    fs::write(
        d.join("app.bx"),
        r#"import net
import os

fn ask(port: Int) -> ! {
  let c = net.connect("localhost", port)?
  c.write("how much?")
  print(c.read() ?? "gone")
}

fn asks(port: Int) {
  ask(port) catch e { print(e.message) }
}

fn ask_file(path: String) -> ! {
  let c = net.connect_unix(path, 1_000)?
  print(c.read() ?? "gone")
}

fn asks_file(path: String) {
  ask_file(path) catch e { print(e.message) }
}

fn hear(c: net.Conn) {
  print(c.read() ?? "gone")
}

fn main() -> ! {
  let port = os.args()[0].to_int() ?? 0
  spawn asks(port)
  spawn asks(port)
  spawn asks_file(os.args()[2])
  let l = net.listen(os.args()[1].to_int() ?? 0) ?? panic("no port")
  l.serve(hear, net.Limits())
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    // It answers nobody. Only on 127.0.0.1: "localhost" is often ::1 first, so the
    // name has to come along to the next address.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let own = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let path = std::env::temp_dir().join(format!("binx-top-out-{}", std::process::id()));
    let _ = fs::remove_file(&path);
    let _file = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let run = Running(
        Command::new(d.join("app"))
            .args([&port.to_string(), &own.to_string()])
            .arg(&path)
            .stdout(Stdio::null())
            .starts()
            .unwrap(),
    );
    let pid = run.0.id();
    let two: Vec<_> = (0..2).map(|_| server.accept().unwrap().0).collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    let _visitor = loop {
        match std::net::TcpStream::connect(("127.0.0.1", own)) {
            Ok(c) => break c,
            Err(e) => assert!(Instant::now() < deadline, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    std::thread::sleep(Duration::from_millis(1_500));

    let t = snapshot(&d, pid);
    let part: Vec<&str> = t
        .lines()
        .skip_while(|l| !l.starts_with("WAITING FOR A SERVER"))
        .skip(1)
        .take_while(|l| !l.is_empty())
        .collect();
    assert_eq!(part.len(), 2, "{t}");
    let line = part.iter().find(|l| l.contains("localhost")).expect(&t);
    let words: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(words[..2], [&format!("localhost:{port}"), "2"], "{t}");
    let longest: f64 = words[2].parse().unwrap();
    assert!((1.4..60.0).contains(&longest) && words[3] == "s", "{line}");
    assert_eq!(words[5], "(asks)", "{t}");

    // That process says the same of itself.
    let o = binx(
        &d,
        &["top", "--once", &pid.to_string(), "--process", words[4]],
    );
    let one = text(&o);
    let waits = format!("(waits for localhost:{port}, ");
    assert!(one.contains(&waits), "{one}");

    // Answered: nobody waits there any more.
    drop(two);
    let deadline = Instant::now() + Duration::from_secs(10);
    while snapshot(&d, pid).contains("localhost") {
        assert!(Instant::now() < deadline, "somebody still waits");
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = fs::remove_file(&path);
    let _ = fs::remove_dir_all(&d);
}

/// One process: the functions it's in, the one that waits first.
#[test]
fn shows_what_one_process_is_in() {
    let d = dir("one");
    fs::write(
        d.join("app.bx"),
        r#"import process
import time

fn pause(ms: Int) {
  time.sleep(ms)
}

fn deliver(order: Int, go: Channel[Int]) -> Int {
  if order > 0 {
    return deliver(order - 1, go) + 1
  }
  go.receive() ?? 0
}

fn courier(go: Channel[Int], stops: Int) {
  print(deliver(stops, go))
}

fn sleeper() {
  while true {
    pause(60_000)
    print("on")
  }
}

fn busy() {
  var n = 0
  while n >= 0 {
    n = (n * 31 + 7) % 1_000_003
  }
  print(n)
}

// Runs and waits, again and again, at different depths.
fn restless(depth: Int) {
  if depth > 0 {
    restless(depth - 1)
    return
  }
  time.sleep(0)
}

fn mover() {
  var n = 0
  while true {
    n = (n + 1) % 40
    restless(n)
  }
}

fn main() {
  let go: Channel[Int] = channel()
  let ana = spawn courier(go, 3)
  let _ = process.register(ana, "Ana")
  let far = spawn courier(go, 5_000)
  let _ = process.register(far, "Far")
  let s = spawn sleeper()
  let _ = process.register(s, "Sleeper")
  let b = spawn busy()
  let _ = process.register(b, "Busy")
  let m = spawn mover()
  let _ = process.register(m, "Mover")
  time.sleep(300)
  print("started")
  time.sleep(120_000)
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let run = start(&d.join("app"));
    let pid = run.0.id().to_string();
    let page = snapshot(&d, run.0.id());
    let id_of = |name: &str| {
        let line = page.lines().find(|l| l.trim_end().ends_with(name));
        let line = line.unwrap_or_else(|| panic!("{name}:\n{page}"));
        line.split_whitespace().next().unwrap().to_string()
    };
    let look = |id: &str| text(&binx(&d, &["top", "--once", &pid, "--process", id]));
    // Its lines "   1  deliver   (waits here)", as names.
    let inside = |t: &str| -> Vec<String> {
        t.lines()
            .skip_while(|l| *l != "IT'S IN")
            .skip(1)
            .map(|l| l.split_whitespace().nth(1).unwrap().to_string())
            .collect()
    };

    let t = look(&id_of("Ana"));
    assert!(
        t.contains("registered as Ana") && t.contains("state:  receiving"),
        "{t}"
    );
    assert_eq!(
        inside(&t),
        ["deliver", "deliver", "deliver", "deliver", "courier"],
        "{t}"
    );
    assert_eq!(
        inside(&look(&id_of("Sleeper"))),
        ["sleep", "pause", "sleeper"]
    );
    assert_eq!(inside(&look("1")), ["sleep", "main"]);

    // Very deep: the first 64.
    let t = look(&id_of("Far"));
    let far = inside(&t);
    assert!(far.len() == 64 || far.is_empty(), "{t}");
    assert!(far.iter().all(|f| f == "deliver"), "{t}");

    // One that never waits, and one that never stands still: whatever is
    // shown is a way that exists, and nothing breaks.
    assert!(look(&id_of("Busy")).contains("started in: busy"));
    let mover = id_of("Mover");
    for _ in 0..40 {
        let t = look(&mover);
        let names = inside(&t);
        assert!(names.is_empty() || names.last().unwrap() == "mover", "{t}");
        assert!(
            names
                .iter()
                .all(|n| ["sleep", "restless", "mover"].contains(&n.as_str())),
            "{t}"
        );
    }

    let o = binx(&d, &["top", "--once", &pid, "--process", "999999"]);
    assert!(
        !o.status.success() && text(&o).contains("no process 999999 now"),
        "{}",
        text(&o)
    );
    let o = binx(&d, &["top", &pid, "--process", "Ana"]);
    assert!(
        !o.status.success() && text(&o).contains("takes a process's ID"),
        "{}",
        text(&o)
    );
    // Watched live until the process ends: here, one that isn't there.
    let o = binx(&d, &["top", &pid, "--process", "999999"]);
    assert!(
        text(&o).contains("Process 999999 has ended"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

/// A look every minute: what grew since the first one.
#[test]
fn remembers_the_last_minutes() {
    let d = dir("past");
    let run = shop(&d);
    let t = snapshot(&d, run.0.id());
    assert!(!t.contains("LAST MINUTE"), "{t}");
    std::thread::sleep(Duration::from_secs(61));
    let t = snapshot(&d, run.0.id());
    assert!(t.contains("LAST MINUTE"), "{t}");
    // The first look came 0.15 s after the start, before the last 500.
    assert!(has_line(&t, "processes 3,002 3,502 +500"), "{t}");
    assert!(has_line(&t, "crashed 13 13 same"), "{t}");
    let grew = t.lines().find(|l| l.starts_with("visitor ")).unwrap();
    assert!(grew.contains('+'), "{t}");
    let j = text(&binx(&d, &["top", "--json", &run.0.id().to_string()]));
    assert_eq!(
        j.matches("\"held\": ").count(),
        3,
        "now and two looks:\n{j}"
    );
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

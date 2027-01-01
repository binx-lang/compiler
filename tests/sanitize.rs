//! `--sanitize`: the C runtime built and linked with the C compiler's
//! sanitizers (AddressSanitizer, ThreadSanitizer, UndefinedBehaviorSanitizer),
//! to find memory errors, data races and undefined behavior in the runtime
//! under real programs: many processes, channels, maps, strings.
//!
//! A sanitizer needs the C compiler's runtime library for it, and some
//! systems can't run one (ThreadSanitizer in Docker's default sandbox, both
//! on some macOS versions with Apple's clang). Each is first tried on a
//! one-line C program: where that fails too, its BinX checks are skipped,
//! saying so. GitHub CI's Linux runners run all three.

mod skip;

use skip::skip;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sanitize-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Runs a command, killing it after `secs` (a broken sanitizer can hang).
fn run_for(cmd: &mut Command, secs: u64) -> Option<Output> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // Read while it runs: a pipe holds 64 KB, or only 4 on a busy system,
    // and a program whose pipe is full waits for ever.
    fn reader(mut from: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = from.read_to_end(&mut all);
            all
        })
    }
    let stdout = reader(child.stdout.take()?);
    let stderr = reader(child.stderr.take()?);
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(Output {
                status,
                stdout: stdout.join().ok()?,
                stderr: stderr.join().ok()?,
            });
        }
        if start.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The C compiler for these tests: BINX_TEST_SANITIZE_CC if set (CI on
/// macOS sets Homebrew's LLVM: Xcode 16's ThreadSanitizer reports a write
/// race at one instruction, on a global it can't name, that no other
/// sanitizer build finds: Linux with GCC or clang, or LLVM 23 on macOS; see
/// docs/testing.md), else CC, else Homebrew's LLVM (Xcode's freezes on some
/// macOS versions, and these tests were skipped there), else `cc`.
fn c_compiler() -> String {
    ["BINX_TEST_SANITIZE_CC", "CC"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|c| !c.trim().is_empty()))
        .unwrap_or_else(|| {
            let brew = "/opt/homebrew/opt/llvm/bin/clang";
            let there = cfg!(target_os = "macos") && Path::new(brew).is_file();
            (if there { brew } else { "cc" }).to_string()
        })
}

/// Can this system run a C program built with `-fsanitize=<name>`?
fn works(d: &Path, name: &str) -> bool {
    let c = d.join("probe.c");
    fs::write(
        &c,
        "#include <stdio.h>\nint main(void) { puts(\"ok\"); return 0; }\n",
    )
    .unwrap();
    let exe = d.join(format!("probe-{name}"));
    let built = Command::new(c_compiler())
        .arg(format!("-fsanitize={name}"))
        .arg("-o")
        .arg(&exe)
        .arg(&c)
        .output()
        .is_ok_and(|o| o.status.success());
    let ran = built
        && run_for(&mut Command::new(&exe), 20)
            .is_some_and(|o| o.status.success() && o.stdout == b"ok\n");
    if !ran {
        skip(
            "sanitize",
            &format!("this system can't run C programs built with -fsanitize={name}"),
        );
    }
    ran
}

fn binx(d: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_binx"));
    cmd.args(args)
        .current_dir(d)
        .env("CC", c_compiler())
        .env("BINX_HOME", d.join("home"));
    // The runtime's coverage (ci/coverage.sh) is read by the system's
    // LLVM tools: counted with another compiler, its files are in a format
    // they may not read.
    if std::env::var("BINX_TEST_SANITIZE_CC").is_ok_and(|c| !c.trim().is_empty()) {
        cmd.env_remove("BINX_RUNTIME_COVERAGE")
            .env_remove("BINX_RUNTIME_PROFILE");
    }
    run_for(&mut cmd, 600).expect("binx didn't finish in 10 minutes")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// Fifty processes building strings and sending results, then a map: the
/// scheduler's queues, work stealing, channels and the allocator, on every
/// worker thread at once.
const BUSY: &str = r#"fn worker(id: Int, out: Channel[Int]) {
  var total = 0
  for i in 0..10000 {
    let s = "Québec {id} {i}"
    total = total + s.len()
  }
  out.send(total)
}

fn main() {
  let out: Channel[Int] = channel(100)
  for id in 0..50 {
    spawn worker(id, out)
  }
  var sum = 0
  for _ in 0..50 {
    sum = sum + (out.receive() ?? 0)
  }
  print(sum)
  var m: Map[String, Int] = {}
  for i in 0..20000 {
    m["k{i}"] = i
  }
  print(m.len())
}
"#;

const BUSY_OUT: &str = "7344500\n20000\n";

/// A test file for `binx test --sanitize`.
const TESTS: &str = r#"fn double(n: Int) -> Int {
  n * 2
}

fn test_double() {
  assert_eq(double(21), 42)
}

fn test_text() {
  assert_eq("Montréal".len(), 9)
}
"#;

/// Ends with processes that sleep, wait for a message or share a limit.
const ALIVE: &str = r#"import process
import time

fn sleeper(names: List[String]) {
  time.sleep(60_000)
  print(names.join(", "))
}

fn listener(orders: Channel[String]) {
  process.share_cores(2)
  process.share_memory("64 MB")
  while true {
    match orders.receive() {
      some(o) -> print(o)
      none -> return
    }
  }
}

fn main() {
  let orders: Channel[String] = channel()
  var all: List[Process] = []
  for n in 0..50 {
    all.push(spawn sleeper(["latte".repeat(n * 100), "croissant"]))
    all.push(spawn listener(orders))
  }
  time.sleep(300)
  print("done")
}
"#;

/// Runs the busy program and the tests under one sanitizer and checks
/// that nothing was reported.
fn check(name: &str) {
    let d = dir(name);
    if !works(&d, name) {
        let _ = fs::remove_dir_all(&d);
        return;
    }
    fs::write(d.join("busy.bx"), BUSY).unwrap();
    let o = binx(&d, &["run", "--sanitize", name, "busy.bx"]);
    let e = err(&o);
    assert!(o.status.success(), "--sanitize {name}:\n{e}");
    assert_eq!(out(&o), BUSY_OUT, "--sanitize {name}:\n{e}");
    assert!(
        !e.contains("Sanitizer") && !e.contains("runtime error:"),
        "--sanitize {name} reported a problem:\n{e}"
    );
    assert!(
        e.contains(&format!("  sanitizers: {name} (")),
        "the settings don't say so:\n{e}"
    );

    // The same in a test run, and in a built program, whose note says so.
    // Reading requests: addresses, cookies and forms, broken ones included.
    // The output is the same as without a sanitizer.
    for program in ["url_values", "form_values"] {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/regressions");
        let source = from.join(format!("{program}.bx"));
        let o = binx(&d, &["run", "--sanitize", name, source.to_str().unwrap()]);
        let e = err(&o);
        assert!(
            o.status.success() && !e.contains("Sanitizer") && !e.contains("runtime error:"),
            "{program}, --sanitize {name}:\n{e}"
        );
        let expected = fs::read_to_string(from.join(format!("{program}.out"))).unwrap();
        assert_eq!(out(&o), expected, "{program}, {name}");
    }

    // Places handed from process to process (process.share_cores).
    let hard = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/share_cores/hard.bx");
    let o = binx(&d, &["run", "--sanitize", name, hard.to_str().unwrap()]);
    let e = err(&o);
    assert!(
        o.status.success() && !e.contains("Sanitizer") && !e.contains("runtime error:"),
        "share_cores, --sanitize {name}:\n{e}"
    );
    assert!(
        out(&o).contains("100000, 20000, crashed, 1000"),
        "{}",
        out(&o)
    );

    // A table that eight processes read and write at once (std/shared.bx).
    let busy = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/shared/busy.bx");
    let o = binx(&d, &["run", "--sanitize", name, busy.to_str().unwrap()]);
    let e = err(&o);
    assert!(
        o.status.success() && !e.contains("Sanitizer") && !e.contains("runtime error:"),
        "shared/busy, --sanitize {name}:\n{e}"
    );
    assert_eq!(
        out(&o),
        "0 broken, 0 left, 0 bytes\n0 broken, true\n0 broken, true\n1000 tables\n",
        "shared/busy, {name}"
    );

    // A program that ends while others still work: what they hold isn't
    // forgotten memory.
    fs::write(d.join("alive.bx"), ALIVE).unwrap();
    let o = binx(&d, &["run", "--sanitize", name, "alive.bx"]);
    let e = err(&o);
    assert!(
        o.status.success() && !e.contains("Sanitizer") && !e.contains("runtime error:"),
        "alive, --sanitize {name}:\n{e}"
    );
    assert_eq!(out(&o), "done\n", "alive, {name}");

    // Big values freed between turns, on several cores, under limits; and
    // what's left of them when the program ends. `shared_items` lets go of
    // lists whose items it still uses, 100 at a time: two cores then change
    // the same counts, if they can (4,096 at a time showed nothing).
    for (program, at_once, expected) in [
        (
            "limit",
            4096,
            "alone: finished\ntogether: finished, finished\n",
        ),
        ("many", 4096, "3000000\n"),
        ("shared_items", 100, "16000000\n"),
    ] {
        let project = d.join(program);
        fs::create_dir_all(&project).unwrap();
        let source = project.join(format!("{program}.bx"));
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/frees/{program}.bx")),
            &source,
        )
        .unwrap();
        fs::write(
            project.join("binx.json"),
            format!(
                "{{\"name\": \"frees\", \"edition\": \"2027\", \"processes\": {{\"free_at_once\": {at_once}}}}}"
            ),
        )
        .unwrap();
        let o = binx(&d, &["run", "--sanitize", name, source.to_str().unwrap()]);
        let e = err(&o);
        assert!(
            o.status.success() && !e.contains("Sanitizer") && !e.contains("runtime error:"),
            "frees/{program}, --sanitize {name}:\n{e}"
        );
        assert_eq!(out(&o), expected, "frees/{program}, {name}");
    }

    fs::write(d.join("calc_test.bx"), TESTS).unwrap();
    let o = binx(&d, &["test", &format!("--sanitize={name}"), "calc_test.bx"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("2 passed"), "{}", out(&o));
    let o = binx(&d, &["build", "--sanitize", name, "busy.bx", "-o", "busy"]);
    assert!(o.status.success(), "{}", err(&o));
    let o = binx(&d, &["report", "--info", "./busy"]);
    assert!(
        out(&o).contains(&format!("--sanitize {name}"))
            || err(&o).contains(&format!("--sanitize {name}")),
        "{}{}",
        out(&o),
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

/// AddressSanitizer watches the runtime's C code, not the code BinX makes.
/// So here freed memory is overwritten with garbage: a value read after it
/// was let go of gives a wrong answer, or a crash.
#[test]
fn values_are_never_read_after_they_are_freed() {
    let d = dir("garbage");
    if works(&d, "address") {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        for program in [
            "borrowed/all",
            "regressions/constants_kept",
            "regressions/eight_parameters",
            "regressions/loop_list_changed",
            "regressions/method_values",
            "regressions/deep_values",
            "regressions/form_values",
            "regressions/shared_table",
            "regressions/shared_limit",
        ] {
            let exe = d.join("program");
            let source = tests.join(format!("{program}.bx"));
            let args = ["build", "--sanitize", "address", source.to_str().unwrap()];
            let o = binx(&d, &[&args[..], &["-o", exe.to_str().unwrap()]].concat());
            assert!(o.status.success(), "{program}: {}", err(&o));
            let o = Command::new(&exe)
                .current_dir(&d)
                .env("BINX_SYSTEM_MALLOC", "1") // every block, not whole arenas
                .env(
                    "ASAN_OPTIONS",
                    "max_free_fill_size=1048576:free_fill_byte=219",
                )
                .output()
                .unwrap();
            let expected = fs::read_to_string(tests.join(format!("{program}.out"))).unwrap();
            assert_eq!(out(&o), expected, "{program}:\n{}", err(&o));
        }
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn undefined_behavior_sanitizer_finds_nothing() {
    check("undefined");
}

#[test]
fn address_sanitizer_finds_nothing() {
    check("address");
}

/// The scheduler's queues are read by other workers without a lock (to
/// decide whether stealing is worth it): through relaxed atomics, so
/// ThreadSanitizer sees no race. A new unsynchronized access fails here.
#[test]
fn thread_sanitizer_finds_no_race() {
    check("thread");
}

#[test]
fn sanitize_mistakes() {
    let d = dir("mistakes");
    fs::write(d.join("hello.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    for (args, want) in [
        (
            &["run", "--sanitize", "leak", "hello.bx"][..],
            "there is no sanitizer `leak`: the sanitizers are address (memory errors), owner (a value touched by the wrong process), thread (data races) and undefined (undefined behavior)",
        ),
        (
            &["run", "--sanitize=address,thread", "hello.bx"][..],
            "`address` and `thread` can't be in one program",
        ),
        (
            &["run", "--sanitize"][..],
            "`--sanitize` needs a sanitizer: address, owner, thread or undefined",
        ),
        (
            &["run", "--sanitize", "--strict", "hello.bx"][..],
            "`--sanitize` needs a sanitizer",
        ),
    ] {
        let o = binx(&d, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}"); // the command was mistyped
        assert!(err(&o).contains(want), "{args:?}:\n{}", err(&o));
    }

    // The compiler that `CC` names can't do it (`cat` makes no program).
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "--sanitize", "undefined", "hello.bx"])
        .current_dir(&d)
        .env("CC", "/bin/cat")
        .env("BINX_HOME", d.join("home"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let want = "an empty C program built by `/bin/cat` with it fails or freezes too";
    assert!(err(&o).contains(want), "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

/// Messages: several processes on one socket, closed while they wait.
const MESSAGES: &str = r#"import net

fn echo(s: net.Udp, done: Channel[Bool]) {
  while true {
    match s.receive() {
      some(p) -> s.send(p.from, p.data) catch _e {}
      none -> {
        done.send(true)
        return
      }
    }
  }
}

fn ask(port: Int, done: Channel[Int]) {
  var sum = 0
  let c = net.udp_connect("127.0.0.1", port) catch _e {
    done.send(-1)
    return
  }
  for i in 0..200 {
    c.send("{i}".to_bytes()) catch _e {}
    let back = c.receive_within(10_000) catch _e {
      "0".to_bytes()
    }
    sum += back.to_string_lossy().to_int() ?? 0
  }
  c.close()
  done.send(sum)
}

fn main() -> ! {
  let s = net.udp_on("127.0.0.1", 0)?
  let ended: Channel[Bool] = channel()
  for _ in 0..4 {
    spawn echo(s, ended)
  }
  let sums: Channel[Int] = channel()
  for _ in 0..4 {
    spawn ask(s.port, sums)
  }
  var all = 0
  for _ in 0..4 {
    all += sums.receive() ?? 0
  }
  s.close()
  for _ in 0..4 {
    ended.receive()
  }
  print(all)
}
"#;

#[test]
fn messages_have_no_race_and_no_memory_error() {
    for name in ["thread", "address", "undefined"] {
        let d = dir(&format!("messages-{name}"));
        if works(&d, name) {
            fs::write(d.join("messages.bx"), MESSAGES).unwrap();
            let o = binx(&d, &["run", "--sanitize", name, "messages.bx"]);
            assert_eq!(out(&o), "79600\n", "--sanitize {name}:\n{}", err(&o));
            assert!(
                !err(&o).contains("Sanitizer") && !err(&o).contains("runtime error:"),
                "--sanitize {name}:\n{}",
                err(&o)
            );
        }
        let _ = fs::remove_dir_all(&d);
    }
}

/// Processes of every kind that `binx top` can meet: they start, end, crash,
/// go deep and come back, wait, and have names, for some seconds.
const RESTLESS: &str = r#"import process
import time

fn deep(n: Int) -> Int {
  if n == 0 {
    time.sleep(1)
    return 0
  }
  deep(n - 1) + 1
}

fn mover(until: Int) {
  var n = 0
  while time.now_ms() < until {
    n = (n + 7) % 90
    let _ = deep(n)
  }
}

fn price(line: List[Int], at: Int) -> Int {
  line[at]
}

fn child(n: Int, words: List[String], done: Channel[Int]) {
  if n % 97 == 0 {
    print(price([], n))
  }
  done.send(words.join(" ").len())
}

fn parent(until: Int) {
  let done: Channel[Int] = channel(8)
  var sum = 0
  while time.now_ms() < until {
    for i in 1..20 {
      spawn child(i, ["Montreal", "{i}", "Laval"], done)
    }
    for _ in 1..20 {
      sum += done.receive() ?? 0
    }
  }
  if sum == 0 {
    print("nothing came")
  }
}

// A named channel, full and empty in turns, with somebody waiting in it.
fn taker(until: Int) {
  let mail: Channel[Int] = channel_named("mail")
  while time.now_ms() < until {
    let _ = mail.receive_within(5)
  }
}

fn giver(until: Int) {
  let mail: Channel[Int] = channel_named("mail")
  while time.now_ms() < until {
    for i in 0..50 {
      mail.send(i)
    }
    time.sleep(1)
  }
}

// Has a name for a moment, and ends with it.
fn passer(done: Channel[Int]) {
  time.sleep(1)
  done.send(1)
}

fn names(until: Int, n: Int) {
  let done: Channel[Int] = channel()
  while time.now_ms() < until {
    let p = spawn passer(done)
    let _ = process.register(p, "passer {n}")
    let _ = done.receive()
  }
}

// Always takes memory that nobody had before: some megabytes a second.
fn grower(until: Int) {
  var kept: List[String] = []
  while time.now_ms() < until {
    for i in 0..1_000 {
      kept.push("order {i} of Montreal")
    }
    time.sleep(10)
  }
  if kept.len() == 0 {
    print("nothing kept")
  }
}

fn main() {
  let until = time.now_ms() + 4_000
  for i in 0..4 {
    let m = spawn mover(until)
    let _ = process.register(m, "mover {i}")
    spawn parent(until)
    spawn taker(until)
    spawn giver(until)
    spawn names(until, i)
  }
  let lost: Channel[Int] = channel(1)
  for i in 0..5 {
    spawn child(97 * i, [], lost)
  }
  spawn grower(until)
  time.sleep(4_500)
  print("done")
}
"#;

/// `binx top` reads what other threads are writing, all the time, on purpose.
/// Both sides have to be marked, and it may not read freed memory: looked at
/// hundreds of times, not only by the program itself once a minute.
#[test]
fn binx_top_looks_without_a_race() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    extern "C" {
        fn getuid() -> u32;
    }
    for name in ["thread", "address"] {
        let d = dir(&format!("top-{name}"));
        if !works(&d, name) {
            let _ = fs::remove_dir_all(&d);
            continue;
        }
        fs::write(d.join("app.bx"), RESTLESS).unwrap();
        let o = binx(&d, &["build", "--sanitize", name, "app.bx", "-o", "app"]);
        assert!(o.status.success(), "{}", err(&o));
        let child = Command::new(d.join("app"))
            .stdout(Stdio::piped())
            .stderr(Stdio::from(fs::File::create(d.join("err.txt")).unwrap()))
            .spawn()
            .unwrap();
        let socket = format!("/tmp/binx-{}/{}.sock", unsafe { getuid() }, child.id());
        let ask = |what: &str| -> Option<String> {
            let mut c = UnixStream::connect(&socket).ok()?;
            c.write_all(what.as_bytes()).ok()?;
            let mut text = String::new();
            c.read_to_string(&mut text).ok()?;
            text.ends_with("end\n").then_some(text)
        };
        let (mut looks, mut stacks, mut listed) = (0, 0, false);
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            let Some(all) = ask("all\n") else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            looks += 1;
            // Whoever is there, one by one: most have moved on or ended.
            let ids = all.lines().filter_map(|l| l.strip_prefix("proc\t"));
            for id in ids.filter_map(|l| l.split('\t').next()).take(12) {
                listed = true;
                if let Some(one) = ask(&format!("one {id}\n")) {
                    looks += 1;
                    stacks += one.contains("\nin\t") as i32;
                }
            }
        }
        let o = child.wait_with_output().unwrap();
        let e = fs::read_to_string(d.join("err.txt")).unwrap();
        assert!(!e.contains("Sanitizer"), "--sanitize {name}:\n{e}");
        assert!(
            o.status.success() && out(&o) == "done\n",
            "{}\n{e}",
            out(&o)
        );
        // Without BinX's own memory area, no process would be listed or looked at.
        assert!(listed, "--sanitize {name}: no process was listed");
        assert!(
            looks > 40 && stacks > 5,
            "--sanitize {name}: {looks} looks, {stacks} stacks"
        );
        let _ = fs::remove_dir_all(&d);
    }
}

/// A new project has a sandbox, and `binx test --sanitize` works in it. On Linux every
/// test failed: the search for memory that's never given back reads the program as a
/// debugger does, which the sandbox forbids.
#[test]
fn the_tests_of_a_new_project_run_with_a_sanitizer() {
    for name in ["address", "thread", "undefined"] {
        let d = dir(&format!("new-project-{name}"));
        if works(&d, name) {
            let o = binx(&d, &["new", "cli", "hi"]);
            assert!(o.status.success(), "{}", err(&o));
            let hi = d.join("hi");
            assert!(fs::read_to_string(hi.join("binx.json"))
                .unwrap()
                .contains("\"sandbox\""));
            let o = binx(&hi, &["test", "--sanitize", name]);
            assert!(
                o.status.success(),
                "--sanitize {name}: {}{}",
                out(&o),
                err(&o)
            );
        }
        let _ = fs::remove_dir_all(&d);
    }
}

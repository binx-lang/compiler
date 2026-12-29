//! A program that waits costs next to nothing: its idle cores sleep longer
//! and longer instead of waking a hundred times a second (`idle_nap` in
//! runtime/sched.c), and still notice new work at once.
//!
//! Alone in their file, and one after another: they count what this process's
//! children did.

use std::process::Command;
use std::sync::Mutex;

static ALONE: Mutex<()> = Mutex::new(());

extern "C" {
    fn getrusage(who: i32, usage: *mut i64) -> i32;
}

/// How many times the finished children left a core: `ru_nvcsw` (to wait) and
/// `ru_nivcsw`, where macOS counts them all. They come after two times (two
/// numbers each) and 12 others.
fn waits() -> i64 {
    let mut usage = [0i64; 64];
    assert_eq!(unsafe { getrusage(-1, usage.as_mut_ptr()) }, 0);
    usage[4 + 12] + usage[4 + 13]
}

/// Runs a program on eight workers: what it printed, and how often it waited.
fn run(name: &str, program: &str) -> (String, i64) {
    run_with(name, program, &[])
}

/// The same, started by `with`.
fn run_with(name: &str, program: &str, with: &[&str]) -> (String, i64) {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("binx-idle-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("idle.bx"), program).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "idle.bx", "-o", "idle"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let before = waits();
    let mut words: Vec<std::ffi::OsString> = with.iter().map(|w| w.into()).collect();
    words.push(dir.join("idle").into());
    let o = Command::new(&words[0])
        .args(&words[1..])
        .env("BINX_WORKERS", "8")
        .output()
        .unwrap();
    let n = waits() - before;
    let _ = std::fs::remove_dir_all(&dir);
    (String::from_utf8_lossy(&o.stdout).into_owned(), n)
}

#[test]
fn a_waiting_program_lets_its_cores_sleep() {
    let (said, n) = run(
        "waiting",
        r#"import time

fn count(n: Int, out: Channel[Int]) {
  var sum = 0
  for i in 0..n {
    sum += i
  }
  out.send(sum)
}

fn main() {
  // Every core gets something to do, then nothing.
  let out: Channel[Int] = channel(64)
  var total = 0
  for round in 0..3 {
    for _ in 0..64 {
      spawn count(100_000 + round, out)
    }
    for _ in 0..64 {
      total += out.receive() ?? 0
    }
    time.sleep(1000)
  }
  print(total)
}
"#,
    );
    assert_eq!(said, "960009600064\n");
    // About 1,000; it was 6,000 when they all woke every 10 ms.
    assert!(n < 3000, "it woke {n} times in three seconds");
}

/// Nothing at all happens: then even the naps that only look again nearly stop
/// (`still` in runtime/sched.c). It was 0.4% of a core, for ever.
#[test]
fn a_program_that_stands_still_costs_nothing() {
    let (said, n) = run(
        "still",
        "import time\n\nfn main() {\n  time.sleep(6000)\n  print(\"awake\")\n}\n",
    );
    assert_eq!(said, "awake\n");
    // About 270, most of them before it settles; it was 1,700.
    assert!(n < 800, "it woke {n} times in six seconds");
}

/// Rings twice a second.
const TIMER: &str = r#"import time

fn main() {
  for _ in 0..12 {
    time.sleep(500)
  }
  print("rang")
}
"#;

/// A timer that rings now and then needs one core for a moment, not all of them.
#[test]
fn a_timer_does_not_keep_the_others_awake() {
    let (said, n) = run("timer", TIMER);
    assert_eq!(said, "rang\n");
    // About 300; it was 1,700.
    assert!(n < 1000, "it woke {n} times in six seconds");
}

/// Nor on a slow computer, where a nap takes twice as long as was asked, and a
/// core that only looks around is awake for a while: that was taken for work,
/// and nobody ever slept long. (macOS runs what's in the background so.)
#[test]
#[cfg(target_os = "macos")]
fn nor_on_a_slow_computer() {
    let (said, n) = run_with("slow-timer", TIMER, &["taskpolicy", "-b"]);
    assert_eq!(said, "rang\n");
    // About 850; it was 2,250.
    assert!(n < 1600, "it woke {n} times in six seconds");
}

/// After such a quiet, what comes finds everything as before: the other cores
/// take their part, and a process that computes lets the others in.
#[test]
fn a_program_that_stood_still_is_all_there_at_once() {
    let (said, _) = run(
        "again",
        r#"import time

fn work(ms: Int, done: Channel[Int]) {
  let until = time.now_ms() + ms
  var n = 0
  while time.now_ms() < until {
    n++
  }
  done.send(n > 0 ? 1 : 0)
}

fn tick(rounds: Int, said: Channel[Int]) {
  for i in 0..rounds {
    said.send(i)
  }
}

fn main() {
  for round in 0..3 {
    time.sleep(900)
    // More that compute than there are cores: only a slice each, or `tick` would
    // wait for the end of one of them.
    let from = time.now_ms()
    let done: Channel[Int] = channel(16)
    let said: Channel[Int] = channel()
    for _ in 0..16 {
      spawn work(3000, done)
    }
    spawn tick(3, said)
    for i in 0..3 {
      assert_eq(said.receive(), i)
    }
    let late = time.now_ms() - from
    print(late < 2000 ? "round {round}: in time" : "round {round}: {late} ms late")
    for _ in 0..16 {
      assert_eq(done.receive(), 1)
    }
  }
}
"#,
    );
    assert_eq!(
        said,
        "round 0: in time\nround 1: in time\nround 2: in time\n"
    );
}

/// Eight seconds of nothing, and the naps become minutes: a timer, and work for
/// every core after it, still come at once.
#[test]
fn a_long_quiet_ends_at_once() {
    let (said, n) = run(
        "long",
        r#"import time

fn work(n: Int, done: Channel[Int]) {
  time.sleep(n * 10)
  done.send(n)
}

fn main() {
  let from = time.now_ms()
  time.sleep(11_000)
  let late = time.now_ms() - from - 11_000
  print(late < 500 ? "in time" : "{late} ms late")
  let done: Channel[Int] = channel()
  for n in 0..16 {
    spawn work(n, done)
  }
  var total = 0
  for _ in 0..16 {
    total += done.receive() ?? 0
  }
  print("{total} {time.now_ms() - from < 13_000}")
}
"#,
    );
    assert_eq!(said, "in time\n120 true\n");
    assert!(n < 900, "it woke {n} times");
}

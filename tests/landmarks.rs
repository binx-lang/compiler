//! Landmarks (process.landmark): stuck work is told, once, and told again when
//! it moves, in every back end. And docs/stuck-work.md's examples compile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-marks-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Runs a program, which must end within a minute.
fn output(c: &mut Command) -> Output {
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            panic!(
                "still running after a minute: {:?}",
                child.wait_with_output()
            );
        }
        sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

/// Runs `src` in each back end and hands each output to `check`. Compiled
/// programs run under a seed, where the clock is virtual; the interpreter
/// really waits, so there `TIMES` is a short list.
fn everywhere(name: &str, src: &str, check: impl Fn(&str, &Output)) {
    let dir = temp(name);
    for (back, args, llvm) in [
        ("llvm", ["run", "main.bx"], "1"),
        ("own", ["run", "main.bx"], "0"),
        ("interp", ["interp", "main.bx"], "1"),
    ] {
        let times = match back {
            "interp" => "[1_000]",
            _ => "[1_000, 500, 119_000, 180_000, 7_200_000, 7_500_000]",
        };
        fs::write(dir.join("main.bx"), src.replace("TIMES", times)).unwrap();
        let o = output(
            Command::new(env!("CARGO_BIN_EXE_binx"))
                .args(args)
                .current_dir(&dir)
                .env("BINX_LLVM", llvm)
                .env("BINX_SEED", "1"),
        );
        check(back, &o);
    }
    let _ = fs::remove_dir_all(&dir);
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn stuck_work_is_told_once_and_again_when_it_moves() {
    let src = r#"import process
import time

fn main() {
  let mark = process.landmark("import orders", 1_000)
  for _ in 0..5 {
    time.sleep(500)
    mark.reached()
  }
  time.sleep(4_000)
  mark.reached()
  time.sleep(500)
  mark.done()
  time.sleep(5_000)

  // Late, and then finished without another step.
  let job = process.landmark("invoice 1042", 1_000)
  time.sleep(2_000)
  job.done()

  // Neither does anything any more.
  job.done()
  job.reached()
  mark.reached()
  time.sleep(3_000)
  print("{process.stats().processes} process left")
}
"#;
    everywhere("told", src, |back, o| {
        assert!(o.status.success(), "{back}: {}", err(o));
        let lines: Vec<String> = err(o).lines().map(String::from).collect();
        assert_eq!(lines.len(), 4, "{back}: {lines:?}");
        assert!(lines[0].starts_with("warning: \"import orders\" is stuck: no progress for 1 s"));
        assert!(lines[1].starts_with("warning: \"import orders\" is moving again, after 4 s"));
        assert!(lines[2].starts_with("warning: \"invoice 1042\" is stuck"));
        assert!(lines[3].starts_with("warning: \"invoice 1042\" is moving again, after 2 s"));
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "1 process left\n",
            "{back}"
        );
    });
}

#[test]
fn your_own_function_is_told_and_may_crash() {
    let src = r#"import process
import time

fn main() {
  let told: Channel[String] = channel(10)
  for ms in TIMES {
    let mark = process.landmark_with("job", ms, fn(a: process.Alarm) { told.send(a.text()) })
    time.sleep(ms + 5)
    mark.done()
    print(told.receive() ?? "")
    let _ = told.receive()
  }
  let bad = process.landmark_with("bad", 100, fn(_a: process.Alarm) { panic("the mail server is down") })
  time.sleep(200)
  bad.done()
  time.sleep(200)
  print("main goes on")
}
"#;
    everywhere("own", src, |back, o| {
        assert!(o.status.success(), "{back}: {}", err(o));
        let want: String = ["1 s", "500 ms", "119 s", "3 min", "2 h", "2 h 5 min"]
            .iter()
            .take(if back == "interp" { 1 } else { 6 })
            .map(|t| format!("\"job\" is stuck: no progress for {t}\n"))
            .collect();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            format!("{want}main goes on\n"),
            "{back}"
        );
        assert!(
            err(o).contains("the mail server is down"),
            "{back}: {}",
            err(o)
        );
    });
}

#[test]
fn a_landmark_ends_with_its_process() {
    let src = r#"import process
import time

fn forgets() {
  let _ = process.landmark("forgotten", 100)
}

fn main() {
  let _ = process.wait(spawn forgets())
  time.sleep(1_000)
  print("{process.stats().processes} process left")
}
"#;
    everywhere("owner", src, |back, o| {
        assert_eq!(err(o), "", "{back}");
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "1 process left\n",
            "{back}"
        );
    });
}

/// Also one that isn't late yet: its watcher waited for the landmark's whole time, and a
/// thousand jobs with a landmark of an hour left a thousand processes.
#[test]
fn a_landmark_with_time_left_ends_with_its_process() {
    let src = r#"import process
import time

fn job(how: Int) {
  let mark = process.landmark("import orders", 3_600_000)
  mark.reached()
  if how == 1 {
    panic("on purpose")
  }
  if how == 2 {
    time.sleep(600_000)
  }
}

fn main() {
  for how in 0..3 {
    for _ in 0..20 {
      let p = spawn job(how)
      if how == 2 {
        time.sleep(1)
        p.stop()
      }
      let _ = p.wait()
    }
  }
  time.sleep(300)
  print("{process.stats().processes} process left")
}
"#;
    everywhere("timeleft", src, |back, o| {
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "1 process left\n",
            "{back}"
        );
    });
}

/// A number that no landmark ever had stops the process that uses it, with a message. It
/// was used as a place in memory.
#[test]
fn a_number_that_is_no_landmark() {
    let src = r#"import process

fn use_it(mark: process.Landmark, done: Bool) {
  if done { mark.done() } else { mark.reached() }
}

fn main() {
  let news: Channel[Bool] = channel(2)
  let real = process.landmark("real", 60_000)
  for id in [-1, 2000, 20_000_000, 4_294_967_295, 4_294_967_296, 9_223_372_036_854_775_807] {
    for done in [false, true] {
      match process.wait(spawn use_it(process.Landmark(id, news), done)) {
        Crashed(why) -> print(why.contains("there is no landmark with the number {id}"))
        _ -> print("{id}: nobody said anything")
      }
    }
  }
  real.reached()
  real.done()
  real.reached()
  print("the real one works")
}
"#;
    everywhere("madeup", src, |back, o| {
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "true\n".repeat(12) + "the real one works\n",
            "{back}: {}",
            err(o)
        );
    });
}

#[test]
fn a_deadlock_is_still_found_and_a_time_of_zero_refused() {
    let src = r#"import process

fn main() {
  let _ = process.landmark("answer", 100)
  let never: Channel[Int] = channel()
  let _ = never.receive()
}
"#;
    everywhere("dead", src, |back, o| {
        assert!(!o.status.success(), "{back}");
        let e = err(o);
        assert!(
            e.contains("\"answer\" is stuck") && e.contains("panic: deadlock"),
            "{back}: {e}"
        );
    });
    let src = "import process\n\nfn main() {\n  let _ = process.landmark(\"x\", 0)\n}\n";
    everywhere("zero", src, |back, o| {
        let want = "process.landmark: \"x\" needs a time of 1 ms or more, not 0";
        assert!(err(o).contains(want), "{back}: {}", err(o));
    });
}

/// `reached` and `done` racing with the alarm, on real threads: every "stuck"
/// is followed by a "moving", nothing crashes, and no watcher stays behind.
#[test]
fn the_alarm_and_done_at_the_same_moment() {
    let dir = temp("race");
    fs::write(
        dir.join("main.bx"),
        r#"import process
import time

fn work(told: Channel[Int], n: Int) {
  for i in 0..150 {
    let mark = process.landmark_with("r", 1, fn(a: process.Alarm) {
      told.send(match a {
        Stuck(_, _) -> 1
        Moving(_, _) -> -1
      })
    })
    let until = time.now_ms() + 1 + (i + n) % 2
    while time.now_ms() < until {
    }
    mark.reached()
    mark.done()
    mark.done()
  }
}

fn main() {
  let told: Channel[Int] = channel()
  var workers: List[Process] = []
  for n in 0..32 {
    workers.push(spawn work(told, n))
  }
  for w in workers {
    match process.wait(w) {
      Finished -> {}
      _ -> panic("a worker crashed")
    }
  }
  while process.stats().processes > 1 {
    time.sleep(10)
  }
  told.close()
  var open = 0
  for t in told {
    open += t
  }
  print("stuck for ever: {open}")
}
"#,
    )
    .unwrap();
    let o = output(
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .current_dir(&dir),
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "stuck for ever: 0\n",
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_guides_examples_compile() {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/stuck-work.md");
    let page = fs::read_to_string(page).unwrap();
    let examples: Vec<&str> = page
        .split("```binx\n")
        .skip(1)
        .map(|s| s.split("```").next().unwrap())
        .collect();
    assert!(examples.len() >= 7, "{} examples", examples.len());
    let dir = temp("guide");
    for (i, code) in examples.iter().enumerate() {
        let test = code.contains("fn test_");
        let name = format!("example{i}{}.bx", if test { "_test" } else { "" });
        fs::write(dir.join(&name), code).unwrap();
        let args: &[&str] = if test {
            &["test", "--seed", "1"]
        } else {
            &["check"]
        };
        let o = output(
            Command::new(env!("CARGO_BIN_EXE_binx"))
                .args(args)
                .arg(&name)
                .current_dir(&dir),
        );
        assert!(
            o.status.success(),
            "{code}\n{}{}",
            String::from_utf8_lossy(&o.stdout),
            err(&o)
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

//! `process.share_cores(4)`: a process and the ones it starts use at most 4
//! cores, and `"processes": {"cores": 4}` in binx.json: the whole program.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-cores-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(d: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .env_remove("BINX_WORKERS")
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Builds one of tests/share_cores/.
fn build(d: &Path, name: &str) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/share_cores")
        .join(format!("{name}.bx"));
    let exe = d.join(name);
    let o = binx(
        d,
        &[
            "build",
            source.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ],
    );
    assert!(o.status.success(), "{}", err(&o));
    exe
}

#[test]
fn sleeping_crashing_and_many() {
    let d = dir("hard");
    let exe = build(&d, "hard");
    for workers in [1, 2, 8] {
        let o = Command::new(&exe)
            .env("BINX_WORKERS", workers.to_string())
            .output()
            .unwrap();
        let expected: String = [1, 2, 3]
            .iter()
            .map(|n| {
                format!(
                    "{n}: waits free true, 100000, 20000, crashed, 1000, {}\n",
                    n.min(&workers)
                )
            })
            .collect();
        assert_eq!(out(&o), expected, "{workers} workers: {}", err(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// The first version froze here: a stopped process ended without passing on
/// the place it was given.
#[test]
fn stopped_while_waiting_for_a_place() {
    let d = dir("stops");
    let exe = build(&d, "stops");
    for workers in [1, 2, 8] {
        let mut run = Command::new(&exe)
            .env("BINX_WORKERS", workers.to_string())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while run.try_wait().unwrap().is_none() {
            if start.elapsed().as_secs() > 120 {
                let _ = run.kill();
                panic!("{workers} workers: frozen");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(out(&run.wait_with_output().unwrap()), "1200\n");
    }
    let _ = fs::remove_dir_all(&d);
}

/// Four cores do it faster than two, and two faster than one. Other
/// programs share this computer: the best of some tries counts.
#[test]
fn fewer_cores_take_longer() {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if cores < 4 {
        skip("4-cores", "needs 4 cores");
        return;
    }
    let d = dir("speed");
    let exe = build(&d, "speed");
    let mut seen = Vec::new();
    for _ in 0..8 {
        let o = Command::new(&exe)
            .env("BINX_WORKERS", "4")
            .output()
            .unwrap();
        let t: Vec<f64> = out(&o)
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        assert_eq!(t.len(), 4, "{}{}", out(&o), err(&o));
        // Never more than it may use, however busy the computer is.
        let (one, two, four) = (t[0], t[1], t[2]);
        if one / two > 1.6 && one / two < 2.5 && one / four > 2.4 {
            let _ = fs::remove_dir_all(&d);
            return;
        }
        seen.push(t);
    }
    panic!("milliseconds on 1, 2, 4 and all cores: {seen:?}");
}

/// A landmark's watcher doesn't count in the group of the process that made
/// it, which keeps the only place for itself here.
#[test]
fn a_full_group_cant_silence_an_alarm() {
    let d = dir("alarm");
    fs::write(
        d.join("alarm.bx"),
        r#"import os
import process
import time

fn tell(alarm: process.Alarm) {
  match alarm {
    Stuck(name, _) -> print("{name} is stuck, told with {os.cores() > 1 ? "every core" : "one core"}")
    Moving(name, _) -> print("{name} moves")
  }
}

fn job(done: Channel[Bool]) {
  process.share_cores(1)
  let mark = process.landmark_with("import", 100, tell)
  time.sleep(20)
  let end = time.now_ms() + 600
  var n = 0
  while time.now_ms() < end {
    n += 1
  }
  mark.done()
  done.send(n > 0)
}

fn main() {
  let done: Channel[Bool] = channel()
  spawn job(done)
  let _ = done.receive()
}
"#,
    )
    .unwrap();
    let exe = d.join("alarm");
    let o = binx(&d, &["build", "alarm.bx", "-o", "alarm"]);
    assert!(o.status.success(), "{}", err(&o));
    let o = Command::new(&exe)
        .env("BINX_WORKERS", "2")
        .output()
        .unwrap();
    // "import moves" may follow, if it's told before the program ends.
    assert!(
        out(&o).starts_with("import is stuck, told with every core\n"),
        "{}{}",
        out(&o),
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn at_least_one_core() {
    let d = dir("zero");
    fs::write(
        d.join("zero.bx"),
        "import process\n\nfn main() {\n  process.share_cores(0)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "zero.bx"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("process.share_cores: at least 1 core is needed, not 0"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

/// The interpreter and the playground run one process at a time: any limit
/// is kept.
#[test]
fn the_playground_keeps_any_limit() {
    let d = dir("interp");
    fs::write(
        d.join("a.bx"),
        "import process\n\nfn main() {\n  process.share_cores(2)\n  print(\"ok\")\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["interp", "a.bx"]);
    assert_eq!(out(&o), "ok\n", "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_whole_program_in_binx_json() {
    let d = dir("json");
    fs::write(
        d.join("app.bx"),
        "import os\n\nfn main() {\n  print(os.cores())\n}\n",
    )
    .unwrap();
    let settings = |cores: &str| {
        fs::write(
            d.join("binx.json"),
            format!(r#"{{"name": "app", "version": "0.1.0", "processes": {{"cores": {cores}}}}}"#),
        )
        .unwrap();
    };

    settings("1");
    let o = binx(&d, &["run", "app.bx"]);
    assert_eq!(out(&o), "1\n", "{}", err(&o));
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    let said = "the program uses at most 1 core (binx.json \"processes\")";
    assert!(err(&o).contains(said), "{}", err(&o));
    // The variable decides for one run.
    let o = Command::new(d.join("app"))
        .env("BINX_WORKERS", "3")
        .output()
        .unwrap();
    assert_eq!(out(&o), "3\n");

    // More than the computer has: all of them.
    settings("256");
    let all = std::thread::available_parallelism().map_or(1, |n| n.get());
    let o = binx(&d, &["run", "app.bx"]);
    assert_eq!(out(&o), format!("{}\n", all.min(256)), "{}", err(&o));
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(err(&o).contains("at most 256 cores"), "{}", err(&o));

    for wrong in ["0", "2.5", "257", "-1", "\"4\"", "true"] {
        settings(wrong);
        let o = binx(&d, &["run", "app.bx"]);
        assert!(!o.status.success(), "{wrong}");
        assert!(
            err(&o).contains(
                "\"processes\": \"cores\" must be how many CPU cores the program may use, from 1 to 256, like 4"
            ),
            "{wrong}: {}",
            err(&o)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

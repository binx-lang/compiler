//! Process values (process.put / get / remove / values) and process.stats(),
//! checked in every back end: LLVM, BinX's own code generator and the
//! playground's interpreter must print the same.
//!
//! - a value follows `spawn` (a copy), and a change stays in its process;
//! - a restarted process gets the values of the process that restarts it;
//! - the stats count processes started, crashed and stopped;
//! - under a seed, the stats are the same in every run.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-pvals-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Every back end succeeds and prints `want` (standard output).
fn prints(name: &str, src: &str, want: &str) {
    let dir = temp(name);
    fs::write(dir.join("main.bx"), src).unwrap();
    let runs: [(&str, &[&str], Option<&str>); 3] = [
        ("llvm", &["run", "main.bx"], None),
        ("own", &["run", "main.bx"], Some("0")),
        ("interp", &["interp", "main.bx"], None),
    ];
    for (back, args, llvm) in runs {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(args).current_dir(&dir).env_remove("BINX_SEED");
        if let Some(v) = llvm {
            c.env("BINX_LLVM", v);
        }
        let o = c.output().unwrap();
        let stdout = String::from_utf8_lossy(&o.stdout);
        assert!(
            o.status.success(),
            "{name} ({back}) failed:\n{}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(stdout, want, "{name} ({back}) printed something else");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_value_follows_spawn_and_a_change_stays_in_its_process() {
    prints(
        "follow",
        r#"import process

fn child(out: Channel[String]) {
  out.send("child: {process.get("trace") ?? "none"}")
  process.put("trace", "child-changed")
  process.put("only_child", "yes")
  spawn grandchild(out)
}

fn grandchild(out: Channel[String]) {
  out.send("grandchild: {process.get("trace") ?? "none"}, {process.get("only_child") ?? "none"}")
}

fn main() {
  print("start: {process.get("trace") ?? "none"} {process.values().len()}")
  process.put("trace", "t-1")
  process.put("trace", "t-2")
  let out: Channel[String] = channel()
  spawn child(out)
  print(out.receive() ?? "")
  print(out.receive() ?? "")
  print("main: {process.get("trace") ?? "none"}, {process.get("only_child") ?? "none"}")
  process.remove("trace")
  process.remove("never-there")
  print("after remove: {process.get("trace") ?? "none"} {process.values().len()}")
  spawn child(out)
  print(out.receive() ?? "")
  print(out.receive() ?? "")
}
"#,
        "start: none 0\nchild: t-2\ngrandchild: child-changed, yes\nmain: t-2, none\n\
after remove: none 0\nchild: none\ngrandchild: child-changed, yes\n",
    );
}

#[test]
fn values_keep_their_order_and_a_put_replaces_in_place_of_the_old() {
    prints(
        "order",
        r#"import process

fn main() {
  process.put("a", "1")
  process.put("b", "2")
  process.put("c", "3")
  process.put("a", "4")
  for v in process.values() {
    print("{v.name}={v.value}")
  }
  process.put("empty", "")
  print("[{process.get("empty") ?? "none"}]")
}
"#,
        "b=2\nc=3\na=4\n[]\n",
    );
}

#[test]
fn a_restarted_process_gets_the_values_of_the_one_restarting_it() {
    prints(
        "restart",
        r#"import process

fn worker(out: Channel[String]) {
  out.send(process.get("region") ?? "none")
}

fn main() {
  let out: Channel[String] = channel()
  process.put("region", "quebec")
  let w = spawn worker(out)
  print(out.receive() ?? "")
  let _ = w.wait()
  process.put("region", "montreal")
  let again = w.restart()
  print(out.receive() ?? "")
  let _ = again.wait()
}
"#,
        "quebec\nmontreal\n",
    );
}

#[test]
fn stats_count_processes_started_crashed_and_stopped() {
    prints(
        "stats",
        r#"import process

fn boom() {
  panic("on purpose")
}

fn forever() {
  let c: Channel[Int] = channel()
  for _ in c {
  }
}

fn quick(done: Channel[Int]) {
  done.send(1)
}

fn main() {
  let s0 = process.stats()
  print("at start: {s0.processes} alive, {s0.started} started")
  let b = spawn boom()
  let _ = b.wait()
  let f = spawn forever()
  f.stop()
  let _ = f.wait()
  let done: Channel[Int] = channel()
  var waits: List[Process] = []
  for _ in 0..5 {
    waits.push(spawn quick(done))
  }
  for p in waits {
    let _ = p.wait()
  }
  let s = process.stats()
  print("started {s.started}, crashed {s.crashed}, stopped {s.stopped}")
  print("alive {s.processes}, workers {s.workers > 0}, uptime {s.uptime_ms >= 0}, ready {s.ready >= 0}")
}
"#,
        "at start: 1 alive, 0 started\nstarted 7, crashed 1, stopped 1\n\
alive 1, workers true, uptime true, ready true\n",
    );
}

#[test]
fn stats_are_the_same_in_every_run_under_a_seed() {
    let dir = temp("seeded");
    fs::write(
        dir.join("main.bx"),
        r#"import process
import time

fn nap(ms: Int, done: Channel[Int]) {
  time.sleep(ms)
  done.send(ms)
}

fn main() {
  let done: Channel[Int] = channel()
  for i in 1..4 {
    spawn nap(i * 100, done)
  }
  let _ = done.receive()
  let s = process.stats()
  print("{s.processes} {s.started} {s.ready} {s.waiting} {s.workers} {s.uptime_ms}")
}
"#,
    )
    .unwrap();
    let exe = dir.join("main");
    let st = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", exe.to_str().unwrap()])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(st.success());
    let run = |seed: &str| {
        let o = Command::new(&exe).env("BINX_SEED", seed).output().unwrap();
        assert!(o.status.success());
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let first = run("7");
    assert_eq!(first, run("7"), "the same seed must give the same stats");
    let f: Vec<i64> = first
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(f[1], 3, "three naps started: {first}");
    assert_eq!(f[4], 1, "a seeded run has one worker: {first}");
    assert!(
        f[5] >= 100,
        "the virtual clock moved past the first nap: {first}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn values_and_stats_are_documented() {
    let doc = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "process.put",
        "process.get",
        "process.remove",
        "process.values",
        "process.stats",
    ] {
        assert!(doc.contains(f), "docs/stdlib.md should explain {f}");
    }
}

//! Memory per process: `process.memory()` and `process.limit_memory("64 MB")`.
//! A process over its limit is stopped (the rest of the program goes on),
//! messages and spawn arguments count for the process that holds them, and
//! the playground says it needs a compiled program.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn file(name: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-memlimit-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("{name}.bx"));
    fs::write(&f, src).unwrap();
    f
}

/// Builds `src` and runs it with 1 and with 8 worker threads.
fn runs(name: &str, src: &str) -> Vec<Output> {
    let f = file(name, src);
    let exe = f.with_extension("");
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", f.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    ["1", "8"]
        .iter()
        .map(|w| Command::new(&exe).env("BINX_WORKERS", w).output().unwrap())
        .collect()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_runaway_process_is_stopped_and_the_rest_goes_on() {
    let src = r#"import process

fn hog() {
  var rows: List[String] = []
  var i = 0
  while true {
    rows.push("row {i} from Montreal, Quebec")
    i += 1
  }
}

fn child_of_hog() {
  # Started by a limited process: it gets the same limit.
  let p = spawn hog()
  match p.wait() {
    Stopped(reason) -> print("grandchild: {reason}")
    _ -> print("grandchild not stopped")
  }
}

fn main() {
  let before = process.memory()
  var keep: List[String] = []
  for i in 0..10000 {
    keep.push("order {i}")
  }
  let grew = process.memory() - before
  let ok = grew > 100000 ? grew < 2000000 : false
  print("main grew: {ok}")

  process.limit_memory("8 MB")
  let p = spawn hog()
  match p.wait() {
    Stopped(reason) -> print("child: {reason}")
    _ -> print("child not stopped")
  }
  let q = spawn child_of_hog()
  let _ = q.wait()
  print("main still has {keep.len()} orders")
}
"#;
    for o in runs("hog", src) {
        assert_eq!(
            out(&o),
            "main grew: true\nchild: it used more than 8 MB, its memory limit\ngrandchild: it used more than 8 MB, its memory limit\nmain still has 10000 orders\n",
            "{}",
            err(&o)
        );
        assert!(o.status.success(), "{}", err(&o));
        assert_eq!(
            err(&o)
                .matches("process stopped: it used more than 8 MB, its memory limit")
                .count(),
            2,
            "{}",
            err(&o)
        );
    }
}

#[test]
fn messages_belong_to_whoever_holds_them() {
    let src = r#"import process

fn producer(out: Channel[String], n: Int, report: Channel[Int]) {
  let start = process.memory()
  for i in 0..n {
    out.send("order {i} for a customer in Montreal, Quebec, with notes")
  }
  report.send(process.memory() - start)
}

fn consumer(inp: Channel[String], report: Channel[Int]) {
  let start = process.memory()
  var chars = 0
  for m in inp {
    chars += m.len()
  }
  report.send(process.memory() - start)
}

fn keeper(inp: Channel[String], report: Channel[Int]) {
  let start = process.memory()
  var all: List[String] = []
  for m in inp {
    all.push(m)
  }
  report.send(process.memory() - start)
}

fn main() {
  let ch: Channel[String] = channel(100)
  let pr: Channel[Int] = channel()
  let cr: Channel[Int] = channel()
  spawn producer(ch, 100000, pr)
  spawn consumer(ch, cr)
  let p = pr.receive() ?? -1
  ch.close()
  let c = cr.receive() ?? -1
  print("sender flat: {p < 4096}, reader flat: {c < 4096}")

  # A reader that keeps every message holds their memory.
  let ch2: Channel[String] = channel(100)
  spawn producer(ch2, 10000, pr)
  spawn keeper(ch2, cr)
  let _ = pr.receive()
  ch2.close()
  let k = cr.receive() ?? -1
  print("keeper holds them: {k > 500000}")
}
"#;
    for o in runs("messages", src) {
        assert_eq!(
            out(&o),
            "sender flat: true, reader flat: true\nkeeper holds them: true\n",
            "{}",
            err(&o)
        );
    }
}

#[test]
fn sizes_are_written_with_their_unit() {
    let src = r#"import process

fn main() {
  process.limit_memory("512 KB")
  process.limit_memory("64mb")
  process.limit_memory("128M")
  process.limit_memory("2 GB")
  process.limit_memory("1048576 B")
  print("ok")
  process.limit_memory("64 MiB")
}
"#;
    for o in runs("units", src) {
        assert_eq!(out(&o), "ok\n", "{}", err(&o));
        assert!(
            err(&o).contains("\"64 MiB\" is not a memory size: write a number and B, KB, MB or GB, e.g. \"64 MB\""),
            "{}",
            err(&o)
        );
    }
    // Without one, it was that many bytes.
    let src =
        "import process\n\nfn main() {\n  process.limit_memory(\"256\")\n  print(\"limited\")\n}\n";
    for o in runs("no_unit", src) {
        assert!(
            err(&o).contains("\"256\" is not a memory size") && out(&o).is_empty(),
            "{}{}",
            out(&o),
            err(&o)
        );
    }
    // main over its own limit: the program stops, saying why.
    let src = "import process\n\nfn main() {\n  process.limit_memory(\"4 MB\")\n  var rows: List[String] = []\n  var i = 0\n  while true {\n    rows.push(\"row {i}\")\n    i += 1\n  }\n}\n";
    for o in runs("main", src) {
        assert_eq!(o.status.code(), Some(101), "{}", err(&o));
        assert!(
            err(&o).contains("stopped: it used more than 4 MB, its memory limit"),
            "{}",
            err(&o)
        );
    }
    // The playground can't measure a process's memory, and says so.
    let f = file(
        "interp",
        "import process\n\nfn main() {\n  print(process.memory())\n}\n",
    );
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", f.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        err(&o).contains("process.memory needs a compiled program"),
        "{}",
        err(&o)
    );
}

/// Checks the first line says the leaker was stopped for its group, holding
/// most of the 16 MB, and gives the other lines. How much depends on when it
/// happens: 16.0 MB on macOS or 16.1 MB on Linux (allocators round sizes
/// differently) once the three steady workers are done, but they hold up to
/// 1.5 MB each while they work.
fn stopped_near_16_mb(out: &str) -> &str {
    let (first, rest) = out.split_once('\n').unwrap_or((out, ""));
    let prefix = "leaker: its group went over 16 MB, the memory limit its processes share, and it held the most (";
    let held = first
        .strip_prefix(prefix)
        .and_then(|t| t.strip_suffix(" MB)"))
        .and_then(|n| n.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("not a group stop: {first}"));
    assert!(
        (11.0..=18.0).contains(&held),
        "stopped at {held} MB: {first}"
    );
    rest
}

/// A group that shares 16 MB: one leaking worker and three steady ones
/// (used by the shared-limit tests).
const GROUP: &str = r#"import process

fn chunk() -> String {
  var c = "Montreal, Quebec "
  while c.len() < 100000 {
    c = c + c
  }
  c
}

fn leaker() {
  let c = chunk()
  var parts: List[String] = []
  while true {
    parts.push("{parts.len()}" + c)
  }
}

fn steady(n: Int, out: Channel[String]) {
  let c = chunk()
  var parts: List[String] = []
  for i in 0..10 {
    parts.push("{i}" + c)
    time_pass()
  }
  out.send("steady {n} kept {parts.len()} parts")
}

fn time_pass() {
  var t = 0
  for i in 0..20000 {
    t += i
  }
}

fn coordinator(out: Channel[String]) {
  process.share_memory("16 MB")
  let a = spawn steady(1, out)
  let b = spawn steady(2, out)
  let l = spawn leaker()
  let c = spawn steady(3, out)
  match l.wait() {
    Finished -> out.send("leaker finished?")
    Crashed(m) -> out.send("leaker crashed: {m}")
    Stopped(m) -> out.send("leaker: {m}")
  }
  a.wait()
  b.wait()
  c.wait()
  out.send("done")
}

fn main() {
  let out: Channel[String] = channel()
  spawn coordinator(out)
  var steady = 0
  var going = true
  while going {
    let m = out.receive() ?? "done"
    if m == "done" {
      going = false
    } else if m.starts_with("steady") {
      steady += 1
    } else {
      print(m)
    }
  }
  print("steady workers that finished: {steady}")
}
"#;

#[test]
fn a_group_shares_one_limit_and_its_biggest_is_stopped() {
    for o in runs("group", GROUP) {
        assert!(o.status.success(), "{}", err(&o));
        assert_eq!(
            stopped_near_16_mb(&out(&o)),
            "steady workers that finished: 3\n"
        );
        assert!(
            err(&o).contains("process stopped: its group went over 16 MB"),
            "{}",
            err(&o)
        );
    }
    // The playground says it needs a compiled program.
    let f = file(
        "interp-share",
        "import process\n\nfn main() {\n  process.share_memory(\"1 GB\")\n}\n",
    );
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", f.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        err(&o).contains("process.share_memory needs a compiled program"),
        "{}",
        err(&o)
    );
}

/// A project with `binx.json`, built in its own folder.
fn project(name: &str, manifest: &str, src: &str) -> (PathBuf, Output) {
    let dir = std::env::temp_dir().join(format!("binx-memproject-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("binx.json"), manifest).unwrap();
    fs::write(dir.join("main.bx"), src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(&dir)
        .args(["build", "main.bx", "-o", "app"])
        .output()
        .unwrap();
    (dir, out)
}

#[test]
fn binx_json_limits_every_process_but_main() {
    let src = r#"import process
import time

fn chunk() -> String {
  var c = "Montreal, Quebec "
  while c.len() < 100000 {
    c = c + c
  }
  c
}

fn hog() {
  let c = chunk()
  var parts: List[String] = []
  while true {
    parts.push("{parts.len()}" + c)
  }
}

# Holds 24 MB, and says so if nothing stopped it.
fn quiet_hog(out: Channel[String]) {
  spawn say_later(out)
  var xs: List[Int] = []
  for i in 0..3000000 {
    xs.push(i)
  }
  out.send("quiet hog holds {xs.len()} numbers")
}

fn say_later(out: Channel[String]) {
  time.sleep(500)
  out.send("quiet hog was stopped")
}

# Raises its own limit above the project's: allowed.
fn bigger(out: Channel[String]) {
  process.limit_memory("64 MB")
  let c = chunk()
  var parts: List[String] = []
  for i in 0..200 {
    parts.push("{i}" + c)
  }
  out.send("bigger holds {parts.len()} parts")
}

fn main() {
  match (spawn hog()).wait() {
    Finished -> print("hog finished")
    Crashed(m) -> print("hog crashed: {m}")
    Stopped(m) -> print("hog: {m}")
  }
  let out: Channel[String] = channel()
  spawn bigger(out)
  print(out.receive() ?? "nothing")
  # Without a Process handle too (the limit used to be ignored then).
  spawn quiet_hog(out)
  print(out.receive() ?? "nothing")
  # main isn't limited by binx.json.
  let c = chunk()
  var big: List[String] = []
  for i in 0..200 {
    big.push("{i}" + c)
  }
  print("main holds {big.len()} parts")
}
"#;
    let (dir, built) = project(
        "ok",
        r#"{"name": "app", "version": "0.1.0", "processes": {"memory": "8 MB"}}"#,
        src,
    );
    assert!(built.status.success(), "{}", err(&built));
    assert!(
        err(&built).contains(
            "every process but `main` starts with a memory limit of 8 MB (binx.json \"processes\")"
        ),
        "{}",
        err(&built)
    );
    for w in ["1", "8"] {
        let o = Command::new(dir.join("app"))
            .env("BINX_WORKERS", w)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", err(&o));
        assert_eq!(
            out(&o),
            "hog: it used more than 8 MB, its memory limit\nbigger holds 200 parts\nquiet hog was stopped\nmain holds 200 parts\n"
        );
    }
}

#[test]
fn binx_json_process_settings_are_checked() {
    let src = "fn main() {\n  print(\"hi\")\n}\n";
    for (name, processes, expected) in [
        (
            "words",
            r#"{"memory": "lots"}"#,
            r#""processes": "memory" must be a size: a number and B, KB, MB or GB, e.g. "256 MB""#,
        ),
        (
            "zero",
            r#"{"memory": "0 MB"}"#,
            r#""processes": "memory" must be a size"#,
        ),
        (
            "number",
            r#"{"memory": 8}"#,
            r#""processes": "memory" must be a size"#,
        ),
        (
            "unknown",
            r#"{"mailbox": 10}"#,
            r#""processes" doesn't know "mailbox" (it has "memory": the limit each process starts with, e.g. "256 MB", "cores": how many the program uses, "free_at_once": how many values are freed before others get their turn, and "channels": "sized" or "any")"#,
        ),
        (
            "shape",
            r#""8 MB""#,
            r#""processes" must look like {"memory": "256 MB"}"#,
        ),
        (
            "part",
            r#"{"memory": {"all": "1 GB"}}"#,
            r#""processes": "memory" doesn't know "all" (it has "each": each process's limit, and "together": the limit they share)"#,
        ),
        (
            "empty",
            r#"{"memory": {}}"#,
            r#""processes": "memory" must be a size like "256 MB", or {"each": "256 MB", "together": "2 GB"}"#,
        ),
        (
            "together-size",
            r#"{"memory": {"together": "lots"}}"#,
            r#""processes": "together" must be a size"#,
        ),
    ] {
        let (_, built) = project(
            name,
            &format!(r#"{{"name": "app", "version": "0.1.0", "processes": {processes}}}"#),
            src,
        );
        assert!(!built.status.success(), "{name}: built");
        assert!(err(&built).contains(expected), "{name}: {}", err(&built));
    }
    // Sizes are written like process.limit_memory's.
    for ok in ["512 KB", "64mb", "2G", "1048576 B"] {
        let (_, built) = project(
            "sizes",
            &format!(r#"{{"name": "app", "version": "0.1.0", "processes": {{"memory": "{ok}"}}}}"#),
            src,
        );
        assert!(built.status.success(), "{ok}: {}", err(&built));
    }
}

#[test]
fn binx_json_sets_each_and_together() {
    // The coordinator doesn't call share_memory: binx.json's limit applies.
    let src = GROUP.replace("  process.share_memory(\"16 MB\")\n", "").replace(
        "  print(\"steady workers that finished: {steady}\")\n",
        "  print(\"steady workers that finished: {steady}\")\n  # main isn't in the group: 20 MB is fine here.\n  let c = chunk()\n  var big: List[String] = []\n  for i in 0..200 {\n    big.push(\"{i}\" + c)\n  }\n  print(\"main holds {big.len()} parts\")\n",
    );
    let (dir, built) = project(
        "together",
        r#"{"name": "app", "version": "0.1.0", "processes": {"memory": {"each": "64 MB", "together": "16 MB"}}}"#,
        &src,
    );
    assert!(built.status.success(), "{}", err(&built));
    for line in [
        "every process but `main` starts with a memory limit of 64 MB (binx.json \"processes\")",
        "the processes but `main` share a memory limit of 16 MB, together (binx.json \"processes\")",
    ] {
        assert!(err(&built).contains(line), "{}", err(&built));
    }
    for w in ["1", "8"] {
        let o = Command::new(dir.join("app"))
            .env("BINX_WORKERS", w)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", err(&o));
        assert_eq!(
            stopped_near_16_mb(&out(&o)),
            "steady workers that finished: 3\nmain holds 200 parts\n"
        );
    }
    // An "each" the group's limit always reaches first: the build says so.
    let (_, built) = project(
        "each-above",
        r#"{"name": "app", "version": "0.1.0", "processes": {"memory": {"each": "2 GB", "together": "1 GB"}}}"#,
        "fn main() {\n  print(\"hi\")\n}\n",
    );
    assert!(built.status.success(), "{}", err(&built));
    assert!(
        err(&built).contains("note: \"each\" (2 GB) is not below \"together\" (1 GB), so it is never reached: the shared limit stops a process first"),
        "{}",
        err(&built)
    );
    // Only "together": no limit of their own.
    let (_, built) = project(
        "together-only",
        r#"{"name": "app", "version": "0.1.0", "processes": {"memory": {"together": "1 GB"}}}"#,
        "fn main() {\n  print(\"hi\")\n}\n",
    );
    assert!(built.status.success(), "{}", err(&built));
    assert!(
        !err(&built).contains("starts with a memory limit"),
        "{}",
        err(&built)
    );
}

/// A copy of an empty `[]`, then a push: the copy must learn that its items
/// are references (it leaked each pushed struct before), whether the copy
/// comes from copy-on-write or from sending the list to another process.
#[test]
fn copying_an_empty_list_then_pushing_leaks_nothing() {
    let src = r#"import process

type H {
  name: String
  value: String
}

type R {
  status: Int
  headers: List[H]

  fn with(self, name: String) -> R {
    var r = self
    r.headers.push(H(name, "v"))
    r
  }
}

fn grow(xs: List[H], done: Channel[Int]) {
  var ys = xs
  ys.push(H("a", "b"))
  done.send(ys.len())
}

fn main() {
  let before = process.memory()
  var n = 0
  for i in 0..200000 {
    let r = R(200, []).with("x")
    n += r.headers.len()
    var hs: List[H] = []
    var copy = hs
    copy.push(H("y", "z"))
    n += copy.len()
  }
  let done: Channel[Int] = channel()
  for i in 0..1000 {
    spawn grow([], done)
  }
  for i in 0..1000 {
    n += done.receive() ?? 0
  }
  let grew = process.memory() - before
  print(n)
  print(grew < 100000)
}
"#;
    for o in runs("emptycopy", src) {
        assert_eq!(out(&o), "401000\ntrue\n", "{}", err(&o));
    }
}

/// `let p = spawn f(data)`: the handle's own copy of `data`, for
/// `process.restart`, was counted for the one that started it, for ever. A
/// server with a memory limit that starts a process for each visitor was
/// stopped in the end, although it held nothing.
#[test]
fn what_a_started_process_got_is_not_counted_for_the_one_that_started_it() {
    let program = |restart: &str| {
        format!(
            r#"import process
import time

fn work(data: Bytes, done: Channel[Int]) {{
  done.send(data.len())
}}

fn main() {{
  let done: Channel[Int] = channel()
  let text = "0123456789".repeat(500)
  let before = process.memory()
  var bytes = 0
  for i in 0..1_000 {{
    let p = spawn work("{{i}}{{text}}".to_bytes(), done)
    let _ = p.wait()
    bytes += done.receive() ?? 0{restart}
  }}
  time.sleep(100)
  let each = (process.memory() - before) / 1_000
  print("{{bytes}} {{each > -100 and each < 100}} {{each}}")
}}
"#
        )
    };
    let again = "\n    if i % 100 == 0 {\n      let again = process.restart(p)\n      let _ = again.wait()\n      bytes += done.receive() ?? 0\n    }";
    for (name, restart, bytes) in [
        ("handles", "", 5_002_890),
        ("handles_again", again, 5_052_918),
    ] {
        for o in runs(name, &program(restart)) {
            let said = out(&o);
            assert!(
                said.starts_with(&format!("{bytes} true")),
                "{name}: {said}{}",
                err(&o)
            );
        }
    }
}

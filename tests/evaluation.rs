//! What the specification (docs/spec-semantics.md) promises about evaluation,
//! checked in every back end: LLVM, BinX's own code generator, and the
//! playground's interpreter must print exactly the same.
//!
//! - an assignment evaluates its target's indexes once, left to right, then
//!   its value (also `+=` and `++`);
//! - with overflow checks off, every back end wraps the same way;
//! - a spawned function's failure that nothing handled crashes its process;
//! - a line ending in a wrapping operator (`+%`) goes on to the next.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-eval-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Runs `src` in the three back ends; returns (stdout, stderr, success) of each.
fn everywhere(name: &str, src: &str) -> Vec<(&'static str, String, String, bool)> {
    let dir = temp(name);
    fs::write(dir.join("main.bx"), src).unwrap();
    let runs: [(&str, &[&str], Option<&str>); 3] = [
        ("llvm", &["run", "main.bx"], None),
        ("own", &["run", "main.bx"], Some("0")),
        ("interp", &["interp", "main.bx"], None),
    ];
    let mut out = Vec::new();
    for (back, args, llvm) in runs {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(args).current_dir(&dir).env_remove("BINX_SEED");
        if let Some(v) = llvm {
            c.env("BINX_LLVM", v);
        }
        let o: Output = c.output().unwrap();
        out.push((
            back,
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
            o.status.success(),
        ));
    }
    let _ = fs::remove_dir_all(&dir);
    out
}

/// Every back end succeeds and prints `want`.
fn prints(name: &str, src: &str, want: &str) {
    for (back, stdout, stderr, ok) in everywhere(name, src) {
        assert!(ok, "{name} ({back}) failed:\n{stderr}");
        assert_eq!(stdout, want, "{name} ({back}) printed something else");
    }
}

#[test]
fn an_assignment_evaluates_each_index_once_then_the_value() {
    prints(
        "order",
        r#"type Board {
  cells: List[List[Int]]
}

fn say(what: String, n: Int) -> Int {
  print(what)
  n
}

fn main() {
  var b = Board([[0, 0], [0, 0]])

  // Plain assignment: the indexes, left to right, then the value.
  b.cells[say("row", 1)][say("col", 0)] = say("value", 5)

  // `+=` and `++` read and write the same item: each index once.
  b.cells[say("row", 1)][say("col", 0)] += say("added", 4)
  b.cells[say("row", 0)][say("col", 1)]++

  var counts = {"Montreal": 1}
  counts[say("key", 0) == 0 ? "Montreal" : "Laval"] = say("count", 2)

  print(b.cells[1][0])
  print(b.cells[0][1])
  print(counts["Montreal"] ?? 0)
}
"#,
        "row\ncol\nvalue\nrow\ncol\nadded\nrow\ncol\nkey\ncount\n9\n1\n2\n",
    );
}

#[test]
fn an_index_stays_with_its_assignment_when_the_value_has_statements() {
    prints(
        "nested",
        r#"fn say(what: String, n: Int) -> Int {
  print(what)
  n
}

fn main() {
  var out = ["", "", ""]
  for i in 0..3 {
    out[say("index", 2 - i)] = match i {
      0 -> "Montreal"
      1 -> {
        var parts = ["La", ""]
        parts[say("inner", 1)] = "val"
        parts.join("")
      }
      _ -> if i > 1 { "Quebec" } else { "?" }
    }
  }
  print(out.join(", "))
}
"#,
        "index\nindex\ninner\nindex\nQuebec, Laval, Montreal\n",
    );
}

#[test]
fn an_index_that_panics_stops_before_the_value_is_computed() {
    let src = r#"fn say(what: String, n: Int) -> Int {
  print(what)
  n
}

fn main() {
  var xs = [1, 2, 3]
  xs[say("index", 7)] += say("value", 1)
}
"#;
    for (back, stdout, stderr, ok) in everywhere("oob", src) {
        assert!(!ok, "{back}: should stop");
        assert_eq!(stdout, "index\n", "{back}: the value is not computed");
        assert!(stderr.contains("the index is 7"), "{back}: {stderr}");
    }
}

#[test]
fn unchecked_arithmetic_wraps_the_same_everywhere() {
    prints(
        "wrap",
        r#"@unchecked(overflow)
fn edge(min: Int, k: Int) {
  print(-min)
  print(min / -1)
  print(1 << (64 + k))
  print(-16 >> (64 + k))
  print(9223372036854775807 + k)
}

fn main() {
  edge(-9223372036854775807 - 1, 1)
}
"#,
        "-9223372036854775808\n-9223372036854775808\n2\n-8\n-9223372036854775808\n",
    );
}

#[test]
fn unchecked_division_by_zero_still_stops() {
    let src = r#"@unchecked(overflow)
fn split(total: Int, parts: Int) -> Int {
  total / parts
}

fn main() {
  print(split(10, 0))
}
"#;
    for (back, _, stderr, ok) in everywhere("div0", src) {
        assert!(!ok, "{back}: should stop");
        assert!(stderr.contains("division by zero"), "{back}: {stderr}");
    }
}

#[test]
fn a_spawned_failure_nothing_handled_crashes_its_process() {
    prints(
        "spawned",
        r#"import process

fn find(id: Int) -> String! {
  if id <= 0 {
    return NotFound("no client {id} in Montreal")
  }
  "client {id}"
}

fn worker(id: Int) -> ! {
  let name = find(id)?
  print("found {name}")
}

fn lookup(id: Int) -> String! {
  find(id)
}

fn main() {
  for id in [7, -1] {
    let p = spawn worker(id)
    match p.wait() {
      Finished -> print("finished")
      Crashed(why) -> print("crashed: {why}")
      Stopped(why) -> print("stopped: {why}")
    }
  }

  // A failure returned with a value crashes too; a success doesn't.
  let p = spawn lookup(-2)
  match p.wait() {
    Crashed(why) -> print("crashed: {why}")
    _ -> print("not crashed")
  }
  let q = spawn lookup(3)
  match q.wait() {
    Finished -> print("finished")
    _ -> print("not finished")
  }

  print("main goes on")
}
"#,
        "found client 7\nfinished\ncrashed: a failure nothing handled: no client -1 in Montreal\n\
crashed: a failure nothing handled: no client -2 in Montreal\nfinished\nmain goes on\n",
    );
}

#[test]
fn a_restarted_process_still_crashes_on_a_failure() {
    prints(
        "restart",
        r#"import process

fn check(n: Int) -> ! {
  if n < 0 {
    return Invalid("negative: {n}")
  }
}

fn main() {
  let p = spawn check(-5)
  match p.wait() {
    Crashed(why) -> print("first: {why}")
    _ -> print("first: no crash")
  }
  let again = process.restart(p)
  match again.wait() {
    Crashed(why) -> print("again: {why}")
    _ -> print("again: no crash")
  }
}
"#,
        "first: a failure nothing handled: negative: -5\nagain: a failure nothing handled: negative: -5\n",
    );
}

#[test]
fn wrapping_operators_over_several_lines() {
    prints(
        "cont",
        r#"@unchecked(overflow)
fn total(a: Int, b: Int, c: Int) -> Int {
  (
    a +%
    b *%
    c
    -% 1
  )
}

fn main() {
  print(total(9223372036854775000, 1000, 2))
}
"#,
        "-9223372036854774617\n",
    );
}

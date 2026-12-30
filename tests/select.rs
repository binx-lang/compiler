//! `select`, when many processes wait for many channels at once: no message
//! is lost, none comes twice, and nobody sleeps beside a message. (What it
//! does in one process is in tests/regressions/select.bx.)

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Runs `binx ARGS` in a folder with `code` as main.bx (or a test file).
fn binx(name: &str, file: &str, code: &str, args: &[&str]) -> (bool, String) {
    let d: PathBuf =
        std::env::temp_dir().join(format!("binx-select-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join(file), code).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .arg(file)
        .current_dir(&d)
        .env_remove("BINX_SEED")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&d);
    (out.status.success(), text)
}

/// Receivers that wait for three channels, one that hurries (it's always about
/// to leave), and a plain one beside them: every number sent is received once.
/// `round` gives what's wrong, or nothing.
const CROWD: &str = r#"import process
import shared
import time

type Heard {
  count: shared.Number
  sum: shared.Number

  fn add(self, x: Int?) {
    self.sum.add(x ?? 0)
    self.count.add(1)
  }
}

fn sends(to: Channel[Int], count: Int) {
  for i in 0..count {
    to.send(i)
  }
}

fn hears(a: Channel[Int], b: Channel[Int], c: Channel[Int], end: Channel[Bool], heard: Heard) {
  while true {
    select {
      // First: `c`, once closed, always has an answer.
      end.receive() -> return
      x = a.receive() -> heard.add(x)
      x = b.receive() -> heard.add(x)
      x = c.receive() -> heard.add(x)
    }
  }
}

fn hurries(a: Channel[Int], b: Channel[Int], end: Channel[Bool], heard: Heard) {
  for turn in 0..1_000_000 {
    select {
      end.receive() -> return
      x = b.receive() -> heard.add(x)
      x = a.receive() -> heard.add(x)
      after turn % 2 -> {}
    }
  }
}

fn alone(c: Channel[Int], heard: Heard) {
  for x in c {
    heard.add(x)
  }
}

fn round(count: Int) -> String {
  let a: Channel[Int] = channel()
  let b: Channel[Int] = channel(4)
  let c: Channel[Int] = channel()
  let end: Channel[Bool] = channel()
  let heard = Heard(shared.number(0), shared.number(0))
  var all: List[Process] = []
  for _ in 0..3 {
    all.push(spawn hears(a, b, c, end, heard))
  }
  all.push(spawn hurries(a, b, end, heard))
  all.push(spawn alone(c, heard))
  spawn sends(a, count)
  spawn sends(b, count)
  spawn sends(c, count)

  // A message beside a sleeping process would leave this waiting.
  let start = time.now_ms()
  while heard.count.get() < 3 * count {
    if time.now_ms() - start > 20_000 {
      return "only {heard.count.get()} of {3 * count} came"
    }
    time.sleep(1)
  }
  end.close()
  c.close()
  for p in all {
    let _ = p.wait()
  }
  let sum = 3 * count * (count - 1) / 2
  heard.count.get() == 3 * count and heard.sum.get() == sum ? "" : "{heard.count.get()} came, their sum {heard.sum.get()}"
}
"#;

/// Something comes for an upper line, then for a lower one, while two look at
/// them: the lower one may never win. (`select` looks at one line after the
/// other: with forty quiet ones between, both often come in the middle of it.)
const UPPER: &str = r#"// What came first: 1 for the upper line. It hurries, so that both may come
// at any moment of its look at the two.
fn looks(upper: Channel[Int], quiet: Channel[Int], lower: Channel[Int], said: Channel[Int]) {
  while true {
    let got = select {
      _x = upper.receive() -> 1
QUIET
      _x = lower.receive() -> 2
      after 0 -> 0
    }
    if got > 0 {
      said.send(got)
      return
    }
  }
}

fn round(turn: Int) -> Int {
  let upper: Channel[Int] = channel()
  let lower: Channel[Int] = channel()
  let quiet: Channel[Int] = channel()
  let said: Channel[Int] = channel()
  spawn looks(upper, quiet, lower, said)
  spawn looks(upper, quiet, lower, said)
  for _ in 0..turn % 700 {
    let _ = said.receive_within(0)
  }
  // The upper one always has something before the lower one.
  if turn % 2 == 0 {
    upper.close()
    lower.close()
  } else {
    upper.send(1)
    upper.send(1)
    lower.send(2)
  }
  let first = said.receive() ?? 0
  let second = said.receive() ?? 0
  (first == 1 ? 0 : 1) + (second == 1 ? 0 : 1)
}

fn main() {
  var wrong = 0
  for turn in 0..20_000 {
    wrong += round(turn)
  }
  print("{wrong} times the lower line")
}
"#;

/// One that waits for two channels is stopped as a message comes: it's for
/// the next one waiting there.
const STOPPED: &str = r#"import process

fn picks(a: Channel[Int], b: Channel[Int]) {
  select {
    a.receive() -> {}
    b.receive() -> {}
  }
}

fn takes(a: Channel[Int], heard: Channel[Int]) {
  heard.send(a.receive() ?? 0)
}

fn round() -> String {
  let a: Channel[Int] = channel()
  let b: Channel[Int] = channel()
  let heard: Channel[Int] = channel()
  let p = spawn picks(a, b)
  spawn takes(a, heard)
  a.send(5)
  p.stop()
  let _ = p.wait()
  match heard.receive_within(200) {
    Message(x) -> x == 5 ? "" : "heard {x}"
    _ -> {
      // Then the stopped one had taken it.
      let lying = a.receive_within(0).value() ?? 0
      lying == 0 ? "" : "{lying} lay there beside one waiting for it"
    }
  }
}
"#;

fn runs(code: &str, call: &str, rounds: usize) -> String {
    format!(
        "{code}\nfn main() {{\n  for turn in 0..{rounds} {{\n    let wrong = {call}\n    if wrong != \"\" {{\n      print(\"round {{turn}}: {{wrong}}\")\n      return\n    }}\n  }}\n  print(\"all of it\")\n}}\n"
    )
}

fn tests(code: &str, call: &str) -> String {
    format!("{code}\nfn test_round() {{\n  assert_eq({call}, \"\")\n}}\n")
}

#[test]
fn an_upper_line_goes_first() {
    let quiet = "      quiet.receive() -> 3\n".repeat(40);
    let code = UPPER.replace("QUIET\n", &quiet);
    let (ok, text) = binx("upper", "main.bx", &code, &["run"]);
    assert!(ok && text == "0 times the lower line\n", "{text}");
}

#[test]
fn a_crowd_hears_each_message_once() {
    let code = runs(CROWD, "round(2_000)", 60);
    let (ok, text) = binx("crowd", "main.bx", &code, &["run"]);
    assert!(ok && text == "all of it\n", "{text}");
}

#[test]
fn in_a_thousand_orders() {
    for (name, code) in [
        ("orders", tests(CROWD, "round(4)")),
        ("stops", tests(STOPPED, "round()")),
    ] {
        let args = ["test", "--seeds", "1000"];
        let (ok, text) = binx(name, "select_test.bx", &code, &args);
        assert!(ok, "{name}: {text}");
    }
}

#[test]
fn one_that_is_stopped_passes_the_message_on() {
    let code = runs(STOPPED, "round()", 300);
    let (ok, text) = binx("stopped", "main.bx", &code, &["run"]);
    assert!(ok && text == "all of it\n", "{text}");
}

#[test]
fn threads_and_memory_are_clean() {
    let crowd = runs(CROWD, "round(300)", 5);
    for kind in ["thread", "address", "owner"] {
        let args = ["run", "--sanitize", kind];
        let (ok, text) = binx(kind, "main.bx", &crowd, &args);
        // (Its notes about the C compiler come after.)
        let clean = !text.contains("WARNING") && !text.contains("ERROR");
        assert!(
            ok && clean && text.contains("all of it\n"),
            "{kind}: {text}"
        );
    }
}

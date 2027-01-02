//! Channels with a size, `channel(n)`: a sender waits while n messages are
//! waiting, so a slow reader can't make messages pile up without end. Each
//! program runs compiled (with one worker thread and with eight) and in the
//! interpreter (the playground), and must print the same thing.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn file(name: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-bounded-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("{name}.bx"));
    fs::write(&f, src).unwrap();
    f
}

fn build(f: &PathBuf) -> PathBuf {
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
    exe
}

fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Every way of running `src`: (how, stdout, stderr).
fn everywhere(name: &str, src: &str) -> Vec<(String, String, String)> {
    let f = file(name, src);
    let exe = build(&f);
    let mut all = Vec::new();
    for workers in ["1", "8"] {
        let o = Command::new(&exe)
            .env("BINX_WORKERS", workers)
            .output()
            .unwrap();
        let (out, err) = text(&o);
        all.push((format!("{workers} worker(s)"), out, err));
    }
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["interp", f.to_str().unwrap()])
        .output()
        .unwrap();
    let (out, err) = text(&o);
    all.push(("interpreter".into(), out, err));
    all
}

#[test]
fn a_sender_waits_while_the_channel_is_full() {
    let src = r#"import time

fn producer(out: Channel[Int], sent: Channel[Int]) {
  for i in 0..10 {
    out.send(i)
    sent.send(i)
  }
  out.close()
}

fn main() {
  let ch: Channel[Int] = channel(3)
  let sent: Channel[Int] = channel()
  spawn producer(ch, sent)
  time.sleep(50)
  var n = 0
  while (sent.receive_within(0).value() ?? -1) >= 0 {
    n += 1
  }
  print("sent before anyone read: {n}")
  var got = ""
  for v in ch {
    got = got + " {v}"
  }
  print("got{got}")
}
"#;
    for (how, out, err) in everywhere("full", src) {
        assert_eq!(
            out, "sent before anyone read: 3\ngot 0 1 2 3 4 5 6 7 8 9\n",
            "{how}: {err}"
        );
    }
}

#[test]
fn many_senders_and_readers_lose_nothing() {
    let src = r#"fn producer(out: Channel[String], id: Int, n: Int, done: Channel[Int]) {
  for i in 0..n {
    out.send("{id}:{i}")
  }
  done.send(id)
}

fn reader(inp: Channel[String], total: Channel[Int]) {
  var count = 0
  var chars = 0
  for m in inp {
    count += 1
    chars += m.len()
  }
  total.send(count * 1000000 + chars)
}

fn main() {
  let ch: Channel[String] = channel(16)
  let done: Channel[Int] = channel()
  let totals: Channel[Int] = channel()
  for id in 0..8 {
    spawn producer(ch, id, 5000, done)
  }
  for _ in 0..4 {
    spawn reader(ch, totals)
  }
  for _ in 0..8 {
    let _ = done.receive()
  }
  ch.close()
  var count = 0
  var chars = 0
  for _ in 0..4 {
    let t = totals.receive() ?? 0
    count += t / 1000000
    chars += t % 1000000
  }
  print("{count} messages, {chars} characters")
}
"#;
    // 8 x 5000 messages; "id:i" is 3 + digits(i) characters.
    let chars: usize = (0..8)
        .map(|id: usize| {
            (0..5000)
                .map(|i: usize| format!("{id}:{i}").len())
                .sum::<usize>()
        })
        .sum();
    let want = format!("40000 messages, {chars} characters\n");
    let f = file("many", src);
    let exe = build(&f);
    for _ in 0..5 {
        for workers in ["1", "8"] {
            let o = Command::new(&exe)
                .env("BINX_WORKERS", workers)
                .output()
                .unwrap();
            let (out, err) = text(&o);
            assert_eq!(out, want, "{workers} worker(s): {err}");
        }
    }
}

#[test]
fn a_waiting_sender_can_be_stopped_or_find_the_channel_closed() {
    let src = r#"import process
import time

fn stuck(out: Channel[String]) {
  out.send("one")
  out.send("two")
  print("never")
}

fn main() {
  let a: Channel[String] = channel(1)
  let p = spawn stuck(a)
  time.sleep(30)
  p.stop_with("no room")
  match p.wait() {
    Stopped(reason) -> print("stopped: {reason}")
    _ -> print("not stopped")
  }
  print(a.receive() ?? "none")

  let b: Channel[String] = channel(1)
  let q = spawn stuck(b)
  time.sleep(30)
  b.close()
  match q.wait() {
    Crashed(message) -> print("crashed: {message.contains("send on a closed channel")}")
    _ -> print("did not crash")
  }
  print(b.receive() ?? "none")
}
"#;
    for (how, out, err) in everywhere("stop", src) {
        assert_eq!(
            out, "stopped: no room\none\ncrashed: true\none\n",
            "{how}: {err}"
        );
    }
}

#[test]
fn a_full_channel_nobody_reads_is_a_deadlock_and_size_zero_is_refused() {
    let src = "fn main() {\n  let c: Channel[Int] = channel(1)\n  c.send(1)\n  c.send(2)\n}\n";
    for (how, _, err) in everywhere("deadlock", src) {
        assert!(err.contains("deadlock"), "{how}: {err}");
    }
    let src = "fn main() {\n  let n = 0\n  let c: Channel[Int] = channel(n)\n  c.send(1)\n}\n";
    for (how, _, err) in everywhere("zero", src) {
        assert!(
            err.contains("a channel's size must be at least 1, not 0"),
            "{how}: {err}"
        );
    }
}

/// Many processes waiting on one channel: each one that waits, or stops
/// waiting, used to scan the whole list of waiters, so 200,000 senders on
/// a full channel took minutes (a million never finished). Now each wait
/// costs the same however many there are.
#[test]
fn many_waiting_senders_and_receivers_stay_fast() {
    let f = file(
        "crowd",
        r#"fn sender(out: Channel[Int]) {
  out.send(1)
}

fn receiver(inp: Channel[Int], done: Channel[Int]) {
  done.send(inp.receive_within(60000).value() ?? 0)
}

fn main() {
  // 200,000 senders on a channel with room for 10, all waiting at once.
  let full: Channel[Int] = channel(10)
  var i = 0
  while i < 200000 {
    spawn sender(full)
    i += 1
  }
  var got = 0
  while got < 200000 {
    got += full.receive() ?? 0
  }
  print("senders {got}")

  // 200,000 receivers with a time limit, waiting on one empty channel.
  let empty: Channel[Int] = channel()
  let done: Channel[Int] = channel()
  i = 0
  while i < 200000 {
    spawn receiver(empty, done)
    i += 1
  }
  i = 0
  while i < 200000 {
    empty.send(1)
    i += 1
  }
  got = 0
  i = 0
  while i < 200000 {
    got += done.receive() ?? 0
    i += 1
  }
  print("receivers {got}")
}
"#,
    );
    let exe = build(&f);
    for workers in ["1", "8"] {
        let started = std::time::Instant::now();
        let o = Command::new(&exe)
            .env("BINX_WORKERS", workers)
            .output()
            .unwrap();
        let (out, err) = text(&o);
        assert_eq!(out, "senders 200000\nreceivers 200000\n", "{err}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{workers} worker(s): {:?}",
            started.elapsed()
        );
    }
}

/// Several senders woken at once that all find their room taken wait again in
/// the order they had, ahead of those that came after them.
#[test]
fn senders_that_lose_their_room_keep_their_place() {
    let src = r#"import time

fn sender(ch: Channel[Int], n: Int) {
  ch.send(n)
}

fn main() {
  let ch: Channel[Int] = channel(3)
  for _ in 0..3 {
    ch.send(0)
  }
  for i in 1..7 {
    spawn sender(ch, i)
    time.sleep(5)
  }

  // Three are woken, and main takes the three rooms before they run.
  for _ in 0..3 {
    let _ = ch.receive()
  }
  for i in 0..3 {
    ch.send(100 + i)
  }
  time.sleep(5)
  var got: List[String] = []
  for _ in 0..9 {
    got.push("{ch.receive() ?? -1}")
    time.sleep(5)
  }
  print(got.join(" "))
}
"#;
    for (how, out, err) in everywhere("places", src) {
        // With several workers, some may take their rooms before main does.
        if how != "8 worker(s)" {
            assert_eq!(out, "100 101 102 1 2 3 4 5 6\n", "{how}: {err}");
        }
    }
}

/// A message that comes at the moment the time runs out woke its process twice: once for
/// each. The second one ended that process's next wait at once, and when that was a plain
/// `receive()`, the process stood twice in the channel's line: a later message then woke the
/// one that was gone, and who really waited stayed there for ever, beside its message.
#[test]
fn a_message_as_the_time_runs_out_wakes_once() {
    let src = r#"import process
import shared
import time

fn first(a: Channel[Int], b: Channel[Int]) {
  while true {
    match a.receive_within(1) {
      Message(_) -> break
      _ -> {}
    }
  }
  let _ = b.receive()
}

fn second(b: Channel[Int]) {
  let _ = b.receive()
}

fn round(stop: shared.Number, lost: shared.Number) {
  while stop.get() == 0 {
    let a: Channel[Int] = channel()
    let b: Channel[Int] = channel()
    let p = spawn first(a, b)
    time.sleep(5)
    a.send(1)
    time.sleep(5)
    b.send(1)
    let _ = p.wait()
    let q = spawn second(b)
    time.sleep(5)
    b.send(2)
    match q.wait_within(3_000) {
      some(_) -> {}
      none -> {
        let _ = lost.add(1)
        q.stop()
      }
    }
  }
}

// The same after send_within and wait_within: their next sleep is a whole one.
fn sender(stop: shared.Number, short: shared.Number) {
  while stop.get() == 0 {
    let c: Channel[Int] = channel(1)
    c.send(1)
    let taker = spawn take(c)
    while c.send_within(2, 1) == false {}
    let start = time.now_ns()
    time.sleep(3)
    if time.now_ns() - start < 2_900_000 {
      let _ = short.add(1)
    }
    c.send(3)
    let _ = taker.wait()
  }
}

fn take(c: Channel[Int]) {
  time.sleep(4)
  for _ in 0..3 {
    let _ = c.receive()
  }
}

fn main() {
  let stop = shared.number(0)
  let lost = shared.number(0)
  let short = shared.number(0)
  var all: List[Process] = []
  for _ in 0..2000 {
    all.push(spawn round(stop, lost))
    all.push(spawn sender(stop, short))
  }
  time.sleep(6_000)
  stop.set(1)
  for p in all {
    p.wait()
  }
  print("{lost.get()} left waiting, {short.get()} short sleeps")
}
"#;
    let exe = build(&file("wakes_once", src));
    let (out, err) = text(&Command::new(exe).output().unwrap());
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("0 left waiting, 0 short sleeps\n", "")
    );
}

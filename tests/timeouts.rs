//! Time limits on waits: channels (`receive_within`), processes
//! (`wait_within`), sockets and TLS (`read_within`), and `time.sleep`, which
//! shares their timer. Races between a message and its time limit must
//! never lose or duplicate the message.

mod ports;
use ports::free_port;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

fn build(name: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-timeouts-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.bx"));
    fs::write(&file, src).unwrap();
    let exe = dir.join(name);
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    exe
}

fn run(exe: &PathBuf, workers: &str) -> (String, String, Duration) {
    let t = Instant::now();
    let out = Command::new(exe)
        .env("BINX_WORKERS", workers)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        t.elapsed(),
    )
}

#[test]
fn channel_messages_are_never_lost_when_racing_the_time_limit() {
    let exe = build(
        "race",
        r#"import time

fn sender(c: Channel[Int], ms: Int, v: Int, sent: Channel[Int]) {
  time.sleep(ms)
  c.send(v)
  sent.send(1)
}

fn receiver(c: Channel[Int], ms: Int, out: Channel[Int]) {
  out.send(c.receive_within(ms).value() ?? -1)
}

fn main() {
  var bad = 0
  var got_any = false
  for round in 0..200 {
    let c: Channel[Int] = channel()
    let out: Channel[Int] = channel()
    let sent: Channel[Int] = channel()
    for i in 0..30 {
      spawn receiver(c, (i * 7 + round) % 5, out)
      spawn sender(c, (i * 3 + round) % 5, i, sent)
    }
    var got = 0
    for i in 0..30 {
      if (out.receive() ?? -1) >= 0 {
        got += 1
      }
    }
    # Every sender has sent (however slow the machine): close, and count
    # what no receiver took.
    for i in 0..30 {
      let _ = sent.receive()
    }
    c.close()
    var left = 0
    for _ in c {
      left += 1
    }
    if got + left != 30 {
      bad += 1
    }
    if got > 0 {
      got_any = true
    }
  }
  print("{bad} {got_any}")
}
"#,
    );
    for w in ["1", "4", "8"] {
        let (out, err, _) = run(&exe, w);
        assert_eq!(out.trim(), "0 true", "workers {w}: {err}");
    }
}

#[test]
fn processes_sockets_and_sleep_respect_their_limits() {
    let port = free_port();
    let exe = build(
        "limits",
        &r#"import net
import process
import time

fn slow_client(port: Int, wait_ms: Int) {
  match net.connect("127.0.0.1", port) {
    ok(c) -> {
      time.sleep(wait_ms)
      let _ = c.write("Bonjour")
      time.sleep(300)
      c.close()
    }
    err(e) -> panic(e.message)
  }
}

fn nap() {
  time.sleep(60_000)
}

fn main() {
  let l = net.listen(PORT) ?? panic("listen")
  spawn slow_client(PORT, 1000)
  let c = l.accept() ?? panic("accept")
  let t0 = time.now_ms()
  print("read: {c.read_within(50) ?? "timed out"} {time.now_ms() - t0 < 500}")
  print("again: {c.read_within(5000) ?? "timed out"}")
  c.close()

  let p = spawn nap()
  let t1 = time.now_ms()
  match p.wait_within(50) {
    some(_) -> print("wait: ended?")
    none -> print("wait: still running {time.now_ms() - t1 < 500} {p.ended()}")
  }
  p.stop()
  match p.wait_within(5000) {
    some(e) -> match e {
      Stopped(r) -> print("stopped at once: {r} {time.now_ms() - t1 < 2000}")
      _ -> print("?")
    }
    none -> print("still sleeping")
  }
}
"#
        .replace("PORT", &port.to_string()),
    );
    let (out, err, took) = run(&exe, "4");
    assert_eq!(
        out,
        "read: timed out true\nagain: Bonjour\nwait: still running true false\nstopped at once: asked to stop true\n",
        "{err}"
    );
    assert!(took < Duration::from_secs(10));
}

#[test]
fn tls_reads_give_up_in_time() {
    let port = free_port();
    let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let exe = build(
        "tls",
        &r#"import tls
import time

# Accepts, then says nothing for a while.
fn silent(l: tls.Listener) {
  let c = l.accept() ?? panic("accept")
  let _ = c.read()
  time.sleep(400)
  let _ = c.write("enfin")
  time.sleep(200)
  c.close()
}

fn main() {
  let l = tls.listen(PORT, "D/server.pem", "D/server.key") ?? panic("listen")
  spawn silent(l)
  match tls.connect_with("localhost", PORT, "D/ca.pem") {
    ok(c) -> {
      let _ = c.write("allo")
      let t0 = time.now_ms()
      print("{c.read_within(50) ?? "timed out"} {time.now_ms() - t0 < 300}")
      print(c.read_within(5000) ?? "timed out")
      c.close()
    }
    err(e) -> panic(e.message)
  }
}
"#
        .replace("PORT", &port.to_string())
        .replace("D/", &format!("{d}/")),
    );
    let (out, err, _) = run(&exe, "4");
    assert_eq!(out, "timed out true\nenfin\n", "{err}");
}

/// `read_bytes_within` tells the three outcomes apart (data, closed, time
/// up), on plain and TLS connections; `connect_within` gives up in time.
#[test]
fn byte_reads_and_connects_give_up_in_time() {
    let port = free_port();
    let tls_port = free_port();
    let closed = free_port();
    let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let exe = build(
        "bytes",
        &r#"import net
import time
import tls

# Says nothing for a while, then "hi", then closes.
fn plain_server(l: net.Listener) {
  let c = l.accept() ?? panic("accept")
  time.sleep(300)
  let _ = c.write_bytes("hi".to_bytes())
  time.sleep(200)
  c.close()
}

fn tls_server(l: tls.Listener) {
  let c = l.accept() ?? panic("accept")
  let _ = c.read()
  time.sleep(300)
  let _ = c.write_bytes("salut".to_bytes())
  time.sleep(200)
  c.close()
}

fn show(r: Bytes?!) -> String {
  match r {
    ok(b) -> match b {
      some(x) -> x.to_string() ?? "?"
      none -> "closed"
    }
    err(e) -> e.message
  }
}

fn main() {
  let l = net.listen(PORT) ?? panic("listen")
  spawn plain_server(l)
  match net.connect_within("127.0.0.1", PORT, 2000) {
    ok(c) -> {
      let t0 = time.now_ms()
      print("plain: {show(c.read_bytes_within(50))} {time.now_ms() - t0 < 250}")
      print("plain: {show(c.read_bytes_within(5000))}")
      print("plain: {show(c.read_bytes_within(5000))}")
      c.close()
    }
    err(e) -> panic(e.message)
  }

  let s = tls.listen(TLSPORT, "D/server.pem", "D/server.key") ?? panic("listen")
  spawn tls_server(s)
  match tls.connect_with("localhost", TLSPORT, "D/ca.pem") {
    ok(c) -> {
      let _ = c.write("allo")
      let t0 = time.now_ms()
      print("tls: {show(c.read_bytes_within(50))} {time.now_ms() - t0 < 250}")
      print("tls: {show(c.read_bytes_within(5000))}")
      print("tls: {show(c.read_bytes_within(5000))}")
      c.close()
    }
    err(e) -> panic(e.message)
  }

  # Nobody listens there: refused at once, whatever the limit.
  match net.connect_within("127.0.0.1", CLOSED, 2000) {
    ok(_) -> print("refused: connected?")
    err(e) -> print("refused: failed")
  }

  # 192.0.2.1 is reserved for documentation: nothing answers, so the
  # limit decides (a network without a route fails sooner, which is fine).
  let t1 = time.now_ms()
  match net.connect_within("192.0.2.1", 9, 200) {
    ok(_) -> print("silent: connected?")
    err(e) -> print("silent: failed {time.now_ms() - t1 < 2000}")
  }
}
"#
        .replace("TLSPORT", &tls_port.to_string())
        .replace("CLOSED", &closed.to_string())
        .replace("PORT", &port.to_string())
        .replace("D/", &format!("{d}/")),
    );
    let (out, err, _) = run(&exe, "4");
    assert_eq!(
        out,
        "plain: nothing arrived within 50 ms true\nplain: hi\nplain: closed\n\
         tls: nothing arrived within 50 ms true\ntls: salut\ntls: closed\n\
         refused: failed\nsilent: failed true\n",
        "{err}"
    );
}

#[test]
fn many_sleepers_are_cheap() {
    // Before the shared timer heap, each sleeping process had an OS timer of
    // its own: this took over a minute on macOS.
    let exe = build(
        "sleepers",
        r#"import time

fn napper(i: Int, done: Channel[Int]) {
  time.sleep(i % 50)
  done.send(1)
}

fn main() {
  let done: Channel[Int] = channel()
  for i in 0..200000 {
    spawn napper(i, done)
  }
  var n = 0
  for i in 0..200000 {
    n += done.receive() ?? 0
  }
  print(n)
}
"#,
    );
    let (out, err, took) = run(&exe, "4");
    assert_eq!(out.trim(), "200000", "{err}");
    assert!(
        took < Duration::from_secs(10),
        "200,000 sleepers took {took:?}"
    );
}

#[test]
fn a_deadlock_is_reported_once() {
    let exe = build(
        "deadlock",
        "fn main() {\n  let c: Channel[Int] = channel()\n  let _ = c.receive_within(20)\n  let _ = c.receive()\n}\n",
    );
    for _ in 0..10 {
        let (_, err, _) = run(&exe, "8");
        assert_eq!(err.matches("deadlock").count(), 1, "{err}");
    }
}

/// `write_bytes_within`, on plain and TLS connections: a server that stops
/// reading doesn't hold the writer, one that is only slow gets everything
/// (and the limit is over for the next read), and a closed one is `false`.
#[test]
fn writes_give_up_in_time() {
    let exe = build(
        "writes",
        &r##"import net
import time
import tls

let SIZE = 16_777_216

// The first client is read once and no more, the second late but whole, the third
// finds the connection closed.
fn plain_server(l: net.Listener) {
  let deaf = l.accept() ?? panic("accept")
  let _ = deaf.read()
  let slow = l.accept() ?? panic("accept")
  time.sleep(200)
  var got = 0
  while got < SIZE {
    let part = slow.read_bytes() ?? panic("cut")
    got += part.len()
  }
  let _ = slow.write("{got}")
  let gone = l.accept() ?? panic("accept")
  let _ = gone.read()
  gone.close()
  time.sleep(500)
  slow.close()
  deaf.close()
}

fn plain_client(data: Bytes) -> ! {
  let deaf = net.connect("127.0.0.1", PORT)
  let _ = deaf.write("allo")
  let t0 = time.now_ms()
  print("plain: {said(deaf.write_bytes_within(data, 200))} {time.now_ms() - t0 < 5_000}")

  let slow = net.connect("127.0.0.1", PORT)
  print("plain: {said(slow.write_bytes_within(data, 60_000))} {(slow.read_within(60_000) ?? "nothing") == "{SIZE}"}")

  let gone = net.connect("127.0.0.1", PORT)
  let _ = gone.write("allo")
  let _ = gone.read()
  print("plain: {said(gone.write_bytes_within(data, 60_000))}")
  gone.close()
  slow.close()
  deaf.close()
}

// The first client is read once and no more, the second late but whole, the third
// finds the connection closed.
fn tls_server(l: tls.Listener) {
  let deaf = l.accept() ?? panic("accept")
  let _ = deaf.read()
  let slow = l.accept() ?? panic("accept")
  time.sleep(200)
  var got = 0
  while got < SIZE {
    let part = slow.read_bytes() ?? panic("cut")
    got += part.len()
  }
  let _ = slow.write("{got}")
  let gone = l.accept() ?? panic("accept")
  let _ = gone.read()
  gone.close()
  time.sleep(500)
  slow.close()
  deaf.close()
}

fn tls_client(data: Bytes) -> ! {
  let deaf = tls.connect_with("localhost", TPORT, "D/ca.pem")
  let _ = deaf.write("allo")
  let t0 = time.now_ms()
  print("tls: {said(deaf.write_bytes_within(data, 200))} {time.now_ms() - t0 < 5_000}")

  let slow = tls.connect_with("localhost", TPORT, "D/ca.pem")
  print("tls: {said(slow.write_bytes_within(data, 60_000))} {(slow.read_within(60_000) ?? "nothing") == "{SIZE}"}")

  let gone = tls.connect_with("localhost", TPORT, "D/ca.pem")
  let _ = gone.write("allo")
  let _ = gone.read()
  print("tls: {said(gone.write_bytes_within(data, 60_000))}")
  gone.close()
  slow.close()
  deaf.close()
}

fn said(r: Bool!) -> String {
  match r {
    ok(sent) -> "{sent}"
    err(e) -> e.message
  }
}

fn main() -> ! {
  var data = "0123456789abcdef".to_bytes()
  while data.len() < SIZE {
    data = data + data
  }
  let l = net.listen(PORT) ?? panic("listen")
  spawn plain_server(l)
  plain_client(data)
  let s = tls.listen(TPORT, "D/server.pem", "D/server.key") ?? panic("listen")
  spawn tls_server(s)
  tls_client(data)
}
"##
            .replace("TPORT", &free_port().to_string())
            .replace("PORT", &free_port().to_string())
            .replace("D/", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls/")),
    );
    let (out, err, _) = run(&exe, "4");
    assert_eq!(
        out,
        "plain: the data wasn't taken within 200 ms true\nplain: true true\nplain: false\n\
         tls: the data wasn't taken within 200 ms true\ntls: true true\ntls: false\n",
        "{err}"
    );
}

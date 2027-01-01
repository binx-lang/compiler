//! std/net.bx: clients and servers in one program, timing cases included.
//! A hang here is a scheduler bug, so the program runs with a time limit.

mod ports;
use ports::free_ports;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"import net
import time

# Reads the first message, answers, and (when `close_now`) closes at once:
# the answer and the end of the connection then reach the client together.
fn server(l: net.Listener, answer: String, close_now: Bool) {
  match l.accept() {
    none -> print("accept failed")
    some(c) -> {
      let got = c.read() ?? "(nothing)"
      c.write("{answer} to {got}")
      if close_now {
        c.close()
      } else {
        time.sleep(300)
        c.close()
      }
    }
  }
}

fn client(port: Int, delay: Int) -> String {
  match net.connect("127.0.0.1", port) {
    err(e) -> e.message
    ok(c) -> {
      if delay > 0 {
        time.sleep(delay)
      }
      c.write("ping")
      let first = c.read() ?? "(none)"
      let second = c.read() ?? "(none)"
      c.close()
      "{first}, then {second}"
    }
  }
}

fn case(port: Int, answer: String, close_now: Bool, delay: Int) -> String {
  match net.listen(port) {
    none -> "port taken"
    some(l) -> {
      spawn server(l, answer, close_now)
      let r = client(port, delay)
      l.close_listener()
      r
    }
  }
}

# Binary data both ways, every byte value.
fn binary(port: Int) -> String {
  match net.listen(port) {
    none -> "port taken"
    some(l) -> {
      spawn bytes_echo(l)
      match net.connect("127.0.0.1", port) {
        err(e) -> e.message
        ok(c) -> {
          var all: List[Int] = []
          for i in 0..256 {
            all.push(i)
          }
          let sent = Bytes.from_list(all) ?? "".to_bytes()
          c.write_bytes(sent)
          var back = "".to_bytes()
          while back.len() < 256 {
            match c.read_bytes() {
              some(b) -> back = back + b
              none -> break
            }
          }
          c.close()
          l.close_listener()
          "{back.len()} bytes, same: {back == sent}"
        }
      }
    }
  }
}

fn bytes_echo(l: net.Listener) {
  match l.accept() {
    none -> {}
    some(c) -> {
      var got = "".to_bytes()
      while got.len() < 256 {
        match c.read_bytes() {
          some(b) -> got = got + b
          none -> break
        }
      }
      c.write_bytes(got)
      let _ = c.read_bytes()
      c.close()
    }
  }
}

# A server that closes without a word.
fn silent(port: Int) -> String {
  match net.listen(port) {
    none -> "port taken"
    some(l) -> {
      spawn hang_up(l)
      match net.connect("127.0.0.1", port) {
        err(e) -> e.message
        ok(c) -> {
          let r = c.read() ?? "(none)"
          let rb = c.read_bytes() ?? "x".to_bytes()
          c.close()
          l.close_listener()
          "{r} {rb.hex()}"
        }
      }
    }
  }
}

fn hang_up(l: net.Listener) {
  match l.accept() {
    none -> {}
    some(c) -> c.close()
  }
}

fn main() {
  let ports = [PORTS]
  # The client writes before the server's accept() returns: the first read
  # after accept must still see it.
  print("early data: " + case(ports[0], "pong", false, 0))
  print("late data: " + case(ports[1], "pong", false, 100))
  # Data and the end of the connection arrive together: the second read
  # must end, not wait for an event that already came.
  print("data then close: " + case(ports[2], "bye", true, 0))
  print("binary: " + binary(ports[3]))
  print("silent: " + silent(ports[4]))
}
"#;

#[test]
fn clients_and_servers_in_one_program() {
    let dir = std::env::temp_dir().join(format!("binx-net-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let ports = free_ports(5);
    let list: Vec<String> = ports.iter().map(|p| p.to_string()).collect();
    let src = PROGRAM.replace("PORTS", &list.join(", "));
    let file = dir.join("net_test.bx");
    fs::write(&file, src).unwrap();
    let exe = dir.join("net_test");
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build"])
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut child = Command::new(&exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!(
                "the program hung; it printed:\n{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "early data: pong to ping, then (none)
late data: pong to ping, then (none)
data then close: bye to ping, then (none)
binary: 256 bytes, same: true
silent: (none) 78
"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Thousands of connections failing at once all say why: macOS used to
/// answer "Invalid argument" for about one in fifty of them.
#[test]
fn many_refused_connections_all_say_refused() {
    let port = free_ports(1)[0]; // nothing listens there once it's dropped
    let dir = std::env::temp_dir().join(format!("binx-net-refused-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = r#"import net

fn try_one(port: Int, out: Channel[String]) {
  match net.connect("127.0.0.1", port) {
    ok(c) -> out.send("connected")
    err(e) -> out.send(e.message)
  }
}

fn main() {
  let out: Channel[String] = channel()
  for _ in 0..2000 {
    spawn try_one(PORT, out)
  }
  var seen: Map[String, Int] = {}
  for _ in 0..2000 {
    let m = out.receive() ?? "?"
    seen[m] = (seen[m] ?? 0) + 1
  }
  for k in seen.keys() {
    print("{seen[k] ?? 0} {k}")
  }
}
"#
    .replace("PORT", &port.to_string());
    let file = dir.join("refused.bx");
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("2000 could not connect to 127.0.0.1:{port}: connection refused (nothing is listening on that port)\n"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A name with several addresses: when the first refuses, the next one is
/// tried, as Go and Rust do. `localhost` is often ::1 first, then
/// 127.0.0.1; a server listening on IPv4 only must still be reached by
/// that name, with `connect` and with `connect_within`, many times at once.
#[test]
fn every_address_of_a_name_is_tried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in listener.incoming() {
            drop(c);
        }
    });
    let dir = std::env::temp_dir().join(format!("binx-net-addresses-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = r#"import net

fn try_one(port: Int, within: Bool, out: Channel[String]) {
  let r = if within { net.connect_within("localhost", port, 5000) } else { net.connect("localhost", port) }
  match r {
    ok(c) -> {
      c.close()
      out.send("connected")
    }
    err(e) -> out.send(e.message)
  }
}

fn main() {
  let out: Channel[String] = channel()
  for i in 0..200 {
    spawn try_one(PORT, i % 2 == 0, out)
  }
  var seen: Map[String, Int] = {}
  for _ in 0..200 {
    let m = out.receive() ?? "?"
    seen[m] = (seen[m] ?? 0) + 1
  }
  for k in seen.keys() {
    print("{seen[k] ?? 0} {k}")
  }
  // A port nothing listens on, on any address: still refused, once.
  match net.connect("localhost", 1) {
    ok(_) -> print("connected?")
    err(e) -> print(e.message)
  }
}
"#
    .replace("PORT", &port.to_string());
    let file = dir.join("main.bx");
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "200 connected", "{text}");
    assert!(
        lines[1].starts_with("could not connect to localhost:1: connection refused"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A process that used a socket and ended normally leaves it to the others:
/// a new process reusing its memory, then stopped, must not close it. (The
/// runtime used to record a socket's user by its address, so stopping the
/// newcomer closed a connection a database pool had lent to someone else.)
#[test]
fn a_stopped_process_never_closes_a_socket_it_didnt_use() {
    let dir = std::env::temp_dir().join(format!("binx-net-owner-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let port = free_ports(1)[0];
    let src = r#"import net
import process
import time

fn echo(l: net.Listener) {
  match l.accept() {
    some(c) -> {
      while true {
        match c.read() {
          some(text) -> c.write(text)
          none -> return
        }
      }
    }
    none -> {}
  }
}

// Uses the connection once, then ends normally.
fn use_once(c: net.Conn, done: Channel[String]) {
  c.write("hello")
  done.send(c.read() ?? "(none)")
}

fn idle() {
  time.sleep(60_000)
}

fn main() {
  let l = net.listen(PORT) ?? panic("port taken")
  spawn echo(l)
  let c = net.connect("127.0.0.1", PORT) ?? panic("no connection")

  for round in 0..50 {
    let done: Channel[String] = channel()
    spawn use_once(c, done)
    let got = done.receive() ?? "(none)"
    if got != "hello" {
      print("round {round}: {got}")
      return
    }

    // New processes, some in the memory the one above used, all stopped.
    for _ in 0..40 {
      let p = spawn idle()
      process.stop(p)
      p.wait()
    }
  }

  c.write("still open")
  print(c.read() ?? "(closed)")
}
"#
    .replace("PORT", &port.to_string());
    let file = dir.join("owner.bx");
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "still open\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Sockets and files are handles, not numbers: closing twice, or a copy of
/// a closed one (closed by BinX code or by the runtime after a crash),
/// never reaches the socket or file that got the same number since. A
/// number made up in BinX code finds nothing.
#[test]
fn closed_copies_never_reach_a_reused_number() {
    let dir = std::env::temp_dir().join(format!("binx-net-handles-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let port = free_ports(1)[0];
    let src = r#"import fs
import net
import process

fn crash_using(c: net.Conn) {
  c.write("mine now")
  panic("crashed holding the socket")
}

fn main() -> ! {
  let l = net.listen(PORT) ?? panic("port taken")

  // Closed through one copy, then the number is reused.
  let a = net.connect("127.0.0.1", PORT)?
  let copy = a
  a.close()
  let b = net.connect("127.0.0.1", PORT)?
  copy.close()
  print("reused: {b.write("hi")}, stale copy: {copy.write("x")}")
  b.close()
  b.close()

  // Closed by the runtime when the process using it crashed.
  let c = net.connect("127.0.0.1", PORT)?
  let p = spawn crash_using(c)
  let _ = process.wait(p)
  let d = net.connect("127.0.0.1", PORT)?
  c.close()
  print("after a crash: {d.write("hi")}, stale copy: {c.write("x")}")
  d.close()

  // Made-up numbers.
  print("made up: {net.Conn(0).write("x")} {net.Conn(1).write("x")} {net.Conn(4294967299).write("x")}")

  // Files.
  let f = fs.create("DIR/a.txt")?
  let g = f
  f.close()?
  let h = fs.create("DIR/b.txt")?
  match g.close() {
    ok -> print("closed twice")
    err(e) -> print("file: {e.message}")
  }
  h.write_text("still open")?
  h.close()?
  print(fs.read("DIR/b.txt")?)

  l.close_listener()
  l.close_listener()
}
"#
    .replace("PORT", &port.to_string())
    .replace("DIR", dir.to_str().unwrap());
    let file = dir.join("handles.bx");
    fs::write(&file, src).unwrap();
    for backend in [None, Some("0")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_binx"));
        if let Some(v) = backend {
            cmd.env("BINX_LLVM", v);
        }
        let out = cmd.arg("run").arg(&file).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "reused: true, stale copy: false\nafter a crash: true, stale copy: false\nmade up: false false false\nfile: the file is already closed\nstill open\n",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// `net.listen(0)` is a port that nobody has, on any of the computer's
/// addresses. macOS gives them one after another, and with them those that
/// another program has on 127.0.0.1 only: clients reached that program.
#[test]
fn any_free_port_is_nobody_elses() {
    let dir = std::env::temp_dir().join(format!("binx-free-port-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("main.bx"),
        r#"import net
import os

fn main() {
  var taken: Map[Int, Bool] = {}
  for a in os.args() {
    taken[a.to_int() ?? 0] = true
  }
  var given = 0
  // Once round all the ports that macOS gives.
  for _ in 0..17_000 {
    let l = net.listen(0) ?? panic("no port")
    if taken.has(l.port) {
      given += 1
    }
    l.close_listener()
  }
  print("{taken.len()} {given}")
}
"#,
    )
    .unwrap();
    let theirs: Vec<std::net::TcpListener> = (0..100)
        .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .args(
            theirs
                .iter()
                .map(|l| l.local_addr().unwrap().port().to_string()),
        )
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "100 0\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server that takes connections by itself, and ends at the first `none`.
const DOOR: &str = r#"import net

fn answer(c: net.Conn, server: net.Listener) {
  match c.read() {
    some(word) -> {
      // The answer first: once the listener is closed, `main` may end, and
      // the program with it.
      c.write("heard {word}")
      if word == "stop" {
        server.close_listener()
      }
    }
    none -> {}
  }
  c.close()
}

fn main() {
  let server = net.listen_on("127.0.0.1", 0) catch _ { panic("no port") }
  print(server.port)
  while true {
    match server.accept() {
      some(c) -> spawn answer(c, server)
      none -> break
    }
  }
  print("closed")
}
"#;

/// The program with room for 64 open files, its folder, and its port.
fn small_door(name: &str) -> (Child, BufReader<ChildStdout>, u16) {
    let dir = std::env::temp_dir().join(format!("binx-net-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("door.bx"), DOOR).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(&dir)
        .args(["build", "door.bx", "-o", "door"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut p = Command::new("sh")
        .args(["-c", "ulimit -n 64; exec \"$0\""])
        .arg(dir.join("door"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(p.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let _ = fs::remove_dir_all(&dir);
    (p, out, line.trim().parse().unwrap())
}

fn say(mut c: TcpStream, word: &str) -> String {
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(word.as_bytes()).unwrap();
    let mut all = String::new();
    c.read_to_string(&mut all).unwrap();
    all
}

/// Somebody opens more connections than the server has room for. It isn't
/// over: when they leave, it answers the next one.
#[test]
fn too_many_connections_dont_end_a_server() {
    let (mut p, mut out, port) = small_door("too_many");
    let to = ("127.0.0.1", port);
    let held: Vec<_> = (0..90).map(|_| TcpStream::connect(to).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(500));
    assert!(p.try_wait().unwrap().is_none(), "the server is over");
    drop(held);
    assert_eq!(say(TcpStream::connect(to).unwrap(), "hello"), "heard hello");
    assert_eq!(say(TcpStream::connect(to).unwrap(), "stop"), "heard stop");
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "closed\n");
    assert!(p.wait().unwrap().success());
}

/// And one that is full still hears that it's closed.
#[test]
fn a_full_server_can_be_closed() {
    let (mut p, mut out, port) = small_door("full_closed");
    let to = ("127.0.0.1", port);
    let mut held: Vec<_> = (0..90).map(|_| TcpStream::connect(to).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(say(held.remove(0), "stop"), "heard stop");
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "closed\n");
    assert!(p.wait().unwrap().success());
}

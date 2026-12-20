//! One TLS connection shared by processes on different threads: one
//! reading while another writes (a client's reader process and its
//! writer, as message-broker and database clients do), and one closing it
//! while another waits to read. Before sessions had a lock and a reference
//! count, the first corrupted mbedTLS's state and the second freed memory
//! still in use.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx() -> &'static str {
    env!("CARGO_BIN_EXE_binx")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

/// A port nothing listens on, with the one after it free too.
fn free_port() -> u16 {
    loop {
        let p = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        if p < 65535 && TcpListener::bind(("127.0.0.1", p + 1)).is_ok() {
            return p;
        }
    }
}

const PROGRAM: &str = r#"import tls
import time

// Echoes every message back, as it comes.
fn echo_server(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn echo(c)
      none -> return
    }
  }
}

fn echo(c: tls.Conn) {
  while true {
    match c.read_bytes() {
      some(b) -> {
        if not c.write_bytes(b) {
          return
        }
      }
      none -> {
        c.close()
        return
      }
    }
  }
}

// Sends data as fast as it can, until the client goes.
fn flood_server(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn flood(c)
      none -> return
    }
  }
}

fn flood(c: tls.Conn) {
  var chunk = "Montreal, Quebec. ".to_bytes()
  while chunk.len() < 16_000 {
    chunk = chunk + chunk
  }
  while c.write_bytes(chunk) {}
  c.close()
}

// Reads until the connection ends.
fn drinker(c: tls.Conn, done: Channel[Int]) {
  var got = 0
  while true {
    match c.read_bytes() {
      some(b) -> got += b.len()
      none -> {
        done.send(got)
        return
      }
    }
  }
}

// Counts the bytes that come back, until `want`.
fn reader(c: tls.Conn, want: Int, done: Channel[Int]) {
  var got = 0
  while got < want {
    match c.read_bytes() {
      some(b) -> got += b.len()
      none -> {
        done.send(got)
        return
      }
    }
  }
  done.send(got)
}

// Waits to read on a connection nobody writes to.
fn parked(c: tls.Conn, done: Channel[String]) {
  match c.read() {
    some(_) -> done.send("read something")
    none -> done.send("none")
  }
}

fn main() {
  let port = PORT
  let ca = "FIXTURES/ca.pem"
  let l = tls.listen(port, "FIXTURES/server.pem", "FIXTURES/server.key") ?? panic("no listener")
  spawn echo_server(l)

  // Reading and writing at once, on every round a new connection.
  let message = "0123456789abcdefghijklmnopqrstuvwxyz".to_bytes()
  for round in 0..20 {
    let c = tls.connect_with("localhost", port, ca) ?? panic("no connection")
    let done: Channel[Int] = channel()
    spawn reader(c, 2000 * message.len(), done)
    for i in 0..2000 {
      if not c.write_bytes(message) {
        panic("a write failed in round {round}")
      }
    }
    let got = done.receive() ?? 0
    if got != 2000 * message.len() {
      panic("round {round}: {got} bytes came back")
    }
    c.close()
  }
  print("read and written at once: 20 rounds")

  // Closing while another process waits to read: it wakes with none.
  for round in 0..50 {
    let c = tls.connect_with("localhost", port, ca) ?? panic("no connection")
    let done: Channel[String] = channel()
    spawn parked(c, done)
    time.sleep(2)
    c.close()
    let said = done.receive() ?? "nothing"
    if said != "none" {
      panic("round {round}: the reader got {said}")
    }
    // Closed: everything fails quietly, closing again does nothing.
    if c.write("late") {
      panic("wrote on a closed connection")
    }
    c.close()
  }
  print("closed while reading: 50 rounds")
  l.close_listener()

  // Closing while another process is busy reading a flood of data: it is
  // inside the TLS library most of the time.
  let fl = tls.listen(port + 1, "FIXTURES/server.pem", "FIXTURES/server.key") ?? panic("no listener")
  spawn flood_server(fl)
  for round in 0..200 {
    let c = tls.connect_with("localhost", port + 1, ca) ?? panic("no connection")
    let done: Channel[Int] = channel()
    spawn drinker(c, done)
    time.sleep(round % 4)
    c.close()
    let _ = done.receive()
  }
  print("closed while busy reading: 200 rounds")
  fl.close_listener()
}
"#;

#[test]
fn one_tls_connection_shared_by_processes() {
    let dir = std::env::temp_dir().join(format!("binx-tls-shared-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = PROGRAM
        .replace("FIXTURES", &fixtures().display().to_string())
        .replace("PORT", &free_port().to_string());
    let file = dir.join("shared.bx");
    fs::write(&file, src).unwrap();
    let exe = dir.join("shared");
    let out = Command::new(binx())
        .arg("build")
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
    // Several runs: the races this guards against were timing-dependent.
    for run in 0..5 {
        let out = Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "run {run}: {stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            stdout,
            "read and written at once: 20 rounds\nclosed while reading: 50 rounds\nclosed while busy reading: 200 rounds\n"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

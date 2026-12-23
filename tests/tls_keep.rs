//! `conn.keep()` on a TLS connection: one its last user gave back stays open
//! when that process is stopped, and closes without it. (Plain connections:
//! tests/regressions/conn_keep.bx.)

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

const PROGRAM: &str = r#"import os
import process
import time
import tls

fn serve(l: tls.Listener) {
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
        let _ = c.write_bytes(b)
      }
      none -> break
    }
  }
  c.close()
}

fn use_it(c: tls.Conn, back: Channel[tls.Conn]) {
  let _ = c.write_bytes("poutine".to_bytes())
  let _ = c.read_bytes()
  back.send(c)
  time.sleep(60_000)
}

fn after_a_stop(port: Int, client: tls.Client, keeps: Bool) -> String {
  let first = tls.connect_using("localhost", port, client, 5000) catch e {
    panic(e.message)
  }
  let back: Channel[tls.Conn] = channel()
  let w = spawn use_it(first, back)
  let c = back.receive() ?? panic("nothing came back")

  if keeps {
    assert(c.keep())
  }
  w.stop()
  let _ = w.wait()

  let works = c.write_bytes("bagel".to_bytes())
  let still = c.keep()
  if keeps {
    c.close()
  }
  "writes: {works}, can be kept: {still}, once closed: {c.keep()}"
}

fn main() {
  let dir = os.args()[0]
  let port = os.args()[1].to_int() ?? 0
  let l = tls.listen(port, "{dir}/server.pem", "{dir}/server.key") catch e {
    panic(e.message)
  }
  spawn serve(l)
  let client = tls.Client("{dir}/ca.pem", "", "", [])
  print(after_a_stop(port, client, true))
  print(after_a_stop(port, client, false))
}
"#;

#[test]
fn a_kept_tls_connection_outlives_its_last_user() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let d = std::env::temp_dir().join(format!("binx-tls-keep-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("main.bx"), PROGRAM).unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .arg(root.join("tests/tls"))
        .arg(port.to_string())
        .current_dir(&d)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "writes: true, can be kept: true, once closed: false\n\
         writes: false, can be kept: false, once closed: false\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

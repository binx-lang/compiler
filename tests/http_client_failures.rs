//! What the HTTP client does when a server misbehaves: closes a connection
//! with a request on its way, breaks it in the middle of an answer, or
//! sends one that unpacks to far more than was asked for. The server is
//! written here, in Rust, to do each of these on purpose.

mod ports;
use ports::free_port;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-httpf-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The next request on `s`: its method and path. None at the end.
fn next_request(s: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).ok()? == 0 {
            return None;
        }
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    s.read_exact(&mut body).ok()?;
    let line = head.lines().next().unwrap();
    Some(line.rsplit_once(' ').unwrap().0.to_string())
}

/// A server that gives each connection to `talk`, and the requests it saw:
/// `talk` adds them.
fn serve(talk: fn(TcpStream, &Mutex<Vec<String>>)) -> (u16, Arc<Mutex<Vec<String>>>) {
    let port = free_port();
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let log = log.clone();
            thread::spawn(move || talk(s.unwrap(), &log));
        }
    });
    (port, seen)
}

/// What `src` prints, run with the server's port as its argument.
fn run(name: &str, src: &str, port: u16) -> String {
    let dir = temp(name);
    fs::write(dir.join("main.bx"), src).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(["run", "main.bx", &port.to_string()])
        .current_dir(&dir)
        .env("NO_COLOR", "1");
    for v in ["HTTP_PROXY", "http_proxy"] {
        c.env_remove(v);
    }
    let o = c.output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

/// The program's own part: `show` prints an answer or its failure.
const SHOW: &str = r#"import http
import os
import time

fn show(what: String, r: http.Response!) {
  match r {
    ok(a) -> print("{what}: {a.code} [{a.body}]")
    err(e) -> print("{what}: {e.message.replace(os.args()[0], "PORT")}")
  }
}

fn main() -> ! {
  let api = http.base_url("http://127.0.0.1:{os.args()[0]}")
"#;

/// A request that got no answer on a kept connection may have been done: a
/// POST was sent again by itself, and a payment was taken twice.
#[test]
fn a_post_is_never_sent_twice_by_itself() {
    // Answers the first request of a connection; takes the second, and
    // closes without a word. "/bye" closes after answering.
    let (port, seen) = serve(|mut s, seen| {
        for n in 1.. {
            let Some(r) = next_request(&mut s) else {
                return;
            };
            seen.lock().unwrap().push(format!("{r} ({n})"));
            if n == 2 {
                return;
            }
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ndone");
            if r.ends_with("/bye") {
                return;
            }
        }
    });
    let out = run(
        "twice",
        &format!(
            r#"{SHOW}
  let warm = "/warm"
  let _ = api.get(warm)?
  show("post", api.post("/pay", 1))

  let _ = api.get(warm)?
  show("patch", api.patch("/order", 1))

  // The same twice as once: sent again.
  let _ = api.get(warm)?
  show("get", api.get("/list"))
  let _ = api.get("/bye")?
  time.sleep(100)
  let _ = api.get(warm)?
  show("put", api.put("/order", 1))
  let _ = api.get("/bye")?
  time.sleep(100)

  // The server closed while the connection was idle: a new one, no failure.
  show("post after a close", api.post("/late", 1))

  // Asked for: again.
  show("key", api.with_headers({{"idempotency-key": "7"}}).post("/keyed", 1))
  let _ = api.get("/bye")?
  time.sleep(100)
  let _ = api.get(warm)?
  show("retry", api.retry(1, 10).post("/again", 1))
}}
"#
        ),
        port,
    );
    let lost = |m: &str| {
        format!("127.0.0.1:PORT closed the connection without answering: it may have received the {m}, so it wasn't sent again (retry does that)")
    };
    assert_eq!(
        out,
        format!(
            "post: {}\npatch: {}\nget: 200 [done]\nput: 200 [done]\npost after a close: 200 [done]\nkey: 200 [done]\nretry: 200 [done]\n",
            lost("POST"),
            lost("PATCH")
        )
    );
    let seen = seen.lock().unwrap();
    let count = |what: &str| seen.iter().filter(|r| r.contains(what)).count();
    let got: Vec<usize> = ["/pay", "PATCH", "/list", "PUT", "/late", "/keyed", "/again"]
        .iter()
        .map(|w| count(w))
        .collect();
    assert_eq!(got, [1, 1, 2, 2, 1, 2, 2], "{seen:#?}");
}

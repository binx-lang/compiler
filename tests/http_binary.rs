//! Binary bodies over HTTP: http.bytes answers with any byte values, and
//! req.body_bytes() reads an upload's exact bytes, checked by a client
//! outside BinX that sends and reads raw bytes.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ask(port: u16, request: &[u8]) -> Vec<u8> {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.write_all(request).unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).unwrap();
    out
}

fn body_of(answer: &[u8]) -> &[u8] {
    let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    &answer[at + 4..]
}

#[test]
fn binary_bodies_go_both_ways_unchanged() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = std::env::temp_dir().join(format!("binx-http-binary-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let src = r#"import gzip
import http

fn route(req: http.Request) -> http.Response {
  if req.path == "/every-byte" {
    var all: List[Int] = []
    for b in 0..256 {
      all.push(255 - b)
    }
    return http.bytes(Bytes.from_list(all) ?? panic("bytes"), "application/octet-stream")
  }
  if req.path == "/gzip" {
    return http.bytes(gzip.compress("Montreal, Quebec".to_bytes()), "text/plain").with_header("Content-Encoding", "gzip")
  }
  // Echo: the upload's bytes, reversed, and their count.
  let up = req.body_bytes()
  var back: List[Int] = []
  var i = up.len() - 1
  while i >= 0 {
    back.push(up.byte(i))
    i -= 1
  }
  http.bytes(Bytes.from_list(back) ?? panic("bytes"), "application/octet-stream").with_header("X-Count", "{up.len()}")
}

fn main() -> ! {
  http.serve(PORT, route)?
}
"#
    .replace("PORT", &port.to_string());
    fs::write(dir.join("main.bx"), src).unwrap();
    let exe = dir.join("server");
    let b = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o"])
        .arg(&exe)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    let _server = Kill(Command::new(&exe).stdout(Stdio::null()).spawn().unwrap());
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(50));
    }
    let answer = ask(
        port,
        b"GET /every-byte HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(answer.starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert!(String::from_utf8_lossy(&answer).contains("Content-Length: 256\r\n"));
    let want: Vec<u8> = (0..=255u8).rev().collect();
    assert_eq!(body_of(&answer), &want[..]);

    // Every byte value up, reversed back.
    let up: Vec<u8> = (0..=255u8).chain(0..=255u8).collect();
    let mut req = format!(
        "POST /echo HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        up.len()
    )
    .into_bytes();
    req.extend_from_slice(&up);
    let answer = ask(port, &req);
    assert!(String::from_utf8_lossy(&answer).contains("X-Count: 512\r\n"));
    let mut back = up.clone();
    back.reverse();
    assert_eq!(body_of(&answer), &back[..]);

    // A gzipped answer the system's gunzip reads.
    let answer = ask(
        port,
        b"GET /gzip HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(String::from_utf8_lossy(&answer).contains("Content-Encoding: gzip\r\n"));
    fs::write(dir.join("body.gz"), body_of(&answer)).unwrap();
    let g = Command::new("gunzip")
        .args(["-c", "body.gz"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&g.stdout), "Montreal, Quebec");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in ["http.bytes(data, content_type)", "req.body_bytes()"] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

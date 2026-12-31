//! What the HTTP client does when a server misbehaves: closes a connection
//! with a request on its way, breaks it in the middle of an answer, or
//! sends one that unpacks to far more than was asked for. The server is
//! written here, in Rust, to do each of these on purpose.

mod ports;
use ports::free_port;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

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
    // Another test can take a free port first: then the next one.
    let (port, l) = (0..20)
        .find_map(|_| {
            let port = free_port();
            TcpListener::bind(("127.0.0.1", port))
                .ok()
                .map(|l| (port, l))
        })
        .expect("a free port");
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

/// Closes `s` with a reset instead of a proper end.
fn reset(s: TcpStream) {
    extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const [i32; 2], len: u32) -> i32;
    }
    // SOL_SOCKET and SO_LINGER, on for 0 seconds.
    let (level, name) = if cfg!(target_os = "macos") {
        (0xffff, 0x80)
    } else {
        (1, 13)
    };
    let r = unsafe { setsockopt(s.as_raw_fd(), level, name, &[1, 0], 8) };
    assert_eq!(r, 0);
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

/// A connection broken in the middle of an answer without a length gave
/// the part that had come as the whole answer.
#[test]
fn a_cut_answer_is_a_failure() {
    let (port, _) = serve(|mut s, _| {
        let Some(r) = next_request(&mut s) else {
            return;
        };
        let (head, body) = match r.as_str() {
            "GET /broken" | "GET /broken-late" => ("", "partial"),
            "GET /whole" => ("", "to the end"),
            "GET /broken-length" => ("Content-Length: 100\r\n", "partial"),
            "GET /short-length" => ("Content-Length: 100\r\n", "partial"),
            "GET /wrong-length" => ("Content-Length: many\r\n", "partial"),
            "GET /broken-chunk" => ("Transfer-Encoding: chunked\r\n", "7\r\npartial\r\n"),
            _ => return reset(s),
        };
        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\n{head}\r\n{body}").as_bytes());
        // A reset can throw away what the client hasn't read yet.
        // For "late", long after the client's 100 ms, however busy the computer.
        let wait = if r == "GET /broken-late" { 10_000 } else { 200 };
        thread::sleep(Duration::from_millis(wait));
        if r.contains("broken") {
            reset(s);
        }
    });
    let out = run(
        "cut",
        &format!(
            r#"{SHOW}
  for path in ["/broken", "/whole", "/broken-length", "/short-length", "/wrong-length", "/broken-chunk", "/nothing"] {{
    show(path, api.get(path))
  }}
  show("late", api.timeout(100).get("/broken-late"))
}}
"#
        )
        .replace("import time\n", ""),
        port,
    );
    assert_eq!(
        out,
        "/broken: the connection to the server broke in the middle of its answer
/whole: 200 [to the end]
/broken-length: the server closed the connection in the middle of its answer
/short-length: the server closed the connection in the middle of its answer
/wrong-length: the answer's length isn't a number: many
/broken-chunk: the server closed the connection in the middle of its answer
/nothing: 127.0.0.1:PORT closed the connection without answering
late: no complete answer in time (timeout)
"
    );
}

/// Over TLS, an answer without a length ends with the server's goodbye.
/// Someone on the way who closes the connection can't send one, and so
/// can't pass a part for the whole.
#[test]
fn someone_on_the_way_cant_cut_an_https_answer() {
    // On the way: passes the bytes on, and closes once the server has said
    // nothing for a while.
    let relay = free_port();
    let server = free_port();
    let l = TcpListener::bind(("127.0.0.1", relay)).unwrap();
    thread::spawn(move || {
        for client in l.incoming() {
            let mut client = client.unwrap();
            let mut from = client.try_clone().unwrap();
            let mut back = TcpStream::connect(("127.0.0.1", server)).unwrap();
            let mut to = back.try_clone().unwrap();
            thread::spawn(move || std::io::copy(&mut from, &mut to));
            back.set_read_timeout(Some(Duration::from_millis(1500)))
                .unwrap();
            let _ = std::io::copy(&mut back, &mut client);
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    });
    let src = r#"import http
import os
import time
import tls

fn talk(l: tls.Listener) {
  while true {
    let c = l.accept() ?? panic("accept")
    let whole = (c.read() ?? "").contains("/whole")
    let _ = c.write("HTTP/1.1 200 OK\r\n\r\nto the end")
    if not whole {
      time.sleep(4_000)
    }
    c.close()
  }
}

fn main() -> ! {
  let dir = "DIR"
  spawn talk(tls.listen(SERVER, "{dir}/server.pem", "{dir}/server.key")?)
  let api = http.with_ca("{dir}/ca.pem").base_url("https://localhost:{os.args()[0]}")
  for path in ["/whole", "/cut"] {
    match api.get(path) {
      ok(a) -> print("{path}: {a.code} [{a.body}]")
      err(e) -> print("{path}: {e.message}")
    }
  }
}
"#
    .replace("DIR", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls"))
    .replace("SERVER", &server.to_string());
    assert_eq!(
        run("tls-cut", &src, relay),
        "/whole: 200 [to the end]\n/cut: the connection to the server broke in the middle of its answer\n"
    );
}

/// max_size was checked once a gzipped answer was unpacked, so a small
/// one could fill the memory first; and nothing limited the lines around
/// the chunks of an answer.
#[test]
fn max_size_limits_the_memory_too() {
    let (port, _) = serve(|mut s, _| {
        let r = next_request(&mut s).unwrap();
        let start = if r == "GET /trailer" { "0\r\n" } else { "" };
        let _ = s.write_all(
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{start}").as_bytes(),
        );
        // Until the client has had enough.
        while s.write_all(&[b'1'; 16384]).is_ok() {}
    });
    let src = r#"import gzip
import http
import os
import time

// 200 MB of zeros, in 200 KB.
fn bomb() -> Bytes {
  var one = ("\0").to_bytes()
  for _ in 0..20 {
    one = one + one
  }
  let member = gzip.compress(one)
  var all = member
  for _ in 1..200 {
    all = all + member
  }
  all
}

fn show(what: String, r: http.Response!) {
  match r {
    ok(a) -> print("{what}: {a.body.len()} bytes")
    err(e) -> print("{what}: {e.message}")
  }
}

fn main() {
  let answer = http.bytes(bomb(), "text/plain").with_header("Content-Encoding", "gzip")
  spawn http.serve(SERVER, fn(_: http.Request) => answer)
  time.sleep(300)
  let before = os.usage().resident
  show("bomb", http.max_size(1_000_000).get("http://127.0.0.1:SERVER/"))
  let raw = "http://127.0.0.1:{os.args()[0]}"
  show("size line", http.max_size(1_000_000).get(raw + "/line"))
  show("trailer", http.max_size(1_000_000).get(raw + "/trailer"))
  print("memory grew by more than 50 MB: {os.usage().resident - before > 50_000_000}")
}
"#
    .replace("SERVER", &free_port().to_string());
    assert_eq!(
        run("bomb", &src, port),
        "bomb: the answer unpacks to more than the 1000000 bytes allowed (max_size)
size line: a chunk's size line is larger than 64 KB
trailer: the answer's trailer is larger than 64 KB
memory grew by more than 50 MB: false
"
    );
}

/// A server that stops reading a big upload held the client for as long as
/// it liked: `timeout` only counted once the request was sent.
#[test]
fn timeout_covers_an_upload_nobody_reads() {
    let (port, seen) = serve(|s, seen| {
        seen.lock().unwrap().push("connected".to_string());
        thread::sleep(Duration::from_secs(8));
        drop(s);
    });
    let src = format!(
        r#"{SHOW}  var data = "0123456789abcdef".to_bytes()
  while data.len() < 16_777_216 {{
    data = data + data
  }}
  let t = time.now_ms()
  show("upload", api.with_bytes(data, "text/plain").timeout(500).send("PUT", "/orders"))
  print("gave up in time: {{time.now_ms() - t < 6_000}}")
}}
"#
    );
    assert_eq!(
        run("upload", &src, port),
        "upload: no complete answer in time (timeout)\ngave up in time: true\n"
    );
    // Not sent again: the server may have got enough of it to act on.
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// A refused certificate counted as "no answer came": `retry` asked again
/// and again, for the same refusal. A server that goes away in the middle of
/// the handshake is worth another try.
#[test]
fn a_refused_certificate_is_not_tried_again() {
    let certs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    let out = run(
        "certificate",
        &r#"import http
import net
import tls

fn kind(e: Error) -> String {
  match e.kind {
    Unavailable -> "unavailable"
    Failed -> "failed"
    Forbidden -> "forbidden"
    _ -> "another kind"
  }
}

// Tells of each connection it takes.
fn wrong_name(l: tls.Listener, came: Channel[Int]) {
  while true {
    match l.accept() {
      some(c) -> {
        came.send(1)
        let _ = c.read()
        c.close()
      }
      none -> return
    }
  }
}

fn goes_away(l: net.Listener, came: Channel[Int]) {
  while true {
    match l.accept() {
      some(c) -> {
        came.send(1)
        let _ = c.read()
        c.close()
      }
      none -> return
    }
  }
}

fn count(came: Channel[Int]) -> Int {
  var n = 0
  while true {
    match came.receive_within(200).value() {
      some(one) -> n += one
      none -> return n
    }
  }
}

fn main() -> ! {
  let l = tls.listen(PORT, "CERTS/other-name.pem", "CERTS/server.key")
  let came: Channel[Int] = channel()
  spawn wrong_name(l, came)
  let api = http.request().with_ca("CERTS/ca.pem").retry(2, 10)
  let _ = api.get("https://localhost:PORT/") catch e {
    print("{kind(e)}: {e.message}")
    http.text("")
  }
  print("{count(came)} connection")

  let plain = match net.listen(0) {
    some(p) -> p
    none -> return
  }
  let gone: Channel[Int] = channel()
  spawn goes_away(plain, gone)
  let _ = api.get("https://localhost:{plain.port}/") catch e {
    print(kind(e))
    http.text("")
  }
  print("{count(gone)} connections")

  let _ = api.with_ca("CERTS/missing.pem").get("https://localhost:{plain.port}/") catch e {
    print(kind(e))
    http.text("")
  }
  print("{count(gone)} connections")
}
"#
        .replace("PORT", &free_port().to_string())
        .replace("CERTS", &certs.display().to_string()),
        0,
    );
    assert_eq!(
        out,
        "failed: the certificate of \"localhost\" was refused: it is for a different name\n\
         1 connection\nunavailable\n3 connections\nfailed\n0 connections\n"
    );
}

/// An answer that has no body by its nature (204, 304, or to a HEAD) and
/// brings one anyway: those bytes were read as the answer to the next
/// request, also when they came a moment later.
#[test]
fn a_body_without_a_place_is_nobodys_answer() {
    fn talk(mut s: TcpStream, _: &Mutex<Vec<String>>) {
        let forged = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nFORGED";
        while let Some(asked) = next_request(&mut s) {
            let (method, path) = asked.split_once(' ').unwrap();
            let answer = if let Some(kind) = path.strip_prefix("/odd-") {
                let code = match (method, &kind[..3]) {
                    ("HEAD", _) => "200 OK",
                    (_, "304") => "304 Not Modified",
                    _ => "204 No Content",
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\n\r\n",
                    forged.len()
                );
                if s.write_all(head.as_bytes()).is_err() {
                    return;
                }
                if kind.ends_with("late") {
                    thread::sleep(Duration::from_millis(60));
                }
                forged.to_string()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{path}",
                    path.len()
                )
            };
            if s.write_all(answer.as_bytes()).is_err() {
                return;
            }
        }
    }
    let (port, _) = serve(talk);
    let src = format!(
        "{SHOW}{}",
        r#"  for odd in ["/odd-204", "/odd-304", "/odd-204-late", "/odd-304-late"] {
    for pause in [0, 120] {
      let _ = api.get(odd)
      time.sleep(pause)
      show("after {odd}", api.get("/mine"))
    }
    // A HEAD names the length of a body that never comes, so what tells a
    // liar is only that something is there when the connection is taken again:
    // long enough for it to come, also on a busy computer.
    let _ = api.head(odd)
    time.sleep(1_500)
    show("after HEAD {odd}", api.get("/mine"))
  }
}
"#
    );
    let said = run("forged", &src, port);
    assert_eq!(said.lines().count(), 12, "{said}");
    for l in said.lines() {
        assert!(l.ends_with(": 200 [/mine]"), "{said}");
    }
}

/// A client that asks many servers kept a connection to each, for ever: at
/// some server it had no files left, and every request after that failed.
#[test]
fn kept_connections_leave_room_for_others() {
    let answer = |mut s: TcpStream| {
        while next_request(&mut s).is_some() {
            if s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .is_err()
            {
                return;
            }
        }
    };
    let ports: Vec<String> = (0..90)
        .map(|_| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            thread::spawn(move || {
                for s in l.incoming() {
                    thread::spawn(move || answer(s.unwrap()));
                }
            });
            port.to_string()
        })
        .collect();
    let dir = temp("many");
    fs::write(
        dir.join("main.bx"),
        r#"import http
import os

fn main() {
  var good = 0
  for round in 0..2 {
    for port in os.args() {
      match http.get("http://127.0.0.1:{port}/{round}") {
        ok(_) -> good += 1
        err(e) -> print(e.message)
      }
    }
  }
  print(good)
}
"#,
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(built.status.success());
    let o = Command::new("sh")
        .args(["-c", "ulimit -n 64; exec ./main \"$@\"", "sh"])
        .args(&ports)
        .current_dir(&dir)
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "180\n");
    let _ = fs::remove_dir_all(&dir);
}

/// `http.keep_connections`: how many stay open, and for how long.
#[test]
fn kept_connections_end_when_asked() {
    fn talk(mut s: TcpStream, log: &Mutex<Vec<String>>) {
        log.lock().unwrap().push("open".into());
        while next_request(&mut s).is_some() {
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        }
        log.lock().unwrap().push("closed".into());
    }
    let (port, seen) = serve(talk);
    let ask = "  let _ = api.get(\"/\")?\n  let _ = api.get(\"/\")?\n  time.sleep(700)\n";
    let count = |setting: &str, name: &str| {
        seen.lock().unwrap().clear();
        let src = format!("{SHOW}  {setting}\n{ask}  show(\"last\", api.get(\"/\"))\n  time.sleep(300)\n  os.exit(0)\n}}\n");
        assert_eq!(run(name, &src, port), "last: 200 [hi]\n");
        let log = seen.lock().unwrap();
        log.iter().filter(|l| *l == "open").count()
    };
    assert_eq!(count("", "kept"), 1);
    assert_eq!(count("http.keep_connections(8, 200)", "short"), 2);
    assert_eq!(count("http.keep_connections(0, 0)", "none"), 3);
}

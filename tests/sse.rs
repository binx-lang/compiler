//! Streamed answers and Server-Sent Events (http.events, http.stream,
//! http.Stream, http.Event), read by a client outside BinX that checks
//! every byte: events arrive while the handler still runs, chunks are
//! framed exactly, the connection serves the next request after a stream,
//! HTTP/1.0 clients get the stream ended by the connection's close,
//! alive() turns false when the client leaves or the server stops; and the
//! same over TLS and on the simulated network of seeded runs. Also:
//! Request.head holds only the request line and headers.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sse-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Builds `src` with LLVM, or BinX's own code generator.
fn build(dir: &Path, name: &str, src: &str, llvm: bool) -> PathBuf {
    fs::write(dir.join(format!("{name}.bx")), src).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(["build", &format!("{name}.bx"), "-o", name])
        .current_dir(dir);
    if !llvm {
        c.env("BINX_LLVM", "0");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    dir.join(name)
}

const SERVER: &str = r#"import fs
import http
import time

// Waits (at most 10 seconds) for the test to create `file`.
fn wait_for(file: String) {
  var n = 0
  while not fs.exists(file) and n < 1000 {
    time.sleep(10)
    n += 1
  }
}

fn live(s: http.Stream) {
  s.send(http.Event(data: "truck 1 left Laval", name: "left", id: "1"))
  wait_for("go")
  s.send(http.Event(data: "line one\nline two\r\nline three\rline four", name: "multi\nline", id: "2\r\n3", retry: 2500))
  s.data("just data")
  s.event("arrived", "Montreal")
  s.comment("keep\nalive")
  s.send(http.Event(data: ""))
}

fn tick(s: http.Stream) {
  s.comment("hello")
  while s.alive() {
    time.sleep(5)
  }
  print("gone")
}

fn export(s: http.Stream) {
  s.write("city,tax\n")
  print("empty write: {s.write("")}")
  var all: List[Int] = []
  for b in 0..256 {
    all.push(b)
  }
  s.write_bytes(Bytes.from_list(all) ?? panic("bytes"))
  s.write("Montreal,14.975\n")
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/live" -> http.events(live)
    "/tick" -> http.events(tick)
    "/export" -> http.stream("text/csv", export).status(201).with_header("X-City", "Montreal")
    "/head" -> http.text(req.head)
    _ -> http.text("plain {req.path}")
  }
}

fn main() -> ! {
  http.serve(PORT, route)?
}
"#;

/// The test server, killed when dropped; its output lines arrive on `lines`.
struct Server {
    child: Child,
    port: u16,
    dir: PathBuf,
    lines: Receiver<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(name: &str, llvm: bool) -> Server {
        let dir = temp(&format!("{name}-{llvm}"));
        let port = free_port();
        let exe = build(
            &dir,
            "server",
            &SERVER.replace("PORT", &port.to_string()),
            llvm,
        );
        let mut child = Command::new(&exe)
            .current_dir(&dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        });
        let start = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the server didn't start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Server {
            child,
            port,
            dir,
            lines,
        }
    }

    fn connect(&self) -> Client {
        let s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Client { s, buf: Vec::new() }
    }

    /// The server's next output line (within 10 seconds).
    fn line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(10))
            .expect("the server printed nothing")
    }
}

struct Client {
    s: TcpStream,
    buf: Vec<u8>,
}

impl Client {
    fn send(&mut self, req: &str) {
        self.s.write_all(req.as_bytes()).unwrap();
    }

    fn more(&mut self) {
        let mut b = [0u8; 4096];
        // A signal can interrupt the read (it does under emulation): read again.
        let n = loop {
            match self.s.read(&mut b) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                r => break r.expect("read timed out"),
            }
        };
        assert!(
            n > 0,
            "the server closed the connection; got so far: {:?}",
            String::from_utf8_lossy(&self.buf)
        );
        self.buf.extend_from_slice(&b[..n]);
    }

    /// Everything up to and including `end`.
    fn until(&mut self, end: &[u8]) -> Vec<u8> {
        loop {
            if let Some(at) = self.buf.windows(end.len()).position(|w| w == end) {
                let rest = self.buf.split_off(at + end.len());
                return std::mem::replace(&mut self.buf, rest);
            }
            self.more();
        }
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        while self.buf.len() < n {
            self.more();
        }
        let rest = self.buf.split_off(n);
        std::mem::replace(&mut self.buf, rest)
    }

    fn head(&mut self) -> String {
        String::from_utf8(self.until(b"\r\n\r\n")).unwrap()
    }

    /// One chunk, exactly as sent: its size line, data and CRLF; the data.
    fn chunk(&mut self) -> Vec<u8> {
        let size_line = String::from_utf8(self.until(b"\r\n")).unwrap();
        let size = usize::from_str_radix(size_line.trim_end(), 16).unwrap();
        assert_eq!(size_line, format!("{size:x}\r\n"), "the size line");
        let data = self.take(size);
        assert_eq!(self.take(2), b"\r\n", "a chunk ends with CRLF");
        data
    }

    /// A plain answer with Content-Length: its body.
    fn answer(&mut self) -> (String, Vec<u8>) {
        let head = self.head();
        let len: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .expect("Content-Length")
            .parse()
            .unwrap();
        (head, self.take(len))
    }

    /// Everything until the server closes the connection.
    fn rest(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.buf);
        self.s.read_to_end(&mut out).unwrap();
        out
    }
}

fn event(name: &str, id: &str, retry: &str, data: &[&str]) -> String {
    let mut out = String::new();
    if !name.is_empty() {
        out += &format!("event: {name}\n");
    }
    if !id.is_empty() {
        out += &format!("id: {id}\n");
    }
    if !retry.is_empty() {
        out += &format!("retry: {retry}\n");
    }
    for d in data {
        out += &format!("data: {d}\n");
    }
    out + "\n"
}

/// Events arrive one by one while the handler runs (it waits for the test
/// between the first and the others), framed exactly; then the same
/// connection answers another request.
#[test]
fn events_arrive_while_the_handler_runs() {
    for llvm in [true, false] {
        let server = Server::start("live", llvm);
        let mut c = server.connect();
        c.send("GET /live HTTP/1.1\r\nHost: x\r\n\r\n");
        let head = c.head();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        for h in [
            "Content-Type: text/event-stream; charset=utf-8\r\n",
            "Cache-Control: no-cache\r\n",
            "X-Accel-Buffering: no\r\n",
            "Transfer-Encoding: chunked\r\n",
        ] {
            assert!(head.contains(h), "{head}");
        }
        assert!(!head.contains("Content-Length"), "{head}");
        assert!(!head.contains("Connection: close"), "{head}");

        // The handler is waiting for "go": this event came before it returned.
        assert_eq!(
            String::from_utf8(c.chunk()).unwrap(),
            event("left", "1", "", &["truck 1 left Laval"])
        );
        fs::write(server.dir.join("go"), "").unwrap();

        // Several lines of data, a name and an id whose line breaks would
        // start fields of their own, a retry.
        assert_eq!(
            String::from_utf8(c.chunk()).unwrap(),
            event(
                "multi line",
                "2  3",
                "2500",
                &["line one", "line two", "line three", "line four"]
            )
        );
        assert_eq!(
            String::from_utf8(c.chunk()).unwrap(),
            event("", "", "", &["just data"])
        );
        assert_eq!(
            String::from_utf8(c.chunk()).unwrap(),
            event("arrived", "", "", &["Montreal"])
        );
        assert_eq!(String::from_utf8(c.chunk()).unwrap(), ": keep alive\n\n");
        assert_eq!(String::from_utf8(c.chunk()).unwrap(), "data: \n\n");
        // The last chunk, then the connection serves the next request.
        assert_eq!(c.take(5), b"0\r\n\r\n");
        c.send("GET /after HTTP/1.1\r\nHost: x\r\n\r\n");
        let (head, body) = c.answer();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert_eq!(body, b"plain /after");
    }
}

/// http.stream with another type, status and header; empty writes send
/// nothing; any bytes go through; and a request pipelined before it is
/// answered first.
#[test]
fn a_stream_of_another_type() {
    for llvm in [true, false] {
        let server = Server::start("export", llvm);
        let mut c = server.connect();
        c.send("GET /first HTTP/1.1\r\nHost: x\r\n\r\nGET /export HTTP/1.1\r\nHost: x\r\n\r\n");
        let (_, body) = c.answer();
        assert_eq!(body, b"plain /first");
        let head = c.head();
        assert!(head.starts_with("HTTP/1.1 201 Created\r\n"), "{head}");
        assert!(head.contains("Content-Type: text/csv\r\n"), "{head}");
        assert!(head.contains("X-City: Montreal\r\n"), "{head}");
        assert!(head.contains("Transfer-Encoding: chunked\r\n"), "{head}");
        assert!(!head.contains("Cache-Control"), "{head}");
        assert_eq!(c.chunk(), b"city,tax\n");
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(c.chunk(), all);
        assert_eq!(c.chunk(), b"Montreal,14.975\n");
        assert_eq!(c.take(5), b"0\r\n\r\n");
        assert_eq!(server.line(), "empty write: true");

        // Connection: close: still chunked and ended by the last chunk,
        // then the connection closes.
        let mut c = server.connect();
        c.send("GET /export HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        let head = c.head();
        assert!(head.contains("Transfer-Encoding: chunked\r\n"), "{head}");
        assert!(head.contains("Connection: close\r\n"), "{head}");
        let mut want = Vec::new();
        for part in [&b"city,tax\n"[..], &all[..], &b"Montreal,14.975\n"[..]] {
            want.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            want.extend_from_slice(part);
            want.extend_from_slice(b"\r\n");
        }
        want.extend_from_slice(b"0\r\n\r\n");
        assert_eq!(c.rest(), want);
        assert_eq!(server.line(), "empty write: true");
    }
}

/// An HTTP/1.0 client can't read chunks: it gets the bytes as they are,
/// and the end of the connection ends the answer.
#[test]
fn http10_clients_get_the_end_of_the_connection() {
    for llvm in [true, false] {
        let server = Server::start("http10", llvm);
        let mut c = server.connect();
        c.send("GET /export HTTP/1.0\r\n\r\n");
        let head = c.head();
        assert!(head.starts_with("HTTP/1.1 201 Created\r\n"), "{head}");
        assert!(!head.contains("Transfer-Encoding"), "{head}");
        assert!(head.contains("Connection: close\r\n"), "{head}");
        let mut want = b"city,tax\n".to_vec();
        want.extend(0..=255u8);
        want.extend_from_slice(b"Montreal,14.975\n");
        assert_eq!(c.rest(), want);
    }
}

/// alive() turns false once the client has gone, without a write.
#[test]
fn alive_turns_false_when_the_client_leaves() {
    for llvm in [true, false] {
        let server = Server::start("leave", llvm);
        let mut c = server.connect();
        c.send("GET /tick HTTP/1.1\r\nHost: x\r\n\r\n");
        let head = c.head();
        assert!(head.contains("text/event-stream"), "{head}");
        assert_eq!(c.chunk(), b": hello\n\n");
        drop(c);
        assert_eq!(server.line(), "gone");
        // The server goes on serving.
        let mut c = server.connect();
        c.send("GET /still HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(c.answer().1, b"plain /still");
    }
}

/// A graceful shutdown (SIGTERM) makes alive() false: the stream ends
/// properly, and the server stops.
#[test]
fn a_graceful_shutdown_ends_streams() {
    for llvm in [true, false] {
        let mut server = Server::start("shutdown", llvm);
        let mut c = server.connect();
        c.send("GET /tick HTTP/1.1\r\nHost: x\r\n\r\n");
        c.head();
        assert_eq!(c.chunk(), b": hello\n\n");
        let k = Command::new("kill")
            .args(["-TERM", &server.child.id().to_string()])
            .status()
            .unwrap();
        assert!(k.success());
        assert_eq!(server.line(), "gone");
        assert_eq!(c.take(5), b"0\r\n\r\n");
        let start = Instant::now();
        loop {
            if let Some(status) = server.child.try_wait().unwrap() {
                assert!(status.success(), "{status:?}");
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the server didn't stop"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Request.head is the request line and headers, up to the blank line:
/// not the body, nor a request pipelined after it.
#[test]
fn request_head_holds_only_the_head() {
    let server = Server::start("head", true);
    let mut c = server.connect();
    let first = "POST /head HTTP/1.1\r\nHost: x\r\nContent-Length: 14\r\n\r\n";
    let second = "GET /head HTTP/1.1\r\nHost: y\r\nX-City: Laval\r\n\r\n";
    c.send(&format!("{first}order=42&qst=1{second}"));
    assert_eq!(String::from_utf8(c.answer().1).unwrap(), first);
    assert_eq!(String::from_utf8(c.answer().1).unwrap(), second);

    // http.respond_to (no sockets) gives the same head.
    let dir = temp("respond");
    fs::write(
        dir.join("main.bx"),
        r#"import http

fn route(req: http.Request) -> http.Response {
  http.text("[{req.head}] [{req.body}]")
}

fn main() {
  let res = http.respond_to("POST /head HTTP/1.1\r\nHost: x\r\nContent-Length: 14\r\n\r\norder=42&qst=1", route)
  print(res.split("\r\n\r\n")[1] + "|" + res.split("\r\n\r\n")[2])
}
"#,
    )
    .unwrap();
    for llvm in [true, false] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(&dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "[POST /head HTTP/1.1\r\nHost: x\r\nContent-Length: 14|] [order=42&qst=1]\n"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// One program: a server streaming over plain HTTP and over TLS, and
/// BinX clients that read the first event and leave (alive() turns false
/// on the server) or read a whole stream with http.get. Run on the real
/// network, and on the simulated one of seeded runs.
const IN_PROCESS: &str = r#"import http
import net
import os
import time
import tls

fn tick(s: http.Stream) {
  s.event("hello", "Montreal")
  while s.alive() {
    time.sleep(5)
  }
  let done: Channel[String] = channel_named("gone")
  done.send("gone")
}

fn short(s: http.Stream) {
  s.data("one")
  s.send(http.Event(data: "two\nthree", id: "2"))
}

// Runs a while, or until the client leaves.
fn wait(s: http.Stream) {
  s.data("waiting")
  var n = 0
  while s.alive() and n < 20 {
    time.sleep(5)
    n += 1
  }
  s.data("still there: {s.alive()}")
}

fn route(req: http.Request) -> http.Response {
  if req.path == "/tick" {
    return http.events(tick)
  }
  if req.path == "/wait" {
    return http.events(wait)
  }
  http.events(short)
}

// Everything until the server closes the connection.
fn all(read: fn() -> String?) -> String {
  var got = ""
  while true {
    match read() {
      some(d) -> got = got + d
      none -> return got
    }
  }
}

// What a client that sends its next request while a stream runs gets:
// the stream (the server saw the client still there), then the answer.
fn early(got: String) -> String {
  "{got.contains("data: still there: true")} {got.contains("data: one")} {got.ends_with("0\r\n\r\n")}"
}

// Reads until the first event's end, then leaves: what the server sent.
fn first_event(read: fn() -> String?) -> String {
  var got = ""
  while not got.contains("\n\n") {
    match read() {
      some(d) -> got = got + d
      none -> return "closed: {got}"
    }
  }
  let body = got.split("\r\n\r\n")[1]
  let end = body.find("\n\n") ?? 0
  body.slice(0, end + 2)
}

fn main() -> ! {
  spawn http.serve(PLAIN, route)
  spawn http.serve_tls(SECURE, "CERTS/server.pem", "CERTS/server.key", route)
  let done: Channel[String] = channel_named("gone")
  time.sleep(200)

  let c = net.connect("localhost", PLAIN)
  c.write("GET /tick HTTP/1.1\r\nHost: x\r\n\r\n")
  print(first_event(fn() => c.read_within(5000)).replace("\r\n", "|").replace("\n", "/"))
  c.close()
  print("plain: {done.receive_within(5000).value() ?? "still there"}")

  let t = tls.connect_with("localhost", SECURE, "CERTS/ca.pem")
  t.write("GET /tick HTTP/1.1\r\nHost: x\r\n\r\n")
  print(first_event(fn() => t.read_within(5000)).replace("\r\n", "|").replace("\n", "/"))
  t.close()
  print("tls: {done.receive_within(5000).value() ?? "still there"}")

  let c2 = net.connect("localhost", PLAIN)
  c2.write("GET /wait HTTP/1.1\r\nHost: x\r\n\r\n")
  let _ = first_event(fn() => c2.read_within(5000))
  c2.write("GET /short HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
  print("plain early: {early(all(fn() => c2.read_within(5000)))}")
  c2.close()

  let t2 = tls.connect_with("localhost", SECURE, "CERTS/ca.pem")
  t2.write("GET /wait HTTP/1.1\r\nHost: x\r\n\r\n")
  let _ = first_event(fn() => t2.read_within(5000))
  t2.write("GET /short HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
  print("tls early: {early(all(fn() => t2.read_within(5000)))}")
  t2.close()

  // A client that leaves before its answer: on the simulated network the
  // head can't be written, and the server lets the connection go.
  let c3 = net.connect("localhost", PLAIN)
  c3.write("GET /short HTTP/1.1\r\nHost: x\r\n\r\n")
  c3.close()

  let a = http.get("http://localhost:{PLAIN}/short")
  print("{a.code} {a.content_type}: {a.body.replace("\n", "/")}")
  let b = http.with_ca("CERTS/ca.pem").get("https://localhost:{SECURE}/short")
  print("{b.code}: {b.body.replace("\n", "/")}")
  os.exit(0)
}
"#;

#[test]
fn over_tls_and_the_simulated_network() {
    let dir = temp("inproc");
    let certs = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let src = IN_PROCESS
        .replace("PLAIN", &free_port().to_string())
        .replace("SECURE", &free_port().to_string())
        .replace("CERTS", certs);
    let first = "1d|event: hello/data: Montreal//";
    let short = "data: one//id: 2/data: two/data: three//";
    let want = format!(
        "{first}\nplain: gone\n{first}\ntls: gone\nplain early: true true true\ntls early: true true true\n200 text/event-stream; charset=utf-8: {short}\n200: {short}\n"
    );
    for llvm in [true, false] {
        let exe = build(&dir, "inproc", &src, llvm);
        for seed in ["", "1", "7"] {
            let mut c = Command::new(&exe);
            c.current_dir(&dir).env_remove("BINX_FAULTS");
            if seed.is_empty() {
                c.env_remove("BINX_SEED");
            } else {
                c.env("BINX_SEED", seed);
            }
            let o = c.output().unwrap();
            assert!(o.status.success(), "seed {seed}: {}", text(&o));
            let out = text(&o);
            assert_eq!(out, want, "seed {seed}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "http.events(",
        "http.stream(",
        "http.Event(",
        "s.alive()",
        "s.write_bytes(",
        "s.comment(",
        "new EventSource(",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

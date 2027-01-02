//! `net.serve`, `tls.serve` and `http.serve` keep strangers from taking every
//! place: the limits of `net.Limits` and `http.Limits`, seen from outside.

mod ports;

use ports::free_port;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Each way to serve is an argument, so that it's compiled once.
const PROGRAM: &str = r#"import http
import net
import os
import process
import time
import tls

// One client, by the word it says.
fn answer(conn: net.Conn, server: net.Listener) {
  let word = conn.read() ?? "nothing"
  print("heard {word}")
  match word {
    // Its own work takes longer than a client may be silent.
    "work" -> time.sleep(2500)
    // A wait of its own, longer than the limit.
    "patient" -> {
      print(conn.read_within(4000) ?? "gone")
    }
    "chat" -> {
      print(conn.allow_silence(4))
      print(conn.read() ?? "gone")
    }
    // A mistake changes nothing.
    "mistake" -> {
      print(conn.allow_silence(-1))
      print(conn.read() ?? "gone")
    }
    "crash" -> panic("on purpose")
    "stop" -> server.close_listener()
    "big" -> {
      let sent = conn.write("x".repeat(30_000_000))
      print("sent {sent}")
      return
    }
    // The system takes most of it at once, and the client needs seconds for it.
    "page" -> {
      let sent = conn.write("x".repeat(2_000_000))
      print("sent {sent}")
      print(conn.read() ?? "gone")
      return
    }
    _ -> {}
  }
  conn.write("bye {word}")
}

fn secret(conn: tls.Conn) {
  let word = conn.read() ?? "nothing"
  print("heard {word}")
  if word == "chat" {
    print(conn.allow_silence(4))
    print(conn.read() ?? "gone")
  }
  conn.write("bye {word}")
}

fn listener() -> net.Listener! {
  let l = net.listen_on("127.0.0.1", 0)
  print(l.port)
  l
}

fn on(limits: net.Limits) -> ! {
  let l = listener()
  l.serve(fn(c) => answer(c, l), limits)
  print("over")
}

fn until_stopped(l: net.Listener, inside: Channel[Bool]) {
  l.serve(fn(c: net.Conn) {
    inside.send(true)
    answer(c, l)
  }, net.Limits(silence: 1)) catch e {
    print(e.message)
  }
}

fn hello(conn: net.Conn) {
  conn.write("hello")
}

fn say_hello(conn: tls.Conn) {
  conn.write("hello")
}

fn main() -> ! {
  let args = os.args()
  match args[0] {
    "silence" -> on(net.Limits(silence: 1))
    "usual" -> on(net.Limits())
    "speed" -> on(net.Limits(slowest: args[1].to_int() ?? 0, silence: args[2].to_int() ?? 0))
    "visitor" -> on(net.Limits(per_visitor: 3, private_addresses: true))
    "full" -> on(net.Limits(connections: 2))
    "mistake" -> on(net.Limits(connections: -1)) catch Invalid(e) {
      print(e.message)
    }
    "stopped" -> {
      let l = listener()
      let inside: Channel[Bool] = channel()
      let server = spawn until_stopped(l, inside)
      let _ = inside.receive()
      server.stop()
      print("stopped")
      // Nobody will send this: once every other process is gone, BinX says so.
      let _ = inside.receive()
    }
    "unix" -> {
      let l = net.listen_unix(args[1], net.OnlyMe)
      print(0)
      l.serve(fn(c) => answer(c, l), net.Limits(per_visitor: 1, private_addresses: true))
    }
    "port" -> {
      print(args[1])
      net.serve(args[1].to_int() ?? 0, hello)
    }
    "tls" -> {
      let l = tls.listen_on("127.0.0.1", 0, "{args[1]}/server.pem", "{args[1]}/server.key")
      print(l.tcp.port)
      l.serve(secret, net.Limits(silence: 1))
    }
    "tls_port" -> {
      print(args[2])
      tls.serve(args[2].to_int() ?? 0, "{args[1]}/server.pem", "{args[1]}/server.key", say_hello)
    }
    "tls_client" -> {
      let c = tls.connect_with("localhost", args[2].to_int() ?? 0, "{args[1]}/ca.pem")
      match args[3] {
        "silent" -> {}
        "chat" -> {
          c.write("chat")
          time.sleep(2200)
          c.write("still here")
        }
        _ -> {
          c.write(args[3])
        }
      }
      print(c.read() ?? "gone")
    }
    "web" -> {
      http.set_limits(http.Limits(per_visitor: 3, private_addresses: true))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(_) => http.text("ok"))
    }
    "web_speed" -> {
      let seconds = args[3].to_int() ?? 0
      http.set_limits(http.Limits(head: 9, body: seconds, send: seconds, slowest: args[2].to_int() ?? 0))
      http.set_limits(http.Limits(head: -1, body: -1, send: -1, slowest: -1)) // a mistake, as below
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(req) => http.text(req.path == "/big" ? "x".repeat(30_000_000) : req.body))
    }
    "web_kept" -> {
      http.set_limits(http.Limits(max_body: 2_000_000, kept: args[2].to_int() ?? 0, private_addresses: args[3] == "each"))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(req) => http.text("got {req.body.len()}"))
    }
    "web_unread" -> {
      http.set_limits(http.Limits(unread: args[2].to_int() ?? 0, private_addresses: args[3] == "each"))
      print(args[1])
      let page = "p".repeat(12_000_000)
      let app = fn(req: http.Request) -> http.Response => match req.path {
        "/big" -> http.text("x".repeat(12_000_000))
        "/page" -> http.text(page)
        _ -> http.text("small")
      }
      http.serve(args[1].to_int() ?? 0, app)
    }
    "web_tight" -> {
      http.set_limits(http.Limits(max_body: 2_000_000, kept: 4_000_000, body: 2))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(req) => http.text("got {req.body.len()}"))
    }
    // Addresses of this computer count as visitors too, and one may have all the room.
    "web_shared" -> {
      http.set_limits(http.Limits(max_body: 8_000_000, kept: 16_000_000, body: 4, private_addresses: true))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(req) => http.text("got {req.body.len()}"))
    }
    "web_pages" -> {
      http.set_limits(http.Limits(unread: 160_000_000, send: 4, private_addresses: true))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(_) => http.text("x".repeat(15_995_000) + "the end"))
    }
    "web_attacked" -> {
      http.set_limits(http.Limits(max_body: 2_000_000, kept: 16_000_000, unread: 160_000_000, body: 4, send: 4))
      print(args[1])
      let app = fn(req: http.Request) -> http.Response => match req.path {
        // Ten of them leave less room than one page needs.
        "/big" -> http.text("x".repeat(15_995_000) + "the end")
        "/page" -> http.text("x".repeat(60_000) + "the end")
        _ -> http.text("got {req.body.len()}")
      }
      http.serve(args[1].to_int() ?? 0, app)
    }
    "web_full" -> {
      http.set_limits(http.Limits(connections: 2, idle: 1))
      // Mistakes, which take no limit away.
      http.set_limits(http.Limits(connections: -1, idle: -1, per_visitor: -1))
      print(args[1])
      http.serve(args[1].to_int() ?? 0, fn(_) => http.text("ok"))
    }
    _ -> print("what is {args[0]}?")
  }
}
"#;

/// The program, compiled, in the folder that the tests share.
fn program() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("binx-serve-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("server.bx"), PROGRAM).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_binx"))
            .current_dir(&dir)
            .args(["build", "server.bx", "-o", "server"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        dir
    })
}

struct Server {
    child: Child,
    out: BufReader<ChildStdout>,
    port: u16,
    errors: PathBuf,
}

impl Server {
    fn start(args: &[&str]) -> Server {
        static STARTED: AtomicUsize = AtomicUsize::new(0);
        let n = STARTED.fetch_add(1, Ordering::Relaxed);
        let errors = program().join(format!("errors{n}.txt"));
        let mut child = Command::new(program().join("server"))
            .args(args)
            // (When the tests are cut short, nobody is left to stop it.)
            .env("BINX_PARENT", format!("{} kill", std::process::id()))
            .stdout(Stdio::piped())
            .stderr(fs::File::create(&errors).unwrap())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Server {
            child,
            out,
            port: 0,
            errors,
        };
        s.port = s.line().parse().unwrap();
        s
    }

    /// Its error output so far.
    fn said(&self) -> String {
        fs::read_to_string(&self.errors).unwrap()
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        line.trim_end().to_string()
    }

    /// A connection, once the server is there.
    fn client(&self) -> TcpStream {
        self.client_of("127.0.0.1")
    }

    fn client_of(&self, address: &str) -> TcpStream {
        for _ in 0..200 {
            if let Ok(c) = TcpStream::connect((address, self.port)) {
                c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                return c;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("nobody answers on port {}", self.port);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// All that comes until the connection ends. A reset is an end too.
fn rest(c: &mut TcpStream) -> String {
    let mut all = Vec::new();
    let mut part = [0; 65536];
    loop {
        match c.read(&mut part) {
            Ok(0) => break,
            Ok(n) => all.extend_from_slice(&part[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("the connection is still open: {e}"),
        }
    }
    String::from_utf8(all).unwrap()
}

fn say(c: &mut TcpStream, word: &str) -> String {
    c.write_all(word.as_bytes()).unwrap();
    rest(c)
}

/// Is it open, with nothing to read?
fn waits(c: &TcpStream) -> bool {
    c.set_read_timeout(Some(Duration::from_millis(400)))
        .unwrap();
    let open =
        matches!((&*c).read(&mut [0]), Err(e) if e.kind() != std::io::ErrorKind::ConnectionReset);
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    open
}

fn between(began: Instant, least: u64, most: u64) {
    let ms = began.elapsed().as_millis() as u64;
    assert!((least..most).contains(&ms), "it took {ms} ms");
}

#[test]
fn a_silent_client_is_let_go() {
    let mut s = Server::start(&["silence"]);
    let began = Instant::now();
    assert_eq!(rest(&mut s.client()), "bye nothing");
    between(began, 900, 8000);
    assert_eq!(s.line(), "heard nothing");
}

/// The time that the server's own code takes isn't the client's silence.
#[test]
fn the_servers_own_work_is_not_silence() {
    let s = Server::start(&["silence"]);
    let began = Instant::now();
    assert_eq!(say(&mut s.client(), "work"), "bye work");
    between(began, 2400, 15000);
}

#[test]
fn a_longer_wait_can_be_asked_for() {
    for (word, before) in [("patient", None), ("chat", Some("true"))] {
        let mut s = Server::start(&["silence"]);
        let mut c = s.client();
        c.write_all(word.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(2300));
        assert_eq!(say(&mut c, "still here"), format!("bye {word}"));
        assert_eq!(s.line(), format!("heard {word}"));
        if let Some(b) = before {
            assert_eq!(s.line(), b);
        }
        assert_eq!(s.line(), "still here");
    }
}

/// A number below 0 is a mistake, and it doesn't take the limit away.
#[test]
fn a_mistake_is_not_for_ever() {
    let mut s = Server::start(&["silence"]);
    let began = Instant::now();
    assert_eq!(say(&mut s.client(), "mistake"), "bye mistake");
    between(began, 900, 8000);
    assert_eq!(s.line(), "heard mistake");
    assert_eq!(s.line(), "false");
    assert_eq!(s.line(), "gone");

    let out = Command::new(program().join("server"))
        .arg("mistake")
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let last = said.lines().last().unwrap();
    assert_eq!(
        last,
        "the limit connections is -1: give a number above 0, or 0 for no limit"
    );
}

/// Asking for something big and never reading it is silence too...
#[test]
fn a_client_that_takes_nothing_is_let_go() {
    let mut s = Server::start(&["silence"]);
    let mut c = s.client();
    c.write_all(b"big").unwrap();
    assert_eq!(s.line(), "heard big");
    let began = Instant::now();
    assert_eq!(s.line(), "sent false");
    between(began, 900, 8000);
}

/// ...and taking it slowly isn't.
#[test]
fn a_slow_client_gets_everything() {
    let mut s = Server::start(&["silence"]);
    let mut c = s.client();
    c.write_all(b"big").unwrap();
    let began = Instant::now();
    let (mut got, mut part) = (0, vec![0; 1_000_000]);
    loop {
        match c.read(&mut part).unwrap() {
            0 => break,
            n => got += n,
        }
        if began.elapsed() < Duration::from_millis(3000) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    assert_eq!(got, 30_000_000);
    between(began, 2900, 30000);
    assert_eq!(s.line(), "heard big");
    assert_eq!(s.line(), "sent true");
}

#[test]
fn one_visitor_has_only_so_many_places() {
    let s = Server::start(&["visitor"]);
    let mut held: Vec<_> = (0..3).map(|_| s.client()).collect();
    assert!(held.iter().all(waits));
    assert_eq!(rest(&mut s.client()), "", "a fourth one was let in");

    // One leaves, and another may come. A crash gives the place back as well.
    for word in ["hello", "crash", "crash", "crash", "crash", "hello"] {
        let mut c = held.pop().unwrap();
        let end = if word == "crash" {
            String::new()
        } else {
            format!("bye {word}")
        };
        assert_eq!(say(&mut c, word), end);
        std::thread::sleep(Duration::from_millis(150));
        held.push(s.client());
        assert!(held.iter().all(waits), "after {word}");
    }
}

/// A proxy brings everybody's connections from one private address.
#[test]
fn a_private_address_is_not_one_visitor() {
    let s = Server::start(&["usual"]);
    let held: Vec<_> = (0..130).map(|_| s.client()).collect();
    assert!(waits(&held[129]));
    assert_eq!(say(&mut s.client(), "hello"), "bye hello");
}

/// When every place is taken, the next client waits, and isn't sent away.
#[test]
fn a_full_server_lets_the_next_one_wait() {
    let mut s = Server::start(&["full"]);
    let mut held = [s.client(), s.client()];
    assert!(held.iter().all(waits));
    let mut third = s.client();
    third.write_all(b"third").unwrap();
    assert!(waits(&third));
    assert_eq!(say(&mut held[0], "hello"), "bye hello");
    assert_eq!(rest(&mut third), "bye third");

    // It ends when its listener closes; who is inside may go on.
    assert_eq!(say(&mut s.client(), "stop"), "bye stop");
    assert_eq!(say(&mut held[1], "last"), "bye last");
    let mut said = vec![s.line(), s.line(), s.line(), s.line(), s.line()];
    said.sort();
    assert_eq!(
        said,
        [
            "heard hello",
            "heard last",
            "heard stop",
            "heard third",
            "over"
        ]
    );
}

/// The process that serves is stopped, with a silent client inside: that one is
/// let go all the same, and then nothing of the server goes on.
#[test]
fn a_stopped_server_leaves_nothing_behind() {
    let mut s = Server::start(&["stopped"]);
    let mut c = s.client();
    let began = Instant::now();
    assert_eq!(s.line(), "stopped");
    assert_eq!(rest(&mut c), "bye nothing");
    between(began, 900, 8000);
    assert_eq!(s.line(), "heard nothing");
    for _ in 0..200 {
        if let Some(end) = s.child.try_wait().unwrap() {
            assert!(!end.success());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("something still runs");
}

/// More connections than the system allows: a quarter of the files stay free.
#[test]
fn some_files_stay_free() {
    let mut child = Command::new("sh")
        .args(["-c", "ulimit -n 64; exec \"$0\" usual"])
        .arg(program().join("server"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let port = line.trim().parse().unwrap();
    let mut s = Server {
        child,
        out,
        port,
        errors: PathBuf::new(),
    };
    let mut held: Vec<_> = (0..60).map(|_| s.client()).collect();
    assert!(waits(&held[47]));
    for c in held.iter_mut() {
        c.write_all(b"hello").unwrap();
    }
    // 48 are inside, and the rest get their turn.
    for c in held.iter_mut() {
        assert_eq!(rest(c), "bye hello");
    }
    assert_eq!(s.line(), "heard hello");
}

#[cfg(unix)]
#[test]
fn a_unix_socket_has_no_visitors_to_count() {
    use std::os::unix::net::UnixStream;
    let path = program().join("s");
    let _s = Server::start(&["unix", path.to_str().unwrap()]);
    let mut held: Vec<_> = (0..4)
        .map(|_| UnixStream::connect(&path).unwrap())
        .collect();
    for c in held.iter_mut() {
        c.write_all(b"hello").unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        assert_eq!(said, "bye hello");
    }
}

#[test]
fn serving_on_a_port() {
    let port = free_port().to_string();
    let s = Server::start(&["port", &port]);
    assert_eq!(rest(&mut s.client()), "hello");
}

#[test]
fn the_same_over_tls() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let mut s = Server::start(&["tls", dir]);
    let client = |port: u16, word: &str| {
        let out = Command::new(program().join("server"))
            .args(["tls_client", dir, &port.to_string(), word])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };

    // One that never begins the handshake.
    let began = Instant::now();
    assert_eq!(rest(&mut s.client()), "");
    between(began, 900, 8000);
    assert_eq!(s.line(), "heard nothing");

    // One that says nothing after it.
    let began = Instant::now();
    client(s.port, "silent");
    between(began, 900, 8000);
    assert_eq!(s.line(), "heard nothing");

    assert_eq!(client(s.port, "hello"), "bye hello");
    assert_eq!(s.line(), "heard hello");

    assert_eq!(client(s.port, "chat"), "bye chat");
    assert_eq!(s.line(), "heard chat");
    assert_eq!(s.line(), "true");
    assert_eq!(s.line(), "still here");

    let port = free_port();
    let s = Server::start(&["tls_port", dir, &port.to_string()]);
    drop(s.client());
    assert_eq!(client(port, "hi"), "hello");
}

/// One request, on a connection that stays open.
fn ask(c: &mut TcpStream) -> String {
    c.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let mut all = Vec::new();
    let mut part = [0; 1000];
    while !all.ends_with(b"ok") {
        match c.read(&mut part) {
            Ok(n) if n > 0 => all.extend_from_slice(&part[..n]),
            _ => break,
        }
    }
    String::from_utf8(all).unwrap()
}

#[test]
fn a_web_server_has_places_too() {
    let port = free_port().to_string();
    let s = Server::start(&["web", &port]);
    let mut held: Vec<_> = (0..3).map(|_| s.client()).collect();
    for c in held.iter_mut() {
        assert!(ask(c).starts_with("HTTP/1.1 200"));
    }
    assert_eq!(rest(&mut s.client()), "", "a fourth one was let in");
    held.pop().unwrap().shutdown(Shutdown::Both).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(ask(&mut s.client()).starts_with("HTTP/1.1 200"));

    // A full one: a connection that waits for its next request leaves for the third,
    // or its time ends (tests/full_server.rs has the others who give way).
    let port = free_port().to_string();
    let s = Server::start(&["web_full", &port]);
    let mut held = [s.client(), s.client()];
    for c in held.iter_mut() {
        assert!(ask(c).starts_with("HTTP/1.1 200"));
    }
    let began = Instant::now();
    assert!(ask(&mut s.client()).starts_with("HTTP/1.1 200"));
    between(began, 0, 8000);
}

/// Like a client on a slow line: its system confirms what came little by little. With a
/// large buffer, a program that reads slowly confirms a megabyte at a time.
fn small_steps(c: &TcpStream, bytes: i32) {
    extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, size: u32) -> i32;
    }
    let (level, name) = if cfg!(target_os = "macos") {
        (0xffff, 0x1002)
    } else {
        (1, 8)
    };
    let fd = std::os::fd::AsRawFd::as_raw_fd(c);
    assert_eq!(unsafe { setsockopt(fd, level, name, &bytes, 4) }, 0); // SO_RCVBUF
}

/// Reads an answer of 30 MB, at most 300 KB a second for the first nine seconds: did
/// the server end it before its end? Linux tells a server that there's room again only
/// after about a megabyte left, which is longer here than the 3 seconds of its client's
/// limit. A machine that is busy with other tests may pause a client for a second.
fn cut_while_taking(c: &mut TcpStream) -> bool {
    small_steps(c, 65_536);
    let began = Instant::now();
    let (mut got, mut part) = (0, vec![0; 30_000]);
    while let Ok(n @ 1..) = c.read(&mut part) {
        got += n;
        if began.elapsed() < Duration::from_secs(9) {
            std::thread::sleep(Duration::from_millis(100));
        } else if part.len() == 30_000 {
            part = vec![0; 1_000_000]; // the rest, fast
            small_steps(c, 1_000_000);
        }
    }
    got < 30_000_000
}

/// A client that always takes a little isn't silent, and could hold its place and
/// its answer for hours: it must take `slowest` bytes a second.
#[test]
fn a_client_that_takes_too_little_is_let_go() {
    for (slowest, seconds, sent) in [
        ("50000000", "1", "sent false"),
        ("10000", "3", ""),
        ("0", "3", ""),
    ] {
        let mut s = Server::start(&["speed", slowest, seconds]);
        let mut c = s.client();
        c.write_all(b"big").unwrap();
        assert_eq!(s.line(), "heard big");
        let began = Instant::now();
        if sent.is_empty() {
            assert!(
                !cut_while_taking(&mut c),
                "it was fast enough for {slowest}"
            );
            continue;
        }
        let cut = std::thread::spawn(move || cut_while_taking(&mut c));
        assert_eq!(s.line(), sent);
        between(began, 900, 8000);
        assert!(cut.join().unwrap()); // once it has read what was on its way
    }
}

/// Whoever is still taking the last answer isn't silent, though the server has given it
/// all to the system and waits for the next question.
#[test]
fn a_client_that_still_takes_its_answer_is_not_silent() {
    let mut s = Server::start(&["speed", "10000", "3"]);
    let mut c = s.client();
    small_steps(&c, 65_536);
    c.write_all(b"page").unwrap();
    assert_eq!(s.line(), "heard page");
    let (began, mut asked, mut got, mut part) = (Instant::now(), false, 0, vec![0; 30_000]);
    while got < 2_000_000 {
        let n = c.read(&mut part).unwrap();
        assert!(n > 0, "cut after {got} bytes");
        got += n;
        std::thread::sleep(Duration::from_millis(100));
        if !asked && began.elapsed() > Duration::from_secs(5) {
            c.write_all(b"more").unwrap();
            asked = true;
        }
    }
    assert_eq!(s.line(), "sent true");
    assert_eq!(s.line(), "more");
}

/// The same for the answers of a web server, and for the bodies it's sent.
#[test]
fn a_web_client_has_a_least_speed() {
    let get = "GET /big HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
    let sized = "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\nContent-Length: 20\r\n\r\n";
    let chunked =
        "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n14\r\n";
    // Twenty letters, five a second: longer than the 3 seconds of an honest client.
    let drip = |c: &mut TcpStream, head: &str, end: &str| {
        c.write_all(head.as_bytes()).unwrap();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(200));
            if c.write_all(b"a").is_err() {
                break; // the server has gone
            }
        }
        let _ = c.write_all(end.as_bytes());
        let mut said = [0; 12];
        let _ = c.read_exact(&mut said);
        String::from_utf8_lossy(&said).into_owned()
    };
    for (slowest, seconds, answer) in [
        ("50000000", "1", "HTTP/1.1 408"),
        ("1", "3", "HTTP/1.1 200"),
        ("0", "3", "HTTP/1.1 200"),
    ] {
        let port = free_port().to_string();
        let s = Server::start(&["web_speed", &port, slowest, seconds]);
        std::thread::scope(|t| {
            t.spawn(|| assert_eq!(drip(&mut s.client(), sized, ""), answer));
            t.spawn(|| assert_eq!(drip(&mut s.client(), chunked, "\r\n0\r\n\r\n"), answer));
            t.spawn(|| {
                let mut c = s.client();
                c.write_all(get.as_bytes()).unwrap();
                assert_eq!(cut_while_taking(&mut c), slowest == "50000000");
            });
        });
    }
}

/// Each body has a most, and all of them together too: else some connections with half
/// an upload each fill the server's memory.
#[test]
fn uploads_together_have_a_limit() {
    let head = "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n";
    let sized = format!("{head}Content-Length: 1600000\r\n\r\n");
    let chunked = format!("{head}Transfer-Encoding: chunked\r\n\r\n186a00\r\n");
    let most = vec![b'a'; 1_500_000];
    let end = vec![b'a'; 100_000];
    // Sends most of an upload, and waits until the server has it.
    let begin = |s: &Server, head: &str| {
        let mut c = s.client();
        c.write_all(head.as_bytes()).unwrap();
        let _ = c.write_all(&most); // refused, it may be cut
        std::thread::sleep(Duration::from_millis(300));
        c
    };
    let refused = |mut c: TcpStream| {
        let said = rest(&mut c);
        assert!(said.starts_with("HTTP/1.1 503"), "{said}");
        let wait = said.split("Retry-After: ").nth(1).unwrap().as_bytes()[0];
        assert!((b'1'..=b'5').contains(&wait), "{said}");
    };
    // They count twice until they're put together. For everybody together, and for one visitor, who gets a quarter (or one body).
    for (kept, whose) in [("7000000", "all"), ("14000000", "each")] {
        let port = free_port().to_string();
        let s = Server::start(&["web_kept", &port, kept, whose]);
        let mut held = vec![begin(&s, &sized)];
        if whose == "all" {
            held.push(begin(&s, &chunked));
        }
        refused(begin(&s, &sized));
        refused(begin(&s, &chunked));

        // One that ends gives its room back, and so does one that is cut.
        let mut first = held.remove(0);
        first.write_all(&end).unwrap();
        assert!(rest(&mut first).ends_with("got 1600000"));
        drop(begin(&s, &sized));
        std::thread::sleep(Duration::from_millis(300));
        let mut again = begin(&s, &chunked);
        again.write_all(&end).unwrap();
        again.write_all(b"\r\n0\r\n\r\n").unwrap();
        assert!(rest(&mut again).ends_with("got 1600000"));
    }

    // 0 is any number.
    let port = free_port().to_string();
    let s = Server::start(&["web_kept", &port, "0", "each"]);
    let held: Vec<_> = (0..5).map(|_| begin(&s, &sized)).collect();
    for mut c in held {
        c.write_all(&end).unwrap();
        assert!(rest(&mut c).ends_with("got 1600000"));
    }
}

/// Answers that nobody reads stay in memory: all of them together have a limit, and
/// so do one visitor's. Who finds no room gets a 503, not half an answer.
#[test]
fn unread_answers_together_have_a_limit() {
    // Asks for `path`, reads only the first line, and leaves the rest.
    let ask = |s: &Server, path: &str| {
        let mut c = s.client();
        small_steps(&c, 4096);
        write!(c, "GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let mut line = [0; 12];
        c.read_exact(&mut line).unwrap();
        (c, String::from_utf8(line.to_vec()).unwrap())
    };
    for (unread, whose) in [("20000000", "all"), ("80000000", "each")] {
        let port = free_port().to_string();
        let s = Server::start(&["web_unread", &port, unread, whose]);
        let (first, said) = ask(&s, "/big");
        assert_eq!(said, "HTTP/1.1 200");
        let (mut second, said) = ask(&s, "/big");
        assert_eq!(said, "HTTP/1.1 503", "{whose}");

        // That connection goes on, and so does everything that takes no memory: a
        // small answer, a head, and a page that the program keeps anyway.
        write!(second, "GET /small HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        write!(
            second,
            "HEAD /big HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let said = rest(&mut second);
        assert!(said.contains("\r\n\r\nsmall"), "{said}");
        assert!(said.contains("Content-Length: 12000000\r\n"), "{said}");
        let pages: Vec<_> = (0..5).map(|_| ask(&s, "/page")).collect();
        assert!(pages.iter().all(|(_, said)| said == "HTTP/1.1 200"));

        // Who leaves gives the room back.
        drop(first);
        std::thread::sleep(Duration::from_millis(300));
        let (mut again, said) = ask(&s, "/big");
        assert_eq!(said, "HTTP/1.1 200", "{whose}");
        small_steps(&again, 1_000_000);
        let mut all = vec![0; 12_000_000];
        again.read_exact(&mut all).unwrap();
        assert!(all.ends_with(b"xxxx"));
    }
}

/// While there's no room for uploads, one that only drips gives its room back at once: at
/// 500 bytes a second, one of 16 MB could keep it for hours.
#[test]
fn a_slow_upload_gives_way_when_there_is_no_room() {
    let head = "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\nContent-Length: 1900000\r\n\r\n";
    let port = free_port().to_string();
    let s = Server::start(&["web_tight", &port]);
    let mut slow = s.client();
    slow.write_all(head.as_bytes()).unwrap();
    slow.write_all(&vec![b'a'; 1_500_000]).unwrap();
    // 4 KB a second is enough, for longer than two of its limits.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(250));
        let went = slow.write_all(&[b'a'; 1000]).is_ok() && waits_now(&slow);
        assert!(went, "let go while there was room");
    }

    // Somebody needs the room, and gets it. The slow one hears that there's none left,
    // and when to come back.
    let mut other = s.client();
    other.write_all(head.as_bytes()).unwrap();
    other.write_all(&vec![b'a'; 1_900_000]).unwrap();
    assert!(rest(&mut other).ends_with("got 1900000"));
    let said = rest(&mut slow);
    assert!(
        said.starts_with("HTTP/1.1 503") && said.contains("Retry-After: "),
        "{said}"
    );
    assert!(s.said().contains("no room for more uploads"));
}

/// Sends `size` bytes: `first` at once, and then `each` a second. The answer's first
/// line, or "" when the server says nothing more.
fn upload(s: &Server, size: usize, first: usize, each: usize) -> String {
    upload_to(s.client(), size, first, each)
}

fn upload_to(mut c: TcpStream, size: usize, first: usize, each: usize) -> String {
    let head = "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n";
    write!(c, "{head}Content-Length: {size}\r\n\r\n").unwrap();
    let mut went = first;
    let mut ok = c.write_all(&vec![b'a'; first]).is_ok();
    while ok && went < size && waits_now(&c) {
        std::thread::sleep(Duration::from_millis(200));
        let part = (each / 5).min(size - went);
        ok = c.write_all(&vec![b'a'; part]).is_ok();
        went += part;
    }
    let mut said = Vec::new();
    let _ = c.read_to_end(&mut said);
    let said = String::from_utf8_lossy(&said).to_string();
    said.lines().next().unwrap_or("").to_string()
}

/// Asks for `path` and takes `each` bytes a second of it, until it's `over`: whether all of it came, and
/// the first line of what came.
fn download(s: &Server, path: &str, each: usize, over: &AtomicBool) -> (bool, String) {
    let mut c = s.client();
    small_steps(&c, 16_384);
    let asked = write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
    );
    let (mut said, mut part) = (Vec::new(), vec![0; each / 10]);
    while asked.is_ok() && !over.load(Relaxed) {
        match c.read(&mut part) {
            Ok(n @ 1..) => said.extend_from_slice(&part[..n]),
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let text = String::from_utf8_lossy(&said).to_string();
    (
        text.ends_with("the end"),
        text.lines().next().unwrap_or("").to_string(),
    )
}

/// Asks for the big page on a fast line: whether all of it came, and the first line.
fn whole_page(s: &Server) -> (bool, String) {
    let mut c = s.client();
    let _ = write!(
        c,
        "GET /big HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
    );
    let mut said = Vec::new();
    let _ = c.read_to_end(&mut said);
    let text = String::from_utf8_lossy(&said).to_string();
    let first = text.lines().next().unwrap_or("").to_string();
    (text.ends_with("the end"), first)
}

/// Runs `attack` in several threads, again and again, and after three seconds `honest` in
/// others, one after the other begun. What the honest ones got.
fn under_attack<T: Send>(
    attackers: usize,
    attack: impl Fn(&AtomicBool) + Sync,
    honest: usize,
    work: impl Fn() -> T + Sync,
) -> Vec<T> {
    let over = AtomicBool::new(false);
    std::thread::scope(|t| {
        for _ in 0..attackers {
            t.spawn(|| {
                while !over.load(Relaxed) {
                    attack(&over);
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        std::thread::sleep(Duration::from_secs(3));
        let all: Vec<_> = (0..honest)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(300));
                t.spawn(&work)
            })
            .collect();
        let got = all.into_iter().map(|h| h.join().unwrap()).collect();
        over.store(true, Relaxed);
        got
    })
}

/// The attack: a few clients keep all the room for uploads full. Each sends `first` bytes
/// at once and goes on a little faster than what counts as slow (32 KB a second), and
/// comes back as soon as it's refused. Phones on a slow line found no room, or were too
/// slow themselves, or an attacker's next upload pushed them out.
fn phones_get_through(attackers: usize, first: usize) {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |_: &AtomicBool| {
        upload(&s, 1_900_000, first, 40_000);
    };
    let got = under_attack(attackers, attack, 16, || upload(&s, 150_000, 0, 15_000));
    assert_eq!(got, ["HTTP/1.1 200 OK"; 16]);
    assert!(
        s.said().contains("no room for more uploads"),
        "it wasn't full"
    );
}

#[test]
fn honest_phones_upload_while_somebody_fills_the_server() {
    phones_get_through(10, 1_400_000);
}

#[test]
fn honest_phones_upload_while_many_fill_the_server() {
    phones_get_through(18, 600_000);
}

/// The same with answers: a few clients ask for big ones and take them slowly.
#[test]
fn honest_visitors_get_pages_while_somebody_fills_the_server() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |over: &AtomicBool| {
        download(&s, "/big", 60_000, over);
    };
    let got = under_attack(12, attack, 10, || {
        download(&s, "/page", 40_000, &AtomicBool::new(false))
    });
    assert_eq!(got, vec![(true, "HTTP/1.1 200 OK".to_string()); 10]);
    assert!(
        s.said().contains("no room for more answers"),
        "it wasn't full"
    );
}

/// The attack: hang up before the server can know how fast one is (that takes about a
/// second), and come back at once. Whoever is always new was never asked to give way.
#[test]
fn honest_phones_upload_while_somebody_keeps_coming_back() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |_: &AtomicBool| {
        let mut c = s.client();
        let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1900000\r\n\r\n";
        let _ = write!(c, "{head}");
        let _ = c.write_all(&vec![b'a'; 1_400_000]);
        std::thread::sleep(Duration::from_millis(400));
    };
    let got = under_attack(12, attack, 16, || upload(&s, 150_000, 0, 15_000));
    assert_eq!(got, ["HTTP/1.1 200 OK"; 16]);
    assert!(
        s.said().contains("no room for more uploads"),
        "it wasn't full"
    );
}

/// The same with answers, which costs an attacker nearly nothing: ask for the biggest
/// page, take none of it, hang up and ask again.
#[test]
fn honest_visitors_get_pages_while_somebody_keeps_asking() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |_: &AtomicBool| {
        let mut c = s.client();
        let _ = write!(c, "GET /big HTTP/1.1\r\nHost: a\r\n\r\n");
        std::thread::sleep(Duration::from_millis(400));
    };
    let over = AtomicBool::new(false);
    let got = under_attack(16, attack, 16, || download(&s, "/page", 100_000, &over));
    assert_eq!(got, vec![(true, "HTTP/1.1 200 OK".to_string()); 16]);
    assert!(
        s.said().contains("no room for more answers"),
        "it wasn't full"
    );
}

/// The same, and the honest ones want that very page: they need as much room as whoever
/// keeps asking, so nobody had to give way to them. All come from one address, so for a
/// quarter of a second after a burst the newest look all the same, and some are refused.
/// But whoever asks again gets it.
#[test]
fn honest_visitors_get_the_page_that_somebody_keeps_asking_for() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |_: &AtomicBool| {
        let mut c = s.client();
        let _ = write!(c, "GET /big HTTP/1.1\r\nHost: a\r\n\r\n");
        std::thread::sleep(Duration::from_millis(900));
    };
    let got = under_attack(14, attack, 16, || {
        for _ in 0..2 {
            let got = whole_page(&s);
            if got.0 {
                return got;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        whole_page(&s)
    });
    assert_eq!(got, vec![(true, "HTTP/1.1 200 OK".to_string()); 16]);
}

/// Uploads that don't say how big they'll be looked small while they were: each ended one
/// that had begun just before it, and would have been over in a moment.
#[test]
fn chunked_uploads_do_not_end_those_that_just_began() {
    let port = free_port().to_string();
    let s = Server::start(&["web_kept", &port, "12860000", "all"]);
    let begin = || {
        let mut c = s.client();
        let head = "POST / HTTP/1.1\r\nHost: a\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n186a00\r\n";
        let _ = c.write_all(head.as_bytes());
        let _ = c.write_all(&vec![b'a'; 1_599_000]);
        c
    };
    let first: Vec<_> = (0..4).map(|_| begin()).collect(); // they fill the room
    std::thread::sleep(Duration::from_millis(100));
    let next: Vec<_> = (0..8).map(|_| begin()).collect();
    std::thread::sleep(Duration::from_millis(50));
    for mut c in first {
        let _ = c.write_all(&[b'a'; 1000]);
        let _ = c.write_all(b"\r\n0\r\n\r\n");
        assert!(rest(&mut c).ends_with("got 1600000"));
    }
    drop(next);
}

/// A connection that comes from `from`, another address of this computer: all of 127.x.x.x
/// is, on Linux.
#[cfg(target_os = "linux")]
fn client_from(from: [u8; 4], port: u16) -> TcpStream {
    use std::os::fd::FromRawFd;
    #[repr(C)]
    struct Address {
        family: u16,
        port: u16,
        ip: [u8; 4],
        rest: [u8; 8],
    }
    extern "C" {
        fn socket(family: i32, kind: i32, protocol: i32) -> i32;
        fn bind(fd: i32, a: *const Address, len: u32) -> i32;
        fn connect(fd: i32, a: *const Address, len: u32) -> i32;
    }
    let at = |ip: [u8; 4], port: u16| Address {
        family: 2,
        port: port.to_be(),
        ip,
        rest: [0; 8],
    };
    unsafe {
        let fd = socket(2, 1, 0);
        assert!(fd >= 0 && bind(fd, &at(from, 0), 16) == 0);
        assert_eq!(connect(fd, &at([127, 0, 0, 1], port), 16), 0);
        TcpStream::from_raw_fd(fd)
    }
}

/// The same attack, faster, from eight addresses that each stay under what one may have.
/// Who holds nothing yet finds room before who holds a page already.
#[cfg(target_os = "linux")]
#[test]
fn honest_visitors_get_the_page_that_many_addresses_keep_asking_for() {
    let port = free_port().to_string();
    let s = Server::start(&["web_pages", &port]);
    // It listens from here on: `client_from` asks only once.
    drop(s.client());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let attack = |_: &AtomicBool| {
        let from = [127, 0, 0, 10 + (next.fetch_add(1, Relaxed) % 8) as u8];
        let mut c = client_from(from, s.port);
        let _ = write!(c, "GET /big HTTP/1.1\r\nHost: a\r\n\r\n");
        std::thread::sleep(Duration::from_millis(900));
    };
    let got = under_attack(32, attack, 16, || whole_page(&s));
    assert_eq!(got, vec![(true, "HTTP/1.1 200 OK".to_string()); 16]);
    assert!(
        s.said().contains("no room for more answers"),
        "it wasn't full"
    );
}

/// The attack: many that hold little each, and never so much that they'd need ten seconds
/// for it. None was asked to give way, and together they have all the room. But they're one
/// visitor's.
#[test]
fn honest_phones_upload_while_many_hold_a_little() {
    let port = free_port().to_string();
    let s = Server::start(&["web_shared", &port]);
    let attack = |_: &AtomicBool| {
        upload_to(s.client_of("::1"), 400_000, 300_000, 33_000);
    };
    let got = under_attack(40, attack, 10, || upload(&s, 150_000, 0, 15_000));
    assert_eq!(got, ["HTTP/1.1 200 OK"; 10]);
    assert!(
        s.said().contains("no room for more uploads"),
        "it wasn't full"
    );
}

/// The attack: one quick burst, and then next to nothing. It looked fast for as long as
/// the burst counted in its speed.
#[test]
fn honest_phones_upload_while_somebody_sends_bursts() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    let attack = |_: &AtomicBool| {
        let mut c = s.client();
        let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1900000\r\n\r\n";
        let _ = write!(c, "{head}");
        let _ = c.write_all(&[b'a'; 1000]);
        std::thread::sleep(Duration::from_millis(700));
        let _ = c.write_all(&vec![b'a'; 1_000_000]);
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(100));
            if c.write_all(&[b'a'; 60]).is_err() || !waits_now(&c) {
                break;
            }
        }
    };
    let got = under_attack(12, attack, 16, || upload(&s, 150_000, 0, 15_000));
    assert_eq!(got, ["HTTP/1.1 200 OK"; 16]);
}

/// No attack, only more big uploads than there's room for, and none of them fast. The next
/// one doesn't end one that is well on its way: else, as long as new ones keep coming,
/// none would ever arrive.
#[test]
fn big_uploads_do_not_end_each_other() {
    let port = free_port().to_string();
    let s = Server::start(&["web_attacked", &port]);
    // Each takes about 11 seconds, and there's room for four of them.
    let got: Vec<String> = std::thread::scope(|t| {
        let all: Vec<_> = (0..50)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(400));
                t.spawn(|| upload(&s, 1_900_000, 1_000_000, 80_000))
            })
            .collect();
        all.into_iter().map(|h| h.join().unwrap()).collect()
    });
    // Those that came last have nobody after them. Of the others, 3 to 7 arrive (which ones
    // is chance: each takes the room that another left), and none at all when a fast one
    // gives way to anybody.
    let arrived = got[..40].iter().filter(|l| l.contains("200")).count();
    println!("{arrived} of the first 40 arrived: {got:?}");
    assert!(arrived >= 1, "none arrived: {got:?}");
}

/// Is it open, with nothing to read this moment?
fn waits_now(c: &TcpStream) -> bool {
    c.set_nonblocking(true).unwrap();
    let nothing =
        matches!((&*c).peek(&mut [0]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
    c.set_nonblocking(false).unwrap();
    nothing
}

/// A handshake has the time of one silence in all: a letter now and then doesn't
/// give it more.
#[test]
fn a_handshake_that_drips_is_let_go() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let s = Server::start(&["tls", dir]);
    let mut c = s.client();
    let began = Instant::now();
    // The beginning of a hello of 512 bytes, which never comes whole.
    let hello = [&[22, 3, 1, 2, 0, 1, 0, 1, 252, 3, 3][..], &[7; 60]].concat();
    for b in hello {
        if c.write_all(&[b]).is_err() || began.elapsed() > Duration::from_secs(8) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        c.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        match c.read(&mut [0; 100]) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(_) => {}
        }
    }
    between(began, 900, 6000);
}

/// Some IPv6 customers have 65,536 of the networks that count as one visitor: all
/// of them together have the places of four. (The addresses are made up here, as
/// a test can't come from so many.)
#[test]
fn a_big_ipv6_network_has_four_visitors_places() {
    let c = r#"
#include "doors.c"
#include <stdio.h>
static unsigned char peer[16];
int peer_of(int fd, struct sockaddr *a, socklen_t *n) {
    (void)fd;
    struct sockaddr_in6 *v6 = (struct sockaddr_in6 *)a;
    memset(v6, 0, sizeof *v6);
    v6->sin6_family = AF_INET6;
    memcpy(&v6->sin6_addr, peer, 16);
    *n = sizeof *v6;
    return 0;
}
int64_t bx_fd_hold(int64_t h) { return h; }
void bx_fd_let(void) {}
int bx_simnet_is(int64_t fd) { (void)fd; return 0; }
int bx_sim_on(void) { return 0; }
int64_t bx_time_now_ms(void) { return 1; }
int64_t bx_http_most(int64_t what, int64_t set) { (void)what; return set; }
uint64_t bx_hash_key(int refs, int64_t key) { (void)refs; return (uint64_t)key * 0x9e3779b97f4a7c15u >> 40; }
_Noreturn void bx_fatal(const char *why) { puts(why); exit(1); }
static void *seen[100000];
int bx_fd_inside(int64_t fd, void *door, void *visitor, void *network, int64_t patience, int64_t slowest) {
    (void)door; (void)network; (void)patience; (void)slowest;
    seen[fd] = visitor;
    return 1;
}
// `n` connections from each of `nets` networks of one site: how many come in.
static int come(Door *d, int site, int nets, int n) {
    static const unsigned char base[4] = {0x20, 0x01, 0x0d, 0xb8};
    int in = 0;
    for (int i = 0; i < nets; i++)
        for (int k = 0; k < n; k++) {
            memcpy(peer, base, 4);
            peer[4] = (unsigned char)(site >> 8), peer[5] = (unsigned char)site;
            peer[6] = (unsigned char)(i >> 8), peer[7] = (unsigned char)i, peer[15] = (unsigned char)k;
            static int fd;
            if (bx_door_in((int64_t)(uintptr_t)d, ++fd)) in++;
        }
    return in;
}
int main(void) {
    Door *d = (Door *)(uintptr_t)bx_door_new(200, 10, 1000, 0, 500);
    printf("one network %d\n", come(d, 1, 1, 30));
    printf("the whole site %d\n", come(d, 1, 500, 1));
    printf("another site %d\n", come(d, 2, 1, 30));
    for (int i = 1; i <= 530 + 30; i++)
        if (seen[i]) bx_door_left(d, seen[i]);
    printf("left: %lld inside, %zu visitors\n", (long long)d->inside, d->visitors);
    printf("again %d\n", come(d, 1, 500, 1));
    d = (Door *)(uintptr_t)bx_door_new(200, -1, 1000, 0, 500);
    printf("a quarter each %d\n", come(d, 3, 500, 1));
    d = (Door *)(uintptr_t)bx_door_new(200, 150, 1000, 0, 500);
    printf("many each %d\n", come(d, 4, 500, 1));
}
"#;
    let dir = program();
    fs::write(dir.join("doors_test.c"), c).unwrap();
    let out = Command::new("cc")
        .current_dir(dir)
        .args([
            "-Dgetpeername=peer_of",
            "-o",
            "doors_test",
            "doors_test.c",
            "-pthread",
            "-I",
        ])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/runtime"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{said}");
    let out = Command::new(dir.join("doors_test")).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        said,
        "one network 10\nthe whole site 30\nanother site 10\nleft: 0 inside, 0 visitors\nagain 40\n\
         a quarter each 100\nmany each 150\n"
    );
}

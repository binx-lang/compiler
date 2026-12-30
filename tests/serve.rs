//! `net.serve`, `tls.serve` and `http.serve` keep strangers from taking every
//! place: the limits of `net.Limits` and `http.Limits`, seen from outside.

mod ports;

use ports::free_port;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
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
}

impl Server {
    fn start(args: &[&str]) -> Server {
        let mut child = Command::new(program().join("server"))
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Server {
            child,
            out,
            port: 0,
        };
        s.port = s.line().parse().unwrap();
        s
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        line.trim_end().to_string()
    }

    /// A connection, once the server is there.
    fn client(&self) -> TcpStream {
        for _ in 0..200 {
            if let Ok(c) = TcpStream::connect(("127.0.0.1", self.port)) {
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
    let mut s = Server { child, out, port };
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

    // A full one: the third waits until an idle connection ends.
    let port = free_port().to_string();
    let s = Server::start(&["web_full", &port]);
    let mut held = [s.client(), s.client()];
    for c in held.iter_mut() {
        assert!(ask(c).starts_with("HTTP/1.1 200"));
    }
    let began = Instant::now();
    assert!(ask(&mut s.client()).starts_with("HTTP/1.1 200"));
    between(began, 500, 8000);
}

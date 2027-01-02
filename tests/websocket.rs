//! WebSockets (std/websocket.bx, runtime/websocket.c): BinX's client against
//! its own server, raw frames as no good client would send them, servers
//! that answer wrongly, TLS, a proxy, and connections that go quiet.
//!
//! The Autobahn suite, every other implementation's test, is run by hand:
//! ci/autobahn.sh.

mod ports;
use ports::free_port;

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-ws-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Runs `binx test` on this program's tests; they must all pass.
fn check(name: &str, src: &str) {
    let dir = temp(name);
    fs::write(dir.join("ws_test.bx"), src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        // Longer than the usual 10 s: some of these do slow work on
        // purpose, and an emulated processor makes it slower still.
        .args(["test", "--timeout", "120", "ws_test.bx"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// What every program here starts with: an echo server.
const START: &str = r#"import crypto
import http
import net
import process
import time
import websocket

fn echo(ws: websocket.Socket) -> ! {
  while true {
    match ws.receive()? {
      some(m) -> ws.send_message(m)
      none -> return
    }
  }
}

fn listen(port: Int, route: fn(http.Request) -> http.Response) -> ! {
  match net.listen(port) {
    some(l) -> {
      spawn http.serve_on(l, 0, route, http.Immediate, http.start_plain)
    }
    none -> return Unavailable("port {port} is taken")
  }
}

fn long(n: Int) -> String {
  var parts: List[String] = []
  for i in 0..n {
    parts.push("Montreal {i} ")
  }
  parts.join("")
}

fn round(ws: websocket.Socket, text: String) -> ! {
  ws.send(text)
  let back = ws.receive_text()
  assert_eq(back ?? "closed", text)
}
"#;

fn program(tests: &str) -> String {
    let mut src = format!("{START}\n{tests}");
    // Only what the program uses may be imported.
    for m in ["crypto", "process", "time"] {
        if !src.contains(&format!("{m}.")) {
            src = src.replace(&format!("import {m}\n"), "");
        }
    }
    src
}

#[test]
fn messages_of_every_size() {
    let port = free_port();
    check(
        "sizes",
        &program(
            &r#"
fn route(req: http.Request) -> http.Response {
  websocket.accept_with(req, websocket.Options(compress: true, protocols: ["b", "a"]), echo)
}

fn test_sizes_and_kinds() -> ! {
  listen(PORT, route)
  for zip in [false, true] {
    let o = websocket.Options(compress: zip, protocols: ["a", "b"])
    let ws = websocket.connect_with("ws://localhost:PORT/", o, http.request())
    assert_eq(ws.zips, zip)
    assert_eq(ws.protocol, "b")
    for t in ["", "é", long(9), long(10), long(300), long(6000)] {
      round(ws, t)
    }
    ws.send_bytes("abc".to_bytes())
    match ws.receive()? {
      some(m) -> match m {
        Binary(b) -> assert_eq(b.hex(), "616263")
        Text(_) -> assert(false)
      }
      none -> assert(false)
    }
    ws.send_json({"city": "Laval"})
    let sent = ws.receive_text()
    assert_eq(sent ?? "", "\{\"city\":\"Laval\"\}")
    assert(ws.is_open())
    ws.close()
    assert(not ws.is_open())
    assert(not ws.send("late")?)
    let after = ws.receive_text()
    assert_eq(after ?? "gone", "gone")
  }
}
"#
            .replace("PORT", &port.to_string()),
        ),
    );
}

#[test]
fn many_processes_and_connections() {
    let port = free_port();
    check(
        "many",
        &program(
            &r#"
fn route(req: http.Request) -> http.Response {
  websocket.accept(req, echo)
}

fn say(ws: websocket.Socket, text: String, done: Channel[Bool]) -> ! {
  for _i in 0..50 {
    ws.send(text)
  }
  done.send(true)
}

// Ten processes send on one connection: every message arrives whole.
fn test_many_senders() -> ! {
  listen(PORT, route)
  let ws = websocket.connect("ws://localhost:PORT/")
  let done: Channel[Bool] = channel()
  var texts: List[String] = []
  for i in 0..10 {
    texts.push("{i}:" + long(i * 200))
  }
  for t in texts {
    spawn say(ws, t, done)
  }
  for _i in 0..500 {
    let got = ws.receive_text()
    assert(texts.contains(got ?? "closed"))
  }
  ws.close()
}

fn test_one_text_to_everybody() -> ! {
  listen(NEXT, fn(req) => websocket.accept_with(req, websocket.Options(compress: true), fn(ws) => room(ws)))
  let a = websocket.connect("ws://localhost:NEXT/")
  let b = websocket.connect_with("ws://localhost:NEXT/", websocket.Options(compress: true), http.request())
  let c = websocket.connect("ws://localhost:NEXT/")
  // A client may do it as well.
  c.close()
  assert_eq(websocket.send_to_all([a, b, c], "bonjour à tous, de Montréal à Québec").len(), 2)
  for ws in [a, b] {
    let got = ws.receive_text()
    assert_eq(got ?? "closed", "bonjour à tous, de Montréal à Québec")
  }
}

// The server's side of it: the text goes back through send_to_all.
fn room(ws: websocket.Socket) -> ! {
  let first = ws.receive_text()
  let open = websocket.send_to_all([ws, ws], first ?? "")
  assert_eq(open.len(), 2)
}
"#
            .replace("PORT", &port.to_string())
            .replace("NEXT", &(port + 1).to_string()),
        ),
    );
}

#[test]
fn requests_that_are_refused() {
    let port = free_port();
    check(
        "refused",
        &program(
            &r#"
fn failing(ws: websocket.Socket) -> ! {
  let _ = ws.receive()
  return Invalid("a private reason")
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/echo" -> websocket.accept_with(req, websocket.Options(max_message: 1000, origins: ["https://ok.example"]), echo)
    "/any" -> websocket.accept_with(req, websocket.Options(origins: ["*"]), echo)
    "/fail" -> websocket.accept(req, failing)
    "/page" -> http.text("a page")
    "/private" -> http.text("no").status(401)
    _ -> http.text("no").status(404)
  }
}

fn kind(path: String, headers: Map[String, String]) -> String {
  let ws = websocket.connect_with("ws://localhost:PORT" + path, websocket.Options(), http.request().with_headers(headers)) catch e {
    return e.message
  }
  round(ws, "ok") catch e {
    return e.message
  }
  ws.close()
  "connected"
}

fn test_answers() -> ! {
  listen(PORT, route)
  assert_eq(kind("/echo", {"Origin": "https://ok.example"}), "connected")
  assert_eq(kind("/echo", {"Origin": "http://localhost:PORT"}), "connected")
  assert_eq(kind("/any", {"Origin": "https://bad.example"}), "connected")
  assert(kind("/echo", {"Origin": "https://bad.example"}) != "connected")
  assert(kind("/page", {"X": "1"}).contains("answered 200, not 101"))
  let _ = websocket.connect("ws://localhost:PORT/private") catch Unauthorized {
    let _ = websocket.connect("http://localhost:PORT/echo") catch Invalid {
      return
    }
    panic("http:// was taken")
  }
  panic("a 401 connected")
}

fn test_requests_that_are_not_for_it() -> ! {
  listen(NEXT, route)
  let up = {"Upgrade": "websocket", "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": "AAAAAAAAAAAAAAAAAAAAAA=="}
  assert_eq(http.request().get("http://localhost:NEXT/echo").code, 400)
  assert_eq(http.request().with_headers(up).get("http://localhost:NEXT/echo").code, 400)
}

fn test_too_big() -> ! {
  listen(THIRD, route)
  let ws = websocket.connect("ws://localhost:THIRD/echo")
  ws.send(long(200))
  let got = ws.receive_text()
  assert_eq(got ?? "closed", "closed")
}

// 200 KB of the same letter are a few hundred bytes packed: the limit is
// on what they unpack to.
fn test_a_bomb() -> ! {
  listen(SIXTH, fn(req) => websocket.accept_with(req, websocket.Options(max_message: 100_000, compress: true), echo))
  let ws = websocket.connect_with("ws://localhost:SIXTH/", websocket.Options(compress: true), http.request())
  var same = "a"
  while same.len() < 200_000 {
    same = same + same
  }
  round(ws, same.slice(0, 100_000))
  ws.send(same)
  let got = ws.receive_text()
  assert_eq(got ?? "closed", "closed")
}

fn test_a_failure_stays_private() -> ! {
  listen(FOURTH, route)
  let ws = websocket.connect("ws://localhost:FOURTH/fail")
  ws.send("go")
  let got = ws.receive_text()
  assert_eq(got ?? "closed", "closed")
}

fn test_text_only() -> ! {
  listen(FIFTH, fn(req) => websocket.accept(req, fn(ws) => words(ws)))
  let ws = websocket.connect("ws://localhost:FIFTH/")
  ws.send_bytes("abc".to_bytes())
  let got = ws.receive_text()
  assert_eq(got ?? "closed", "closed")
}

fn words(ws: websocket.Socket) -> ! {
  let _ = ws.receive_text()
}
"#
            .replace("PORT", &port.to_string())
            .replace("NEXT", &(port + 1).to_string())
            .replace("THIRD", &free_port().to_string())
            .replace("FOURTH", &free_port().to_string())
            .replace("FIFTH", &free_port().to_string())
            .replace("SIXTH", &free_port().to_string()),
        ),
    );
}

#[test]
fn a_quiet_side_is_noticed() {
    let port = free_port();
    check(
        "quiet",
        &program(
            &r#"
// Says nothing, but reads: pings are answered.
fn quiet(ws: websocket.Socket) -> ! {
  let _ = ws.receive()
}

// Doesn't even read.
fn asleep(_ws: websocket.Socket) -> ! {
  time.sleep(1_500)
}

fn route(req: http.Request) -> http.Response {
  if req.path == "/asleep" {
    return websocket.accept(req, asleep)
  }
  websocket.accept(req, quiet)
}

fn wait(path: String, result: Channel[String]) {
  let ws = websocket.connect_with("ws://localhost:PORT" + path, websocket.Options(ping_every: 100, write_within: 200), http.request()) catch e {
    result.send(e.message)
    return
  }
  let got = ws.receive_text() catch e {
    result.send(e.message)
    return
  }
  result.send(got ?? "closed")
}

fn test_pings() -> ! {
  listen(PORT, route)
  let kept: Channel[String] = channel()
  let lost: Channel[String] = channel()
  spawn wait("/quiet", kept)
  spawn wait("/asleep", lost)
  assert_eq(lost.receive_within(1_200).value() ?? "nothing", "the other side stopped answering")
  // Many pings later, the one that answers them is still connected.
  assert_eq(kept.receive_within(500).value() ?? "nothing", "nothing")
}
"#
            .replace("PORT", &port.to_string()),
        ),
    );
}

/// Servers that answer wrongly, written on the bare network.
#[test]
fn a_client_checks_the_server() {
    let port = free_port();
    check(
        "wrong",
        &program(
            &r#"
import base64
import crypto

fn answer(c: net.Conn, extra: String, right: Bool, frame: List[Int]) {
  let asked = c.read() ?? ""
  let at = asked.find("Sec-WebSocket-Key: ") ?? 0
  let key = asked.slice(at + 19, at + 43)
  let proof = base64.encode(crypto.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").to_bytes()))
  c.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n{extra}Sec-WebSocket-Accept: {right ? proof : "no"}\r\n\r\n")
  c.write_bytes(Bytes.from_list(frame) ?? "".to_bytes())
  let _ = c.read()
  c.close()
}

fn serve(l: net.Listener) {
  for i in 0..6 {
    match l.accept() {
      some(c) -> match i {
        0 -> answer(c, "", false, [])
        1 -> answer(c, "Sec-WebSocket-Protocol: other\r\n", true, [])
        2 -> answer(c, "Sec-WebSocket-Extensions: permessage-deflate; server_no_context_takeover\r\n", true, [])
        3 -> answer(c, "", true, [129, 128, 0, 0, 0, 0])
        4 -> answer(c, "", true, [129, 2, 104, 105])
        _ -> c.close()
      }
      none -> return
    }
  }
}

fn outcome() -> String {
  let ws = websocket.connect("ws://localhost:PORT/") catch e {
    return e.message
  }
  let got = ws.receive_text() catch e {
    return e.message
  }
  ws.close()
  got ?? "closed"
}

fn test_wrong_answers() -> ! {
  match net.listen(PORT) {
    some(l) -> {
      spawn serve(l)
    }
    none -> panic("taken")
  }
  assert_eq(outcome(), "the server doesn't speak WebSocket at this address")
  assert_eq(outcome(), "the server chose a protocol or an extension that wasn't offered")
  assert_eq(outcome(), "the server chose a protocol or an extension that wasn't offered")
  assert_eq(outcome(), "the other side doesn't follow the WebSocket protocol")
  // Sent along with the answer: nothing is lost.
  assert_eq(outcome(), "hi")
  assert(outcome().contains("closed the connection without answering"))
}
"#
            .replace("PORT", &port.to_string()),
        )
        .replace("\nimport base64\nimport crypto\n", "")
        .replacen("import http\n", "import base64\nimport http\n", 1)

    );
}

#[test]
fn encrypted_and_through_a_proxy() {
    let certs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    let (web, proxy) = (free_port(), free_port());
    let dir = temp("tls");
    let src = program(
        &r#"
fn route(req: http.Request) -> http.Response {
  websocket.accept(req, echo)
}

fn pipe(from: net.Conn, to: net.Conn) {
  while true {
    match from.read_bytes() {
      some(b) -> to.write_bytes(b)
      none -> {
        to.close()
        return
      }
    }
  }
}

// A CONNECT proxy, which counts what goes through it.
fn proxy(l: net.Listener, seen: Channel[String]) {
  while true {
    match l.accept() {
      some(c) -> {
        let asked = c.read() ?? ""
        seen.send(asked.split(" ").first() ?? "")
        let s = net.connect("localhost", asked.contains(":WEB ") ? WEB : PLAIN) catch _e {
          return
        }
        c.write("HTTP/1.1 200 OK\r\n\r\n")
        spawn pipe(c, s)
        spawn pipe(s, c)
      }
      none -> return
    }
  }
}

fn main() -> ! {
  spawn http.serve_tls(WEB, "CERTS/server.pem", "CERTS/server.key", route)
  listen(PLAIN, route)
  let seen: Channel[String] = channel()
  match net.listen(PROXY) {
    some(l) -> {
      spawn proxy(l, seen)
    }
    none -> panic("taken")
  }
  time.sleep(200)
  let ask = http.with_ca("CERTS/ca.pem")
  for url in ["wss://localhost:WEB/", "ws://localhost:PLAIN/"] {
    let ws = websocket.connect_with(url, websocket.Options(), ask)
    round(ws, "bonjour")
    round(ws, long(9000))
    ws.close()
    print("{url.slice(0, 3)} {seen.receive_within(0).value() ?? "directly"}")
  }
}
"#
        .replace("WEB", &web.to_string())
        .replace("PLAIN", &(web + 1).to_string())
        .replace("PROXY", &proxy.to_string())
        .replace("CERTS", certs.to_str().unwrap()),
    );
    fs::write(dir.join("main.bx"), src).unwrap();
    let run = |through: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(&dir);
        for n in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "no_proxy",
        ] {
            c.env_remove(n);
        }
        if through {
            c.env("HTTPS_PROXY", format!("http://localhost:{proxy}"));
            c.env("HTTP_PROXY", format!("http://localhost:{proxy}"));
        }
        let o = c.output().unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    };
    assert_eq!(run(false), "wss directly\nws: directly\n");
    assert_eq!(run(true), "wss CONNECT\nws: CONNECT\n");
    let _ = fs::remove_dir_all(&dir);
}

/// examples/servers/chat.bx, with two visitors.
#[test]
fn the_chat_room() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = fs::read_to_string(root.join("examples/servers/chat.bx")).unwrap();
    let s = serve("chat", &src.replace("8080", "PORT"));
    let mut both = Vec::new();
    for _ in 0..2 {
        let (mut c, head) = ask(s.1, ("GET / ", "GET /chat "));
        assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
        let mut b = [0u8; 12];
        c.read_exact(&mut b).unwrap();
        both.push((c, b));
    }
    assert_eq!(&both[0].1, b"\x81\x0a1 here now");
    assert_eq!(&both[1].1, b"\x81\x0a2 here now");
    both[1].0.write_all(&frame(0x81, b"Bonjour!")).unwrap();
    let mut b = [0u8; 22];
    both[0].0.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"\x81\x0a2 here now\x81\x08Bonjour!");
}

// ---------------------------------------------------------------- raw frames

struct Server(Child, u16, PathBuf);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = fs::remove_dir_all(&self.2);
    }
}

fn server(name: &str) -> Server {
    serve(
        name,
        r#"import http
import websocket

fn echo(ws: websocket.Socket) -> ! {
  while true {
    match ws.receive()? {
      some(m) -> ws.send_message(m)
      none -> return
    }
  }
}

fn main() -> ! {
  let o = websocket.Options(max_message: 100_000, compress: true)
  http.serve(PORT, fn(req) => websocket.accept_with(req, o, echo))
}
"#,
    )
}

/// Builds and starts this program, with a free port for PORT.
fn serve(name: &str, src: &str) -> Server {
    let dir = temp(name);
    let port = free_port();
    fs::write(dir.join("main.bx"), src.replace("PORT", &port.to_string())).unwrap();
    // Not `binx run`: killing that would leave the program running.
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "server"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let c = Command::new(dir.join("server"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..600 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Server(c, port, dir);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server didn't start");
}

fn ask(port: u16, change: (&str, &str)) -> (TcpStream, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // The key and its answer of RFC 6455, 1.3.
    let head = "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\n\
                Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
                Sec-WebSocket-Extensions: x-other, permessage-deflate; client_max_window_bits\r\n\r\n"
        .replace(change.0, change.1);
    s.write_all(head.as_bytes()).unwrap();
    let mut got = Vec::new();
    let mut b = [0u8; 1];
    // `read_exact` tries again when a signal interrupts it.
    while !got.ends_with(b"\r\n\r\n") && s.read_exact(&mut b).is_ok() {
        got.push(b[0]);
    }
    (s, String::from_utf8(got).unwrap())
}

/// A client's frame: `first` is its first byte, masked with 1 2 3 4.
fn frame(first: u8, data: &[u8]) -> Vec<u8> {
    let mut f = vec![first];
    if data.len() < 126 {
        f.push(0x80 | data.len() as u8);
    } else {
        f.push(0x80 | 126);
        f.extend((data.len() as u16).to_be_bytes());
    }
    f.extend([1, 2, 3, 4]);
    f.extend(data.iter().enumerate().map(|(i, b)| b ^ (i as u8 % 4 + 1)));
    f
}

/// What the server sends back until it closes.
fn reply(port: u16, pieces: &[Vec<u8>]) -> Vec<u8> {
    let (mut s, head) = ask(port, ("", ""));
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    s.set_nodelay(true).unwrap();
    for p in pieces {
        s.write_all(p).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut got = Vec::new();
    let _ = s.read_to_end(&mut got);
    got
}

fn closed(code: u16) -> Vec<u8> {
    let mut f = vec![0x88, 2];
    f.extend(code.to_be_bytes());
    f
}

#[test]
fn the_handshake() {
    let s = server("handshake");
    let (_c, head) = ask(s.1, ("", ""));
    assert!(
        head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"),
        "{head}"
    );
    assert!(
        head.contains("Sec-WebSocket-Extensions: permessage-deflate; server_no"),
        "{head}"
    );
    for (change, code) in [
        (("Version: 13", "Version: 8"), "426"),
        (("dGhlIHNhbXBsZSBub25jZQ==", "c2hvcnQ="), "400"),
        (("dGhlIHNhbXBsZSBub25jZQ==", "not base64!"), "400"),
        (("Upgrade: websocket", "Upgrade: h2c"), "400"),
        (("GET", "POST"), "400"),
    ] {
        let (_c, head) = ask(s.1, change);
        assert!(
            head.starts_with(&format!("HTTP/1.1 {code} ")),
            "{change:?}: {head}"
        );
    }
    // Who asks for a window is told which (RFC 7692, 7.1.2.1).
    let (_c, head) = ask(
        s.1,
        (
            "permessage-deflate; client_max_window_bits",
            "permessage-deflate; server_max_window_bits=15",
        ),
    );
    assert!(head.contains("server_max_window_bits=15"), "{head}");
    // Compression it can't keep to is left out, not refused.
    for offer in [
        "permessage-deflate; server_max_window_bits=9",
        "permessage-deflate; new_thing",
    ] {
        let (_c, head) = ask(s.1, ("permessage-deflate; client_max_window_bits", offer));
        assert!(
            head.starts_with("HTTP/1.1 101 ") && !head.contains("Extensions"),
            "{head}"
        );
    }
}

#[test]
fn frames_that_break_the_rules() {
    let s = server("raw");
    let long = vec![b'a'; 200];
    let mut huge = vec![0x82, 0x80 | 127, 0x80];
    huge.extend([0; 11]);
    let mut big = vec![0x82, 0x80 | 127];
    big.extend(200_000u64.to_be_bytes());
    big.extend([1, 2, 3, 4]);
    for (what, sent, code) in [
        ("not masked", vec![vec![0x81, 1, b'a']], 1002),
        ("a reserved bit", vec![frame(0xa1, b"a")], 1002),
        ("an unknown kind", vec![frame(0x83, b"a")], 1002),
        ("an unknown control", vec![frame(0x8b, b"a")], 1002),
        ("a ping in pieces", vec![frame(0x09, b"a")], 1002),
        ("a long ping", vec![frame(0x89, &long)], 1002),
        ("a packed ping", vec![frame(0xc9, b"a")], 1002),
        ("a piece of nothing", vec![frame(0x80, b"a")], 1002),
        (
            "one inside another",
            vec![frame(0x01, b"a"), frame(0x81, b"b")],
            1002,
        ),
        ("an impossible size", vec![huge], 1002),
        ("too big", vec![big], 1009),
        ("text that isn't", vec![frame(0x81, b"\xff\xfe")], 1007),
        ("damaged packing", vec![frame(0xc1, b"\xff\xff\xff")], 1007),
        ("half a code", vec![frame(0x88, b"\x03")], 1002),
        (
            "a code nobody may send",
            vec![frame(0x88, &1005u16.to_be_bytes())],
            1002,
        ),
        (
            "a reason that isn't text",
            vec![frame(0x88, b"\x03\xe8\xff")],
            1007,
        ),
        ("a goodbye", vec![frame(0x88, b"\x03\xe9bye")], 1001),
        ("a goodbye without a code", vec![frame(0x88, b"")], 1000),
    ] {
        assert_eq!(reply(s.1, &sent), closed(code), "{what}");
    }
}

#[test]
fn pieces_pings_and_single_bytes() {
    let s = server("pieces");
    let bye = frame(0x88, b"\x03\xe8");
    let with_bye = |mut f: Vec<u8>| {
        f.extend(closed(1000));
        f
    };

    // A message in three pieces, one empty, with a ping between them.
    let sent = [
        frame(0x01, "Montr".as_bytes()),
        frame(0x89, b"ok"),
        frame(0x00, b""),
        frame(0x80, "éal".as_bytes()),
        bye.clone(),
    ];
    let mut want = vec![0x8a, 2, b'o', b'k', 0x81, 9];
    want.extend("Montréal".as_bytes());
    assert_eq!(reply(s.1, &sent), with_bye(want.clone()));

    // The same, byte by byte.
    let bytes: Vec<Vec<u8>> = sent.concat().chunks(1).map(|b| b.to_vec()).collect();
    assert_eq!(reply(s.1, &bytes), with_bye(want));

    // Packed by another program (RFC 7692, 7.2.3.1), whole and in two pieces.
    let hello = [0xf2, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00];
    let want = with_bye(b"\x81\x05Hello".to_vec());
    assert_eq!(reply(s.1, &[frame(0xc1, &hello), bye.clone()]), want);
    assert_eq!(
        reply(
            s.1,
            &[frame(0x41, &hello[..3]), frame(0x80, &hello[3..]), bye]
        ),
        want
    );
}

/// A server for strangers: 10 MB for what isn't whole yet, and two seconds for each part.
fn for_strangers(name: &str) -> Server {
    serve(
        name,
        r#"import http
import websocket

fn sizes(ws: websocket.Socket) -> ! {
  while true {
    match ws.receive()? {
      some(m) -> match m {
        Text(t) -> { ws.send("{t.len()}")? }
        Binary(b) -> { ws.send("{b.len()}")? }
      }
      none -> return
    }
  }
}

fn main() -> ! {
  http.set_limits(http.Limits(kept: 10_000_000, body: 2))
  http.serve(PORT, fn(req) => websocket.accept(req, sizes))
}
"#,
    )
}

/// The head of one binary message of `size` bytes, masked with zeros.
fn begins(size: u64) -> Vec<u8> {
    let mut f = vec![0x82, 0x80 | 127];
    f.extend(size.to_be_bytes());
    f.extend([0; 4]);
    f
}

/// What comes until the server closes, or for `ms`: its last frame, and whether it closed.
fn last_words(s: &mut TcpStream, ms: u64) -> (Vec<u8>, bool) {
    // macOS refuses this on a connection that was cut: reading it says so at once.
    let _ = s.set_read_timeout(Some(Duration::from_millis(ms)));
    let (mut got, mut part) = (Vec::new(), [0; 4096]);
    loop {
        match s.read(&mut part) {
            Ok(n @ 1..) => got.extend_from_slice(&part[..n]),
            Ok(_) => break (got, true),
            Err(e) => {
                let waits = matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut);
                break (got, !waits);
            }
        }
    }
}

/// The attack: messages that begin and don't end. All of them together have the room
/// of uploads (http.Limits.kept), not a megabyte for each connection.
#[test]
fn unfinished_messages_together_have_a_limit() {
    let s = for_strangers("strangers");
    let mut all: Vec<_> = (0..30)
        .map(|_| {
            let mut c = ask(s.1, ("", "")).0;
            let _ = c.write_all(&begins(1_000_000));
            let _ = c.write_all(&vec![0; 900_000]);
            c
        })
        .collect();

    // Everybody else goes on meanwhile.
    let mut other = ask(s.1, ("", "")).0;
    other.write_all(&frame(0x81, b"Montreal")).unwrap();
    let mut said = [0; 3];
    other.read_exact(&mut said).unwrap();
    assert_eq!(said, [0x81, 1, b'8']);

    let mut refused = 0;
    for c in &mut all {
        let (said, over) = last_words(c, 20);
        refused += over as usize;
        // One that was still sending may lose the last words.
        assert!(!over || said.is_empty() || said.ends_with(&closed(1013)));
    }
    println!("{refused} of 30 were refused");
    assert!(refused >= 24, "only {refused} of 30 were refused");
    assert!(refused < 30, "there was room for a few");
}

/// The other half: one that holds its room, and sends a byte now and then.
#[test]
fn a_message_that_drips_is_let_go() {
    let s = for_strangers("drips");
    let mut quiet = ask(s.1, ("", "")).0;
    let mut slow = ask(s.1, ("", "")).0;
    slow.write_all(&begins(120_000)).unwrap();
    let mut drips = ask(s.1, ("", "")).0;
    drips.write_all(&begins(1_000_000)).unwrap();
    drips.write_all(&vec![0; 100_000]).unwrap();
    for _ in 0..60 {
        slow.write_all(&[0; 2_000]).unwrap(); // 20 KB a second: a phone on a slow line
        let _ = drips.write_all(&[0]);
        std::thread::sleep(Duration::from_millis(100));
    }
    let (said, over) = last_words(&mut drips, 200);
    assert!(over, "it still holds its place");
    assert!(said.is_empty() || said.ends_with(&closed(1008)), "{said:?}");

    let (said, _) = last_words(&mut slow, 500);
    assert!(said.ends_with(b"\x81\x06120000"), "{said:?}");
    // One that says nothing holds nothing, and has no such limit.
    quiet.write_all(&frame(0x81, b"still here")).unwrap();
    let (said, _) = last_words(&mut quiet, 500);
    assert!(said.ends_with(b"\x81\x0210"), "{said:?}");
}

/// Many programs unpack a whole connection with one unpacker, which stops at
/// a block marked as the last: no message may have one.
#[test]
fn packed_messages_never_end_the_stream() {
    let s = server("stream");
    let text = b"Montreal, Laval, Montreal, Laval, Montreal, Laval";
    let sent = [frame(0x81, text), frame(0x81, text), frame(0x88, b"")];
    let got = reply(s.1, &sent);
    let size = got[1] as usize;
    assert!(size < text.len(), "{got:?}");
    assert_eq!(got[0], 0xc1);
    // The first bit says "last". The end is an empty stored block, cut short.
    assert_eq!((got[2] & 1, got[1 + size]), (0, 0), "{got:?}");
    // Each stands by itself: the same text gives the same bytes.
    assert_eq!(got[..2 + size], got[2 + size..2 * (2 + size)]);
}

/// A connection that ends in the middle of a frame, or without a goodbye,
/// leaves the server working.
#[test]
fn a_connection_that_just_goes() {
    let s = server("goes");
    for _ in 0..50 {
        let (mut c, _) = ask(s.1, ("", ""));
        c.write_all(&frame(0x81, b"abc")[..5]).unwrap();
    }
    let got = reply(s.1, &[frame(0x81, b"still here"), frame(0x88, b"")]);
    assert_eq!(&got[..12], b"\x81\x0astill here");
}

/// Answers to messages that arrived together leave together, in order; and
/// none of them waits for anything slow the program does next.
#[test]
fn answers_that_leave_together() {
    // Each test is a program of its own, so each has its own server.
    let ports: Vec<u16> = (0..5).map(|_| free_port()).collect();
    check(
        "together",
        &program(
            &r#"
// Everything the client sent has arrived before the first receive.
fn work(ws: websocket.Socket) -> ! {
  time.sleep(300)
  while true {
    let m = ws.receive_text()? ?? ""
    if m == "" {
      return
    }
    ws.send("got {m}")
    if m == "sleep" {
      time.sleep(3_000)
    }
    if m == "hash" {
      // One long call into C: no turn ends while it runs.
      let costs = crypto.Argon2(memory_kib: 65_536, passes: 60)
      let _ = crypto.argon2id("a long word".to_bytes(), "salt of 16 bytes".to_bytes(), costs)
    }
    if m == "compute" {
      var n = 0
      let end = time.now_ms() + 3_000
      while time.now_ms() < end {
        n += 1
      }
      assert(n > 0)
    }
    if m == "crash" {
      panic("on purpose")
    }
  }
}

fn route(req: http.Request) -> http.Response {
  if req.path == "/echo" {
    return websocket.accept(req, slow_echo)
  }
  if req.path == "/short" {
    return websocket.accept_with(req, websocket.Options(write_within: 400), slow_echo)
  }
  if req.path == "/apart" {
    return websocket.accept_with(req, websocket.Options(together: false), slow_echo)
  }
  if req.path == "/two" {
    return websocket.accept(req, two)
  }
  websocket.accept(req, work)
}

fn slow_echo(ws: websocket.Socket) -> ! {
  time.sleep(300)
  echo(ws)
}

fn also(ws: websocket.Socket, done: Channel[Bool]) -> ! {
  for i in 0..200 {
    ws.send("also {i}")
  }
  done.send(true)
}

// Another process sends while answers are being kept.
fn two(ws: websocket.Socket) -> ! {
  time.sleep(300)
  let done: Channel[Bool] = channel()
  spawn also(ws, done)
  echo(ws)
  let _ = done.receive()
}

fn test_nothing_waits_for_something_slow() -> ! {
  listen(PORT0, route)
  for slow in ["sleep", "hash", "compute", "crash"] {
    let ws = websocket.connect("ws://localhost:PORT0/")
    ws.send("one")
    ws.send(slow)
    ws.send("three")
    let first = ws.receive_text()
    assert_eq(first ?? "", "got one")
    let start = time.now_ms()
    let second = ws.receive_text()
    assert_eq(second ?? "", "got {slow}")
    let took = time.now_ms() - start
    assert(took < 1_000, "{slow}: {took} ms")
    if slow != "crash" {
      let third = ws.receive_text()
      assert_eq(third ?? "", "got three")
      let whole = time.now_ms() - start
      assert(whole > 300, "{slow} should take a while, not {whole} ms")
    }
    ws.close()
  }
}

fn test_many_in_order() -> ! {
  listen(PORT1, route)
  for path in ["echo", "apart"] {
    let ws = websocket.connect("ws://localhost:PORT1/{path}")
    let big = long(3_000)
    for i in 0..1_000 {
      ws.send(if i % 100 == 7 { "{i} {big}" } else { "{i}" })
    }
    for i in 0..1_000 {
      let got = ws.receive_text()? ?? ""
      assert_eq(got, if i % 100 == 7 { "{i} {big}" } else { "{i}" })
    }
    ws.close()
  }
}

fn send_all(ws: websocket.Socket, text: String, n: Int) -> ! {
  for _i in 0..n {
    ws.send(text)
  }
}

// More answers than the network takes at once: they come whole, in order,
// once the client reads.
fn test_a_client_that_reads_late() -> ! {
  listen(PORT2, route)
  let ws = websocket.connect("ws://localhost:PORT2/echo")
  let text = long(400)
  spawn send_all(ws, text, 4_000)
  time.sleep(1_500)
  for _i in 0..4_000 {
    let got = ws.receive_text()
    assert_eq(got ?? "", text)
  }
  ws.close()
}

// One that never reads is given up after write_within.
fn test_a_client_that_never_reads() -> ! {
  listen(PORT3, route)
  let ws = websocket.connect("ws://localhost:PORT3/short")
  let text = long(400)
  let sender = spawn send_all(ws, text, 100_000)
  let end = process.wait_within(sender, 20_000)
  match end {
    some(_) -> {}
    none -> assert(false, "still sending")
  }
}

fn test_two_senders() -> ! {
  listen(PORT4, route)
  let ws = websocket.connect("ws://localhost:PORT4/two")
  for i in 0..300 {
    ws.send("{i}")
  }
  var mine = 0
  var others = 0
  for _i in 0..500 {
    let got = ws.receive_text()? ?? ""
    if got == "also {others}" {
      others += 1
    } else {
      assert_eq(got, "{mine}")
      mine += 1
    }
  }
  assert_eq(mine, 300)
  assert_eq(others, 200)
  ws.close()
}
"#
            .replace("PORT0", &ports[0].to_string())
            .replace("PORT1", &ports[1].to_string())
            .replace("PORT2", &ports[2].to_string())
            .replace("PORT3", &ports[3].to_string())
            .replace("PORT4", &ports[4].to_string()),
        ),
    );
}

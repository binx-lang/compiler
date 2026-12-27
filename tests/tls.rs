//! TLS: std/tls.bx and http.serve_tls, with the test certificates in
//! tests/tls/ (a test certificate authority whose private key was thrown
//! away, so nothing else can be signed with it; trusted only here).
//!
//! One BinX program runs TLS servers and clients against each other; then
//! openssl and curl, when installed, check that real clients agree.

mod ports;
use ports::free_ports;

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn binx() -> &'static str {
    env!("CARGO_BIN_EXE_binx")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-tls-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn build(dir: &Path, name: &str, src: &str) -> PathBuf {
    let file = dir.join(format!("{name}.bx"));
    fs::write(&file, src).unwrap();
    let exe = dir.join(name);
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
    exe
}

const PROGRAM: &str = r#"import http
import net
import tls
import time

# Echo server: answers each connection's first message with "echo: <it>".
fn echo_server(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn echo(c)
      none -> break
    }
  }
}

fn echo(c: tls.Conn) {
  match c.read() {
    some(d) -> c.write("echo: " + d)
    none -> {}
  }
  c.close()
}

# Big server: reads until it has 1,000,000 bytes, then sends 1,000,000 back.
fn big_server(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn big(c)
      none -> break
    }
  }
}

fn big(c: tls.Conn) {
  var got = 0
  while got < 1_000_000 {
    match c.read() {
      some(d) -> got += d.len()
      none -> break
    }
  }
  c.write(text(1_000_000))
  c.close()
}

# `n` bytes of text.
fn text(n: Int) -> String {
  var s = "y"
  while s.len() < n {
    s = s + s
  }
  s.slice(0, n)
}

fn ask(host: String, port: Int, ca: String, msg: String) -> String {
  match tls.connect_with(host, port, ca) {
    ok(c) -> {
      c.write(msg)
      let answer = c.read() ?? "(nothing)"
      c.close()
      answer
    }
    err(e) -> "error: {e.message}"
  }
}

# The whole answer to `Connection: close`: read until the server closes
# (headers and body can come in separate records).
fn ask_all(host: String, port: Int, ca: String, msg: String) -> String {
  match tls.connect_with(host, port, ca) {
    ok(c) -> {
      c.write(msg)
      var answer = ""
      var more = true
      while more {
        match c.read() {
          some(part) -> answer = answer + part
          none -> more = false
        }
      }
      c.close()
      answer
    }
    err(e) -> "error: {e.message}"
  }
}

# Closing twice, and using a closed connection, are harmless; binary data
# goes through unchanged.
fn after_close(port: Int, ca: String) -> String {
  match tls.connect_with("localhost", port, ca) {
    ok(c) -> {
      let raw = Bytes.from_list([0, 255, 10, 13, 128]) ?? "".to_bytes()
      c.write_bytes(raw)
      let back = c.read_bytes() ?? "".to_bytes()
      c.close()
      c.close()
      let again = c.read() ?? "none"
      let again_bytes = (c.read_bytes() ?? "x".to_bytes()).hex()
      "{back.hex()}, then {again} {again_bytes} {c.write("x")} {c.write_bytes(raw)}"
    }
    err(e) -> "error: {e.message}"
  }
}

# tls.upgrade: TLS on a connection opened with net.connect.
fn upgraded(port: Int, ca: String) -> String {
  match net.connect("localhost", port) {
    err(e) -> "error: {e.message}"
    ok(tcp) -> {
      match tls.upgrade_with(tcp, "localhost", ca) {
        err(e) -> "error: {e.message}"
        ok(c) -> {
          c.write("upgraded")
          let answer = c.read() ?? "(nothing)"
          c.close()
          answer
        }
      }
    }
  }
}

fn upgrade_error(port: Int, ca: String) -> String {
  match net.connect("localhost", port) {
    err(e) -> "error: {e.message}"
    ok(tcp) -> {
      let r = if ca == "system" { tls.upgrade(tcp, "localhost") } else { tls.upgrade_with(tcp, "localhost", ca) }
      match r {
        err(e) -> "error: {e.message}"
        ok(c) -> {
          c.close()
          "no error"
        }
      }
    }
  }
}

fn start(port: Int, cert: String, key: String) -> Bool {
  match tls.listen(port, cert, key) {
    ok(l) -> {
      spawn echo_server(l)
      true
    }
    err(e) -> {
      print("listen error: {e.message}")
      false
    }
  }
}

fn client(n: Int, port: Int, ca: String, done: Channel[String]) {
  done.send(ask("localhost", port, ca, "client {n}"))
}

type Hello {
  message: String
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/" -> http.json(Hello("Bonjour de Montréal"))
    _ -> http.text("not found").status(404)
  }
}

fn web(port: Int, cert: String, key: String) -> ! {
  http.serve_tls(port, cert, key, route)?
}

fn main() {
  let d = "FIXTURES"
  let ca = "{d}/ca.pem"
  let ports = [PORTS]
  let _ = start(ports[0], "{d}/server.pem", "{d}/server.key")
  let _ = start(ports[1], "{d}/server-rsa.pem", "{d}/server-rsa.key")
  let _ = start(ports[2], "{d}/other-name.pem", "{d}/server.key")
  let _ = start(ports[3], "{d}/expired.pem", "{d}/server.key")

  print("ecdsa: " + ask("localhost", ports[0], ca, "hello"))
  print("rsa: " + ask("localhost", ports[1], ca, "bonjour"))
  print("ip: " + ask("127.0.0.1", ports[0], ca, "by address"))
  print("name: " + ask("localhost", ports[2], ca, "hi"))
  print("stranger: " + ask("localhost", ports[0], "{d}/stranger-ca.pem", "hi"))
  print("expired: " + ask("localhost", ports[3], ca, "hi"))
  match tls.connect("localhost", ports[0]) {
    ok(_) -> print("system: connected?")
    err(e) -> print("system: {e.message}")
  }
  print("refused: " + ask("localhost", ports[7], ca, "hi"))
  print("no ca: " + ask("localhost", ports[0], "{d}/missing.pem", "hi"))
  print("empty ca: " + ask("localhost", ports[0], "", "hi"))
  print("closed: " + after_close(ports[0], ca))
  print("upgrade: " + upgraded(ports[0], ca))
  print("upgrade system: " + upgrade_error(ports[0], "system"))
  print("upgrade empty: " + upgrade_error(ports[0], ""))
  print("upgrade missing: " + upgrade_error(ports[0], "FIXTURES/missing.pem"))

  # Servers that can't start, and why.
  let _ = start(ports[4], "{d}/missing.pem", "{d}/server.key")
  let _ = start(ports[4], "{d}/server.pem", "{d}/missing.key")
  let _ = start(ports[4], "{d}/server.pem", "{d}/server-rsa.key")
  let _ = start(ports[4], "{d}/server.key", "{d}/server.key")
  let _ = start(ports[0], "{d}/server.pem", "{d}/server.key")

  # A megabyte each way.
  match tls.listen(ports[5], "{d}/server.pem", "{d}/server.key") {
    ok(l) -> spawn big_server(l)
    err(e) -> print(e.message)
  }
  match tls.connect_with("localhost", ports[5], ca) {
    ok(c) -> {
      print("sent all: {c.write(text(1_000_000))}")
      var got = 0
      while true {
        match c.read() {
          some(chunk) -> got += chunk.len()
          none -> break
        }
      }
      print("received: {got}")
      c.close()
    }
    err(e) -> print(e.message)
  }

  # 50 clients at once.
  let done: Channel[String] = channel()
  for i in 0..50 {
    spawn client(i, ports[0], ca, done)
  }
  var answered = 0
  for _ in 0..50 {
    let a = done.receive() ?? ""
    if a.starts_with("echo: client ") {
      answered += 1
    }
  }
  print("concurrent: {answered} of 50")

  # HTTPS.
  spawn web(ports[6], "{d}/server.pem", "{d}/server.key")
  time.sleep(100)
  let page = ask_all("localhost", ports[6], ca, "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
  print("https: " + page.split("\r\n")[0] + " " + page.split("\r\n\r\n")[1])
}
"#;

#[test]
fn tls_clients_and_servers() {
    let dir = temp("program");
    let ports = free_ports(8);
    let src = PROGRAM
        .replace("FIXTURES", &fixtures().display().to_string())
        .replace(
            "PORTS",
            &ports
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        );
    let exe = build(&dir, "tls_test", &src);
    let out = Command::new(&exe).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).replace(&fixtures().display().to_string(), "<d>");
    let refused_port = ports[7];
    let want = format!(
        r#"ecdsa: echo: hello
rsa: echo: bonjour
ip: echo: by address
name: error: the certificate of "localhost" was refused: it is for a different name
stranger: error: the certificate of "localhost" was refused: it isn't signed by a trusted certificate authority
expired: error: the certificate of "localhost" was refused: it has expired
system: the certificate of "localhost" was refused: it isn't signed by a trusted certificate authority
refused: error: could not connect to localhost:{refused_port}: connection refused (nothing is listening on that port)
no ca: error: could not read the certificate authorities "<d>/missing.pem": no such file
empty ca: error: connect_with needs a file of certificate authorities (use `connect` for the system's)
closed: 6563686f3a2000ff0a0d80, then none 78 false false
upgrade: echo: upgraded
upgrade system: error: the certificate of "localhost" was refused: it isn't signed by a trusted certificate authority
upgrade empty: error: upgrade_with needs a file of certificate authorities (use `upgrade` for the system's)
upgrade missing: error: could not read the certificate authorities "<d>/missing.pem": no such file
listen error: could not read the certificate "<d>/missing.pem": no such file
listen error: could not read the private key "<d>/missing.key": no such file
listen error: the private key "<d>/server-rsa.key" doesn't belong to the certificate "<d>/server.pem"
listen error: the certificate "<d>/server.key" is not a valid PEM certificate (X509 - The CRT/CRL/CSR format is invalid, e.g. different type expected)
listen error: port {} is already in use: stop the program that uses it, or choose another port
sent all: true
received: 1000000
concurrent: 50 of 50
https: HTTP/1.1 200 OK {{"message":"Bonjour de Montréal"}}
"#,
        ports[0]
    );
    assert_eq!(
        text,
        want,
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success());

    // The same program on the simulated network of seeded runs: the same
    // answers, also when messages arrive late and in pieces.
    for (seed, faults) in [("1", "none"), ("2", "delay,split"), ("3", "delay,split")] {
        let sim = Command::new(&exe)
            .env("BINX_SEED", seed)
            .env("BINX_FAULTS", faults)
            .output()
            .unwrap();
        let sim_text =
            String::from_utf8_lossy(&sim.stdout).replace(&fixtures().display().to_string(), "<d>");
        assert_eq!(
            sim_text,
            want,
            "seed {seed}, faults {faults}: {}",
            String::from_utf8_lossy(&sim.stderr)
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(port: u16) {
    let start = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the server didn't start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has(tool: &str) -> bool {
    Command::new(tool).arg("version").output().is_ok()
        || Command::new(tool).arg("--version").output().is_ok()
}

/// A client that never reads its answer is let go (Limits.send), and one
/// that reads slowly gets all of it, encrypted as in the clear
/// (tests/regressions/http_unread_answers.bx).
#[test]
fn answers_nobody_reads() {
    let dir = temp("unread");
    let port = free_ports(1)[0];
    let d = fixtures().display().to_string();
    let src = r#"import http
import time
import tls

let BIG = 20_000_000

fn serve() {
  http.set_limits(http.Limits(send: 1))
  http.serve_tls(PORT, "DIR/server.pem", "DIR/server.key", fn(_req) => http.text("x".repeat(BIG))) catch e {
    print(e.message)
  }
}

fn ask() -> tls.Conn! {
  let c = tls.connect_using("localhost", PORT, tls.Client("DIR/ca.pem", "", "", []), 5_000)
  c.write("GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
  c
}

fn size(c: tls.Conn, pause: Int) -> Int {
  var n = 0
  while true {
    if pause > 0 {
      time.sleep(pause)
    }
    match c.read_bytes() {
      some(d) -> {
        n += d.len()
      }
      none -> break
    }
  }
  c.close()
  n
}

fn main() -> ! {
  spawn serve()
  time.sleep(500)
  let quiet = ask()
  let started = time.now_ms()
  print("slowly: whole {size(ask(), 2) > BIG}, longer than the limit {time.now_ms() - started > 1_000}")
  time.sleep(2_500)
  print("too late: whole {size(quiet, 0) > BIG}")
}
"#;
    let src = src.replace("PORT", &port.to_string()).replace("DIR", &d);
    let exe = build(&dir, "unread", &src);
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "slowly: whole true, longer than the limit true\ntoo late: whole false\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_clients_agree() {
    let dir = temp("interop");
    let port = free_ports(1)[0];
    let d = fixtures().display().to_string();
    let src = format!(
        r#"import http

fn route(req: http.Request) -> http.Response {{
  http.text("hello over {{req.path}}")
}}

fn main() -> ! {{
  http.serve_tls({port}, "{d}/server.pem", "{d}/server.key", route)?
}}
"#
    );
    let exe = build(&dir, "https", &src);
    let server = Server(Command::new(&exe).stdout(Stdio::null()).spawn().unwrap());
    wait_for(port);
    let ca = format!("{d}/ca.pem");
    if has("curl") {
        let out = Command::new("curl")
            .args([
                "-s",
                "--cacert",
                &ca,
                &format!("https://localhost:{port}/tls"),
            ])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hello over /tls");
        // Without the test authority, curl refuses it too.
        let out = Command::new("curl")
            .args(["-s", &format!("https://localhost:{port}/")])
            .output()
            .unwrap();
        assert!(!out.status.success());
    }
    if has("openssl") {
        for (flag, version) in [("-tls1_2", "TLSv1.2"), ("-tls1_3", "TLSv1.3")] {
            let mut c = Command::new("openssl")
                .args([
                    "s_client",
                    "-ign_eof",
                    flag,
                    "-connect",
                    &format!("localhost:{port}"),
                    "-servername",
                    "localhost",
                    "-CAfile",
                    &ca,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            c.stdin
                .take()
                .unwrap()
                .write_all(b"GET /v HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut out = String::new();
            c.stdout.take().unwrap().read_to_string(&mut out).unwrap();
            let _ = c.wait();
            assert!(
                out.contains(&format!("Protocol: {version}"))
                    || out.contains(&format!(", {version},")),
                "{out}"
            );
            assert!(out.contains("Verify return code: 0 (ok)"), "{out}");
            assert!(out.contains("hello over /v"), "{out}");
        }
    }
    // A plain HTTP server carries none of it.
    let plain = build(
        &dir,
        "plain",
        "import http\n\nfn route(req: http.Request) -> http.Response {\n  http.text(req.path)\n}\n\nfn main() -> ! {\n  http.serve(8080, route)?\n}\n",
    );
    let bytes = fs::read(&plain).unwrap();
    let needle = b"mbedtls";
    assert!(
        !bytes.windows(needle.len()).any(|w| w == needle),
        "TLS code in a plain server"
    );
    let tls_bytes = fs::read(&exe).unwrap();
    assert!(
        tls_bytes.windows(needle.len()).any(|w| w == needle)
            || tls_bytes.len() > bytes.len() + 100_000
    );
    // SIGTERM: a graceful stop, as for plain HTTP.
    let mut server = server;
    let pid = server.0.id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap()
        .success());
    let start = Instant::now();
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success(), "{status:?}");
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the HTTPS server didn't stop on SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let _ = fs::remove_dir_all(&dir);
}

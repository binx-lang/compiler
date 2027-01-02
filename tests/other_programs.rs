//! BinX's web server and client beside programs that aren't BinX: what curl, Go, Node,
//! Python, `ab` and proxies send, and what their servers answer. Each of these
//! once went wrong although BinX understood itself. The other side is written by
//! hand here, byte by byte; for TLS it's `openssl`, when it's installed.

mod skip;

mod ports;
use ports::free_port;
use skip::skip;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- helpers

struct Running {
    child: Child,
    dir: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn build(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-others-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.bx"), source).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    dir
}

fn start(name: &str, source: &str, port: u16) -> Running {
    let dir = build(name, source);
    let child = Command::new(dir.join("main"))
        .current_dir(&dir)
        .spawn()
        .unwrap();
    let server = Running { child, dir };
    let began = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(began.elapsed() < Duration::from_secs(10), "no server");
        thread::sleep(Duration::from_millis(20));
    }
    server
}

/// Sends `said` and gives all that comes back until the server closes, or is
/// quiet for a while.
fn ask(port: u16, said: &str) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_millis(700)))
        .unwrap();
    c.write_all(said.as_bytes()).unwrap();
    let mut got = Vec::new();
    let mut part = [0; 65536];
    while let Ok(n @ 1..) = c.read(&mut part) {
        got.extend_from_slice(&part[..n]);
    }
    String::from_utf8_lossy(&got).into_owned()
}

fn count(text: &str, word: &str) -> usize {
    text.to_lowercase().matches(word).count()
}

/// A server that gives each connection to `talk`.
fn pretend(talk: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let port = free_port();
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    thread::spawn(move || {
        thread::scope(|all| {
            for c in l.incoming().flatten() {
                let talk = &talk;
                all.spawn(move || talk(c));
            }
        });
    });
    port
}

/// A request's head: its first line, and the lines after it.
fn head_of(c: &mut TcpStream) -> String {
    let mut got = Vec::new();
    let mut one = [0];
    while !got.ends_with(b"\r\n\r\n") && matches!(c.read(&mut one), Ok(1)) {
        got.push(one[0]);
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// Runs a program of this source, and gives the lines it printed.
fn lines(name: &str, source: &str) -> Vec<String> {
    let dir = build(name, source);
    let mut cmd = Command::new(dir.join("main"));
    for proxy in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
        cmd.env_remove(proxy);
    }
    let o = cmd.current_dir(&dir).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(String::from)
        .collect()
}

// ---------------------------------------------------------------- the server

const SERVER: &str = r#"import http

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/csv" -> http.text("city,tax\n").with_header("content-type", "text/csv").with_header("Content-Length", "99")
    "/empty" -> http.stream("text/plain", fn(s: http.Stream) => s.write("not for you")).status(204)
    "/bye" -> http.text("bye").with_header("Connection", "close")
    "/dated" -> http.text("old").with_header("Date", "Thu, 01 Jan 2026 00:00:00 GMT")
    "/big" -> http.text("").with_header("Content-Length", "5000000000")
    "/passed-on" -> http.get("http://127.0.0.1:UPSTREAM{req.query_string}") catch e {
      http.text(e.message).status(502)
    }
    _ -> http.text("{req.method} {req.path} {req.query_string}")
  }
}

fn main() -> ! {
  http.serve(PORT, route)
}
"#;

/// One server for all of these: they ask at the same time.
fn server() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        let upstream = pretend(|mut c| {
            let head = head_of(&mut c);
            let gzip: &[u8] = &[
                31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 203, 72, 205, 201, 201, 7, 0, 134, 166, 16, 54, 5,
                0, 0, 0,
            ];
            let answer = if head.contains("/gzip") {
                let mut a = format!(
                    "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nX-Shop: 7\r\nContent-Length: {}\r\n\r\n",
                    gzip.len()
                )
                .into_bytes();
                a.extend_from_slice(gzip);
                a
            } else {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nKeep-Alive: timeout=5\r\nX-Shop: 7\r\nConnection: keep-alive\r\n\r\n5\r\nhello\r\n0\r\n\r\n".to_vec()
            };
            let _ = c.write_all(&answer);
        });
        let port = free_port();
        let source = SERVER
            .replace("PORT", &port.to_string())
            .replace("UPSTREAM", &upstream.to_string());
        let running = start("server", &source, port);
        // It ends with this test program.
        let pid = running.child.id();
        std::mem::forget(running);
        extern "C" fn stop() {
            let pid = PID.load(std::sync::atomic::Ordering::Relaxed);
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
        static PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        PID.store(pid, std::sync::atomic::Ordering::Relaxed);
        unsafe extern "C" {
            fn atexit(f: extern "C" fn()) -> i32;
        }
        unsafe { atexit(stop) };
        port
    })
}

#[test]
fn a_request_says_once_which_site_it_is_for() {
    let port = server();
    for bad in [
        "GET /a HTTP/1.1\r\n\r\n",
        "GET /a HTTP/1.1\r\nHost: a.test\r\nHost: b.test\r\n\r\n",
        "GET http://a.test/a HTTP/1.1\r\nHost: b.test\r\n\r\n",
        "GET http://a.test@b.test/a HTTP/1.1\r\nHost: b.test\r\n\r\n",
        "GET http:///a HTTP/1.1\r\nHost: a.test\r\n\r\n",
    ] {
        let got = ask(port, bad);
        assert!(got.starts_with("HTTP/1.1 400 "), "{bad}{got}");
    }
    // HTTP/1.0 may leave it out.
    let got = ask(port, "GET /a HTTP/1.0\r\n\r\n");
    assert!(got.starts_with("HTTP/1.1 200 "), "{got}");
}

#[test]
fn an_address_in_full_is_the_same_as_its_path() {
    let port = server();
    for (first, host, want) in [
        (
            "GET http://shop.test/menu?day=2",
            "shop.test",
            "GET /menu day=2",
        ),
        ("GET HTTP://Shop.test:80/menu", "shop.test", "GET /menu "),
        (
            "GET http://shop.test:8080/menu",
            "shop.test:8080",
            "GET /menu ",
        ),
        ("GET http://shop.test", "shop.test", "GET / "),
        ("GET http://shop.test?day=2", "shop.test", "GET / day=2"),
        ("GET https://shop.test/a", "shop.test:443", "GET /a "),
    ] {
        let got = ask(
            port,
            &format!("{first} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        );
        assert!(got.ends_with(&format!("\r\n\r\n{want}")), "{first}: {got}");
    }
}

#[test]
fn one_empty_line_before_a_request_is_nothing() {
    let port = server();
    let ok = "GET /a HTTP/1.1\r\nHost: a.test\r\n\r\n";
    let got = ask(port, &format!("\r\n{ok}\r\n{ok}"));
    assert_eq!(count(&got, "http/1.1 200 "), 2, "{got}");
    // Two are not: nobody keeps a connection with empty lines.
    let got = ask(port, &format!("\r\n\r\n{ok}"));
    assert!(got.starts_with("HTTP/1.1 400 "), "{got}");
}

#[test]
fn an_answer_has_its_date() {
    let port = server();
    let got = ask(port, "GET /a HTTP/1.1\r\nHost: a.test\r\n\r\n");
    let date = got
        .lines()
        .find_map(|l| l.strip_prefix("Date: "))
        .unwrap_or_else(|| panic!("no date: {got}"));
    assert_eq!(date.len(), 29, "{date}");
    assert!(date.ends_with(" GMT") && &date[3..5] == ", ", "{date}");
    for path in ["/empty", "/nowhere", "/csv"] {
        let got = ask(port, &format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n"));
        assert_eq!(count(&got, "\ndate: "), 1, "{got}");
    }
    // The program's own stays alone.
    let got = ask(port, "GET /dated HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(count(&got, "\ndate: "), 1, "{got}");
    assert!(got.contains("Thu, 01 Jan 2026"), "{got}");
    // And a refusal's.
    let got = ask(port, "nonsense\r\n\r\n");
    assert_eq!(count(&got, "\ndate: "), 1, "{got}");
}

#[test]
fn an_old_client_is_told_that_the_connection_stays() {
    let port = server();
    let keep = "GET /a HTTP/1.0\r\nConnection: keep-alive\r\n\r\n";
    let got = ask(port, &format!("{keep}{keep}"));
    assert_eq!(count(&got, "http/1.1 200 "), 2, "{got}");
    assert_eq!(count(&got, "\r\nconnection: keep-alive\r\n"), 2, "{got}");
    let got = ask(port, "GET /a HTTP/1.0\r\n\r\n");
    assert!(got.contains("\r\nConnection: close\r\n"), "{got}");
}

#[test]
fn an_answer_says_each_thing_once() {
    let port = server();
    let got = ask(port, "GET /csv HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(count(&got, "content-type:"), 1, "{got}");
    assert!(got.contains("text/csv"), "{got}");
    assert_eq!(count(&got, "content-length:"), 1, "{got}");
    assert!(got.contains("Content-Length: 9\r\n"), "{got}");

    // A program may know how long a page is without making it.
    let got = ask(port, "HEAD /big HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(count(&got, "content-length:"), 1, "{got}");
    assert!(got.contains("Content-Length: 5000000000\r\n"), "{got}");

    // It asks for the end of the connection, and gets it.
    let twice = "GET /bye HTTP/1.1\r\nHost: a\r\n\r\n".repeat(2);
    let got = ask(port, &twice);
    assert_eq!(count(&got, "http/1.1 200 "), 1, "{got}");
    assert_eq!(count(&got, "connection: close"), 1, "{got}");
}

#[test]
fn a_streamed_answer_without_a_body_has_none() {
    let port = server();
    let got = ask(
        port,
        "GET /empty HTTP/1.1\r\nHost: a\r\n\r\nGET /next HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert!(got.starts_with("HTTP/1.1 204 "), "{got}");
    assert_eq!(count(&got, "transfer-encoding"), 0, "{got}");
    assert!(!got.contains("not for you"), "{got}");
    let second = &got[got.find("\r\n\r\n").unwrap() + 4..];
    assert!(second.starts_with("HTTP/1.1 200 "), "{got}");
    assert!(second.ends_with("GET /next "), "{got}");
}

#[test]
fn an_answer_passed_on_can_be_read() {
    let port = server();
    for path in ["/chunked", "/gzip"] {
        let got = ask(
            port,
            &format!("GET /passed-on?{path} HTTP/1.1\r\nHost: a\r\n\r\n"),
        );
        assert!(got.starts_with("HTTP/1.1 200 "), "{path}: {got}");
        assert!(got.ends_with("\r\n\r\nhello"), "{path}: {got}");
        assert!(got.contains("Content-Length: 5\r\n"), "{path}: {got}");
        assert_eq!(count(&got, "content-length"), 1, "{path}: {got}");
        assert_eq!(count(&got, "transfer-encoding"), 0, "{path}: {got}");
        assert_eq!(count(&got, "content-encoding"), 0, "{path}: {got}");
        assert_eq!(count(&got, "keep-alive"), 0, "{path}: {got}");
        assert_eq!(count(&got, "x-shop: 7"), 1, "{path}: {got}");
    }
}

// ---------------------------------------------------------------- the client

fn answer(c: &mut TcpStream, text: &str) {
    let _ = c.write_all(text.as_bytes());
}

/// What a client that got `head` and "hello" makes of it.
#[test]
fn a_header_line_hides_no_other() {
    let port = pretend(|mut c| {
        let head = head_of(&mut c);
        let path = head.split(' ').nth(1).unwrap_or("");
        let said = match path {
            // A long header that goes on in the next line, as some servers write it.
            "/fold" => {
                "HTTP/1.1 200 OK\r\nX-Policy: one;\r\n  two;\r\n\tthree\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
            }
            "/space" => "HTTP/1.1 200 OK\r\nX-Name : odd\r\nContent-Length: 5\r\n\r\nhello",
            _ => "HTTP/1.1 200 OK\r\nno colon\r\nContent-Length: 5\r\n\r\nhello",
        };
        answer(&mut c, said);
    });
    let got = lines(
        "lines",
        &r#"import http

fn show(path: String) {
  match http.get("http://127.0.0.1:PORT{path}") {
    ok(r) -> print("{r.body} [{r.header_of("x-policy") ?? "none"}]")
    err(Invalid) -> print("refused")
    err(e) -> print("other: {e.message}")
  }
}

fn main() {
  show("/fold")
  show("/space")
  show("/colon")
}
"#
        .replace("PORT", &port.to_string()),
    );
    assert_eq!(got, ["hello [one; two; three]", "refused", "refused"]);
}

#[test]
fn an_address_goes_out_in_one_piece() {
    let port = pretend(|mut c| {
        let head = head_of(&mut c);
        let first = head.lines().next().unwrap_or("").to_string();
        if first.contains("/old") {
            answer(
                &mut c,
                "HTTP/1.1 302 Found\r\nLocation: /fête à Laval?n=a b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
        answer(
            &mut c,
            &format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}",
                first.len()
            ),
        );
    });
    let got = lines(
        "address",
        &r#"import http

fn main() -> ! {
  print(http.get("http://127.0.0.1:PORT/été à Laval.jpg?q=a b")?.body)
  print(http.get("http://127.0.0.1:PORT/a%20b?q=%C3%A9|[x]")?.body)
  print(http.get("http://127.0.0.1:PORT/old")?.body)
}
"#
        .replace("PORT", &port.to_string()),
    );
    assert_eq!(
        got,
        [
            "GET /%C3%A9t%C3%A9%20%C3%A0%20Laval.jpg?q=a%20b HTTP/1.1",
            "GET /a%20b?q=%C3%A9|[x] HTTP/1.1",
            "GET /f%C3%AAte%20%C3%A0%20Laval?n=a%20b HTTP/1.1",
        ]
    );
}

#[test]
fn only_real_redirects_are_followed() {
    let port = pretend(|mut c| {
        let head = head_of(&mut c);
        let first = head.lines().next().unwrap_or("").to_string();
        let code = first
            .split(' ')
            .nth(1)
            .and_then(|p| p[1..].parse::<u16>().ok());
        let said = match code {
            Some(code) => format!(
                "HTTP/1.1 {code} X\r\nLocation: /there\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
            None => format!(
                "HTTP/1.1 200 OK\r\nX-Asked: {first}\r\nConnection: close\r\n{}",
                if first.starts_with("HEAD") {
                    "\r\n"
                } else {
                    "Content-Encoding: x-gzip\r\nContent-Length: 25\r\n\r\n"
                }
            ),
        };
        answer(&mut c, &said);
        if code.is_none() && !first.starts_with("HEAD") {
            let _ = c.write_all(&[
                31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 203, 72, 205, 201, 201, 7, 0, 134, 166, 16, 54, 5,
                0, 0, 0,
            ]);
        }
    });
    let got = lines(
        "redirects",
        &r#"import http

fn main() -> ! {
  for code in [300, 301, 302, 303, 304, 305, 307, 308] {
    let r = http.request().send("HEAD", "http://127.0.0.1:PORT/{code}")?
    print("{code} {r.code} {r.header_of("x-asked") ?? "-"}")
  }
  let r = http.request().send("POST", "http://127.0.0.1:PORT/303")?
  print("{r.header_of("x-asked") ?? "-"} {r.body} {r.header_of("content-encoding") ?? "-"}")
}
"#
        .replace("PORT", &port.to_string()),
    );
    let went = |code: u16| format!("{code} 200 HEAD /there HTTP/1.1");
    let stayed = |code: u16| format!("{code} {code} -");
    assert_eq!(
        got,
        [
            stayed(300),
            went(301),
            went(302),
            went(303),
            stayed(304),
            stayed(305),
            went(307),
            went(308),
            "GET /there HTTP/1.1 hello -".to_string(),
        ]
    );
}

/// Uploads of 30 MB, far more than what a connection holds on its way: to a
/// server that refuses without reading, one that reads a little, one that sends each
/// piece back as it comes, and one that takes all.
#[test]
fn a_server_can_answer_before_it_has_it_all() {
    const SIZE: usize = 30_000_000;
    let port = pretend(|mut c| {
        let head = head_of(&mut c);
        let path = head.split(' ').nth(1).unwrap_or("").to_string();
        let refuse = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 13\r\n\r\nsign in first";
        match path.as_str() {
            "/open" => {
                answer(&mut c, refuse);
                // It neither reads nor closes.
                thread::sleep(Duration::from_secs(8));
            }
            "/little" => {
                let _ = c.read_exact(&mut vec![0; 200_000]);
                answer(&mut c, "HTTP/1.1 100 Continue\r\n\r\n");
                thread::sleep(Duration::from_millis(100));
                answer(&mut c, refuse);
                thread::sleep(Duration::from_secs(8));
            }
            _ => {
                let echo = path == "/echo";
                let length = if echo { SIZE } else { 4 };
                if echo {
                    answer(
                        &mut c,
                        &format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"),
                    );
                }
                let mut part = vec![0; 100_000];
                let mut left = SIZE;
                while left > 0 {
                    let n = c.read(&mut part).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    left -= n;
                    if echo && c.write_all(&part[..n]).is_err() {
                        return;
                    }
                }
                if !echo {
                    // It says that it closes: a POST on a connection that is
                    // closed at that very moment isn't sent again.
                    answer(
                        &mut c,
                        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nkept",
                    );
                }
            }
        }
    });
    let got = lines(
        "uploads",
        &r#"import http
import time

fn main() {
  let photo = "photo.".repeat(5_000_000)
  for path in ["/open", "/little", "/echo", "/all", "/all"] {
    let began = time.now_ms()
    match http.request().timeout(20_000).with_body(photo, "image/jpeg").send("POST", "http://127.0.0.1:PORT{path}") {
      ok(r) -> print("{path} {r.code} {r.body == photo ? "the same" : r.body} {time.now_ms() - began < 6_000}")
      err(e) -> print("{path} {e.message}")
    }
  }
}
"#
        .replace("PORT", &port.to_string()),
    );
    assert_eq!(
        got,
        [
            "/open 401 sign in first true",
            "/little 401 sign in first true",
            "/echo 200 the same true",
            "/all 200 kept true",
            "/all 200 kept true",
        ]
    );
}

// ---------------------------------------------------------------- TLS

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

/// What `openssl s_client` says of the server on `port`; None without OpenSSL
/// (macOS's own, LibreSSL, hasn't the same words).
fn openssl(port: u16, args: &[&str]) -> Option<String> {
    let version = Command::new("openssl").arg("version").output().ok()?;
    if !String::from_utf8_lossy(&version.stdout).starts_with("OpenSSL") {
        return None;
    }
    let mut child = Command::new("openssl")
        .args(["s_client", "-connect", &format!("127.0.0.1:{port}")])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(b"GET / HTTP/1.0\r\n\r\n");
    thread::sleep(Duration::from_millis(400));
    drop(stdin);
    let o = child.wait_with_output().unwrap();
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    ))
}

fn secure(name: &str, serve: &str) -> (Running, u16) {
    let port = free_port();
    let source = format!(
        r#"import http

fn route(req: http.Request) -> http.Response {{
  http.text("secure [{{match req.tls() {{ some(t) -> t.server_name, none -> "?" }}}}]")
}}

fn main() -> ! {{
  let dir = "{}"
  {serve}
}}
"#,
        fixtures().display()
    )
    .replace("PORT", &port.to_string());
    (start(name, &source, port), port)
}

#[test]
fn a_client_without_its_certificate_is_told_so() {
    let (_server, port) = secure(
        "mutual",
        r#"http.serve_tls_clients(PORT, "{dir}/server.pem", "{dir}/server.key", "{dir}/client-ca.pem", route, http.Immediate)"#,
    );
    for version in ["-tls1_2", "-tls1_3"] {
        let Some(said) = openssl(port, &[version]) else {
            skip("openssl", "no OpenSSL");
            return;
        };
        let lower = said.to_lowercase();
        assert!(
            lower.contains("alert certificate required")
                || lower.contains("alert handshake failure"),
            "{version}: {said}"
        );
        assert!(
            !lower.contains("bad record mac") && !lower.contains("reset by peer"),
            "{version}: {said}"
        );
    }
}

/// The same when the server writes before it reads: on TLS 1.2 the connection only ended.
#[test]
fn a_server_that_speaks_first_says_so_too() {
    let port = free_port();
    let source = r#"import tls

fn greet(c: tls.Conn) {
  c.write("hello")
  c.close()
}

fn main() -> ! {
  let l = tls.listen_clients(PORT, "DIR/server.pem", "DIR/server.key", "DIR/client-ca.pem")
  while true {
    match l.accept() {
      some(c) -> spawn greet(c)
      none -> return
    }
  }
}
"#
    .replace("DIR", &fixtures().display().to_string())
    .replace("PORT", &port.to_string());
    let _server = start("first", &source, port);
    for version in ["-tls1_2", "-tls1_3"] {
        let Some(said) = openssl(port, &[version]) else {
            skip("openssl", "no OpenSSL");
            return;
        };
        let lower = said.to_lowercase();
        assert!(
            lower.contains("alert certificate required")
                || lower.contains("alert handshake failure"),
            "{version}: {said}"
        );
    }
}

#[test]
fn old_ciphers_are_refused() {
    let (_server, port) = secure(
        "ciphers",
        r#"http.serve_tls(PORT, "{dir}/server-rsa.pem", "{dir}/server-rsa.key", route)"#,
    );
    let with = |cipher: &str| openssl(port, &["-tls1_2", "-cipher", cipher]);
    for (cipher, good) in [
        ("ECDHE-RSA-AES128-GCM-SHA256", true),
        ("ECDHE-RSA-AES256-GCM-SHA384", true),
        ("ECDHE-RSA-CHACHA20-POLY1305", true),
        ("ECDHE-RSA-AES128-SHA:@SECLEVEL=0", false),
        ("ECDHE-RSA-AES128-SHA256:@SECLEVEL=0", false),
        ("ECDHE-RSA-AES256-SHA384:@SECLEVEL=0", false),
    ] {
        let Some(said) = with(cipher) else {
            skip("openssl", "no OpenSSL");
            return;
        };
        assert_eq!(said.contains("secure ["), good, "{cipher}: {said}");
    }
}

#[test]
fn an_ip_address_is_not_a_name() {
    let (_server, port) = secure(
        "sni",
        r#"http.serve_tls(PORT, "{dir}/server.pem", "{dir}/server.key", route)"#,
    );
    let (_other, other) = secure(
        "sni-other",
        r#"http.serve_tls(PORT, "{dir}/other-name.pem", "{dir}/server.key", route)"#,
    );
    let got = lines(
        "sni-client",
        &format!(
            r#"import http

fn main() -> ! {{
  let trusted = http.with_ca("{}/ca.pem")
  print(trusted.get("https://localhost:{port}/")?.body)
  print(trusted.get("https://127.0.0.1:{port}/")?.body)
  // The certificate is still checked against the address.
  match trusted.get("https://127.0.0.1:{other}/") {{
    ok(r) -> print(r.body)
    err(_) -> print("refused")
  }}
}}
"#,
            fixtures().display()
        ),
    );
    assert_eq!(got, ["secure [localhost]", "secure []", "refused"]);
}

//! The HTTP client (std/http.bx, `http.get(url)` and settings): against BinX's own
//! server, a hand-written raw server (chunked bodies, connection reuse,
//! stale connections), HTTPS with mutual TLS (tests/tls), a CONNECT proxy,
//! and fakes. One BinX program prints a line per check; curl, when
//! installed, checks the server side agrees.

mod ports;
use ports::free_ports;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn binx() -> &'static str {
    env!("CARGO_BIN_EXE_binx")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-httpc-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Runs `src` with these arguments (and environment), checks it ended
/// well, and gives its output.
fn run(dir: &Path, src: &str, args: &[String], envs: &[(&str, &str)]) -> String {
    let o = ended(dir, src, args, envs);
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// The same for one that fails: what it says.
fn refused(dir: &Path, src: &str, args: &[String], envs: &[(&str, &str)]) -> String {
    let o = ended(dir, src, args, envs);
    assert!(!o.status.success());
    String::from_utf8_lossy(&o.stderr).to_string()
}

fn ended(dir: &Path, src: &str, args: &[String], envs: &[(&str, &str)]) -> Output {
    fs::write(dir.join("main.bx"), src).unwrap();
    let mut cmd = Command::new(binx());
    cmd.args(["run", "main.bx"]).args(args).current_dir(dir);
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
    ] {
        cmd.env_remove(name);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// Checks every expected line is in `out`, in order.
fn expect(out: &str, lines: &[&str]) {
    let got: Vec<&str> = out.lines().collect();
    for (i, want) in lines.iter().enumerate() {
        let line = got.get(i).copied().unwrap_or("<missing>");
        if let Some(prefix) = want.strip_suffix('*') {
            assert!(
                line.starts_with(prefix),
                "line {}: want `{want}`, got `{line}`\n{out}",
                i + 1
            );
        } else {
            assert_eq!(line, *want, "line {}\n{out}", i + 1);
        }
    }
    assert_eq!(got.len(), lines.len(), "{out}");
}

const BASICS: &str = r#"import gzip
import http
import json
import os
import process
import time

type City {
  name: String
  population: Int
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/city" -> http.json(City("Montreal", 1_762_949))
    "/echo" -> http.text("{req.method} {req.query_string} {req.header("authorization") ?? "-"} {req.header("content-type") ?? "-"} {req.body}")
    "/agent" -> http.text("{req.header("user-agent") ?? "-"} {req.header("accept") ?? "-"} {req.header("x-city") ?? "-"}")
    "/trace" -> http.text("{req.header("traceparent") ?? "-"} {req.header("baggage") ?? "-"}")
    "/old" -> http.text("moved").status(302).with_header("Location", "/city")
    "/see-other" -> http.text("see").status(303).with_header("Location", "echo")
    "/keep" -> http.text("kept").status(307).with_header("Location", "/echo")
    "/away" -> http.text("away").status(302).with_header("Location", "http://localhost:{os.args()[0]}/echo")
    "/loop" -> http.text("again").status(302).with_header("Location", "/loop")
    "/missing" -> http.text("no").status(404)
    "/denied" -> http.text("no").status(401)
    "/bad" -> http.text("no").status(422)
    "/broken" -> http.text("oops").status(503)
    "/zipped" -> http.bytes(gzip.compress("unpacked fine".to_bytes()), "text/plain").with_header("Content-Encoding", "gzip")
    "/not-zipped" -> http.text("plain").with_header("Content-Encoding", "gzip")
    "/big" -> http.text(List.filled(5000, "x").join(""))
    "/slow" -> {
      time.sleep(1500)
      http.text("late")
    }
    _ -> http.text("?").status(404)
  }
}

fn outcome(r: http.Response!) -> String {
  match r {
    ok(x) -> "{x.code} {x.body}"
    err(e) -> "failed: {e.message}"
  }
}

fn main() -> ! {
  let port = os.args()[0].to_int() ?? 0
  spawn http.serve(port, route)
  time.sleep(300)
  let api = http.base_url("http://127.0.0.1:{port}")

  // Answers and their parts.
  let r = api.get("/city")?
  let c: City? = json.decode(r.body)
  print("{r.code} {r.successful()} {r.failed()} {(c ?? City("?", 0)).name} {r.header_of("Content-Type") ?? "-"} {r.header_of("x-none") ?? "-"}")
  print(api.get("/agent")?.body.starts_with("binx/"))
  print(api.accept_json().with_headers({"X-City": "Laval\r\nX-Evil: 1"}).get("/agent")?.body.contains("application/json LavalX-Evil: 1"))

  // Bodies, queries, credentials.
  print(api.with_token("abc").with_query({"q": "Trois-Rivières & co"}).get("/echo")?.body)
  print(api.with_basic_auth("ana", "s3cret").get("/echo")?.body)
  print(api.post("/echo", City("Laval", 438_366))?.body)
  print(api.put("/echo", [1, 2])?.body)
  print(api.patch("/echo", "x")?.body)
  print(api.with_form({"city": "Québec", "n": "1"}).send("POST", "/echo")?.body)
  print(api.with_body("<a/>", "application/xml").send("post", "/echo")?.body)
  print(api.with_bytes("raw".to_bytes(), "application/octet-stream").send("PUT", "/echo")?.body)
  print(api.delete("/echo")?.body)
  print("head: {api.head("/city")?.code} {api.head("/city")?.body.len()}")
  print(http.get("http://127.0.0.1:{port}/echo?a=1")?.body)
  print(http.with_query({"b": "2"}).get("http://127.0.0.1:{port}/echo?a=1")?.body)

  // Redirects.
  print("302: {outcome(api.get("/old"))}")
  print("303: {outcome(api.with_body("x", "text/plain").send("POST", "/see-other"))}")
  print("307: {outcome(api.with_body("kept body", "text/plain").send("POST", "/keep"))}")
  print("other host: {outcome(api.with_token("secret").get("/away"))}")
  print("not followed: {api.without_redirecting().get("/old")?.code} {api.without_redirecting().get("/old")?.redirect()}")
  print("loop: {api.get("/loop")?.code}")
  print("one hop: {api.max_redirects(1).get("/old")?.code}")

  // Statuses and or_fail.
  let missing = api.get("/missing")?
  print("404: {missing.code} {missing.client_error()} {missing.server_error()}")
  for path in ["/missing", "/denied", "/bad", "/broken", "/city"] {
    match api.get(path)?.or_fail() {
      ok(x) -> print("or_fail {path}: ok {x.code}")
      err(e) -> print("or_fail {path}: {e.message} {kind_of(e)}")
    }
  }

  // Bodies on the wire.
  print("gzip: {api.get("/zipped")?.body}")
  print("not gzip: {outcome(api.get("/not-zipped"))}")
  print("max_size: {outcome(api.max_size(100).get("/big"))}")
  print("under max_size: {api.max_size(5000).get("/big")?.body.len()}")
  print("timeout: {outcome(api.timeout(400).get("/slow"))}")
  let start = time.now_ms()
  print("retry: {api.retry(2, 100).get("/broken")?.code} {time.now_ms() - start >= 200}")
  print("refused: {outcome(http.get("http://127.0.0.1:1/"))}")
  print("retry refused: {outcome(http.retry(1, 10).get("http://127.0.0.1:1/"))}")

  // URLs.
  print(outcome(http.get("/relative")))
  print(outcome(http.get("ftp://example.com/")))
  print(outcome(http.get("http://user:pw@example.com/")))
  print(outcome(http.get("http://example.com:99999/")))
  print(outcome(http.get("http:///x")))
  print(api.get("echo")?.code)
  print(http.base_url("http://127.0.0.1:{port}/").get("/city")?.code)
  print(outcome(http.get("http://[::1]:{port}/city#top")))

  // Many at once.
  for one in http.pool([api.call("GET", "/city"), api.call("GET", "/missing"), api.with_body("p", "text/plain").call("POST", "/echo"), http.request().call("GET", "http://127.0.0.1:1/")]) {
    print("pool: {outcome(one)}")
  }
  print("pool of none: {http.pool([]).len()}")

  // The trace goes with every request.
  process.put("trace.id", "4bf92f3577b34da6a3ce929d0e0e4736")
  process.put("trace.span", "00f067aa0ba902b7")
  process.put("trace.baggage", "city=Montreal")
  let t = api.get("/trace")?.body
  // The request's own span, a child of the process's: a new id, not the parent's.
  print("trace: {t.starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-")} {not t.contains("00f067aa0ba902b7") and t.split(" ")[0].len() == 55} {t.ends_with("-01 city=Montreal")}")
  process.put("trace.sampled", "0")
  print("unsampled: {api.get("/trace")?.body.contains("-00 ")}")
  process.put("trace.report", "1")
  let spans: Channel[http.ClientSpan] = channel_named("binx.http.client")
  let _ = api.get("/missing?token=x")?
  match spans.receive_within(1000).value() {
    some(s) -> print("span: {s.method} {s.url} {s.code} {s.parent} {s.end_ns >= s.start_ns} {s.traceparent.len()}")
    none -> print("span: none")
  }
  let _ = http.get("http://127.0.0.1:1/") catch e { http.Response(code: 0, content_type: "", body: "", headers: []) }
  match spans.receive_within(1000).value() {
    some(s) -> print("failed span: {s.code} {s.failure.contains("refused")}")
    none -> print("failed span: none")
  }
  process.remove("trace.report")
  process.remove("trace.id")

  // Fakes: no request leaves, in this process and the ones it starts.
  http.fake({
    "api.example.com/orders/*": http.json(City("Gatineau", 291_041)),
    "api.example.com/down": http.text("down").status(503),
  })
  print("fake: {outcome(http.get("https://api.example.com/orders/7"))}")
  print("fake: {outcome(http.get("https://api.example.com/down"))}")
  print("stray: {outcome(http.with_token("t").post("https://elsewhere.test/x", City("Lévis", 1)))}")
  let done: Channel[String] = channel()
  spawn faked_elsewhere(done)
  print("in a spawned process: {done.receive() ?? "-"}")
  http.assert_sent(fn(s: http.Sent) => s.url.ends_with("/orders/7"))
  http.assert_sent(fn(s: http.Sent) => s.method == "POST" and s.body.contains("Lévis") and (s.headers["Authorization"] ?? "") == "Bearer t")
  http.assert_not_sent(fn(s: http.Sent) => s.method == "DELETE")

  // Every setting and verb also starts a request: `http.timeout(..)`.
  let o = "https://api.example.com/orders/1"
  let started = [
    http.with_headers({"X-City": "Montreal"}).get(o),
    http.with_basic_auth("ana", "pw").get(o),
    http.accept("text/csv").get(o),
    http.accept_json().get(o),
    http.with_body("hi", "text/plain").send("POST", o),
    http.with_bytes("hi".to_bytes(), "application/octet-stream").send("PUT", o),
    http.with_json(City("Laval", 1)).send("PATCH", o),
    http.with_form({"a": "1"}).send("POST", o),
    http.timeout(5_000).get(o),
    http.connect_timeout(2_000).get(o),
    http.without_redirecting().get(o),
    http.max_redirects(1).get(o),
    http.max_size(1_000_000).get(o),
    http.with_cert("none.pem", "none.key").get(o),
    http.head(o),
    http.delete(o),
    http.post(o, City("Québec", 1)),
    http.put(o, City("Québec", 2)),
    http.patch(o, City("Québec", 3)),
    http.send("OPTIONS", o),
  ]
  var good = 0
  for r in started {
    if outcome(r).starts_with("200") {
      good += 1
    }
  }
  print("started: {good} of {started.len()}")
  http.assert_sent(fn(s: http.Sent) => (s.headers["X-City"] ?? "") == "Montreal")
  http.assert_sent(fn(s: http.Sent) => (s.headers["Accept"] ?? "") == "text/csv")
  http.assert_sent(fn(s: http.Sent) => s.method == "DELETE")
  http.assert_sent(fn(s: http.Sent) => s.method == "OPTIONS")
  print("sent: {http.sent().len()}")
  http.stop_faking()
  print("after faking: {http.sent().len()} {outcome(api.get("/city")).starts_with("200")}")
  http.stop_faking()
  os.exit(0)
}

fn faked_elsewhere(done: Channel[String]) {
  done.send(outcome(http.get("https://api.example.com/orders/8")))
}

fn kind_of(e: Error) -> String {
  match e.kind {
    NotFound -> "NotFound"
    Invalid -> "Invalid"
    Unauthorized -> "Unauthorized"
    Forbidden -> "Forbidden"
    Conflict -> "Conflict"
    Unavailable -> "Unavailable"
    Failed -> "Failed"
  }
}
"#;

#[test]
fn requests_answers_and_fakes() {
    let d = temp("basics");
    let port = free_ports(1)[0];
    let out = run(&d, BASICS, &[port.to_string()], &[]);
    let echo = |m: &str, rest: &str| format!("{m} {rest}");
    expect(
        &out,
        &[
            "200 true false Montreal application/json -",
            "true",
            "true",
            "GET q=Trois-Rivi%C3%A8res%20%26%20co Bearer abc - ",
            "GET  Basic YW5hOnMzY3JldA== - ",
            &echo(
                "POST",
                r#" - application/json {"name":"Laval","population":438366}"#,
            ),
            "PUT  - application/json [1,2]",
            r#"PATCH  - application/json "x""#,
            "POST  - application/x-www-form-urlencoded city=Qu%C3%A9bec&n=1",
            "POST  - application/xml <a/>",
            "PUT  - application/octet-stream raw",
            "DELETE  - - ",
            "head: 200 0",
            "GET a=1 - - ",
            "GET a=1&b=2 - - ",
            r#"302: 200 {"name":"Montreal","population":1762949}"#,
            "303: 200 GET  - - ",
            "307: 200 POST  - text/plain kept body",
            "other host: 200 GET  - - ",
            "not followed: 302 true",
            "loop: 302",
            "one hop: 200",
            "404: 404 true false",
            "or_fail /missing: HTTP 404 Not Found NotFound",
            "or_fail /denied: HTTP 401 Unauthorized Unauthorized",
            "or_fail /bad: HTTP 422 Unprocessable Content Invalid",
            "or_fail /broken: HTTP 503 Service Unavailable Unavailable",
            "or_fail /city: ok 200",
            "gzip: unpacked fine",
            "not gzip: failed: the answer says gzip, but isn't*",
            "max_size: failed: the answer is 5000 bytes, more than the 100 allowed (max_size)",
            "under max_size: 5000",
            "timeout: failed: no complete answer in time (timeout)",
            "retry: 503 true",
            "refused: failed: could not connect to 127.0.0.1:1*",
            "retry refused: failed: could not connect to 127.0.0.1:1*",
            "failed: /relative isn't a full URL, and no base_url was set",
            "failed: not an http:// or https:// URL: ftp://example.com/",
            "failed: put credentials in with_basic_auth, not in the URL: http://example.com/",
            "failed: the port in http://example.com:99999/ isn't a number from 1 to 65535",
            "failed: no host in http:///x",
            "200",
            "200",
            "*",
            r#"pool: 200 {"name":"Montreal","population":1762949}"#,
            "pool: 404 no",
            "pool: 200 POST  - text/plain p",
            "pool: failed: could not connect to 127.0.0.1:1*",
            "pool of none: 0",
            "trace: true true true",
            "unsampled: true",
            "span: GET http://127.0.0.1:*",
            "failed span: 0 true",
            r#"fake: 200 {"name":"Gatineau","population":291041}"#,
            "fake: 503 down",
            "stray: failed: http.fake has no response for POST https://elsewhere.test/x",
            r#"in a spawned process: 200 {"name":"Gatineau","population":291041}"#,
            "started: 20 of 20",
            "sent: 24",
            "after faking: 0 true",
        ],
    );
    // The span leaves the query out (it can hold secrets) and names its parent.
    let span = out.lines().find(|l| l.starts_with("span: ")).unwrap();
    assert!(
        span.ends_with("/missing 404 00f067aa0ba902b7 true 55"),
        "{span}"
    );
    let _ = fs::remove_dir_all(&d);
}

/// A raw server, written by hand: it counts connections, answers in
/// chunks, and closes kept connections when asked, so reuse and the
/// retry on a stale connection are seen from the outside.
const WIRE: &str = r#"import http
import net
import os
import time

fn serve(l: net.Listener, counts: Channel[String]) {
  while true {
    let c = l.accept() ?? panic("accept")
    counts.send("conn")
    spawn talk(c)
  }
}

// Answers requests on one connection until it closes. "/chunks" answers
// in chunks (with an extension and a trailer); "/close-after" answers,
// then closes; "/no-length" answers without a length and closes;
// "/continue" sends 100 Continue first.
fn talk(c: net.Conn) {
  var buf = ""
  while true {
    match c.read_within(5000) {
      some(more) -> buf = buf + more
      none -> {
        c.close()
        return
      }
    }
    while buf.contains("\r\n\r\n") {
      let end = (buf.find("\r\n\r\n") ?? 0) + 4
      let head = buf.slice(0, end)
      buf = buf.slice(end, buf.len())
      let path = head.split(" ")[1]
      if path == "/chunks" {
        let _ = c.write("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n5;note=x\r\nMontr\r\n")
        time.sleep(50)
        let _ = c.write("A\r\neal, Quebe\r\n1\r\nc\r\n0\r\nX-Trailer: 1\r\n\r\n")
      } else if path == "/close-after" {
        let _ = c.write("HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nbye!")
        c.close()
        return
      } else if path == "/no-length" {
        let _ = c.write("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nuntil the end")
        c.close()
        return
      } else if path == "/continue" {
        let _ = c.write("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
      } else if path == "/bad-chunk" {
        let _ = c.write("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n")
      } else if path == "/huge-chunks" {
        let _ = c.write("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n400\r\n" + List.filled(1024, "y").join("") + "\r\n0\r\n\r\n")
      } else if path == "/cut" {
        let _ = c.write("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nonly part")
        c.close()
        return
      } else if path == "/not-http" {
        let _ = c.write("SSH-2.0-OpenSSH\r\n\r\n")
        c.close()
        return
      } else if path == "/old-http" {
        let _ = c.write("HTTP/1.0 200 OK\r\nContent-Length: 3\r\n\r\nold")
      } else {
        let _ = c.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
      }
    }
  }
}

// The failure's message, or the body.
fn why(r: http.Response!) -> String {
  match r {
    ok(x) -> x.body
    err(e) -> e.message
  }
}

fn count(counts: Channel[String]) -> Int {
  var n = 0
  while true {
    match counts.receive_within(100).value() {
      some(_) -> n += 1
      none -> return n
    }
  }
}

fn main() -> ! {
  let port = os.args()[0].to_int() ?? 0
  let l = net.listen(port) ?? panic("listen")
  let counts: Channel[String] = channel()
  spawn serve(l, counts)
  let api = http.base_url("http://127.0.0.1:{port}")

  // Kept connections: three requests, one connection.
  for _ in 0..3 {
    let _ = api.get("/")?
  }
  print("three requests, connections: {count(counts)}")

  print("chunks: {api.get("/chunks")?.body}")
  print("reused after chunks: {api.get("/")?.body} {count(counts)}")

  // The server closes after answering: the next request finds the kept
  // connection dead and goes again on a new one, by itself.
  print("close-after: {api.get("/close-after")?.body}")
  print("after a close: {api.get("/")?.body} {count(counts)}")

  print("no length: {api.get("/no-length")?.body}")
  print("100 Continue: {api.get("/continue")?.body}")
  print(why(api.get("/bad-chunk")))
  print(why(api.max_size(100).get("/huge-chunks")))
  print(why(api.get("/cut")))
  print(why(api.get("/not-http")))
  print("HTTP/1.0: {api.get("/old-http")?.body}")
  os.exit(0)
}
"#;

#[test]
fn the_wire() {
    let d = temp("wire");
    let port = free_ports(1)[0];
    let out = run(&d, WIRE, &[port.to_string()], &[]);
    expect(
        &out,
        &[
            "three requests, connections: 1",
            "chunks: Montreal, Quebec",
            "reused after chunks: hi 0",
            "close-after: bye!",
            "after a close: hi 1",
            "no length: until the end",
            "100 Continue: ok",
            "a chunk's size isn't hexadecimal: zz",
            "the answer is more than the 100 bytes allowed (max_size)",
            "the server closed the connection in the middle of its answer",
            "the server's answer isn't HTTP",
            "HTTP/1.0: old",
        ],
    );
    let _ = fs::remove_dir_all(&d);
}

/// HTTPS: the server's certificate checked against tests/tls/ca.pem, a
/// client certificate for a server that requires one, and a CONNECT proxy
/// in between (HTTPS_PROXY), skipped for hosts in NO_PROXY.
#[test]
fn https_mutual_tls_and_proxies() {
    let d = temp("secure");
    let dir = fixtures();
    let p = free_ports(3);
    let src = format!(
        r#"import http
import net
import os
import time
import tls

fn route(req: http.Request) -> http.Response {{
  http.text("secure {{req.path}}")
}}

fn mtls_server(l: tls.Listener) {{
  for _ in 0..2 {{
    let c = l.accept() ?? panic("accept")
    match c.read_within(5000) {{
      some(_) -> {{
        let _ = c.write("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npaid")
      }}
      none -> {{}}
    }}
    c.close()
  }}
}}

// A CONNECT proxy: reads the CONNECT line, connects, answers 200, then
// copies bytes both ways. Counts the tunnels it made.
fn proxy(l: net.Listener, tunnels: Channel[String]) {{
  while true {{
    let c = l.accept() ?? panic("accept")
    spawn tunnel(c, tunnels)
  }}
}}

fn tunnel(c: net.Conn, tunnels: Channel[String]) {{
  let hello = c.read_within(5000) ?? ""
  let target = hello.split(" ")[1]
  let parts = target.split(":")
  let up = net.connect(parts[0], parts[1].to_int() ?? 0) catch e {{
    let _ = c.write("HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
    c.close()
    return
  }}
  tunnels.send(target)
  let _ = c.write("HTTP/1.1 200 Connection established\r\n\r\n")
  spawn pipe(up, c)
  pipe(c, up)
}}

fn pipe(from: net.Conn, to: net.Conn) {{
  while true {{
    match from.read_bytes() {{
      some(b) -> {{
        if not to.write_bytes(b) {{
          break
        }}
      }}
      none -> break
    }}
  }}
  to.close()
}}

fn count(c: Channel[String]) -> Int {{
  var n = 0
  while true {{
    match c.receive_within(100).value() {{
      some(_) -> n += 1
      none -> return n
    }}
  }}
}}

fn main() -> ! {{
  let dir = "{dir}"
  spawn http.serve_tls({web}, "{{dir}}/server.pem", "{{dir}}/server.key", route)
  let ml = tls.listen_clients({mtls}, "{{dir}}/server.pem", "{{dir}}/server.key", "{{dir}}/client-ca.pem") catch e {{
    panic(e.message)
  }}
  spawn mtls_server(ml)
  time.sleep(300)

  let secure = http.with_ca("{{dir}}/ca.pem")
  if os.args().len() > 0 {{
    // Run with HTTPS_PROXY set: the request goes through the tunnel.
    let pl = net.listen({proxy}) ?? panic("listen")
    let tunnels: Channel[String] = channel()
    spawn proxy(pl, tunnels)
    print("through the proxy: {{secure.get("https://localhost:{web}/c")?.body}} {{count(tunnels)}}")
    os.exit(0)
  }}
  print(secure.get("https://localhost:{web}/a")?.body)
  print(secure.get("https://localhost:{web}/b")?.body)
  match http.get("https://localhost:{web}/") {{
    ok(_) -> print("trusted?")
    err(e) -> print(e.message.contains("trusted certificate authority"))
  }}

  print(secure.with_cert("{{dir}}/client.pem", "{{dir}}/client.key").get("https://localhost:{mtls}/pay")?.body)
  print((secure.get("https://localhost:{mtls}/pay") catch e {{ http.Response(code: 0, content_type: "", body: "refused", headers: []) }}).body)

  os.exit(0)
}}
"#,
        dir = dir.display(),
        web = p[0],
        mtls = p[1],
        proxy = p[2],
    );
    let out = run(&d, &src, &[], &[]);
    expect(&out, &["secure /a", "secure /b", "true", "paid", "refused"]);

    // Through a proxy (HTTPS_PROXY): a tunnel, then TLS with the server.
    let via = format!("http://127.0.0.1:{}", p[2]);
    let out = run(&d, &src, &["proxy".into()], &[("HTTPS_PROXY", &via)]);
    expect(&out, &["through the proxy: secure /c 1"]);

    // A proxy to be asked over TLS: refused, never asked in the clear with the password.
    let out = refused(
        &d,
        &src,
        &["proxy".into()],
        &[("HTTPS_PROXY", "https://ana:secret@127.0.0.1:9")],
    );
    assert!(
        out.contains("the proxy setting https://127.0.0.1:9 asks for an encrypted connection")
            && !out.contains("secret"),
        "{out}"
    );
    // NO_PROXY lists the host: straight to it, no tunnel.
    let out = run(
        &d,
        &src,
        &["proxy".into()],
        &[
            ("HTTPS_PROXY", &via),
            ("NO_PROXY", "example.com,.localhost,localhost"),
        ],
    );
    expect(&out, &["through the proxy: secure /c 0"]);
    let _ = fs::remove_dir_all(&d);
}

/// Under the simulated network (binx test --seeds, then --faults all):
/// every request ends with the right answer or a clean failure.
const UNDER_FAULTS: &str = r#"// The HTTP client against a BinX server under the simulated network:
// with --faults, every outcome must be an answer or a clean failure,
// never a hang or a wrong body.

import http
import time

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/big" -> http.text(List.filled(3000, "m").join(""))
    _ -> http.text("bonjour {req.body}")
  }
}

fn test_client_under_faults() {
  spawn http.serve(8181, route)
  time.sleep(50)
  let api = http.base_url("http://localhost:8181").timeout(3000).retry(2, 10)
  for i in 0..5 {
    match api.with_body("{i}", "text/plain").send("POST", "/") {
      ok(r) -> assert_eq(r.body, "bonjour {i}")
      err(e) -> assert(e.message.len() > 0)
    }
    match api.get("/big") {
      ok(r) -> assert_eq(r.body.len(), 3000)
      err(e) -> assert(e.message.len() > 0)
    }
  }
}
"#;

#[test]
fn under_network_faults() {
    let d = temp("faults");
    fs::write(d.join("client_test.bx"), UNDER_FAULTS).unwrap();
    for extra in [&[][..], &["--faults", "all"][..]] {
        let o = Command::new(binx())
            .args(["test", "--seeds", "30"])
            .args(extra)
            .arg("client_test.bx")
            .current_dir(&d)
            .output()
            .unwrap();
        let out = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(
            o.status.success() && out.contains("1 passed"),
            "{extra:?}\n{out}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

//! Request bodies over a real connection: chunks that arrive a byte at a
//! time, several requests sent together, a big upload, and requests whose
//! end is ambiguous, which must never let a hidden second request through.
//! (Which requests are refused: tests/regressions/http_bodies.bx.)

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

const SERVER: &str = r#"import http

fn route(req: http.Request) -> http.Response {
  if req.body.len() > 1000 {
    return http.text("{req.path} {req.body.len()} bytes")
  }
  http.text("{req.path} [{req.body}]")
}

fn main() -> ! {
  http.serve_with(PORT, route, http.Immediate)?
}
"#;

fn bodies(answers: &str) -> Vec<&str> {
    answers
        .split("HTTP/1.1 ")
        .skip(1)
        .map(|a| a.split_once("\r\n\r\n").map_or("", |(_, b)| b))
        .collect()
}

#[test]
fn bodies_arrive_whole_and_no_request_hides_in_one() {
    // Below 32768: never the local end of someone's outgoing connection.
    let port = (20000..32000)
        .find(|p| TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap();
    let dir = std::env::temp_dir().join(format!("binx-http-bodies-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("server.bx");
    std::fs::write(&file, SERVER.replace("PORT", &port.to_string())).unwrap();
    let exe = dir.join("server");
    let st = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let _server = Kill(Command::new(&exe).spawn().unwrap());

    let connect = || {
        let start = Instant::now();
        loop {
            if let Ok(c) = TcpStream::connect(("127.0.0.1", port)) {
                c.set_nodelay(true).unwrap();
                c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                return c;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no server on {port}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Sends `pieces`, one write each, and reads until the server closes.
    let ask = |pieces: &[&[u8]], pause: u64| {
        let mut c = connect();
        for p in pieces {
            // It may have refused the request already, and closed.
            if c.write_all(p).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(pause));
        }
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    };
    let last = "GET /last HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";

    // Chunks a byte at a time, then another request on the connection.
    let slow = format!(
        "POST /slow HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n\
         7\r\nQuebec,\r\n6;x=1\r\n Laval\r\n0\r\nX: y\r\n\r\n{last}"
    );
    let bytes: Vec<&[u8]> = slow.as_bytes().chunks(1).collect();
    assert_eq!(
        bodies(&ask(&bytes, 1)),
        ["/slow [Quebec, Laval]", "/last []"]
    );

    // Three requests in one write: with chunks, with a length, without.
    let together = format!(
        "POST /a HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n\
         POST /b HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\nbb{last}"
    );
    assert_eq!(
        bodies(&ask(&[together.as_bytes()], 0)),
        ["/a [a]", "/b [bb]", "/last []"]
    );

    // 3 MB in chunks of 1000 bytes.
    let mut big = b"POST /big HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..3000 {
        big.extend_from_slice(b"3e8\r\n");
        big.extend_from_slice(&[b'x'; 1000]);
        big.extend_from_slice(b"\r\n");
    }
    big.extend_from_slice(b"0\r\n\r\n");
    big.extend_from_slice(last.as_bytes());
    assert_eq!(bodies(&ask(&[&big], 0)), ["/big 3000000 bytes", "/last []"]);

    // Each hides a second request from a server that reads it wrong. The
    // first is one request, whose body looks like another; the others are
    // refused, and the connection closes before what follows is read.
    let inside = "GET /hidden HTTP/1.1\r\nHost: x\r\n\r\n";
    let whole = format!(
        "POST /a HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{inside}\r\n0\r\n\r\n{last}",
        inside.len()
    );
    let answers = ask(&[whole.as_bytes()], 0);
    assert_eq!(answers.matches("HTTP/1.1 200").count(), 2, "{answers}");
    for headers in [
        "Transfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n",
        "Content-Length: 0\r\nContent-Length: 34\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n",
        "Transfer-Encoding: x\r\n\r\n",
        "X: a\nContent-Length: 34\r\n\r\n",
    ] {
        let raw = format!("POST /a HTTP/1.1\r\nHost: x\r\n{headers}{inside}");
        let answers = ask(&[raw.as_bytes()], 0);
        assert!(answers.starts_with("HTTP/1.1 400"), "{headers}: {answers}");
        assert!(!answers.contains("/hidden"), "{headers}: {answers}");
    }

    // A client that asks whether to send its body (Expect: 100-continue)
    // is told to, before it sends any of it. It used to wait in vain.
    let exchange = |head: &str, body: &str| {
        let mut c = connect();
        c.write_all(head.as_bytes()).unwrap();
        let mut first = [0u8; 4096];
        let n = c.read(&mut first).unwrap();
        c.write_all(body.as_bytes()).unwrap();
        let mut rest = Vec::new();
        let _ = c.read_to_end(&mut rest);
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (text(&first[..n]), text(&rest))
    };
    let expect = "Host: x\r\nConnection: close\r\nExpect: 100-Continue\r\n";
    let go_on = "HTTP/1.1 100 Continue\r\n\r\n";
    let (first, rest) = exchange(
        &format!("POST /e HTTP/1.1\r\n{expect}Content-Length: 5\r\n\r\n"),
        "Laval",
    );
    assert_eq!((first.as_str(), bodies(&rest)), (go_on, vec!["/e [Laval]"]));
    let (first, rest) = exchange(
        &format!("POST /e HTTP/1.1\r\n{expect}Transfer-Encoding: chunked\r\n\r\n"),
        "5\r\nLaval\r\n0\r\n\r\n",
    );
    assert_eq!((first.as_str(), bodies(&rest)), (go_on, vec!["/e [Laval]"]));
    // One too big is refused at once, before the client sends it.
    let (first, _) = exchange(
        &format!("POST /e HTTP/1.1\r\n{expect}Content-Length: 99999999\r\n\r\n"),
        "",
    );
    assert!(first.starts_with("HTTP/1.1 413"), "{first}");
    // Not for one that sends its body without waiting, has none, or speaks
    // HTTP/1.0, which has no such answer.
    for (raw, pause) in [
        (
            format!("POST /e HTTP/1.1\r\n{expect}Content-Length: 5\r\n\r\nLav|al"),
            50,
        ),
        (format!("GET /e HTTP/1.1\r\n{expect}\r\n"), 0),
        (
            format!("POST /e HTTP/1.0\r\n{expect}Content-Length: 5\r\n\r\n|Laval"),
            50,
        ),
    ] {
        let pieces: Vec<&[u8]> = raw.split('|').map(str::as_bytes).collect();
        let answer = ask(&pieces, pause);
        assert!(answer.starts_with("HTTP/1.1 200"), "{raw}: {answer}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A handler that gives a 204 or a 304 a body, a visitor's text: the body was
/// sent, and a proxy, which knows that these have none, read it as the answer
/// to the next visitor's request.
#[test]
fn an_answer_without_a_body_has_none() {
    let dir = std::env::temp_dir().join(format!("binx-http-nobody-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = (25000..32000)
        .find(|p| TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap();
    std::fs::write(
        dir.join("main.bx"),
        r#"import http

fn answer(req: http.Request) -> http.Response {
  match req.path {
    "/204" -> http.text(req.body).status(204)
    "/304" -> http.text(req.body).status(304)
    "/200" -> http.text(req.body)
    _ -> http.text("the answer of {req.path}")
  }
}

fn main() -> ! {
  http.serve_with(PORT, answer, http.Immediate)?
}
"#
        .replace("PORT", &port.to_string()),
    )
    .unwrap();
    let st = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(&dir)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let _server = Kill(Command::new(dir.join("main")).spawn().unwrap());
    let began = Instant::now();
    let forged = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nFORGED";
    for path in ["/204", "/304", "/200"] {
        let mut c = loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(c) => break c,
                Err(_) => assert!(began.elapsed() < Duration::from_secs(10)),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let ask = format!(
            "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{forged}\
             GET /home HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            forged.len()
        );
        c.write_all(ask.as_bytes()).unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        // Read as a proxy does.
        let (head, rest) = said.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with(&format!("HTTP/1.1 {}", &path[1..])),
            "{head}"
        );
        let rest = if path == "/200" {
            rest.strip_prefix(forged).expect("a 200 keeps its body")
        } else {
            assert!(!head.to_lowercase().contains("content-length"), "{head}");
            rest
        };
        assert_eq!(bodies(rest), ["the answer of /home"], "{path}: {said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server on a free port, built in `dir`, and the first connection to it.
fn started(dir: &std::path::Path, source: &str) -> (Kill, u16) {
    std::fs::create_dir_all(dir).unwrap();
    // (Each test its own hundred: they run at the same time.)
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(26000);
    let from = NEXT.fetch_add(100, std::sync::atomic::Ordering::Relaxed);
    let port = (from..32000)
        .find(|p| TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap();
    std::fs::write(
        dir.join("main.bx"),
        source.replace("PORT", &port.to_string()),
    )
    .unwrap();
    let st = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let server = Command::new(dir.join("main"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let server = Kill(server);
    let began = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(began.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    (server, port)
}

/// How long the processor worked for a program so far, in seconds.
fn worked(pid: u32) -> f64 {
    if cfg!(target_os = "linux") {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let rest: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
        return (rest[11].parse::<f64>().unwrap() + rest[12].parse::<f64>().unwrap()) / 100.0;
    }
    let o = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
    text.split(':')
        .fold(0.0, |t, part| t * 60.0 + part.parse::<f64>().unwrap())
}

/// An upload comes in small pieces, and each was added to a copy of all that was
/// here: 8 MB took seconds of a core, and a few ordinary ones at once all of them.
#[test]
fn a_big_upload_in_small_pieces_costs_little() {
    let dir = std::env::temp_dir().join(format!("binx-http-pieces-{}", std::process::id()));
    let names = r#"  if req.path == "/file" {
    let up = req.file("f") ?? panic("no file")
    return http.text("[{up.name}] {up.data.len()}")
  }
  http.text("{req.path} [{req.body}]")"#;
    let (server, port) = started(
        &dir,
        &SERVER.replace("  http.text(\"{req.path} [{req.body}]\")", names),
    );

    // `café.jpg` from a program that doesn't write UTF-8: the file was dropped.
    let form = b"--B\r\nContent-Disposition: form-data; name=\"f\"; filename=\"caf\xe9.jpg\"\r\n\r\nlaval\r\n--B--\r\n";
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        c,
        "POST /file HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary=B\r\nContent-Length: {}\r\n\r\n",
        form.len()
    )
    .unwrap();
    c.write_all(form).unwrap();
    let mut said = String::new();
    c.read_to_string(&mut said).unwrap();
    assert!(said.ends_with("[caf\u{fffd}.jpg] 5"), "{said}");

    const SIZE: usize = 12_000_000;
    let piece = vec![b'z'; 1400];
    for chunked in [false, true] {
        let before = worked(server.0.id());
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_nodelay(true).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let how = match chunked {
            true => "Transfer-Encoding: chunked".to_string(),
            false => format!("Content-Length: {SIZE}"),
        };
        write!(
            c,
            "POST /up HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{how}\r\n\r\n"
        )
        .unwrap();
        // One chunk of the whole size too: what came of it was copied as often.
        if chunked {
            write!(c, "{SIZE:x}\r\n").unwrap();
        }
        let mut left = SIZE;
        while left > 0 {
            let n = left.min(piece.len());
            c.write_all(&piece[..n]).unwrap();
            left -= n;
            // As from a network: each piece by itself.
            let now = Instant::now();
            while now.elapsed() < Duration::from_micros(60) {
                std::hint::spin_loop();
            }
        }
        if chunked {
            c.write_all(b"\r\n0\r\n\r\n").unwrap();
        }
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        assert!(said.ends_with(&format!("/up {SIZE} bytes")), "{said}");
        let cost = worked(server.0.id()) - before;
        assert!(
            cost < 1.0,
            "chunked {chunked}: {cost} seconds of work for 12 MB"
        );
    }
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// At a shutdown, connections between two requests close at once, and nobody's
/// request is answered once `serve` has returned: what answers it may be closed.
#[test]
fn a_shutdown_closes_who_only_waits() {
    let dir = std::env::temp_dir().join(format!("binx-http-waits-{}", std::process::id()));
    let (mut server, port) = started(
        &dir,
        r#"import http
import time

fn route(req: http.Request) -> http.Response {
  if req.path == "/slow" {
    time.sleep(1_500)
  }
  http.text("answer {req.path}")
}

fn main() -> ! {
  http.serve(PORT, route)
  print("returned")
  time.sleep(2_000)
}
"#,
    );
    let connect = || {
        let c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c
    };
    let mut buf = [0; 999];
    // One that has had an answer, one whose request isn't whole, and one that
    // waits for a slow answer.
    let mut idle = connect();
    idle.write_all(b"GET /a HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let n = idle.read(&mut buf).unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).ends_with("answer /a"));
    let mut half = connect();
    half.write_all(b"GET /b HTTP/1.1\r\nHo").unwrap();
    let mut slow = connect();
    slow.write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let began = Instant::now();
    let st = Command::new("kill")
        .arg(server.0.id().to_string())
        .status()
        .unwrap();
    assert!(st.success());

    assert_eq!(idle.read(&mut buf).unwrap(), 0, "the idle one stays open");
    assert!(
        began.elapsed() < Duration::from_millis(1_000),
        "the idle one closed only after {:?}",
        began.elapsed()
    );
    let mut said = String::new();
    slow.read_to_string(&mut said).unwrap();
    assert!(
        said.ends_with("answer /slow") && said.contains("Connection: close"),
        "{said}"
    );
    std::thread::sleep(Duration::from_millis(300));
    let _ = half.write_all(b"st: x\r\n\r\n");
    let n = half.read(&mut buf).unwrap_or(0);
    let said = String::from_utf8_lossy(&buf[..n]);
    assert!(
        n == 0 || said.starts_with("HTTP/1.1 408"),
        "answered after the end: {said}"
    );
    assert!(server.0.wait().unwrap().success());
    let mut out = String::new();
    server
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out, "returned\n");
    let _ = std::fs::remove_dir_all(&dir);
}

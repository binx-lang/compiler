//! Answers that don't stay in memory: `sink` (a file) and `each_part` (a
//! function), and the time a big answer takes. The server is written here,
//! so it can break off, fall silent, or send more than it said.

mod ports;
use ports::free_port;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-download-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The path of the next request on `s`, and its whole head.
fn next_request(s: &mut TcpStream) -> Option<(String, String)> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).ok()? == 0 {
            return None;
        }
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    Some((head.split(' ').nth(1)?.to_string(), head))
}

/// Answers by path. The connection stays open unless the answer needs its end.
fn answer(s: &mut TcpStream) -> Option<()> {
    let (path, head) = next_request(s)?;
    let send = |s: &mut TcpStream, t: &str| s.write_all(t.as_bytes()).ok();
    let pause = |ms| thread::sleep(Duration::from_millis(ms));
    let ok = "HTTP/1.1 200 OK\r\n";
    match path.as_str() {
        "/sized" => send(s, &format!("{ok}Content-Length: 8\r\n\r\nMontreal"))?,
        "/chunks" => {
            // Cut everywhere: inside a size, a chunk, and its end.
            for part in [
                ok,
                "Transfer-Encoding: chunked\r\n\r\n",
                "4",
                "\r\nMo",
                "nt\r",
                "\n4\r\nreal\r\n0\r\n",
                "\r\n",
            ] {
                send(s, part)?;
                pause(20);
            }
        }
        "/to-the-end" => {
            send(s, &format!("{ok}\r\nMontreal"))?;
            return None;
        }
        "/none" => send(s, "HTTP/1.1 204 No Content\r\n\r\n")?,
        "/missing" => send(
            s,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 7\r\n\r\nno file",
        )?,
        "/moved" => send(
            s,
            "HTTP/1.1 302 Found\r\nLocation: /sized\r\nContent-Length: 4\r\n\r\ngone",
        )?,
        "/slow" => {
            send(s, &format!("{ok}Content-Length: 8\r\n\r\n"))?;
            for c in "Montreal".chars() {
                pause(150);
                send(s, &c.to_string())?;
            }
        }
        "/silent" => {
            send(s, &format!("{ok}Content-Length: 8\r\n\r\nMon"))?;
            pause(10_000);
        }
        "/cut" => {
            send(s, &format!("{ok}Content-Length: 8\r\n\r\nMon"))?;
            return None;
        }
        "/long-chunk" => {
            send(
                s,
                &format!("{ok}Transfer-Encoding: chunked\r\n\r\n2\r\nMontreal\r\n0\r\n\r\n"),
            )?;
        }
        "/big-chunk" => {
            send(
                s,
                &format!("{ok}Transfer-Encoding: chunked\r\n\r\n7fffffffffffff\r\nMon"),
            )?;
        }
        "/extra" => send(s, &format!("{ok}Content-Length: 3\r\n\r\nMontreal"))?,
        "/asks" => {
            let line = head
                .lines()
                .find(|l| l.starts_with("Accept-Encoding"))
                .unwrap_or("nothing");
            send(
                s,
                &format!(
                    "{ok}Content-Encoding: gzip\r\nContent-Length: {}\r\n\r\n{line}",
                    line.len()
                ),
            )?;
        }
        _ => panic!("{path}"),
    }
    Some(())
}

fn server() -> u16 {
    let (port, l) = (0..20)
        .find_map(|_| {
            let port = free_port();
            TcpListener::bind(("127.0.0.1", port))
                .ok()
                .map(|l| (port, l))
        })
        .expect("a free port");
    thread::spawn(move || {
        for s in l.incoming() {
            thread::spawn(move || {
                let mut s = s.unwrap();
                while answer(&mut s).is_some() {}
            });
        }
    });
    port
}

/// What `src` prints, and the files it left beside main.bx.
fn run(name: &str, src: &str, port: u16) -> (String, Vec<String>) {
    let dir = temp(name);
    fs::write(dir.join("main.bx"), src).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(["run", "main.bx", &port.to_string()])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy");
    let o = c.output().unwrap();
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| f != "main.bx")
        .collect();
    left.sort();
    let _ = fs::remove_dir_all(&dir);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    (out, left)
}

/// Every way an answer can end, to a file: whole under its name, or not at
/// all, with nothing left beside it.
#[test]
fn a_file_is_whole_or_not_there() {
    let src = r#"import fs
import http
import os

fn main() -> ! {
  let api = http.base_url("http://127.0.0.1:{os.args()[0]}").timeout(600)
  for path in ["/sized", "/chunks", "/to-the-end", "/none", "/moved", "/slow", "/extra", "/asks", "/missing", "/silent", "/cut", "/long-chunk", "/big-chunk"] {
    fs.write("got", "before")
    let said = match api.sink("got").get(path) {
      ok(r) -> "{r.code} [{r.body}]"
      err(e) -> e.message
    }
    print("{path}: {said} file [{fs.read("got")}]")
  }
  match api.max_size(7).sink("got").get("/sized") {
    ok(_) -> print("no limit")
    err(e) -> print(e.message)
  }
  match api.max_size(7).sink("got").get("/chunks") {
    ok(_) -> print("no limit")
    err(e) -> print(e.message)
  }
  match api.max_size(7).sink("got").get("/to-the-end") {
    ok(_) -> print("no limit")
    err(e) -> print(e.message)
  }
  match api.sink("no/folder").get("/sized") {
    ok(_) -> print("written")
    err(e) -> print("no folder: {e.message.contains("no/folder")}")
  }
  fs.make_dir("folder/full")
  match api.sink("folder").get("/sized") {
    ok(_) -> print("written")
    err(e) -> print("a folder is there: {e.message.contains("rename")}")
  }
  fs.remove_all("folder")
}
"#;
    let (out, left) = run("file", src, server());
    assert_eq!(
        out,
        "/sized: 200 [] file [Montreal]
/chunks: 200 [] file [Montreal]
/to-the-end: 200 [] file [Montreal]
/none: 204 [] file []
/moved: 200 [] file [Montreal]
/slow: 200 [] file [Montreal]
/extra: 200 [] file [Mon]
/asks: 200 [] file [Accept-Encoding: identity]
/missing: 404 [no file] file [before]
/silent: no complete answer in time (timeout) file [before]
/cut: the server closed the connection in the middle of its answer file [before]
/long-chunk: a chunk of the answer is longer than it says file [before]
/big-chunk: no complete answer in time (timeout) file [before]
the answer is 8 bytes, more than the 7 allowed (max_size)
the answer is more than the 7 bytes allowed (max_size)
the answer is more than the 7 bytes allowed (max_size)
no folder: true
a folder is there: true
"
    );
    assert_eq!(left, ["got"]);
}

/// Piece by piece: a failure of the function's stops the request, and a
/// retry never gives the first pieces twice.
#[test]
fn pieces_come_once_and_in_order() {
    let src = r#"import http
import os

fn show(b: Bytes) -> ! {
  print("  {b.to_string() ?? "?"}")
}

fn full(_: Bytes) -> ! {
  return Conflict("the disk is full")
}

fn main() -> ! {
  let api = http.base_url("http://127.0.0.1:{os.args()[0]}").timeout(600)
  for path in ["/sized", "/cut", "/missing"] {
    match api.retry(2, 1).each_part(show).get(path) {
      ok(r) -> print("{path}: {r.code} [{r.body}]")
      err(e) -> print("{path}: {e.message} partial: {e.fields["partial"] ?? "no"}")
    }
  }
  match api.each_part(full).get("/sized") {
    ok(_) -> print("kept going")
    err(e) -> print(e.message)
  }
  // Without a setting before it.
  let r = http.each_part(show).get("http://127.0.0.1:{os.args()[0]}/sized")?
  print("{r.code}")
}
"#;
    let (out, _) = run("pieces", src, server());
    assert_eq!(
        out,
        "  Montreal
/sized: 200 []
  Mon
/cut: the server closed the connection in the middle of its answer partial: yes
/missing: 404 [no file]
the disk is full
  Montreal
200
"
    );
}

/// 256 MB, to a file and in memory: the file takes little memory, and the
/// time in memory grows with the size, not with its square.
#[test]
fn a_big_answer_is_quick_and_small() {
    let src = r#"import fs
import http
import net
import os
import time

fn body(n: Int) -> Bytes {
  var b = "0123456789abcdef".to_bytes()
  while b.len() < n * 1_048_576 {
    b = b + b
  }
  b
}

fn send(l: net.Listener, block: Bytes) {
  while true {
    let c = l.accept() ?? panic("accept")
    let head = c.read() ?? ""
    let blocks = if head.contains("/big") { 256 } else { 32 }
    let _ = c.write("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {blocks * block.len()}\r\n\r\n")
    for _ in 0..blocks {
      let _ = c.write_bytes(block)
    }
    c.close()
  }
}

fn main() -> ! {
  let l = net.listen_at(PORT)?
  spawn send(l, body(1))
  time.sleep(50)
  let before = os.usage().resident
  let r = http.sink("big").get("http://127.0.0.1:PORT/big")?
  let grew = os.usage().resident - before
  print("{r.code} {fs.size("big")} {grew < 40_000_000}")

  let t = time.now_ms()
  let small = http.get("http://127.0.0.1:PORT/small")?
  print("{small.body.len()} {time.now_ms() - t < 1_500}")
}
"#
    .replace("PORT", &free_port().to_string());
    let (out, left) = run("big", &src, 0);
    assert_eq!(out, "200 268435456 true\n33554432 true\n");
    assert_eq!(left, ["big"]);
}

/// Fakes go where a real answer would.
#[test]
fn fakes_are_delivered_too() {
    let src = r#"import fs
import http

fn show(b: Bytes) -> ! {
  print("piece {b.to_string() ?? "?"}")
}

fn main() -> ! {
  http.fake({"shop.ca/list": http.text("Laval"), "shop.ca/none": http.text("no").status(404)})
  let r = http.sink("list").get("https://shop.ca/list")?
  print("{r.code} [{r.body}] {fs.read("list")}")
  let _ = http.each_part(show).get("https://shop.ca/list")?
  let missing = http.sink("other").get("https://shop.ca/none")?
  print("{missing.code} [{missing.body}] {fs.exists("other")}")
  http.stop_faking()
}
"#;
    let (out, _) = run("fakes", src, 0);
    assert_eq!(out, "200 [] Laval\npiece Laval\n404 [no] false\n");
}

/// A new name for a file: over an old one, and what can't be done.
#[test]
fn rename_replaces_in_one_step() {
    let src = r#"import fs

fn main() -> ! {
  fs.write("new", "2")
  fs.write("old", "1")
  fs.rename("new", "old")
  print("{fs.read("old")} {fs.exists("new")}")
  fs.rename("missing", "old") catch e {
    print("{e.message.contains("missing")} {fs.read("old")}")
  }
  var long = "a"
  for _ in 0..11 {
    long = long + long
  }
  fs.rename(long, "x") catch _ {
    print("from too long")
  }
  fs.rename("old", long) catch _ {
    print("to too long")
  }
}
"#;
    let (out, left) = run("rename", src, 0);
    assert_eq!(
        out,
        "2 false\ntrue 1\nfrom too long\nto too long\n".replace("true 1", "true 2")
    );
    assert_eq!(left, ["old"]);
}

/// The function that gets the pieces fails with the very word that a closed connection has
/// inside: on a connection that was kept, the request went out again, and the pieces came
/// twice.
#[test]
fn a_failure_called_closed_asks_once() {
    let src = r#"import http
import os
import shared

fn refuse(part: Bytes, given: shared.Number) -> ! {
  given.add(part.len() > 0 ? 1 : 0)
  return Unavailable("closed")
}

fn main() -> ! {
  let base = "http://127.0.0.1:{os.args()[0]}"
  let given = shared.number(0)
  let give = fn(part: Bytes) -> ! { refuse(part, given)? }
  // The first leaves its connection for the next one.
  print(http.get("{base}/sized")?.code)
  match http.each_part(give).get("{base}/sized") {
    ok(_) -> print("kept going")
    err(e) -> print("{e.message} {e.fields["partial"] ?? "no"}")
  }
  print(given.get())
}
"#;
    let (out, _) = run("closed", src, server());
    assert_eq!(out, "200\nclosed yes\n1\n");
}

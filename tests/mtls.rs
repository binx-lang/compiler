//! Mutual TLS: a client showing its own certificate (`tls.Client`,
//! `tls.connect_using`) to a server that requires one signed by a given
//! authority (`tls.listen_clients`). The certificates are tests/tls's.
//! curl, when installed, checks a real client agrees.

mod skip;

mod ports;
use ports::free_port;
use skip::skip;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx() -> &'static str {
    env!("CARGO_BIN_EXE_binx")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-mtls-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run(dir: &Path, src: &str, args: &[&str]) -> String {
    fs::write(dir.join("main.bx"), src).unwrap();
    let o = Command::new(binx())
        .args(["run", "main.bx"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

const PROGRAM: &str = r#"import os
import tls
import net
import time

// Answers each client's first message, then hangs up.
fn serve(l: tls.Listener, n: Int) {
  for _ in 0..n {
    let c = l.accept() ?? panic("accept")
    spawn answer(c)
  }
}

fn answer(c: tls.Conn) {
  match c.read_within(5000) {
    some(m) -> {
      let _ = c.write("hello, {m}")
    }
    none -> {}
  }
  c.close()
}

// A server that accepts TCP and never says a word: a handshake waits on it.
fn silent(l: net.Listener) {
  let c = l.accept() ?? panic("accept")
  time.sleep(8000)
  c.close()
}

fn ask(port: Int, c: tls.Client, who: String) -> String {
  let conn = tls.connect_using("localhost", port, c, 5000) catch e {
    return "refused: {e.message}"
  }
  if not conn.write(who) {
    conn.close()
    return "refused: write failed"
  }
  let reply = conn.read_within(5000) ?? "refused: no answer"
  conn.close()
  reply
}

fn main() {
  let dir = os.args()[0]
  let port = os.args()[1].to_int() ?? 0
  let quiet = os.args()[2].to_int() ?? 0
  let l = tls.listen_clients(port, "{dir}/server.pem", "{dir}/server.key", "{dir}/client-ca.pem") catch e {
    panic(e.message)
  }
  spawn serve(l, 5)

  let mine = tls.Client("{dir}/ca.pem", "{dir}/client.pem", "{dir}/client.key", [])
  print(ask(port, mine, "montreal").slice(0, 15))

  // No certificate: the server refuses the handshake.
  let none_given = tls.Client("{dir}/ca.pem", "", "", [])
  print(ask(port, none_given, "x").starts_with("refused"))

  // Signed by an authority the server doesn't trust.
  let stranger = tls.Client("{dir}/ca.pem", "{dir}/stranger-client.pem", "{dir}/client.key", [])
  print(ask(port, stranger, "x").starts_with("refused"))

  // Mistakes in the settings say what's wrong.
  print(ask(port, tls.Client("{dir}/ca.pem", "{dir}/client.pem", "", []), "x"))
  print(ask(port, tls.Client("{dir}/ca.pem", "{dir}/missing.pem", "{dir}/client.key", []), "x"))
  print(ask(port, tls.Client("{dir}/ca.pem", "{dir}/client.pem", "{dir}/server.key", []), "x"))
  print(ask(port, tls.Client("{dir}/ca.pem", "", "", ["", "h2"]), "x"))

  // ALPN alone needs no certificate: this server wants one, so it refuses.
  print(ask(port, tls.Client("{dir}/ca.pem", "", "", ["h2"]), "x").starts_with("refused"))

  // The time limit covers the handshake: a server that never answers.
  let s = net.listen(quiet) ?? panic("listen")
  spawn silent(s)
  let start = time.now_ms()
  print(ask(quiet, tls.Client("{dir}/ca.pem", "", "", []), "x"))
  let took = time.now_ms() - start
  print(took >= 4000 and took < 6000)

  // Without settings: the system's authorities (the test CA isn't one).
  print(ask(port, tls.client(), "x").contains("trusted certificate authority"))
}
"#;

#[test]
fn mutual_tls() {
    let d = temp("both");
    let dir = fixtures();
    let (port, quiet) = (free_port(), free_port());
    let out = run(
        &d,
        PROGRAM,
        &[dir.to_str().unwrap(), &port.to_string(), &quiet.to_string()],
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "hello, montreal", "{out}");
    assert_eq!(lines[1], "true", "no certificate must be refused: {out}");
    assert_eq!(
        lines[2], "true",
        "a stranger's certificate must be refused: {out}"
    );
    assert_eq!(
        lines[3],
        "refused: a client certificate needs both its file and its private key's file"
    );
    assert!(
        lines[4].starts_with("refused: could not read the certificate")
            && lines[4].contains("no such file"),
        "{out}"
    );
    assert!(
        lines[5].starts_with("refused: the private key")
            && lines[5].contains("doesn't belong to the certificate"),
        "{out}"
    );
    assert!(
        lines[6].starts_with("refused: an ALPN protocol is 1 to 255 bytes"),
        "{out}"
    );
    assert_eq!(lines[7], "true", "ALPN without a certificate: {out}");
    assert_eq!(
        lines[8], "refused: the TLS handshake with localhost took too long",
        "{out}"
    );
    assert_eq!(lines[9], "true", "the time limit: {out}");
    assert_eq!(lines[10], "true", "{out}");
    let _ = fs::remove_dir_all(&d);
}

/// curl with a client certificate gets in; without one it doesn't.
#[test]
fn curl_agrees() {
    if Command::new("curl").arg("--version").output().is_err() {
        skip("curl", "no curl here");
        return;
    }
    let d = temp("curl");
    let dir = fixtures();
    let port = free_port();
    let server = format!(
        r#"import http
import os
import tls

fn route(req: http.Request) -> http.Response {{
  http.text("paid")
}}

fn main() {{
  let dir = os.args()[0]
  let l = tls.listen_clients({port}, "{{dir}}/server.pem", "{{dir}}/server.key", "{{dir}}/client-ca.pem") catch e {{
    panic(e.message)
  }}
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
"#
    );
    fs::write(d.join("server.bx"), server).unwrap();
    // Built before the waiting starts: the first program with TLS on a machine compiles
    // all of it, which can take longer than curl is tried.
    let o = Command::new(binx())
        .args(["build", "server.bx", "-o", "server"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut child = Command::new(d.join("server"))
        .arg(dir.to_str().unwrap())
        .current_dir(&d)
        .spawn()
        .unwrap();
    let url = format!("https://localhost:{port}/");
    let mut ok = None;
    for _ in 0..100 {
        let o = Command::new("curl")
            .args(["-s", "--max-time", "5", "--cacert"])
            .arg(dir.join("ca.pem"))
            .arg("--cert")
            .arg(dir.join("client.pem"))
            .arg("--key")
            .arg(dir.join("client.key"))
            .arg(&url)
            .output()
            .unwrap();
        if o.status.success() {
            ok = Some(String::from_utf8_lossy(&o.stdout).to_string());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(ok.as_deref(), Some("paid"));
    let without = Command::new("curl")
        .args(["-s", "--max-time", "5", "--cacert"])
        .arg(dir.join("ca.pem"))
        .arg(&url)
        .output()
        .unwrap();
    assert!(
        !without.status.success(),
        "curl without a certificate got in"
    );
    let _ = child.wait();
    let _ = fs::remove_dir_all(&d);
}

/// `SSL_CERT_FILE` and `SSL_CERT_DIR` replace the system's authorities. With a mistake in them,
/// the system's were trusted after all, and nobody said so.
#[test]
fn a_mistake_in_the_authorities_trusts_nobody_else() {
    let d = temp("authorities");
    for folder in ["good", "empty"] {
        fs::create_dir_all(d.join(folder)).unwrap();
    }
    fs::copy(fixtures().join("ca.pem"), d.join("good/ca.pem")).unwrap();
    fs::write(d.join("text.pem"), "nothing").unwrap();
    fs::write(
        d.join("main.bx"),
        r#"import os
import tls

fn serve(l: tls.Listener) {
  let c = l.accept() ?? panic("accept")
  c.write("hello")
  let _ = c.read_within(2_000)
  c.close()
}

fn main() -> ! {
  let dir = os.args()[0]
  let l = tls.listen_on("127.0.0.1", 0, "{dir}/server.pem", "{dir}/server.key")
  spawn serve(l)
  let c = tls.connect("localhost", l.tcp.port) catch e {
    print(e.message)
    return
  }
  print(c.read_within(5_000) ?? "nothing")
  c.close()
}
"#,
    )
    .unwrap();
    let o = Command::new(binx())
        .args(["build", "main.bx", "-o", "app"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    for (file, folder, said) in [
        ("good/ca.pem", "", "hello"),
        ("", "good", "hello"),
        ("good/ca.pem", "missing", "hello"),
        ("missing.pem", "good", "hello"),
        ("missing.pem", "", "could not read the certificate authorities in SSL_CERT_FILE, \"missing.pem\": no such file"),
        ("text.pem", "", "SSL_CERT_FILE, \"text.pem\", has no valid PEM certificates ("),
        ("", "empty", "SSL_CERT_DIR, \"empty\", has no valid PEM certificates"),
        ("", "missing", "could not read the certificate authorities in SSL_CERT_DIR, \"missing\": no such file"),
    ] {
        let o = Command::new(d.join("app"))
            .arg(fixtures())
            .env("SSL_CERT_FILE", file)
            .env("SSL_CERT_DIR", folder)
            .current_dir(&d)
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.starts_with(said), "{file} {folder}: {out}{}", String::from_utf8_lossy(&o.stderr));
    }
    let _ = fs::remove_dir_all(&d);
}

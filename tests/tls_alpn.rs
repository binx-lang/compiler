//! ALPN in std/tls.bx: tls.connect_alpn, tls.listen_alpn and c.alpn().
//! BinX clients and servers agree (or refuse) as RFC 7301 says, and
//! openssl, when installed, agrees with both: as a client of a BinX
//! server, and as a server for a BinX client.

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-alpn-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn run(dir: &Path, src: &str) -> String {
    fs::write(dir.join("main.bx"), src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(dir)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "{text}");
    text
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(port: u16) {
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "nothing listens on {port}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn has(tool: &str) -> bool {
    Command::new(tool)
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn binx_clients_and_servers_agree_on_a_protocol() {
    let dir = temp("agree");
    let d = fixtures().display().to_string();
    let (p1, p2) = (free_port(), free_port());
    let src = format!(
        r#"import tls

// Accepts clients, and answers each with the protocol they agreed on.
fn serve(l: tls.Listener) {{
  while true {{
    let c = l.accept() ?? panic("accept failed")
    let got = c.read() ?? ""
    if got != "" {{
      let _ = c.write("agreed '{{c.alpn()}}'")
    }}
    c.close()
  }}
}}

fn ask(port: Int, protocols: List[String]) -> String {{
  let c = if protocols.len() == 0 {{
    tls.connect_with("localhost", port, "{d}/ca.pem")
  }} else {{
    tls.connect_alpn("localhost", port, protocols, "{d}/ca.pem")
  }}
  match c {{
    ok(conn) -> {{
      let _ = conn.write("hi")
      let answer = conn.read() ?? "nothing"
      let mine = conn.alpn()
      conn.close()
      "{{answer}} (client sees '{{mine}}')"
    }}
    err(e) -> "refused"
  }}
}}

fn main() {{
  match tls.listen_alpn({p1}, "{d}/server.pem", "{d}/server.key", ["h2", "http/1.1"]) {{
    ok(l) -> spawn serve(l)
    err(e) -> panic(e.message)
  }}
  match tls.listen({p2}, "{d}/server.pem", "{d}/server.key") {{
    ok(l) -> spawn serve(l)
    err(e) -> panic(e.message)
  }}
  print(ask({p1}, ["h2"]))
  // The server's order wins; a protocol only one side has is skipped.
  print(ask({p1}, ["spdy/3", "http/1.1", "h2"]))
  print(ask({p1}, ["spdy/3", "http/1.1"]))
  // A client without ALPN; a server without ALPN.
  print(ask({p1}, []))
  print(ask({p2}, ["h2"]))
  // Nothing in common: the server refuses the handshake.
  print(ask({p1}, ["h3"]))
  // Lists the runtime can't take.
  for bad in [[], [""], ["a,b"], ["1", "2", "3", "4", "5", "6", "7", "8", "9"]] {{
    match tls.connect_alpn("localhost", {p1}, bad, "") {{
      ok(_) -> print("accepted?")
      err(e) -> print(e.message)
    }}
  }}
  match tls.listen_alpn({p1} + 1, "{d}/server.pem", "{d}/server.key", []) {{
    ok(_) -> print("accepted?")
    err(e) -> print(e.message)
  }}
  // A bad certificate is still the first error.
  match tls.listen_alpn({p1} + 1, "{d}/missing.pem", "{d}/server.key", ["h2"]) {{
    ok(_) -> print("accepted?")
    err(e) -> print(e.message.starts_with("could not read the certificate"))
  }}
  // A file of authorities that doesn't exist.
  match tls.connect_alpn("localhost", {p1}, ["h2"], "{d}/missing.pem") {{
    ok(_) -> print("accepted?")
    err(e) -> print(e.message.starts_with("could not read the certificate authorities"))
  }}
}}
"#
    );
    let out = run(&dir, &src);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "agreed 'h2' (client sees 'h2')", "{out}");
    assert_eq!(lines[1], "agreed 'h2' (client sees 'h2')", "{out}");
    assert_eq!(
        lines[2], "agreed 'http/1.1' (client sees 'http/1.1')",
        "{out}"
    );
    assert_eq!(lines[3], "agreed '' (client sees '')", "{out}");
    assert_eq!(lines[4], "agreed '' (client sees '')", "{out}");
    assert_eq!(lines[5], "refused", "{out}");
    assert_eq!(lines[6], "give between 1 and 8 ALPN protocols", "{out}");
    assert_eq!(
        lines[7], "an ALPN protocol is 1 to 255 bytes, without a comma: \"\" isn't",
        "{out}"
    );
    assert_eq!(
        lines[8], "an ALPN protocol is 1 to 255 bytes, without a comma: \"a,b\" isn't",
        "{out}"
    );
    assert_eq!(lines[9], "give between 1 and 8 ALPN protocols", "{out}");
    assert_eq!(lines[10], "give between 1 and 8 ALPN protocols", "{out}");
    assert_eq!(lines[11], "true", "{out}");
    assert_eq!(lines[12], "true", "{out}");
}

#[test]
fn openssl_agrees_as_client_and_as_server() {
    if !has("openssl") {
        return;
    }
    let dir = temp("openssl");
    let d = fixtures().display().to_string();
    // openssl as the client of a BinX server.
    let port = free_port();
    let server_src = format!(
        r#"import tls

fn main() {{
  let l = tls.listen_alpn({port}, "{d}/server.pem", "{d}/server.key", ["h2"]) catch e {{
    panic(e.message)
  }}
  while true {{
    let c = l.accept() ?? panic("accept failed")
    let _ = c.read()
    c.close()
  }}
}}
"#
    );
    fs::write(dir.join("server.bx"), server_src).unwrap();
    let exe = dir.join("server");
    let b = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "server.bx", "-o"])
        .arg(&exe)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    let _server = Kill(Command::new(&exe).stdout(Stdio::null()).spawn().unwrap());
    wait_for(port);
    let o = Command::new("openssl")
        .args([
            "s_client",
            "-alpn",
            "h2",
            "-connect",
            &format!("localhost:{port}"),
            "-servername",
            "localhost",
            "-CAfile",
            &format!("{d}/ca.pem"),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("ALPN protocol: h2"), "{text}");

    // openssl as the server of a BinX client.
    let port = free_port();
    let s = Kill(
        Command::new("openssl")
            .args([
                "s_server",
                "-alpn",
                "h2",
                "-accept",
                &port.to_string(),
                "-cert",
                &format!("{d}/server.pem"),
                "-key",
                &format!("{d}/server.key"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(port);
    let out = run(
        &dir,
        &format!(
            r#"import tls

fn main() {{
  let c = tls.connect_alpn("localhost", {port}, ["h2"], "{d}/ca.pem") catch e {{
    panic(e.message)
  }}
  print(c.alpn())
  c.close()
}}
"#
        ),
    );
    assert_eq!(out, "h2\n");
    drop(s);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in ["tls.connect_alpn(", "tls.listen_alpn(", "c.alpn()"] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

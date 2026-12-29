//! tls.listen_using (mutual TLS and ALPN together, as gRPC with mTLS
//! needs) and c.peer_subject() (who the other side's certificate names).

mod ports;
use ports::free_port;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-tls-using-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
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

#[test]
fn mutual_tls_and_alpn_together() {
    let dir = temp("both");
    let d = fixtures().display().to_string();
    let port = free_port();
    let src = format!(
        r#"
import tls

fn serve(l: tls.Listener, n: Int) {{
  for _ in 0..n {{
    match l.accept() {{
      some(c) -> {{
        match c.read() {{
          some(_) -> {{
            let _ = c.write("alpn '{{c.alpn()}}' client '{{c.peer_subject()}}'")
          }}
          none -> {{}}
        }}
        c.close()
      }}
      none -> {{}}
    }}
  }}
}}

fn main() -> ! {{
  let l = tls.listen_using({port}, "{d}/server.pem", "{d}/server.key", "{d}/client-ca.pem", ["h2"])?
  spawn serve(l, 2)

  // With its certificate and h2: both sides see each other.
  var c = tls.client()
  c.ca_file = "{d}/ca.pem"
  c.cert = "{d}/client.pem"
  c.key = "{d}/client.key"
  c.protocols = ["h2"]
  let conn = tls.connect_using("localhost", {port}, c, 5000)?
  let _ = conn.write("hello")
  print(conn.read() ?? "nothing")
  print("server '{{conn.peer_subject()}}' at {{conn.address() == "127.0.0.1" or conn.address() == "::1"}}")
  conn.close()
  print("closed: '{{conn.address()}}'")

  // Without a certificate: refused during the handshake.
  var anon = tls.client()
  anon.ca_file = "{d}/ca.pem"
  anon.protocols = ["h2"]
  match tls.connect_using("localhost", {port}, anon, 5000) {{
    ok(x) -> {{
      let _ = x.write("hello")
      match x.read() {{
        some(t) -> print("let in: {{t}}")
        none -> print("refused")
      }}
    }}
    err(_) -> print("refused")
  }}

  // Neither option: a plain TLS server, and nobody's certificate.
  let plain = tls.listen_using({port} + 1, "{d}/server.pem", "{d}/server.key", "", [])?
  spawn serve(plain, 1)
  let p = tls.connect_with("localhost", {port} + 1, "{d}/ca.pem")?
  let _ = p.write("hello")
  print(p.read() ?? "nothing")
  p.close()

  // Mistakes say what's wrong.
  match tls.listen_using({port} + 2, "{d}/server.pem", "{d}/server.key", "{d}/missing.pem", ["h2"]) {{
    ok(_) -> print("listened")
    err(e) -> print("ca: {{e.message.len() > 0}}")
  }}
  match tls.listen_using({port} + 2, "{d}/server.pem", "{d}/server.key", "", ["h,2"]) {{
    ok(_) -> print("listened")
    err(e) -> print("alpn: {{e.message.len() > 0}}")
  }}
  match tls.listen_using({port} + 2, "{d}/missing.pem", "{d}/server.key", "", []) {{
    ok(_) -> print("listened")
    err(e) -> print("cert: {{e.message.len() > 0}}")
  }}
}}
"#
    );
    let out = run(&dir, &src);
    assert_eq!(
        out,
        "alpn 'h2' client 'CN=montreal-payments'\n\
         server 'CN=localhost' at true\n\
         closed: ''\n\
         refused\n\
         alpn '' client ''\n\
         ca: true\n\
         alpn: true\n\
         cert: true\n",
    );
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in ["tls.listen_using(", "c.peer_subject()"] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

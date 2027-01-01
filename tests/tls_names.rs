//! Certificate authorities that may sign for some names only (runtime/cert_names.c). Each
//! chain in tests/tls/names is served on this computer, and a client that trusts its root
//! must say what OpenSSL said (`expected.txt`, made by `make.sh` with the certificates).

use std::fs;
use std::path::Path;
use std::process::Command;

const PROGRAM: &str = r#"import fs
import net
import os
import time
import tls

fn hear(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> {
        let _ = c.read_within(3_000)
        let _ = c.write("hello")
        c.close()
      }
      none -> return
    }
  }
}

// What a client that trusts `root` makes of the server that shows `name`.pem.
fn ask(dir: String, name: String, host: String, root: String) -> String! {
  let l = tls.listen_on("127.0.0.1", 0, "{dir}/{name}.pem", "{dir}/leaf.key")?
  spawn hear(l)
  let tcp = net.connect_within("127.0.0.1", l.tcp.port, 3_000)?
  let c = tls.upgrade_with(tcp, host, "{dir}/{root}.pem") catch e {
    l.close_listener()
    return if e.message.contains("may not sign for this name") { "refused" } else { e.message }
  }
  let _ = c.write("x")
  let said = c.read() ?? "nothing"
  c.close()
  l.close_listener()
  said == "hello" ? "accepted" : said
}

// A client that shows `name`.pem to a server that trusts `root`.
fn show(dir: String, name: String) -> String! {
  let l = tls.listen_clients(0, "{dir}/good-under.pem", "{dir}/leaf.key", "{dir}/root.pem")?
  spawn hear(l)
  let client = tls.Client("{dir}/root.pem", "{dir}/{name}.pem", "{dir}/leaf.key", [])
  let tcp = net.connect_within("127.0.0.1", l.tcp.port, 3_000)?
  let c = tls.upgrade_using(tcp, "shop.good.test", client, time.now_ms() + 3_000) catch _ {
    l.close_listener()
    return "refused"
  }
  let _ = c.write("x")
  let said = c.read() ?? "nothing"
  c.close()
  l.close_listener()
  said == "hello" ? "accepted" : "refused"
}

fn main() -> ! {
  let dir = os.args()[0]
  for line in fs.read("{dir}/expected.txt").trim().split("\n") {
    let p = line.split(" ")
    print("{p[0]} {p[1]} {p[2]} {ask(dir, p[0], p[1], p[2])}")
  }
  print("a client, good: {show(dir, "good-under")}")
  print("a client, other: {show(dir, "good-other")}")
}
"#;

#[test]
fn an_authority_signs_only_for_its_names() {
    let d = std::env::temp_dir().join(format!("binx-tls-names-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("main.bx"), PROGRAM).unwrap();
    let names = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls/names");
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .arg(&names)
        .current_dir(&d)
        .output()
        .unwrap();
    let want = fs::read_to_string(names.join("expected.txt")).unwrap()
        + "a client, good: accepted\na client, other: refused\n";
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        want,
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&d);
}

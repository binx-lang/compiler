//! Listening on one address of the computer: net.listen_on, tls.listen_on
//! and http.serve_at. A server on 127.0.0.1 answers this computer and nobody
//! else, on the real network and on the simulated one.

mod ports;
use ports::free_port;

use std::fs;
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-address-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn run(dir: &Path, src: &str) -> String {
    fs::write(dir.join("main.bx"), src).unwrap();
    let o = binx(dir, &["run", "main.bx"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    String::from_utf8(o.stdout).unwrap() + &err
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn answers(ip: IpAddr, port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(2)).is_ok()
}

/// This computer's own address on its network, if it has one. Choosing where
/// a UDP socket would send says it; nothing is sent.
fn own_address() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// Two listeners on one port: refused when their addresses overlap, fine when
/// they don't, the same on macOS as on Linux.
#[test]
fn addresses_that_overlap_are_refused() {
    let d = temp("pairs");
    let text = run(
        &d,
        r#"import net

fn why(r: net.Listener!) -> String {
  match r {
    ok(l) -> {
      l.close_listener()
      l.port > 0 ? "yes" : "no port"
    }
    err(e) -> match e.kind {
      Invalid -> "invalid"
      Unavailable -> "in use"
      _ -> e.message
    }
  }
}

fn main() -> ! {
  let all = ["", "::", "0.0.0.0", "127.0.0.1", "localhost", "::1"]
  for first in all {
    var line = "\"{first}\":"
    for second in all {
      let l = net.listen_on(first, 0)
      line = "{line} {why(net.listen_on(second, l.port))}"
      l.close_listener()
    }
    print(line)
  }

  // What isn't an address of this computer.
  for a in ["300.1.1.1", "example.com", "127.0.0.1\0x", "a".repeat(80), "[::1]"] {
    print("{a.len()} {why(net.listen_on(a, 0))}")
  }
  match net.listen_on("cafe", 0) {
    ok(_) -> print("listening")
    err(e) -> print("{e.message} ({e.fields["address"] ?? "?"})")
  }
  match net.listen_on("203.0.113.7", 0) {
    ok(_) -> print("listening")
    err(e) -> print(e.message.starts_with("can't listen on 203.0.113.7, port 0: "))
  }
}
"#,
    );
    let u = "in use";
    assert_eq!(
        text,
        format!(
            r#""": {u} {u} {u} {u} {u} {u}
"::": {u} {u} {u} {u} {u} {u}
"0.0.0.0": {u} {u} {u} {u} {u} yes
"127.0.0.1": {u} {u} {u} {u} {u} yes
"localhost": {u} {u} {u} {u} {u} yes
"::1": {u} {u} yes yes yes {u}
9 invalid
11 invalid
11 invalid
80 invalid
5 invalid
"cafe" isn't an address to listen on: give an IP address of this computer ("127.0.0.1"), or "" for every one (cafe)
true
"#
        )
    );
    let _ = fs::remove_dir_all(&d);
}

/// http.serve_at("127.0.0.1", ...) from this computer's address on its
/// network: refused; the same program on "" answers there.
#[test]
fn a_server_on_127_0_0_1_is_only_for_this_computer() {
    let d = temp("serve");
    fs::write(
        d.join("main.bx"),
        r#"import http
import os

fn route(_req: http.Request) -> http.Response {
  http.text("bonjour")
}

fn main() -> ! {
  let port = os.args()[1].to_int() ?? 0
  http.serve_at(os.args()[0], port, route, http.Immediate)
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "main.bx", "-o", "main"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let here: IpAddr = "127.0.0.1".parse().unwrap();
    for (address, open) in [("127.0.0.1", false), ("", true)] {
        let port = free_port();
        let _server = Kill(
            Command::new(d.join("main"))
                .args([address, &port.to_string()])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let start = Instant::now();
        while !answers(here, port) {
            assert!(start.elapsed() < Duration::from_secs(20), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(ip) = own_address() {
            assert_eq!(answers(ip, port), open, "\"{address}\" at {ip}");
        }
    }
    // It says why it can't, like `serve`.
    let o = Command::new(d.join("main"))
        .args(["nowhere", "8080"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("\"nowhere\" isn't an address to listen on"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn tls_on_one_address() {
    let d = temp("tls");
    let keys = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    let text = run(
        &d,
        &r#"import tls

fn answer(l: tls.Listener) {
  match l.accept() {
    some(c) -> {
      let _ = c.write("bonjour")
      c.close()
    }
    none -> print("no client")
  }
}

fn main() -> ! {
  let l = tls.listen_on("127.0.0.1", 0, "D/server.pem", "D/server.key")
  spawn answer(l)
  let c = tls.connect_with("localhost", l.tcp.port, "D/ca.pem")
  print(c.read() ?? "nothing")
  c.close()
  l.close_listener()
  match tls.listen_on("nowhere", 0, "D/server.pem", "D/server.key") {
    ok(_) -> print("listening")
    err(e) -> print(e.fields["address"] ?? "?")
  }
}
"#
        .replace("D/", &format!("{}/", keys.display())),
    );
    assert_eq!(text, "bonjour\nnowhere\n");
    let _ = fs::remove_dir_all(&d);
}

/// On the simulated network, a node that listens on 127.0.0.1 is reached from
/// itself and refused to the others: a test finds that mistake before the
/// deployment does.
#[test]
fn simulated_nodes_keep_127_0_0_1_to_themselves() {
    let d = temp("nodes");
    fs::write(
        d.join("nodes_test.bx"),
        r#"import net
import sim

fn serve(address: String, port: Int) {
  let l = net.listen_on(address, port) ?? panic("no port")
  while true {
    match l.accept() {
      some(c) -> c.close()
      none -> return
    }
  }
}

fn reach(host: String, port: Int) -> String {
  match net.connect(host, port) {
    ok(c) -> {
      c.close()
      "connected"
    }
    err(e) -> e.message
  }
}

fn test_only_its_own_node() {
  let bank = sim.node("bank", fn() {
    spawn serve("127.0.0.1", 5432)
    spawn serve("", 5433)
    assert_eq(reach("localhost", 5432), "connected")
  })
  bank.wait_for(5432)
  bank.wait_for(5433)
  assert_eq(reach("bank", 5433), "connected")
  assert(reach("bank", 5432).contains("listens only for its own computer"))
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["test", "--seeds", "10", "nodes_test.bx"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "{text}");
    let _ = fs::remove_dir_all(&d);
}

//! binx.json's "strict_network": a program connects only to the servers the
//! list names (runtime/hosts.c), whichever module asks.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn project(name: &str, setting: &str, main: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-hosts-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("binx.json"),
        format!("{{\"name\": \"app\"{setting}}}\n"),
    )
    .unwrap();
    fs::write(d.join("main.bx"), main).unwrap();
    d
}

fn binx(d: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .env("NO_COLOR", "1")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .output()
        .unwrap()
}

const MAIN: &str = r#"import http
import net
import tls
import time

fn route(req: http.Request) -> http.Response {
  if req.path == "/v1/away" {
    return http.text("").status(302).with_header("Location", "http://elsewhere.invalid/")
  }
  http.text("hello {req.path}")
}

fn say(what: String, e: Error) {
  let why = if e.message.contains("strict_network") { "refused" } else { "allowed" }
  let kind = match e.kind {
    Forbidden -> " (Forbidden)"
    _ -> ""
  }
  print("{what}: {why}{kind}")
}

fn get(url: String) {
  match http.timeout(1_000).get(url) {
    ok(r) -> print("{url}: {r.code} {r.body}")
    err(e) -> say(url, e)
  }
}

fn dial(host: String, port: Int) {
  match net.connect_within(host, port, 1_000) {
    ok(c) -> {
      c.close()
      print("{host.len() < 60 ? host : "long"} {port}: connected")
    }
    err(e) -> say("{host.len() < 60 ? host : "long"} {port}", e)
  }
}

fn main() {
  spawn http.serve(22461, route)
  time.sleep(200)

  // The path's list, however it's written.
  get("http://localhost:22461/v1/orders?all=yes")
  get("http://LOCALHOST:22461/v1/orders")
  get("http://localhost:22461/admin")
  get("http://localhost:22461/v1/../admin")
  get("http://localhost:22461/v1/%2E%2e/admin")
  get("http://localhost:22461/v1%2f..%2fadmin")
  get("http://localhost:22461/other?x=/v1/")
  // A redirect is another request.
  get("http://localhost:22461/v1/away")
  // The same server by another name isn't on the list.
  get("http://127.0.0.1:22461/v1/orders")

  let zero = (Bytes.from_list([0]) ?? "".to_bytes()).to_string() ?? ""

  // Names: any subdomain, never a look-alike.
  dial("api.shop.invalid", 443)
  dial("a.b.shop.invalid", 443)
  dial("shop.invalid", 443)
  dial("evilshop.invalid", 443)
  dial("api.shop.invalid.evil.invalid", 443)
  dial("evil.invalid{zero}.shop.invalid", 443)
  dial("db-7.invalid", 5432)
  dial("db-7.invalid", 5433)
  dial("db-7.x.invalid", 5432)
  var long = "a"
  for _ in 0..9 {
    long = long + long
  }
  dial("{long}.shop.invalid", 443)

  match tls.connect("elsewhere.invalid", 443) {
    ok(_) -> print("tls: connected")
    err(e) -> print("tls: {e.message}")
  }
}
"#;

#[test]
fn only_the_listed_servers() {
    let d = project(
        "list",
        r#", "strict_network": ["http://localhost:22461/v1/*", "*.shop.invalid", "db-*.invalid:5432"]"#,
        MAIN,
    );
    let o = binx(&d, &["run", "main.bx"]);
    let out = String::from_utf8_lossy(&o.stdout).replace('\0', "<0>");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert_eq!(
        out,
        r#"http://localhost:22461/v1/orders?all=yes: 200 hello /v1/orders
http://LOCALHOST:22461/v1/orders: 200 hello /v1/orders
http://localhost:22461/admin: refused (Forbidden)
http://localhost:22461/v1/../admin: refused (Forbidden)
http://localhost:22461/v1/%2E%2e/admin: refused (Forbidden)
http://localhost:22461/v1%2f..%2fadmin: refused (Forbidden)
http://localhost:22461/other?x=/v1/: refused (Forbidden)
http://localhost:22461/v1/away: refused (Forbidden)
http://127.0.0.1:22461/v1/orders: refused (Forbidden)
api.shop.invalid 443: allowed
a.b.shop.invalid 443: allowed
shop.invalid 443: refused (Forbidden)
evilshop.invalid 443: refused (Forbidden)
api.shop.invalid.evil.invalid 443: refused (Forbidden)
evil.invalid<0>.shop.invalid 443: refused (Forbidden)
db-7.invalid 5432: allowed
db-7.invalid 5433: refused (Forbidden)
db-7.x.invalid 5432: refused (Forbidden)
long 443: refused (Forbidden)
tls: could not connect to elsewhere.invalid:443: binx.json's "strict_network" doesn't list it
"#,
        "{err}"
    );
    assert!(
        err.contains("connects only to: http://localhost:22461/v1/*, *.shop.invalid, db-*.invalid:5432 (binx.json \"strict_network\")"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&d);
}

const ONE: &str = "import net\n\nfn main() {\n  match net.connect_within(\"db.invalid\", 5432, 500) {\n    ok(_) -> print(\"connected\")\n    err(e) -> print(e.message.contains(\"strict_network\"))\n  }\n}\n";

#[test]
fn off_empty_and_everything() {
    for (name, setting, refused) in [
        ("off", "", "false\n"),
        ("no", r#", "strict_network": false"#, "false\n"),
        ("empty", r#", "strict_network": []"#, "true\n"),
        ("yes", r#", "strict_network": true"#, "true\n"),
        ("any", r#", "strict_network": ["*"]"#, "false\n"),
        ("ports", r#", "strict_network": ["*:5432"]"#, "false\n"),
        (
            "https",
            r#", "strict_network": ["https://db.invalid"]"#,
            "true\n",
        ),
        (
            "anyport",
            r#", "strict_network": ["https://DB.invalid:*"]"#,
            "false\n",
        ),
        ("ipv6", r#", "strict_network": ["[::1]:5432"]"#, "true\n"),
    ] {
        let d = project(name, setting, ONE);
        let o = binx(&d, &["run", "main.bx"]);
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            refused,
            "{name}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn mistakes_are_explained() {
    for (name, list, why) in [
        (
            "word",
            r#""stripe""#,
            "lists the servers the program may connect to",
        ),
        ("number", "[1]", "lists addresses, each a text"),
        ("blank", r#"[""]"#, "no spaces or accents"),
        ("accent", r#"["montréal.invalid"]"#, "no spaces or accents"),
        (
            "scheme",
            r#"["postgres://db.invalid"]"#,
            "write its name and port",
        ),
        (
            "path",
            r#"["db.invalid/x"]"#,
            "a path needs http:// or https://",
        ),
        (
            "query",
            r#"["https://a.invalid/x?y"]"#,
            "leave out what follows",
        ),
        ("bracket", r#"["[::1"]"#, "isn't closed"),
        // It was let through, and allowed every port.
        (
            "colon",
            r#"["[127.0.0.1]21001"]"#,
            "after the `]` comes a `:` and the port",
        ),
        ("name", r#"["https://:443"]"#, "no server name"),
        ("port", r#"["a.invalid:0"]"#, "`0` isn't a port"),
    ] {
        let d = project(name, &format!(", \"strict_network\": {list}"), ONE);
        let o = binx(&d, &["check", "main.bx"]);
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && e.contains(why), "{name}: {e}");
        let _ = fs::remove_dir_all(&d);
    }
}

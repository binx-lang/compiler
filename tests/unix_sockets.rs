//! Unix sockets (net.listen_unix, net.connect_unix, http.over_unix and
//! http.serve_unix): what they do, who may use one, and the files they leave.

mod skip;

use skip::skip;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A folder of its own, with a short name: a socket's path has at most 103
/// bytes on macOS.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = PathBuf::from(format!("/tmp/bxs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d.canonicalize().unwrap())
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn build(d: &Dir, src: &str, llvm: bool) -> PathBuf {
    d.write("p.bx", src);
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.current_dir(&d.0).args(["build", "p.bx", "-o", "p"]);
    if !llvm {
        c.env("BINX_LLVM", "0");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    d.at("p")
}

/// Everything the program says. It must end by itself.
fn finish(mut c: Child) -> String {
    let began = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if began.elapsed() > Duration::from_secs(60) {
            let _ = c.kill();
            panic!("it never ended: {}", text(&c.wait_with_output().unwrap()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    text(&c.wait_with_output().unwrap())
}

fn start(d: &Dir, exe: &Path, args: &[&str]) -> Child {
    Command::new(exe)
        .current_dir(&d.0)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn run(d: &Dir, exe: &Path) -> String {
    finish(start(d, exe, &[]))
}

/// Until the socket at `path` takes a connection.
fn connected(path: &Path) -> UnixStream {
    for _ in 0..2000 {
        if let Ok(s) = UnixStream::connect(path) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("nobody listens at {}", path.display())
}

const KIND: &str = r#"
fn kind(e: Error) -> String {
  match e.kind {
    Unavailable -> "Unavailable"
    Forbidden -> "Forbidden"
    Invalid -> "Invalid"
    _ -> "another kind"
  }
}

fn told(r: net.Conn!) -> String {
  match r {
    ok(_) -> "connected"
    err(e) -> "{kind(e)}: {e.message}"
  }
}
"#;

#[test]
fn a_conversation() {
    let d = Dir::new("talk");
    let src = format!(
        r#"import net
{KIND}
fn echo(server: net.Listener) {{
  while true {{
    match server.accept() {{
      some(c) -> {{
        while true {{
          match c.read() {{
            // Only who says something: the second `listen_unix` below comes
            // by to see whether somebody is here, and leaves.
            some(t) -> {{
              print("a user: {{(c.user() ?? -1) >= 0}}, an address: [{{c.address()}}]")
              c.write(t.upper())
            }}
            none -> break
          }}
        }}
        c.close()
      }}
      none -> return
    }}
  }}
}}

fn main() -> ! {{
  let server = net.listen_unix("echo.sock", net.MyGroup)?
  print("port {{server.port}}")
  spawn echo(server)
  let c = net.connect_unix("echo.sock", 5_000)?
  c.write("bonjour")
  print(c.read() ?? "nothing")
  c.close()

  // The whole path is the same socket.
  let again = net.connect_unix("{}/x/../echo.sock", 5_000)?
  again.write("encore")
  print(again.read() ?? "nothing")
  again.close()

  match net.listen_unix("echo.sock", net.OnlyMe) {{
    ok(_) -> print("twice?")
    err(e) -> print("{{kind(e)}}: {{e.message}} ({{e.fields["path"] ?? ""}})")
  }}
  server.close_listener()
  print(told(net.connect_unix("echo.sock", 100)))

  // An ordinary connection has no user.
  let tcp = net.listen(0) ?? panic("no port")
  let plain = net.connect("127.0.0.1", tcp.port)?
  print("{{plain.user() ?? -1}}")
}}
"#,
        d.0.display()
    );
    let want = "port 0\n\
        a user: true, an address: []\n\
        BONJOUR\n\
        a user: true, an address: []\n\
        ENCORE\n\
        Unavailable: can't listen at echo.sock: another program listens there (echo.sock)\n\
        Unavailable: could not connect to echo.sock: there is no such file: nothing listens there, or not yet\n\
        -1\n";
    for llvm in [true, false] {
        let exe = build(&d, &src, llvm);
        assert_eq!(run(&d, &exe), want);
        assert!(!d.at("echo.sock").exists());
    }
}

#[test]
fn what_cannot_be_one() {
    let d = Dir::new("not");
    d.write("notes.txt", "important");
    fs::create_dir(d.at("closed")).unwrap();
    // Left by a program that was stopped at once: the file, and nobody there.
    drop(UnixListener::bind(d.at("left.sock")).unwrap());
    let src = format!(
        r#"import net
{KIND}
fn listening(path: String) -> String {{
  match net.listen_unix(path, net.OnlyMe) {{
    ok(s) -> {{
      s.close_listener()
      "listens"
    }}
    err(e) -> "{{kind(e)}}: {{e.message}}"
  }}
}}

fn main() {{
  print(told(net.connect_unix("notes.txt", 100)))
  print(told(net.connect_unix("left.sock", 100)))
  print(told(net.connect_unix("", 100)))
  print(told(net.connect_unix("a\0b", 100)))
  print(told(net.connect_unix("x".repeat(200), 100)).contains("the path is too long"))
  print(listening("notes.txt"))
  print(listening("nowhere/a.sock"))
  print(listening("closed/a.sock"))
  print(listening("left.sock"))
}}
"#
    );
    let exe = build(&d, &src, true);
    fs::set_permissions(d.at("closed"), fs::Permissions::from_mode(0o500)).unwrap();
    let said = run(&d, &exe);
    fs::set_permissions(d.at("closed"), fs::Permissions::from_mode(0o700)).unwrap();
    let busy = if cfg!(target_os = "macos") {
        ", or is too busy"
    } else {
        ""
    };
    // (The administrator, as in a container, may write anywhere.)
    let closed = if said.lines().nth(7) == Some("listens") {
        "listens"
    } else {
        "Forbidden: can't listen at closed/a.sock: this program may not make files in that folder"
    };
    assert_eq!(
        said,
        format!(
            "Unavailable: could not connect to notes.txt: it's a file, but not a socket\n\
             Unavailable: could not connect to left.sock: nobody answers: the program that listened there has ended{busy}\n\
             Invalid: could not connect to : it isn't the path of a file\n\
             Invalid: could not connect to a\0b: it isn't the path of a file\n\
             true\n\
             Invalid: can't listen at notes.txt: there is a file with that name already, and it isn't a socket\n\
             Unavailable: can't listen at nowhere/a.sock: its folder doesn't exist\n\
             {closed}\n\
             listens\n"
        )
    );
    assert_eq!(
        fs::read_to_string(d.at("notes.txt")).unwrap(),
        "important",
        "a file that isn't a socket is never touched"
    );
    assert!(!d.at("left.sock").exists());
}

#[test]
fn the_file_says_who_may_connect() {
    let d = Dir::new("who");
    let src = r#"import net

fn main() -> ! {
  let a = net.listen_unix("me.sock", net.OnlyMe)?
  let b = net.listen_unix("group.sock", net.MyGroup)?
  let c = net.listen_unix("all.sock", net.Everybody)?
  print("ready")
  let _ = a.accept()
  // Only its own file goes: another program has this name now.
  a.close_listener()
  b.close_listener()
  c.close_listener()
}
"#;
    let exe = build(&d, src, true);
    let p = start(&d, &exe, &[]);
    drop(connected(&d.at("all.sock")));
    let mode = |n: &str| fs::metadata(d.at(n)).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        [mode("me.sock"), mode("group.sock"), mode("all.sock")],
        [0o600, 0o660, 0o666]
    );
    fs::remove_file(d.at("group.sock")).unwrap();
    let other = UnixListener::bind(d.at("group.sock")).unwrap();
    drop(UnixStream::connect(d.at("me.sock")).unwrap());
    assert_eq!(finish(p), "ready\n");
    assert!(!d.at("me.sock").exists() && !d.at("all.sock").exists());
    assert!(d.at("group.sock").exists());
    drop(other);
}

#[test]
fn a_process_that_crashes_takes_its_file_with_it() {
    let d = Dir::new("crash");
    let src = r#"import fs
import net
import time

fn server() {
  let s = net.listen_unix("s.sock", net.OnlyMe) catch e {
    panic(e.message)
  }
  let _ = s.accept()
  panic("something went wrong")
}

fn main() -> ! {
  spawn server()
  while not fs.exists("s.sock") {
    time.sleep(5)
  }
  let c = net.connect_unix("s.sock", 1_000)?
  c.close()
  for _ in 0..400 {
    if fs.exists("s.sock") {
      time.sleep(5)
    }
  }
  print("still there: {fs.exists("s.sock")}")
}
"#;
    let said = run(&d, &build(&d, src, true));
    assert!(said.contains("still there: false"), "{said}");
}

extern "C" {
    fn listen(fd: i32, backlog: i32) -> i32;
}

/// More want to connect than the other program takes: it waits as long as it
/// was told, and no longer; and it gets in when there's room.
#[test]
fn a_program_that_is_too_busy() {
    use std::os::fd::AsRawFd;
    let d = Dir::new("busy");
    let server = UnixListener::bind(d.at("busy.sock")).unwrap();
    unsafe { listen(server.as_raw_fd(), 1) };
    let src = format!(
        r#"import net
import time
{KIND}
fn main() {{
  var kept: List[net.Conn] = []
  for _ in 0..50 {{
    let began = time.now_ms()
    match net.connect_unix("busy.sock", 150) {{
      ok(c) -> kept.push(c)
      err(e) -> {{
        print("{{kind(e)}} {{time.now_ms() - began < 5_000}} {{e.message}}")
        print("go")
        break
      }}
    }}
  }}
  for c in kept {{
    c.close()
  }}
}}
"#
    );
    let said = run(&d, &build(&d, &src, true));
    let why = if cfg!(target_os = "macos") {
        "nobody answers: the program that listened there has ended, or is too busy"
    } else {
        "too many programs wait for it already"
    };
    assert_eq!(
        said,
        format!("Unavailable true could not connect to busy.sock: {why}\ngo\n")
    );
}

#[test]
fn the_web_over_one() {
    let d = Dir::new("web");
    let src = r#"import http
import net

fn route(req: http.Request) -> http.Response {
  if req.path == "/moved" {
    return http.redirect("/here")
  }
  http.text("{req.method} {req.path} {req.header("Host") ?? ""} [{req.ip()}] {req.body}")
}

fn serve() {
  http.serve_unix("shop.sock", net.OnlyMe, route, http.Immediate) catch e {
    print(e.message)
  }
}

fn main() -> ! {
  spawn serve()
  let shop = http.over_unix("shop.sock").base_url("http://shop").retry(100, 10)
  for i in 0..3 {
    print(shop.get("/orders/{i}")?.body)
  }
  print(shop.with_body("latte", "text/plain").send("POST", "/orders")?.body)
  print(shop.get("/moved")?.body)

  // The network's proxy has nothing to do with it, and neither has a server
  // called `shop` that the network may have.
  let closed = http.over_unix("nobody.sock").get("http://shop/") catch e {
    print(e.message)
    http.text("")
  }
  print("[{closed.body}]")
  let outside = http.over_unix("shop.sock").public_only().get("http://shop/") catch e {
    print(e.message)
    http.text("")
  }
  print("[{outside.body}]")
}
"#;
    let exe = build(&d, src, true);
    let p = Command::new(&exe)
        .current_dir(&d.0)
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert_eq!(
        finish(p),
        "GET /orders/0 shop [] \n\
         GET /orders/1 shop [] \n\
         GET /orders/2 shop [] \n\
         POST /orders shop [] latte\n\
         GET /here shop [] \n\
         could not connect to nobody.sock: there is no such file: nothing listens there, or not yet\n\
         []\n\
         public_only allows only servers of the internet, and shop.sock is on this computer\n\
         []\n"
    );
}

/// As nginx or systemd would: another program asks, and then stops it.
#[test]
fn a_server_that_is_stopped_removes_its_file() {
    let d = Dir::new("stop");
    let src = r#"import http
import net

fn main() -> ! {
  http.serve_unix("app.sock", net.MyGroup, fn(req) => http.text(req.path), http.Graceful(5))?
}
"#;
    let exe = build(&d, src, true);
    let p = start(&d, &exe, &[]);
    let mut c = connected(&d.at("app.sock"));
    c.write_all(b"GET /menu HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut got = String::new();
    c.read_to_string(&mut got).unwrap();
    assert!(
        got.starts_with("HTTP/1.1 200") && got.ends_with("/menu"),
        "{got}"
    );
    assert!(Command::new("kill")
        .arg(p.id().to_string())
        .status()
        .unwrap()
        .success());
    finish(p);
    assert!(!d.at("app.sock").exists());
}

const ASKS: &str = r#"import net

fn main() {
  for path in ["a.sock", "deep/a.sock", "../other.sock"] {
    match net.connect_unix(path, 100) {
      ok(_) -> print("connected")
      err(e) -> print(e.message)
    }
  }
}
"#;

fn project(d: &Dir, json: &str) -> String {
    d.write("binx.json", json);
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(&d.0)
        .args(["run", "main.bx"])
        .output()
        .unwrap();
    text(&o)
}

#[test]
fn strict_network_lists_each() {
    let d = Dir::new("strict");
    d.write("main.bx", ASKS);
    let here = d.0.display();
    let no = "binx.json's \"strict_network\" doesn't list it";
    let nobody = "there is no such file: nothing listens there, or not yet";

    // Every server of the network isn't every program of the computer.
    let said = project(&d, r#"{"name": "a", "strict_network": ["*", "*:*"]}"#);
    assert_eq!(said.matches(no).count(), 3, "{said}");
    let said = project(
        &d,
        &format!(r#"{{"name": "a", "strict_network": ["unix:{here}/*.sock"]}}"#),
    );
    assert!(
        said.contains(&format!("could not connect to a.sock: {nobody}")),
        "{said}"
    );
    assert!(
        said.contains(&format!("could not connect to deep/a.sock: {no}")),
        "{said}"
    );
    assert!(
        said.contains(&format!("could not connect to ../other.sock: {no}")),
        "{said}"
    );

    // And the list of a socket opens nothing on the network.
    d.write(
        "main.bx",
        "import net\n\nfn main() {\n  match net.connect(\"-\", 1) {\n    ok(_) -> print(\"connected\")\n    err(e) -> print(e.message)\n  }\n}\n",
    );
    let said = project(&d, r#"{"name": "a", "strict_network": ["unix:/-"]}"#);
    assert!(said.contains(no), "{said}");

    for wrong in ["unix:run/a.sock", "unix:/run/../a.sock", "unix:/run/"] {
        let said = project(
            &d,
            &format!(r#"{{"name": "a", "strict_network": ["{wrong}"]}}"#),
        );
        assert!(
            said.contains("a Unix socket is written with its whole path, like unix:/run/shop.sock"),
            "{said}"
        );
    }
}

/// The program behind a socket (Docker's) can often do what this one may not.
#[test]
fn the_sandbox_allows_none() {
    let d = Dir::new("box");
    d.write("main.bx", ASKS);
    let _there = UnixListener::bind(d.at("a.sock")).unwrap();
    let said = project(
        &d,
        r#"{"name": "a", "sandbox": {"network": true, "write": ["."], "unsupported": "warn"}}"#,
    );
    if said.contains("unsupported") || said.contains("can't enforce") {
        skip("sandbox", "the sandbox can't be enforced here");
        return;
    }
    assert!(
        said.contains("could not connect to a.sock: the sandbox keeps the program away from other programs' sockets"),
        "{said}"
    );
}

/// `binx.behaviour` writes them with their path, and compares them.
#[test]
fn known_behaviour() {
    let d = Dir::new("known");
    d.write(
        "main.bx",
        r#"import net

fn main() {
  match net.listen_unix("a.sock", net.OnlyMe) {
    ok(s) -> {
      print("listens")
      match net.connect_unix("a.sock", 100) {
        ok(_) -> print("connected")
        err(e) -> print(e.message)
      }
      s.close_listener()
    }
    err(e) -> print(e.message)
  }
}
"#,
    );
    let here = d.0.display().to_string();
    let json = r#"{"name": "a", "behaviour": "refuse"}"#;
    let listed = |listen: &str, connect: &str| {
        d.write(
            "binx.behaviour",
            &format!(r#"{{"app": {{"listen": ["{listen}"], "connect": ["{connect}"]}}}}"#),
        );
        project(&d, json)
    };
    let said = listed(&format!("unix:{here}/a.sock"), &format!("unix:{here}/*"));
    assert!(said.contains("listens\nconnected"), "{said}");
    // Every computer and port isn't a Unix socket.
    let said = listed(&format!("unix:{here}/a.sock"), "*:*");
    assert!(
        said.contains(&format!(
            "refused: your code connects to unix:{here}/a.sock"
        )),
        "{said}"
    );
    let said = listed("8080", "*:*");
    assert!(
        said.contains(&format!("refused: your code listens on unix:{here}/a.sock")),
        "{said}"
    );
}

/// A server too busy to take the next visitor (its queue is full) is still there: macOS refuses
/// connections to it, and a second program took its socket away.
#[test]
fn a_busy_server_keeps_its_socket() {
    let d = Dir::new("full");
    let listener = UnixListener::bind(d.at("s.sock")).unwrap();
    // Until it's full, or as many as macOS lets wait.
    let waiting: Vec<_> = (0..128)
        .map_while(|_| UnixStream::connect(d.at("s.sock")).ok())
        .collect();
    assert!(!waiting.is_empty());
    let exe = build(
        &d,
        "import net\n\nfn main() {\n  match net.listen_unix(\"s.sock\", net.OnlyMe) {\n    ok(_) -> print(\"took it\")\n    err(Unavailable) -> print(\"there is one\")\n    err(e) -> print(e.message)\n  }\n}\n",
        true,
    );
    let run = || text(&Command::new(&exe).current_dir(&d.0).output().unwrap());
    assert_eq!(run(), "there is one\n");
    // And once it has ended, its file is taken over, as before.
    drop((waiting, listener));
    assert_eq!(run(), "took it\n");
}

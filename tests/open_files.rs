//! What a program does with the files it has open, and when it may open no more: the locks of
//! a database, the connections a helper program could keep, and the reasons it gives.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("binx-open-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn write(&self, name: &str, text: &str) {
        let at = self.0.join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }

    /// Builds `main.bx` of `folder` into `p`.
    fn build(&self, folder: &str) -> PathBuf {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .current_dir(self.0.join(folder))
            .args(["build", "main.bx", "-o", "p"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        self.0.join(folder).join("p")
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

/// Runs `exe` where it is, with room for `files` open files.
fn with_files(files: u32, exe: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("sh");
    c.current_dir(exe.parent().unwrap())
        .args(["-c", &format!("ulimit -n {files}; exec \"$0\" \"$@\"")])
        .arg(exe)
        .args(args);
    c
}

/// Opens files until there are no more to be had.
const FILL: &str = r#"
fn fill() -> List[fs.File] {
  var held: List[fs.File] = []
  while true {
    match fs.open("main.bx") {
      ok(f) -> held.push(f)
      err(_) -> break
    }
  }
  held
}

fn let_go(held: List[fs.File]) {
  for f in held {
    f.close() catch _ {}
  }
}
"#;

// ---------------------------------------------------------------- C in a program of its own

/// A helper asked for when no file was free left its answer unread, and every package then got
/// the helper of the one that had asked before: the price of 70 coffees was taken for a dose.
#[test]
fn each_package_keeps_its_own_c() {
    let d = Dir::new("isolated");
    for (name, function, times) in [("price", "price_of", 325), ("dose", "dose_for", 2)] {
        d.write(
            &format!("{name}/binx.json"),
            &format!("{{\"name\": \"{name}\"}}"),
        );
        d.write(
            &format!("{name}/c/{name}.c"),
            &format!(
                "#include \"binx.h\"\n\nint64_t {function}(int64_t n) {{ return n * {times}; }}\n"
            ),
        );
        d.write(
            &format!("{name}/{name}.bx"),
            &format!("extern fn {function}(n: Int) -> Int\n\nfn of(n: Int) -> Int {{\n  {function}(n)\n}}\n"),
        );
    }
    d.write(
        "app/binx.json",
        r#"{"name": "app", "dependencies": {"price": "../price", "dose": "../dose"},
            "permissions": {"price": ["c"], "dose": ["c"]}, "c": "isolated"}"#,
    );
    d.write(
        "app/main.bx",
        &format!(
            r#"import dose
import fs
import price
import process

fn ask_price(out: Channel[String]) {{
  out.send("price {{price.of(3)}}")
}}

fn ask_dose(out: Channel[String]) {{
  out.send("dose {{dose.of(70)}}")
}}

fn say(p: Process, out: Channel[String]) {{
  match p.wait() {{
    Finished -> print(out.receive() ?? "nothing")
    Crashed(why) -> print("crashed: {{why}}")
    _ -> print("stopped")
  }}
}}
{FILL}
fn main() {{
  let out: Channel[String] = channel(10)
  let held = fill()
  say(spawn ask_price(out), out)
  let_go(held)
  for _ in 0..3 {{
    say(spawn ask_price(out), out)
    say(spawn ask_dose(out), out)
  }}
}}
"#
        ),
    );
    let exe = d.build("app");
    let o = with_files(64, &exe, &[]).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    let (first, rest) = said.split_once('\n').unwrap();
    assert!(
        first.contains("can't be called now: too many files are open"),
        "{}",
        text(&o)
    );
    assert_eq!(rest, "price 975\ndose 140\n".repeat(3), "{}", text(&o));
}

// ---------------------------------------------------------------- the locks of a database

/// A program that copies its data folder, or reads the database's file, while one of its
/// transactions is open gave up SQLite's locks: another program wrote in the middle of it, and
/// what that one had been told was saved was gone.
#[test]
fn reading_a_database_s_files_keeps_its_locks() {
    let d = Dir::new("locks");
    d.write(
        "main.bx",
        r#"import fs
import io
import os
import sqlite

fn look(what: String) -> ! {
  if what == "file" {
    let _ = fs.read_bytes("data/bank.db")?
  }
  if what == "folder" {
    for name in fs.list("data")? {
      fs.copy("data/{name}", "copy-{name}")?
    }
  }
}

fn main() -> ! {
  let args = os.args()
  let db = sqlite.open("data/bank.db?journal_mode={args[1]}&busy_timeout=20000")?
  if args[0] == "make" {
    db.run("create table a (id integer primary key, n integer, filler text)")?
    db.run("insert into a (n, filler) with recursive c(x) as (select 1 union all select x + 1 from c where x < 3000) select 0, hex(randomblob(100)) from c")?
  }
  if args[0] == "bank" {
    print("asks")
    db.run("update a set n = n + 1")?
  }
  if args[0] == "ask" {
    let sums: List[Int] = db.query("select distinct n from a")?
    print("{sums.len()} {sums[0]}")
  }
  if args[0] == "shop" {
    db.transaction(fn(tx: sqlite.Conn) -> ! {
      tx.run("update a set n = n + 100")?
      // Many times: what it keeps open meanwhile mustn't grow.
      for _ in 0..200 {
        look(args[2])?
      }
      print("ready")
      let _ = io.read_line()
      tx.run("update a set n = n + 100")?
    })?
  }
}
"#,
    );
    let exe = d.build("");
    for mode in ["delete", "wal"] {
        for what in ["file", "folder"] {
            let _ = fs::remove_dir_all(d.0.join("data"));
            fs::create_dir(d.0.join("data")).unwrap();
            let run = |args: &[&str]| {
                let mut c = with_files(64, &exe, args);
                c.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                c.spawn().unwrap()
            };
            let made = run(&["make", mode]).wait_with_output().unwrap();
            assert!(made.status.success(), "{}", text(&made));

            let mut shop = run(&["shop", mode, what]);
            let mut ready = [0; 6];
            shop.stdout
                .as_mut()
                .unwrap()
                .read_exact(&mut ready)
                .unwrap();
            assert_eq!(&ready, b"ready\n");

            // The other program has to wait until the transaction ends.
            let mut bank = run(&["bank", mode]);
            let mut asks = [0; 5];
            bank.stdout.as_mut().unwrap().read_exact(&mut asks).unwrap();
            std::thread::sleep(Duration::from_millis(700));
            let early = bank.try_wait().unwrap().is_some();
            shop.stdin.take().unwrap().write_all(b"\n").unwrap();
            for (who, child) in [("shop", shop), ("bank", bank)] {
                let o = child.wait_with_output().unwrap();
                assert!(o.status.success(), "{who}, {mode}, {what}: {}", text(&o));
            }
            assert!(
                !early,
                "{mode}, {what}: wrote in the middle of a transaction"
            );
            let sums = run(&["ask", mode]).wait_with_output().unwrap();
            assert_eq!(text(&sums), "1 201\n", "{mode}, {what}");
        }
    }
}

// ---------------------------------------------------------------- the helper of temp_dir

/// The helper that removes the temporary folder kept a copy of every connection open when it
/// was started: whatever the program closed, the client never heard of it (macOS).
#[test]
fn temp_dir_s_helper_keeps_no_connection() {
    let d = Dir::new("helper");
    d.write(
        "main.bx",
        r#"import fs
import io
import net

fn main() -> ! {
  let l = net.listen_on("127.0.0.1", 0)?
  print("{l.port}")
  var held: List[net.Conn] = []
  while held.len() < 300 {
    match l.accept() {
      some(c) -> held.push(c)
      none -> break
    }
  }
  let _ = fs.temp_dir()?
  for c in held {
    c.close()
  }
  print("closed")
  let _ = io.read_line()
}
"#,
    );
    let mut p = with_files(2000, &d.build(""), &[])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = p.stdout.take().unwrap();
    let mut line = |want: &mut String| {
        let mut b = [0];
        while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
            want.push(b[0] as char);
        }
    };
    let mut port = String::new();
    line(&mut port);
    let held: Vec<TcpStream> = (0..300)
        .map(|_| TcpStream::connect(format!("127.0.0.1:{port}")).unwrap())
        .collect();
    let mut closed = String::new();
    line(&mut closed);
    assert_eq!(closed, "closed");
    let mut open = 0;
    for mut c in held {
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        if c.read(&mut [0]).ok() != Some(0) {
            open += 1;
        }
        if open > 3 {
            break;
        }
    }
    p.kill().unwrap();
    p.wait().unwrap();
    assert_eq!(open, 0, "clients that never hear that it closed");
}

/// An update takes the program's file away while it runs: its first temporary folder is made all
/// the same, and removed when it ends. Another file in that place isn't started.
#[test]
fn temp_dir_after_the_program_s_file_was_replaced() {
    for replaced in [false, true] {
        let d = Dir::new(if replaced { "replaced" } else { "gone" });
        d.write(
            "main.bx",
            r#"import fs
import io

fn main() -> ! {
  print("runs")
  let _ = io.read_line()
  let dir = fs.temp_dir()?
  fs.write("{dir}/a.txt", "a")?
  print(dir)
  let _ = io.read_line()
}
"#,
        );
        let exe = d.build("");
        let mut p = Command::new(&exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = p.stdout.take().unwrap();
        out.read_exact(&mut [0; 5]).unwrap();
        fs::remove_file(&exe).unwrap();
        if replaced {
            d.write(
                "new",
                "#!/bin/sh\necho started > \"$(dirname \"$0\")/started\"\n",
            );
            fs::set_permissions(
                d.0.join("new"),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
            fs::rename(d.0.join("new"), &exe).unwrap();
        }
        let mut keys = p.stdin.take().unwrap();
        keys.write_all(b"\n").unwrap();
        let mut dir = String::new();
        let mut b = [0];
        while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
            dir.push(b[0] as char);
        }
        assert!(Path::new(&dir).join("a.txt").exists(), "{dir}");
        keys.write_all(b"\n").unwrap();
        assert!(p.wait().unwrap().success());
        for _ in 0..100 {
            if !Path::new(&dir).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!Path::new(&dir).exists(), "{dir} stays");
        assert!(!d.0.join("started").exists(), "it started the new file");
    }
}

// ---------------------------------------------------------------- the reason

/// With no file free: a good certificate was called invalid, and a web server stopped its
/// process and spoke of "too many servers", where its `-> !` promises a failure.
#[test]
fn says_that_too_many_files_are_open() {
    let d = Dir::new("reasons");
    d.write(
        "main.bx",
        &format!(
            r#"import fs
import http
import tls

fn secure(when: String) {{
  match tls.listen_on("127.0.0.1", 0, "cert.pem", "key.pem") {{
    ok(l) -> l.close_listener()
    err(e) -> print("{{when}}: {{e.message}}")
  }}
}}
{FILL}
fn main() -> ! {{
  var held = fill()
  secure("first")
  let_go(held)
  secure("never said")
  held = fill()
  secure("then")
  match tls.connect_with("localhost", 1, "cert.pem") {{
    ok(_) -> print("connected")
    err(e) -> print("client: {{e.message}}")
  }}

  // One for the listener, and none for the signals.
  match held.pop() {{
    some(f) -> f.close()?
    none -> {{}}
  }}
  http.serve_at("127.0.0.1", 0, fn(_req) => http.text("hello"), http.Immediate) catch e {{
    print("server: {{e.message}}")
  }}
  // And it let its listener go.
  match fs.open("main.bx") {{
    ok(_) -> print("one is free again")
    err(e) -> print(e.message)
  }}
  let_go(held)
}}
"#
        ),
    );
    let pem = Command::new("openssl")
        .current_dir(&d.0)
        .args("req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -days 30 -subj /CN=localhost".split(' '))
        .output()
        .unwrap();
    assert!(pem.status.success(), "{}", text(&pem));
    let o = with_files(64, &d.build(""), &[]).output().unwrap();
    // (Linux gives the random numbers that TLS starts with without a file.)
    let said = text(&o).replacen(
        "first: could not read the certificate \"cert.pem\":",
        "first: TLS could not start:",
        1,
    );
    assert_eq!(
        said,
        "first: TLS could not start: too many files are open
then: could not read the certificate \"cert.pem\": too many files are open
client: could not read the certificate authorities \"cert.pem\": too many files are open
server: http: can't listen for the signals that stop it: too many files are open
one is free again
"
    );
}

// ---------------------------------------------------------------- what "not found" means

/// With no file left to open, a row that is there "wasn't found": `db.one` gave `none`, and a
/// route its 404. So did a sort that needs a file for a moment, and a time zone.
#[test]
fn a_file_that_cant_be_opened_isnt_a_missing_row() {
    let d = Dir::new("missing");
    d.write(
        "main.bx",
        &format!(
            r#"import fs
import sqlite
import time
{FILL}
type Customer {{
  name: String
}}

fn said[T](got: T?!) -> String {{
  match got {{
    ok(some(_)) -> "there"
    ok(none) -> "none"
    err(Unavailable) -> "unavailable"
    err(e) -> "{{e.message}}"
  }}
}}

fn first(db: sqlite.Conn) -> Customer?! {{
  db.one("select name from customers where id = 1")
}}

fn last(db: sqlite.Conn) -> Customer?! {{
  db.one("select max(name) as name from (select name from customers order by name limit 100000 offset 10)")
}}

fn zone() -> time.Zone?! {{
  let z = time.zone("America/Montreal")
  z
}}

fn main() -> ! {{
  let db = sqlite.pool("shop.db", 4)
  db.exec("create table customers (id integer primary key, name text not null)")
  db.exec("with recursive n(i) as (select 1 union all select i + 1 from n where i < 40000) insert into customers (name) select printf('%0200d', (i * 7919) % 40009) from n")
  let one = db.acquire()
  let held = fill()
  print("{{said(first(db))}} {{said(last(one))}} {{said(zone())}}")
  match sqlite.open("other.db") {{
    ok(_) -> print("?")
    err(Unavailable) -> print("unavailable")
    err(e) -> print(e.message)
  }}
  let_go(held)
  print("{{said(first(db))}} {{said(last(one))}} {{said(zone())}}")
  one.close()
}}
"#
        ),
    );
    let o = with_files(64, &d.build(""), &[]).output().unwrap();
    assert_eq!(
        text(&o),
        "unavailable unavailable unavailable\nunavailable\nthere there there\n"
    );
}

/// Every write to the file of an open database kept one more file open, until there was none.
#[test]
fn writing_to_a_database_s_file_keeps_none_open() {
    let d = Dir::new("appends");
    d.write(
        "main.bx",
        r#"import fs
import os
import sqlite

fn main() -> ! {
  let db = sqlite.open("b.db")
  db.run("create table t (x integer)")
  let before = os.usage().open_files
  for _ in 0..400 {
    fs.append("b.db", "")
  }
  print(os.usage().open_files - before < 10)
  db.close()
}
"#,
    );
    let o = with_files(64, &d.build(""), &[]).output().unwrap();
    assert_eq!(text(&o), "true\n");
}

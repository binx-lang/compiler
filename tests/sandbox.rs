//! binx.json's "sandbox": the operating system stops the program from doing
//! more than it declared (runtime/sandbox.c), and the build refuses code
//! that needs what the sandbox denies.
//!
//! Where the system can't enforce it (an emulated Linux without Landlock or
//! seccomp, such as Intel Linux under QEMU), the program must refuse to
//! start, never run unprotected: the tests check that instead.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sandbox-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env_remove("BINX_SANDBOX_CHECK")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn project(dir: &Path, sandbox: &str, main: &str) {
    let sb = if sandbox.is_empty() {
        String::new()
    } else {
        format!(",\n  \"sandbox\": {sandbox}")
    };
    fs::write(
        dir.join("binx.json"),
        format!("{{\n  \"name\": \"app\",\n  \"version\": \"0.1.0\",\n  \"edition\": \"2027\"{sb}\n}}\n"),
    )
    .unwrap();
    fs::write(dir.join("main.bx"), main).unwrap();
}

fn build(dir: &Path) -> PathBuf {
    let o = binx(dir, &["build", "main.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    dir.join("app")
}

fn run(exe: &Path, dir: &Path, check: bool) -> Output {
    let mut c = Command::new(exe);
    c.current_dir(dir).env_remove("BINX_SANDBOX_CHECK");
    if check {
        c.env("BINX_SANDBOX_CHECK", "1");
    }
    c.output().unwrap()
}

/// Can this system enforce the sandbox? macOS and Linux on ARM (the
/// machines BinX is tested on natively) must. A refusal is the only other
/// answer allowed, with its message.
fn enforced(o: &Output) -> bool {
    let t = text(o);
    if t.contains("the sandbox binx.json asks for can't be enforced on this system") {
        assert!(
            cfg!(all(target_os = "linux", target_arch = "x86_64")),
            "must be enforced here: {t}"
        );
        assert!(!o.status.success(), "{t}");
        assert!(t.contains("\"unsupported\": \"warn\""), "{t}");
        skip("sandbox", "the sandbox can't be enforced on this system");
        return false;
    }
    true
}

const FILES: &str = r#"import fs

fn main() {
  // Allowed: reading data, writing out.
  print(fs.read("data/city.txt") ?? "can't read data")
  fs.write("out/report.txt", "ok") catch e {
    print("can't write out: {e.message}")
  }

  // Not allowed: anything else.
  print(fs.read("../outside.txt") ?? "can't read outside")
  fs.write("elsewhere.txt", "no") catch e {
    print("can't write elsewhere: {e.message}")
  }
}
"#;

/// What changes a file without opening it: copies, links, permissions,
/// dates.
const CHANGES: &str = r#"import fs
import time

fn tried(what: String, done: !) {
  done catch e {
    print("{what}: refused {e.message.contains("sandbox")}")
    return
  }
  print("{what}: done")
}

fn main() -> ! {
  // Inside.
  tried("copy in", fs.copy("data/run.sh", "out/run.sh"))
  print("{fs.info("out/run.sh").permissions()} {fs.entries("out").len()}")
  tried("link in", fs.link("../../outside.txt", "out/way"))
  // A link leads nowhere new.
  tried("read by the link", through("out/way"))
  tried("copy by the link", fs.copy("out/way", "out/stolen.txt"))
  tried("write by the link", fs.write("out/way", "changed"))
  tried("copy onto the link", fs.copy("data/run.sh", "out/way"))

  // Outside.
  tried("copy out", fs.copy("data/run.sh", "../copy.sh"))
  tried("link out", fs.link("outside.txt", "../link"))
  tried("permissions out", fs.set_permissions("../outside.txt", "777"))
  tried("permissions by the link", fs.set_permissions("out/way", "777"))
  tried("date out", fs.set_changed("../outside.txt", time.now()))
  // A folder that is only read.
  tried("permissions of what is read", fs.set_permissions("data/run.sh", "777"))
}

fn through(path: String) -> ! {
  let _ = fs.read(path)
}
"#;

#[test]
fn copies_links_and_permissions_stay_inside_too() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("changes");
    let w = d.join("app");
    fs::create_dir_all(w.join("data")).unwrap();
    fs::create_dir_all(w.join("out")).unwrap();
    fs::write(w.join("data/run.sh"), "echo").unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    fs::set_permissions(w.join("data/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(d.join("outside.txt"), "secret").unwrap();
    fs::set_permissions(d.join("outside.txt"), fs::Permissions::from_mode(0o600)).unwrap();
    project(&w, r#"{"read": ["data"], "write": ["out"]}"#, CHANGES);
    let exe = build(&w);
    let o = run(&exe, &w, false);
    if enforced(&o) {
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        let (inside, outside) = t.split_at(t.find("read by the link").unwrap_or(0));
        assert_eq!(
            inside,
            "copy in: done\n755 1\nlink in: done\n",
            "{}",
            text(&o)
        );
        assert_eq!(outside.lines().count(), 10, "{t}");
        assert!(
            outside.lines().all(|l| l.ends_with(": refused true")),
            "{t}"
        );
        assert_eq!(fs::read_to_string(d.join("outside.txt")).unwrap(), "secret");
        assert_eq!(mode(&d.join("outside.txt")), 0o600);
        assert_eq!(mode(&w.join("data/run.sh")), 0o755);
        assert!(!d.join("copy.sh").exists() && d.join("link").symlink_metadata().is_err());
    }
}

#[test]
fn files_outside_the_listed_folders_are_refused() {
    let d = temp("files");
    let w = d.join("app");
    fs::create_dir_all(w.join("data")).unwrap();
    fs::create_dir_all(w.join("out")).unwrap();
    fs::write(w.join("data/city.txt"), "Montreal").unwrap();
    fs::write(d.join("outside.txt"), "secret").unwrap();
    project(&w, r#"{"read": ["data"], "write": ["out"]}"#, FILES);
    let exe = build(&w);
    let o = run(&exe, &w, false);
    if enforced(&o) {
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "Montreal\ncan't read outside\ncan't write elsewhere: could not write \"elsewhere.txt\": not allowed (by binx.json's \"sandbox\": list its folder in \"read\" or \"write\")\n"
        );
        assert_eq!(fs::read_to_string(w.join("out/report.txt")).unwrap(), "ok");
        assert!(!w.join("elsewhere.txt").exists());

        // What the sandbox stops that BinX code can't even ask for.
        let c = run(&exe, &w, true);
        assert_eq!(
            String::from_utf8_lossy(&c.stdout),
            "sandbox: on\n  network:                blocked\n  reading /etc/passwd:    blocked\n  writing a file in /tmp: blocked\n  changing permissions:   blocked\n  starting a process:     blocked\n  other programs:         blocked\n"
        );
    }

    // The same program without a sandbox: everything allowed.
    project(&w, "", FILES);
    let exe = build(&w);
    let c = run(&exe, &w, true);
    assert_eq!(
        String::from_utf8_lossy(&c.stdout),
        "sandbox: off (binx.json has no \"sandbox\")\n  network:                allowed\n  reading /etc/passwd:    allowed\n  writing a file in /tmp: allowed\n  changing permissions:   allowed\n  starting a process:     allowed\n  other programs:         allowed\n"
    );
    let o = run(&exe, &w, false);
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("Montreal\nsecret\n"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

const SERVER: &str = r#"import net
import time

fn serve(l: net.Listener) {
  match l.accept() {
    some(c) -> {
      let got = c.read() ?? ""
      c.write("hello, {got}")
      c.close()
    }
    none -> print("accept failed")
  }
}

fn main() -> ! {
  match net.listen(47195) {
    some(l) -> spawn serve(l)
    none -> print("can't listen")
  }
  let c = net.connect("localhost", 47195)?
  c.write("Montreal")
  print(c.read() ?? "nothing")

  // Time zones are the system's files: the sandbox lets the runtime read them.
  let z = time.zone("America/Montreal")?
  print(time.date_time(2027, 7, 1, 12, 0, 0).in_zone(z).hour())
}
"#;

#[test]
fn the_network_when_allowed_and_what_the_runtime_needs() {
    let d = temp("net");
    project(&d, r#"{"network": true}"#, SERVER);
    let exe = build(&d);
    let o = run(&exe, &d, false);
    if enforced(&o) {
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(String::from_utf8_lossy(&o.stdout), "hello, Montreal\n8\n");
        let c = run(&exe, &d, true);
        assert_eq!(
            String::from_utf8_lossy(&c.stdout),
            "sandbox: on\n  network:                allowed\n  reading /etc/passwd:    blocked\n  writing a file in /tmp: blocked\n  changing permissions:   blocked\n  starting a process:     blocked\n  other programs:         blocked\n"
        );
        // `binx run` turns `binx top` on: its socket still works.
        let r = binx(&d, &["run", "main.bx"]);
        assert!(r.status.success(), "{}", text(&r));
        assert!(text(&r).contains("hello, Montreal\n8\n"), "{}", text(&r));
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_crash_inside_the_sandbox_still_says_where() {
    let d = temp("crash");
    project(
        &d,
        "true",
        "fn pick(xs: List[Int], i: Int) -> Int {\n  xs[i]\n}\n\nfn main() {\n  print(pick([1, 2, 3], 7))\n}\n",
    );
    let exe = build(&d);
    let o = run(&exe, &d, false);
    if enforced(&o) {
        assert_eq!(o.status.code(), Some(101));
        assert!(
            text(&o).contains("panic: list index out of bounds: the index is 7, but the list has 3 items (indexes 0 to 2) (at main.bx:2)"),
            "{}",
            text(&o)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_build_refuses_code_that_needs_what_the_sandbox_denies() {
    let d = temp("refuse");
    project(&d, "true", "import net\nimport fs\n\nfn main() {\n  match net.listen(47196) {\n    some(l) -> print(\"listening\")\n    none -> print(\"no\")\n  }\n  print(fs.exists(\"x\"))\n}\n");
    let o = binx(&d, &["build", "main.bx", "-o", "app"]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains(
            "this program uses the network (`import net`), which binx.json's sandbox doesn't allow"
        ),
        "{t}"
    );
    assert!(t.contains("\"sandbox\": {\"network\": true}"), "{t}");
    assert!(
        t.contains(
            "this program uses files (`import fs`), which binx.json's sandbox doesn't allow"
        ),
        "{t}"
    );
    assert!(
        t.contains("\"sandbox\": {\"read\": [\"config\"], \"write\": [\"data\"]}"),
        "{t}"
    );

    // Allowing them builds it, and the settings say what the sandbox allows.
    project(
        &d,
        r#"{"network": true, "read": ["config"], "write": ["data"]}"#,
        "import fs\n\nfn main() {\n  print(fs.exists(\"x\"))\n}\n",
    );
    let o = binx(&d, &["build", "main.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("sandboxed by the system: the network, reading config, writing data, never starting other programs (binx.json \"sandbox\")"),
        "{}",
        text(&o)
    );
    // Only `build` does: on the others the program's own words come first
    // (every new project has a sandbox).
    fs::write(d.join("a_test.bx"), "fn test_a() {\n  assert(true)\n}\n").unwrap();
    for args in [&["run", "main.bx"][..], &["check", "main.bx"], &["test"]] {
        let o = binx(&d, args);
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        assert!(!text(&o).contains("settings:"), "{args:?}: {}", text(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// A SQLite database in a folder it may write: opened by a relative path,
/// with a second one attached, written, and read again. (macOS refused:
/// SQLite asks for the working directory, which isn't listed.)
#[test]
fn a_sqlite_database_in_a_listed_folder_works() {
    let d = temp("sqlite");
    fs::create_dir_all(d.join("data")).unwrap();
    project(
        &d,
        r#"{"write": ["data"]}"#,
        r#"import fs
import sqlite

fn main() -> ! {
  // (Refused too, for a relative path: the C library reads the working directory.)
  if not fs.real_path("data").ends_with("/data") {
    print(fs.real_path("data"))
  }
  let db = sqlite.open("data/shop.db")
  db.exec("create table if not exists orders (city text)", [])
  db.insert("insert into orders values (?)", ["Laval"])
  db.exec("attach 'data/old.db' as old", [])
  db.exec("create table if not exists old.orders (city text)", [])
  print("{db.query("select * from orders", []).len()} orders")
  let outside = sqlite.open("outside.db") catch _e {
    print("not outside")
    return
  }
  outside.close()
}
"#,
    );
    let exe = build(&d);
    let o = run(&exe, &d, false);
    if !enforced(&o) {
        return;
    }
    assert_eq!(text(&o), "1 orders\nnot outside\n");
    let o = run(&exe, &d, false);
    assert_eq!(text(&o), "2 orders\nnot outside\n");
    assert!(d.join("data/old.db").exists());
    assert!(!d.join("outside.db").exists());
}

/// A sandboxed program never starts another (that one wouldn't be
/// sandboxed): `import command` is refused at the build, and a SQLite
/// database counts as files.
#[test]
fn starting_programs_and_sqlite_files_are_refused_at_the_build() {
    let d = temp("programs");
    project(
        &d,
        r#"{"network": true}"#,
        "import command
import sqlite

fn main() -> ! {
  print(command.new(\"date\").run()?.output())
  let db = sqlite.open(\"shop.db\")?
  db.close()
}
",
    );
    let o = binx(&d, &["build", "main.bx", "-o", "app"]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("this program uses other programs (`import command`), which binx.json's sandbox doesn't allow"),
        "{t}"
    );
    assert!(
        t.contains("a sandboxed program never starts another"),
        "{t}"
    );
    assert!(
        t.contains(
            "this program uses files (`import sqlite`), which binx.json's sandbox doesn't allow"
        ),
        "{t}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_wrong_sandbox_setting_says_how_to_write_it() {
    let d = temp("bad");
    for (sb, want) in [
        ("\"yes\"", "\"sandbox\" is true, false, or like {\"network\": true, \"read\": [\"config\"], \"write\": [\"data\"]}"),
        ("{\"network\": \"no\"}", "\"sandbox\": \"network\" is true or false"),
        ("{\"read\": \"data\"}", "\"sandbox\": \"read\" lists folders, like [\"data\", \"/var/log/app\"]"),
        ("{\"write\": [\"\"]}", "\"sandbox\": \"write\" lists folders, like [\"data\", \"/var/log/app\"]"),
        ("{\"unsupported\": \"ignore\"}", "\"sandbox\": \"unsupported\" is \"refuse\" (the default: a system that can't enforce the sandbox doesn't run the program) or \"warn\""),
        ("{\"files\": true}", "\"sandbox\" doesn't know \"files\" (it has \"network\", \"read\", \"write\", \"temp\" and \"unsupported\")"),
    ] {
        project(&d, sb, "fn main() {\n  print(1)\n}\n");
        let o = binx(&d, &["build", "main.bx", "-o", "app"]);
        assert!(!o.status.success(), "{sb}");
        assert!(text(&o).contains(want), "{sb}: {}", text(&o));
    }
    let many: Vec<String> = (0..49).map(|i| format!("\"f{i}\"")).collect();
    project(
        &d,
        &format!("{{\"read\": [{}]}}", many.join(", ")),
        "fn main() {\n  print(1)\n}\n",
    );
    let o = binx(&d, &["build", "main.bx", "-o", "app"]);
    assert!(
        text(&o).contains("\"sandbox\" lists more than 48 folders: list their parent instead"),
        "{}",
        text(&o)
    );

    // false: no sandbox, and nothing said about one.
    project(&d, "false", "fn main() {\n  print(1)\n}\n");
    let o = binx(&d, &["build", "main.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(!text(&o).contains("sandboxed"), "{}", text(&o));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn unsupported_warn_starts_without_it_where_it_cant_be_enforced() {
    // Only an unsupported system shows the difference; elsewhere "warn"
    // changes nothing: the sandbox is on.
    let d = temp("warn");
    project(
        &d,
        r#"{"unsupported": "warn"}"#,
        "fn main() {\n  print(\"Quebec\")\n}\n",
    );
    let exe = build(&d);
    let o = run(&exe, &d, false);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "Quebec\n");
    let t = String::from_utf8_lossy(&o.stderr);
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) && t.contains("warning:") {
        assert!(t.contains("can't be enforced on this system"), "{t}");
    } else {
        assert_eq!(t, "");
        let c = run(&exe, &d, true);
        assert!(
            String::from_utf8_lossy(&c.stdout).starts_with("sandbox: on\n"),
            "{}",
            text(&c)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// A folder whose path is longer than the system allows would be cut short,
/// and the sandbox would open a different folder: the program refuses to
/// start instead.
#[test]
fn a_path_too_long_is_refused_not_cut_short() {
    let d = temp("long");
    let long = format!("/{}", "montreal/".repeat(600));
    project(
        &d,
        &format!(r#"{{"read": ["{long}"]}}"#),
        "fn main() {\n  print(\"started\")\n}\n",
    );
    let exe = build(&d);
    let o = run(&exe, &d, false);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(!t.contains("started"), "{t}");
    if enforced_or_refused(&t) {
        assert!(
            t.contains("a folder in binx.json's sandbox has a path longer than the system allows"),
            "{t}"
        );
    }

    // The same for the coverage file the tools ask the program to write.
    project(
        &d,
        r#"{"read": ["."]}"#,
        "fn main() {\n  print(\"started\")\n}\n",
    );
    let exe = build(&d);
    let o = Command::new(&exe)
        .current_dir(&d)
        .env_remove("BINX_SANDBOX_CHECK")
        .env("BINX_COVERAGE", format!("{long}coverage.txt"))
        .output()
        .unwrap();
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    if enforced_or_refused(&t) {
        assert!(
            t.contains("the coverage or profile file has a path longer than the system allows"),
            "{t}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// Where the system can't enforce the sandbox, refusing to start for that
/// reason is also right.
fn enforced_or_refused(t: &str) -> bool {
    !(cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && t.contains("the sandbox binx.json asks for can't be enforced on this system"))
}

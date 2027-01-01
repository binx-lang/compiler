//! What a program does when its output is closed or full, and that `binx`
//! itself never leaves half a file of yours behind. A full disk is played by
//! the limit on the size of a file (`ulimit -f`), with its signal ignored.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BINX: &str = env!("CARGO_BIN_EXE_binx");

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-outputs-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn sh(dir: &Path, script: &str) -> Output {
    Command::new("sh")
        .args(["-c", script])
        .current_dir(dir)
        .env("BINX", BINX)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

/// 128 KB for `ulimit -f`: macOS's sh counts in 1,024 bytes, the others in 512.
const KB_128: u32 = if cfg!(target_os = "macos") { 128 } else { 256 };

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn built(name: &str, code: &str) -> PathBuf {
    let d = temp(name);
    fs::write(d.join("t.bx"), code).unwrap();
    let o = sh(&d, "\"$BINX\" build t.bx -o t");
    assert!(o.status.success(), "{}", said(&o));
    d
}

/// `program | head -1` ends, also after the program started another one, which
/// turned off the signal that ended it: it printed for ever.
#[test]
fn nobody_reads_the_output_any_more() {
    let d = built(
        "closed",
        r#"import command
import os

fn main() -> ! {
  if os.args().len() > 0 {
    command.new("true").run()
  }
  var i = 0
  while true {
    print("line {i}")
    i++
  }
}
"#,
    );
    for with in ["", "started"] {
        let o = sh(
            &d,
            &format!(
                "(perl -e 'alarm 30; exec @ARGV' ./t {with}; echo \"status $?\" >&2) | head -1"
            ),
        );
        let all = said(&o);
        assert!(all.contains("line 0"), "{all}");
        assert!(all.contains("status 141"), "{all}");
    }
}

/// The disk is full: said once, and the program doesn't end as if all was well. One
/// that does other things than printing goes on.
#[test]
fn the_output_is_full() {
    let d = built(
        "full",
        r#"import fs
import os

fn main() -> ! {
  for i in 0..20_000 {
    print("row {i} of the report")
  }
  fs.write("done", "yes")
  if os.args().len() > 0 {
    os.exit(0)
  }
}
"#,
    );
    for with in ["", "exits"] {
        let o = sh(
            &d,
            &format!("trap '' XFSZ; ulimit -f 8; ./t {with} > out; echo \"status $?\""),
        );
        let all = said(&o);
        assert!(all.contains("status 1"), "{all}");
        assert_eq!(all.matches("can't print").count(), 1, "{all}");
        assert_eq!(fs::read_to_string(d.join("done")).unwrap(), "yes");
        fs::remove_file(d.join("done")).unwrap();
    }
    // And with room, as ever.
    let o = sh(&d, "./t > out; echo \"status $?\"; tail -1 out");
    assert_eq!(said(&o), "status 0\nrow 19999 of the report\n");
}

/// Writing to a named pipe whose reader has gone is a failure to handle: it ended the
/// program without a word.
#[test]
fn a_pipe_without_a_reader_is_a_failure() {
    let d = built(
        "pipe",
        r#"import fs

fn main() -> ! {
  let f = fs.create("pipe")
  for i in 0..200_000 {
    f.write_line("line {i}") catch e {
      print("failed: {e.message}")
      return
    }
  }
  print("all written")
}
"#,
    );
    let o = sh(
        &d,
        "mkfifo pipe; (head -1 pipe >/dev/null) & perl -e 'alarm 30; exec @ARGV' ./t; echo \"status $?\"; wait",
    );
    let all = said(&o);
    assert!(all.contains("failed: could not write to \"pipe\""), "{all}");
    assert!(all.contains("status 0"), "{all}");
}

/// A process listened for signals and ended: the next SIGTERM ends the program, as
/// it does one where nobody listens. It was lost.
#[test]
fn nobody_listens_for_signals_any_more() {
    let d = built(
        "signals",
        r#"import os
import process
import time

fn start_up() {
  let stop = os.signals()
  let _ = stop.receive_within(50)
}

fn main() {
  let p = spawn start_up()
  let _ = p.wait()
  print("ready")
  time.sleep(20_000)
  print("still here")
}
"#,
    );
    let o = sh(
        &d,
        "./t > out & p=$!; while ! grep -qs ready out; do sleep 0.1; done; kill -TERM $p; wait $p; echo \"status $?\"; cat out",
    );
    let all = said(&o);
    assert!(all.contains("status 143"), "{all}");
    assert!(!all.contains("still here"), "{all}");
}

/// A program that only doesn't want to be ended by the signals: `_` keeps the channel.
/// One that comes while the program ends, when `main` has just let go of the channel,
/// doesn't make a good end look like a bad one. (The repair above did, sometimes.)
#[test]
fn signals_that_a_process_ignores() {
    let d = built(
        "ignored",
        r#"import os
import time

fn main() {
  let _ = os.signals()
  print("ready")
  time.sleep(os.args().len() > 0 ? 1_500 : 10)
  print("still here")
}
"#,
    );
    let o = sh(
        &d,
        "./t long > out & p=$!; while ! grep -qs ready out; do sleep 0.1; done; kill -HUP $p; sleep 0.3; kill -HUP $p; kill -TERM $p; wait $p; echo \"status $?\"; cat out",
    );
    assert_eq!(said(&o), "status 0\nready\nstill here\n");

    // As many signals as a shell can send, until the end, 150 times.
    let o = sh(
        &d,
        "i=0; bad=0; while [ $i -lt 150 ]; do i=$((i+1)); rm -f out; ./t > out & p=$!; while ! [ -s out ]; do :; done; \
         while kill -HUP $p 2>/dev/null; do :; done; wait $p || bad=$((bad+1)); done 2>/dev/null; echo \"$bad ended badly\"",
    );
    assert_eq!(said(&o), "0 ended badly\n");
}

/// `binx fmt` and `binx check --fix` emptied the file first and then wrote it: with a
/// full disk, half of it was gone for good.
#[test]
fn a_source_file_is_never_left_half_written() {
    let d = temp("source");
    let mut code = String::from("fn main(){\n");
    for i in 0..6000 {
        code += &format!("if true{{if true{{print({i})}}}}\n");
    }
    code += "}\n";
    fs::write(d.join("big.bx"), &code).unwrap();
    std::os::unix::fs::symlink("big.bx", d.join("link.bx")).unwrap();
    let o = sh(&d, "trap '' XFSZ; ulimit -f 200; \"$BINX\" fmt big.bx");
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("cannot write big.bx"), "{}", said(&o));
    assert_eq!(fs::read_to_string(d.join("big.bx")).unwrap(), code);

    // With room: whole, through a link too, with the same permissions, nothing beside.
    let o = sh(
        &d,
        "chmod 640 big.bx; \"$BINX\" fmt link.bx; ls -A; ls -l big.bx",
    );
    let all = said(&o);
    assert!(all.contains("big.bx\nlink.bx\n-rw-r-----"), "{all}");
    assert!(fs::symlink_metadata(d.join("link.bx"))
        .unwrap()
        .is_symlink());
    assert!(fs::read_to_string(d.join("big.bx"))
        .unwrap()
        .contains("  if true {"));
}

/// A build that fails leaves the program that was there, and says what's wrong.
#[test]
fn a_build_replaces_the_program_when_it_is_whole() {
    let d = built("program", "fn main() {\n  print(\"hello\")\n}\n");
    fs::write(
        d.join("web.bx"),
        "import http\n\nfn main() -> ! {\n  http.serve(24195, fn(_r) => http.text(\"hi\"))\n}\n",
    )
    .unwrap();
    let o = sh(
        &d,
        "trap '' XFSZ; ulimit -f 100; \"$BINX\" build web.bx -o t",
    );
    assert!(!o.status.success(), "{}", said(&o));
    let o = sh(&d, "./t; ls -A");
    assert_eq!(said(&o), "hello\nt\nt.bx\nweb.bx\n");
    // `-o` may be something that isn't a file.
    let o = sh(
        &d,
        "\"$BINX\" build t.bx -o /dev/null && ls -l /dev/null | cut -c1",
    );
    assert!(said(&o).starts_with('c'), "{}", said(&o));
}

/// The lines that a test ran count, also when it gives back a failure.
#[test]
fn coverage_of_a_test_that_fails() {
    let d = temp("coverage");
    fs::write(
        d.join("m.bx"),
        "fn small(n: Int) -> Int! {\n  if n > 5 {\n    return Invalid(\"too big\")\n  }\n  n\n}\n",
    )
    .unwrap();
    fs::write(
        d.join("m_test.bx"),
        "import m\n\nfn test_fails() -> ! {\n  assert_eq(m.small(2), 2)\n  let _ = m.small(9)\n}\n",
    )
    .unwrap();
    let o = sh(&d, "\"$BINX\" test --coverage");
    let all = said(&o);
    assert!(all.contains("1 failed"), "{all}");
    assert!(all.contains("m.bx  100.0%"), "{all}");
}

/// Methods are in `binx check --failures`, and their settings in `settings:`.
#[test]
fn methods_are_in_the_lists() {
    let d = temp("methods");
    fs::write(
        d.join("t.bx"),
        r#"type Account {
  cents: Int

  fn take(self, n: Int) -> Int! {
    if n > self.cents {
      return Conflict("not enough")
    }
    self.cents - n
  }

  @unchecked
  fn twice(self) -> Int {
    self.cents * 2
  }
}

fn main() -> ! {
  let a = Account(500)
  print("{a.take(100)} {a.twice()}")
}
"#,
    )
    .unwrap();
    let all = said(&sh(&d, "\"$BINX\" check --failures t.bx"));
    assert!(all.contains("Account.take  can fail"), "{all}");
    assert!(all.contains("1 function(s) can fail"), "{all}");
    assert!(all.contains("(from Account.take, line"), "{all}");
    let all = said(&sh(&d, "\"$BINX\" build t.bx -o t"));
    assert!(all.contains("@unchecked on `Account.twice`"), "{all}");
}

/// Whether this user can write in a folder closed to everybody: an administrator can.
fn closes(d: &Path) -> bool {
    let o = sh(
        d,
        "mkdir -p shut && chmod 555 shut && ! touch shut/x 2>/dev/null",
    );
    let _ = sh(d, "chmod 755 shut; rm -f shut/x");
    o.status.success()
}

/// A file that may be written, in a folder where nothing new may be made: writing the new
/// text beside it first was refused, though the file itself is yours to change.
#[test]
fn a_file_in_a_closed_folder() {
    let d = temp("shut");
    if !closes(&d) {
        skip("root", "this user can write anywhere");
        return;
    }
    fs::write(d.join("shut/t.bx"), "fn main() {\nprint(1)\n}\n").unwrap();
    fs::write(d.join("one.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    fs::write(d.join("two.bx"), "fn main() {\n  print(22)\n}\n").unwrap();
    let o = sh(
        &d,
        "\"$BINX\" build one.bx -o shut/app && shut/app && chmod 555 shut \
         && \"$BINX\" fmt shut/t.bx && cat shut/t.bx \
         && \"$BINX\" build two.bx -o shut/app; shut/app; ls -A shut; chmod 755 shut",
    );
    let all = said(&o);
    assert!(
        all.contains("1\n") && all.contains("fn main() {\n  print(1)\n}\n"),
        "{all}"
    );
    assert!(
        String::from_utf8_lossy(&o.stdout).ends_with("22\napp\nt.bx\n"),
        "{all}"
    );
}

/// A file with two names (a hard link) keeps both: the new text took one name, and the
/// other kept the old one.
#[test]
fn a_file_with_two_names() {
    let d = temp("names");
    fs::write(d.join("a.bx"), "fn main() {\nprint(1)\n}\n").unwrap();
    let o = sh(
        &d,
        "ln a.bx b.bx && \"$BINX\" fmt a.bx && cmp a.bx b.bx && [ a.bx -ef b.bx ] && cat b.bx",
    );
    let text = String::from_utf8_lossy(&o.stdout);
    assert_eq!(text, "fn main() {\n  print(1)\n}\n", "{}", said(&o));
    assert!(o.status.success());
}

/// Without a C compiler, or with one that the system stopped for lack of memory: what
/// to do, and not "a compiler bug".
#[test]
fn a_c_compiler_that_is_missing_or_was_stopped() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("cc");
    fs::write(d.join("t.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    fs::create_dir_all(d.join("empty")).unwrap();
    let o = sh(
        &d,
        "B=\"$BINX\"; unset CC; PATH=\"$PWD/empty\" BINX_HOME=\"$PWD/home\" \"$B\" build t.bx -o t",
    );
    let all = said(&o);
    assert!(
        all.contains("cannot run the C compiler `cc`") && all.contains("To install it: `"),
        "{all}"
    );
    let cc = d.join("stopped");
    fs::write(
        &cc,
        "#!/bin/sh\ncase \"$*\" in *-version*) echo clang version 18.1.3; exit 0;; esac\nkill -9 $$\n",
    )
    .unwrap();
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
    let o = sh(
        &d,
        "CC=\"$PWD/stopped\" BINX_HOME=\"$PWD/home\" \"$BINX\" build t.bx -o t",
    );
    let all = said(&o);
    assert!(
        all.contains("the system stopped the C compiler") && !all.contains("compiler bug"),
        "{all}"
    );
}

/// A limit on the size of files (ulimit -f, systemd's LimitFSIZE): the write fails, and the
/// program goes on.
#[test]
fn a_file_over_the_limit_on_sizes() {
    let app = built(
        "fsize",
        r#"import fs

fn main() -> ! {
  let notes = fs.create("notes")
  notes.write_line("paid")
  match fs.write("big", "0123456789".repeat(300_000)) {
    ok -> print("?")
    err(e) -> print(e.message)
  }
  notes.close()
  print(fs.read("notes").trim())
}
"#,
    );
    let o = sh(&app, "ulimit -f 1000; ./t");
    let said = said(&o);
    assert!(
        said.contains("could not write \"big\": File too large"),
        "{said}"
    );
    assert!(said.ends_with("paid\n"), "{said}");
}

/// A download whose last bytes don't fit on the disk leaves no `.part` behind: each new try
/// left one more, on a disk that was full already.
#[test]
fn a_download_that_ends_on_a_full_disk() {
    let d = built(
        "sink",
        r#"import fs
import http
import net

fn answers(l: net.Listener) {
  let c = l.accept() ?? panic("nobody came")
  let _ = c.read_within(5_000)
  let n = 132_000
  c.write("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n" + "x".repeat(n))
  c.close()
}

fn main() -> ! {
  fs.make_dir("out")
  for _ in 0..3 {
    let l = net.listen_on("127.0.0.1", 0)
    spawn answers(l)
    let _ = http.sink("out/file").get("http://127.0.0.1:{l.port}/") catch e {
      print("failed")
      continue
    }
    print("saved")
  }
  print("{fs.list("out")?.len()} files")
}
"#,
    );
    // 128 KB: what comes after is written when the file is closed.
    let o = sh(&d, &format!("trap '' XFSZ; ulimit -f {KB_128}; ./t"));
    let all = said(&o);
    assert!(all.contains("0 files"), "{all}");
    assert_eq!(all.matches("failed").count(), 3, "{all}");
    let o = sh(&d, "rm -r out; ./t");
    assert!(said(&o).contains("1 files"), "{}", said(&o));
}

/// A visitor's photo that doesn't fit: `store` left half of it, under a name that it never
/// told.
#[test]
fn a_photo_that_does_not_fit_leaves_nothing() {
    let d = built(
        "store",
        r#"import fs
import http

fn main() -> ! {
  let photo = http.Upload("photo", "a.png", "image/png", "x".repeat(200_000).to_bytes())
  for _ in 0..3 {
    let _ = photo.store("photos") catch _ {
      print("failed")
      ""
    }
  }
  print("{fs.list("photos")?.len()} files")
}
"#,
    );
    let o = sh(&d, &format!("trap '' XFSZ; ulimit -f {KB_128}; ./t"));
    let all = said(&o);
    assert!(all.contains("0 files"), "{all}");
    assert_eq!(all.matches("failed").count(), 3, "{all}");
    let o = sh(&d, "rm -r photos; ./t");
    assert!(said(&o).contains("3 files"), "{}", said(&o));
}

/// What a failed `fs.sync` says ends with the path: it went on with whatever lay behind it
/// in the program's memory.
#[test]
fn a_sync_that_fails_names_the_path_alone() {
    let d = built(
        "sync",
        r#"import fs

fn used(n: Int) -> Int {
  var all: List[String] = []
  for i in 0..40 {
    all.push("user=ana;token=SECRET-{i}-0123456789abcdef0123456789abcdef".slice(0, 12 + n))
  }
  all.len()
}

fn main() {
  for n in 0..33 {
    let _ = used(n)
    let path = "/dev" + "/".repeat(n) + "/fd/0"
    fs.sync(path) catch e {
      if e.message != "could not sync \"{path}\": it isn't kept on a disk" {
        print("more than the path: {e.message}")
      }
      continue
    }
    print("synced?")
  }
  print("over")
}
"#,
    );
    let o = sh(&d, "echo hello | ./t");
    assert_eq!(String::from_utf8_lossy(&o.stdout), "over\n");
}

/// TLS that couldn't start, as every file the program may have was open just then, starts
/// the next time. (Only macOS opens a file for it.)
#[test]
fn tls_starts_after_a_first_failure() {
    let d = built(
        "tls",
        r#"import fs
import net
import os
import tls

fn hangs_up(l: net.Listener) {
  while true {
    let c = l.accept() ?? panic("closed")
    c.close()
  }
}

fn ask(port: Int) -> String {
  let c: tls.Conn! = tls.connect("127.0.0.1", port)
  match c {
    ok(_) -> "connected"
    err(e) -> e.message
  }
}

fn main() -> ! {
  let l = net.listen_on("127.0.0.1", 0)
  spawn hangs_up(l)
  var held: List[fs.File] = []
  while true {
    let f: fs.File! = fs.open("/etc/hosts")
    match f {
      ok(file) -> held.push(file)
      err(_) -> break
    }
  }
  print("none free: {ask(l.port)}")
  for f in held {
    f.close()
  }
  print("free again: {ask(l.port)}")
  os.exit(0)
}
"#,
    );
    let o = sh(&d, "ulimit -n 60; perl -e 'alarm 30; exec @ARGV' ./t");
    let all = said(&o);
    let last = all
        .lines()
        .find(|l| l.starts_with("free again"))
        .unwrap_or("");
    assert!(last.contains("handshake"), "{all}");
}

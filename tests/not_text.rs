//! A `String` is always UTF-8, also when the bytes come from outside: a file
//! or a line that isn't text is an error, and a repaired text has U+FFFD.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-not-text-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const LINE: &str = "a line of the input isn't text (UTF-8): io.read_bytes gives any bytes";
const NOT: &str = "it holds bytes that aren't text (UTF-8):";

#[test]
fn every_door_gives_text_or_an_error() {
    let dir = folder("doors");
    let exe = dir.join("app");
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "tests/not_text/doors.bx", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let mut c = Command::new(&exe)
        .arg(OsStr::from_bytes(b"Montr\xe9al"))
        .arg(&dir)
        .env("CITY", OsStr::from_bytes(b"Qu\xe9bec"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"a\xe9b\nnext\n")
        .unwrap();
    let o = c.wait_with_output().unwrap();
    let want = format!(
        "argument: text [Montr\u{fffd}al]
variable: text [Qu\u{fffd}bec]
line 1: {LINE}
line 2: text [next]
line 3: text [the end]
file: could not read \"FILE/bad\": {NOT} fs.read_bytes reads any file
bytes: true true
first: text [one]
second: could not read \"FILE/bad\": {NOT} read_block gives any bytes
third: text [three]
by 1: a|é|€|😀|z
by 2: a|é|€|😀|z
by 3: aé|€|😀|z
by 4: aé|€|😀|z
by 5: aé|€|😀z
by 6: aé€|😀z
by 100: an error
by 100: ab|an error
by 1: an error
long: true
path: text [/a/\u{fffd}]
query: text [q=\u{fffd}]
header: text [Montr\u{fffd}al]
cookie: text [\u{fffd}]
body: e9e9
HTTP/1.1 200 OK
answer 200: text [Montr\u{fffd}al]
"
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        want,
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn binx_takes_arguments_that_are_not_text() {
    let dir = folder("args");
    let file = dir.join("a.bx");
    std::fs::write(
        &file,
        "import os\n\nfn main() {\n  print(os.args().join(\",\"))\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .arg(OsStr::from_bytes(b"\xe9"))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "\u{fffd}\n");
}

/// macOS refuses such a name itself.
#[cfg(target_os = "linux")]
#[test]
fn names_in_a_folder() {
    let dir = folder("names");
    std::fs::write(dir.join(OsStr::from_bytes(b"\xe9.txt")), "").unwrap();
    let file = folder("names-app").join("a.bx");
    std::fs::write(
        &file,
        "import fs\nimport os\n\nfn main() -> ! {\n  print(fs.list(os.args()[0]).join(\",\"))\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "\u{fffd}.txt\n");
}

fn ran(dir: &std::path::Path, code: &str, args: &[&str]) -> (String, Vec<u8>) {
    std::fs::write(dir.join("t.bx"), code).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "t.bx"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.stderr)
}

/// Messages are made in spaces of a fixed size: one that is too long may end in the middle
/// of a letter, and would then be a `String` that isn't UTF-8.
#[test]
fn a_long_message_is_cut_between_letters() {
    let dir = folder("cut");
    let (said, why) = ran(
        &dir,
        r#"import fs
import net
import process
import tls

fn look(what: String, m: String) {
  match m.to_bytes().to_string() {
    some(_) -> {}
    none -> print("{what}: not text")
  }
}

fn small(size: String) {
  process.limit_memory(size)
}

fn named(name: String) {
  let a: Channel[Int] = channel_named(name)
  let b: Channel[String] = channel_named(name)
  a.send(1)
  b.send("x")
}

fn main() -> ! {
  for extra in 0..4 {
    let long = "a".repeat(extra) + "é€😀".repeat(400)
    match net.connect_within(long, 1, 500) {
      ok(_) -> print("?")
      err(e) -> look("net", e.message)
    }
    match tls.connect_with("localhost", 1, long) {
      ok(_) -> print("?")
      err(e) -> look("tls", e.message)
    }
    match fs.read(long) {
      ok(_) -> print("?")
      err(e) -> look("fs", e.message)
    }
    match (spawn small(long)).wait() {
      Crashed(m) -> look("limit_memory", m)
      _ -> print("?")
    }
    match (spawn named(long)).wait() {
      Crashed(m) -> look("channel", m)
      _ -> print("?")
    }
  }
  print("all text")
}
"#,
        &[],
    );
    assert_eq!(said, "all text\n", "{}", String::from_utf8_lossy(&why));
}

/// C's `%.*s` ends at a zero byte: what came after it in a message was never seen.
#[test]
fn a_zero_byte_doesnt_end_a_message() {
    let dir = folder("zero");
    let (said, why) = ran(
        &dir,
        r#"import process

fn bad() {
  panic("got a\0b, expected c")
}

fn fails() -> ! {
  return Invalid("got d\0e, expected f")
}

fn main() {
  let _ = (spawn bad()).wait()
  let _ = (spawn fails()).wait()
  assert_eq("g\0h", "i")
}
"#,
        &[],
    );
    assert_eq!(said, "");
    let has = |w: &[u8]| why.windows(w.len()).any(|x| x == w);
    for w in [
        &b"got a\0b, expected c"[..],
        b"got d\0e, expected f",
        b"g\0h",
    ] {
        assert!(has(w), "{}", String::from_utf8_lossy(&why));
    }
}

/// A column that an old program named in another encoding.
#[test]
fn a_column_whose_name_isnt_text() {
    let dir = folder("column");
    let made = dir.join("make.c");
    // (A program of its own: no door of BinX makes such a name.)
    std::fs::write(
        &made,
        r#"#include "sqlite3.h"
int main(void) {
    sqlite3 *db;
    return sqlite3_open("old.db", &db) ||
           sqlite3_exec(db, "create table t (a, \"caf\xe9\")", 0, 0, 0) ||
           sqlite3_exec(db, "insert into t values (1, 2)", 0, 0, 0) || sqlite3_close(db);
}
"#,
    )
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/sqlite");
    let o = Command::new("cc")
        .args(["-O0", "-w", "-o", "make", "make.c"])
        .arg(root.join("sqlite3.c"))
        .arg("-I")
        .arg(&root)
        .args(["-lpthread", "-lm", "-ldl"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = Command::new(dir.join("make"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success());

    let (said, why) = ran(
        &dir,
        r#"import sqlite

fn main() -> ! {
  let db = sqlite.open("old.db")
  for row in db.query("select * from t", []) {
    print("{row.int("a") ?? 0} {row.int("caf\u{fffd}") ?? 0}")
  }
}
"#,
        &[],
    );
    assert_eq!(said, "1 2\n", "{}", String::from_utf8_lossy(&why));
}

/// The arrow stands under the mistake, whatever letters are before it: in a terminal,
/// Chinese and emojis take two columns, and an accent of its own none.
#[test]
fn the_arrow_after_wide_letters() {
    let dir = folder("arrow");
    for (word, columns) in [
        ("abc", 3),
        ("漢字", 4),
        ("e\u{301}t", 2),
        ("😀", 2),
        ("한국", 4),
    ] {
        let code = format!("fn main() {{\n  print(\"{word}\" + nobody)\n}}\n");
        let (_, why) = ran(&dir, &code, &[]);
        let why = String::from_utf8(why).unwrap();
        let arrow = why
            .lines()
            .find(|l| l.contains('^'))
            .unwrap_or_else(|| panic!("{why}"));
        // `  |   print("` is before the word, `" + ` after it.
        let before = arrow.split('^').next().unwrap();
        assert_eq!(before.chars().count(), 4 + 9 + columns + 4, "{why}");
        assert!(arrow.ends_with(" ^^^^^^"), "{why}");
    }
}

/// An assistant's line that isn't UTF-8 is answered, and the next one too.
#[test]
fn the_assistants_server_goes_on_after_a_bad_line() {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"\xff\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n")
        .unwrap();
    let o = c.wait_with_output().unwrap();
    let said = String::from_utf8(o.stdout).unwrap();
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 2, "{said}");
    assert!(
        lines[0].contains("-32700") && lines[0].contains("UTF-8"),
        "{said}"
    );
    assert!(
        lines[1].contains("\"id\":2") && lines[1].contains("result"),
        "{said}"
    );
}

/// A .proto file from Windows' Notepad begins with a mark; a letter that isn't allowed is
/// shown as it was written.
#[test]
fn proto_files_with_a_mark_and_with_accents() {
    let dir = folder("proto");
    let protoc = |text: &str| {
        std::fs::write(dir.join("a.proto"), text).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["protoc", "a.proto"])
            .current_dir(&dir)
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (ok, said) = protoc("\u{feff}syntax = \"proto3\";\nmessage Name { string first = 1; }\n");
    assert!(ok, "{said}");
    let (ok, said) = protoc("syntax = \"proto3\";\nmessage Name { string été = 1; }\n");
    assert!(!ok && said.contains("unexpected `é`"), "{said}");
}

/// A byte of an old encoding is a key by itself: it doesn't take the ones typed after it.
/// And Alt with é is one key.
#[test]
fn keys_that_are_not_text() {
    let dir = folder("keys");
    std::fs::write(
        dir.join("t.bx"),
        r#"import io

fn main() -> ! {
  while true {
    match io.read_key()? {
      some(key) -> print("[{key}]")
      none -> break
    }
  }
}
"#,
    )
    .unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "t.bx"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(
            "\u{e9}X\u{1b}\u{e9}\u{1b}x\u{1b}[A"
                .replace('X', "€")
                .as_bytes(),
        )
        .unwrap();
    let o = c.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "[é]\n[€]\n[alt+é]\n[alt+x]\n[up]\n"
    );

    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "t.bx"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"\xe9ab\xf0cde\x1b\xe9fg\xe2\x82")
        .unwrap();
    let o = c.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "[\u{fffd}]\n[a]\n[b]\n[\u{fffd}]\n[c]\n[d]\n[e]\n[alt+\u{fffd}]\n[f]\n[g]\n[\u{fffd}]\n"
    );
}

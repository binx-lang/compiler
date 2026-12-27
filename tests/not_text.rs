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

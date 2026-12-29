//! `file.sync` and `fs.sync`: waiting until what was written is really on
//! the disk (runtime/fs.c, "really on the disk").

use std::path::PathBuf;
use std::process::{Command, Output};

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sync-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn binx(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .output()
        .unwrap()
}

fn build(file: &str, d: &std::path::Path) -> PathBuf {
    let exe = d.join("program");
    let out = binx(&["build", file, "-o", exe.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    exe
}

#[test]
fn what_works_and_what_is_refused() {
    let out = binx(&["test", "tests/sync/works_test.bx"]);
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let out = binx(&["test", "--seeds", "10", "tests/sync/works_test.bx"]);
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// Linux tells of a lost write once: the next sync must not say all is well.
#[test]
fn a_failed_sync_goes_on_failing() {
    let d = dir("fails");
    let out = Command::new(build("tests/sync/fails.bx", &d))
        .output()
        .unwrap();
    let said = text(&out.stdout);
    let not_a_disk = "could not sync \"/dev/stdout\": it isn't kept on a disk\n";
    let earlier =
        "could not sync \"/dev/stdout\": an earlier sync failed, and part of it may be lost\n";
    assert_eq!(said.matches(not_a_disk).count(), 1, "{said}");
    assert_eq!(said.matches(earlier).count(), 2, "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A computer that takes its time to go on after it starts a thread: the thread
/// has done a lot by then.
const SLOW: &str = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <pthread.h>
#include <unistd.h>

#ifdef __APPLE__
static int slow(pthread_t *t, const pthread_attr_t *a, void *(*f)(void *), void *x) {
    int r = pthread_create(t, a, f, x);
    usleep(50000);
    return r;
}
__attribute__((used, section("__DATA,__interpose"))) static struct { void *new, *old; } both = {(void *)slow, (void *)pthread_create};
#else
int pthread_create(pthread_t *t, const pthread_attr_t *a, void *(*f)(void *), void *x) {
    int (*real)(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *) = dlsym(RTLD_NEXT, "pthread_create");
    int r = real(t, a, f, x);
    usleep(50000);
    return r;
}
#endif
"#;

/// Everything in the program that needs time or another core, with no file number
/// left. BinX makes what it needs for them before the program begins.
const HOLDS: &str = r#"import fs
import process
import time

fn high(done: Channel[String]) {
  process.High.set_priority()
  time.sleep(10)
  done.send("urgent")
}

fn main() {
  var all: List[fs.File] = []
  while true {
    let f = fs.open("/dev/null") catch _ {
      break
    }
    all.push(f)
  }
  time.sleep(500)
  let done: Channel[String] = channel()
  spawn high(done)
  print(done.receive() ?? "")
  match done.receive_within(10) {
    Message(m) -> print(m)
    TimedOut -> print("timed out")
    Closed -> print("closed")
  }
  print(all.len() > 10)
}
"#;

/// The program could take the last file number before BinX had all of its own,
/// and ended with "cannot create epoll", or with "cannot start a timer" when it
/// slept.
#[test]
fn a_program_with_every_file_number_goes_on() {
    let d = dir("holds");
    std::fs::write(d.join("holds.bx"), HOLDS).unwrap();
    let exe = d.join("program");
    let file = d.join("holds.bx");
    let mut args = vec!["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()];
    // The system's C library, so that ours can come before it on Linux.
    if cfg!(target_os = "linux") {
        args.push("--system-libc");
    }
    let out = binx(&args);
    assert!(out.status.success(), "{}", text(&out.stderr));
    std::fs::write(d.join("slow.c"), SLOW).unwrap();
    let slow = d.join("slow.so");
    let out = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&slow)
        .arg(d.join("slow.c"))
        .args(["-ldl", "-lpthread"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let name = if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    };
    for with in ["", slow.to_str().unwrap()] {
        // (A Mac's `sh` passes no such variable on: the program gets it here.)
        let out = Command::new("sh")
            .args([
                "-c",
                "ulimit -n 64; [ -z \"$1\" ] || export \"$2=$1\"; exec \"$0\"",
            ])
            .arg(&exe)
            .args([with, name])
            .output()
            .unwrap();
        assert_eq!(
            text(&out.stdout),
            "urgent\ntimed out\ntrue\n",
            "{}",
            text(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_free_file_number() {
    let d = dir("full");
    let exe = build("tests/sync/full.bx", &d);
    let out = Command::new("sh")
        .args(["-c", "ulimit -n 64; exec \"$0\""])
        .arg(&exe)
        .output()
        .unwrap();
    let no = "could not sync \"/a.txt\": too many files are open\n";
    assert_eq!(
        text(&out.stdout),
        format!("{no}{no}{no}synced\n"),
        "{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// On one core, the others go on while the disk is busy.
#[test]
fn others_run_meanwhile() {
    let d = dir("meanwhile");
    let exe = build("tests/sync/meanwhile.bx", &d);
    let out = Command::new(&exe)
        .env("BINX_WORKERS", "1")
        .output()
        .unwrap();
    assert_eq!(text(&out.stdout), "they did\n", "{}", text(&out.stderr));
    let _ = std::fs::remove_dir_all(&d);
}

/// A folder the sandbox lets it write to can be synced; another can't.
#[test]
fn in_a_sandbox() {
    let d = dir("sandbox");
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("private")).unwrap();
    std::fs::write(d.join("private/a.txt"), "x").unwrap();
    std::fs::copy("tests/sync/sandboxed.bx", d.join("main.bx")).unwrap();
    std::fs::write(
        d.join("binx.json"),
        "{\"name\": \"a\", \"edition\": \"2027\", \"sandbox\": {\"write\": [\"data\"]}}",
    )
    .unwrap();
    let exe = build(d.join("main.bx").to_str().unwrap(), &d);
    let out = Command::new(&exe).current_dir(&d).output().unwrap();
    let said = text(&out.stdout);
    assert!(
        said.starts_with("synced\ncould not sync \"private/a.txt\": not allowed"),
        "{said}{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A seed can't cut the power, so it doesn't wait for the real disk: on a
/// Mac these would take 15 seconds.
#[test]
fn a_seed_does_not_wait_for_the_disk() {
    let d = dir("many");
    let exe = build("tests/sync/many.bx", &d);
    let start = std::time::Instant::now();
    let out = Command::new(&exe).env("BINX_SEED", "1").output().unwrap();
    assert_eq!(text(&out.stdout), "done\n", "{}", text(&out.stderr));
    let took = start.elapsed().as_millis();
    assert!(took < 5_000, "{took} ms");
    let _ = std::fs::remove_dir_all(&d);
}

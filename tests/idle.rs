//! A program that waits costs next to nothing: its idle cores sleep longer
//! and longer instead of waking a hundred times a second (`idle_nap` in
//! runtime/sched.c), and still notice new work at once.
//!
//! Alone in its file: it counts what this process's children did.

use std::process::Command;

extern "C" {
    fn getrusage(who: i32, usage: *mut i64) -> i32;
}

/// How many times the finished children left a core: `ru_nvcsw` (to wait) and
/// `ru_nivcsw`, where macOS counts them all. They come after two times (two
/// numbers each) and 12 others.
fn waits() -> i64 {
    let mut usage = [0i64; 64];
    assert_eq!(unsafe { getrusage(-1, usage.as_mut_ptr()) }, 0);
    usage[4 + 12] + usage[4 + 13]
}

#[test]
fn a_waiting_program_lets_its_cores_sleep() {
    let dir = std::env::temp_dir().join(format!("binx-idle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("idle.bx"),
        r#"import time

fn count(n: Int, out: Channel[Int]) {
  var sum = 0
  for i in 0..n {
    sum += i
  }
  out.send(sum)
}

fn main() {
  // Every core gets something to do, then nothing.
  let out: Channel[Int] = channel(64)
  var total = 0
  for round in 0..3 {
    for _ in 0..64 {
      spawn count(100_000 + round, out)
    }
    for _ in 0..64 {
      total += out.receive() ?? 0
    }
    time.sleep(1000)
  }
  print(total)
}
"#,
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "idle.bx", "-o", "idle"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let before = waits();
    let o = Command::new(dir.join("idle"))
        .env("BINX_WORKERS", "8")
        .output()
        .unwrap();
    let n = waits() - before;
    assert_eq!(String::from_utf8_lossy(&o.stdout), "960009600064\n");
    // About 1,000; it was 6,000 when they all woke every 10 ms.
    assert!(n < 3000, "it woke {n} times in three seconds");
    let _ = std::fs::remove_dir_all(&dir);
}

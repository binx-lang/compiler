//! Processes over a long run: memory freed by one worker thread must be
//! reused by the others. (Before the allocator's shared pool, a program
//! where one process starts short-lived ones grew without limit: 200 MB
//! after 800,000 of them.) The program's peak memory is read with wait4.
use std::fs;
use std::process::Command;

#[repr(C)]
struct Rusage {
    utime: [i64; 2],
    stime: [i64; 2],
    maxrss: i64,
    rest: [i64; 14],
}

extern "C" {
    fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut Rusage) -> i32;
}

/// Runs `exe` and gives its output and peak memory in bytes.
fn run_measured(exe: &std::path::Path) -> (String, i64) {
    let out = std::env::temp_dir().join(format!("binx-proc-out-{}", std::process::id()));
    let child = Command::new(exe)
        .env("BINX_WORKERS", "4")
        .stdout(fs::File::create(&out).unwrap())
        .spawn()
        .unwrap();
    let mut status = 0;
    let mut ru = Rusage {
        utime: [0; 2],
        stime: [0; 2],
        maxrss: 0,
        rest: [0; 14],
    };
    let r = unsafe { wait4(child.id() as i32, &mut status, 0, &mut ru) };
    assert_eq!(r, child.id() as i32, "wait4 failed");
    assert_eq!(status, 0, "the program failed");
    // macOS counts bytes, Linux kilobytes.
    let bytes = if cfg!(target_os = "macos") {
        ru.maxrss
    } else {
        ru.maxrss * 1024
    };
    (fs::read_to_string(&out).unwrap(), bytes)
}

#[test]
fn memory_stays_flat_when_processes_end_on_other_threads() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-proc-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("waves.bx");
    fs::write(
        &src,
        r#"import process

fn work(n: Int, data: List[String], out: Channel[Int]) {
  out.send(n + data.len())
}

fn nothing() {
}

fn main() {
  let data = ["Montreal", "Quebec", "Laval"]
  var sum = 0
  for round in 0..160 {
    let out: Channel[Int] = channel()
    for i in 0..5000 {
      spawn work(i, data, out)
    }
    for _ in 0..5000 {
      sum += out.receive() ?? 0
    }
    var ps: List[Process] = []
    for _ in 0..1000 {
      ps.push(spawn nothing())
    }
    for p in ps {
      let _ = p.wait()
    }
  }
  print(sum)
}
"#,
    )
    .unwrap();
    let exe = dir.join("waves");
    let st = Command::new(binx)
        .args(["build", src.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(st.success());
    let (out, peak) = run_measured(&exe);
    assert_eq!(out.trim(), (160 * (5000 * 4999 / 2 + 5000 * 3)).to_string());
    // 960,000 processes in all, at most 6,000 at a time.
    assert!(
        peak < 48 << 20,
        "peak memory {} MB: freed memory isn't being reused",
        peak >> 20
    );
    let _ = fs::remove_dir_all(&dir);
}

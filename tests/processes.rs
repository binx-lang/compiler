//! Processes over a long run: memory freed by one worker thread must be
//! reused by the others. (Before the allocator's shared pool, a program
//! where one process starts short-lived ones grew without limit: 200 MB
//! after 800,000 of them.) Stopped processes must release everything too,
//! and a stop racing with channel traffic must never hang. The program's
//! peak memory is read with wait4.
mod skip;

mod ports;
use ports::free_port;
use skip::skip;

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

/// Builds `src` (BinX code) in a fresh folder: the executable's path.
fn build(name: &str, src: &str) -> std::path::PathBuf {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-proc-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.bx"));
    fs::write(&file, src).unwrap();
    let exe = dir.join(name);
    let st = Command::new(binx)
        .args(["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(st.success());
    exe
}

/// Runs `exe` and gives its output and peak memory in bytes.
fn run_measured(exe: &std::path::Path) -> (String, i64) {
    // One file per program: the tests run at the same time in one process.
    let name = exe.file_name().unwrap().to_string_lossy();
    let out = std::env::temp_dir().join(format!("binx-proc-out-{}-{name}", std::process::id()));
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

#[test]
fn stopped_processes_release_everything_and_never_hang() {
    let exe = build(
        "stops",
        r#"import process

fn relay(inbox: Channel[Int], out: Channel[Int], data: List[String]) {
  for v in inbox {
    out.send(v + data.len())
  }
}

fn busy(data: List[String]) {
  var i = 0
  while true {
    i += data.len()
  }
}

fn main() {
  let data = ["Montreal", "Quebec"]
  var stopped = 0
  for round in 0..4000 {
    let out: Channel[Int] = channel()
    var ps: List[Process] = []
    var ins: List[Channel[Int]] = []
    for i in 0..40 {
      let inbox: Channel[Int] = channel()
      ins.push(inbox)
      ps.push(spawn relay(inbox, out, data))
    }
    if round % 100 == 0 {
      ps.push(spawn busy(data))
    }
    for k in 0..40 {
      ins[k].send(k)
    }
    for p in ps {
      p.stop()
    }
    for c in ins {
      c.close()
    }
    for p in ps {
      match p.wait() {
        Stopped(_) -> stopped += 1
        _ -> {}
      }
    }
  }
  print(stopped > 0)
}
"#,
    );
    let (out, peak) = run_measured(&exe);
    assert_eq!(out.trim(), "true");
    // 160,000 processes stopped (or finished first), at most 41 at a time.
    assert!(
        peak < 32 << 20,
        "peak memory {} MB: stopped processes leak",
        peak >> 20
    );
}

#[test]
fn files_keep_what_was_written_when_a_process_crashes_or_stops() {
    let exe = build(
        "files",
        r#"import fs
import process
import os

fn writer(path: String, crash: Bool, written: Channel[Bool]) -> ! {
  let f = fs.create(path)?
  f.write_line("Montreal")?
  f.write_line("Quebec")?
  if crash {
    let xs = [1]
    print(xs[4])
  }
  written.send(true)
  let block: Channel[Int] = channel()
  let _ = block.receive()
}

fn main() {
  let dir = os.args()[0]
  let written: Channel[Bool] = channel(1)
  let _ = (spawn writer("{dir}/crashed.txt", true, written)).wait()
  let b = spawn writer("{dir}/stopped.txt", false, written)
  let _ = written.receive()
  b.stop()
  let _ = b.wait()
  let c = fs.create("{dir}/never_closed.txt") ?? panic("can't create")
  match c.write_line("Laval") {
    ok -> {}
    err(e) -> panic(e.message)
  }
  print("done")
}
"#,
    );
    let dir = exe.parent().unwrap().join("out");
    fs::create_dir_all(&dir).unwrap();
    let out = Command::new(&exe).arg(&dir).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "done");
    // The process that crashed, the one stopped, and main (which never
    // closed its file): everything written is there.
    for f in ["crashed.txt", "stopped.txt"] {
        assert_eq!(
            fs::read_to_string(dir.join(f)).unwrap(),
            "Montreal\nQuebec\n",
            "{f}"
        );
    }
    assert_eq!(
        fs::read_to_string(dir.join("never_closed.txt")).unwrap(),
        "Laval\n"
    );
}

/// The same for one that crashes before its first read, when the handshake
/// hasn't begun: the client used to wait for it for ever.
#[test]
fn a_handler_that_crashes_before_reading_closes_its_tls_connection() {
    let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let src = r#"import net
import tls

fn handle(_c: tls.Conn) {
  panic("before the handshake")
}

fn serve(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn handle(c)
      none -> break
    }
  }
}

fn main() -> ! {
  let l = tls.listen(PORT, "D/server.pem", "D/server.key") ?? panic("can't listen")
  spawn serve(l)
  let c = net.connect("localhost", PORT)
  match c.read_bytes_within(5000) {
    ok(_) -> print("closed")
    err(e) -> print(e.message)
  }
}
"#
    .replace("PORT", &free_port().to_string())
    .replace("D/", &format!("{d}/"));
    let exe = build("tlsearly", &src);
    let o = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "closed\n");
}

/// A listener closes (new certificates, say) while clients come in, at any moment. The
/// certificate was used after it was freed, and the whole program crashed: here, where the
/// system writes over what is freed, in each of five runs.
#[test]
fn a_tls_listener_closes_while_clients_come_in() {
    let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let src = r#"import net
import process
import time
import tls

// What a listener's `serve` does with each client, in the client's own process.
fn come_in(c: net.Conn, config: Int, go: Channel[Int]) {
  let _ = go.receive()
  match tls.wrap(c, config) {
    some(secure) -> secure.close()
    none -> {}
  }
}

fn main() -> ! {
  let tcp = net.listen(0) ?? panic("no port")
  let end = time.now_ms() + 4_000
  var rounds = 0
  while time.now_ms() < end {
    rounds += 1
    let l = tls.listen_on("127.0.0.1", 0, "D/server.pem", "D/server.key")
    let go: Channel[Int] = channel()
    var all: List[Process] = []
    for _ in 0..8 {
      all.push(spawn come_in(net.connect("127.0.0.1", tcp.port), l.config, go))
      let other = tcp.accept() ?? panic("nobody came")
      other.close()
    }
    go.close()
    // (Now a little later, now much: the clock is only asked to pass the time.)
    for _ in 0..rounds % 50 * 20 {
      let _ = time.now_ms()
    }
    l.close_listener()
    for p in all {
      let _ = p.wait()
    }
  }
  print("nobody crashed")
}
"#
    .replace("D/", &format!("{d}/"));
    let exe = build("tlsclose", &src);
    let o = Command::new(&exe)
        .env("MallocScribble", "1") // macOS
        .env("MALLOC_PERTURB_", "85") // Linux
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "nobody crashed\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn a_crashed_handler_frees_its_tls_connection() {
    let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");
    let port = free_port();
    let src = r#"import tls

fn serve(l: tls.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn handle(c)
      none -> break
    }
  }
}

# Reads the request, then crashes: its TLS session must still be freed.
fn handle(c: tls.Conn) {
  let _ = c.read()
  let xs = [1]
  print(xs[9])
}

fn main() {
  let l = tls.listen(PORT, "D/server.pem", "D/server.key") ?? panic("can't listen")
  spawn serve(l)
  var answered = 0
  for i in 0..1500 {
    match tls.connect_with("localhost", PORT, "D/ca.pem") {
      ok(c) -> {
        let _ = c.write("Bonjour de Montréal")
        match c.read() {
          some(_) -> answered += 1
          none -> {}
        }
        c.close()
      }
      err(e) -> panic(e.message)
    }
  }
  print("answered {answered}")
}
"#
    .replace("PORT", &port.to_string())
    .replace("D/", &format!("{d}/"));
    let exe = build("tlscrash", &src);
    let (out, peak) = run_measured(&exe);
    assert_eq!(out.trim(), "answered 0");
    // Each TLS session holds about 40 KB of buffers: 1,500 leaked would be
    // over 60 MB.
    assert!(
        peak < 24 << 20,
        "peak memory {} MB: crashed handlers leak their TLS sessions",
        peak >> 20
    );
}

#[test]
fn names_survive_processes_registering_and_ending_at_once() {
    let exe = build(
        "names",
        r#"import process

fn worker(i: Int, done: Channel[Int]) {
  let name = "worker {i % 50}"
  if process.register(process.current(), name) {
    match process.named(name) {
      some(p) -> if p.ended() { panic("a running process looks ended") }
      none -> panic("just registered, not found")
    }
    if i % 3 == 0 {
      process.unregister(name)
    }
  }
  let inbox: Channel[Int] = channel_named("totals {i % 10}")
  inbox.send(1)
  done.send(1)
}

fn main() {
  let done: Channel[Int] = channel()
  for round in 0..40 {
    var ps: List[Process] = []
    for i in 0..500 {
      ps.push(spawn worker(i, done))
    }
    # Wait until each has ended (not just sent `done`): then its name is gone.
    for p in ps {
      let _ = p.wait()
    }
    for i in 0..500 {
      let _ = done.receive()
    }
  }
  var total = 0
  for k in 0..10 {
    let inbox: Channel[Int] = channel_named("totals {k}")
    inbox.close()
    for v in inbox {
      total += v
    }
  }
  # Every worker has ended: no name is left.
  var left = 0
  for k in 0..50 {
    match process.named("worker {k}") {
      some(_) -> left += 1
      none -> {}
    }
  }
  print("{total} {left}")
}
"#,
    );
    let (out, peak) = run_measured(&exe);
    assert_eq!(out.trim(), "20000 0");
    assert!(peak < 64 << 20, "peak memory {} MB", peak >> 20);
}

/// Work that waits behind a process that computes on gets a free core soon.
/// It used to wait for the end of a time slice, or until an idle worker
/// happened to look: 1.5 ms on average with 8 cores, up to 10.
#[test]
fn waiting_work_finds_a_free_core() {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if cores < 3 {
        // No core is free: something else always runs.
        skip("3-cores", "needs 3 cores");
        return;
    }
    let exe = build(
        "free_core",
        r#"import time

fn us() -> Int {
  time.now().ns / 1000
}

fn started(at: Int, out: Channel[Int]) {
  out.send(us() - at)
}

fn answer(ask: Channel[Int], out: Channel[Int]) {
  for at in ask {
    out.send(us() - at)
  }
}

// Computes for 20 ms without handing anything over.
fn busy() -> Int {
  let end = us() + 20_000
  var n = 0
  while us() < end {
    n += 1
  }
  n
}

// Nine in ten waited no longer than this.
fn most(list: List[Int]) -> Int {
  var l = list
  l.sort()
  l[l.len() * 9 / 10]
}

fn main() {
  let out: Channel[Int] = channel(1)
  let ask: Channel[Int] = channel(1)
  spawn answer(ask, out)

  // Other programs share this computer: the best of some tries counts.
  // (Nine in ten waited 9 ms before, and wait 0.06 ms now; about 3.3 ms on
  // Linux when other programs keep every core busy, for its turns are 3 ms.)
  var best = 1_000_000
  for _try in 0..4 {
    var waits: List[Int] = []
    for i in 0..60 {
      if i % 2 == 0 {
        spawn started(us(), out)
      } else {
        ask.send(us())
      }
      assert(busy() > 0)
      waits.push(out.receive() ?? 0)
      time.sleep(1)
    }
    if most(waits) < best {
      best = most(waits)
    }
    if best < 6_000 {
      print("soon")
      return
    }
  }
  print("after {best} us")
}
"#,
    );
    let (out, _) = run_measured(&exe);
    assert_eq!(out.trim(), "soon");
}

/// A process gets its stack when it first runs: until then it takes about
/// 100 bytes, not 350. One worker and no time slices, so none of the 100,000
/// starts before they're counted.
#[test]
fn a_process_that_waits_for_its_first_turn_has_no_stack_yet() {
    let binx = env!("CARGO_BIN_EXE_binx");
    let dir = std::env::temp_dir().join(format!("binx-proc-start-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("start");
    for own in [false, true] {
        let mut build = Command::new(binx);
        build
            .args(["build", "--no-preempt", "tests/processes/start.bx", "-o"])
            .arg(&exe);
        if own {
            build.env("BINX_LLVM", "0");
        }
        assert!(build.status().unwrap().success());
        for workers in ["1", "8"] {
            let o = Command::new(&exe)
                .env("BINX_WORKERS", workers)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            let (said, each) = text.trim_end().rsplit_once('\n').unwrap();
            assert_eq!(
                said,
                "one\n1 Laval 2.5\n1 Laval 2.5 7 Gatineau\n1234 five 2 Longueuil"
            );
            if workers == "1" {
                let each: i64 = each.parse().unwrap();
                assert!((96..200).contains(&each), "{each} bytes each");
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

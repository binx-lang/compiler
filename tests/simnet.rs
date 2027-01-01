//! The simulated network of seeded runs (runtime/simnet.c): a program's
//! connections to itself run in memory, by the seed, with faults when asked
//! (BINX_FAULTS, `binx test --faults`), and a seed replays them exactly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-simnet-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env_remove("BINX_SEED")
        .env_remove("BINX_FAULTS")
        .env_remove("BINX_NET")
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

fn build(d: &Path, name: &str, src: &str) -> PathBuf {
    fs::write(d.join(format!("{name}.bx")), src).unwrap();
    let o = binx(d, &["build", &format!("{name}.bx"), "-o", name]);
    assert!(o.status.success(), "{}", text(&o));
    d.join(name)
}

/// Runs `exe` with these settings (seed, faults, network).
fn run(exe: &Path, env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(exe);
    c.env_remove("BINX_SEED")
        .env_remove("BINX_FAULTS")
        .env_remove("BINX_NET");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn out(exe: &Path, env: &[(&str, &str)]) -> String {
    let o = run(exe, env);
    assert!(o.status.success(), "{env:?}: {}", text(&o));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

const ECHO: &str = r#"import net
import time

fn serve(l: net.Listener) {
  while true {
    match l.accept() {
      some(c) -> spawn handle(c)
      none -> return
    }
  }
}

fn handle(c: net.Conn) {
  while true {
    match c.read() {
      some(data) -> {
        if not c.write(data) {
          return
        }
      }
      none -> {
        c.close()
        return
      }
    }
  }
}

fn main() {
  let l = net.listen(47170) ?? panic("no port")
  spawn serve(l)
  let start = time.now_ms()
  match net.connect("localhost", 47170) {
    ok(c) -> {
      c.write("hello from Montreal")
      var got = ""
      while got.len() < 19 {
        match c.read_within(5000) {
          some(d) -> got = got + d
          none -> {
            print("closed or timed out after {got.len()} bytes")
            return
          }
        }
      }
      print("echo: {got}")
      c.close()
    }
    err(e) -> print("connect failed: {e.message}")
  }
  print("virtual ms: {time.now_ms() - start}")
}
"#;

#[test]
fn a_seed_replays_the_network_exactly() {
    let d = temp("echo");
    let exe = build(&d, "echo", ECHO);

    // Without faults, the simulated network gives what the real one does.
    let plain = out(&exe, &[]);
    assert!(plain.starts_with("echo: hello from Montreal\n"), "{plain}");
    let seeded = out(&exe, &[("BINX_SEED", "1")]);
    assert_eq!(seeded, "echo: hello from Montreal\nvirtual ms: 0\n");

    // With faults: the same seed, the same run, every time.
    for seed in ["1", "5", "17"] {
        let env = [("BINX_SEED", seed), ("BINX_FAULTS", "all")];
        let first = out(&exe, &env);
        for _ in 0..3 {
            assert_eq!(out(&exe, &env), first, "seed {seed}");
        }
    }

    // Delays move the virtual clock; different seeds, different delays.
    let times: std::collections::BTreeSet<String> = (1..=8)
        .map(|s| {
            out(
                &exe,
                &[("BINX_SEED", &s.to_string()), ("BINX_FAULTS", "delay:100")],
            )
        })
        .collect();
    assert!(times.len() >= 4, "{times:?}");
    assert!(times
        .iter()
        .all(|t| t.starts_with("echo: hello from Montreal\n")));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn each_fault_does_what_it_says() {
    let d = temp("faults");
    let exe = build(&d, "echo", ECHO);

    // refuse: the connection is refused, saying it's simulated.
    let refused = out(&exe, &[("BINX_SEED", "1"), ("BINX_FAULTS", "refuse:100")]);
    assert!(
        refused.contains("connect failed: could not connect to localhost:47170: connection refused (a simulated fault: --faults refuse)"),
        "{refused}"
    );

    // reset: the connection breaks.
    let reset = out(&exe, &[("BINX_SEED", "1"), ("BINX_FAULTS", "reset:100")]);
    assert!(
        reset.starts_with("closed or timed out after 0 bytes"),
        "{reset}"
    );

    // stall: the network pauses for seconds, so a 5-second time limit runs
    // out; on the virtual clock, so the run takes no real time.
    let started = Instant::now();
    let stalled = out(&exe, &[("BINX_SEED", "2"), ("BINX_FAULTS", "stall:100")]);
    assert!(
        stalled.starts_with("closed or timed out after 0 bytes"),
        "{stalled}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );

    // split: reads get pieces, so a client that reads once gets part.
    let once = build(
        &d,
        "once",
        &ECHO.replace("while got.len() < 19 {", "while got.len() < 1 {"),
    );
    let pieces: Vec<String> = (1..=30)
        .map(|s| {
            out(
                &once,
                &[("BINX_SEED", &s.to_string()), ("BINX_FAULTS", "split:100")],
            )
        })
        .collect();
    assert!(
        pieces
            .iter()
            .any(|p| !p.starts_with("echo: hello from Montreal\n")),
        "{pieces:?}"
    );
    // Without split, one read gets it all.
    for s in 1..=10 {
        let whole = out(&once, &[("BINX_SEED", &s.to_string())]);
        assert!(whole.starts_with("echo: hello from Montreal\n"), "{whole}");
    }

    // none, and 0%: no faults.
    for f in ["none", "all:0"] {
        let calm = out(&exe, &[("BINX_SEED", "3"), ("BINX_FAULTS", f)]);
        assert_eq!(calm, "echo: hello from Montreal\nvirtual ms: 0\n", "{f}");
    }
    let _ = fs::remove_dir_all(&d);
}

const EDGES: &str = r#"import net

fn main() {
  // The same port twice: the second listen gets none.
  let l = net.listen(47171) ?? panic("no port")
  match net.listen(47171) {
    some(_) -> print("taken: false")
    none -> print("taken: true")
  }

  // A client whose connection nobody accepts sees it closed when the
  // listener closes.
  let waiting = net.connect("127.0.0.1", 47171) ?? panic("no connection")
  l.close_listener()
  print("unaccepted: {waiting.read() ?? "none"}")
  waiting.close()

  // A closed port refuses, and the port is free again.
  match net.connect("localhost", 47171) {
    ok(_) -> print("refused: false")
    err(e) -> print("refused: {e.message}")
  }
  let l2 = net.listen(47171) ?? panic("port not freed")

  // Writing to a connection the other end closed fails; reading what was
  // sent before the close still works, then the end.
  let c = net.connect("::1", 47171) ?? panic("no connection")
  let s = l2.accept() ?? panic("no accept")
  print("write: {s.write("last words")}")
  s.close()
  print("read: {c.read() ?? "none"}, then {c.read() ?? "none"}")
  print("write after close: {c.write("anyone?")}")
  c.close()
  l2.close_listener()

  // A local port the program doesn't listen on: a real connection (refused).
  match net.connect("localhost", 1) {
    ok(_) -> print("real: connected")
    err(e) -> print("real: {e.message}")
  }
}
"#;

#[test]
fn the_simulated_network_behaves_as_the_real_one() {
    let d = temp("edges");
    let exe = build(&d, "edges", EDGES);
    let expected = "taken: true\nunaccepted: none\nrefused: could not connect to localhost:47171: connection refused (nothing is listening on that port)\nwrite: true\nread: last words, then none\nwrite after close: ?\nreal: could not connect to localhost:1: connection refused (nothing is listening on that port)\n";
    // The first write after the other end closed: TCP may take it (the
    // bytes are lost) or refuse it, so the simulation does either, by the
    // seed. Everything else is the same everywhere.
    let same = |o: String| {
        let late = if o.contains("write after close: true\n") {
            "true"
        } else {
            "false"
        };
        (
            o.replace("write after close: true\n", "write after close: ?\n")
                .replace("write after close: false\n", "write after close: ?\n"),
            late.to_string(),
        )
    };
    let mut lates = std::collections::BTreeSet::new();
    for seed in 1..=12 {
        let (o, late) = same(out(&exe, &[("BINX_SEED", &seed.to_string())]));
        assert_eq!(o, expected, "seed {seed}");
        assert_eq!(
            same(out(&exe, &[("BINX_SEED", &seed.to_string())])).1,
            late,
            "replayed"
        );
        lates.insert(late);
    }
    assert_eq!(lates.len(), 2, "both ways, by the seed");
    // The real network, as a check that the simulation is faithful.
    assert_eq!(
        same(out(&exe, &[("BINX_SEED", "1"), ("BINX_NET", "real")])).0,
        expected
    );
    assert_eq!(same(out(&exe, &[])).0, expected);
    let _ = fs::remove_dir_all(&d);
}

/// Once a write has failed the connection is gone: none after it is taken, as on a real
/// network. (The simulated one took one more, sometimes.)
#[test]
fn nothing_is_taken_after_a_write_that_failed() {
    let d = temp("late");
    let src = r#"import net
import time

fn hang_up(l: net.Listener) {
  match l.accept() {
    some(c) -> c.close()
    none -> {}
  }
}

fn main() {
  let l = net.listen(0) ?? panic("no port")
  spawn hang_up(l)
  let c = net.connect("localhost", l.port) ?? panic("no connection")
  time.sleep(50)
  var all = ""
  for _ in 0..8 {
    all += c.write("x") ? "taken " : "failed "
    time.sleep(5)
  }
  print(all)
}
"#;
    let exe = build(&d, "late", src);
    for seed in 1..=40 {
        let o = out(&exe, &[("BINX_SEED", &seed.to_string())]);
        assert!(!o.contains("failed taken"), "seed {seed}: {o}");
        assert!(o.contains("failed"), "seed {seed}: {o}");
    }
    let _ = fs::remove_dir_all(&d);
}

const TOGETHER: &str = r#"import net
import time

fn acceptor(l: net.Listener, out: Channel[String]) {
  match l.accept() {
    some(c) -> {
      c.close()
      out.send("accepted")
    }
    none -> out.send("no more")
  }
}

fn reader(c: net.Conn, out: Channel[String]) {
  out.send(c.read() ?? "end")
}

fn limited(c: net.Conn, out: Channel[String]) {
  out.send(c.read_within(100) ?? "nothing in time")
}

fn show(out: Channel[String], n: Int) {
  var got: List[String] = []
  for _ in 0..n {
    got.push(out.receive() ?? "?")
  }
  print(got.join(", "))
}

fn main() {
  let l = net.listen(PORT) ?? panic("no port")
  let out: Channel[String] = channel()

  // Three processes accept on one listener; two clients come, then it closes.
  for _ in 0..3 {
    spawn acceptor(l, out)
  }
  time.sleep(50)
  for _ in 0..2 {
    let _ = net.connect("localhost", PORT)
  }
  show(out, 2)
  l.close_listener()
  show(out, 1)

  // Three read one connection: one gives up, one gets the message, and the
  // last sees this end closed by another process.
  let l2 = net.listen(PORT2) ?? panic("no port")
  let c = net.connect("localhost", PORT2) ?? panic("no connection")
  let s = l2.accept() ?? panic("no accept")
  spawn limited(c, out)
  time.sleep(10)
  spawn reader(c, out)
  spawn reader(c, out)
  show(out, 1)
  s.write("hello")
  show(out, 1)
  time.sleep(200)
  c.close()
  show(out, 1)
  s.close()
}
"#;

/// Several processes waiting on one simulated socket: the network kept only
/// the last one, and the others waited for ever, reported as a deadlock.
/// Port 0 takes a free port and says which, as on the real network
/// (tests/regressions/any_free_port.bx), and the same one for a seed.
#[test]
fn port_zero_says_its_port() {
    let d = temp("port-zero");
    let exe = build(
        &d,
        "ports",
        r#"import net

fn answer(l: net.Listener) {
  match l.accept() {
    some(c) -> {
      c.write("bonjour")
      c.close()
    }
    none -> print("no client")
  }
}

fn main() -> ! {
  let a = net.listen_at(0)
  let b = net.listen_at(0)
  print(a.port > 1023 and b.port > 1023 and a.port != b.port)
  spawn answer(a)
  let c = net.connect("localhost", a.port)
  print(c.read() ?? "nothing")
  print(a.port)
}
"#,
    );
    for seed in ["1", "2", "77"] {
        let first = out(&exe, &[("BINX_SEED", seed)]);
        assert!(first.starts_with("true\nbonjour\n"), "{first}");
        assert_eq!(out(&exe, &[("BINX_SEED", seed)]), first, "seed {seed}");
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn several_processes_can_wait_on_one_socket() {
    let d = temp("together");
    let src = TOGETHER.replace("PORT2", "27176").replace("PORT", "27175");
    let exe = build(&d, "together", &src);
    let expected = "accepted, accepted\nno more\nnothing in time\nhello\nend\n";
    assert_eq!(out(&exe, &[]), expected, "the real network");
    for seed in 0..50 {
        assert_eq!(
            out(&exe, &[("BINX_SEED", &seed.to_string())]),
            expected,
            "seed {seed}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// A process that crashes or is stopped closes its simulated connections, as
/// it closes real ones: before its first read or after it. They used to stay
/// open, and the other end's wait was reported as a deadlock.
#[test]
fn a_crash_closes_simulated_connections_too() {
    let d = temp("crashes");
    let src = r#"import net
import process

fn handle(c: net.Conn, reads: Bool, stop: Bool) {
  if reads {
    let _ = c.read()
  }
  if stop {
    process.current().stop()
  }
  panic("on purpose")
}

fn main() -> ! {
  let l = net.listen(PORT) ?? panic("no port")
  for reads in [true, false] {
    for stop in [true, false] {
      let c = net.connect("localhost", PORT)
      c.write("x")
      let s = l.accept() ?? panic("no accept")
      spawn handle(s, reads, stop)
      print("{c.read() ?? "closed"}, kept: {s.keep()}")
    }
  }
}
"#
    .replace("PORT", "27177");
    let exe = build(&d, "crashes", &src);
    for env in [
        &[][..],
        &[("BINX_SEED", "1")][..],
        &[("BINX_SEED", "2")][..],
    ] {
        assert_eq!(out(&exe, env), "closed, kept: false\n".repeat(4), "{env:?}");
    }
    let _ = fs::remove_dir_all(&d);
}

const STUCK: &str = r#"import net

fn main() {
  let l = net.listen(47172) ?? panic("no port")
  let c = net.connect("localhost", 47172) ?? panic("no connection")
  let s = l.accept() ?? panic("no accept")
  // Both ends read; nobody writes.
  spawn s.read()
  print("{c.read() ?? "none"}")
}
"#;

#[test]
fn waiting_forever_on_a_simulated_connection_is_a_deadlock() {
    let d = temp("stuck");
    let exe = build(&d, "stuck", STUCK);
    let o = run(&exe, &[("BINX_SEED", "1")]);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o));
    assert!(
        text(&o).contains(
            "panic: deadlock: every process is waiting on a simulated connection, and nothing can wake them"
        ),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_settings_are_checked() {
    let d = temp("settings");
    // Its own port: this test also runs on the real network, at the same
    // time as the others. Below 32768: Linux gives outgoing connections
    // local ports from 32768 up, so one could already hold a higher port.
    let exe = build(&d, "echo", &ECHO.replace("47170", "27174"));
    for (env, msg) in [
        (
            vec![("BINX_FAULTS", "all")],
            "BINX_FAULTS needs BINX_SEED: faults are injected only in seeded runs, like BINX_SEED=1 BINX_FAULTS=all",
        ),
        (
            vec![("BINX_NET", "sim")],
            "BINX_NET=sim needs BINX_SEED: the network is simulated only in seeded runs",
        ),
        (
            vec![("BINX_SEED", "1"), ("BINX_NET", "fake")],
            "BINX_NET must be sim or real, like BINX_NET=real",
        ),
        (
            vec![("BINX_SEED", "1"), ("BINX_FAULTS", "lag")],
            "BINX_FAULTS: unknown fault \"lag\": the faults are delay, split, reset, refuse, stall, crash, partition, skew, disk, lose and twice (or all)",
        ),
        (
            vec![("BINX_SEED", "1"), ("BINX_FAULTS", "reset:101")],
            "BINX_FAULTS: a fault's percentage is a whole number from 0 to 100, like reset:10",
        ),
        (
            vec![("BINX_SEED", "1"), ("BINX_FAULTS", "reset:")],
            "BINX_FAULTS: a fault's percentage is a whole number from 0 to 100, like reset:10",
        ),
        (
            vec![("BINX_SEED", "1"), ("BINX_NET", "real"), ("BINX_FAULTS", "all")],
            "BINX_FAULTS needs the simulated network: leave BINX_NET unset, or set it to sim",
        ),
    ] {
        let o = run(&exe, &env);
        assert_eq!(o.status.code(), Some(101), "{env:?}: {}", text(&o));
        assert!(text(&o).contains(msg), "{env:?}: {}", text(&o));
    }
    // Real network, seeded: works (the port is really bound).
    let real = out(&exe, &[("BINX_SEED", "1"), ("BINX_NET", "real")]);
    assert!(real.starts_with("echo: hello from Montreal\n"), "{real}");
    let _ = fs::remove_dir_all(&d);
}

const READ_ONCE_TEST: &str = r#"import net

fn serve(l: net.Listener) {
  let c = l.accept() ?? panic("no client")
  c.write("PING 1234567890")
  c.close()
}

// The bug: one read is assumed to bring the whole message.
fn test_reads_the_whole_message() {
  let l = net.listen(47173) ?? panic("no port")
  spawn serve(l)
  let c = net.connect("localhost", 47173) ?? panic("no connection")
  let got = c.read() ?? ""
  assert_eq(got, "PING 1234567890")
}
"#;

#[test]
fn faults_find_a_network_bug_and_replay_it() {
    let d = temp("bug");
    fs::write(d.join("read_test.bx"), READ_ONCE_TEST).unwrap();

    // Plain, and seeded without faults: passes (the bug hides).
    let plain = binx(&d, &["test", "read_test.bx"]);
    assert!(plain.status.success(), "{}", text(&plain));
    let calm = binx(&d, &["test", "--seeds", "20", "read_test.bx"]);
    assert!(calm.status.success(), "{}", text(&calm));

    // With faults, a seed splits the read, and the failure names the seed
    // and the faults to replay it with.
    let found = binx(
        &d,
        &[
            "test",
            "--seeds",
            "200",
            "--faults",
            "split",
            "read_test.bx",
        ],
    );
    let o = text(&found);
    assert!(!found.status.success(), "{o}");
    let at = o.find("failed with --seed ").expect("names the seed") + "failed with --seed ".len();
    let seed: String = o[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    assert!(
        o.contains(&format!(
            "replay it exactly with `binx test --seed {seed} --faults split`"
        )),
        "{o}"
    );
    for _ in 0..3 {
        let again = binx(
            &d,
            &["test", "--seed", &seed, "--faults", "split", "read_test.bx"],
        );
        assert!(!again.status.success(), "{}", text(&again));
    }

    // --net real under seeds: the real network, which doesn't split here.
    let real = binx(
        &d,
        &["test", "--seeds", "5", "--net", "real", "read_test.bx"],
    );
    assert!(real.status.success(), "{}", text(&real));

    // Mistakes in the flags (a flag missing its value goes last).
    for (args, msg) in [
        (
            vec!["--faults", "all"],
            "--faults works in seeded runs: add --seeds, like `binx test --seeds 1000 --faults all`",
        ),
        (
            vec!["--net", "real"],
            "--net works in seeded runs: add --seeds, like `binx test --seeds 1000 --net real`",
        ),
        (
            vec!["--seeds", "2", "--faults", "lag"],
            "--faults: unknown fault \"lag\": the faults are delay, split, reset, refuse, stall, crash, partition, skew, disk, lose and twice (or all)",
        ),
        (
            vec!["--seeds", "2", "--faults", "reset:x"],
            "--faults reset:x: a fault's percentage is a whole number from 0 to 100, like reset:10",
        ),
        (
            vec!["--seeds", "2", "--net", "fake"],
            "--net fake: expected sim or real",
        ),
        (
            vec!["--seeds", "2", "--faults", "all", "--net", "real"],
            "--faults needs the simulated network: leave out --net real",
        ),
        (
            vec!["--seeds", "2", "--faults"],
            "--faults needs which faults, like --faults all or --faults reset,split",
        ),
        (
            vec!["--seeds", "2", "--net"],
            "--net needs sim or real, like --net real",
        ),
    ] {
        let mut all = vec!["test", "read_test.bx"];
        all.extend(args);
        let o = binx(&d, &all);
        assert!(!o.status.success(), "{all:?}");
        assert!(text(&o).contains(msg), "{all:?}: {}", text(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

//! Seeded runs (BINX_SEED, `binx test --seed/--seeds`): the same seed gives
//! the same run, different seeds try different orders, the virtual clock
//! jumps over waits, and `--seeds` finds a race a plain run shows only
//! sometimes, and replays it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-seeded-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env_remove("BINX_SEED")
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

const RACE: &str = r#"import time

// Three workers report in; who comes first depends on the order they run.
fn worker(name: String, out: Channel[String]) {
  out.send(name)
}

fn main() {
  let start = time.now_ms()
  let out: Channel[String] = channel()
  spawn worker("a", out)
  spawn worker("b", out)
  spawn worker("c", out)
  var order = ""
  for _ in 0..3 {
    order = order + (out.receive() ?? "?")
  }

  // Ten minutes, and a time limit that runs out: both on the virtual clock.
  time.sleep(600000)
  let never: Channel[Int] = channel()
  let late = never.receive_within(5000).value()
  print("{order} {time.now_ms() - start >= 605000} {late ?? -1} {time.now().year()}")
}
"#;

fn run(exe: &Path, seed: &str) -> String {
    let o = Command::new(exe).env("BINX_SEED", seed).output().unwrap();
    assert!(o.status.success(), "seed {seed}: {}", text(&o));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn a_seed_replays_the_same_run() {
    let d = temp("replay");
    fs::write(d.join("race.bx"), RACE).unwrap();
    let built = binx(&d, &["build", "race.bx", "-o", "race"]);
    assert!(built.status.success(), "{}", text(&built));
    let exe = d.join("race");

    // The same seed, the same order, every time; and the waits take no
    // real time (ten minutes and five seconds of them).
    let started = Instant::now();
    let first = run(&exe, "3");
    for _ in 0..4 {
        assert_eq!(run(&exe, "3"), first);
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(first.ends_with(" true -1 2027\n"), "{first}");

    // Different seeds try different orders.
    let orders: std::collections::BTreeSet<String> = (1..=12)
        .map(|s| run(&exe, &s.to_string())[..3].to_string())
        .collect();
    assert!(orders.len() >= 3, "{orders:?}");

    // A seed is a whole number.
    let bad = Command::new(&exe)
        .env("BINX_SEED", "soon")
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(
        text(&bad).contains("BINX_SEED must be a whole number, like BINX_SEED=42"),
        "{}",
        text(&bad)
    );
    let _ = fs::remove_dir_all(&d);
}

const BUSY: &str = r#"// Two processes compute, with nothing sent between their prints: where
// each is interrupted shows in how their lines interleave.
fn work(name: String, done: Channel[Int]) {
  var total = 0
  for round in 0..6 {
    for i in 0..300000 {
      total += i % 7
    }
    print("{name} round {round}")
  }
  done.send(total)
}

fn main() {
  let done: Channel[Int] = channel()
  spawn work("a", done)
  spawn work("b", done)
  let x = done.receive() ?? 0
  let y = done.receive() ?? 0
  print("sum {x + y}")
}
"#;

/// Time slices are counted in work under a seed, not timed: a process that
/// computes is interrupted at the same place every run, however busy the
/// machine is, in both back ends.
#[test]
fn a_seed_replays_where_busy_processes_are_interrupted() {
    let d = temp("busy");
    fs::write(d.join("busy.bx"), BUSY).unwrap();
    for (exe, llvm) in [("llvm", "1"), ("own", "0")] {
        let built = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["build", "busy.bx", "-o", exe])
            .current_dir(&d)
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", text(&built));
        let exe = d.join(exe);
        let mut orders = std::collections::BTreeSet::new();
        for seed in ["1", "2", "3", "4"] {
            let first = run(&exe, seed);
            assert!(first.ends_with("sum 10799964\n"), "{first}");
            // Four machines' worth of load can't move the interruptions.
            let again: Vec<std::thread::JoinHandle<String>> = (0..4)
                .map(|_| {
                    let exe = exe.clone();
                    std::thread::spawn(move || run(&exe, seed))
                })
                .collect();
            for h in again {
                assert_eq!(h.join().unwrap(), first, "seed {seed}");
            }
            orders.insert(first);
        }
        // And the processes really are interrupted: the lines interleave,
        // in more than one way across seeds.
        assert!(orders.len() >= 2, "{orders:?}");
        assert!(
            orders
                .iter()
                .all(|o| !o.starts_with("a round 0\na round 1\na round 2\na round 3")),
            "{orders:?}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

const LOST_UPDATE: &str = r#"// A counter kept by one process. Clients read it, then write it back
// plus one: two clients at once can both read 0 and both write 1.

type Ask {
  set: Int
  reply: Channel[Int]
}

fn counter(inbox: Channel[Ask]) {
  var value = 0
  for ask in inbox {
    if ask.set >= 0 {
      value = ask.set
    }
    ask.reply.send(value)
  }
}

fn client(inbox: Channel[Ask], done: Channel[Int]) {
  let reply: Channel[Int] = channel()
  inbox.send(Ask(-1, reply))
  let seen = reply.receive() ?? 0
  inbox.send(Ask(seen + 1, reply))
  done.send(reply.receive() ?? 0)
}

fn test_two_clients_count_two() {
  let inbox: Channel[Ask] = channel()
  let done: Channel[Int] = channel()
  spawn counter(inbox)
  spawn client(inbox, done)
  spawn client(inbox, done)
  let a = done.receive() ?? 0
  let b = done.receive() ?? 0
  assert_eq(if a > b { a } else { b }, 2)
}
"#;

#[test]
fn seeds_find_a_race_and_replay_it() {
    let d = temp("race");
    fs::write(d.join("counter_test.bx"), LOST_UPDATE).unwrap();

    // A plain run loses the update only sometimes, depending on timing,
    // so it isn't checked here. --seeds tries orders until one loses an update, and names the seed.
    let found = binx(&d, &["test", "--seeds", "200", "counter_test.bx"]);
    let out = text(&found);
    assert!(!found.status.success(), "{out}");
    assert!(out.contains("got 1, expected 2"), "{out}");
    let at = out.find("failed with --seed ").expect("names the seed") + "failed with --seed ".len();
    let seed: String = out[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    assert!(
        out.contains(&format!("replay it exactly with `binx test --seed {seed}`")),
        "{out}"
    );

    // That seed fails every time.
    for _ in 0..3 {
        let again = binx(&d, &["test", "--seed", &seed, "counter_test.bx"]);
        assert!(!again.status.success(), "{}", text(&again));
        assert!(text(&again).contains("got 1, expected 2"));
    }

    // Mistakes in the flags.
    for (args, msg) in [
        (vec!["--seed", "x"], "--seed x: expected a whole number"),
        (
            vec!["--seed"],
            "--seed needs a whole number, like --seed 42",
        ),
        (
            vec!["--seeds"],
            "--seeds needs how many seeds to try, like --seeds 1000",
        ),
        (
            vec!["--seeds", "0"],
            "--seeds 0 tries nothing: give how many seeds to try",
        ),
        (
            vec!["--seed", "1", "--seeds", "2"],
            "give --seed or --seeds once",
        ),
    ] {
        // A flag missing its value goes last, or it would take the file's name.
        let mut all = vec!["test", "counter_test.bx"];
        all.extend(args);
        let o = binx(&d, &all);
        assert!(!o.status.success());
        assert!(text(&o).contains(msg), "{all:?}: {}", text(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// Found by a hunt: the order of a shared table's keys was another one in every
/// run, so a failure that hangs on it didn't happen again with its seed.
#[test]
fn a_seeded_test_replays_the_order_of_a_shared_table() {
    let d = temp("table");
    fs::write(
        d.join("keys_test.bx"),
        r#"import shared

fn test_keys() {
  let t: shared.Table[String, Int] = shared.table()
  for i in 0..40 {
    t.put("key{i}", i)
  }
  assert(false, "keys {t.keys().join(" ")}")
}
"#,
    )
    .unwrap();
    let keys = |args: &[&str]| {
        let all = text(&binx(&d, &[&["test"], args, &["keys_test.bx"]].concat()));
        let line = all
            .lines()
            .find(|l| l.contains("panic: keys "))
            .expect(&all);
        line.split(" (at").next().unwrap().trim().to_string()
    };
    let seven = keys(&["--seed", "7"]);
    assert_eq!(seven, keys(&["--seed", "7"]));
    assert_ne!(seven, keys(&["--seed", "8"]));
    // Without a seed it's anybody's guess: nobody can prepare keys that collide.
    assert_ne!(keys(&[]), keys(&[]));
    let _ = fs::remove_dir_all(&d);
}

/// Ids, tokens and random pauses made with crypto.random_bytes replay too,
/// in a test. In a real program a seed changes no key, whoever set it.
#[test]
fn a_seeded_test_replays_its_random_bytes() {
    let d = temp("bytes");
    fs::write(
        d.join("ids_test.bx"),
        r#"import crypto

fn test_ids() {
  let ids = [crypto.random_bytes(5), crypto.random_bytes(0), crypto.random_bytes(16), crypto.random_bytes(8)]
  assert(false, "ids {ids[0].hex()} {ids[1].len()} {ids[2].hex()} {ids[3].hex()}")
}
"#,
    )
    .unwrap();
    let ids = |args: &[&str]| {
        let all = text(&binx(&d, &[&["test"], args, &["ids_test.bx"]].concat()));
        let line = all.lines().find(|l| l.contains("panic: ids ")).expect(&all);
        line.split(" (at").next().unwrap().trim().to_string()
    };
    let three = ids(&["--seed", "3"]);
    assert_eq!(three, ids(&["--seed", "3"]));
    assert_ne!(three, ids(&["--seed", "4"]));
    assert_ne!(ids(&[]), ids(&[]));
    // Four different values, none of them zeros.
    let parts: Vec<&str> = three.split(' ').skip(2).collect();
    assert_eq!(
        parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
        [10, 1, 32, 16],
        "{three}"
    );
    assert!(!three.contains("00000000"), "{three}");

    fs::write(
        d.join("keys.bx"),
        "import crypto\n\nfn main() {\n  print(crypto.random_bytes(16).hex())\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "keys.bx", "-o", "keys"]);
    assert!(o.status.success(), "{}", text(&o));
    let exe = d.join("keys");
    assert_ne!(run(&exe, "3"), run(&exe, "3"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_test_that_times_out_under_a_seed_says_which() {
    let d = temp("timeout");
    // A receive nobody answers, with another process still alive (so it
    // isn't a deadlock): it waits until the time limit.
    fs::write(
        d.join("hang_test.bx"),
        "import time\n\nfn ticker() {\n  while true {\n    time.sleep(1)\n  }\n}\n\nfn test_hangs() {\n  spawn ticker()\n  let ch: Channel[Int] = channel()\n  let _ = ch.receive()\n}\n",
    )
    .unwrap();
    let o = binx(
        &d,
        &["test", "--seeds", "2", "--timeout", "1", "hang_test.bx"],
    );
    assert!(!o.status.success());
    assert!(
        text(&o)
            .contains("ran out of time with --seed 1: replay it exactly with `binx test --seed 1`"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

/// A process waiting for a signal (os.signals, or http.serve's shutdown
/// watcher, there in every web server) isn't waiting on the network: under
/// a seed the virtual clock must still jump over a long wait at once.
/// (It made a seeded test of a web server wait out each simulated 30-second
/// stall in real time.)
#[test]
fn waiting_for_a_signal_doesnt_slow_the_virtual_clock() {
    let dir = temp("signals");
    fs::write(
        dir.join("main.bx"),
        r#"import http
import os
import time

fn wait_for_stop(stops: Channel[String]) {
  let _ = stops.receive()
}

fn main() {
  spawn wait_for_stop(os.signals())
  spawn http.serve(54371, fn(_req: http.Request) -> http.Response => http.text("ok"))
  let before = time.now_ms()
  time.sleep(30000)
  print("slept {time.now_ms() - before >= 30000}")
  os.exit(0)
}
"#,
    )
    .unwrap();
    let exe = dir.join("main");
    let o = binx(&dir, &["build", "main.bx", "-o", exe.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    let started = Instant::now();
    let out = Command::new(&exe).env("BINX_SEED", "1").output().unwrap();
    assert_eq!(text(&out), "slept true\n");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "a 30-second sleep under a seed took {:?} of real time",
        started.elapsed()
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A process that computes moves the virtual clock 10 ms at a time: a sleep
/// and a time limit beside it end when they are due, not 1,000 turns later.
#[test]
fn timers_go_off_beside_a_busy_process() {
    let d = temp("timers");
    let program = r#"import time

fn spins(out: Channel[Int]) {
  var n = 0
  while n >= 0 {
    n = (n + 1) % 1_000
  }
  out.send(n)
}

fn main() {
  let out: Channel[Int] = channel()
  spawn spins(out)
  let start = time.now_ms()
  time.sleep(30)
  let slept = time.now_ms() - start
  let _ = out.receive_within(30).value()
  let both = time.now_ms() - start
  print("{slept >= 30 and slept < 100} {both >= 60 and both < 200}")
}
"#;
    fs::write(d.join("busy.bx"), program).unwrap();
    for seed in 1..=5 {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "busy.bx"])
            .current_dir(&d)
            .env("BINX_SEED", seed.to_string())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "true true\n",
            "seed {seed}: {}",
            text(&o)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

const MESSAGES: &str = r#"
fn main() {
  let ch: Channel[Int] = channel()
  for i in 0..1_000_000 {
    ch.send(i)
  }
  ch.close()
  var sum = 0
  for n in ch {
    sum += n
  }
  print("{sum}")
}
"#;

/// A seeded process gives up its turn at one message in three. Each time, the
/// system was asked for news from the network, which a seeded run simulates:
/// on macOS a test took 20 times as long with `--seed`, and ran out of time.
#[test]
fn a_seeded_run_doesnt_ask_the_system_at_every_turn() {
    let dir = temp("messages");
    fs::write(dir.join("m.bx"), MESSAGES).unwrap();
    let o = binx(&dir, &["build", "m.bx", "-o", "m"]);
    assert!(o.status.success(), "{}", text(&o));
    // How much of its time the program spent inside the system, in percent.
    // It's a share, so a slow or busy computer doesn't change it much.
    let script = "times=$( { time -p ./m >/dev/null; } 2>&1 ); echo $times";
    let share = || {
        let o = Command::new("bash")
            .args(["-c", script])
            .current_dir(&dir)
            .env("BINX_SEED", "9")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let out = text(&o);
        let n: Vec<f64> = out
            .split_whitespace()
            .filter_map(|w| w.parse().ok())
            .collect();
        assert_eq!(n.len(), 3, "{out}");
        let (user, sys) = (n[1], n[2]);
        (100.0 * sys / (user + sys).max(0.01), out)
    };
    let best = (0..3)
        .map(|_| share())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap();
    assert!(best.0 < 50.0, "{}% in the system: {}", best.0, best.1);
    let _ = fs::remove_dir_all(&dir);
}

/// A node's start function is used again when it restarts, by another process than the
/// one that made it: `--sanitize owner` called that a mistake of BinX's.
#[test]
fn a_node_that_restarts_under_the_owner_sanitizer() {
    let d = temp("node-owner");
    fs::write(
        d.join("n_test.bx"),
        r#"import net
import sim
import time

fn serve(words: List[String]) {
  assert_eq(words.len(), 2)
  let l = net.listen(5000) ?? panic("no port")
  while true {
    match l.accept() {
      some(c) -> c.close()
      none -> return
    }
  }
}

fn test_by_hand() {
  let words = ["n{1}", "b"]
  let a = sim.node("a", fn() { serve(words) })
  a.wait_for(5000)
  a.crash()
  a.restart()
  a.wait_for(5000)
  time.sleep(1_000)
}
"#,
    )
    .unwrap();
    for faults in [&[][..], &["--faults", "crash"]] {
        let mut args = vec!["test", "--seeds", "10", "--sanitize", "owner"];
        args.extend(faults);
        let o = binx(&d, &args);
        assert!(o.status.success(), "{}", text(&o));
    }
}

/// What read the computer's own clock under a seed: whose turn it is on a SQLite connection
/// that two processes share, and the Date of a server's answer.
#[test]
fn sqlite_and_dates_are_the_same_again() {
    let d = temp("clock");
    fs::write(
        d.join("shared_test.bx"),
        r#"import http
import sim
import sqlite
import time

fn save(db: sqlite.Conn, v: String) -> Int! {
  db.transaction(fn(tx: sqlite.Conn) -> Int! {
    let n = tx.exec("insert into t (v) values (?)", [v])
    time.sleep(10)  // as when it asks a server
    n
  })
}

// Gives up while it waits: then only the clock decides when the other one goes on.
fn impatient(db: sqlite.Conn) {
  time.sleep(2)
  let _ = db.with_timeout(3).exec("insert into t (v) values ('c')", [])
}

fn test_the_clock() -> ! {
  let db = sqlite.open(":memory:?busy_timeout=300")
  db.run("create table t (v text)")
  spawn impatient(db)
  let start = time.now_ms()
  for v in ["a", "b"] {
    let _ = save(db, v)
    print("{v} is saved after {time.now_ms() - start} ms")
  }
  let web = sim.node("web", fn() {
    http.serve(8080, fn(_req) => http.text("ok")) catch _ {}
  })
  web.wait_for(8080)
  let res = http.get("http://web:8080/")
  print(res.header_of("date") ?? "none")
  assert(false)
}
"#,
    )
    .unwrap();
    let run = || text(&binx(&d, &["test", "shared_test.bx", "--seed", "1"]));
    let first = run();
    assert!(first.contains("b is saved after"), "{first}");
    assert!(
        first.contains("Fri, 01 Jan 2027 00:00:"),
        "the day of the clock: {first}"
    );
    let said = |t: &str| -> Vec<String> {
        let lines = t.lines().filter(|l| l.contains("is saved"));
        lines.map(str::to_string).collect()
    };
    for _ in 0..4 {
        assert_eq!(said(&run()), said(&first));
    }
    fs::remove_dir_all(&d).ok();
}

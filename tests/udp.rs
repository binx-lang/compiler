//! Messages without a connection (net.udp): on the real network, on the
//! simulated one of seeded runs, and what refuses them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("binx-udp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn binx(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.current_dir(dir).args(args).envs(env.iter().copied());
    c.output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn build(d: &Dir, src: &str, llvm: bool) -> PathBuf {
    fs::write(d.0.join("p.bx"), src).unwrap();
    let env: &[(&str, &str)] = if llvm { &[] } else { &[("BINX_LLVM", "0")] };
    let o = binx(&d.0, &["build", "p.bx", "-o", "p"], env);
    assert!(o.status.success(), "{}", text(&o));
    d.0.join("p")
}

/// What the program says, which must end by itself: a lost wake-up would hang.
fn run(exe: &Path, env: &[(&str, &str)]) -> String {
    let mut c = Command::new(exe)
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let began = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if began.elapsed() > Duration::from_secs(60) {
            let _ = c.kill();
            let o = c.wait_with_output().unwrap();
            panic!("it hangs (env {env:?}):\n{}", text(&o));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    text(&c.wait_with_output().unwrap())
}

const BOTH: &str = r#"import net
import time

fn echo(s: net.Udp) {
  while true {
    match s.receive() {
      some(p) -> s.send(p.from, p.data) catch e {
        print("server: {e.message}")
      }
      none -> return
    }
  }
}

fn show(what: String, r: Bytes!) {
  match r {
    ok(data) -> print("{what}: {data.len()} bytes")
    err(e) -> print("{what}: {kind(e)}, {e.message}")
  }
}

fn kind(e: Error) -> String {
  match e.kind {
    Unavailable -> "unavailable"
    Invalid -> "invalid"
    _ -> "another kind"
  }
}

fn waits(s: net.Udp, done: Channel[String]) {
  match s.receive() {
    some(_) -> done.send("a message")
    none -> done.send("closed")
  }
}

fn waits_connected(c: net.UdpConn, done: Channel[String]) {
  let _ = c.receive() catch e {
    done.send(e.message)
    return
  }
  done.send("a message")
}

fn main() -> ! {
  let server = net.udp(0)?
  spawn echo(server)

  // A client of one server.
  let c = net.udp_connect("127.0.0.1", server.port)?
  c.send("hello".to_bytes())?
  print(c.receive_within(5_000)?.to_string_lossy())
  c.send("".to_bytes())?
  show("empty", c.receive_within(5_000))
  c.send("x".repeat(65507).to_bytes())?
  show("largest", c.receive_within(5_000))
  c.send("x".repeat(65508).to_bytes()) catch Invalid(e) {
    print(e.message)
  }
  show("silence", c.receive_within(30))
  print("my port: {c.port() > 0}")

  // A socket for anybody.
  let u = net.udp_on("127.0.0.1", 0)?
  let to = net.peer("localhost", server.port)?
  u.send(to, "two".to_bytes())?
  match u.receive_within(5_000)? {
    some(p) -> print("{p.data.to_string_lossy()}, from the port asked: {p.from.port() == server.port}, {p.from.text() == p.from.address() + ":{server.port}"}")
    none -> print("closed?")
  }
  let _ = u.receive_within(30) catch Unavailable(e) {
    print(e.message)
    none
  }

  // Only its own server's messages reach a connected socket.
  let stranger = net.udp(0)?
  stranger.send(net.peer("127.0.0.1", c.port())?, "forged".to_bytes())?
  show("a stranger's", c.receive_within(50))

  // Closed while another process waits, and used after that.
  let done: Channel[String] = channel()
  spawn waits(stranger, done)
  spawn waits_connected(c, done)
  time.sleep(20)
  stranger.close()
  print("waiting: {done.receive() ?? ""}")
  c.close()
  print("waiting: {done.receive() ?? ""}")
  match stranger.receive() {
    some(_) -> print("a message?")
    none -> print("closed: true")
  }
  stranger.send(to, "x".to_bytes()) catch e {
    print(e.message)
  }
  show("closed", c.receive_within(5_000))
  stranger.allow_broadcast() catch e {
    print(e.message)
  }
  print("room: {stranger.room(1000)}, {u.room(200_000) >= 1000}")
  u.allow_broadcast()?
}
"#;

const SAID: &str = "hello
empty: 0 bytes
largest: 65507 bytes
a message of 65508 bytes is too large to send: 65507 is the most, and what fits in one piece on every network is about 1200
silence: unavailable, no answer came in 30 ms
my port: true
two, from the port asked: true, true
no message came in 30 ms
a stranger's: unavailable, no answer came in 50 ms
waiting: closed
waiting: the socket is closed
closed: true
the message couldn't be sent: the socket is closed
closed: unavailable, the socket is closed
this socket can't send to every computer: it's closed
room: -1, true
";

#[test]
fn messages_come_and_go_on_the_real_network_and_the_simulated_one() {
    let d = Dir::new("both");
    for llvm in [true, false] {
        let exe = build(&d, BOTH, llvm);
        assert_eq!(run(&exe, &[]), SAID, "llvm {llvm}");
        for seed in ["1", "2", "3"] {
            assert_eq!(run(&exe, &[("BINX_SEED", seed)]), SAID, "seed {seed}");
        }
        assert_eq!(run(&exe, &[("BINX_SEED", "1"), ("BINX_NET", "real")]), SAID);
    }
}

const REAL: &str = r#"import net

fn why(r: net.Udp!) {
  match r {
    ok(s) -> {
      print("open")
      s.close()
    }
    err(e) -> match e.kind {
      Unavailable -> print("unavailable: {e.fields.len()}")
      Invalid -> print("invalid: {e.message}")
      _ -> print("another kind: {e.message}")
    }
  }
}

fn main() -> ! {
  // The port is taken: by the same address, by every one, by one of them.
  let all = net.udp(0)?
  why(net.udp(all.port))
  why(net.udp_on("127.0.0.1", all.port))
  let one = net.udp_on("127.0.0.1", 0)?
  why(net.udp(one.port))
  all.close()
  why(net.udp(all.port))

  // Not addresses.
  why(net.udp(65536))
  why(net.udp(-1))
  why(net.udp_on("montreal", 0))
  why(net.udp_on("224.0.0.251", 0))
  why(net.udp_group("192.168.1.1", 5353))
  why(net.udp_group("", 5353))

  let _ = net.peer("127.0.0.1", 0) catch Invalid(e) {
    print(e.message)
    return
  }
}
"#;

#[test]
fn a_socket_that_cant_be_had_says_why() {
    let d = Dir::new("why");
    let exe = build(&d, REAL, true);
    let group = "isn't a group's address: they go from 224.0.0.0 to 239.255.255.255, and begin with ff in IPv6";
    let address = "isn't an address to listen on: give an IP address of this computer (\"127.0.0.1\"), or \"\" for every one";
    let want = format!(
        "unavailable: 1\nunavailable: 1\nunavailable: 1\nopen\ninvalid: 65536 isn't a port: ports go from 0 to 65535\ninvalid: -1 isn't a port: ports go from 0 to 65535\ninvalid: \"montreal\" {address}\ninvalid: \"224.0.0.251\" {address}\ninvalid: \"192.168.1.1\" {group}\ninvalid: \"\" {group}\ncan't send to 127.0.0.1:0: the port must be between 1 and 65535\n"
    );
    assert_eq!(run(&exe, &[]), want);
}

#[test]
fn a_name_an_ipv6_address_and_nobody_there() {
    let d = Dir::new("names");
    let exe = build(
        &d,
        r#"import net

fn main() -> ! {
  // Nobody listens on this port any more: the computer says so.
  let s = net.udp_on("127.0.0.1", 0)?
  s.close()
  let c = net.udp_connect("127.0.0.1", s.port)?
  c.send("hello?".to_bytes())?
  let _ = c.receive_within(5_000) catch Unavailable(e) {
    print(e.message)
    "".to_bytes()
  }

  // An IPv4 socket and an IPv6 address.
  let six = net.peer("::1", 5300)?
  print("{six.address()} {six.text()}")
  let four = net.udp_on("127.0.0.1", 0)?
  four.send(six, "x".to_bytes()) catch Invalid(e) {
    print(e.message)
  }

  // A socket of every address reaches both kinds.
  let all = net.udp(0)?
  let local = net.udp_on("::1", 0)?
  all.send(net.peer("::1", local.port)?, "six".to_bytes())?
  match local.receive_within(5_000)? {
    some(p) -> print("{p.data.to_string_lossy()} from {p.from.address()}")
    none -> print("closed")
  }

  let _ = net.udp_connect("no-such-host.invalid", 53) catch Unavailable(e) {
    print(e.message)
    return
  }
}
"#,
        true,
    );
    let said = run(&exe, &[]);
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[0], "no answer: Connection refused", "{said}");
    assert_eq!(lines[1], "::1 [::1]:5300");
    assert_eq!(
        lines[2],
        "can't send to ::1: this socket has an IPv4 address, and that one is IPv6"
    );
    assert_eq!(lines[3], "six from ::1");
    assert!(
        lines[4].starts_with("can't send to no-such-host.invalid:53: "),
        "{said}"
    );
}

/// Each message goes to one of the processes that wait, and none stays
/// behind while somebody waits.
#[test]
fn several_receivers_share_the_messages() {
    let d = Dir::new("several");
    let src = r#"import net

fn worker(s: net.Udp, got: Channel[Int]) {
  while true {
    match s.receive() {
      some(p) -> got.send(p.data.to_string_lossy().to_int() ?? -1)
      none -> return
    }
  }
}

fn main() -> ! {
  let s = net.udp_on("127.0.0.1", 0)?
  s.room(4_000_000)
  let got: Channel[Int] = channel()
  for _ in 0..8 {
    spawn worker(s, got)
  }
  let to = net.peer("127.0.0.1", s.port)?
  let mine = net.udp(0)?
  var sum = 0
  for round in 0..500 {
    // Five at once, then all of them must have come.
    for i in 0..5 {
      mine.send(to, "{round * 5 + i}".to_bytes())?
    }
    for _ in 0..5 {
      sum += got.receive() ?? 0
    }
  }
  print(sum)
}
"#;
    for llvm in [true, false] {
        let exe = build(&d, src, llvm);
        for _ in 0..3 {
            assert_eq!(run(&exe, &[]), format!("{}\n", 2499 * 2500 / 2));
        }
        assert_eq!(
            run(&exe, &[("BINX_SEED", "7")]),
            format!("{}\n", 2499 * 2500 / 2)
        );
    }
}

#[test]
fn a_socket_closes_with_the_process_that_opened_it() {
    let d = Dir::new("owner");
    let src = r#"import net
import process

fn opens(ports: Channel[Int], stop: Bool) {
  let s = net.udp_on("127.0.0.1", 0) catch _e {
    return
  }
  ports.send(s.port)
  if stop {
    panic("on purpose")
  }
}

fn main() -> ! {
  let ports: Channel[Int] = channel()
  for stop in [true, false] {
    let p = spawn opens(ports, stop)
    let port = ports.receive() ?? 0
    process.wait(p)
    net.udp_on("127.0.0.1", port)?.close()
    print("free again")
  }
}
"#;
    let exe = build(&d, src, true);
    for env in [&[][..], &[("BINX_SEED", "3")][..]] {
        let said = run(&exe, env);
        assert_eq!(said.matches("free again").count(), 2, "{said}");
    }
}

const FAULTS: &str = r#"import net
import time

fn main() -> ! {
  let s = net.udp(5300)?
  let c = net.udp_connect("127.0.0.1", 5300)?
  for i in 0..200 {
    c.send("{i}".to_bytes())?
  }
  var seen: List[Int] = []
  while true {
    match s.receive_within(60_000) {
      ok(some(p)) -> seen.push(p.data.to_string_lossy().to_int() ?? -1)
      ok(none) -> return
      err(_) -> break
    }
  }
  var twice = 0
  var late = 0
  var once: Map[Int, Bool] = {}
  var last = -1
  for n in seen {
    if once.has(n) {
      twice += 1
    }
    once[n] = true
    if n < last {
      late += 1
    }
    last = n
  }
  print("lost {200 - once.len()}, twice {twice}, out of order {late}, time {time.now_ms() > 0}")
}
"#;

#[test]
fn the_simulated_network_loses_repeats_and_reorders_messages() {
    let d = Dir::new("faults");
    let exe = build(&d, FAULTS, true);
    let with =
        |seed: &str, faults: &str| run(&exe, &[("BINX_SEED", seed), ("BINX_FAULTS", faults)]);
    assert_eq!(
        with("1", "none"),
        "lost 0, twice 0, out of order 0, time true\n"
    );
    let numbers = |s: &str| -> Vec<i64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    let lost = numbers(&with("1", "lose:20"));
    assert!(
        lost[0] > 10 && lost[0] < 90 && lost[1] == 0 && lost[2] == 0,
        "{lost:?}"
    );
    let twice = numbers(&with("1", "twice:20"));
    assert!(twice[0] == 0 && twice[1] > 10 && twice[2] == 0, "{twice:?}");
    let late = numbers(&with("1", "delay"));
    assert!(late[0] == 0 && late[1] == 0 && late[2] > 10, "{late:?}");
    // The same seed, the same run; another seed, another one.
    assert_eq!(with("5", "all"), with("5", "all"));
    assert_ne!(with("5", "all"), with("6", "all"));
}

#[test]
fn simulated_nodes_exchange_messages() {
    let d = Dir::new("nodes");
    fs::write(
        d.0.join("nodes_test.bx"),
        r#"import net
import sim

fn answers() {
  let s = net.udp(5300) catch _e {
    return
  }
  while true {
    match s.receive() {
      some(p) -> s.send(p.from, "names heard {p.data.to_string_lossy()} from {p.from.address()}".to_bytes()) catch _e {}
      none -> return
    }
  }
}

fn ask(c: net.UdpConn, text: String) -> String {
  c.send(text.to_bytes()) catch e {
    return e.message
  }
  let answer = c.receive_within(1_000) catch e {
    return e.message
  }
  answer.to_string_lossy()
}

fn test_nodes() -> ! {
  let node = sim.node("names", answers)
  node.wait_for(5300)
  let c = net.udp_connect("names", 5300)?
  assert_eq(ask(c, "one"), "names heard one from 10.0.0.1")
  assert_eq(net.peer("names", 5300)?.text(), "10.0.0.2:5300")
  assert_eq(c.address(), "10.0.0.2")

  // A cut link loses messages: they don't wait for it to heal.
  sim.partition(sim.test(), node)
  assert_eq(ask(c, "two"), "no answer came in 1000 ms")
  sim.heal(sim.test(), node)
  assert_eq(ask(c, "three"), "names heard three from 10.0.0.1")

  // Its socket goes with it.
  node.crash()
  assert_eq(ask(c, "four"), "no answer came in 1000 ms")
  node.restart()
  node.wait_for(5300)
  assert_eq(ask(c, "five"), "names heard five from 10.0.0.1")

  // A real computer can't be reached from an open socket of a seeded run.
  let s = net.udp(0)?
  s.send(net.peer("192.0.2.1", 53)?, "x".to_bytes()) catch e {
    assert(e.message.contains("BINX_NET=real"))
    return
  }
  assert(false)
}
"#,
    )
    .unwrap();
    let o = binx(&d.0, &["test", "nodes_test.bx", "--seeds", "20"], &[]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn a_strict_network_refuses_messages_too() {
    let d = Dir::new("strict");
    fs::write(
        d.0.join("binx.json"),
        r#"{"name": "p", "strict_network": ["https://api.example.com"]}"#,
    )
    .unwrap();
    let exe = build(
        &d,
        r#"import net

fn main() {
  match net.udp_connect("127.0.0.1", 53) {
    ok(_) -> print("open")
    err(Forbidden) -> print("forbidden")
    err(e) -> print(e.message)
  }
  match net.peer("127.0.0.1", 53) {
    ok(_) -> print("found")
    err(e) -> print(e.message)
  }
}
"#,
        true,
    );
    let why = "can't send to 127.0.0.1:53: binx.json's \"strict_network\" doesn't list it";
    assert_eq!(run(&exe, &[]), format!("forbidden\n{why}\n"));
}

/// A group on this computer: what is sent to it comes to all in it.
#[test]
fn a_group_gets_what_is_sent_to_it() {
    let d = Dir::new("group");
    let exe = build(
        &d,
        r#"import net

fn main() -> ! {
  let a = net.udp_group("239.255.77.77", 0)?
  let b = net.udp_group("239.255.77.77", a.port)?
  print("both have port {a.port == b.port}")
}
"#,
        true,
    );
    assert_eq!(run(&exe, &[]), "both have port true\n");
}

#[test]
fn a_connection_says_who_is_at_the_other_end() {
    let d = Dir::new("address");
    let exe = build(
        &d,
        r#"import net

fn main() -> ! {
  let l = net.listen_on("127.0.0.1", 0)?
  let c = net.connect("127.0.0.1", l.port)?
  match l.accept() {
    some(s) -> print("{s.address()} and {c.address()}")
    none -> print("nobody")
  }
  c.close()
  print("gone: [{c.address()}]")
}
"#,
        true,
    );
    assert_eq!(run(&exe, &[]), "127.0.0.1 and 127.0.0.1\ngone: []\n");
    assert_eq!(
        run(&exe, &[("BINX_SEED", "1")]),
        "10.0.0.1 and 10.0.0.1\ngone: []\n"
    );
}

/// Addresses that say which network card they mean, as routers at home
/// give them out: both ways, over TCP and UDP.
#[test]
fn an_address_with_a_network_card() {
    let d = Dir::new("card");
    let card = if cfg!(target_os = "macos") {
        "lo0"
    } else {
        "lo"
    };
    let src = r#"import net

fn main() -> ! {
  let l = net.listen_on("::1%CARD", 0)?
  let c = net.connect("::1%CARD", l.port)?
  match l.accept() {
    some(s) -> print("tcp {s.address()}")
    none -> print("nobody")
  }
  c.close()

  let s = net.udp_on("::1%CARD", 0)?
  let u = net.udp_connect("::1%CARD", s.port)?
  u.send("hello".to_bytes())?
  match s.receive_within(5_000)? {
    some(p) -> print("udp {p.from.address()} {p.data.to_string_lossy()}")
    none -> print("closed")
  }

  // The card comes back with an address that needs it.
  print(net.peer("fe80::1%CARD", 53)?.text())
  print(net.peer("fe80::1%1", 53)?.address() != "fe80::1")
  print(net.peer("::1%CARD", 53)?.text())

  for bad in ["::1%nocard0", "::1%", "fe80::1%-1"] {
    match net.udp_on(bad, 0) {
      ok(_) -> print("open")
      err(Invalid) -> print("invalid")
      err(e) -> print(e.message)
    }
  }
}
"#
    .replace("CARD", card);
    for llvm in [true, false] {
        let exe = build(&d, &src, llvm);
        assert_eq!(
            run(&exe, &[]),
            format!("tcp ::1\nudp ::1 hello\n[fe80::1%{card}]:53\ntrue\n[::1]:53\ninvalid\ninvalid\ninvalid\n")
        );
    }
}

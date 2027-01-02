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

const FREE: &str = r#"import net
import os

fn main() -> ! {
  var theirs: Map[Int, Bool] = {}
  var refused = 0
  for a in os.args() {
    let port = a.to_int() ?? 0
    theirs[port] = true
    let _ = net.udp(port) catch Unavailable(_) {
      refused++
      continue
    }
  }
  var given = 0
  for _ in 0..6_000 {
    let s = net.udp(0) ?? panic("no port")
    if theirs.has(s.port) {
      given++
    }
    s.close()
  }
  print("refused {refused}, given {given}")
}
"#;

/// macOS gave a socket for every address a port that another program had on IPv4,
/// also as "any free one", and that program got the messages.
#[test]
fn a_port_of_another_program_is_neither_given_nor_had() {
    let d = Dir::new("free");
    let exe = build(&d, FREE, true);
    let theirs: Vec<std::net::UdpSocket> = (0..100)
        .map(|i| {
            std::net::UdpSocket::bind(if i % 2 == 0 {
                "0.0.0.0:0"
            } else {
                "127.0.0.1:0"
            })
            .unwrap()
        })
        .collect();
    let o = Command::new(&exe)
        .args(
            theirs
                .iter()
                .map(|s| s.local_addr().unwrap().port().to_string()),
        )
        .output()
        .unwrap();
    assert_eq!(text(&o), "refused 100, given 0\n");
}

/// A system whose calls take a while to begin: what may happen between looking
/// whether a socket is open and using it, then does.
const SLOW: &str = r#"// A system whose recvfrom and recv take their time to begin.
#define _GNU_SOURCE
#include <sys/socket.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

static void wait_a_little(void) {
    struct timespec t = {0, 2000000};
    nanosleep(&t, NULL);
}

#ifdef __APPLE__
static ssize_t slow_recvfrom(int fd, void *to, size_t n, int flags, struct sockaddr *a, socklen_t *len) {
    wait_a_little();
    return recvfrom(fd, to, n, flags, a, len);
}
static ssize_t slow_recv(int fd, void *to, size_t n, int flags) {
    wait_a_little();
    return recv(fd, to, n, flags);
}
__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *mine, *theirs;
} all[] = {{(const void *)slow_recvfrom, (const void *)recvfrom}, {(const void *)slow_recv, (const void *)recv}};
#else
#include <sys/syscall.h>
ssize_t recvfrom(int fd, void *restrict to, size_t n, int flags, struct sockaddr *restrict a, socklen_t *restrict len) {
    wait_a_little();
    return syscall(SYS_recvfrom, fd, to, n, flags, a, len);
}
ssize_t recv(int fd, void *to, size_t n, int flags) {
    wait_a_little();
    return syscall(SYS_recvfrom, fd, to, n, flags, NULL, NULL);
}
#endif
"#;

const REUSED: &str = r#"import net

// All that comes to a socket, until it's closed.
fn listen(s: net.Udp, got: Channel[String]) {
  while true {
    match s.receive() {
      some(p) -> got.send(p.data.to_string_lossy())
      none -> {
        got.send("end")
        return
      }
    }
  }
}

fn main() -> ! {
  let out = net.udp(0)
  let got: Channel[String] = channel()
  var wrong = 0
  for _ in 0..40 {
    let first = net.udp(0)
    spawn listen(first, got)
    out.send(net.peer("127.0.0.1", first.port)?, "Laval".to_bytes())
    let _ = got.receive()
    first.close()

    // The system gives it the number that the first one had.
    let second = net.udp(0)
    out.send(net.peer("127.0.0.1", second.port)?, "Montreal".to_bytes())
    while (got.receive() ?? "end") != "end" {
      wrong++
    }
    second.close()
  }
  print("{wrong} messages of another socket")
}
"#;

/// A socket was closed while another process was about to read from it, the next one
/// got its number, and the reader took a message that was sent to that one.
#[test]
fn a_closed_socket_gets_nothing_of_the_next_one() {
    let d = Dir::new("reused");
    let exe = build(&d, REUSED, true);
    fs::write(d.0.join("slow.c"), SLOW).unwrap();
    let o = Command::new("cc")
        .args(["-shared", "-fPIC", "-O1", "slow.c", "-o", "slow.so"])
        .current_dir(&d.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let slow = d.0.join("slow.so");
    let name = if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    };
    assert_eq!(
        run(&exe, &[(name, slow.to_str().unwrap())]),
        "0 messages of another socket\n"
    );
}

/// Eight processes receive from one socket. One that was about to wait, and saw
/// a message come in, takes itself back; it used to take back whoever stood in
/// its place by then, and that one was never woken again. The runtime is built
/// with that moment stretched, or it would take thousands of rounds to hit:
/// so, without the repair, one of the first forty lost somebody.
#[test]
#[cfg(unix)]
fn a_receiver_never_takes_another_ones_place() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new("place");
    let cc = d.0.join("cc");
    let real = std::env::var("CC").ok().filter(|c| !c.trim().is_empty());
    let real = real.unwrap_or_else(|| "cc".to_string());
    fs::write(
        &cc,
        format!("#!/bin/sh\nexec {real} -DBX_STRETCH_WAITS \"$@\"\n"),
    )
    .unwrap();
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        d.0.join("place.bx"),
        r#"import net
import time

fn receiver(s: net.Udp, done: Channel[Bool]) {
  while true {
    match s.receive() {
      some(_p) -> {}
      none -> {
        done.send(true)
        return
      }
    }
  }
}

fn sender(port: Int) {
  let c = net.udp_connect("127.0.0.1", port) catch _e {
    return
  }
  for _ in 0..20 {
    c.send("Laval".to_bytes()) catch _e {}
    c.send("Laval".to_bytes()) catch _e {}
    time.sleep(1)
  }
  c.close()
}

fn heard_by() -> Int! {
  let s = net.udp_on("127.0.0.1", 0)?
  let done: Channel[Bool] = channel(8)
  for _ in 0..8 {
    spawn receiver(s, done)
  }
  for _ in 0..4 {
    spawn sender(s.port)
  }
  time.sleep(30)
  s.close()
  for heard in 0..8 {
    match done.receive_within(5_000) {
      Message(_v) -> {}
      TimedOut, Closed -> return heard
    }
  }
  8
}

fn main() -> ! {
  for i in 0..150 {
    let heard = heard_by()?
    if heard != 8 {
      print("round {i}: {heard} of 8 heard that the socket closed")
      return
    }
  }
  print("everybody heard it")
}
"#,
    )
    .unwrap();
    let home = d.0.join("home");
    let o = binx(
        &d.0,
        &["run", "place.bx"],
        &[
            ("CC", cc.to_str().unwrap()),
            ("BINX_HOME", home.to_str().unwrap()),
        ],
    );
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(said.ends_with("everybody heard it\n"), "{}", text(&o));
}

/// What kind of failure it was stayed with the thread, not with the process: one that lost its
/// turn before it asked heard about somebody else's. (The C does what std/net.bx does, in two
/// steps, so that the turn can be lost between them each time.)
#[test]
fn each_process_hears_of_its_own_failure() {
    let d = Dir::new("kinds");
    fs::create_dir_all(d.0.join("c")).unwrap();
    fs::write(d.0.join("binx.json"), "{\"name\": \"kinds\"}").unwrap();
    fs::write(
        d.0.join("c/ask.c"),
        r#"#include "binx.h"
void *bx_udp_lookup(const void *host, int64_t port);
int64_t bx_udp_code(void);
int64_t lose(int64_t port) { return bx_udp_lookup(0, port) == 0; }
int64_t why(void) { return bx_udp_code(); }
"#,
    )
    .unwrap();
    let src = r#"import net
import time

extern fn lose(port: Int) -> Int
extern fn why() -> Int

fn another() {
  match net.peer("two words", 53) {
    ok(_) -> print("?")
    err(_) -> {}
  }
}

fn main() {
  let _ = lose(0)
  let first = why()
  let _ = lose(0)
  spawn another()
  time.sleep(20)
  print(first == why())
}
"#;
    let exe = build(&d, src, true);
    assert_eq!(run(&exe, &[("BINX_WORKERS", "1")]), "true\n");
}

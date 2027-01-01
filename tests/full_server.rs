//! Every place of a web server is taken, and an honest visitor comes: who gives way
//! (runtime/sched.c, bx_door_make_room), and who doesn't. Each test is an attack that kept
//! everybody else out for as long as it liked.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const PLACES: usize = 20;

const SERVER: &str = r#"
import http
import net
import os
import time

// Without an end, as fast as the client takes it.
fn big(s: http.Stream) {
  let part = "0123456789abcdef".repeat(4_096)
  while s.write(part) {
  }
}

// 20 MB where each line says which one it is, sent without looking at what `write` says.
fn lines(s: http.Stream) {
  for i in 0..2_560 {
    s.write("{1_000_000 + i}\n".repeat(1_024))
  }
}

// Live events, and there's nothing to say.
fn quiet(s: http.Stream) {
  while s.alive() {
    time.sleep(100)
  }
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/big" -> http.stream("text/plain", big)
    "/lines" -> http.stream("text/plain", lines)
    "/quiet" -> http.events(quiet)
    _ -> http.text("ok")
  }
}

fn main() -> ! {
  let free = net.listen(0) ?? panic("no port is free")
  let port = free.port
  free.close_listener()
  // Downloads may have every place here, as if they were no streams.
  let how = os.args().first() ?? ""
  let share: Int? = if how == "some" { none } else { 0 }
  // "no end": who waits for its next request may wait for ever.
  let idle = if how == "no end" { 0 } else { 75 }
  http.set_limits(http.Limits(connections: 20, streams: share, idle: idle))
  print(port)
  http.serve(port, route)
}
"#;

fn program() -> &'static PathBuf {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("binx-full-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("server.bx"), SERVER).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["build", "server.bx", "-o", "server"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        dir.join("server")
    })
}

struct Server {
    child: Child,
    port: u16,
}

impl Server {
    /// On a port that was free a moment ago. When another test's server took it in between,
    /// this one ends, and would leave us with the other's: then again.
    fn start(streams: &str) -> Server {
        for _ in 0..10 {
            let mut s = Server::once(streams);
            if s.child.try_wait().unwrap().is_none() {
                return s;
            }
        }
        panic!("no server of our own after ten tries");
    }

    fn once(streams: &str) -> Server {
        let mut child = Command::new(program())
            .arg(streams)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = Vec::new();
        let out = child.stdout.as_mut().unwrap();
        let mut b = [0];
        while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
            line.push(b[0]);
        }
        let port = String::from_utf8(line).unwrap().trim().parse().unwrap();
        let mut s = Server { child, port };
        let end = Instant::now() + Duration::from_secs(20);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < end, "it doesn't listen");
            if s.child.try_wait().unwrap().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(200)); // that one has left
        s
    }

    /// As many downloads as there are places. All of them began.
    fn full(&self) -> Vec<TcpStream> {
        self.full_with(None)
    }

    /// The same, where the client's system holds at most `room` bytes for each. By itself
    /// it may hold some MB, and then the server sees nothing move while half of them leave.
    fn full_with(&self, room: Option<i32>) -> Vec<TcpStream> {
        let all: Vec<_> = (0..PLACES)
            .map(|_| {
                let mut c = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
                if let Some(bytes) = room {
                    hold_at_most(&c, bytes);
                }
                write!(c, "GET /big HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
                c
            })
            .collect();
        for mut c in &all {
            c.set_read_timeout(Some(secs(10))).unwrap();
            let mut b = [0; 12];
            c.read_exact(&mut b).unwrap();
            assert!(b.ends_with(b"200"), "{b:?}");
        }
        all
    }

    fn ask(&self, path: &str) -> TcpStream {
        ask(self.port, path)
    }

    /// How long an honest visitor waits for a page, `most` at most.
    fn honest(&self, most: Duration) -> Option<Duration> {
        let start = Instant::now();
        let mut c = self.ask("/");
        c.set_read_timeout(Some(most)).unwrap();
        let mut b = [0; 200];
        match c.read(&mut b) {
            Ok(n) if b[..n].starts_with(b"HTTP/1.1 200") => Some(start.elapsed()),
            _ => None,
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ask(port: u16, path: &str) -> TcpStream {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(c, "GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    c
}

fn hold_at_most(c: &TcpStream, bytes: i32) {
    extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, size: u32) -> i32;
    }
    let (level, name) = if cfg!(target_os = "macos") {
        (0xffff, 0x1002)
    } else {
        (1, 8)
    };
    let fd = std::os::fd::AsRawFd::as_raw_fd(c);
    assert_eq!(unsafe { setsockopt(fd, level, name, &bytes, 4) }, 0); // SO_RCVBUF
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Calls `each` for every connection, again and again, until the flag falls.
fn keep_on(
    mut all: Vec<TcpStream>,
    pause: Duration,
    each: impl Fn(&mut TcpStream) + Send + 'static,
) -> (Arc<AtomicBool>, thread::JoinHandle<Vec<TcpStream>>) {
    let on = Arc::new(AtomicBool::new(true));
    let going = on.clone();
    let t = thread::spawn(move || {
        while going.load(Ordering::SeqCst) {
            for c in &mut all {
                each(c);
            }
            thread::sleep(pause);
        }
        all
    });
    (on, t)
}

/// Some hundred bytes a second, a little more than `slowest` asks.
#[test]
fn a_trickle_gives_way() {
    let s = Server::start("all");
    let all = s.full();
    let (on, t) = keep_on(all, secs(1), |c| {
        let _ = c.read(&mut [0; 700]);
    });
    thread::sleep(secs(1));
    let waited = s.honest(secs(40));
    on.store(false, Ordering::SeqCst);
    t.join().unwrap();
    assert!(waited.is_some(), "nobody gave way in 40 seconds");
}

/// Never there for ten seconds, so never slow.
#[test]
fn who_hangs_up_and_comes_back_gives_way() {
    let s = Server::start("all");
    let port = s.port;
    let all = s.full();
    let (on, t) = keep_on(all, secs(9), move |c| *c = ask(port, "/big"));
    thread::sleep(secs(1));
    let waited = s.honest(secs(8));
    on.store(false, Ordering::SeqCst);
    assert!(waited.is_some(), "nobody gave way in 8 seconds");
    t.join().unwrap();
}

/// 20 MB at once, and then nothing: on average it's fast for most of an hour.
#[test]
fn a_fast_beginning_does_not_pay_for_standing_still() {
    let s = Server::start("all");
    let mut all = s.full();
    let mut b = vec![0; 1 << 20];
    for c in &mut all {
        let mut got = 0;
        while got < 20 << 20 {
            got += c.read(&mut b).unwrap();
        }
    }
    assert!(
        s.honest(secs(40)).is_some(),
        "nobody gave way in 40 seconds"
    );
}

/// Each asked for one page, and keeps its connection for the next one.
#[test]
fn who_waits_between_two_requests_gives_way() {
    let s = Server::start("all");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = s.ask("/");
            assert!(c.read(&mut [0; 200]).unwrap() > 0);
            c
        })
        .collect();
    let waited = s.honest(secs(10)).expect("nobody gave way in 10 seconds");
    assert!(waited < secs(5), "{waited:?}");
    drop(all);
}

/// The same where that wait has no limit (`idle: 0`): it kept every place for ever.
#[test]
fn who_waits_without_a_limit_gives_way_too() {
    let s = Server::start("no end");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = s.ask("/");
            assert!(c.read(&mut [0; 200]).unwrap() > 0);
            c
        })
        .collect();
    let waited = s.honest(secs(10)).expect("nobody gave way in 10 seconds");
    assert!(waited < secs(5), "{waited:?}");
    drop(all);
}

/// A letter of a request's head every two seconds: each one began the five seconds anew.
#[test]
fn a_head_letter_by_letter_gives_way() {
    let s = Server::start("all");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            write!(c, "GET / HTTP/1.1\r\nX: ").unwrap();
            c
        })
        .collect();
    let (on, t) = keep_on(all, secs(2), |c| {
        let _ = c.write(b"a");
    });
    let waited = s.honest(secs(20));
    on.store(false, Ordering::SeqCst);
    t.join().unwrap();
    assert!(waited.is_some(), "nobody gave way in 20 seconds");
}

/// An upload is announced, and not one byte of it comes.
#[test]
fn an_upload_that_never_begins_gives_way() {
    let s = Server::start("all");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            let head = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5000\r\n\r\n";
            c.write_all(head.as_bytes()).unwrap();
            c
        })
        .collect();
    let waited = s.honest(secs(20));
    assert!(waited.is_some(), "nobody gave way in 20 seconds");
    drop(all);
}

/// Asked to stop, a server whose places are all taken didn't hear it until one came free.
#[test]
fn a_full_server_stops_when_asked() {
    let mut s = Server::start("all");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = s.ask("/");
            assert!(c.read(&mut [0; 200]).unwrap() > 0);
            c
        })
        .collect();
    thread::sleep(Duration::from_millis(300));
    let pid = s.child.id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap()
        .success());
    let end = Instant::now() + secs(10);
    while s.child.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < end,
            "still there 10 seconds after it was asked to stop"
        );
        thread::sleep(Duration::from_millis(20));
    }
    drop(all);
}

/// A system may tell the other side that there's room again only after half a megabyte has
/// left it. So an honest client moves in steps, seconds apart, and GitHub's Mac sent such
/// ones away.
#[test]
fn downloads_in_large_steps_stay() {
    let s = Server::start("all");
    let all = s.full_with(Some(1 << 20));
    let lost = Arc::new(Mutex::new(Vec::new()));
    let (says, start) = (lost.clone(), Instant::now());
    let (on, t) = keep_on(all, secs(3), move |c| {
        let (mut got, mut b) = (0, vec![0; 1 << 18]);
        while got < 1 << 20 {
            match c.read(&mut b) {
                Ok(n) if n > 0 => got += n,
                end => {
                    says.lock()
                        .unwrap()
                        .push(format!("{end:?} after {:?}", start.elapsed()));
                    return;
                }
            }
        }
    });
    thread::sleep(secs(1));
    let waited = s.honest(secs(14));
    on.store(false, Ordering::SeqCst);
    t.join().unwrap();
    let lost = lost.lock().unwrap();
    assert!(
        waited.is_none() && lost.is_empty(),
        "one was cut off: {waited:?}, {:?}",
        lost.first()
    );
}

/// Who gave way has the beginning of its file, and never one with a hole in it, also when
/// the program goes on writing. (HTTP/1.0: what comes is the file, without chunks.)
#[test]
fn nothing_comes_after_what_was_not_sent() {
    let s = Server::start("all");
    let all: Vec<_> = (0..PLACES)
        .map(|_| {
            let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            write!(c, "GET /lines HTTP/1.0\r\nHost: a\r\n\r\n").unwrap();
            c.set_read_timeout(Some(secs(20))).unwrap();
            c.read_exact(&mut [0; 12]).unwrap();
            c
        })
        .collect();
    assert!(s.honest(secs(20)).is_some(), "nobody gave way");
    let whole: String = (0..2_560)
        .map(|i| format!("{}\n", 1_000_000 + i).repeat(1_024))
        .collect();
    let mut cut = 0;
    for mut c in all {
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got); // a reset is an end too
        let at = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let file = &got[at..];
        assert!(
            whole.as_bytes().starts_with(file),
            "a hole in {} bytes",
            file.len()
        );
        cut += usize::from(file.len() < whole.len());
    }
    assert!(cut > 0, "nobody was cut off");
}

/// They look like honest visitors, so they have a share of the places: three quarters.
#[test]
fn live_events_leave_places_for_short_requests() {
    let s = Server::start("some");
    let mut codes = Vec::new();
    let mut all = Vec::new();
    for _ in 0..PLACES - 1 {
        let mut c = s.ask("/quiet");
        let mut b = [0; 12];
        c.read_exact(&mut b).unwrap();
        codes.push(String::from_utf8_lossy(&b[9..]).into_owned());
        all.push(c);
    }
    assert_eq!(
        codes.iter().filter(|c| *c == "200").count(),
        15,
        "{codes:?}"
    );
    assert_eq!(codes.iter().filter(|c| *c == "503").count(), 4, "{codes:?}");
    assert!(s.honest(secs(10)).is_some_and(|w| w < secs(3)));
    // Whoever leaves makes room for another.
    all.clear();
    thread::sleep(secs(1));
    let mut b = [0; 12];
    s.ask("/quiet").read_exact(&mut b).unwrap();
    assert!(b.ends_with(b"200"));
}

/// Downloads that move keep their places, also when somebody waits at the door.
#[test]
fn honest_downloads_stay() {
    let s = Server::start("all");
    let all = s.full();
    for c in &all {
        c.set_read_timeout(Some(secs(5))).unwrap();
    }
    let lost = Arc::new(Mutex::new(Vec::new()));
    let (says, start) = (lost.clone(), Instant::now());
    let (on, t) = keep_on(all, Duration::from_millis(50), move |c| {
        let got = c.read(&mut [0; 65_536]);
        if !matches!(got, Ok(n) if n > 0) {
            says.lock()
                .unwrap()
                .push(format!("{got:?} after {:?}", start.elapsed()));
        }
    });
    thread::sleep(secs(1));
    let waited = s.honest(secs(25));
    on.store(false, Ordering::SeqCst);
    t.join().unwrap();
    let lost = lost.lock().unwrap();
    assert!(
        waited.is_none() && lost.is_empty(),
        "one was cut off: {waited:?}, {:?}",
        lost.first()
    );
}

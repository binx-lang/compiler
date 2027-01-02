//! `binx guard`: a program that watches another one from outside, since a
//! frozen program can't say that it's frozen.
//!
//! The guard starts the program with a pipe (its number is in BINX_GUARD).
//! The program's runtime writes "+" when it starts, "." every second while
//! its scheduler moves, and "!<text>\n" when a landmark is late
//! (runtime/sched.c, guard_say). No beat for too long: it's frozen.

use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::{fail, mistyped, watch};

/// How often the guard looks at everything that isn't news from the pipe:
/// whether the program ended, and whether it was asked to stop itself.
const LOOK: Duration = Duration::from_millis(100);
/// A program that lived this long before ending starts again at once.
const LIVED: Duration = Duration::from_secs(60);
/// How long the `--tell` command may take.
const TELL_LIMIT: Duration = Duration::from_secs(60);

struct Options {
    within: Duration,
    tell: Option<String>,
    restart: bool,
    program: String,
    args: Vec<String>,
}

fn parse(args: &[String]) -> Options {
    let mut o = Options {
        within: Duration::from_secs(30),
        tell: None,
        restart: false,
        program: String::new(),
        args: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--within" => {
                let s = it
                    .next()
                    .unwrap_or_else(|| mistyped("--within needs a number of seconds"));
                match s.parse::<u64>() {
                    Ok(n) if n >= 2 => o.within = Duration::from_secs(n),
                    _ => mistyped(format!(
                        "--within {s}: expected a whole number of seconds, 2 or more \
                         (the program gives a sign of life every second)"
                    )),
                }
            }
            "--tell" => {
                let t = it.next().unwrap_or_else(|| {
                    mistyped("--tell needs a program to run, like --tell ./alert.sh")
                });
                o.tell = Some(t.clone());
            }
            "--restart" => o.restart = true,
            x if x.starts_with('-') && x != "--" => mistyped(format!(
                "binx guard: unknown option `{x}` (the program's own options go after its name)"
            )),
            x => {
                let first = if x == "--" {
                    it.next().cloned()
                } else {
                    Some(x.to_string())
                };
                o.program = first.unwrap_or_default();
                o.args = it.cloned().collect();
                break;
            }
        }
    }
    if o.program.is_empty() {
        mistyped("binx guard needs a program to watch, like `binx guard ./app`");
    }
    if o.program.ends_with(".bx") {
        mistyped(format!(
            "binx guard watches a built program: `binx build {} -o app`, then `binx guard ./app`",
            o.program
        ));
    }
    o
}

/// Says it on the standard error output, and to `--tell`'s program: that one
/// gets the message as its only argument (no shell reads it).
fn cry(o: &Options, text: &str) {
    eprintln!("binx guard: {text}");
    let Some(tell) = o.tell.clone() else { return };
    let text = text.to_string();
    let t = thread::spawn(move || {
        let mut child = match Command::new(&tell).arg(&text).spawn() {
            Ok(c) => c,
            Err(e) => return eprintln!("binx guard: cannot run {tell}: {e}"),
        };
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(st)) if st.success() => return,
                Ok(Some(st)) => return eprintln!("binx guard: {tell} failed ({st})"),
                _ if start.elapsed() > TELL_LIMIT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return eprintln!(
                        "binx guard: {tell} was still running after {}, so it was stopped",
                        spoken(TELL_LIMIT)
                    );
                }
                _ => thread::sleep(LOOK),
            }
        }
    });
    TELLING.lock().unwrap().push(t);
}

/// The `--tell` programs still running: the guard waits for them.
static TELLING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Ends the guard, once everyone has been told.
fn leave(code: i32) -> ! {
    for t in std::mem::take(&mut *TELLING.lock().unwrap()) {
        let _ = t.join();
    }
    std::process::exit(code)
}

/// "12 s", "3 min", "2 h 5 min": as std/process.bx says it.
fn spoken(d: Duration) -> String {
    let s = d.as_secs();
    let min = s / 60;
    match (s, min) {
        (0..=119, _) => format!("{s} s"),
        (_, 0..=59) => format!("{min} min"),
        _ if min % 60 == 0 => format!("{} h", min / 60),
        _ => format!("{} h {} min", min / 60, min % 60),
    }
}

extern "C" {
    fn pipe(fds: *mut i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

const F_SETFD: i32 = 2;
const FD_CLOEXEC: i32 = 1;

enum News {
    Beat,
    Late(String),
}

/// Starts the program: it, and what it says on its pipe.
fn start(o: &Options) -> std::io::Result<(Child, Receiver<News>)> {
    let mut fds = [0i32; 2];
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // Both ends close by themselves; the program must not get the reading one.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    unsafe { fcntl(fds[0], F_SETFD, FD_CLOEXEC) };
    let child = Command::new(&o.program)
        .args(&o.args)
        .env("BINX_GUARD", fds[1].to_string())
        .spawn()?;
    drop(write);

    let (tx, rx) = channel();
    let mut pipe = std::fs::File::from(read);
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut line: Option<Vec<u8>> = None;
        while let Ok(n @ 1..) = pipe.read(&mut buf) {
            for &b in &buf[..n] {
                let news = match (&mut line, b) {
                    (Some(l), b'\n') => {
                        let text = String::from_utf8_lossy(l).to_string();
                        line = None;
                        News::Late(text)
                    }
                    (Some(l), _) => {
                        l.push(b);
                        continue;
                    }
                    (None, b'!') => {
                        line = Some(Vec::new());
                        continue;
                    }
                    (None, _) => News::Beat,
                };
                if tx.send(news).is_err() {
                    return;
                }
            }
        }
    });
    Ok((child, rx))
}

/// How one run of the program ended.
enum End {
    Exited(ExitStatus),
    /// Frozen, and stopped to start it again (`--restart`).
    Frozen,
    /// The guard itself was asked to stop.
    Asked,
}

/// How long the guard reads on after the program's end, if something the
/// program started keeps the pipe open.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// A warning the program sent (it has printed it itself).
fn pass_on(o: &Options, name: &str, text: &str) {
    let text = text.strip_prefix("warning: ").unwrap_or(text);
    cry(o, &format!("{name}: {text}"));
}

/// The program has ended: what it said just before is still in the pipe, and
/// matters most (a trap that stops the program says so, then stops it).
fn last_words(o: &Options, name: &str, news: &Receiver<News>) {
    let end = Instant::now() + LAST_WORDS;
    while let Ok(n) = news.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if let News::Late(text) = n {
            pass_on(o, name, &text);
        }
    }
}

/// Follows one run until it ends.
fn follow(o: &Options, name: &str, child: &mut Child, news: &Receiver<News>) -> End {
    let mut last = Instant::now();
    let mut heard = false; // it gives signs of life at all
    let mut told = false; // told as frozen (or as one that gives no signs)
    loop {
        match news.recv_timeout(LOOK) {
            Ok(News::Beat) => {
                if told && heard {
                    cry(
                        o,
                        &format!("{name} responds again, after {}", spoken(last.elapsed())),
                    );
                }
                (last, heard, told) = (Instant::now(), true, false);
            }
            Ok(News::Late(text)) => pass_on(o, name, &text),
            Err(RecvTimeoutError::Timeout) => {}
            // The pipe closed: it has ended, or is about to.
            Err(RecvTimeoutError::Disconnected) => thread::sleep(LOOK),
        }
        if let Ok(Some(status)) = child.try_wait() {
            last_words(o, name, news);
            return End::Exited(status);
        }
        if watch::asked_to_stop() {
            watch::stop(child);
            last_words(o, name, news);
            return End::Asked;
        }
        if told || last.elapsed() < o.within {
            continue;
        }
        told = true;
        if !heard {
            eprintln!(
                "binx guard: {name} gives no signs of life (not a BinX program, or built by an \
                 older BinX): watching only for its end"
            );
            continue;
        }
        cry(
            o,
            &format!(
                "{name} is frozen: no sign of life for {}",
                spoken(last.elapsed())
            ),
        );
        if o.restart {
            watch::stop(child);
            last_words(o, name, news);
            return End::Frozen;
        }
    }
}

/// `binx guard [--within <seconds>] [--tell <program>] [--restart] <program> [args...]`
pub fn guard_cmd(args: &[String]) {
    let o = parse(args);
    let name = Path::new(&o.program)
        .file_name()
        .map_or(o.program.clone(), |n| n.to_string_lossy().to_string());
    watch::listen_for_stop();
    let mut pause = Duration::from_secs(1);
    loop {
        let (mut child, news) =
            start(&o).unwrap_or_else(|e| fail(format!("cannot run {}: {e}", o.program)));
        let began = Instant::now();
        let code = match follow(&o, &name, &mut child, &news) {
            End::Asked => leave(0),
            End::Frozen => None,
            End::Exited(st) if st.success() => leave(0),
            End::Exited(st) => {
                cry(&o, &format!("{name} ended by itself ({st})"));
                // (Stopped by a signal: 128 and its number, as a shell says it.)
                let signal = std::os::unix::process::ExitStatusExt::signal(&st);
                Some(st.code().unwrap_or(signal.map_or(1, |s| 128 + s)))
            }
        };
        if !o.restart {
            leave(code.unwrap_or(1));
        }
        if began.elapsed() > LIVED {
            pause = Duration::from_secs(1);
        }
        eprintln!("binx guard: starting {name} again in {}", spoken(pause));
        let wait = Instant::now();
        while wait.elapsed() < pause {
            if watch::asked_to_stop() {
                leave(0);
            }
            thread::sleep(LOOK);
        }
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

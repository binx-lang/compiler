//! `binx top`: the processes of a running BinX program, refreshed every
//! second, like `htop` for one program.
//!
//! A program that has run for a moment (0.15 s; one in a sandbox at once)
//! listens on a socket in /tmp/binx-<user id>/, named after its pid, that
//! only its user can open (runtime/sched.c, "binx top"). Each connection
//! asks for `top` or `all` (a line for every process, not only the biggest),
//! and gets one snapshot as text: `key<TAB>value` lines, then one line per
//! named channel, process, function, minute of the last half hour and crash,
//! then `end`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::tags::json_str;

extern "C" {
    fn getuid() -> u32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn ioctl(fd: i32, req: u64, ...) -> i32;
}

fn dir() -> PathBuf {
    PathBuf::from(format!("/tmp/binx-{}", unsafe { getuid() }))
}

#[derive(Default)]
struct Proc {
    id: i64,
    state: String,
    mem: i64,
    func: String,
    name: String,
}

#[derive(Default)]
struct Chan {
    name: String,
    queued: i64,
    max: i64,
    receivers: i64,
}

/// The processes that started in one function, now and at the first look of
/// the last half hour.
#[derive(Default)]
struct Func {
    name: String,
    procs: i64,
    mem: i64,
    before: Option<(i64, i64)>,
}

/// One look of the last half hour: one a minute, the oldest first.
#[derive(Default)]
struct Past {
    ago_ms: i64,
    rss: i64,
    held: i64,
    procs: i64,
    started: i64,
    crashed: i64,
    stopped: i64,
}

#[derive(Default)]
struct Crash {
    ago_ms: i64,
    times: i64,
    what: String,
    place: String,
}

/// The places of one server, or what a web server holds in memory for its
/// visitors: `what` is web, net, uploads or answers.
#[derive(Default)]
struct Places {
    what: String,
    port: i64,
    now: i64,
    most: i64,
    highest: i64,
    refused: i64,
}

/// The answers of the last `ms`: half took at most `p50` nanoseconds, 95 of 100 at
/// most `p95`, and so on.
#[derive(Default)]
struct Answers {
    ms: i64,
    count: i64,
    p50: i64,
    p95: i64,
    p99: i64,
    slowest: i64,
}

/// A server that processes wait for now, and the one that waits longest.
#[derive(Default)]
struct Outside {
    server: String,
    waiting: i64,
    longest_ms: i64,
    id: i64,
    func: String,
}

#[derive(Default)]
struct Snapshot {
    program: String,
    pid: i32,
    uptime_ms: i64,
    workers: i64,
    rss: i64,
    started: i64,
    crashed: i64,
    stopped: i64,
    /// All processes, and what they hold; `procs` may have only the biggest.
    count: i64,
    held: i64,
    states: Vec<(String, i64)>,
    procs: Vec<Proc>,
    chans: Vec<Chan>,
    funcs: Vec<Func>,
    past: Vec<Past>,
    crashes: Vec<Crash>,
    places: Vec<Places>,
    /// The process that was asked for, and the functions it's in: the one that
    /// waits first, the one it started in last.
    one: Option<Proc>,
    stack: Vec<String>,
    /// The server that it waits for, and for how many milliseconds.
    at: Option<(String, i64)>,
    /// The servers that processes wait for.
    outside: Vec<Outside>,
    /// How long web servers took for their answers.
    answers: Vec<Answers>,
}

const VERSION: &str = "binx-top 2";

/// The fields of a line for one process.
fn process(f: &[&str]) -> Proc {
    let num = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let word = |i: usize| f.get(i).unwrap_or(&"").to_string();
    Proc {
        id: num(1),
        state: word(2),
        mem: num(3),
        func: word(4),
        name: word(5),
    }
}

fn parse(text: &str) -> Option<Snapshot> {
    let mut lines = text.lines();
    if lines.next()? != VERSION {
        return None;
    }
    let mut s = Snapshot::default();
    let mut ended = false;
    let mut before: HashMap<String, (i64, i64)> = HashMap::new();
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        let num = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let word = |i: usize| f.get(i).unwrap_or(&"").to_string();
        match f[0] {
            "program" => s.program = f.get(1).unwrap_or(&"").to_string(),
            "pid" => s.pid = num(1) as i32,
            "uptime_ms" => s.uptime_ms = num(1),
            "workers" => s.workers = num(1),
            "rss" => s.rss = num(1),
            "chan" => s.chans.push(Chan {
                name: f.get(1).unwrap_or(&"").to_string(),
                queued: num(2),
                max: num(3),
                receivers: num(4),
            }),
            "proc" => s.procs.push(process(&f)),
            "one" => s.one = Some(process(&f[1..])),
            "in" => s.stack.push(word(1)),
            "at" => s.at = Some((word(1), num(2))),
            "out" => s.outside.push(Outside {
                server: word(1),
                waiting: num(2),
                longest_ms: num(3),
                id: num(4),
                func: word(5),
            }),
            "counts" => (s.started, s.crashed, s.stopped) = (num(1), num(2), num(3)),
            "all" => (s.count, s.held) = (num(1), num(2)),
            "state" => s.states.push((word(1), num(2))),
            "fn" => s.funcs.push(Func {
                name: word(1),
                procs: num(2),
                mem: num(3),
                before: None,
            }),
            "past" => s.past.push(Past {
                ago_ms: num(1),
                rss: num(2),
                held: num(3),
                procs: num(4),
                started: num(5),
                crashed: num(6),
                stopped: num(7),
            }),
            "fnpast" => {
                before.insert(word(1), (num(2), num(3)));
            }
            "crash" => s.crashes.push(Crash {
                ago_ms: num(1),
                times: num(2),
                what: word(3),
                place: word(4),
            }),
            "door" => s.places.push(Places {
                what: word(1),
                port: num(2),
                now: num(3),
                most: num(4),
                highest: num(5),
                refused: num(6),
            }),
            "answers" => s.answers.push(Answers {
                ms: num(1),
                count: num(2),
                p50: num(3),
                p95: num(4),
                p99: num(5),
                slowest: num(6),
            }),
            "end" => ended = true,
            _ => {}
        }
    }
    for f in &mut s.funcs {
        f.before = before.get(&f.name).copied();
    }
    s.outside.sort_by_key(|o| -o.longest_ms);
    // The last one first.
    s.crashes.sort_by_key(|c| c.ago_ms);
    ended.then_some(s)
}

/// The most that is read of what a program says about itself: some ten
/// million processes.
const MOST: u64 = 1 << 30;

/// What to ask a program for.
#[derive(Clone, Copy)]
enum Ask {
    Biggest,
    All,
    One(i64),
}

fn fetch(pid: i32, ask: Ask) -> Option<Snapshot> {
    let mut c = UnixStream::connect(dir().join(format!("{pid}.sock"))).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let ask = match ask {
        Ask::Biggest => "top\n".to_string(),
        Ask::All => "all\n".to_string(),
        Ask::One(id) => format!("one {id}\n"),
    };
    c.write_all(ask.as_bytes()).ok()?;
    let mut text = Vec::new();
    c.take(MOST).read_to_end(&mut text).ok()?;
    parse(&harmless(&text))
}

/// What a program says goes to a terminal: only text, no commands for it
/// (colors, the window's title, moving the cursor). The program could be one
/// that somebody broke into.
fn harmless(text: &[u8]) -> String {
    let odd = |c: char| c.is_control() && c != '\n' && c != '\t';
    String::from_utf8_lossy(text).replace(odd, "?")
}

/// `fetch`, for a program that may have started just now.
fn fetch_patiently(pid: i32) -> Option<Snapshot> {
    let from = std::time::Instant::now();
    for _ in 0..10 {
        if let Some(s) = fetch(pid, Ask::Biggest) {
            return Some(s);
        }
        // (A program gives a viewer that never reads ten seconds: whoever comes after
        // that one waits longer than that.)
        if !alive(pid) || from.elapsed() > Duration::from_secs(12) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn alive(pid: i32) -> bool {
    unsafe { kill(pid, 0) == 0 }
}

/// The programs that can be watched now. Sockets left by programs that
/// ended without removing theirs (killed, crashed) are removed.
fn programs() -> Vec<i32> {
    let mut pids = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir()) else {
        return pids;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(pid) = name
            .strip_suffix(".sock")
            .and_then(|p| p.parse::<i32>().ok())
        else {
            continue;
        };
        if alive(pid) {
            pids.push(pid);
        } else {
            let _ = std::fs::remove_file(e.path());
        }
    }
    pids.sort();
    pids
}

fn size(b: i64) -> String {
    let b = b.max(0) as f64;
    if b < 1024.0 {
        format!("{b} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1048576.0)
    } else {
        format!("{:.2} GB", b / 1073741824.0)
    }
}

fn uptime(ms: i64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{}h {}m", s / 3600, s / 60 % 60)
    }
}

/// The time of an answer, which is known to an eighth: "850 ns", "12 µs", "4.2 ms".
fn quick(ns: i64) -> String {
    let short = |n: f64, unit: &str| {
        if n < 10.0 {
            format!("{n:.1} {unit}")
        } else {
            format!("{n:.0} {unit}")
        }
    };
    match ns {
        ..1000 => format!("{ns} ns"),
        1000..1_000_000 => short(ns as f64 / 1e3, "µs"),
        1_000_000..1_000_000_000 => short(ns as f64 / 1e6, "ms"),
        _ => wait(ns / 1_000_000),
    }
}

/// A wait: 850 is "850 ms", 4200 is "4.2 s".
fn wait(ms: i64) -> String {
    match ms {
        ..1000 => format!("{ms} ms"),
        1000..60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        _ => uptime(ms),
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

/// The terminal's height in lines, or 24.
fn rows() -> usize {
    #[cfg(target_os = "macos")]
    const TIOCGWINSZ: u64 = 0x40087468;
    #[cfg(not(target_os = "macos"))]
    const TIOCGWINSZ: u64 = 0x5413;
    let mut ws = [0u16; 4];
    let ok = unsafe { ioctl(1, TIOCGWINSZ, ws.as_mut_ptr()) } == 0 && ws[0] > 0;
    if ok {
        ws[0] as usize
    } else {
        24
    }
}

/// A time that passed: "just now", "42s ago", "3m 5s ago".
fn ago(ms: i64) -> String {
    if ms < 1000 {
        "just now".to_string()
    } else {
        format!("{} ago", uptime(ms))
    }
}

/// 1234567 is "1,234,567".
fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// How much a size grew: "+1.5 MB", "-256 B", "same".
fn grown(from: i64, to: i64) -> String {
    match to - from {
        0 => "same".to_string(),
        n if n > 0 => format!("+{}", size(n)),
        n => format!("-{}", size(-n)),
    }
}

/// The same for a number of things.
fn more(from: i64, to: i64) -> String {
    match to - from {
        0 => "same".to_string(),
        n if n > 0 => format!("+{}", thousands(n)),
        n => thousands(n),
    }
}

/// How many functions, crashes and servers are shown.
struct Room {
    funcs: usize,
    crashes: usize,
    servers: usize,
}

/// One line of the places: it says so when there's little room left.
fn places(p: &Places) -> String {
    let servers = p.what == "web" || p.what == "net";
    let what = match p.what.as_str() {
        "uploads" => "uploads in memory".to_string(),
        "answers" => "answers on their way".to_string(),
        kind => {
            let kind = if kind == "web" {
                "web server"
            } else {
                "server"
            };
            match p.port {
                0 => kind.to_string(),
                port => format!("{kind}, port {port}"),
            }
        }
    };
    let number = |n: i64| if servers { thousands(n) } else { size(n) };
    let mut out = format!(
        "{what:<24}  {:>10}  {:>10}",
        number(p.now),
        if p.most > 0 {
            number(p.most)
        } else {
            "any".to_string()
        }
    );
    if servers {
        out += &format!(
            "  {:>10}  {:>11}",
            thousands(p.highest),
            thousands(p.refused)
        );
    }
    if p.most > 0 && p.now >= p.most {
        out += "  FULL";
    } else if p.most > 0 && p.now as i128 * 5 >= p.most as i128 * 4 {
        out += "  NEARLY FULL";
    }
    out + "\n"
}

/// Everything above the list of processes.
fn summary(s: &Snapshot, room: &Room) -> String {
    let mut out = format!(
        "{} (pid {})   up {}   {} threads\n",
        s.program,
        s.pid,
        uptime(s.uptime_ms),
        s.workers
    );
    let states: Vec<String> = s
        .states
        .iter()
        .map(|(k, n)| format!("{} {k}", thousands(*n)))
        .collect();
    out += &format!(
        "{} {}: {}\n",
        thousands(s.count),
        if s.count == 1 { "process" } else { "processes" },
        if states.is_empty() {
            "-".to_string()
        } else {
            states.join(", ")
        }
    );
    out += &format!(
        "memory: {} held by processes, {} used by the program in all\n",
        size(s.held),
        size(s.rss)
    );

    // The first look is made when the program opens to binx top: what
    // changed since says something once a minute has passed.
    let first = s.past.first().filter(|p| p.ago_ms >= 60_000);
    if let Some(p) = first {
        out += &format!(
            "\n{:<24}  {:>12}  {:>12}  {:>12}\n",
            match p.ago_ms / 60_000 {
                1 => "LAST MINUTE".to_string(),
                n => format!("LAST {n} MINUTES"),
            },
            "THEN",
            "NOW",
            "CHANGE"
        );
        for (what, then, now) in [
            ("memory in all", p.rss, s.rss),
            ("held by processes", p.held, s.held),
        ] {
            out += &format!(
                "{what:<24}  {:>12}  {:>12}  {:>12}\n",
                size(then),
                size(now),
                grown(then, now)
            );
        }
        for (what, then, now) in [
            ("processes", p.procs, s.count),
            ("started", p.started, s.started),
            ("crashed", p.crashed, s.crashed),
            ("stopped", p.stopped, s.stopped),
        ] {
            out += &format!(
                "{what:<24}  {:>12}  {:>12}  {:>12}\n",
                thousands(then),
                thousands(now),
                more(then, now)
            );
        }
    }

    if !s.crashes.is_empty() {
        out += &format!(
            "\n{:<34}  {:>7}  {:<14}  {}\n",
            "CRASHED", "TIMES", "LAST", "WHERE"
        );
        for c in s.crashes.iter().take(room.crashes) {
            out += &format!(
                "{:<34}  {:>7}  {:<14}  {}\n",
                clip(&c.what, 34),
                thousands(c.times),
                ago(c.ago_ms),
                c.place
            );
        }
        if s.crashes.len() > room.crashes {
            out += &format!(
                "   ... and {} more (`--once` shows them)\n",
                s.crashes.len() - room.crashes
            );
        }
    }

    if !s.places.is_empty() {
        out += &format!(
            "\n{:<24}  {:>10}  {:>10}  {:>10}  {:>11}\n",
            "PLACES", "IN USE", "MOST", "HIGHEST", "TURNED AWAY"
        );
        for p in &s.places {
            out += &places(p);
        }
    }

    if !s.answers.is_empty() {
        out += &format!(
            "\n{:<24}  {:>10}  {:>10}  {:>10}  {:>10}  {:>10}\n",
            "ANSWERS", "HOW MANY", "HALF IN", "95% IN", "99% IN", "SLOWEST"
        );
        for a in &s.answers {
            let when = if a.ms >= s.uptime_ms {
                "since the start".to_string()
            } else if a.ms < 120_000 {
                "last minute".to_string()
            } else {
                format!("last {} minutes", a.ms / 60_000)
            };
            out += &format!(
                "{when:<24}  {:>10}  {:>10}  {:>10}  {:>10}  {:>10}\n",
                thousands(a.count),
                quick(a.p50),
                quick(a.p95),
                quick(a.p99),
                quick(a.slowest)
            );
        }
    }

    if !s.outside.is_empty() {
        out += &format!(
            "\n{:<34}  {:>10}  {:>10}  {}\n",
            "WAITING FOR A SERVER", "PROCESSES", "LONGEST", "BY PROCESS"
        );
        let shown = s.outside.len().min(room.servers);
        for o in &s.outside[..shown] {
            out += &format!(
                "{:<34}  {:>10}  {:>10}  {} ({})\n",
                clip(&o.server, 34),
                thousands(o.waiting),
                wait(o.longest_ms),
                o.id,
                clip(&o.func, 24)
            );
        }
        if s.outside.len() > shown {
            out += &format!(
                "   ... and {} more (`--once` shows them)\n",
                s.outside.len() - shown
            );
        }
    }

    // With one function there's nothing to compare.
    if s.funcs.len() > 1 {
        out += &format!(
            "\n{:<34}  {:>10}  {:>10}  {:>12}\n",
            "STARTED IN", "PROCESSES", "MEMORY", "CHANGE"
        );
        for f in s.funcs.iter().take(room.funcs) {
            out += &format!(
                "{:<34}  {:>10}  {:>10}  {:>12}\n",
                clip(&f.name, 34),
                thousands(f.procs),
                size(f.mem),
                match (first, f.before) {
                    (Some(_), Some((_, m))) => grown(m, f.mem),
                    _ => "-".to_string(),
                }
            );
        }
        if s.funcs.len() > room.funcs {
            out += &format!("   ... and {} more\n", s.funcs.len() - room.funcs);
        }
    }

    if !s.chans.is_empty() {
        out += &format!(
            "\n{:<24}  {:>16}  {:>8}  {}\n",
            "NAMED CHANNEL", "WAITING MESSAGES", "LIMIT", "RECEIVERS WAITING"
        );
        let mut chans: Vec<&Chan> = s.chans.iter().collect();
        chans.sort_by(|a, b| b.queued.cmp(&a.queued).then(a.name.cmp(&b.name)));
        for c in chans {
            let max = if c.max > 0 {
                c.max.to_string()
            } else {
                "none".to_string()
            };
            out += &format!(
                "{:<24}  {:>16}  {:>8}  {}\n",
                clip(&c.name, 24),
                c.queued,
                max,
                c.receivers
            );
        }
    }
    out
}

/// One process: what it does, and the functions it's in.
fn detail(s: &Snapshot, p: &Proc) -> String {
    let mut out = format!(
        "{} (pid {})   up {}   {} threads\n\nprocess {}{}\nstate:  {}\nmemory: {}\n",
        s.program,
        s.pid,
        uptime(s.uptime_ms),
        s.workers,
        p.id,
        if p.name.is_empty() {
            String::new()
        } else {
            format!(", registered as {}", p.name)
        },
        p.state,
        size(p.mem)
    );
    if s.stack.is_empty() {
        let why = if p.state == "running" {
            "it's working right now, so there's no place to show"
        } else {
            "it went on while I looked"
        };
        out += &format!("started in: {}\n({why}: look again)\n", p.func);
        return out;
    }
    out += "\nIT'S IN\n";
    for (i, f) in s.stack.iter().enumerate() {
        let note = match (&s.at, i) {
            (Some((server, ms)), 0) => format!("   (waits for {server}, {} so far)", wait(*ms)),
            _ if i + 1 == s.stack.len() => "   (started here)".to_string(),
            (None, 0) => "   (waits here)".to_string(),
            _ => String::new(),
        };
        out += &format!("{:>4}  {f}{note}\n", i + 1);
    }
    out
}

/// The processes, the most memory first: `limit` of them, or every one that
/// the program told about.
fn table(s: &Snapshot, limit: Option<usize>) -> String {
    let mut procs: Vec<&Proc> = s.procs.iter().collect();
    procs.sort_by(|a, b| b.mem.cmp(&a.mem).then(a.id.cmp(&b.id)));
    let mut out = format!(
        "\n{:>8}  {:<10}  {:>10}  {:<24}  {}\n",
        "ID", "STATE", "MEMORY", "FUNCTION", "NAME"
    );
    let shown = limit.unwrap_or(procs.len()).min(procs.len());
    for p in &procs[..shown] {
        out += &format!(
            "{:>8}  {:<10}  {:>10}  {:<24}  {}\n",
            p.id,
            p.state,
            size(p.mem),
            clip(&p.func, 24),
            p.name
        );
    }
    let left = s.count - shown as i64;
    if left > 0 && limit.is_some() {
        out += &format!(
            "   ... and {} more (the most memory first; `--all` shows every one)\n",
            thousands(left)
        );
    }
    out
}

/// The whole snapshot for another program to read: sizes in bytes, times in
/// milliseconds.
fn json(s: &Snapshot) -> String {
    let list = |items: Vec<String>| format!("[{}]", items.join(", "));
    let states: Vec<String> = s
        .states
        .iter()
        .map(|(k, n)| format!("{}: {n}", json_str(k)))
        .collect();
    let past = s.past.iter().map(|p| {
        format!(
            "{{\"ago_ms\": {}, \"memory\": {}, \"held\": {}, \"processes\": {}, \"started\": {}, \"crashed\": {}, \"stopped\": {}}}",
            p.ago_ms, p.rss, p.held, p.procs, p.started, p.crashed, p.stopped
        )
    });
    let crashes = s.crashes.iter().map(|c| {
        format!(
            "{{\"what\": {}, \"where\": {}, \"times\": {}, \"ago_ms\": {}}}",
            json_str(&c.what),
            json_str(&c.place),
            c.times,
            c.ago_ms
        )
    });
    let funcs = s.funcs.iter().map(|f| {
        let before = f.before.map_or("null".to_string(), |(n, m)| {
            format!("{{\"processes\": {n}, \"memory\": {m}}}")
        });
        format!(
            "{{\"function\": {}, \"processes\": {}, \"memory\": {}, \"before\": {before}}}",
            json_str(&f.name),
            f.procs,
            f.mem
        )
    });
    let places = s.places.iter().map(|p| {
        format!(
            "{{\"what\": {}, \"port\": {}, \"now\": {}, \"most\": {}, \"highest\": {}, \"refused\": {}}}",
            json_str(&p.what),
            p.port,
            p.now,
            p.most,
            p.highest,
            p.refused
        )
    });
    let answers = s.answers.iter().map(|a| {
        format!(
            "{{\"last_ms\": {}, \"count\": {}, \"p50_ns\": {}, \"p95_ns\": {}, \"p99_ns\": {}, \"slowest_ns\": {}}}",
            a.ms, a.count, a.p50, a.p95, a.p99, a.slowest
        )
    });
    let outside = s.outside.iter().map(|o| {
        format!(
            "{{\"server\": {}, \"processes\": {}, \"longest_ms\": {}, \"process\": {}, \"function\": {}}}",
            json_str(&o.server),
            o.waiting,
            o.longest_ms,
            o.id,
            json_str(&o.func)
        )
    });
    let chans = s.chans.iter().map(|c| {
        format!(
            "{{\"name\": {}, \"waiting\": {}, \"limit\": {}, \"receivers\": {}}}",
            json_str(&c.name),
            c.queued,
            c.max,
            c.receivers
        )
    });
    let mut procs: Vec<&Proc> = s.procs.iter().collect();
    procs.sort_by(|a, b| b.mem.cmp(&a.mem).then(a.id.cmp(&b.id)));
    let procs = procs.iter().map(|p| {
        format!(
            "{{\"id\": {}, \"state\": {}, \"memory\": {}, \"function\": {}, \"name\": {}}}",
            p.id,
            json_str(&p.state),
            p.mem,
            json_str(&p.func),
            json_str(&p.name)
        )
    });
    let one = s.one.as_ref().map_or(String::new(), |p| {
        format!(
            ",\n  \"process\": {{\"id\": {}, \"state\": {}, \"memory\": {}, \"function\": {}, \"name\": {}, \"in\": {}{}}}",
            p.id,
            json_str(&p.state),
            p.mem,
            json_str(&p.func),
            json_str(&p.name),
            list(s.stack.iter().map(|f| json_str(f)).collect()),
            s.at.as_ref().map_or(String::new(), |(server, ms)| format!(
                ", \"waits_for\": {{\"server\": {}, \"ms\": {ms}}}",
                json_str(server)
            ))
        )
    });
    format!(
        "{{\n  \"program\": {},\n  \"pid\": {},\n  \"uptime_ms\": {},\n  \"threads\": {},\n  \"memory\": {},\n  \"held\": {},\n  \"processes\": {},\n  \"started\": {},\n  \"crashed\": {},\n  \"stopped\": {},\n  \"states\": {{{}}},\n  \"past\": {},\n  \"crashes\": {},\n  \"functions\": {},\n  \"places\": {},\n  \"answers\": {},\n  \"waiting_for\": {},\n  \"channels\": {},\n  \"biggest\": {}{one}\n}}\n",
        json_str(&s.program),
        s.pid,
        s.uptime_ms,
        s.workers,
        s.rss,
        s.held,
        s.count,
        s.started,
        s.crashed,
        s.stopped,
        states.join(", "),
        list(past.collect()),
        list(crashes.collect()),
        list(funcs.collect()),
        list(places.collect()),
        list(answers.collect()),
        list(outside.collect()),
        list(chans.collect()),
        list(procs.collect())
    )
}

fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1)
}

const HELP: &str = "binx top: what a running BinX program is doing

  binx top                     the program that runs, or a list when there are several
  binx top PID                 that one
  binx top PID --process ID    one process: the functions it's in, and what it waits for

  --once    show it once, instead of again every second
  --all     every process, not only the biggest
  --json    everything as JSON, once

It only looks: it can't change the program. https://binx-lang.org/docs/cli#binx-top";

const NONE: &str = "no BinX program can be watched right now: start one with `binx run app.bx` or build it with `binx build app.bx` (without `--no-top`, or \"build\": {\"top\": false} in binx.json)";

pub fn top_cmd(args: &[String]) {
    let mut once = false;
    let mut all = false;
    let mut as_json = false;
    let mut pid = None;
    let mut one = None;
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return;
            }
            "--once" => once = true,
            "--all" => all = true,
            "--json" => as_json = true,
            "--process" => match args.next().and_then(|n| n.parse::<i64>().ok()) {
                Some(n) if n > 0 => one = Some(n),
                _ => crate::mistyped("`--process` takes a process's ID, as `binx top` shows it: `binx top 48213 --process 347`"),
            },
            _ => match a.parse::<i32>() {
                Ok(p) if pid.is_none() => pid = Some(p),
                _ => crate::mistyped(format!(
                    "`binx top` takes a program's pid, `--once`, `--all`, `--json` and `--process ID`, not `{a}`"
                )),
            },
        }
    }
    let pid = match pid {
        Some(p) => {
            if !alive(p) {
                fail(&format!("there is no program with pid {p}"));
            }
            if fetch_patiently(p).is_none() {
                fail(&format!("pid {p} can't be watched: it isn't a BinX program, it was built with another version of BinX, or without `binx top` (`--no-top`, \"top\": false in binx.json, or a critical program), or it belongs to another user"));
            }
            p
        }
        None => {
            let ps = programs();
            match ps.len() {
                0 => fail(NONE),
                1 => ps[0],
                _ => {
                    println!("{} BinX programs can be watched:", ps.len());
                    for p in &ps {
                        if let Some(s) = fetch(*p, Ask::Biggest) {
                            println!(
                                "  {:>8}  {:<20}  {} processes, {}, up {}",
                                p,
                                s.program,
                                thousands(s.count),
                                size(s.held.max(s.rss)),
                                uptime(s.uptime_ms)
                            );
                        }
                    }
                    println!("Watch one with `binx top <pid>`.");
                    return;
                }
            }
        }
    };
    let ask = match one {
        Some(id) => Ask::One(id),
        None if all => Ask::All,
        None => Ask::Biggest,
    };
    if once || as_json {
        let Some(s) = fetch(pid, ask) else { fail(NONE) };
        if let (Some(id), None) = (one, &s.one) {
            fail(&format!(
                "{} has no process {id} now: it has ended, or there never was one",
                s.program
            ));
        }
        if as_json {
            print!("{}", json(&s));
            return;
        }
        if let Some(p) = &s.one {
            print!("{}", detail(&s, p));
            return;
        }
        let room = Room {
            funcs: if all { usize::MAX } else { 10 },
            crashes: usize::MAX,
            servers: usize::MAX,
        };
        let limit = if all { None } else { Some(50) };
        print!("{}{}", summary(&s, &room), table(&s, limit));
        return;
    }
    loop {
        let Some(s) = fetch(pid, ask) else {
            println!("\nThe program (pid {pid}) has ended.");
            return;
        };
        if let Some(id) = one {
            let Some(p) = &s.one else {
                println!("\nProcess {id} has ended, or there never was one.");
                return;
            };
            print!(
                "\x1b[H\x1b[2J{}\n(refreshed every second; Ctrl-C to quit)\n",
                detail(&s, p)
            );
            let _ = std::io::stdout().flush();
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let rows = rows();
        let few = rows / 8;
        let room = Room {
            funcs: few.clamp(3, 10),
            crashes: few.clamp(2, 8),
            servers: few.clamp(2, 8),
        };
        let above = summary(&s, &room);
        // The empty line and the titles, "... more", and the last two lines.
        let left = rows.saturating_sub(above.lines().count() + 6);
        let limit = if all { None } else { Some(left.max(3)) };
        print!(
            "\x1b[H\x1b[2J{above}{}\n(refreshed every second; Ctrl-C to quit)\n",
            table(&s, limit)
        );
        let _ = std::io::stdout().flush();
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Room = Room {
        funcs: usize::MAX,
        crashes: usize::MAX,
        servers: usize::MAX,
    };

    #[test]
    fn a_program_can_t_send_commands_to_the_terminal() {
        let evil = b"binx-top 2\nprogram\t\x1b]0;title\x07shop\x1b[2J\nproc\t1\tsleeping\t256\tmain\t\xffname\r\x9b\ncrash\t5\t1\t\x1b[31mred\t\x1b[0m\nend\n";
        let s = parse(&harmless(evil)).unwrap();
        assert_eq!(s.program, "?]0;title?shop?[2J");
        assert_eq!(s.procs[0].name, "\u{fffd}name?\u{fffd}");
        for shown in [summary(&s, &ALL), table(&s, None), json(&s)] {
            assert!(
                !shown.chars().any(|c| c.is_control() && c != '\n'),
                "{shown:?}"
            );
        }
        // The same, written as a character: 0x9b is a command by itself.
        assert_eq!(harmless("\u{9b}2J".as_bytes()), "?2J");
    }

    const SHOP: &str = "binx-top 2\nprogram\tshop\npid\t42\nuptime_ms\t2400000\nworkers\t8\nrss\t6442450944\ncounts\t1234567\t3\t0\t12\nchan\tmailer\t2\t0\t1\nproc\t1\tsleeping\t2304\tmain\t\nproc\t3\treceiving\t1048576\tlistener\tears\nall\t41203\t5368709120\nstate\treceiving\t41202\nstate\tsleeping\t1\nfn\tlistener\t41202\t5368706816\nfn\tmain\t1\t2304\npast\t1800000\t209715200\t104857600\t900\t1200000\t1\t0\npast\t1740000\t209715200\t104857600\t900\t1200000\t1\t0\nfnpast\tlistener\t899\t104855296\ndoor\tweb\t8080\t312\t10000\t450\t0\ndoor\tnet\t5300\t82\t100\t100\t7\ndoor\tnet\t0\t10\t10\t10\t0\ndoor\tuploads\t0\t1048576\t4294967296\t0\t0\ndoor\tanswers\t0\t0\t0\t0\t0\ncrash\t90000\t1\tdivision by zero\tshop.bx:9\ncrash\t500\t2\tlist index out of bounds\tcart.bx:41\nend\n";

    #[test]
    fn parses_and_renders() {
        let s = parse(SHOP).unwrap();
        let r = summary(&s, &ALL);
        for line in [
            "shop (pid 42)   up 40m 0s   8 threads",
            "41,203 processes: 41,202 receiving, 1 sleeping",
            "memory: 5.00 GB held by processes, 6.00 GB used by the program in all",
            "LAST 30 MINUTES                   THEN           NOW        CHANGE",
            "memory in all                 200.0 MB       6.00 GB      +5.80 GB",
            "processes                          900        41,203       +40,303",
            "crashed                              1             3            +2",
            "stopped                              0             0          same",
            "listener                                41,202     5.00 GB      +4.90 GB",
            "main                                         1      2.2 KB             -",
        ] {
            assert!(r.lines().any(|l| l == line), "{line}\n---\n{r}");
        }
        // The last crash first.
        let (cart, shop) = (r.find("cart.bx:41"), r.find("shop.bx:9"));
        assert!(cart.unwrap() < shop.unwrap(), "{r}");
        assert!(r.contains("just now") && r.contains("1m 30s ago"), "{r}");
        assert!(r.contains("mailer"), "{r}");

        // Who's nearly full says so.
        for line in [
            "web server, port 8080            312      10,000         450            0",
            "server, port 5300                 82         100         100            7  NEARLY FULL",
            "server                            10          10          10            0  FULL",
            "uploads in memory             1.0 MB     4.00 GB",
            "answers on their way             0 B         any",
        ] {
            assert!(r.lines().any(|l| l == line), "{line}\n---\n{r}");
        }

        // The most memory first, and how many aren't there.
        let t = table(&s, Some(50));
        assert!(t.find("listener").unwrap() < t.find("main").unwrap(), "{t}");
        assert!(t.contains("... and 41,201 more"), "{t}");

        // Little room.
        let few = Room {
            funcs: 1,
            crashes: 1,
            servers: 1,
        };
        let r = summary(&s, &few);
        assert_eq!(r.matches("... and 1 more").count(), 2, "{r}");

        // The servers that somebody waits for, the longest first.
        let s = parse("binx-top 2\nout\tdb.local:5432\t12\t850\t7\torder\nout\tpay.example:443\t1\t64200\t9\tcharge\none\tproc\t9\twaiting for the network\t300\tcharge\t\nin\thttps\nin\tcharge\nat\tpay.example:443\t4200\nend\n").unwrap();
        let r = summary(&s, &ALL);
        assert!(
            r.contains("pay.example:443                              1       1m 4s  9 (charge)\n"),
            "{r}"
        );
        assert!(
            r.find("pay.example").unwrap() < r.find("db.local").unwrap(),
            "{r}"
        );
        assert!(r.contains("850 ms  7 (order)"), "{r}");
        assert!(summary(&s, &few).contains("... and 1 more"), "{r}");
        let one = detail(&s, s.one.as_ref().unwrap());
        assert!(one.contains("   1  https   (waits for pay.example:443, 4.2 s so far)\n   2  charge   (started here)\n"), "{one}");
        let j = json(&s);
        assert!(j.contains("\"waiting_for\": [{\"server\": \"pay.example:443\", \"processes\": 1, \"longest_ms\": 64200, \"process\": 9, \"function\": \"charge\"}, "), "{j}");
        assert!(
            j.contains("\"waits_for\": {\"server\": \"pay.example:443\", \"ms\": 4200}}"),
            "{j}"
        );

        // How long answers took.
        let s = parse("binx-top 2\nuptime_ms\t1830500\nanswers\t64000\t1210\t850\t11776\t4194304\t9663676416\nanswers\t1830500\t41000\t900\t1000\t2000\t10000000000\nend\n").unwrap();
        let r = summary(&s, &ALL);
        assert!(r.contains("last minute                    1,210      850 ns       12 µs      4.2 ms       9.7 s\n"), "{r}");
        assert!(r.contains("since the start               41,000"), "{r}");
        let j = json(&s);
        assert!(j.contains("\"answers\": [{\"last_ms\": 64000, \"count\": 1210, \"p50_ns\": 850, \"p95_ns\": 11776, "), "{j}");

        // Cut off before `end`, or of another version: not a snapshot.
        assert!(parse("binx-top 2\npid\t1\n").is_none());
        assert!(parse("binx-top 1\npid\t1\nend\n").is_none());
    }

    #[test]
    fn a_program_that_just_started_has_no_past() {
        let s = parse("binx-top 2\npast\t800\t1\t1\t1\t0\t0\t0\nfnpast\tmain\t1\t256\nall\t1\t256\nfn\tmain\t1\t256\nfn\tworker\t1\t256\nend\n").unwrap();
        let r = summary(&s, &ALL);
        assert!(!r.contains("LAST") && r.contains("1 process: -"), "{r}");
        assert!(!r.contains("same"), "{r}");
    }

    #[test]
    fn numbers_as_people_read_them() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(-1234), "-1,234");
        assert_eq!(thousands(123456), "123,456");
        assert_eq!((grown(5, 5), more(9, 2)), ("same".into(), "-7".into()));
        assert_eq!(grown(2048, 0), "-2.0 KB");
        assert_eq!(more(3, 3), "same");
    }

    #[test]
    fn one_process() {
        let text = "binx-top 2\nprogram\tshop\npid\t42\nuptime_ms\t5000\nworkers\t8\none\tproc\t347\treceiving\t1024\tcourier\tAna\nin\tdeliver\nin\tcourier\nend\n";
        let s = parse(text).unwrap();
        assert!(s.procs.is_empty());
        let d = detail(&s, s.one.as_ref().unwrap());
        for line in [
            "process 347, registered as Ana",
            "state:  receiving",
            "memory: 1.0 KB",
            "   1  deliver   (waits here)",
            "   2  courier   (started here)",
        ] {
            assert!(d.lines().any(|l| l == line), "{line}\n---\n{d}");
        }
        let j = json(&s);
        assert!(j.contains("\"process\": {\"id\": 347, \"state\": \"receiving\", \"memory\": 1024, \"function\": \"courier\", \"name\": \"Ana\", \"in\": [\"deliver\", \"courier\"]}"), "{j}");

        // Working right now: it can't be read.
        let s = parse("binx-top 2\none\tproc\t5\trunning\t256\tbusy\t\nend\n").unwrap();
        let d = detail(&s, s.one.as_ref().unwrap());
        assert!(
            d.contains("process 5\n") && d.contains("started in: busy") && d.contains("look again"),
            "{d}"
        );
    }

    #[test]
    fn as_json() {
        let j = json(&parse(SHOP).unwrap());
        for part in [
            "\"processes\": 41203",
            "\"states\": {\"receiving\": 41202, \"sleeping\": 1}",
            "{\"what\": \"list index out of bounds\", \"where\": \"cart.bx:41\", \"times\": 2, \"ago_ms\": 500}",
            "\"before\": {\"processes\": 899, \"memory\": 104855296}}",
            "\"before\": null}",
            "{\"name\": \"mailer\", \"waiting\": 2, \"limit\": 0, \"receivers\": 1}",
            "\"name\": \"ears\"}",
            "{\"what\": \"net\", \"port\": 5300, \"now\": 82, \"most\": 100, \"highest\": 100, \"refused\": 7}",
        ] {
            assert!(j.contains(part), "{part}\n---\n{j}");
        }
        assert_eq!(j.matches("\"ago_ms\"").count(), 4, "{j}");
    }
}

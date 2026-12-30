//! `binx top`: the processes of a running BinX program, refreshed every
//! second, like `htop` for one program.
//!
//! A program that has run for a moment (0.15 s; one in a sandbox at once)
//! listens on a socket in /tmp/binx-<user id>/, named after its pid, that
//! only its user can open (runtime/sched.c, "binx top"). Each connection
//! gets one snapshot as text: a few `key<TAB>value` lines, then one line per
//! named channel and per process, then `end`.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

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

#[derive(Default)]
struct Snapshot {
    program: String,
    pid: i32,
    uptime_ms: i64,
    workers: i64,
    rss: i64,
    procs: Vec<Proc>,
    chans: Vec<Chan>,
}

fn parse(text: &str) -> Option<Snapshot> {
    let mut lines = text.lines();
    if lines.next()? != "binx-top 1" {
        return None;
    }
    let mut s = Snapshot::default();
    let mut ended = false;
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        let num = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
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
            "proc" => s.procs.push(Proc {
                id: num(1),
                state: f.get(2).unwrap_or(&"").to_string(),
                mem: num(3),
                func: f.get(4).unwrap_or(&"").to_string(),
                name: f.get(5).unwrap_or(&"").to_string(),
            }),
            "end" => ended = true,
            _ => {}
        }
    }
    ended.then_some(s)
}

/// The most that is read of what a program says about itself: some ten
/// million processes.
const MOST: u64 = 1 << 30;

fn fetch(pid: i32) -> Option<Snapshot> {
    let c = UnixStream::connect(dir().join(format!("{pid}.sock"))).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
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
    for _ in 0..10 {
        if let Some(s) = fetch(pid) {
            return Some(s);
        }
        if !alive(pid) {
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

fn render(s: &Snapshot, limit: Option<usize>) -> String {
    let mut out = String::new();
    let used: i64 = s.procs.iter().map(|p| p.mem).sum();
    let mut states: Vec<(String, usize)> = Vec::new();
    for p in &s.procs {
        match states.iter_mut().find(|(k, _)| *k == p.state) {
            Some((_, n)) => *n += 1,
            None => states.push((p.state.clone(), 1)),
        }
    }
    let order = [
        "running",
        "ready",
        "receiving",
        "sleeping",
        "network",
        "waiting",
    ];
    states.sort_by_key(|(k, _)| order.iter().position(|o| o == k).unwrap_or(9));
    let st: Vec<String> = states.iter().map(|(k, n)| format!("{n} {k}")).collect();
    out += &format!(
        "{} (pid {})   up {}   {} threads\n",
        s.program,
        s.pid,
        uptime(s.uptime_ms),
        s.workers
    );
    out += &format!(
        "{} {}: {}\n",
        s.procs.len(),
        if s.procs.len() == 1 {
            "process"
        } else {
            "processes"
        },
        if st.is_empty() {
            "-".to_string()
        } else {
            st.join(", ")
        }
    );
    out += &format!(
        "memory: {} held by processes, {} used by the program in all\n\n",
        size(used),
        size(s.rss)
    );
    let mut procs: Vec<&Proc> = s.procs.iter().collect();
    procs.sort_by(|a, b| b.mem.cmp(&a.mem).then(a.id.cmp(&b.id)));
    out += &format!(
        "{:>8}  {:<10}  {:>10}  {:<24}  {}\n",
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
    if shown < procs.len() {
        out += &format!(
            "   ... and {} more (the most memory first; `--all` shows every one)\n",
            procs.len() - shown
        );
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

fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1)
}

const NONE: &str = "no BinX program can be watched right now: start one with `binx run app.bx` or build it with `binx build app.bx` (without `--no-top`, or \"build\": {\"top\": false} in binx.json)";

pub fn top_cmd(args: &[String]) {
    let mut once = false;
    let mut all = false;
    let mut pid = None;
    for a in args {
        match a.as_str() {
            "--once" => once = true,
            "--all" => all = true,
            _ => match a.parse::<i32>() {
                Ok(p) if pid.is_none() => pid = Some(p),
                _ => fail(&format!(
                    "`binx top` takes a program's pid, `--once` and `--all`, not `{a}`"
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
                fail(&format!("pid {p} can't be watched: it isn't a BinX program, it was built without `binx top` (`--no-top`, \"top\": false in binx.json, or a critical program), or it belongs to another user"));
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
                        if let Some(s) = fetch(*p) {
                            let used: i64 = s.procs.iter().map(|p| p.mem).sum();
                            println!(
                                "  {:>8}  {:<20}  {} processes, {}, up {}",
                                p,
                                s.program,
                                s.procs.len(),
                                size(used.max(s.rss)),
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
    if once {
        let Some(s) = fetch(pid) else { fail(NONE) };
        print!("{}", render(&s, if all { None } else { Some(50) }));
        return;
    }
    loop {
        let Some(s) = fetch(pid) else {
            println!("\nThe program (pid {pid}) has ended.");
            return;
        };
        // The header, the column titles and a line for "... more".
        let room = rows().saturating_sub(
            8 + if s.chans.is_empty() {
                0
            } else {
                2 + s.chans.len()
            },
        );
        let page = render(&s, if all { None } else { Some(room.max(3)) });
        print!("\x1b[H\x1b[2J{page}\n(refreshed every second; Ctrl-C to quit)\n");
        let _ = std::io::stdout().flush();
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_can_t_send_commands_to_the_terminal() {
        let evil = b"binx-top 1\nprogram\t\x1b]0;title\x07shop\x1b[2J\nproc\t1\tsleeping\t256\tmain\t\xffname\r\x9b\nend\n";
        let s = parse(&harmless(evil)).unwrap();
        assert_eq!(s.program, "?]0;title?shop?[2J");
        assert_eq!(s.procs[0].name, "\u{fffd}name?\u{fffd}");
        let shown = render(&s, None);
        assert!(
            !shown.chars().any(|c| c.is_control() && c != '\n'),
            "{shown:?}"
        );
        // The same, written as a character: 0x9b is a command by itself.
        assert_eq!(harmless("\u{9b}2J".as_bytes()), "?2J");
    }

    #[test]
    fn parses_and_renders() {
        let text = "binx-top 1\nprogram\tapp\npid\t42\nuptime_ms\t65000\nworkers\t8\nrss\t3145728\nchan\tmailer\t2\t0\t1\nproc\t1\tsleeping\t2304\tmain\t\nproc\t3\treceiving\t1048576\tlistener\tlistener\nend\n";
        let s = parse(text).unwrap();
        assert_eq!(s.procs.len(), 2);
        let r = render(&s, None);
        assert!(r.contains("app (pid 42)   up 1m 5s   8 threads"), "{r}");
        assert!(r.contains("2 processes: 1 receiving, 1 sleeping"), "{r}");
        // The most memory first.
        assert!(r.find("listener").unwrap() < r.find("main").unwrap(), "{r}");
        assert!(r.contains("mailer"), "{r}");
        // Cut off before `end`: not a snapshot.
        assert!(parse("binx-top 1\npid\t1\n").is_none());
    }
}

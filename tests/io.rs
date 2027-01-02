//! `import io`: the input from a pipe, a file, nothing or a terminal; the two
//! outputs; keys, passwords, and the terminal put back however a program ends.

use std::ffi::{c_char, c_int, c_ulong, CStr};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Each test gets its own copy: macOS kills a program whose file is replaced.
fn build(name: &str) -> PathBuf {
    static BUILT: AtomicU32 = AtomicU32::new(0);
    let nth = BUILT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("binx-io-{name}-{}-{nth}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("app");
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", &format!("tests/io/{name}.bx"), "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o.stderr));
    exe
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Runs it with these pieces of input, a moment apart.
fn feed(exe: &PathBuf, pieces: &[&[u8]]) -> Output {
    let mut c = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = c.stdin.take().unwrap();
    for p in pieces {
        to.write_all(p).unwrap();
        std::thread::sleep(Duration::from_millis(120));
    }
    drop(to);
    c.wait_with_output().unwrap()
}

#[test]
fn lines_from_a_pipe() {
    let o = feed(&build("lines"), &[b"  An", b"a \nx\r\n\nab", b"cd"]);
    assert_eq!(
        text(&o.stdout),
        "Name? hello Ana\n[x]\n[]\n[abcd]\nstill the end: none\n"
    );
    assert_eq!(text(&o.stderr), "tick 0\ntick 1\ntick 2\n");
}

/// A write that a full disk stopped halfway goes on where it stopped: a second
/// try wrote the first half again. (On Linux: macOS counts the limit from
/// where the program writes, so emptying the file makes no room.)
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_doubles_nothing() {
    let o = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\""])
        .arg(build("full_disk"))
        .output()
        .unwrap();
    assert_eq!(text(&o.stdout), "true 2700 true\n", "{}", text(&o.stderr));
}

#[test]
fn an_input_with_nothing() {
    let exe = build("lines");
    let o = Command::new(&exe).stdin(Stdio::null()).output().unwrap();
    assert_eq!(text(&o.stdout), "Name? ");
    assert_eq!(text(&o.stderr), "error: the input ended before an answer\n");
    assert_eq!(o.status.code(), Some(69));

    // Closed: its number doesn't go to the next file the program opens.
    let o = Command::new("sh")
        .args(["-c", "\"$0\" <&-"])
        .arg(&exe)
        .output()
        .unwrap();
    assert_eq!(text(&o.stderr), "error: the input ended before an answer\n");

    let o = Command::new(&exe)
        .stdin(File::open("/").unwrap())
        .output()
        .unwrap();
    assert_eq!(
        text(&o.stderr),
        "error: could not read \"the input\": it is a folder, not a file\n"
    );
}

#[test]
fn everything_at_once() {
    let exe = build("all");
    let big = vec![b'a'; 3_000_000];
    let o = feed(&exe, &[&big, b"end"]);
    assert_eq!(text(&o.stdout), "first\nno new line, 3000003 bytes\n");
    assert_eq!(text(&o.stderr), "an error, ");

    let o = feed(&exe, &[&[0xC3, 0x28]]);
    assert_eq!(o.status.code(), Some(65));
    assert!(text(&o.stderr).starts_with("an error, the input isn't text (UTF-8)\n"));

    // An output nobody reads any more isn't an error of the program's.
    let o = Command::new("sh")
        .args(["-c", "echo x | \"$0\" >&- 2>/dev/null; echo $?"])
        .arg(&exe)
        .output()
        .unwrap();
    assert_eq!(text(&o.stdout), "0\n");
}

#[test]
fn bytes_in_blocks() {
    let o = feed(&build("blocks"), &[&[0xFF; 2500], &[0; 10]]);
    assert_eq!(
        text(&o.stdout),
        "io.read_bytes takes at least 1 byte at a time, not 0\n2510 1000\n"
    );
}

#[test]
fn several_readers_get_whole_lines() {
    let lines: Vec<String> = (0..3000)
        .map(|i| format!("{i:05} Montréal, Québec\n"))
        .collect();
    let all = lines.concat();
    // Cut anywhere, also inside a line and inside a letter.
    let pieces: Vec<&[u8]> = all.as_bytes().chunks(20_011).collect();
    let o = feed(&build("shared"), &pieces);
    assert_eq!(text(&o.stdout), all);
}

#[test]
fn a_reader_that_ends_takes_nothing() {
    let mut c = Command::new(build("stopped"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let mut to = c.stdin.take().unwrap();
    to.write_all(b"Laval\n").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    to.write_all("Québec\n".as_bytes()).unwrap();
    drop(to);
    let o = c.wait_with_output().unwrap();
    assert_eq!(text(&o.stdout), "stopped\n[Laval]\n[Québec]\n[none]\n");
}

#[test]
fn without_a_terminal() {
    // An arrow key and a letter that the end of the input cuts short.
    let exe = build("no_terminal");
    let o = feed(&exe, &[b"word\nz\xC3\xA9\n\x1b[1\xC3"]);
    let out = text(&o.stdout);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "false false false false",
            "no size",
            "Password? word then",
            "<z>",
            "<é>",
            "<enter>",
            "<\u{FFFD}>",
            "<over>"
        ]
    );
    let o = feed(&exe, &[b"\n\xC3"]);
    assert!(text(&o.stdout).ends_with("then\n<\u{FFFD}>\n<over>\n"));
}

#[test]
fn tests_that_answer() {
    for more in [&[][..], &["--seeds", "5"][..]] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("test")
            .args(more)
            .arg("tests/io/pretend_test.bx")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    }
}

// ---------------------------------------------------------------- a real terminal

extern "C" {
    fn posix_openpt(flags: c_int) -> c_int;
    fn grantpt(fd: c_int) -> c_int;
    fn unlockpt(fd: c_int) -> c_int;
    fn ptsname(fd: c_int) -> *const c_char;
    fn setsid() -> c_int;
    fn signal(signo: c_int, how: usize) -> usize;
    fn ioctl(fd: c_int, what: c_ulong, ...) -> c_int;
}

#[cfg(target_os = "macos")]
const TAKE_TERMINAL: c_ulong = 0x2000_7461;
#[cfg(target_os = "macos")]
const SET_SIZE: c_ulong = 0x8008_7467;
#[cfg(target_os = "macos")]
const READ_WRITE: c_int = 0x2_0002;
#[cfg(target_os = "linux")]
const TAKE_TERMINAL: c_ulong = 0x540E;
#[cfg(target_os = "linux")]
const SET_SIZE: c_ulong = 0x5414;
#[cfg(target_os = "linux")]
const READ_WRITE: c_int = 0x102;

struct Screen {
    child: Child,
    typed: File,
    shown: Receiver<Vec<u8>>,
    seen: String,
}

impl Screen {
    /// Runs a shell command in a terminal of 100 columns and 30 rows.
    fn run(command: &str, exe: &PathBuf) -> Screen {
        let mut ours = unsafe {
            let fd = posix_openpt(READ_WRITE);
            assert!(fd >= 0 && grantpt(fd) == 0 && unlockpt(fd) == 0);
            File::from_raw_fd(fd)
        };
        let name = unsafe { CStr::from_ptr(ptsname(ours.as_raw_fd())) };
        let theirs = OpenOptions::new()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        let size: [u16; 4] = [30, 100, 0, 0];
        assert_eq!(
            unsafe { ioctl(theirs.as_raw_fd(), SET_SIZE, size.as_ptr()) },
            0
        );
        let mut c = Command::new("sh");
        c.args(["-c", command])
            .arg(exe)
            .stdin(theirs.try_clone().unwrap())
            .stdout(theirs.try_clone().unwrap())
            .stderr(theirs);
        unsafe {
            c.pre_exec(|| {
                setsid();
                // Tests that a shell runs in the background ignore Ctrl+C,
                // and what they start would ignore it too.
                signal(2, 0);
                ioctl(0, TAKE_TERMINAL, 0);
                Ok(())
            });
        }
        let child = c.spawn().unwrap();
        drop(c); // its copies of the terminal
        let typed = ours.try_clone().unwrap();
        let (tx, shown) = channel();
        std::thread::spawn(move || {
            let mut b = [0; 4096];
            while let Ok(n @ 1..) = ours.read(&mut b) {
                if tx.send(b[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Screen {
            child,
            typed,
            shown,
            seen: String::new(),
        }
    }

    /// Waits until `what` shows, and gives everything before it.
    fn until(&mut self, what: &str) -> String {
        loop {
            if let Some(at) = self.seen.find(what) {
                let rest = self.seen.split_off(at + what.len());
                let mut before = std::mem::replace(&mut self.seen, rest);
                before.truncate(at);
                return before;
            }
            match self.shown.recv_timeout(Duration::from_secs(20)) {
                Ok(b) => self.seen += &text(&b),
                Err(_) => panic!("`{what}` never came, but: {}", self.seen),
            }
        }
    }

    fn type_in(&mut self, keys: &[u8]) {
        // What was typed before is read by then, so an Escape stands alone.
        std::thread::sleep(Duration::from_millis(150));
        self.typed.write_all(keys).unwrap();
    }
}

/// `stty` afterwards says what the terminal was left like.
const THEN_STTY: &str = "trap : INT; \"$0\"; echo \"ended $?\"; stty -a; echo over";

fn is_normal(stty: &str) -> bool {
    let words: Vec<&str> = stty
        .split(|c: char| c.is_whitespace() || c == ';')
        .collect();
    ["echo", "icanon", "isig", "icrnl"]
        .iter()
        .all(|w| words.contains(w))
}

/// Up to "the end is near".
fn first_part(t: &mut Screen) {
    t.until("true true true 100x30\r\n");
    t.until("Password? ");
    t.type_in(b"secret\n");
    let shown = t.until("6 letters\r\n");
    assert!(!shown.contains("secret"), "{shown}");
    t.type_in(b"k");
    t.until("one key: k\r\n");
    t.type_in("aé\r\t\x7f\x01\0\x1f".as_bytes());
    t.until("<ctrl+_>\r\n");
    t.type_in(
        b"\x1b[A\x1b[1;5C\x1bOP\x1b[3~\x1b[15;2~\x1b[1;4H\x1b[Z\x1bx\x1b[[A\x1b[[E\x1b[99~\x1b[1z",
    );
    let keys = t.until("[1z>\r\n");
    assert!(
        keys.starts_with(
            "<up>\r\n<ctrl+right>\r\n<f1>\r\n<delete>\r\n<shift+f5>\r\n<alt+shift+home>\r\n<shift+tab>\r\n<alt+x>\r\n<f1>\r\n<f5>\r\n"
        ),
        "{keys}"
    );
    t.type_in(b"\x1b");
    t.until("<escape>\r\n");
    t.type_in(b"q");
    t.until("Again? ");
    t.type_in(b"Laval\n");
    let shown = t.until("line Laval\r\n");
    assert!(
        shown.contains("Laval"),
        "what is typed shows again: {shown}"
    );
    t.until("the end is near\r\n");
}

#[test]
fn a_terminal_is_put_back_however_it_ends() {
    let exe = build("terminal");
    // Ctrl+C, os.exit, a panic, and the end of main.
    let ends: [(&[u8], &str); 4] = [
        (b"\x03", "ended 130"),
        (b"x", "ended 3"),
        (b"p", "ended 101"),
        (b"e", "ended 0"),
    ];
    std::thread::scope(|s| {
        for (key, said) in ends {
            let exe = &exe;
            s.spawn(move || {
                let mut t = Screen::run(THEN_STTY, exe);
                first_part(&mut t);
                t.type_in(key);
                t.until(said);
                let stty = t.until("over");
                assert!(is_normal(&stty), "after {said}: {stty}");
                assert!(t.child.wait().unwrap().success());
            });
        }
    });
}

/// A process that changed the terminal's mode while the program ended left it
/// silent, half of the time: what one types in the shell didn't show. A run that
/// leaves it so is seen at the end, as the next ones find it like that.
#[test]
fn a_terminal_is_put_back_while_its_mode_changes() {
    let exe = build("ends");
    let ends = [
        "\"$0\" main $((i * 7))",
        "\"$0\" exit $((i * 7))",
        "\"$0\" wait 0 & sleep 0.1; kill $!; wait $!",
    ];
    std::thread::scope(|s| {
        for (n, end) in ends.iter().enumerate() {
            let exe = &exe;
            s.spawn(move || {
                let times = if n == 2 { 15 } else { 50 };
                let shell = format!(
                    "trap '' TTOU; i=0; while [ $i -lt {times} ]; do {end}; i=$((i+1)); done; echo ended; stty -a; echo over"
                );
                let mut t = Screen::run(&shell, exe);
                t.until("ended");
                let stty = t.until("over");
                assert!(is_normal(&stty), "{end}: {stty}");
                assert!(t.child.wait().unwrap().success());
            });
        }
    });
}

#[test]
fn ctrl_c_can_be_a_key() {
    let exe = build("terminal");
    let mut t = Screen::run("\"$0\" all; echo ended $?", &exe);
    t.until("Password? ");
    t.type_in(b"\n");
    t.until("0 letters");
    t.type_in(b"k");
    t.until("one key: k");
    t.type_in(b"\x03");
    t.until("<ctrl+c>");
    t.type_in(b"q");
    t.until("Again? ");
    t.type_in(b"\n");
    t.until("near");
    t.type_in(b"e");
    t.until("ended 0");
    t.child.wait().unwrap();
}

/// Asking for a password turned the keys off: the next Ctrl+C ended the program.
#[test]
fn a_secret_leaves_the_keys_on() {
    let exe = build("secret_among_keys");
    let mut t = Screen::run("\"$0\"; echo ended $?", &exe);
    t.until("Password? ");
    t.type_in(b"secret\n");
    t.until("6 letters");
    t.type_in(b"\x03");
    t.until("<ctrl+c>");
    t.type_in(b"q");
    t.until("<q>");
    t.until("ended 0");
    t.child.wait().unwrap();
}

/// A pasted text can hold what looks like an arrow with shift or ctrl, and a number that no
/// keyboard sends. Reading it stopped the program: "integer overflow".
#[test]
fn a_key_with_a_huge_number() {
    let mut c = Command::new(build("huge_number"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"a\x1b[1;-9223372036854775808Ab\x1b[1;5A")
        .unwrap();
    let o = c.wait_with_output().unwrap();
    assert_eq!(text(&o.stderr), "");
    assert_eq!(text(&o.stdout), "a\nup\nb\nctrl+up\nend\n");
}

/// macOS can't watch this name, so the program asks again and again.
#[test]
fn the_terminal_by_its_name() {
    let exe = build("terminal");
    let mut t = Screen::run("\"$0\" < /dev/tty; echo ended $?", &exe);
    first_part(&mut t);
    t.type_in(b"e");
    t.until("ended 0");
    t.child.wait().unwrap();
}

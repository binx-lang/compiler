//! The programs binx starts (`run`, `test`, `bench`, `watch`, `profile`) end
//! when binx does, however it ends: a test in an endless loop, left behind by
//! a `binx test` that somebody killed, kept a processor busy for hours.
//!
//! A signal that binx can handle is passed on or handled by each command.
//! This is for the ones it can't: `kill -9`, or a crash. Linux tells the child
//! by itself (`PR_SET_PDEATHSIG`). macOS has nothing like it, so there the
//! program looks at who its parent is (`bx_parent_watch`, runtime/signal.c).

use std::io::Read;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// What the program gets when binx is gone.
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// TERM, as from `kill`: it can finish its work.
    Asked,
    /// KILL: a test or a measurement has nothing to finish.
    AtOnce,
}

/// Runs a program that has nothing to say, for `limit` at most: `None` when it
/// can't start or didn't end by then (it's stopped).
pub fn within(cmd: &mut Command, limit: Duration) -> Option<ExitStatus> {
    ends_with_binx(cmd, End::AtOnce);
    let start = Instant::now();
    let mut child = cmd.spawn().ok()?;
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status);
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
pub fn ends_with_binx(cmd: &mut Command, end: End) {
    use std::os::unix::process::CommandExt;
    extern "C" {
        fn getppid() -> i32;
        fn prctl(option: i32, ...) -> i32;
    }
    let sig = if end == End::Asked { 15 } else { 9 };
    let parent = std::process::id() as i32;
    // SAFETY: two system calls, both allowed between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            // PR_SET_PDEATHSIG. Had binx gone already, the program stops here.
            prctl(1, sig);
            if getppid() != parent {
                return Err(std::io::Error::other("binx stopped"));
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn ends_with_binx(cmd: &mut Command, end: End) {
    let how = if end == End::Asked { "term" } else { "kill" };
    cmd.env("BINX_PARENT", format!("{} {how}", std::process::id()));
}

// ------------------------------------------------------------ what it starts, and says

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    // A number, not a function: also SIG_DFL and SIG_IGN.
    fn signal(sig: i32, handler: usize) -> usize;
    fn raise(sig: i32) -> i32;
    fn waitid(kind: i32, id: u32, info: *mut [i32; 32], options: i32) -> i32;
}

/// The groups that run now: whoever stops binx stops them too (`stopped`).
static RUNNING: [AtomicI32; 512] = [const { AtomicI32::new(0) }; 512];

/// Ctrl-C reaches the group in front of the terminal, which is binx' own.
extern "C" fn stopped(sig: i32) {
    for g in &RUNNING {
        let id = g.load(Ordering::SeqCst);
        if id > 0 {
            // SAFETY: `kill`, `signal` and `raise` may be called in a handler.
            unsafe { kill(-id, 9) };
        }
    }
    unsafe {
        signal(sig, 0);
        raise(sig);
    }
}

/// A program together with all that it starts: a server that a test left running kept its
/// port and its files, and the next run talked to it.
pub struct Group {
    id: i32,
}

impl Group {
    /// Starts `cmd` in a group of its own.
    pub fn spawn(cmd: &mut Command) -> std::io::Result<(Child, Group)> {
        use std::os::unix::process::CommandExt;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            for sig in [1, 2, 15] {
                // SAFETY: a plain system call. What was ignored (nohup) stays so.
                unsafe {
                    let was = signal(sig, stopped as extern "C" fn(i32) as usize);
                    if was != 0 {
                        signal(sig, was);
                    }
                }
            }
        });
        let child = cmd.process_group(0).spawn()?;
        let id = child.id() as i32;
        for g in &RUNNING {
            if g.compare_exchange(0, id, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break;
            }
        }
        Ok((child, Group { id }))
    }

    /// Whether the program itself has ended. It isn't waited for yet, so that its number
    /// stays its own until `end`.
    pub fn program_ended(&self) -> bool {
        const PID: i32 = 1;
        const NOHANG_EXITED_NOWAIT: i32 = if cfg!(target_os = "macos") {
            0x01 | 0x04 | 0x20
        } else {
            0x01 | 0x04 | 0x0100_0000
        };
        let mut info = [0i32; 32];
        // SAFETY: a siginfo_t has 128 bytes at most.
        let r = unsafe { waitid(PID, self.id as u32, &mut info, NOHANG_EXITED_NOWAIT) };
        r != 0 || info[0] != 0
    }

    /// Ends what is left of it. Call it before the program itself is waited for.
    pub fn end(self) {}
}

impl Drop for Group {
    fn drop(&mut self) {
        for g in &RUNNING {
            let _ = g.compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst);
        }
        // SAFETY: a plain system call.
        unsafe { kill(-self.id, 9) };
    }
}

/// Reads all that a program says, and keeps the first `most` bytes and the last: an endless
/// `print` filled the memory of the computer.
pub fn keep(mut pipe: impl Read, most: usize) -> Vec<u8> {
    let (mut first, mut last, mut out) = (Vec::new(), Vec::new(), 0);
    let mut part = vec![0; 65_536];
    loop {
        let n = match pipe.read(&mut part) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let here = n.min(most - first.len());
        first.extend_from_slice(&part[..here]);
        last.extend_from_slice(&part[here..n]);
        if last.len() > 2 * most {
            let gone = last.len() - most;
            last.drain(..gone);
            out += gone;
        }
    }
    if last.len() > most {
        let gone = last.len() - most;
        last.drain(..gone);
        out += gone;
    }
    if out > 0 {
        first.extend_from_slice(format!("\n... {out} bytes left out ...\n").as_bytes());
    }
    first.append(&mut last);
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test program built with a broken sanitizer froze at its start, and
    /// `binx test` waited for it without end.
    #[test]
    fn a_program_that_freezes_is_stopped() {
        let start = Instant::now();
        let limit = Duration::from_millis(300);
        assert!(within(Command::new("sleep").arg("60"), limit).is_none());
        assert!(start.elapsed() < Duration::from_secs(30));
        let long = Duration::from_secs(30);
        assert!(within(&mut Command::new("true"), long).is_some_and(|s| s.success()));
        assert!(within(&mut Command::new("false"), long).is_some_and(|s| !s.success()));
        assert!(within(&mut Command::new("/no/such/program"), long).is_none());
    }

    #[test]
    fn what_a_program_says_is_kept_up_to_a_limit() {
        assert_eq!(keep(&b"abcdefgh"[..], 10), b"abcdefgh");
        assert_eq!(keep(&b"abcdefgh"[..], 4), b"abcdefgh");
        assert_eq!(
            keep(&b"abcdefghij"[..], 4),
            b"abcd\n... 2 bytes left out ...\nghij"
        );
        let long = vec![b'x'; 5_000_000];
        assert!(keep(&long[..], 1000).len() < 2100);
    }

    /// The program ends at once, and what it started doesn't.
    #[test]
    fn what_a_program_started_ends_with_it() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 60 & echo $!"]);
        let (mut child, group) = Group::spawn(cmd.stdout(std::process::Stdio::piped())).unwrap();
        let start = Instant::now();
        while !group.program_ended() && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(1));
        }
        group.end();
        // Its output ends too: `sleep` held it open.
        let id = keep(child.stdout.take().unwrap(), 100);
        assert!(start.elapsed() < Duration::from_secs(30));
        assert!(child.wait().unwrap().success());
        let id: i32 = String::from_utf8(id).unwrap().trim().parse().unwrap();
        for _ in 0..1000 {
            // SAFETY: signal 0 only asks.
            if unsafe { kill(id, 0) } != 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("sleep goes on");
    }
}

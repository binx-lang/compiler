//! The programs binx starts (`run`, `test`, `bench`, `watch`, `profile`) end
//! when binx does, however it ends: a test in an endless loop, left behind by
//! a `binx test` that somebody killed, kept a processor busy for hours.
//!
//! A signal that binx can handle is passed on or handled by each command.
//! This is for the ones it can't: `kill -9`, or a crash. Linux tells the child
//! by itself (`PR_SET_PDEATHSIG`). macOS has nothing like it, so there the
//! program looks at who its parent is (`bx_parent_watch`, runtime/signal.c).

use std::process::{Command, ExitStatus};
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
}

//! The programs binx starts (`run`, `test`, `bench`, `watch`, `profile`) end
//! when binx does, however it ends: a test in an endless loop, left behind by
//! a `binx test` that somebody killed, kept a processor busy for hours.
//!
//! A signal that binx can handle is passed on or handled by each command.
//! This is for the ones it can't: `kill -9`, or a crash. Linux tells the child
//! by itself (`PR_SET_PDEATHSIG`). macOS has nothing like it, so there the
//! program looks at who its parent is (`bx_parent_watch`, runtime/signal.c).

use std::process::Command;

/// What the program gets when binx is gone.
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// TERM, as from `kill`: it can finish its work.
    Asked,
    /// KILL: a test or a measurement has nothing to finish.
    AtOnce,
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

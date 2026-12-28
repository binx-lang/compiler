//! How much memory the tests may take. On a Mac nothing stops a program that
//! asks for more than the machine has: a test in a loop that fills a list took
//! 30 GB of a computer with 16, which froze and restarted. So `binx test`
//! reads how much there is, and sets its own limits from it.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Mutex;

/// What this machine has, or the container that binx runs in: the smaller.
/// `None` when the system doesn't say.
#[cfg(target_os = "linux")]
pub fn machine() -> Option<u64> {
    let read = |file: &str| std::fs::read_to_string(file).ok();
    let whole = read("/proc/meminfo").and_then(|t| kilobytes(&t, "MemTotal:"));
    // A container's own limit: today's cgroups, then the old ones ("max", or
    // an enormous number, is none).
    let held: Option<u64> = [
        "/sys/fs/cgroup/memory.max",
        "/sys/fs/cgroup/memory/memory.limit_in_bytes",
    ]
    .iter()
    .find_map(|f| read(f)?.trim().parse().ok());
    match (whole, held) {
        (Some(a), Some(b)) => Some(b.min(a)),
        (a, b) => a.or(b),
    }
}

/// What a program holds now, with what the system has put on the disk for it.
#[cfg(target_os = "linux")]
fn used(pid: u32) -> u64 {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    kilobytes(&text, "VmRSS:").unwrap_or(0) + kilobytes(&text, "VmSwap:").unwrap_or(0)
}

/// `VmRSS:     1234 kB` in a file of /proc, as bytes.
#[cfg(target_os = "linux")]
fn kilobytes(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix(name))?;
    let n: u64 = line.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(n * 1024)
}

#[cfg(not(target_os = "linux"))]
pub fn machine() -> Option<u64> {
    extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            old: *mut u64,
            len: *mut usize,
            new: *const u8,
            new_len: usize,
        ) -> i32;
    }
    let (mut bytes, mut len) = (0u64, 8usize);
    // SAFETY: the system writes 8 bytes at most, into a number of 8.
    let said = unsafe {
        sysctlbyname(
            c"hw.memsize".as_ptr(),
            &mut bytes,
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    (said == 0 && bytes > 0).then_some(bytes)
}

/// What a program holds now, as Activity Monitor counts it: with what the
/// system has compressed or put on the disk for it.
#[cfg(not(target_os = "linux"))]
fn used(pid: u32) -> u64 {
    extern "C" {
        fn proc_pid_rusage(pid: i32, version: i32, out: *mut u64) -> i32;
    }
    // `struct rusage_info_v0`: 16 bytes of an id, then numbers of 8 bytes, of
    // which the eighth is `ri_phys_footprint`. (12 in all: room to spare.)
    let mut info = [0u64; 32];
    // SAFETY: version 0 writes 96 bytes, and there are 256.
    match unsafe { proc_pid_rusage(pid as i32, 0, info.as_mut_ptr()) } {
        0 => info[9],
        _ => 0,
    }
}

/// `1.5 GB`, `400 MB`.
fn shown(bytes: u64) -> String {
    let mb = bytes as f64 / (1 << 20) as f64;
    if mb >= 1024.0 {
        let gb = format!("{:.1}", mb / 1024.0);
        format!("{} GB", gb.trim_end_matches(".0"))
    } else {
        format!("{mb:.0} MB")
    }
}

/// The limits of one `binx test`, and what each test holds right now.
pub struct Budget {
    /// One test's.
    each: u64,
    /// That of all the tests that run at the same time.
    together: u64,
    /// The machine's memory, when the limits come from it.
    machine: Option<u64>,
    held: Mutex<HashMap<u32, u64>>,
}

impl Budget {
    /// From the machine: a quarter of its memory for a test, and half for all
    /// that run at once. The other half is for the person's own programs.
    pub fn of_machine(machine: Option<u64>) -> Budget {
        let share = |part: u64| machine.map_or(u64::MAX, |m| m / part);
        Budget {
            each: share(4),
            together: share(2),
            machine,
            held: Mutex::default(),
        }
    }

    /// `--memory "4 GB"`: a test's own limit. All together keep the machine's
    /// half, unless one test may take more than that.
    pub fn of_each(each: u64, machine: Option<u64>) -> Budget {
        Budget {
            each,
            together: Budget::of_machine(machine).together.max(each),
            machine: None,
            held: Mutex::default(),
        }
    }

    /// `--memory none`.
    pub fn none() -> Budget {
        Budget::of_machine(None)
    }

    /// Looks at a running test: why it has to stop, if it has to. Over the
    /// limit of all together, it's the largest that stops.
    pub fn too_much(&self, pid: u32) -> Option<String> {
        if self.each == u64::MAX && self.together == u64::MAX {
            return None;
        }
        self.judge(pid, used(pid))
    }

    fn judge(&self, pid: u32, now: u64) -> Option<String> {
        let mut held = self.held.lock().unwrap();
        held.insert(pid, now);
        let all: u64 = held.values().sum();
        let mut why = if now > self.each {
            format!(
                "used more than {} of memory, so it was stopped",
                shown(self.each)
            )
        } else if all > self.together && held.values().all(|&other| other <= now) {
            format!(
                "used {} of memory, and the tests running at the same time {} together, more than the {} they may: this one was the largest, so it was stopped",
                shown(now),
                shown(all),
                shown(self.together)
            )
        } else {
            return None;
        };
        if let Some(m) = self.machine {
            let part = if now > self.each { "a quarter" } else { "half" };
            let _ = write!(why, " (the limit is {part} of this machine's {})", shown(m));
        }
        why.push_str("\nhelp: look for a list, a Map or a text that grows without end; if the test needs that much, `--memory \"8 GB\"` gives each test more, and `--memory none` takes the limit away");
        Some(why)
    }

    /// The test has ended.
    pub fn ended(&self, pid: u32) {
        self.held.lock().unwrap().remove(&pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn the_machine_says_what_it_has() {
        let all = machine().expect("this system says it");
        assert!(all > GB / 2 && all < 1 << 50, "{all}");
        let mine = used(std::process::id());
        assert!(mine > 100_000 && mine < all, "{mine}");
        // Nobody has this number.
        assert_eq!(used(0x7fff_fff0), 0);
    }

    #[test]
    fn one_test_has_a_quarter() {
        let b = Budget::of_machine(Some(16 * GB));
        assert_eq!(b.judge(1, 4 * GB), None);
        let why = b.judge(1, 4 * GB + 1).unwrap();
        assert!(why.starts_with("used more than 4 GB of memory, so it was stopped (the limit is a quarter of this machine's 16 GB)\n"), "{why}");
    }

    #[test]
    fn all_together_have_half_and_the_largest_stops() {
        let b = Budget::of_machine(Some(16 * GB));
        for (pid, size) in [(1, 3 * GB), (2, 3 * GB), (3, GB)] {
            assert_eq!(b.judge(pid, size), None);
        }
        // 9 GB in all: not the smallest one's doing.
        assert_eq!(b.judge(3, 3 * GB - 1), None);
        let why = b.judge(1, 3 * GB + GB / 2).unwrap();
        assert!(why.starts_with("used 3.5 GB of memory, and the tests running at the same time 9.5 GB together, more than the 8 GB they may"), "{why}");
        assert!(
            why.contains("(the limit is half of this machine's 16 GB)"),
            "{why}"
        );
        b.ended(1);
        assert_eq!(b.judge(2, 3 * GB), None);
    }

    #[test]
    fn a_limit_that_was_asked_for() {
        let b = Budget::of_each(400 << 20, Some(16 * GB));
        let why = b.judge(1, GB).unwrap();
        assert!(
            why.starts_with("used more than 400 MB of memory, so it was stopped\n"),
            "{why}"
        );
        // More than the half of the machine: then all together may take it too.
        let b = Budget::of_each(12 * GB, Some(16 * GB));
        assert_eq!(b.judge(1, 11 * GB), None);
        assert!(b.judge(1, 13 * GB).is_some());
        // No limit, or a system that doesn't say what it has.
        assert_eq!(Budget::none().judge(1, 100 * GB), None);
        assert_eq!(Budget::none().too_much(std::process::id()), None);
    }
}

//! LLVM's part of a program, compiled in pieces (llvm::generate makes them):
//! side by side, and each one only once. A piece whose code and settings are
//! those of an earlier build is taken from `~/.binx/cache/compute`, so a
//! large package isn't optimized again each time the program that uses it
//! changes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use crate::{fail, llvm, peephole, pkg, sha256, target};

/// What the cache holds at most. Past either, the pieces that were used
/// longest ago go, down to three quarters.
const MOST_BYTES: u64 = 256 << 20;
const MOST_FILES: usize = 2_000;

/// How to run clang: the program, and what it needs for another system.
pub struct Clang<'a> {
    pub shown: String,
    pub command: &'a (dyn Fn() -> Command + Sync),
    /// Its version, and the system it compiles for.
    pub id: Vec<u8>,
}

/// The object files of `units`, in their order, in `dir`.
pub fn objects(units: &[String], dir: &Path, clang: &Clang) -> Vec<PathBuf> {
    let cache = pkg::home().join("cache").join("compute");
    let cached = fs::create_dir_all(&cache).is_ok();
    let next = AtomicUsize::new(0);
    // The names are the same each time: the linker writes them in the program,
    // and two builds of the same code are the same file.
    let object = |i: usize| match i {
        0 => dir.join("compute.o"),
        _ => dir.join(format!("compute-{i}.o")),
    };
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(ir) = units.get(i) else { return };
        let kept = cache.join(format!("{}.o", key(ir, &clang.id)));
        if cached && take(&kept, &object(i)) {
            continue;
        }
        compile(ir, &dir.join(format!("compute-{i}.ll")), &object(i), clang);
        if cached {
            keep(&object(i), &kept);
        }
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for _ in 1..units.len().min(cores).min(8) {
            s.spawn(work);
        }
        work();
    });
    (0..units.len()).map(object).collect()
}

fn args() -> Vec<String> {
    // A loop the optimizer was asked to unroll but couldn't is still correct:
    // no warning for it.
    let mut all: Vec<String> = ["-O2", "-S", "-Wno-override-module", "-Wno-pass-failed"]
        .iter()
        .map(|a| a.to_string())
        .collect();
    all.push("-mllvm".to_string());
    all.push(format!("-pragma-unroll-threshold={}", llvm::UNROLL_SIZE));
    if !target::linux() {
        all.push("-mmacosx-version-min=11.0".to_string());
    }
    all
}

/// Everything that the machine code depends on.
fn key(ir: &str, clang: &[u8]) -> String {
    let mut h = sha256::Sha256::new();
    for part in [
        ir.as_bytes(),
        clang,
        args().join(" ").as_bytes(),
        include_bytes!("peephole.rs"),
    ] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.hex()
}

fn compile(ir: &str, ll: &Path, object: &Path, clang: &Clang) {
    let bug = |what: &str| -> ! {
        fail(format!(
            "{what} the compute functions with {} failed (this is a compiler bug; please report it)",
            clang.shown
        ))
    };
    fs::write(ll, ir).unwrap_or_else(|e| fail(format!("cannot write LLVM IR: {e}")));
    // To assembly first, for the rewrites in `peephole`.
    let s = ll.with_extension("s");
    let mut c = (clang.command)();
    c.args(args()).arg("-o").arg(&s).arg(ll);
    if !c.status().is_ok_and(|s| s.success()) {
        bug("compiling");
    }
    if !target::x86_64() {
        let text =
            fs::read_to_string(&s).unwrap_or_else(|e| fail(format!("cannot read assembly: {e}")));
        fs::write(&s, peephole::swap_compares(&text))
            .unwrap_or_else(|e| fail(format!("cannot write assembly: {e}")));
    }
    // Assembled by the same clang: on Linux `cc` is often GCC, whose
    // assembler doesn't know clang's directives.
    let mut c = (clang.command)();
    c.args(["-c", "-o"]).arg(object).arg(&s);
    if !c.status().is_ok_and(|s| s.success()) {
        bug("assembling");
    }
}

/// Puts what the cache has at `to`: a name of its own for the same file, so
/// another build that tidies the cache doesn't take it away.
fn take(kept: &Path, to: &Path) -> bool {
    if fs::hard_link(kept, to).is_err() && fs::copy(kept, to).is_err() {
        let _ = fs::remove_file(to);
        return false;
    }
    if let Ok(f) = fs::File::options().append(true).open(kept) {
        let _ = f.set_modified(SystemTime::now());
    }
    true
}

/// Keeps `object` for the next build. In one step, so another build never
/// sees half of it; when it can't be written, the next one compiles again.
fn keep(object: &Path, kept: &Path) {
    let fresh = kept.with_extension(format!("tmp{}", std::process::id()));
    if fs::copy(object, &fresh).is_err() || fs::rename(&fresh, kept).is_err() {
        let _ = fs::remove_file(&fresh);
        return;
    }
    if let Some(dir) = kept.parent() {
        tidy(dir, MOST_FILES, MOST_BYTES);
    }
}

fn tidy(dir: &Path, most_files: usize, most_bytes: u64) {
    let Ok(all) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = all
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut bytes: u64 = files.iter().map(|f| f.1).sum();
    let mut n = files.len();
    if n <= most_files && bytes <= most_bytes {
        return;
    }
    files.sort();
    for (_, size, path) in files {
        if n <= most_files / 4 * 3 && bytes <= most_bytes / 4 * 3 {
            return;
        }
        let _ = fs::remove_file(path);
        n -= 1;
        bytes -= size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_forgets_what_was_used_longest_ago() {
        let dir = std::env::temp_dir().join(format!("binx-units-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for i in 0..9u64 {
            let p = dir.join(format!("{i}.o"));
            fs::write(&p, [0; 10]).unwrap();
            let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 - i);
            let f = fs::File::options().append(true).open(&p).unwrap();
            f.set_modified(at).unwrap();
        }
        let left = || {
            let mut names: Vec<String> = fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names.join(" ")
        };
        tidy(&dir, 9, 90);
        assert_eq!(left(), "0.o 1.o 2.o 3.o 4.o 5.o 6.o 7.o 8.o");
        tidy(&dir, 8, 90);
        assert_eq!(left(), "0.o 1.o 2.o 3.o 4.o 5.o");
        // By size: 0.o is used again, and the others are older.
        assert!(take(&dir.join("5.o"), &dir.join("used")));
        fs::remove_file(dir.join("used")).unwrap();
        tidy(&dir, 100, 40);
        assert_eq!(left(), "0.o 1.o 5.o");
        fs::remove_dir_all(&dir).unwrap();
    }
}

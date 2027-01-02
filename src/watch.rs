//! `binx run --watch`: rebuild and restart the program when a file changes,
//! like `cargo watch`, Go's `air` or `deno run --watch`.
//!
//! The program is built by a second binx (`binx __build-run`), so an error
//! in your code is shown and the watch goes on, waiting for the fix. A
//! running program is asked to stop with SIGTERM, which a BinX program
//! answers by finishing what it's doing (see "Stopping" in the concurrency
//! docs), then stopped for good after 3 seconds.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use crate::{fail, pkg};

const POLL: Duration = Duration::from_millis(300);

/// Set when the watch itself is asked to stop (Ctrl-C, `kill`, a closed
/// terminal): it then stops the program too, so no server is left behind.
static STOPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    STOPPING.store(true, Ordering::SeqCst);
}

extern "C" {
    // The C library's `signal`: binx has no dependencies for one call.
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;
const GRACE: Duration = Duration::from_secs(3);

/// The files that matter: every `.bx` file and `binx.json` under `root`, and
/// what is in a folder `c` (C code, src/native.rs), with when each last changed and its size.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (SystemTime, u64)> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                // Hidden folders, vendored copies and build output aren't yours.
                if !name.starts_with('.')
                    && !["target", "node_modules", "vendor"].contains(&name.as_str())
                {
                    dirs.push(path);
                }
            } else if name.ends_with(".bx")
                || name == pkg::MANIFEST
                || path
                    .strip_prefix(root)
                    .is_ok_and(|p| p.iter().any(|part| part == crate::native::FOLDER))
            {
                let changed = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                out.insert(path, (changed, meta.len()));
            }
        }
    }
    out
}

/// What changed between two snapshots, for the message.
fn changed(
    before: &BTreeMap<PathBuf, (SystemTime, u64)>,
    now: &BTreeMap<PathBuf, (SystemTime, u64)>,
    root: &Path,
) -> Vec<String> {
    let mut out = Vec::new();
    for (p, v) in now {
        if before.get(p) != Some(v) {
            out.push(p.strip_prefix(root).unwrap_or(p).display().to_string());
        }
    }
    for p in before.keys() {
        if !now.contains_key(p) {
            out.push(format!(
                "{} (removed)",
                p.strip_prefix(root).unwrap_or(p).display()
            ));
        }
    }
    out
}

/// From here on, being asked to stop is noted (`asked_to_stop`), not obeyed
/// at once: the program that was started must be stopped first.
pub fn listen_for_stop() {
    for sig in [SIGHUP, SIGINT, SIGTERM] {
        // SAFETY: the handler only stores to an atomic.
        unsafe { signal(sig, on_signal) };
    }
}

pub fn asked_to_stop() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

/// Ends the watch, and the program with it.
fn leave(child: &mut Option<Child>, out_dir: &Path) -> ! {
    if let Some(mut c) = child.take() {
        stop(&mut c);
    }
    let _ = fs::remove_dir_all(out_dir);
    std::process::exit(0);
}

/// Asks the program to stop, and makes sure it has.
pub fn stop(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    // (Not the program `kill`: small containers don't have it.)
    // SAFETY: a plain system call, about a child that wasn't waited for yet.
    unsafe { crate::kill(child.id() as i32, SIGTERM) };
    let start = Instant::now();
    while start.elapsed() < GRACE {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        sleep(Duration::from_millis(50));
    }
    eprintln!(
        "binx: the program didn't stop within {} seconds of SIGTERM: stopped it",
        GRACE.as_secs()
    );
    let _ = child.kill();
    let _ = child.wait();
}

/// `binx run --watch [options] <file.bx> [program args...]`: `opts` are the
/// run options as typed (passed on to the build).
pub fn run(opts: &[String], file: &Path, prog_args: &[String]) {
    if !file.is_file() {
        fail(format!("cannot read {}: no such file", file.display()));
    }
    let file = file
        .canonicalize()
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
    let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    // The project's folder (where binx.json is), else the file's.
    let root = dir
        .ancestors()
        .find(|d| d.join(pkg::MANIFEST).is_file())
        .unwrap_or(&dir)
        .to_path_buf();
    let me = crate::update::me().unwrap_or_else(|e| fail(format!("cannot find this binx: {e}")));
    let out_dir = crate::temp_dir();

    let mut files = snapshot(&root);
    let shown_root = std::env::current_dir()
        .ok()
        .and_then(|cwd| {
            root.strip_prefix(&cwd)
                .ok()
                .map(|p| p.display().to_string())
        })
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| {
            if root == std::env::current_dir().unwrap_or_default() {
                ".".into()
            } else {
                root.display().to_string()
            }
        });
    eprintln!(
        "binx: watching {} file{} in {shown_root} (Ctrl-C to stop)",
        files.len(),
        if files.len() == 1 { "" } else { "s" }
    );
    let name = file
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    listen_for_stop();
    let mut child: Option<Child> = None;
    let mut ended = false;
    let mut turn = 0u32;
    loop {
        // Build a new copy; only a copy that built replaces the running one,
        // so a save with a mistake leaves the last good version serving.
        turn += 1;
        let exe = out_dir.join(format!(
            "{}-{turn}",
            file.file_stem().unwrap_or_default().to_string_lossy()
        ));
        let built = Command::new(&me)
            .arg("__build-run")
            .args(opts)
            .arg(&file)
            .arg(&exe)
            .status()
            .is_ok_and(|s| s.success());
        // Ctrl+C while it was building: there's no mistake to fix, and nothing to start.
        // It goes to the build too, which on a busy computer may be gone before we hear of it.
        for _ in 0..10 {
            if built || asked_to_stop() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if asked_to_stop() {
            leave(&mut child, &out_dir);
        }
        if built {
            if let Some(mut c) = child.take() {
                stop(&mut c);
            }
            ended = false;
            // Named after the file, so `binx top` shows `app`.
            let mut cmd = Command::new(&exe);
            crate::child::ends_with_binx(&mut cmd, crate::child::End::Asked);
            match cmd.arg0(&name).args(prog_args).spawn() {
                Ok(c) => child = Some(c),
                Err(e) => eprintln!("binx: cannot run the program: {e}"),
            }
        } else if child.is_some() && !ended {
            eprintln!("binx: fix the error and save; the last version that built keeps running");
        } else {
            eprintln!("binx: fix the error and save: the watch goes on");
        }
        // Old copies go, once a new one runs.
        if let (true, Ok(entries)) = (built, fs::read_dir(&out_dir)) {
            for e in entries.flatten() {
                if e.path() != exe {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        // Wait for a change (noting when the program ends on its own).
        let what = loop {
            sleep(POLL);
            if asked_to_stop() {
                leave(&mut child, &out_dir);
            }
            if let Some(c) = child.as_mut() {
                if !ended {
                    if let Ok(Some(status)) = c.try_wait() {
                        ended = true;
                        let how = match status.code() {
                            Some(0) => "the program ended".to_string(),
                            Some(n) => format!("the program ended with status {n}"),
                            None => "the program was stopped".to_string(),
                        };
                        eprintln!("binx: {how}; waiting for a change");
                    }
                }
            }
            let now = snapshot(&root);
            if now != files {
                // Editors often save in a few steps: let them finish.
                sleep(Duration::from_millis(100));
                let settled = snapshot(&root);
                let what = changed(&files, &settled, &root);
                files = settled;
                if !what.is_empty() {
                    break what;
                }
            }
        };
        let list = if what.len() > 3 {
            format!("{} and {} more", what[..3].join(", "), what.len() - 3)
        } else {
            what.join(", ")
        };
        eprintln!("\nbinx: {list} changed: rebuilding");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_new_changed_and_removed_files() {
        let d = std::env::temp_dir().join(format!("binx-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("lib")).unwrap();
        fs::create_dir_all(d.join(".git")).unwrap();
        fs::write(d.join("app.bx"), "a").unwrap();
        fs::write(d.join("lib/tax.bx"), "b").unwrap();
        fs::create_dir_all(d.join("lib/c")).unwrap();
        fs::write(d.join("lib/c/tax.c"), "b").unwrap();
        fs::write(d.join("lib/notes.txt"), "b").unwrap();
        fs::write(d.join(".git/x.bx"), "hidden").unwrap();
        fs::write(d.join("notes.txt"), "not code").unwrap();
        let a = snapshot(&d);
        assert_eq!(a.len(), 3);
        fs::write(d.join("lib/tax.bx"), "bb").unwrap();
        fs::write(d.join("lib/c/tax.c"), "bb").unwrap();
        fs::write(d.join("lib/notes.txt"), "bb").unwrap();
        fs::remove_file(d.join("app.bx")).unwrap();
        fs::write(d.join("new.bx"), "c").unwrap();
        let b = snapshot(&d);
        let mut c = changed(&a, &b, &d);
        c.sort();
        assert_eq!(
            c,
            ["app.bx (removed)", "lib/c/tax.c", "lib/tax.bx", "new.bx"]
        );
        let _ = fs::remove_dir_all(&d);
    }
}

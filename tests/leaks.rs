//! Every example program, compiled and run under macOS's `leaks` checker
//! with the system allocator (BINX_SYSTEM_MALLOC=1, so the checker sees each
//! block), must end with zero leaks: including the ones where processes
//! crash, are stopped, or run out of their memory limit. docs/memory.md
//! promises it. macOS only (`leaks` is part of its developer tools).

mod skip;

use skip::skip;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Runs `cmd` (in its own process group, output to `out`) for at most
/// `limit`: past it, the whole group is killed and `None` is returned. A
/// `leaks` that can't attach, or a program waiting forever, then fails the
/// test with its name instead of hanging the run until CI gives up.
fn run_within(cmd: &mut Command, out: &Path, limit: Duration) -> Option<String> {
    let file = fs::File::create(out).unwrap();
    let mut child = cmd
        .stdout(file)
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            return Some(fs::read_to_string(out).unwrap_or_default());
        }
        if start.elapsed() > limit {
            let _ = Command::new("kill")
                .args(["-9", &format!("-{}", child.id())])
                .status();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Examples that can't be built on purpose: `dump` is refused by `binx
/// build`, and a module without `main`.
fn buildable(path: &Path, src: &str) -> bool {
    let has_main = src.contains("fn main(");
    let has_dump = src.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("dump(") || t.starts_with("dd(")
    });
    has_main && !has_dump && path.extension().is_some_and(|e| e == "bx")
}

fn check(binx: &str, dir: &Path, file: &Path) -> Result<(), String> {
    let name = file.file_stem().unwrap().to_string_lossy().into_owned();
    let src = fs::read_to_string(file).unwrap();
    if !buildable(file, &src) {
        return Ok(());
    }
    let exe = dir.join(&name);
    let o = Command::new(binx)
        .arg("build")
        .arg(file)
        .arg("-o")
        .arg(&exe)
        .current_dir(file.parent().unwrap())
        .output()
        .unwrap();
    if !o.status.success() {
        return Err(format!(
            "{name}: build failed: {}",
            String::from_utf8_lossy(&o.stderr)
        ));
    }
    // Now and then `leaks` ends without a report on a busy machine: it's
    // asked twice, and what it said is in the message.
    let mut said = String::new();
    for _ in 0..2 {
        let mut cmd = Command::new("leaks");
        cmd.args(["--atExit", "--"]).arg(&exe);
        cmd.current_dir(file.parent().unwrap());
        cmd.env("BINX_SYSTEM_MALLOC", "1");
        for line in src.lines() {
            if let Some(kv) = line.strip_prefix("// test-env: ") {
                if let Some((k, v)) = kv.split_once('=') {
                    cmd.env(k.trim(), v.trim());
                }
            }
        }
        let Some(text) = run_within(
            &mut cmd,
            &dir.join(format!("{name}.leaks")),
            Duration::from_secs(180),
        ) else {
            return Err(format!(
                "{name}: still running after 3 minutes under `leaks`"
            ));
        };
        match text
            .lines()
            .find(|l| l.contains(" leaks for ") || l.contains(" leak for "))
        {
            Some(l) if l.contains(": 0 leaks for") => return Ok(()),
            Some(l) => return Err(format!("{name}: {l}")),
            None => said = text,
        }
    }
    Err(format!(
        "{name}: no report from leaks, twice. It said:\n{said}"
    ))
}

#[test]
fn every_example_ends_with_no_leaks() {
    if !cfg!(target_os = "macos") || Command::new("leaks").arg("--help").output().is_err() {
        skip("leaks", "needs macOS's `leaks`");
        return;
    }
    let dir = std::env::temp_dir().join(format!("binx-leaks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Some machines (CI runners among them) don't let `leaks` inspect
    // other programs: it then waits forever. A tiny program first says
    // whether it works here.
    let probe = dir.join("probe.bx");
    fs::write(&probe, "fn main() {\n  print(\"ok\")\n}\n").unwrap();
    let exe = dir.join("probe");
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("build")
        .arg(&probe)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let works = run_within(
        Command::new("leaks").args(["--atExit", "--"]).arg(&exe),
        &dir.join("probe.leaks"),
        Duration::from_secs(60),
    )
    .is_some_and(|t| t.contains(": 0 leaks for"));
    if !works {
        let _ = fs::remove_dir_all(&dir);
        skip("leaks", "`leaks` can't inspect programs on this machine");
        return;
    }
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut files: Vec<PathBuf> = fs::read_dir(&examples)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bx"))
        .collect();
    files.sort();
    let queue = Arc::new(Mutex::new(files));
    let failures = Arc::new(Mutex::new(Vec::new()));
    let mut threads = Vec::new();
    for _ in 0..6 {
        let (queue, failures, dir) = (queue.clone(), failures.clone(), dir.clone());
        threads.push(std::thread::spawn(move || loop {
            let Some(f) = queue.lock().unwrap().pop() else {
                break;
            };
            if let Err(e) = check(env!("CARGO_BIN_EXE_binx"), &dir, &f) {
                failures.lock().unwrap().push(e);
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    let _ = fs::remove_dir_all(&dir);
    let f = failures.lock().unwrap();
    assert!(f.is_empty(), "leaks found:\n{}", f.join("\n"));
}

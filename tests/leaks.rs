//! Every example program, compiled and run under macOS's `leaks` checker
//! with the system allocator (BINX_SYSTEM_MALLOC=1, so the checker sees each
//! block), must end with zero leaks: including the ones where processes
//! crash, are stopped, or run out of their memory limit. docs/memory.md
//! promises it. macOS only (`leaks` is part of its developer tools).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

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
    let out = cmd.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    match text
        .lines()
        .find(|l| l.contains(" leaks for ") || l.contains(" leak for "))
    {
        Some(l) if l.contains(": 0 leaks for") => Ok(()),
        Some(l) => Err(format!("{name}: {l}")),
        None => Err(format!("{name}: no report from leaks")),
    }
}

#[test]
fn every_example_ends_with_no_leaks() {
    if !cfg!(target_os = "macos") || Command::new("leaks").arg("--help").output().is_err() {
        eprintln!("skipped: needs macOS's `leaks`");
        return;
    }
    let dir = std::env::temp_dir().join(format!("binx-leaks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

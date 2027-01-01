//! Attacks on the sandbox (tests/sandbox/attacks.c): what C code that was
//! taken over could try, from reading a file through a link to stopping
//! another program. Each runs without the sandbox first, where it must work,
//! or its failure inside would prove nothing; then inside, where it must fail.
//!
//! Compiled with runtime/sandbox.c itself, so every change to the sandbox
//! faces all of them, on every system.

mod skip;

use skip::skip;
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The signal of a system call the filter kills for: 31 on Linux, 12 on macOS.
const SIGSYS: i32 = if cfg!(target_os = "linux") { 31 } else { 12 };

struct Attack {
    name: String,
    /// Allowed when the sandbox allows the network.
    net: bool,
    /// Some systems can't do it even without a sandbox.
    maybe: bool,
}

fn compile(dir: &Path, name: &str, flags: &[&str]) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let exe = dir.join(name);
    let o = Command::new("cc")
        .args(["-O1", "-w"])
        .args(flags)
        .arg("-I")
        .arg(root.join("runtime"))
        .arg(root.join("tests/sandbox/attacks.c"))
        .args(if cfg!(target_os = "macos") {
            &["-framework", "Security", "-framework", "CoreFoundation"][..]
        } else {
            &["-lpthread"]
        })
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

fn list(exe: &Path) -> Vec<Attack> {
    let o = Command::new(exe).arg("list").output().unwrap();
    String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .map(|l| {
            let mut words = l.split_whitespace();
            let name = words.next().unwrap().to_string();
            let notes: Vec<&str> = words.collect();
            Attack {
                name,
                net: notes.contains(&"net"),
                maybe: notes.contains(&"maybe"),
            }
        })
        .collect()
}

/// Tries one attack in a folder of its own: did it get through? None: this
/// system can't enforce the sandbox, and the program refused to start.
fn try_it(exe: &Path, dir: &Path, name: &str, sandbox: &str) -> Option<bool> {
    let d = dir.join(format!("{name}-{sandbox}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    let o = Command::new(exe)
        .args([name, sandbox])
        .current_dir(&d)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    let err = String::from_utf8_lossy(&o.stderr);
    match out.lines().last() {
        Some("worked") => Some(true),
        Some("failed") => Some(false),
        // Killed by the sandbox on the spot (32-bit calls on x86-64).
        _ if sandbox == "on" && o.status.signal() == Some(SIGSYS) => Some(false),
        _ if sandbox == "on" && err.contains("can't be enforced on this system") => {
            // Only an emulated Intel Linux may lack it.
            assert!(
                cfg!(all(target_os = "linux", target_arch = "x86_64")),
                "must be enforced here: {err}"
            );
            None
        }
        _ => panic!("{name} ({sandbox}): no answer: {:?} {out}{err}", o.status),
    }
}

#[test]
fn every_attack_works_outside_the_sandbox_and_fails_inside() {
    let dir = std::env::temp_dir().join(format!("binx-attacks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // No network, the network, and (Linux) an older kernel's file rules.
    let mut builds = vec![
        ("no network", compile(&dir, "closed", &["-DNET=0"]), false),
        ("with network", compile(&dir, "open", &["-DNET=1"]), true),
    ];
    if cfg!(target_os = "linux") {
        let old = compile(&dir, "old", &["-DNET=0", "-DFAKE_ABI=2"]);
        builds.push(("Linux 5.19's rules", old, false));
    }

    let mut problems = Vec::new();
    let mut tried = 0;
    for a in list(&builds[0].1) {
        if try_it(&builds[0].1, &dir, &a.name, "off") != Some(true) {
            if a.maybe {
                println!("{}: not possible on this system", a.name);
            } else {
                problems.push(format!("{}: doesn't work without the sandbox", a.name));
            }
            continue;
        }
        tried += 1;
        for (what, exe, network) in &builds {
            let Some(through) = try_it(exe, &dir, &a.name, "on") else {
                skip("sandbox", "the sandbox can't be enforced on this system");
                return;
            };
            let allowed = a.net && *network;
            if through && !allowed {
                problems.push(format!("{} ({what}): GOT OUT of the sandbox", a.name));
            } else if !through && allowed {
                problems.push(format!("{} ({what}): refused, but allowed", a.name));
            }
        }
    }
    println!("{tried} attacks tried");
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    let _ = fs::remove_dir_all(&dir);
}

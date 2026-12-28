//! `--sanitize address|thread|undefined` needs a C compiler whose sanitizers
//! work on this computer. They don't always: with Xcode's clang 17 on macOS 27
//! even an empty C program built with `-fsanitize=address` freezes at its
//! start, and so did every program and test of BinX, without a word.
//!
//! So each compiler is first tried on an empty C program, and the first one
//! that works is used. The answer is kept in BinX's folder.

use crate::{child, fail, pkg, sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

/// How long an empty C program may take to start and end: seconds even on a
/// busy computer, where one that froze never does.
const LIMIT: Duration = Duration::from_secs(20);

/// The compiler for `--sanitize <names>`: the one `CC` names, or the first
/// that works of `cc` and Homebrew's.
pub fn compiler(names: &str, chosen: Option<String>) -> String {
    static FOUND: OnceLock<String> = OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let all = match &chosen {
            Some(c) => vec![c.clone()],
            None => candidates(),
        };
        let Some(cc) = choose(&all, names, &pkg::home(), LIMIT) else {
            fail(refusal(&all, names, cfg!(target_os = "macos")));
        };
        if cc != all[0] {
            eprintln!(
                "note: `{}` can't check programs with {names} on this computer (an empty C program fails too), so this uses {cc}",
                all[0]
            );
        }
        cc
    });
    found.clone()
}

fn candidates() -> Vec<String> {
    let others: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/opt/llvm/bin/clang",
            "/usr/local/opt/llvm/bin/clang",
        ]
    } else {
        &["/usr/bin/clang"]
    };
    let mut all = vec!["cc".to_string()];
    let there = others.iter().filter(|p| Path::new(p).is_file());
    all.extend(there.map(|p| p.to_string()));
    all
}

fn refusal(tried: &[String], names: &str, mac: bool) -> String {
    let tried: Vec<String> = tried.iter().map(|c| format!("`{c}`")).collect();
    let how = if mac {
        "install another C compiler with `brew install llvm`, which BinX then finds by itself, or name one with CC=/path/to/clang"
    } else {
        "install its library (Debian, Ubuntu: `libasan`, `libtsan` or `libubsan`; Alpine has none) or clang. In Docker, `thread` needs `--security-opt seccomp=unconfined`; on Ubuntu 24.04, `sudo sysctl vm.mmap_rnd_bits=28`"
    };
    format!(
        "--sanitize {names} doesn't work with this computer's C compiler: an empty C program built by {} with it fails or freezes too\n  help: {how}",
        tried.join(" and ")
    )
}

/// The first of these compilers whose empty C program runs with these
/// sanitizers. It's remembered, until a compiler or the system changes: one
/// whose programs freeze takes `limit` to find out.
fn choose(all: &[String], names: &str, home: &Path, limit: Duration) -> Option<String> {
    let said = |cmd: &mut Command| cmd.output().map(|o| o.stdout).unwrap_or_default();
    let mut h = sha256::Sha256::new();
    h.update(names.as_bytes());
    h.update(&said(Command::new("uname").arg("-r")));
    for cc in all {
        h.update(format!("\0{cc}\0").as_bytes());
        h.update(&said(Command::new(cc).arg("--version")));
    }
    let known = home
        .join("cache")
        .join(format!("sanitizer-{}", &h.hex()[..16]));
    let kept = std::fs::read_to_string(&known).unwrap_or_default();
    if all.contains(&kept) {
        return Some(kept);
    }
    let dir = std::env::temp_dir().join(format!("binx-sanitizer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let found = all.iter().find(|cc| runs(cc, names, &dir, limit)).cloned();
    let _ = std::fs::remove_dir_all(&dir);
    if let Some(cc) = &found {
        let _ = std::fs::create_dir_all(home.join("cache"));
        let _ = std::fs::write(&known, cc);
    }
    found
}

fn runs(cc: &str, names: &str, dir: &Path, limit: Duration) -> bool {
    let (source, exe): (PathBuf, PathBuf) = (dir.join("empty.c"), dir.join("empty"));
    if std::fs::write(&source, "int main(void) { return 0; }\n").is_err() {
        return false;
    }
    let quiet = |cmd: &mut Command| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        child::within(cmd, limit).is_some_and(|s| s.success())
    };
    let mut build = Command::new(cc);
    build
        .arg(format!("-fsanitize={names}"))
        .arg("-o")
        .arg(&exe)
        .arg(&source);
    quiet(&mut build) && quiet(&mut Command::new(&exe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    /// A compiler whose programs do `body`.
    fn fake(dir: &Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\nprintf '#!/bin/sh\\n{body}\\n' > \"$3\"\nchmod +x \"$3\"\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_compiler_whose_programs_freeze_is_not_used() {
        let dir = std::env::temp_dir().join(format!("binx-sanitizers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let second = Duration::from_secs(1);

        let frozen = fake(&dir, "frozen", "exec sleep 60");
        let crash = fake(&dir, "crash", "exit 1");
        let good = fake(&dir, "good", "exit 0");
        let missing = "/no/such/compiler".to_string();
        let start = Instant::now();
        let one = |cc: &String| choose(std::slice::from_ref(cc), "address", &dir, second);
        assert_eq!(one(&frozen), None);
        assert_eq!(one(&crash), None);
        assert_eq!(one(&missing), None);
        assert!(start.elapsed() < Duration::from_secs(30));

        // The first that works is remembered: nothing is tried again.
        let all = [frozen, missing, good.clone()];
        assert_eq!(choose(&all, "address", &dir, LIMIT / 4), Some(good.clone()));
        fake(&dir, "good", "exec sleep 60");
        assert_eq!(choose(&all, "address", &dir, second), Some(good));
        assert_eq!(
            choose(&all, "thread", &dir, second),
            None,
            "another sanitizer"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_to_install() {
        let tried = ["cc".to_string(), "/usr/bin/clang".to_string()];
        let mac = refusal(&tried, "address", true);
        assert!(mac.contains("built by `cc` and `/usr/bin/clang`"), "{mac}");
        assert!(mac.contains("brew install llvm"), "{mac}");
        assert!(refusal(&tried, "thread", false).contains("libtsan"));
        assert_eq!(candidates()[0], "cc");
    }
}

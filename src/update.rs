//! Keeping binx up to date: `binx self-update`, and a one-line note when a
//! newer version is out.
//!
//! Releases are on GitHub (binx-lang/compiler): each has one file per
//! platform, `binx-<os>-<arch>` (the whole compiler: its runtime and
//! standard library are inside), and next to it `binx-<os>-<arch>.sha256`.
//! `BINX_RELEASES_URL` points elsewhere (a mirror, or a file:// URL in the
//! tests); it answers like GitHub's "latest release" API.
//!
//! The note never slows a command down: a command reads what the last check
//! found (in ~/.binx/update-check), and when that's over a day old it starts
//! a new check in the background, for next time. No note, and no check, in
//! CI, when stderr isn't a terminal, with BINX_NO_UPDATE_CHECK=1, or for a
//! binx built from source (it updates with git).
//!
//! Only a release build (`ci/release.sh` builds with BINX_RELEASE=1) ever
//! replaces itself: any other binx is a build from source, wherever it is.
//! BINX_SELF_UPDATE_ANY=1 lets a source build replace itself, for testing
//! self-update.

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::jsonv::{self, J};
use crate::sha256::Sha256;
use crate::{fail, pkg, waiting, VERSION};

const RELEASES: &str = "https://api.github.com/repos/binx-lang/compiler/releases/latest";
const DAY: u64 = 24 * 60 * 60;

/// This computer's release file name.
fn asset() -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "linux" => "linux",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return None,
    };
    Some(format!("binx-{os}-{arch}"))
}

/// `0.10.2` → [0, 10, 2], for comparing; a leading `v` is fine.
fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| p.len() == 3)
}

fn newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn fetch(url: &str, out: Option<&Path>, timeout: u32) -> Result<Vec<u8>, String> {
    if pkg::offline() {
        return Err(format!(
            "binx is offline (--offline), so it doesn't download {url}"
        ));
    }
    let _w = waiting::on(format!("downloading {}", waiting::address(url)));
    let mut c = Command::new("curl");
    c.args(["-fsSL", "--max-time", &timeout.to_string()])
        .args(["-H", "Accept: application/vnd.github+json"])
        .args(["-H", &format!("User-Agent: binx/{VERSION}")]);
    if let Some(o) = out {
        c.arg("-o").arg(o);
    }
    let o = c
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "downloading needs `curl`, which isn't installed (`sudo apt install curl`, `apk add curl`)".to_string())?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr)
            .trim()
            .replace("curl: ", "");
        return Err(format!("cannot download {url}: {why}"));
    }
    Ok(o.stdout)
}

struct Release {
    version: String,
    /// This computer's file, and its checksum file.
    urls: Option<(String, String)>,
}

fn latest(timeout: u32) -> Result<Release, String> {
    let url = std::env::var("BINX_RELEASES_URL").unwrap_or_else(|_| RELEASES.to_string());
    let body = fetch(&url, None, timeout)?;
    let j = jsonv::parse(&String::from_utf8_lossy(&body))
        .map_err(|e| format!("the release list from {url} isn't valid JSON: {e}"))?;
    let tag = j.get("tag_name").and_then(J::str).unwrap_or_default();
    let version = tag.trim_start_matches('v').to_string();
    if parse_version(&version).is_none() {
        return Err(format!(
            "the latest release's version (`{tag}`) isn't like 1.2.3"
        ));
    }
    let url_of = |name: &str| -> Option<String> {
        let J::Arr(assets) = j.get("assets")? else {
            return None;
        };
        assets
            .iter()
            .find(|a| a.get("name").and_then(J::str) == Some(name))
            .and_then(|a| a.get("browser_download_url").and_then(J::str))
            .map(str::to_string)
    };
    let urls = asset().and_then(|a| Some((url_of(&a)?, url_of(&format!("{a}.sha256"))?)));
    Ok(Release { version, urls })
}

/// Where this binx is, and whether it was built from source (not by
/// ci/release.sh): that one updates with git, not from releases.
fn this_exe() -> (PathBuf, bool) {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|e| fail(format!("cannot find this binx's own file: {e}")));
    let any = std::env::var_os("BINX_SELF_UPDATE_ANY").is_some_and(|v| v == "1");
    (exe, option_env!("BINX_RELEASE").is_none() && !any)
}

pub fn self_update(args: &[String]) {
    let mut check_only = false;
    for a in args {
        match a.as_str() {
            "--check" => check_only = true,
            _ => crate::usage(),
        }
    }
    let (exe, from_source) = this_exe();
    let r = latest(20).unwrap_or_else(|e| fail(e));
    remember(&r.version);
    if !newer(&r.version, VERSION) {
        eprintln!("ok: binx {VERSION} is the newest");
        return;
    }
    eprintln!("binx {} is out (you have {VERSION})", r.version);
    if check_only {
        eprintln!("run `binx self-update` to install it");
        return;
    }
    if from_source {
        fail(format!(
            "this binx was built from source ({}): update it with `git pull` and `cargo build --release` instead",
            exe.display()
        ));
    }
    let Some((bin_url, sum_url)) = r.urls else {
        fail(format!(
            "release {} has no binx for this computer ({}): build it from source",
            r.version,
            asset().unwrap_or_else(|| format!(
                "{} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
        ))
    };
    // Downloaded next to this binx, so the swap is one rename.
    let new = exe.with_file_name(".binx-update");
    let _ = fs::remove_file(&new);
    let cleanup = |msg: String| -> ! {
        let _ = fs::remove_file(&new);
        fail(msg)
    };
    // Asked before the download: curl only says "failure writing output".
    if let Err(e) = fs::write(&new, "") {
        fail(format!(
            "cannot write in {} ({e}): if it's a system folder, run `sudo binx self-update`",
            exe.parent().unwrap_or(Path::new("/")).display()
        ));
    }
    eprintln!("downloading {bin_url}");
    fetch(&bin_url, Some(&new), 600).unwrap_or_else(|e| cleanup(e));
    let sum = fetch(&sum_url, None, 60).unwrap_or_else(|e| cleanup(e));
    let want = String::from_utf8_lossy(&sum)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let bytes = fs::read(&new).unwrap_or_else(|e| cleanup(e.to_string()));
    let mut h = Sha256::new();
    h.update(&bytes);
    let got = h.hex();
    if got != want {
        cleanup(format!(
            "the download's checksum doesn't match (expected {want}, got {got}): nothing was changed"
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&new, fs::Permissions::from_mode(0o755));
    }
    // It must run, and be the version the release says, before it replaces
    // the binx you have.
    let v = Command::new(&new).arg("--version").output();
    let says = v
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    if !says.starts_with(&format!("binx {} ", r.version)) {
        cleanup(format!(
            "the downloaded binx doesn't run here (it said {:?}): nothing was changed",
            says.trim()
        ));
    }
    fs::rename(&new, &exe).unwrap_or_else(|e| {
        cleanup(format!(
            "cannot replace {} ({e}): if it's in a system folder, run `sudo binx self-update`",
            exe.display()
        ))
    });
    eprintln!("updated binx {VERSION} → {} ({})", r.version, exe.display());
    eprintln!("what's new: https://github.com/binx-lang/compiler/blob/main/CHANGELOG.md");
}

fn cache() -> PathBuf {
    pkg::home().join("update-check")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn remember(latest: &str) {
    let _ = fs::create_dir_all(pkg::home());
    let _ = fs::write(cache(), format!("{}\n{latest}\n", now()));
}

/// The hidden `binx __update-check`: what a command starts in the
/// background once a day.
pub fn background_check() {
    if let Ok(r) = latest(10) {
        remember(&r.version);
    } else {
        // Try again tomorrow, not on every command.
        let known = fs::read_to_string(cache()).unwrap_or_default();
        remember(known.lines().nth(1).unwrap_or(VERSION));
    }
}

/// The note at the start of a command, when a newer binx is out.
pub fn notice() {
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0");
    let forced = env("BINX_UPDATE_CHECK");
    if env("BINX_NO_UPDATE_CHECK")
        || env("CI")
        || (!forced && !std::io::stderr().is_terminal())
        || pkg::offline()
        || pkg::project_offline()
    {
        return;
    }
    let (_, from_source) = this_exe();
    if from_source && !forced {
        return;
    }
    let text = fs::read_to_string(cache()).unwrap_or_default();
    let mut lines = text.lines();
    let checked: u64 = lines.next().and_then(|l| l.parse().ok()).unwrap_or(0);
    if let Some(l) = lines.next().filter(|l| newer(l, VERSION)) {
        eprintln!("note: binx {l} is out (you have {VERSION}): run `binx self-update`");
    }
    if now().saturating_sub(checked) > DAY {
        // Marked now, so two commands at once don't both check.
        remember(text.lines().nth(1).unwrap_or(VERSION));
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe)
                .arg("__update-check")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0.0", "0.99.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("nonsense", "0.1.0"));
        assert!(!newer("1.0", "0.1.0"));
    }
}

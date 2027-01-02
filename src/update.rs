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
//! A small new version (the last number: 0.1.1 after 0.1.0) changes nothing that a
//! program uses, so that same check installs it by itself, a day after it came out,
//! and the next command says so. That day is there for a release that's wrong, or that
//! somebody else made: there's time to take it back. It counts from the day of the files
//! too, since a file of an old release can be exchanged. Not with BINX_NO_AUTO_UPDATE=1,
//! not for an administrator (root), and never where there's no note.
//!
//! Only a release build (`ci/release.sh` builds with BINX_RELEASE=1) ever
//! replaces itself: any other binx is a build from source, wherever it is.
//! BINX_SELF_UPDATE_ANY=1 lets a source build replace itself, for testing
//! self-update.

use std::fs;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::jsonv::{self, J};
use crate::sha256::Sha256;
use crate::{fail, pkg, waiting, VERSION};

const RELEASES: &str = "https://api.github.com/repos/binx-lang/compiler/releases/latest";
const DAY: u64 = 24 * 60 * 60;

/// Where what each version changes is written.
fn whats_new(version: &str) -> String {
    format!("https://github.com/binx-lang/compiler/releases/tag/v{version}")
}

/// This binx's own file. On Linux, one that was replaced while it ran is "binx (deleted)":
/// the one in its place is meant.
pub fn me() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if !exe.exists() {
        if let Some(there) = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
            return Ok(PathBuf::from(there));
        }
    }
    Ok(exe)
}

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
    // What begins encrypted stays so: no redirect leads to an address that anybody on
    // the way could answer for.
    if url.starts_with("https://") {
        c.args(["--proto", "=https", "--tlsv1.2"]);
    }
    c.args(["-fsSL", "--max-time", &timeout.to_string()])
        .args(["-H", "Accept: application/vnd.github+json"])
        .args(["-H", &format!("User-Agent: binx/{VERSION}")]);
    if let Some(o) = out {
        c.arg("-o").arg(o);
    }
    let o = c
        .args(["--url", url])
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

/// A version after `current` that only the last number tells apart.
fn small_step(latest: &str, current: &str) -> bool {
    newer(latest, current)
        && matches!(
            (parse_version(latest), parse_version(current)),
            (Some(l), Some(c)) if l[..2] == c[..2]
        )
}

/// "2027-01-01T20:28:00Z" in seconds since 1970.
fn seconds(text: &str) -> Option<u64> {
    let t = text.strip_suffix('Z')?;
    let (day, clock) = t.split_once('T')?;
    let n = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())?
    };
    let d: Vec<i64> = day.split('-').map(n).collect::<Option<_>>()?;
    let c: Vec<i64> = clock.split(':').map(n).collect::<Option<_>>()?;
    let (&[y, m, d], &[h, min, s]) = (d.as_slice(), c.as_slice()) else {
        return None;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    // Days since 1970, with the year beginning in March (Howard Hinnant's way).
    let y = if m <= 2 { y - 1 } else { y };
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = y * 365 + y / 4 - y / 100 + y / 400 + of_year - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + s).ok()
}

struct Release {
    version: String,
    /// When it came out, or one of this computer's files was put there, whichever was
    /// later, in seconds since 1970.
    out: Option<u64>,
    /// This computer's file, and its checksum file.
    urls: Option<(String, String)>,
}

fn latest(timeout: u32) -> Result<Release, String> {
    let mirror = std::env::var("BINX_RELEASES_URL").ok();
    let url = mirror.as_deref().unwrap_or(RELEASES);
    let body = fetch(url, None, timeout)?;
    let j = jsonv::parse(&String::from_utf8_lossy(&body))
        .map_err(|e| format!("the release list from {url} isn't valid JSON: {e}"))?;
    let tag = j.get("tag_name").and_then(J::str).unwrap_or_default();
    let version = tag.trim_start_matches('v').to_string();
    if parse_version(&version).is_none() {
        return Err(format!(
            "the latest release's version (`{tag}`) isn't like 1.2.3"
        ));
    }
    let file = |name: &str| -> Option<&J> {
        let J::Arr(files) = j.get("assets")? else {
            return None;
        };
        files
            .iter()
            .find(|a| a.get("name").and_then(J::str) == Some(name))
    };
    let files = asset().and_then(|a| Some((file(&a)?, file(&format!("{a}.sha256"))?)));
    let day = |j: &J, name: &str| j.get(name).and_then(J::str).and_then(seconds);
    let out = files.and_then(|(bin, sum)| {
        Some(
            day(&j, "published_at")?
                .max(day(bin, "updated_at")?)
                .max(day(sum, "updated_at")?),
        )
    });
    let urls = files.and_then(|(bin, sum)| {
        let of = |a: &J| Some(a.get("browser_download_url").and_then(J::str)?.to_string());
        Some((of(bin)?, of(sum)?))
    });
    if let (None, Some((bin, sum))) = (&mirror, &urls) {
        if let Some(odd) = [bin, sum].iter().find(|u| !u.starts_with("https://")) {
            return Err(format!(
                "the release's file isn't at an https address: {odd}"
            ));
        }
    }
    Ok(Release { version, out, urls })
}

/// Where this binx is, and whether it was built from source (not by
/// ci/release.sh): that one updates with git, not from releases.
fn this_exe() -> (PathBuf, bool) {
    let exe = me()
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
    install(&r.version, &bin_url, &sum_url, &exe, true).unwrap_or_else(|e| fail(e));
    eprintln!("updated binx {VERSION} → {} ({})", r.version, exe.display());
    eprintln!("what's new: {}", whats_new(&r.version));
}

/// Puts a release in the place of `exe`, after checking it. When anything isn't right,
/// nothing was changed.
fn install(
    version: &str,
    bin_url: &str,
    sum_url: &str,
    exe: &Path,
    tell: bool,
) -> Result<(), String> {
    // Downloaded next to this binx, so the swap is one rename. In a folder of its own, that
    // wasn't there before and only this user can open: between the check and the swap nobody
    // else puts another file there, and two updates at once don't write in each other's.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let room = exe.with_file_name(format!(".binx-update-{}-{nanos}", std::process::id()));
    forget_old_downloads(exe);
    private_folder(&room).map_err(|e| {
        format!(
            "cannot write in {} ({e}): if it's a system folder, run `sudo binx self-update`",
            exe.parent().unwrap_or(Path::new("/")).display()
        )
    })?;
    let done = download(version, bin_url, sum_url, exe, &room.join("binx"), tell);
    let _ = fs::remove_dir_all(&room);
    done
}

/// Makes a folder that only this user can open. Fails when the name is taken, also by a link.
fn private_folder(at: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(at)
}

/// Downloads that were cut short (the computer was turned off) and left their file.
fn forget_old_downloads(exe: &Path) {
    let inside = exe.parent().and_then(|d| fs::read_dir(d).ok());
    for e in inside.into_iter().flatten().flatten() {
        // (the folder's own day, or that of a link, never of what it leads to)
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > DAY));
        if old && e.file_name().to_string_lossy().starts_with(".binx-update") {
            let _ = fs::remove_file(e.path()).or_else(|_| fs::remove_dir_all(e.path()));
        }
    }
}

fn download(
    version: &str,
    bin_url: &str,
    sum_url: &str,
    exe: &Path,
    new: &Path,
    tell: bool,
) -> Result<(), String> {
    if tell {
        eprintln!("downloading {bin_url}");
    }
    fetch(bin_url, Some(new), 600)?;
    let sum = fetch(sum_url, None, 60)?;
    let want = String::from_utf8_lossy(&sum)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let bytes = fs::read(new).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    h.update(&bytes);
    let got = h.hex();
    if got != want {
        return Err(format!(
            "the download's checksum doesn't match (expected {want}, got {got}): nothing was changed"
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(new, fs::Permissions::from_mode(0o755));
    }
    // It must run, and be the version the release says, before it replaces
    // the binx you have.
    let says = version_of(new);
    if !says.starts_with(&format!("binx {version} ")) {
        return Err(format!(
            "the downloaded binx doesn't run here (it said {:?}): nothing was changed",
            says.trim()
        ));
    }
    fs::rename(new, exe).map_err(|e| {
        format!(
            "cannot replace {} ({e}): if it's in a system folder, run `sudo binx self-update`",
            exe.display()
        )
    })
}

/// What a binx answers to `--version`, asked in its own folder, where no project is. One that
/// says nothing for 20 seconds is stopped (macOS looks through a new program before its first
/// run, which takes some).
///
/// It has a group of its own: what it may have started ends with it. (One of those that kept
/// its output open made this wait for as long as it lived.)
fn version_of(binx: &Path) -> String {
    use std::os::unix::process::CommandExt;
    let run = Command::new(binx)
        .arg("--version")
        .process_group(0)
        .current_dir(binx.parent().unwrap_or(Path::new("/")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut run) = run else {
        return String::new();
    };
    let end_all = |run: &Child| {
        // SAFETY: a signal to the group that was just made for it.
        unsafe { kill(-(run.id() as i32), 9) };
    };
    let until = Instant::now() + patience();
    while matches!(run.try_wait(), Ok(None)) {
        if Instant::now() > until {
            end_all(&run);
            let _ = run.kill();
            let _ = run.wait();
            return String::new();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    end_all(&run);
    let mut says = [0; 200];
    let n = run.stdout.and_then(|mut o| o.read(&mut says).ok());
    String::from_utf8_lossy(&says[..n.unwrap_or(0)]).into_owned()
}

/// How long a new binx may take to say its version: 20 seconds, or less for the tests.
fn patience() -> Duration {
    let ms = std::env::var("BINX_UPDATE_PATIENCE_MS").ok();
    Duration::from_millis(ms.and_then(|t| t.parse().ok()).unwrap_or(20_000))
}

#[cfg(unix)]
extern "C" {
    fn geteuid() -> u32;
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Is this the administrator, whose updates reach everybody's computer?
fn root() -> bool {
    #[cfg(unix)]
    return unsafe { geteuid() } == 0;
    #[cfg(not(unix))]
    false
}

fn cache() -> PathBuf {
    pkg::home().join("update-check")
}

/// What an update that nobody asked for leaves, for the next command to say: the version
/// it replaced, and the new one.
fn updated() -> PathBuf {
    pkg::home().join("updated")
}

/// Is an environment setting on?
fn env(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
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
        by_itself(&r);
    } else {
        // Try again tomorrow, not on every command.
        let known = fs::read_to_string(cache()).unwrap_or_default();
        remember(known.lines().nth(1).unwrap_or(VERSION));
    }
}

/// Installs a small new version without being asked. What goes wrong is left for
/// tomorrow: the note goes on saying that there's a newer one.
fn by_itself(r: &Release) {
    let waited = r.out.is_some_and(|t| now().saturating_sub(t) >= DAY);
    if env("BINX_NO_AUTO_UPDATE") || root() || !waited || !small_step(&r.version, VERSION) {
        return;
    }
    let (exe, from_source) = this_exe();
    let Some((bin_url, sum_url)) = r.urls.as_ref().filter(|_| !from_source) else {
        return;
    };
    // A mirror may be anywhere: unencrypted, a person installs from it, and no program.
    if [bin_url, sum_url].iter().any(|u| u.starts_with("http://")) {
        return;
    }
    if install(&r.version, bin_url, sum_url, &exe, false).is_ok() {
        let _ = fs::write(updated(), format!("{VERSION}\n{}\n", r.version));
    }
}

/// A line about versions, in this color (31: red, 33: yellow) where there are colors.
fn say(color: u8, text: &str) {
    if crate::in_color(&std::io::stderr()) {
        eprintln!("\x1b[{color}m{text}\x1b[0m");
    } else {
        eprintln!("{text}");
    }
}

/// The note at the start of a command, when a newer binx is out, or was installed.
pub fn notice() {
    let forced = env("BINX_UPDATE_CHECK");
    if env("BINX_NO_UPDATE_CHECK")
        || env("CI")
        // (with `sudo`, what it remembers would belong to root, in this person's folder)
        || (root() && std::env::var_os("SUDO_UID").is_some())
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
    if let Ok(text) = fs::read_to_string(updated()) {
        let _ = fs::remove_file(updated());
        if let Some(before) = text
            .strip_suffix(&format!("\n{VERSION}\n"))
            .filter(|v| parse_version(v).is_some())
        {
            say(33, &format!(
                "note: binx updated itself, {before} → {VERSION}. What's new: {} (BINX_NO_AUTO_UPDATE=1 turns this off)",
                whats_new(VERSION)
            ));
        }
    }
    let text = fs::read_to_string(cache()).unwrap_or_default();
    let mut lines = text.lines();
    let checked: u64 = lines.next().and_then(|l| l.parse().ok()).unwrap_or(0);
    if let Some(l) = lines.next().filter(|l| newer(l, VERSION)) {
        let alone = small_step(l, VERSION) && !root() && !env("BINX_NO_AUTO_UPDATE");
        let now = if alone {
            " to have it now (it installs itself a day after it came out)"
        } else {
            ""
        };
        say(
            31,
            &format!("note: binx {l} is out (you have {VERSION}): run `binx self-update`{now}"),
        );
    }
    if now().saturating_sub(checked) > DAY {
        // Marked now, so two commands at once don't both check.
        remember(text.lines().nth(1).unwrap_or(VERSION));
        if let Ok(exe) = me() {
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

    #[test]
    fn only_the_last_number_is_a_small_step() {
        assert!(small_step("0.1.1", "0.1.0"));
        assert!(small_step("v1.4.12", "1.4.9"));
        assert!(!small_step("0.2.0", "0.1.9"));
        assert!(!small_step("1.1.0", "0.1.0"));
        assert!(!small_step("0.1.0", "0.1.0"));
        assert!(!small_step("0.1.0", "0.1.1"));
        assert!(!small_step("0.1", "0.1.0"));
    }

    #[test]
    fn a_releases_day() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-02-29T12:00:01Z"), Some(951_825_601));
        assert_eq!(seconds("2027-01-02T01:28:00Z"), Some(1_798_853_280));
        for odd in [
            "",
            "Z",
            "2027-01-02",
            "2027-01-02T01:28:00",
            "2027-13-02T01:28:00Z",
            "2027-01-02T25:28:00Z",
            "2027-01T01:28:00Z",
            "2027--1-02T01:28:00Z",
            "99999999999-01-01T00:00:00Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(seconds(odd), None, "{odd}");
        }
    }
}

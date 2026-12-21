//! `binx report`: everything a bug report needs, gathered in a second.
//!
//! - `binx report` opens a new GitHub issue in the browser with it filled in
//!   (like Go's `go bug`): you add what happened and the program, and send it.
//! - `binx report --info` prints it instead, to paste somewhere else.
//! - `binx report ./app` adds what a built program says about itself: every
//!   program carries a short note (the compiler and the settings that built
//!   it), so a crash on a server can be traced to the exact build.
//!
//! Nothing is sent anywhere by binx: the browser shows the issue, and you
//! choose whether to submit it. Your home folder is written as `~`; your
//! code and the values of environment variables are never included.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::jsonv::{self, J};
use crate::{edition, pkg, target, VERSION};

/// The commit the compiler was built from (`+changes` if its files differed),
/// and that commit's date. Empty when built outside a git checkout.
pub const COMMIT: &str = env!("BINX_COMMIT");
pub const COMMIT_DATE: &str = env!("BINX_COMMIT_DATE");

/// Where issues go.
const ISSUES: &str = "https://github.com/binx-lang/compiler/issues/new";

/// What every built program's note starts with, to find it in the file.
const NOTE_MARK: &str = "binx-build:";

/// `binx 0.1.0 (commit 3f2a1c9, 2026-12-18)`.
pub fn version_line() -> String {
    match (COMMIT.is_empty(), COMMIT_DATE.is_empty()) {
        (true, _) => format!("binx {VERSION}"),
        (false, true) => format!("binx {VERSION} (commit {COMMIT})"),
        (false, false) => format!("binx {VERSION} (commit {COMMIT}, {COMMIT_DATE})"),
    }
}

/// The processor and system this compiler builds for: `macos-arm64`.
pub fn target_name() -> &'static str {
    target::get().name()
}

/// The note a program carries: the compiler that built it, for which
/// system, and with which settings (`flags`, empty for the defaults).
pub fn build_note(flags: &str) -> String {
    let mut s = format!("{NOTE_MARK} {}; {}", version_line(), target_name());
    if !flags.is_empty() {
        s.push_str("; ");
        s.push_str(flags);
    }
    s
}

/// Assembly that puts `note` in the program file, in a part the linker
/// keeps (it is never run or loaded as code: a few dozen bytes of text).
pub fn note_asm(note: &str) -> String {
    let text = note.replace('\\', "\\\\").replace('"', "\\\"");
    if target::linux() {
        // `.ident` is how compilers sign ELF files (it goes in `.comment`,
        // which linkers keep, and every assembler knows it).
        format!("\n\t.ident \"{text}\"\n")
    } else {
        format!(
            "\n\t.section __TEXT,__binx_note,regular,no_dead_strip\nLbx_build_note:\n\t.asciz \"{text}\"\n"
        )
    }
}

/// The note in a program file, if it has one.
pub fn read_note(path: &Path) -> Result<Option<String>, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mark = NOTE_MARK.as_bytes();
    let Some(at) = bytes.windows(mark.len()).position(|w| w == mark) else {
        return Ok(None);
    };
    let end = bytes[at..]
        .iter()
        .position(|&b| b == 0)
        .map_or(bytes.len(), |n| at + n);
    let text = String::from_utf8_lossy(&bytes[at + mark.len()..end])
        .trim()
        .to_string();
    Ok(Some(text))
}

/// `binx report [--info] [program]`.
pub fn run(args: &[String]) {
    let mut info = false;
    let mut program: Option<PathBuf> = None;
    for a in args {
        match a.as_str() {
            "--info" => info = true,
            _ if a.starts_with('-') => crate::fail(format!(
                "`binx report` takes `--info` and a built program's path, not `{a}`"
            )),
            _ if program.is_none() => program = Some(PathBuf::from(a)),
            _ => crate::fail("`binx report` takes one program at most"),
        }
    }
    let program_line = program.as_deref().map(|p| match read_note(p) {
        Ok(Some(note)) => format!("{}: built by {note}", p.display()),
        Ok(None) => format!(
            "{}: no binx note (not built by binx, or by a binx older than 0.1)",
            p.display()
        ),
        Err(e) => crate::fail(e),
    });
    let text = gather(program_line.as_deref());
    if info {
        print!("{text}");
        return;
    }
    let url = issue_url(&text);
    if let Some(why) = cannot_open_browser() {
        print!("{text}");
        eprintln!("\n{why}: open this link to file the issue with the above filled in:\n{url}");
        return;
    }
    if open(&url) {
        eprintln!("ok: opened a new issue in your browser, with this filled in:\n");
        eprint!("{text}");
        eprintln!("\nAdd what happened and the smallest program that shows it, then submit it.");
    } else {
        print!("{text}");
        eprintln!("\nCouldn't open a browser: open this link to file the issue:\n{url}");
    }
}

/// Why no browser can open here (a remote shell, no display), if so.
pub(crate) fn cannot_open_browser() -> Option<&'static str> {
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
        return Some("This is a remote shell");
    }
    if target::HOST_LINUX
        && env::var_os("DISPLAY").is_none()
        && env::var_os("WAYLAND_DISPLAY").is_none()
    {
        return Some("There is no screen here");
    }
    None
}

pub(crate) fn open(url: &str) -> bool {
    let cmd = if target::HOST_LINUX {
        "xdg-open"
    } else {
        "open"
    };
    Command::new(cmd)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The bug report form, with the report in its own field and the version
/// in the version field. GitHub fills form fields from the link.
fn issue_url(text: &str) -> String {
    format!(
        "{ISSUES}?template=bug_report.yml&version={}&report={}",
        encode(&version_line()),
        encode(text)
    )
}

/// Percent-encoding for a URL's query.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3 / 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The report, as a Markdown list (it is pasted into an issue).
pub fn gather(program: Option<&str>) -> String {
    let mut lines = vec![
        format!(
            "binx: {} for {}, edition{} {}",
            version_line(),
            target_name(),
            if edition::EDITIONS.len() == 1 {
                ""
            } else {
                "s"
            },
            edition::EDITIONS.join(", ")
        ),
        format!("system: {}", system()),
    ];
    if let Some(c) = c_library() {
        lines.push(format!("C library: {c}"));
    }
    lines.push(format!(
        "C compiler ({}): {}",
        crate::cc(),
        first_line(&crate::cc(), &["--version"]).unwrap_or_else(|| "not found".into())
    ));
    lines.push(format!(
        "LLVM (compute functions): {}",
        match crate::ir_compiler() {
            Some(p) if p == Path::new(&crate::cc()) => format!("the same clang as {}", crate::cc()),
            Some(p) => first_line(&p.to_string_lossy(), &["--version"])
                .unwrap_or_else(|| p.display().to_string()),
            None => "none (needs clang 15 or newer)".to_string(),
        }
    ));
    lines.extend(project());
    // Their names only: a value could be a path or a secret.
    let mut vars: Vec<String> = env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with("BINX_"))
        .collect();
    vars.sort();
    if !vars.is_empty() {
        lines.push(format!("set: {}", vars.join(", ")));
    }
    if let Some(p) = program {
        lines.push(format!("program {p}"));
    }
    let mut out = String::new();
    for l in lines {
        out.push_str("- ");
        out.push_str(&tilde(&l));
        out.push('\n');
    }
    out
}

/// `macOS 15.2 (arm64)`, `Ubuntu 24.04.1 LTS (aarch64, Linux 6.8.0)`.
fn system() -> String {
    let arch = first_line("uname", &["-m"]).unwrap_or_default();
    if target::HOST_LINUX {
        let name = fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                    .map(|v| v.trim_matches('"').to_string())
            })
            .unwrap_or_else(|| "Linux".into());
        let kernel = first_line("uname", &["-r"]).unwrap_or_default();
        format!("{name} ({arch}, Linux {kernel})")
    } else {
        let v = first_line("sw_vers", &["-productVersion"]).unwrap_or_default();
        format!("macOS {v} ({arch})")
    }
}

/// On Linux: the system's C library (programs build it in by default; with
/// `--system-libc` they use this one).
fn c_library() -> Option<String> {
    if !target::HOST_LINUX {
        return None;
    }
    let out = Command::new("ldd").arg("--version").output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())?
        .trim()
        .to_string();
    Some(if first.to_lowercase().contains("musl") {
        format!("musl ({first})")
    } else {
        first
    })
}

/// The project in this folder or one above: its settings and packages.
fn project() -> Vec<String> {
    let Ok(cwd) = env::current_dir() else {
        return Vec::new();
    };
    let Some(root) = cwd.ancestors().find(|d| d.join(pkg::MANIFEST).is_file()) else {
        return vec!["project: none (no binx.json here or above)".into()];
    };
    let mut out = Vec::new();
    match fs::read_to_string(root.join(pkg::MANIFEST))
        .map_err(|e| e.to_string())
        .and_then(|t| jsonv::parse(&t))
    {
        Ok(m) => {
            let name = m.get("name").and_then(J::str).unwrap_or("(no name)");
            let mut s = format!("project: {name}");
            for key in ["edition", "binx"] {
                if let Some(v) = m.get(key).and_then(J::str) {
                    s.push_str(&format!(", {key} {v}"));
                }
            }
            for key in ["build", "processes"] {
                if let Some(v) = m.get(key) {
                    s.push_str(&format!(", {key} {}", v.compact()));
                }
            }
            out.push(s);
        }
        Err(e) => out.push(format!("project: binx.json doesn't read: {e}")),
    }
    let lock = fs::read_to_string(root.join(pkg::LOCK))
        .ok()
        .and_then(|t| jsonv::parse(&t).ok());
    let pkgs: Vec<String> = lock
        .as_ref()
        .and_then(|l| l.get("packages"))
        .and_then(J::obj)
        .map(|kv| {
            kv.iter()
                .map(|(name, v)| {
                    let version = v.get("version").and_then(J::str).unwrap_or("?");
                    let commit = v.get("commit").and_then(J::str).unwrap_or("");
                    format!("{name}@{version} ({})", &commit[..commit.len().min(9)])
                })
                .collect()
        })
        .unwrap_or_default();
    if !pkgs.is_empty() {
        out.push(format!("packages: {}", pkgs.join(", ")));
    }
    out
}

fn first_line(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())?
        .trim()
        .to_string();
    Some(line)
}

/// The home folder written as `~`, so a report doesn't show your user name.
fn tilde(s: &str) -> String {
    match env::var("HOME") {
        Ok(h) if h.len() > 1 => s.replace(&h, "~"),
        _ => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_fills_fields_the_form_has() {
        // GitHub fills a form field from the link only by its `id`: a
        // renamed field would silently stay empty.
        let form = include_str!("../.github/ISSUE_TEMPLATE/bug_report.yml");
        let url = issue_url("system: test");
        assert!(url.contains("?template=bug_report.yml&"), "{url}");
        for id in ["version", "report"] {
            assert!(url.contains(&format!("&{id}=")), "{id} in {url}");
            assert!(
                form.contains(&format!("    id: {id}\n")),
                "{id} in the form"
            );
        }
        assert!(url.contains("&report=system%3A%20test"), "{url}");
    }

    #[test]
    fn encodes_a_query() {
        assert_eq!(encode("a b/c=d&é"), "a%20b%2Fc%3Dd%26%C3%A9");
    }

    #[test]
    fn note_has_the_version_and_flags() {
        let n = build_note("--unchecked");
        assert!(n.starts_with(NOTE_MARK));
        assert!(n.contains(VERSION) && n.ends_with("; --unchecked"));
        let asm = note_asm(&n);
        assert!(
            asm.contains(&n) && (asm.contains(".asciz") || asm.contains(".ident")),
            "{asm}"
        );
    }
}

//! Kits: what building for another system needs (`binx build --target`).
//!
//! Building for the computer BinX runs on uses that computer's own C
//! compiler, linker and C library. Building a Linux program on a Mac needs a
//! linker that writes Linux programs and Linux's C library, which the Mac
//! doesn't have. BinX downloads them once, after asking, into
//! ~/.binx/toolchains:
//!
//! - `binx-linker-<this computer>`: LLVM's linker (lld), one for all targets.
//! - `binx-sysroot-<target>`: musl (the C library), its headers, and
//!   compiler-rt's builtins, for one target.
//!
//! They're built from the projects' own sources by kits/build.sh, and
//! published with BinX's releases. Each kit's checksum is written below, in
//! the compiler itself: a download that doesn't match is refused.
//!
//! `BINX_KITS_URL` downloads from elsewhere (a mirror, a folder, or a
//! file:// URL), and `BINX_KITS_SUMS` names a SHA256SUMS file to check
//! against instead, for kits you build yourself. `BINX_KITS=yes` downloads
//! without asking (CI), `BINX_KITS=no` never downloads.

use std::env;
use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use crate::sha256::Sha256;
use crate::target::{self, Target};
use crate::{fail, pkg, update};

/// The set of kits this BinX uses. A new set gets a new number, so kits
/// from another set are never mixed.
const SET: &str = "1";
const BASE: &str = "https://github.com/binx-lang/compiler/releases/download/kits-1";

/// Each kit's archive: name, SHA-256, and size in bytes.
const SUMS: &[(&str, &str, u64)] = &[
    (
        "binx-linker-linux-arm64",
        "db59e68e08c77d1a01c5b133e11b910cfce72c50250fedd8491622d7f36b2e4d",
        19_191_067,
    ),
    (
        "binx-linker-linux-x86_64",
        "e8e81738ab822193043dd0b45ee1a8c3481dec19ee93ea939de839f8c8f693ca",
        20_016_754,
    ),
    (
        "binx-linker-macos-arm64",
        "8815fea687561e3c318526331e7e6a72309f3e95e54bdcf44bc4a948593398d1",
        17_566_546,
    ),
    (
        "binx-sysroot-linux-arm64",
        "3c15cbed9fde285f6f15c517e4f7405ab89e86ce8fe6219227d5dc586a4afe9a",
        822_006,
    ),
    (
        "binx-sysroot-linux-x86_64",
        "d64729a5293d2795be6b038f908405ce60f612e16e61a19e4670dd3f5c43a6db",
        822_060,
    ),
];

/// What a build for another system uses.
pub struct Kit {
    /// clang: it compiles C and assembly for any processor.
    pub clang: PathBuf,
    pub linker: PathBuf,
    pub sysroot: PathBuf,
}

static ACTIVE: OnceLock<Option<Kit>> = OnceLock::new();

/// The kit for this build, when it's for another system (`None` otherwise).
pub fn active() -> Option<&'static Kit> {
    ACTIVE
        .get_or_init(|| target::cross().then(|| prepare(target::get())))
        .as_ref()
}

fn dir() -> PathBuf {
    pkg::home().join("toolchains").join(format!("kits-{SET}"))
}

fn linker_name() -> String {
    format!("binx-linker-{}", target::HOST.name())
}

fn sysroot_name(t: Target) -> String {
    format!("binx-sysroot-{}", t.name())
}

/// The kits `t` needs, and where they go.
fn needed(t: Target) -> Vec<String> {
    vec![linker_name(), sysroot_name(t)]
}

fn installed(name: &str) -> bool {
    dir().join(name).join("README.md").is_file()
}

/// The size of a kit's download, for the question.
fn size(name: &str) -> Option<u64> {
    SUMS.iter().find(|s| s.0 == name).map(|s| s.2)
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", (bytes as f64 / 1_048_576.0).max(1.0))
}

/// Checks the target can be built for here, downloads what's missing (after
/// asking), and returns the kit.
fn prepare(t: Target) -> Kit {
    if !t.linux {
        fail(format!(
            "binx can't build macOS programs on {}: Apple's tools and C library only come with macOS (build on a Mac)",
            target::HOST.name()
        ));
    }
    let clang = clang().unwrap_or_else(|| {
        fail(format!(
            "building for {} needs clang (version 15 or newer) on this computer: install it (`apt install clang`), or set BINX_CLANG",
            t.name()
        ))
    });
    // A linker of your own: BINX_LLD, or lld already on a Linux computer.
    let own_lld = env::var("BINX_LLD")
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| (target::HOST_LINUX && on_path("ld.lld")).then(|| PathBuf::from("ld.lld")));
    let mut missing: Vec<String> = needed(t)
        .into_iter()
        .filter(|n| !installed(n))
        .filter(|n| !(own_lld.is_some() && n.starts_with("binx-linker-")))
        .collect();
    if !missing.is_empty() {
        let total: u64 = missing.iter().filter_map(|n| size(n)).sum();
        let what = if total > 0 {
            format!("{} ({})", missing.join(" and "), mb(total))
        } else {
            missing.join(" and ")
        };
        if !consent(t, &what) {
            let verb = if missing.len() > 1 { "aren't" } else { "isn't" };
            fail(format!(
                "building for {} needs {what}, which {verb} downloaded yet:\n  run `binx toolchain add {}` (or set BINX_KITS=yes to download when needed)",
                t.name(),
                t.name()
            ));
        }
        for n in missing.drain(..) {
            install(&n).unwrap_or_else(|e| fail(e));
        }
    }
    let linker = own_lld.unwrap_or_else(|| dir().join(linker_name()).join("bin").join("ld.lld"));
    Kit {
        clang,
        linker,
        sysroot: dir().join(sysroot_name(t)),
    }
}

/// clang, which compiles for every processor: Apple's `cc` on a Mac, the
/// one found for compute functions on Linux.
fn clang() -> Option<PathBuf> {
    if let Some(c) = env::var("BINX_CLANG").ok().filter(|c| !c.is_empty()) {
        return Some(PathBuf::from(c));
    }
    if !target::HOST_LINUX {
        return Some(PathBuf::from(crate::cc()));
    }
    crate::ir_compiler()
}

fn on_path(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// May BinX download `what`? `BINX_KITS` decides; otherwise a person is
/// asked, and a script (no terminal) gets a no, with how to say yes.
fn consent(t: Target, what: &str) -> bool {
    if crate::pkg::offline() {
        return false;
    }
    match env::var("BINX_KITS").unwrap_or_default().as_str() {
        "yes" | "1" | "download" => return true,
        "no" | "0" | "never" => return false,
        _ => {}
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return false;
    }
    let from = env::var("BINX_KITS_URL").unwrap_or_else(|_| BASE.to_string());
    eprintln!(
        "Building for {} needs {what}, downloaded once from\n  {from}\nand kept in {}.",
        t.name(),
        dir().display()
    );
    eprint!("Download now? [Y/n] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    // No answer at all (the input ended) is a no.
    if !matches!(std::io::stdin().lock().read_line(&mut line), Ok(n) if n > 0) {
        eprintln!();
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "" | "y" | "yes")
}

/// The checksum `name` must have: from BINX_KITS_SUMS when set, else the
/// table above.
fn expected(name: &str) -> Result<String, String> {
    let file = format!("{name}.tar.gz");
    if let Some(p) = env::var_os("BINX_KITS_SUMS") {
        let text = fs::read_to_string(&p).map_err(|e| {
            format!(
                "BINX_KITS_SUMS: cannot read {}: {e}",
                Path::new(&p).display()
            )
        })?;
        return text
            .lines()
            .find_map(|l| {
                let mut it = l.split_whitespace();
                let (sum, f) = (it.next()?, it.next()?);
                (f.trim_start_matches('*') == file).then(|| sum.to_lowercase())
            })
            .ok_or_else(|| format!("BINX_KITS_SUMS has no checksum for {file}"));
    }
    SUMS.iter()
        .find(|s| s.0 == name)
        .map(|s| s.1.to_string())
        .ok_or_else(|| {
            format!(
                "there's no {name} kit for this version of BinX yet (kits so far: {})",
                if SUMS.is_empty() {
                    "none".to_string()
                } else {
                    SUMS.iter().map(|s| s.0).collect::<Vec<_>>().join(", ")
                }
            )
        })
}

/// Downloads, checks and unpacks one kit.
fn install(name: &str) -> Result<(), String> {
    let want = expected(name)?;
    let base = env::var("BINX_KITS_URL").unwrap_or_else(|_| BASE.to_string());
    let base = base.trim_end_matches('/');
    // A folder is a file:// URL.
    let url = if base.contains("://") {
        format!("{base}/{name}.tar.gz")
    } else {
        format!(
            "file://{}/{name}.tar.gz",
            fs::canonicalize(base)
                .map_err(|e| format!("BINX_KITS_URL: {base}: {e}"))?
                .display()
        )
    };
    let root = dir();
    fs::create_dir_all(&root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let tmp = root.join(format!(".download-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let cleanup = |e: String| {
        let _ = fs::remove_dir_all(&tmp);
        e
    };
    let archive = tmp.join(format!("{name}.tar.gz"));
    eprintln!("downloading {url}");
    update::fetch(&url, Some(&archive), 1800).map_err(cleanup)?;
    let bytes = fs::read(&archive).map_err(|e| cleanup(e.to_string()))?;
    let mut h = Sha256::new();
    h.update(&bytes);
    let got = h.hex();
    if got != want {
        return Err(cleanup(format!(
            "{name}: the download's checksum doesn't match (expected {want}, got {got}): nothing was installed"
        )));
    }
    let ok = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&tmp)
        .status()
        .is_ok_and(|s| s.success());
    if !ok || !tmp.join(name).join("README.md").is_file() {
        return Err(cleanup(format!("{name}: cannot unpack the download")));
    }
    let dest = root.join(name);
    let _ = fs::remove_dir_all(&dest);
    fs::rename(tmp.join(name), &dest)
        .map_err(|e| cleanup(format!("cannot install {name}: {e}")))?;
    let _ = fs::remove_dir_all(&tmp);
    eprintln!("ok: {name} installed in {}", dest.display());
    Ok(())
}

fn parse_target(s: &str) -> Target {
    target::Target::parse(s).unwrap_or_else(|| {
        crate::mistyped(format!(
            "there is no target `{s}`: the targets are {}",
            target::ALL
                .iter()
                .map(|t| t.0)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

/// `binx toolchain add|list|remove`.
pub fn command(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("add") if args.len() > 1 => {
            for a in &args[1..] {
                let t = parse_target(a);
                if t == target::HOST {
                    eprintln!("ok: {} is this computer: it needs no kit", t.name());
                    continue;
                }
                if !t.linux {
                    fail(format!("there is no kit for {}: macOS programs are built on a Mac", t.name()));
                }
                for n in needed(t) {
                    if installed(&n) {
                        eprintln!("ok: {n} is already installed");
                    } else {
                        install(&n).unwrap_or_else(|e| fail(e));
                    }
                }
            }
        }
        Some("list") if args.len() == 1 => {
            let mut any = false;
            for (name, t) in target::ALL {
                let state = if *t == target::HOST {
                    "this computer".to_string()
                } else if !t.linux {
                    "macOS only".to_string()
                } else {
                    let need = needed(*t);
                    let missing: Vec<&String> = need.iter().filter(|n| !installed(n)).collect();
                    if missing.is_empty() {
                        any = true;
                        "ready".to_string()
                    } else {
                        let total: u64 = missing.iter().filter_map(|n| size(n)).sum();
                        if total > 0 {
                            format!("downloads {} on first use", mb(total))
                        } else {
                            "downloads on first use".to_string()
                        }
                    }
                };
                println!("{name:<14} {state}");
            }
            if any {
                println!("\nkits are in {}", dir().display());
            }
        }
        Some("remove") if args.len() > 1 => {
            if args[1] == "--all" {
                let d = pkg::home().join("toolchains");
                let _ = fs::remove_dir_all(&d);
                eprintln!("ok: removed every kit ({})", d.display());
                return;
            }
            for a in &args[1..] {
                let t = parse_target(a);
                let d = dir().join(sysroot_name(t));
                if d.exists() {
                    let _ = fs::remove_dir_all(&d);
                    eprintln!("ok: removed {}", d.display());
                } else {
                    eprintln!("ok: no kit for {} was installed", t.name());
                }
            }
            // The linker goes with the last kit that uses it.
            let left = fs::read_dir(dir())
                .map(|r| r.flatten().any(|e| e.file_name().to_string_lossy().starts_with("binx-sysroot-")))
                .unwrap_or(false);
            if !left {
                let _ = fs::remove_dir_all(dir().join(linker_name()));
            }
        }
        _ => crate::mistyped(
            "usage: binx toolchain add <target>...   download what building for <target> needs\n       binx toolchain list               the targets, and which are ready\n       binx toolchain remove <target>... | --all",
        ),
    }
}

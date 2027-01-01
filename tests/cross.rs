//! `binx build --target`: building for another system, and the kits it
//! downloads (src/kits.rs).
//!
//! The download, checksum, asking and `binx toolchain` tests use small
//! stand-in kits. Real kits (kits/build.sh) are tested when
//! BINX_TEST_KITS names a folder holding them and their SHA256SUMS: the
//! programs built are then run on Linux with Docker, when it's there.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn host() -> &'static str {
    match (cfg!(target_os = "linux"), cfg!(target_arch = "x86_64")) {
        (true, true) => "linux-x86_64",
        (true, false) => "linux-arm64",
        (false, _) => "macos-arm64",
    }
}

/// A Linux target that isn't this computer.
fn other() -> &'static str {
    if host() == "linux-arm64" {
        "linux-x86_64"
    } else {
        "linux-arm64"
    }
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-cross-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, home: &Path, envs: &[(&str, &str)], args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_HOME", home)
        .env_remove("BINX_KITS")
        .env_remove("BINX_KITS_URL")
        .env_remove("BINX_KITS_SUMS")
        .env_remove("BINX_LLD")
        .stdin(Stdio::null());
    // Without clang (a gcc-only Linux), `--target` stops before asking:
    // these tests are about what comes after, so they name a stand-in.
    if cfg!(target_os = "linux")
        && !Command::new("clang")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    {
        c.env("BINX_CLANG", "cc");
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    c.output().expect("binx runs")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn fails_with(o: &Output, want: &str) {
    assert!(!o.status.success(), "expected a failure:\n{}", err(o));
    assert!(err(o).contains(want), "expected {want:?} in:\n{}", err(o));
}

fn sha256(p: &Path) -> String {
    let o = Command::new("shasum")
        .args(["-a", "256"])
        .arg(p)
        .output()
        .or_else(|_| Command::new("sha256sum").arg(p).output())
        .unwrap();
    String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

/// Stand-in kits for `target` in `dir`, with a SHA256SUMS file: right
/// layout, no real linker or C library.
fn fake_kits(dir: &Path, target: &str) -> PathBuf {
    let mut sums = String::new();
    for name in [
        format!("binx-linker-{}", host()),
        format!("binx-sysroot-{target}"),
    ] {
        let k = dir.join(&name);
        fs::create_dir_all(k.join("lib")).unwrap();
        fs::write(k.join("README.md"), "# BinX kits\n").unwrap();
        fs::write(k.join("lib/libc.a"), "stand-in").unwrap();
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(format!("{name}.tar.gz"))
            .arg(&name)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        fs::remove_dir_all(&k).unwrap();
        let file = format!("{name}.tar.gz");
        sums.push_str(&format!("{}  {file}\n", sha256(&dir.join(&file))));
    }
    let p = dir.join("SHA256SUMS");
    fs::write(&p, sums).unwrap();
    p
}

fn hello(dir: &Path) -> PathBuf {
    let p = dir.join("hello.bx");
    fs::write(&p, "fn main() {\n  print(\"Bonjour de Montréal\")\n}\n").unwrap();
    p
}

#[test]
fn wrong_targets_and_flags() {
    let d = temp("flags");
    let home = d.join("home");
    hello(&d);
    let o = binx(
        &d,
        &home,
        &[],
        &["build", "--target", "linux-sparc", "hello.bx"],
    );
    fails_with(
        &o,
        "there is no target `linux-sparc`: the targets are macos-arm64, linux-arm64, linux-x86_64",
    );
    let o = binx(&d, &home, &[], &["build", "hello.bx", "--target"]);
    fails_with(&o, "`--target` needs a system");
    let o = binx(&d, &home, &[], &["run", "--target", other(), "hello.bx"]);
    fails_with(&o, "`--target` is for `binx build`");
    let o = binx(
        &d,
        &home,
        &[],
        &["build", "--system-libc", "--target", other(), "hello.bx"],
    );
    fails_with(
        &o,
        "--system-libc needs the build to run on the Linux computer itself",
    );
    if host() != "macos-arm64" {
        let o = binx(
            &d,
            &home,
            &[],
            &["build", "--target", "macos-arm64", "hello.bx"],
        );
        fails_with(&o, "Apple's tools and C library only come with macOS");
    }
    // Other spellings people use for the same targets.
    // (From an empty folder: nothing is downloaded from the internet.)
    let empty = d.join("no-kits");
    fs::create_dir_all(&empty).unwrap();
    for name in [
        "linux-amd64",
        "x86_64-linux",
        "linux/aarch64",
        "aarch64-unknown-linux-musl",
    ] {
        let o = binx(
            &d,
            &home,
            &[("BINX_KITS_URL", empty.to_str().unwrap())],
            &["toolchain", "add", name],
        );
        assert!(
            !err(&o).contains("there is no target"),
            "{name}: {}",
            err(&o)
        );
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn asks_before_downloading() {
    let d = temp("ask");
    let home = d.join("home");
    hello(&d);
    // A script (no terminal) is never asked: it's told how to say yes.
    let o = binx(&d, &home, &[], &["build", "--target", other(), "hello.bx"]);
    fails_with(&o, &format!("run `binx toolchain add {}`", other()));
    fails_with(&o, "BINX_KITS=yes");
    assert!(!home
        .join("toolchains")
        .join("kits-1")
        .join(format!("binx-sysroot-{}", other()))
        .exists());
    // BINX_KITS=no: never, even in a terminal.
    let o = binx(
        &d,
        &home,
        &[("BINX_KITS", "no")],
        &["build", "--target", other(), "hello.bx"],
    );
    fails_with(&o, "aren't downloaded yet");
    let _ = fs::remove_dir_all(&d);
}

/// In a terminal BinX asks; "n" (or no answer) refuses, Enter downloads.
/// Driven through a pseudo-terminal by Python's `pty` module.
#[test]
fn answers_the_question_in_a_terminal() {
    if !Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        skip("python3", "needs python3");
        return;
    }
    let d = temp("terminal");
    let home = d.join("home");
    let kits = d.join("kits");
    fs::create_dir_all(&kits).unwrap();
    let sums = fake_kits(&kits, other());
    let driver = d.join("ask.py");
    fs::write(
        &driver,
        r#"import os, pty, sys
answer = sys.argv[1].encode()
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
out = b""
while True:
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    out += chunk
    if b"[Y/n]" in out and answer is not None:
        os.write(fd, answer)
        answer = None
os.waitpid(pid, 0)
sys.stdout.write(out.decode(errors="replace").replace("\r", ""))
"#,
    )
    .unwrap();
    let ask = |answer: &str| -> String {
        let o = Command::new("python3")
            .arg("-I")
            .arg(&driver)
            .arg(answer)
            .arg(env!("CARGO_BIN_EXE_binx"))
            .args(["build", "--target", other(), "hello.bx"])
            .current_dir(&d)
            .env("BINX_HOME", &home)
            .env("BINX_KITS_URL", &kits)
            .env("BINX_KITS_SUMS", &sums)
            .env_remove("BINX_KITS")
            .env_remove("BINX_LLD")
            .env(
                "BINX_CLANG",
                std::env::var("BINX_CLANG").unwrap_or_else(|_| "cc".into()),
            )
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    hello(&d);
    let sysroot = home.join(format!("toolchains/kits-1/binx-sysroot-{}", other()));
    for no in ["n\n", "no\n", "\u{4}"] {
        let text = ask(no);
        assert!(text.contains("Download now? [Y/n]"), "{text}");
        assert!(
            text.contains(&format!("run `binx toolchain add {}`", other())),
            "{text}"
        );
        assert!(!sysroot.exists(), "{no:?} downloaded:\n{text}");
    }
    // Enter is yes: the kits are installed (the build itself then fails,
    // since stand-in kits hold no real linker).
    let text = ask("\n");
    assert!(text.contains("installed in"), "{text}");
    assert!(sysroot.join("lib/libc.a").is_file(), "{text}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn toolchain_add_list_remove() {
    let d = temp("toolchain");
    let home = d.join("home");
    let kits = d.join("kits");
    fs::create_dir_all(&kits).unwrap();
    let sums = fake_kits(&kits, other());
    let env = [
        ("BINX_KITS_URL", kits.to_str().unwrap()),
        ("BINX_KITS_SUMS", sums.to_str().unwrap()),
    ];
    let o = binx(&d, &home, &env, &["toolchain", "list"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).contains(&format!("{:<14} this computer", host())),
        "{}",
        out(&o)
    );
    assert!(
        out(&o).contains(&format!("{:<14} downloads", other())),
        "{}",
        out(&o)
    );

    let o = binx(&d, &home, &env, &["toolchain", "add", other()]);
    assert!(o.status.success(), "{}", err(&o));
    let installed = home.join("toolchains/kits-1");
    assert!(installed
        .join(format!("binx-sysroot-{}/lib/libc.a", other()))
        .is_file());
    assert!(installed
        .join(format!("binx-linker-{}/README.md", host()))
        .is_file());
    // No download left behind.
    let left: Vec<_> = fs::read_dir(&installed)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");

    let o = binx(&d, &home, &env, &["toolchain", "add", other()]);
    assert!(err(&o).contains("is already installed"), "{}", err(&o));
    let o = binx(&d, &home, &env, &["toolchain", "list"]);
    assert!(
        out(&o).contains(&format!("{:<14} ready", other())),
        "{}",
        out(&o)
    );
    let o = binx(&d, &home, &env, &["toolchain", "add", host()]);
    assert!(
        err(&o).contains("is this computer: it needs no kit"),
        "{}",
        err(&o)
    );

    let o = binx(&d, &home, &env, &["toolchain", "remove", other()]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(!installed.join(format!("binx-sysroot-{}", other())).exists());
    // The linker went with the last kit that used it.
    assert!(!installed.join(format!("binx-linker-{}", host())).exists());
    let o = binx(&d, &home, &env, &["toolchain"]);
    fails_with(&o, "usage: binx toolchain add <target>");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn refuses_a_download_that_doesnt_match() {
    let d = temp("checksum");
    let home = d.join("home");
    let kits = d.join("kits");
    fs::create_dir_all(&kits).unwrap();
    let sums = fake_kits(&kits, other());
    // Someone changed the kit after its checksum was published.
    let text = fs::read_to_string(&sums).unwrap();
    let bad: String = text
        .lines()
        .map(|l| format!("{}{}\n", "0".repeat(64), &l[64..]))
        .collect();
    fs::write(&sums, bad).unwrap();
    let env = [
        ("BINX_KITS_URL", kits.to_str().unwrap()),
        ("BINX_KITS_SUMS", sums.to_str().unwrap()),
    ];
    let o = binx(&d, &home, &env, &["toolchain", "add", other()]);
    fails_with(&o, "the download's checksum doesn't match");
    fails_with(&o, "nothing was installed");
    let installed = home.join("toolchains/kits-1");
    let left: Vec<_> = fs::read_dir(&installed)
        .map(|r| r.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    // A kit with no checksum at all is refused too.
    fs::write(&sums, "").unwrap();
    let o = binx(&d, &home, &env, &["toolchain", "add", other()]);
    fails_with(&o, "BINX_KITS_SUMS has no checksum for");
    let _ = fs::remove_dir_all(&d);
}

/// Real kits: Linux programs from this computer, for both processors,
/// that run on Linux (with Docker, when it's there).
#[test]
fn builds_and_runs_on_linux() {
    let Some(kits) = std::env::var_os("BINX_TEST_KITS").map(PathBuf::from) else {
        skip(
            "kits",
            "set BINX_TEST_KITS to a folder of kits (kits/build.sh)",
        );
        return;
    };
    let d = temp("real");
    let home = d.join("home");
    hello(&d);
    // A program that uses processes, channels, maps and floats.
    fs::write(
        d.join("busy.bx"),
        r#"fn work(n: Int, out: Channel[Int]) {
  var total = 0
  for i in 0..n {
    total += i * i
  }
  out.send(total)
}

fn main() {
  let c: Channel[Int] = channel(4)
  for _ in 0..4 {
    spawn work(1000, c)
  }
  var sum = 0
  for _ in 0..4 {
    sum += c.receive() ?? 0
  }
  let prices = {"Montréal": 2.5, "Québec": 3.25}
  print("sum {sum}, {prices.len()} cities, {prices["Québec"] ?? 0.0}")
}
"#,
    )
    .unwrap();
    let sums = kits.join("SHA256SUMS");
    let env = [
        ("BINX_KITS_URL", kits.to_str().unwrap()),
        ("BINX_KITS_SUMS", sums.to_str().unwrap()),
        ("BINX_KITS", "yes"),
    ];
    let docker = Command::new("docker")
        .arg("info")
        .output()
        .is_ok_and(|o| o.status.success());
    for target in ["linux-arm64", "linux-x86_64"] {
        if target == host() {
            continue;
        }
        for (prog, want) in [
            ("hello", "Bonjour de Montréal\n"),
            ("busy", "sum 1331334000, 2 cities, 3.25\n"),
        ] {
            let exe = format!("{prog}-{target}");
            let o = binx(
                &d,
                &home,
                &env,
                &[
                    "build",
                    "--target",
                    target,
                    &format!("{prog}.bx"),
                    "-o",
                    &exe,
                ],
            );
            assert!(o.status.success(), "{target} {prog}: {}", err(&o));
            let f = Command::new("file").arg(d.join(&exe)).output().unwrap();
            let f = String::from_utf8_lossy(&f.stdout);
            let arch = if target == "linux-x86_64" {
                "x86-64"
            } else {
                "aarch64"
            };
            assert!(
                f.contains("ELF 64-bit") && f.contains(arch) && f.contains("statically linked"),
                "{f}"
            );
            // `binx report` reads which system it was built for.
            let o = binx(&d, &home, &[], &["report", "--info", &exe]);
            assert!(
                out(&o).contains(target) || err(&o).contains(target),
                "{}{}",
                out(&o),
                err(&o)
            );
            if docker {
                let platform = if target == "linux-x86_64" {
                    "linux/amd64"
                } else {
                    "linux/arm64"
                };
                let image = if target == "linux-x86_64" {
                    "binx-linux-amd64-dev"
                } else {
                    "binx-linux-dev"
                };
                let o = Command::new("docker")
                    .args(["run", "--rm", "--platform", platform, "-v"])
                    .arg(format!("{}:/w:ro", d.display()))
                    .args([image, &format!("/w/{exe}")])
                    .output()
                    .unwrap();
                assert_eq!(
                    String::from_utf8_lossy(&o.stdout),
                    want,
                    "{target} {prog}: {}",
                    err(&o)
                );
            }
        }
    }
    let _ = fs::remove_dir_all(&d);
}

/// `--sanitize` with `--target`: refused, since a sanitizer's runtime comes
/// from this computer's C compiler, not from a kit.
#[test]
fn sanitizers_are_for_this_computer() {
    let d = temp("sanitize");
    let home = d.join("home");
    let kits = d.join("kits");
    fs::create_dir_all(&kits).unwrap();
    let sums = fake_kits(&kits, other());
    let env = [
        ("BINX_KITS_URL", kits.to_str().unwrap()),
        ("BINX_KITS_SUMS", sums.to_str().unwrap()),
    ];
    let o = binx(&d, &home, &env, &["toolchain", "add", other()]);
    assert!(o.status.success(), "{}", err(&o));
    hello(&d);
    let o = binx(
        &d,
        &home,
        &env,
        &[
            "build",
            "--sanitize",
            "undefined",
            "--target",
            other(),
            "hello.bx",
        ],
    );
    fails_with(&o, "`--sanitize` builds for this computer only");
    let _ = fs::remove_dir_all(&d);
}

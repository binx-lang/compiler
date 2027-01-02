//! `install.sh`, what people paste in a terminal, against a release made of
//! local files (`BINX_DOWNLOADS=file://...`) and a pretend home folder.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn asset() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    format!("binx-{os}-{arch}")
}

fn sha256(f: &Path) -> String {
    let o = Command::new("sh")
        .arg("-c")
        .arg("shasum -a 256 \"$1\" 2>/dev/null || sha256sum \"$1\"")
        .arg("sh")
        .arg(f)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    text.split_whitespace().next().unwrap().to_string()
}

struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new(name: &str) -> Fake {
        let dir = std::env::temp_dir().join(format!("binx-in-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("rel")).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        let f = Fake {
            dir: dir.canonicalize().unwrap(),
        };
        f.release("#!/bin/sh\necho 'binx 9.8.7 (edition 2027)'\n");
        f
    }

    /// A release whose binx is this script, with its right checksum.
    fn release(&self, script: &str) {
        let file = self.dir.join("rel").join(asset());
        fs::write(&file, script).unwrap();
        let sum = format!("{}  {}\n", sha256(&file), asset());
        fs::write(self.dir.join("rel").join(asset() + ".sha256"), sum).unwrap();
    }

    fn home(&self, path: &str) -> PathBuf {
        self.dir.join("home").join(path)
    }

    fn installed(&self) -> PathBuf {
        self.home(".binx/bin/binx")
    }

    fn install(&self, envs: &[(&str, &str)]) -> Output {
        let mut c = Command::new("/bin/sh");
        c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/zsh")
            .env(
                "BINX_DOWNLOADS",
                format!("file://{}", self.dir.join("rel").display()),
            )
            .stdin(Stdio::null());
        for (k, v) in envs {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    /// Nothing half done stays: only `binx`, or nothing.
    fn left_in_bin(&self) -> Vec<String> {
        let Ok(all) = fs::read_dir(self.home(".binx/bin")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = all
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn all(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

#[test]
fn installs_binx_and_adds_it_to_the_path_once() {
    let f = Fake::new("once");
    for _ in 0..2 {
        let o = f.install(&[]);
        assert!(o.status.success(), "{}", all(&o));
        assert!(all(&o).contains("Installed binx 9.8.7"), "{}", all(&o));
    }
    let mode = fs::metadata(f.installed()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(f.left_in_bin(), ["b", "binx"]);
    let rc = fs::read_to_string(f.home(".zshrc")).unwrap();
    assert_eq!(rc.matches("/.binx/bin:$PATH").count(), 1, "{rc}");

    // A new shell finds it, by that very line.
    let o = Command::new("/bin/sh")
        .arg("-c")
        .arg(". \"$HOME/.zshrc\"; binx --version")
        .env_clear()
        .env("HOME", f.home(""))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(all(&o).starts_with("binx 9.8.7"), "{}", all(&o));
}

/// `b` is a short name for binx, unless the computer has a `b` already: then that one
/// stays what it is.
#[test]
fn the_short_name_never_replaces_another_program() {
    let f = Fake::new("short");
    let o = f.install(&[]);
    assert!(all(&o).contains("Its short name is b"), "{}", all(&o));
    let o = Command::new(f.home(".binx/bin/b")).output().unwrap();
    assert!(all(&o).starts_with("binx 9.8.7"), "{}", all(&o));

    // Somewhere else in the PATH.
    let f = Fake::new("short-taken");
    let other = f.dir.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("b"), "#!/bin/sh\necho mine\n").unwrap();
    fs::set_permissions(other.join("b"), fs::Permissions::from_mode(0o755)).unwrap();
    let o = f.install(&[("PATH", &format!("{}:/usr/bin:/bin", other.display()))]);
    assert!(o.status.success(), "{}", all(&o));
    assert!(!all(&o).contains("short name"), "{}", all(&o));
    assert_eq!(f.left_in_bin(), ["binx"]);

    // In the very folder (BINX_INSTALL).
    let f = Fake::new("short-there");
    fs::create_dir_all(f.home(".binx/bin")).unwrap();
    fs::write(f.home(".binx/bin/b"), "mine").unwrap();
    assert!(f.install(&[]).status.success());
    assert_eq!(fs::read_to_string(f.home(".binx/bin/b")).unwrap(), "mine");
}

#[test]
fn what_was_in_the_shells_file_stays() {
    let f = Fake::new("keeps");
    fs::write(f.home(".zshrc"), "alias ll='ls -l'").unwrap();
    assert!(f.install(&[]).status.success());
    let rc = fs::read_to_string(f.home(".zshrc")).unwrap();
    assert!(rc.starts_with("alias ll='ls -l'\n"), "{rc}");
}

#[test]
fn each_shell_has_its_file_and_it_can_be_left_alone() {
    let f = Fake::new("shells");
    assert!(f.install(&[("SHELL", "/usr/bin/fish")]).status.success());
    let fish = fs::read_to_string(f.home(".config/fish/conf.d/binx.fish")).unwrap();
    assert!(fish.contains("fish_add_path"), "{fish}");

    let o = f.install(&[("BINX_NO_PATH", "1")]);
    assert!(all(&o).contains("Add it to your PATH"), "{}", all(&o));
    assert!(!f.home(".zshrc").exists());
}

#[test]
fn a_changed_download_installs_nothing() {
    let f = Fake::new("changed");
    assert!(f.install(&[]).status.success());
    let before = fs::read(f.installed()).unwrap();

    // Somebody changed the file, but not its checksum.
    let file = f.dir.join("rel").join(asset());
    fs::write(&file, "#!/bin/sh\necho 'binx 9.9.9 (edition 2027)'\n").unwrap();
    let o = f.install(&[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(all(&o).contains("nothing was installed"), "{}", all(&o));
    assert_eq!(fs::read(f.installed()).unwrap(), before);

    // An empty checksum isn't a match either.
    fs::write(f.dir.join("rel").join(asset() + ".sha256"), "").unwrap();
    assert_eq!(f.install(&[]).status.code(), Some(1));
    assert_eq!(fs::read(f.installed()).unwrap(), before);
    assert_eq!(f.left_in_bin(), ["b", "binx"]);
}

#[test]
fn a_binx_that_does_not_run_here_replaces_nothing() {
    let f = Fake::new("broken");
    assert!(f.install(&[]).status.success());
    let before = fs::read(f.installed()).unwrap();
    for (says, want) in [
        ("GLIBC_2.99 not found", "this Linux is too old for binx"),
        (
            "Illegal instruction",
            "doesn't run on this computer: Illegal instruction",
        ),
    ] {
        f.release(&format!("#!/bin/sh\necho '{says}'\nexit 1\n"));
        let o = f.install(&[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(all(&o).contains(want), "{}", all(&o));
        assert_eq!(fs::read(f.installed()).unwrap(), before);
        assert_eq!(f.left_in_bin(), ["b", "binx"]);
    }
}

#[test]
fn odd_settings_are_refused() {
    let f = Fake::new("odd");
    for (k, v, why) in [
        ("BINX_INSTALL", "tools", "whole path"),
        ("BINX_INSTALL", "/tmp/$(touch pwned)", "can't hold"),
        ("BINX_VERSION", "1.0/../../../evil", "is a version"),
    ] {
        let o = f.install(&[(k, v)]);
        assert_eq!(o.status.code(), Some(1), "{k}={v}");
        assert!(all(&o).contains(why), "{k}={v}: {}", all(&o));
    }
    assert!(f.left_in_bin().is_empty());
}

#[test]
fn a_download_cut_in_the_middle_runs_nothing() {
    let whole = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh")).unwrap();
    let f = Fake::new("cut");
    let end = whole.rfind("\nmain\n").expect("main is the last line");
    for at in [whole.len() / 3, whole.len() / 2, end] {
        let at = (0..=at).rev().find(|i| whole.is_char_boundary(*i)).unwrap();
        let part = f.dir.join("part.sh");
        fs::write(&part, &whole[..at]).unwrap();
        let _ = Command::new("/bin/sh")
            .arg(&part)
            .env_clear()
            .env("HOME", f.home(""))
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!f.home(".binx").exists(), "cut at {at}");
    }
}

/// A Linux that can't run binx is told why, in words: "not found" was all it said.
#[test]
fn a_linux_that_binx_does_not_run_on() {
    let f = Fake::new("musl");
    let bin = f.dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let put = |name: &str, script: &str| {
        let p = bin.join(name);
        fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };
    put(
        "uname",
        "case \"$1\" in -s) echo Linux;; *) echo x86_64;; esac",
    );
    put("ldd", "echo 'musl libc (x86_64)' >&2; exit 1");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let o = f.install(&[("PATH", &path)]);
    assert!(!o.status.success());
    assert!(
        all(&o).contains("needs a Linux with glibc") && !all(&o).contains("Downloading"),
        "{}",
        all(&o)
    );

    // An old glibc: known once the file runs.
    put("ldd", "echo 'ldd (GNU libc) 2.31'");
    let file = f.dir.join("rel/binx-linux-x86_64");
    fs::write(
        &file,
        "#!/bin/sh\necho \"binx: version 'GLIBC_2.35' not found\" >&2\nexit 1\n",
    )
    .unwrap();
    let sum = format!("{}  binx-linux-x86_64\n", sha256(&file));
    fs::write(f.dir.join("rel/binx-linux-x86_64.sha256"), sum).unwrap();
    let o = f.install(&[("PATH", &path)]);
    assert!(!o.status.success());
    assert!(all(&o).contains("needs glibc 2.35 or newer"), "{}", all(&o));
    assert_eq!(f.left_in_bin(), Vec::<String>::new());
}

#[test]
fn without_a_home_folder_it_says_so() {
    let f = Fake::new("homeless");
    let o = f.install(&[("HOME", "")]);
    assert!(!o.status.success());
    assert!(all(&o).contains("HOME isn't set"), "{}", all(&o));
}

/// macOS's curl 8.14, told to retry, ends well after a "not found": the installer
/// went on with files that weren't there. It looks for the file, and says what to do.
#[test]
fn a_download_that_is_not_there_stops_it_whatever_curl_says() {
    let f = Fake::new("gone");
    let tools = f.dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    fs::write(tools.join("curl"), "#!/bin/sh\necho 'error: 404' >&2\n").unwrap();
    fs::set_permissions(tools.join("curl"), fs::Permissions::from_mode(0o755)).unwrap();
    let o = f.install(&[("PATH", &format!("{}:/usr/bin:/bin", tools.display()))]);
    let says = all(&o);
    assert!(!o.status.success(), "{says}");
    assert!(says.contains("nothing to download at"), "{says}");
    assert!(says.contains("nothing was installed"), "{says}");
    assert!(!says.contains("No such file"), "{says}");
    assert_eq!(f.left_in_bin(), Vec::<String>::new());
}

/// What curl says of anything else (no network, a wrong name) is part of the message.
#[test]
fn a_download_that_fails_says_why() {
    let f = Fake::new("why");
    fs::remove_file(f.dir.join("rel").join(asset() + ".sha256")).unwrap();
    let o = f.install(&[]);
    let says = all(&o);
    assert!(!o.status.success(), "{says}");
    assert!(says.contains("can't download"), "{says}");
    assert!(says.contains("curl: ("), "{says}");
    assert_eq!(f.left_in_bin(), Vec::<String>::new());
}

/// A version says what changed in it: on its tag, and on its release's page, where the links
/// have to work outside the repository.
#[test]
fn a_version_says_what_changed() {
    let notes = |args: &[&str]| {
        let o = Command::new("/bin/sh")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/ci/release-notes.sh"))
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", all(&o));
        String::from_utf8(o.stdout).unwrap()
    };
    let tag = notes(&["--tag"]);
    let version = env!("CARGO_PKG_VERSION");
    assert!(tag.starts_with(&format!("BinX {version}\n\n")), "{tag}");
    assert!(tag.lines().count() > 2, "it says nothing:\n{tag}");
    assert!(!tag.contains("\n## "), "another version's changes:\n{tag}");
    let page = notes(&[]);
    assert!(page.contains("install.sh | sh"), "{page}");
    for text in [&tag, &page] {
        assert!(!text.contains("](docs/"), "{text}");
        assert!(
            !text.contains("### Everything"),
            "a tag's message is short:\n{text}"
        );
        assert!(text.len() < 5_000, "{} characters", text.len());
    }
}

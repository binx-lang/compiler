//! `binx self-update` and the "newer version" note, against a fake release
//! made of local files (`file://` URLs), with a copy of binx. The tests' binx
//! is a build from source, which refuses to replace itself: they let it with
//! BINX_SELF_UPDATE_ANY=1, except where they check that refusal.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-up-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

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
    let p = f.display();
    let o = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "shasum -a 256 '{p}' 2>/dev/null || sha256sum '{p}'"
        ))
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

struct Fake {
    dir: PathBuf,
    bin: PathBuf,
}

impl Fake {
    /// A release of version `version`, whose binx is a script that says so.
    fn new(name: &str, version: &str) -> Fake {
        let dir = temp(name);
        let rel = dir.join("rel");
        fs::create_dir_all(&rel).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        let bin = dir.join("bin").join("binx");
        fs::copy(env!("CARGO_BIN_EXE_binx"), &bin).unwrap();
        let a = asset();
        let file = rel.join(&a);
        fs::write(
            &file,
            format!("#!/bin/sh\necho \"binx {version} (edition 2027)\"\n"),
        )
        .unwrap();
        fs::write(
            rel.join(format!("{a}.sha256")),
            format!("{}  {a}\n", sha256(&file)),
        )
        .unwrap();
        let url = |f: &str| format!("file://{}", rel.join(f).display());
        fs::write(
            rel.join("latest.json"),
            format!(
                "{{\"tag_name\": \"v{version}\", \"assets\": [{{\"name\": \"{a}\", \"updated_at\": \"2026-01-01T00:00:00Z\", \"browser_download_url\": \"{}\"}}, {{\"name\": \"{a}.sha256\", \"updated_at\": \"2026-01-01T00:00:00Z\", \"browser_download_url\": \"{}\"}}]}}",
                url(&a),
                url(&format!("{a}.sha256"))
            ),
        )
        .unwrap();
        Fake { dir, bin }
    }

    fn run(&self, exe: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut c = Command::new(exe);
        c.args(args)
            .current_dir(&self.dir)
            .env("BINX_HOME", self.dir.join("home"))
            .env(
                "BINX_RELEASES_URL",
                format!("file://{}", self.dir.join("rel/latest.json").display()),
            )
            .env_remove("CI")
            .env_remove("BINX_NO_UPDATE_CHECK")
            .env("BINX_SELF_UPDATE_ANY", "1")
            .stdin(Stdio::null());
        for (k, v) in envs {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn binx(&self, args: &[&str]) -> Output {
        self.run(&self.bin, args, &[])
    }
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn self_update_replaces_binx_after_checking_it() {
    let f = Fake::new("swap", "99.0.0");
    let current = env!("CARGO_PKG_VERSION");
    let o = f.binx(&["self-update", "--check"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains(&format!("binx 99.0.0 is out (you have {current})")),
        "{}",
        err(&o)
    );

    // A binx built from source updates with git, not from a release.
    // (Anything not built by ci/release.sh, wherever it is.)
    let o = f.run(&f.bin, &["self-update"], &[("BINX_SELF_UPDATE_ANY", "0")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("was built from source"), "{}", err(&o));

    // A download that doesn't match its checksum changes nothing.
    let sum = f.dir.join("rel").join(format!("{}.sha256", asset()));
    let good = fs::read_to_string(&sum).unwrap();
    fs::write(&sum, "00ff  x\n").unwrap();
    let o = f.binx(&["self-update"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("checksum doesn't match (expected 00ff"),
        "{}",
        err(&o)
    );
    assert!(
        fs::read_dir(f.dir.join("bin")).unwrap().count() == 1,
        "the download is removed"
    );
    let v = f.binx(&["--version"]);
    assert!(String::from_utf8_lossy(&v.stdout).starts_with(&format!("binx {current} ")));

    // A download that doesn't run (or isn't the version it should be).
    fs::write(&sum, &good).unwrap();
    let file = f.dir.join("rel").join(asset());
    let real = fs::read_to_string(&file).unwrap();
    fs::write(&file, "#!/bin/sh\necho \"binx 1.0.0\"\n").unwrap();
    fs::write(&sum, format!("{}  x\n", sha256(&file))).unwrap();
    let o = f.binx(&["self-update"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("the downloaded binx doesn't run here"),
        "{}",
        err(&o)
    );

    // The real thing.
    fs::write(&file, real).unwrap();
    fs::write(&sum, good).unwrap();
    let o = f.binx(&["self-update"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains(&format!("updated binx {current} → 99.0.0")),
        "{}",
        err(&o)
    );
    let v = f.run(&f.bin, &["--version"], &[]);
    assert_eq!(
        String::from_utf8_lossy(&v.stdout),
        "binx 99.0.0 (edition 2027)\n"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn newest_and_missing_platforms() {
    let current = env!("CARGO_PKG_VERSION");
    let f = Fake::new("same", current);
    let o = f.binx(&["self-update"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains(&format!("ok: binx {current} is the newest")),
        "{}",
        err(&o)
    );

    let f = Fake::new("noasset", "99.0.0");
    fs::write(
        f.dir.join("rel/latest.json"),
        "{\"tag_name\": \"v99.0.0\", \"assets\": []}",
    )
    .unwrap();
    let o = f.binx(&["self-update"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("release 99.0.0 has no binx for this computer"),
        "{}",
        err(&o)
    );

    fs::write(f.dir.join("rel/latest.json"), "{\"tag_name\": \"nightly\"}").unwrap();
    let o = f.binx(&["self-update"]);
    assert!(err(&o).contains("isn't like 1.2.3"), "{}", err(&o));
    fs::remove_file(f.dir.join("rel/latest.json")).unwrap();
    let o = f.binx(&["self-update", "--check"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("cannot download file://"), "{}", err(&o));
    let o = f.binx(&["self-update", "--nonsense"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let _ = fs::remove_dir_all(&f.dir);
    let _ = fs::remove_dir_all(Fake::new("same", current).dir);
}

#[test]
fn commands_mention_a_newer_version() {
    let f = Fake::new("note", "99.0.0");
    fs::write(f.dir.join("a.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let force = [("BINX_UPDATE_CHECK", "1")];
    let cache = f.dir.join("home/update-check");
    // Nothing known yet: no note, but a check starts in the background.
    let o = f.run(&f.bin, &["check", "a.bx"], &force);
    assert!(!err(&o).contains("note:"), "{}", err(&o));
    let mut known = String::new();
    for _ in 0..100 {
        known = fs::read_to_string(&cache).unwrap_or_default();
        if known.contains("99.0.0") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        known.ends_with("\n99.0.0\n"),
        "the background check wrote {known:?}"
    );
    let o = f.run(&f.bin, &["check", "a.bx"], &force);
    assert!(
        err(&o).contains("note: binx 99.0.0 is out (you have"),
        "{}",
        err(&o)
    );
    assert!(err(&o).contains("run `binx self-update`"), "{}", err(&o));
    // Quiet in CI, when asked, and when stderr isn't a terminal.
    for envs in [
        &[("BINX_UPDATE_CHECK", "1"), ("CI", "true")][..],
        &[("BINX_UPDATE_CHECK", "1"), ("BINX_NO_UPDATE_CHECK", "1")],
        &[],
    ] {
        let o = f.run(&f.bin, &["check", "a.bx"], envs);
        assert!(!err(&o).contains("note:"), "{envs:?}: {}", err(&o));
    }
    // A failed check keeps what was known, and waits a day to try again.
    fs::write(&cache, "0\n99.0.0\n").unwrap();
    fs::remove_file(f.dir.join("rel/latest.json")).unwrap();
    let o = f.binx(&["__update-check"]);
    assert!(o.status.success());
    let known = fs::read_to_string(&cache).unwrap();
    assert!(
        known.ends_with("\n99.0.0\n") && !known.starts_with("0\n"),
        "{known:?}"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

/// The version after this one, when only the last number changes, and the one after that
/// by the middle number.
fn next() -> (String, String) {
    let v: Vec<u32> = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|n| n.parse().unwrap())
        .collect();
    (
        format!("{}.{}.{}", v[0], v[1], v[2] + 1),
        format!("{}.{}.0", v[0], v[1] + 1),
    )
}

impl Fake {
    /// Says when the release came out.
    fn published(&self, day: &str) {
        let list = self.dir.join("rel/latest.json");
        let text = fs::read_to_string(&list).unwrap();
        let (_, rest) = text.split_once("\"tag_name\"").unwrap();
        fs::write(
            &list,
            format!("{{\"published_at\": \"{day}\", \"tag_name\"{rest}"),
        )
        .unwrap();
    }

    fn version(&self) -> String {
        let o = self.binx(&["--version"]);
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        text.split(' ').nth(1).unwrap_or_default().to_string()
    }
}

/// A small new version comes by itself, a day after it came out.
#[test]
fn a_small_version_installs_itself() {
    let current = env!("CARGO_PKG_VERSION");
    let (small, middle) = next();
    let check = |f: &Fake, envs: &[(&str, &str)]| {
        let o = f.run(&f.bin, &["__update-check"], envs);
        assert!(o.status.success() && err(&o).is_empty(), "{}", err(&o));
        f.version()
    };
    let f = Fake::new("small", &small);
    let updated = f.dir.join("home/updated");

    // Without a day, or on its first one: not yet.
    assert_eq!(check(&f, &[]), current);
    let today = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    f.published(String::from_utf8_lossy(&today.stdout).trim());
    assert_eq!(check(&f, &[]), current);
    f.published("2999-01-01T00:00:00Z");
    assert_eq!(check(&f, &[]), current);

    // Not when it was turned off, and not in the place of a build from source.
    f.published("2026-01-01T00:00:00Z");
    assert_eq!(check(&f, &[("BINX_NO_AUTO_UPDATE", "1")]), current);
    assert_eq!(check(&f, &[("BINX_SELF_UPDATE_ANY", "0")]), current);

    // A download that isn't what the release says changes nothing, and leaves nothing.
    let sum = f.dir.join("rel").join(format!("{}.sha256", asset()));
    let good = fs::read_to_string(&sum).unwrap();
    fs::write(&sum, "00ff  x\n").unwrap();
    assert_eq!(check(&f, &[]), current);
    assert_eq!(fs::read_dir(f.dir.join("bin")).unwrap().count(), 1);
    assert!(!updated.exists());

    fs::write(&sum, good).unwrap();
    if root() {
        assert_eq!(check(&f, &[]), current);
        let _ = fs::remove_dir_all(&f.dir);
        return;
    }
    assert_eq!(check(&f, &[]), small);
    assert_eq!(
        fs::read_to_string(&updated).unwrap(),
        format!("{current}\n{small}\n")
    );
    let _ = fs::remove_dir_all(&f.dir);

    // The middle number is for the person to decide.
    let f = Fake::new("middle", &middle);
    f.published("2026-01-01T00:00:00Z");
    assert_eq!(check(&f, &[]), current);
    let _ = fs::remove_dir_all(&f.dir);
}

/// Is this run an administrator's, as in a container?
fn root() -> bool {
    let o = Command::new("id").arg("-u").output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim() == "0"
}

/// What somebody could do who gets at the release's files, or stands between.
#[test]
fn an_exchanged_or_stuck_download_is_not_installed() {
    let current = env!("CARGO_PKG_VERSION");
    let (small, _) = next();
    let f = Fake::new("attacked", &small);
    f.published("2026-01-01T00:00:00Z");
    let list = f.dir.join("rel/latest.json");
    let good = fs::read_to_string(&list).unwrap();
    let check = |why: &str| {
        let start = std::time::Instant::now();
        let o = f.run(
            &f.bin,
            &["__update-check"],
            &[("BINX_UPDATE_PATIENCE_MS", "1500")],
        );
        assert!(o.status.success(), "{why}: {}", err(&o));
        assert!(start.elapsed().as_secs() < 20, "{why}");
        let left = fs::read_dir(f.dir.join("bin")).unwrap().count();
        assert_eq!(left, 1, "{why}");
        f.version()
    };

    // A file of an old release, exchanged today: its day counts, and not the release's.
    let today = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    let today = String::from_utf8_lossy(&today.stdout).trim().to_string();
    let old = "\"updated_at\": \"2026-01-01T00:00:00Z\"";
    let new = format!("\"updated_at\": \"{today}\"");
    fs::write(&list, good.replacen(old, &new, 1)).unwrap();
    assert_eq!(check("the program was exchanged"), current);
    let (first, second) = good.rsplit_once(old).unwrap();
    fs::write(&list, format!("{first}{new}{second}")).unwrap();
    assert_eq!(check("the checksum was exchanged"), current);
    fs::write(&list, good.replace(&format!("{old}, "), "")).unwrap();
    assert_eq!(check("nobody says when"), current);

    // From an address without encryption, nothing comes by itself.
    fs::write(&list, good.replace("file://", "http://127.0.0.1:1")).unwrap();
    assert_eq!(check("no encryption"), current);

    // A program that never answers is stopped.
    fs::write(&list, &good).unwrap();
    let file = f.dir.join("rel").join(asset());
    let sum = f.dir.join("rel").join(format!("{}.sha256", asset()));
    let fine = fs::read(&file).unwrap();
    fs::write(&file, "#!/bin/sh\nexec sleep 60\n").unwrap();
    fs::write(&sum, format!("{}  x\n", sha256(&file))).unwrap();
    assert_eq!(check("it never answers"), current);

    // One that ends, and leaves a program behind that holds its output: asked for 60 seconds.
    let left = f.dir.join("left");
    fs::write(
        &file,
        format!("#!/bin/sh\nsleep 60 &\necho $! > '{}'\n", left.display()),
    )
    .unwrap();
    fs::write(&sum, format!("{}  x\n", sha256(&file))).unwrap();
    let began = std::time::Instant::now();
    assert_eq!(check("it leaves a program behind"), current);
    assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());
    if !root() {
        let pid = fs::read_to_string(&left).unwrap();
        let there = Command::new("ps")
            .args(["-p", pid.trim()])
            .output()
            .unwrap();
        assert!(!text_of(&there).contains("sleep"), "it's still there");
    }

    // An old version under a new one's name.
    fs::write(&file, "#!/bin/sh\necho \"binx 0.0.1 (edition 2027)\"\n").unwrap();
    fs::write(&sum, format!("{}  x\n", sha256(&file))).unwrap();
    assert_eq!(check("an old version"), current);

    // And the real one, where nobody else can reach it until it's in its place.
    let seen = f.dir.join("seen");
    let text = String::from_utf8(fine).unwrap().replace(
        "#!/bin/sh\n",
        &format!(
            "#!/bin/sh\n[ -e '{0}' ] || (pwd; ls -ld . | cut -c1-10) > '{0}'\n",
            seen.display()
        ),
    );
    fs::write(&file, text).unwrap();
    fs::write(&sum, format!("{}  x\n", sha256(&file))).unwrap();
    // An administrator decides: it reaches everybody.
    let after = if root() { current } else { small.as_str() };
    assert_eq!(check("the real one"), after);
    if !root() {
        let seen = fs::read_to_string(&seen).unwrap();
        assert!(seen.contains("/bin/.binx-update-"), "{seen}");
        assert!(seen.contains("drwx------"), "{seen}");
    }
    let _ = fs::remove_dir_all(&f.dir);
}

/// What begins encrypted stays encrypted: curl is told to follow no other kind of address.
#[test]
fn a_redirect_never_leaves_encryption() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fake::new("redirect", "99.0.0");
    let tools = f.dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let curl = tools.join("curl");
    fs::write(&curl, "#!/bin/sh\necho \"$*\" > \"$0.asked\"\nexit 1\n").unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", tools.display(), std::env::var("PATH").unwrap());
    let asked = |url: &str| {
        let o = f.run(
            &f.bin,
            &["self-update", "--check"],
            &[("PATH", path.as_str()), ("BINX_RELEASES_URL", url)],
        );
        assert!(!o.status.success());
        fs::read_to_string(tools.join("curl.asked")).unwrap()
    };
    let https = asked("https://example.com/latest");
    assert!(https.contains("--proto =https --tlsv1.2"), "{https}");
    assert!(
        https.contains("--url https://example.com/latest"),
        "{https}"
    );
    // (a mirror of your own may be a folder)
    assert!(!asked("file:///nowhere").contains("--proto"));
    let _ = fs::remove_dir_all(&f.dir);
}

/// The next command says, once, that binx updated itself. What somebody else wrote in
/// that file isn't shown.
#[test]
fn an_update_is_told_once() {
    let current = env!("CARGO_PKG_VERSION");
    let f = Fake::new("told", current);
    fs::write(f.dir.join("a.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    fs::create_dir_all(f.dir.join("home")).unwrap();
    let updated = f.dir.join("home/updated");
    let say = |text: &str| {
        fs::write(&updated, text).unwrap();
        let o = f.run(&f.bin, &["check", "a.bx"], &[("BINX_UPDATE_CHECK", "1")]);
        err(&o)
    };
    let told = say(&format!("0.0.9\n{current}\n"));
    assert!(
        told.contains(&format!("note: binx updated itself, 0.0.9 → {current}."))
            && told.contains("BINX_NO_AUTO_UPDATE=1"),
        "{told}"
    );
    // Colors are for terminals.
    assert!(!told.contains('\x1b'), "{told:?}");
    assert!(!updated.exists());
    for odd in [
        "0.0.9\n0.0.10\n".to_string(),
        format!("\x1b[2J\n{current}\n"),
        String::new(),
    ] {
        assert!(!say(&odd).contains("updated itself"), "{odd:?}");
    }
    let _ = fs::remove_dir_all(&f.dir);
}

/// A new version is told from the moment it's known, also a small one that will install
/// itself; and who asks for it has it at once.
#[test]
fn a_small_version_can_be_had_at_once() {
    let (small, _) = next();
    let f = Fake::new("at-once", &small);
    fs::write(f.dir.join("a.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let today = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    f.published(String::from_utf8_lossy(&today.stdout).trim());
    assert!(f.binx(&["__update-check"]).status.success());
    let note = |envs: &[(&str, &str)]| {
        let mut all = vec![("BINX_UPDATE_CHECK", "1")];
        all.extend(envs);
        err(&f.run(&f.bin, &["check", "a.bx"], &all))
    };
    let (told, alone) = (note(&[]), "installs itself a day after");
    assert!(told.contains(&format!("binx {small} is out")), "{told}");
    assert!(told.contains("run `binx self-update`"), "{told}");
    assert_eq!(told.contains(alone), !root(), "{told}");
    let told = note(&[("BINX_NO_AUTO_UPDATE", "1")]);
    assert!(told.contains("is out") && !told.contains(alone), "{told}");
    let o = f.binx(&["self-update"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(f.version(), small);
    let _ = fs::remove_dir_all(&f.dir);
}

/// In a terminal the note is red, unless the person wants no colors.
#[test]
fn the_note_has_a_color_in_a_terminal() {
    let f = Fake::new("color", "99.0.0");
    fs::write(f.dir.join("a.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let cache = f.dir.join("home/update-check");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(&cache, "99999999999\n99.0.0\n").unwrap();
    // `script` gives the command a terminal.
    let line = format!("{} check a.bx", f.bin.display());
    let args: Vec<&str> = if cfg!(target_os = "macos") {
        vec!["-q", "/dev/null", "sh", "-c", &line]
    } else {
        vec!["-qec", &line, "/dev/null"]
    };
    let see = |envs: &[(&str, &str)]| {
        let o = f.run(Path::new("script"), &args, envs);
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let text = see(&[("TERM", "xterm"), ("NO_COLOR", "")]);
    assert!(
        text.contains("\x1b[31mnote: binx 99.0.0 is out"),
        "{text:?}"
    );
    let text = see(&[("TERM", "xterm"), ("NO_COLOR", "1")]);
    assert!(
        text.contains("note: binx 99.0.0 is out") && !text.contains("\x1b[3"),
        "{text:?}"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

/// A binx in a folder of the administrator: said before the download, with what to do.
/// (curl's "failure writing output" was all that came.)
#[test]
fn self_update_without_the_right_to_write() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fake::new("closed", "99.0.0");
    let bin = f.dir.join("bin");
    let mode = |m| fs::set_permissions(&bin, fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let open = fs::write(bin.join("x"), "").is_ok(); // (an administrator can)
    if !open {
        let o = f.binx(&["self-update"]);
        assert!(!o.status.success());
        let e = err(&o);
        assert!(e.contains("run `sudo binx self-update`"), "{e}");
        assert!(!e.contains("downloading"), "{e}");
    }
    mode(0o755);
    let _ = fs::remove_dir_all(&f.dir);
}

fn text_of(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

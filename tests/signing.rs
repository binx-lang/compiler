//! Signed packages (src/signing.rs): `binx sign` makes a release tag signed
//! with the author's SSH key; downloads check it with ssh-keygen, binx.lock
//! records the signer, and a version signed by someone else, or not signed
//! after signed ones, is refused. binx.json's "signers" and "signatures"
//! make the rules stricter. `binx verify` and `binx sbom` show the signers.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Lab {
    dir: PathBuf,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let dir = std::env::temp_dir().join(format!("binx-signing-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Lab { dir }
    }

    fn cmd(&self, prog: &str, at: &Path, args: &[&str]) -> Output {
        Command::new(prog)
            .args(args)
            .current_dir(at)
            .env("BINX_HOME", self.dir.join("home"))
            .env("GIT_AUTHOR_NAME", "Ana")
            .env("GIT_AUTHOR_EMAIL", "ana@example.com")
            .env("GIT_COMMITTER_NAME", "Ana")
            .env("GIT_COMMITTER_EMAIL", "ana@example.com")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("HOME", &self.dir)
            .output()
            .unwrap()
    }

    fn ok(&self, prog: &str, at: &Path, args: &[&str]) -> String {
        let o = self.cmd(prog, at, args);
        assert!(o.status.success(), "{prog} {args:?}: {}", text(&o));
        text(&o)
    }

    fn binx(&self, at: &Path, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_binx"), at, args)
    }

    /// A key pair: (private key file, its fingerprint).
    fn key(&self, name: &str) -> (String, String) {
        let f = self.dir.join(name);
        self.ok(
            "ssh-keygen",
            &self.dir,
            &[
                "-q",
                "-t",
                "ed25519",
                "-N",
                "",
                "-C",
                name,
                "-f",
                f.to_str().unwrap(),
            ],
        );
        let l = self.ok(
            "ssh-keygen",
            &self.dir,
            &["-lf", &format!("{}.pub", f.display())],
        );
        let fp = l.split_whitespace().nth(1).unwrap().to_string();
        (f.display().to_string(), fp)
    }

    /// A package `money` published at a bare repository; its working copy.
    fn package(&self) -> (String, PathBuf) {
        let bare = self.dir.join("money.git");
        self.ok(
            "git",
            &self.dir,
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        let src = self.dir.join("money-src");
        self.ok(
            "git",
            &self.dir,
            &["clone", "-q", bare.to_str().unwrap(), src.to_str().unwrap()],
        );
        fs::write(src.join("binx.json"), "{\n  \"name\": \"money\"\n}\n").unwrap();
        (format!("file://{}", bare.display()), src)
    }

    /// A new release: `factor` in money.bx, committed and pushed; signed
    /// with `key` (by `binx sign`) or tagged unsigned.
    fn release(&self, src: &Path, version: &str, factor: i64, key: Option<&str>) {
        fs::write(
            src.join("money.bx"),
            format!("fn double(x: Int) -> Int {{\n  x * {factor}\n}}\n"),
        )
        .unwrap();
        self.ok("git", src, &["add", "."]);
        self.ok("git", src, &["commit", "-qm", version]);
        self.ok("git", src, &["push", "-q", "origin", "HEAD:main"]);
        match key {
            Some(k) => {
                let out = self.binx(src, &["sign", version, "--key", k]);
                assert!(out.status.success(), "{}", text(&out));
            }
            None => {
                self.ok(
                    "git",
                    src,
                    &["tag", "-a", &format!("v{version}"), "-m", version],
                );
            }
        }
        self.ok(
            "git",
            src,
            &["push", "-q", "origin", &format!("v{version}")],
        );
    }

    /// A project using money, at `version`.
    fn app(&self, url: &str, version: &str, extra: &str) -> PathBuf {
        let app = self.dir.join("app");
        let _ = fs::remove_dir_all(&app);
        fs::create_dir_all(&app).unwrap();
        fs::write(
            app.join("binx.json"),
            format!(
                "{{\n  \"name\": \"app\",\n  \"dependencies\": {{\"money\": \"{url}@{version}\"}}{extra}\n}}\n"
            ),
        )
        .unwrap();
        fs::write(
            app.join("main.bx"),
            "import money\n\nfn main() {\n  print(money.double(21))\n}\n",
        )
        .unwrap();
        app
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn key_of(url: &str) -> String {
    url.trim_start_matches("file://")
        .trim_end_matches(".git")
        .to_string()
}

#[test]
fn a_signer_is_recorded_and_an_impostor_is_refused() {
    let lab = Lab::new("impostor");
    let (author, author_fp) = lab.key("author");
    let (thief, thief_fp) = lab.key("thief");
    let (url, src) = lab.package();
    let pkg = key_of(&url);

    // binx sign: the tag, its key, and what to tell users.
    fs::write(
        src.join("money.bx"),
        "fn double(x: Int) -> Int {\n  x * 2\n}\n",
    )
    .unwrap();
    lab.ok("git", &src, &["add", "."]);
    lab.ok("git", &src, &["commit", "-qm", "one"]);
    lab.ok("git", &src, &["push", "-q", "origin", "HEAD:main"]);
    let signed = lab.binx(&src, &["sign", "1.0.0", "--key", &author]);
    let out = text(&signed);
    assert!(signed.status.success(), "{out}");
    assert!(
        out.contains(&format!("signed v1.0.0 with the key {author_fp}")),
        "{out}"
    );
    assert!(
        out.contains("publish it:   git push origin v1.0.0"),
        "{out}"
    );
    assert!(
        out.contains(&format!("\"signers\": {{\"{pkg}\": [\"{author_fp}\"]}}")),
        "{out}"
    );
    lab.ok("git", &src, &["push", "-q", "origin", "v1.0.0"]);

    // The first download records the signer, and says so.
    let app = lab.app(&url, "1.0.0", "");
    let run = lab.binx(&app, &["run", "main.bx"]);
    assert!(run.status.success(), "{}", text(&run));
    assert!(text(&run).contains(&format!(
        "{pkg} v1.0.0 is signed by {author_fp}; binx.lock now records it, and a version signed by another key will be refused"
    )), "{}", text(&run));
    assert!(String::from_utf8_lossy(&run.stdout) == "42\n");
    let lock = fs::read_to_string(app.join("binx.lock")).unwrap();
    assert!(
        lock.contains(&format!("\"signer\": \"{author_fp}\"")),
        "{lock}"
    );

    // binx verify and binx sbom show it.
    let v = lab.binx(&app, &["verify"]);
    assert!(v.status.success(), "{}", text(&v));
    assert_eq!(
        String::from_utf8_lossy(&v.stdout),
        format!("signatures: checked: a signer, once seen, can't change\n  {pkg} v1.0.0: signed by {author_fp} (recorded in binx.lock)\n")
    );
    let sbom = lab.binx(&app, &["sbom"]);
    assert!(
        String::from_utf8_lossy(&sbom.stdout).contains(&format!("\"value\": \"{author_fp}\"")),
        "{}",
        text(&sbom)
    );

    // Someone else publishes 1.1.0 with their own key: refused, and
    // binx.json is left as it was.
    lab.release(&src, "1.1.0", 3, Some(&thief));
    let up = lab.binx(&app, &["update"]);
    assert!(!up.status.success());
    assert!(text(&up).contains(&format!(
        "{pkg} v1.1.0 is signed by {thief_fp}, but binx.lock says its earlier versions were signed by {author_fp}. Someone else may have published this version."
    )), "{}", text(&up));
    assert!(fs::read_to_string(app.join("binx.json"))
        .unwrap()
        .contains("@1.0.0"));
    let run = lab.binx(&app, &["run", "main.bx"]);
    assert!(
        String::from_utf8_lossy(&run.stdout) == "42\n",
        "{}",
        text(&run)
    );

    // Asking for it directly is refused too.
    let app2 = lab.app(&url, "1.1.0", "");
    fs::write(app2.join("binx.lock"), &lock).unwrap();
    let direct = lab.binx(&app2, &["run", "main.bx"]);
    assert!(!direct.status.success());
    assert!(text(&direct).contains("Someone else may have published this version"));

    // The author really changed keys: listing the new one accepts it.
    let app3 = lab.app(
        &url,
        "1.1.0",
        &format!(",\n  \"signers\": {{\"{pkg}\": [\"{thief_fp}\"]}}"),
    );
    fs::write(app3.join("binx.lock"), &lock).unwrap();
    let ok = lab.binx(&app3, &["run", "main.bx"]);
    assert!(ok.status.success(), "{}", text(&ok));
    assert!(String::from_utf8_lossy(&ok.stdout) == "63\n");
    let v = lab.binx(&app3, &["verify"]);
    assert!(
        text(&v).contains(&format!(
            "v1.1.0: signed by {thief_fp} (a signer binx.json lists)"
        )),
        "{}",
        text(&v)
    );
}

#[test]
fn an_unsigned_version_after_signed_ones_is_refused() {
    let lab = Lab::new("unsigned");
    let (author, author_fp) = lab.key("author");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.0.0", 2, Some(&author));
    let app = lab.app(&url, "1.0.0", "");
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["run", "main.bx"]);

    lab.release(&src, "1.1.0", 3, None);
    let up = lab.binx(&app, &["update"]);
    assert!(!up.status.success());
    assert!(text(&up).contains(&format!(
        "{pkg} v1.1.0 isn't signed, but binx.lock says its earlier versions were signed by {author_fp}. Someone else may have published this version"
    )), "{}", text(&up));
}

#[test]
fn required_and_pinned_signatures() {
    let lab = Lab::new("rules");
    let (author, author_fp) = lab.key("author");
    let (_, other_fp) = lab.key("other");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.0.0", 2, None);
    lab.release(&src, "1.1.0", 3, Some(&author));

    // Unsigned packages are fine by default, and binx verify says so.
    let app = lab.app(&url, "1.0.0", "");
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["run", "main.bx"]);
    let v = lab.binx(&app, &["verify"]);
    assert!(
        text(&v).contains(&format!("{pkg} v1.0.0: not signed")),
        "{}",
        text(&v)
    );

    // "required": unsigned is refused, signed is fine.
    let app = lab.app(&url, "1.0.0", ",\n  \"signatures\": \"required\"");
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(text(&o).contains(&format!(
        "{pkg} v1.0.0 isn't signed, and binx.json says \"signatures\": \"required\". Pick a signed version, or ask its author to sign their releases (`binx sign`)"
    )), "{}", text(&o));
    let app = lab.app(&url, "1.1.0", ",\n  \"signatures\": \"required\"");
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = lab.binx(&app, &["verify"]);
    assert!(
        text(&v).starts_with("signatures: required: every package must be signed\n"),
        "{}",
        text(&v)
    );

    // "pinned": a package needs its signers listed...
    let app = lab.app(&url, "1.1.0", ",\n  \"signatures\": \"pinned\"");
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(text(&o).contains(&format!(
        "binx.json says \"signatures\": \"pinned\", so every package needs its signers listed, and {pkg} has none"
    )), "{}", text(&o));
    // ...and the right ones.
    let app = lab.app(
        &url,
        "1.1.0",
        &format!(
            ",\n  \"signatures\": \"pinned\",\n  \"signers\": {{\"{pkg}\": [\"{other_fp}\"]}}"
        ),
    );
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(text(&o).contains(&format!(
        "{pkg} v1.1.0 is signed by {author_fp}, which isn't one of the keys binx.json lists for it under \"signers\" ({other_fp})"
    )), "{}", text(&o));
    let app = lab.app(
        &url,
        "1.1.0",
        &format!(",\n  \"signatures\": \"pinned\",\n  \"signers\": {{\"{pkg}\": [\"{other_fp}\", \"{author_fp}\"]}}"),
    );
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = lab.binx(&app, &["verify"]);
    assert!(
        text(&v).starts_with(
            "signatures: pinned: every package must be signed by a key listed in binx.json\n"
        ),
        "{}",
        text(&v)
    );

    // Listed signers but an unsigned version.
    let app = lab.app(
        &url,
        "1.0.0",
        &format!(",\n  \"signers\": {{\"{pkg}\": [\"{author_fp}\"]}}"),
    );
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(
        text(&o).contains(&format!(
        "{pkg} v1.0.0 isn't signed, but binx.json lists the keys that sign it under \"signers\""
    )),
        "{}",
        text(&o)
    );

    // Mistakes in binx.json.
    for (extra, msg) in [
        (
            ",\n  \"signatures\": \"strict\"".to_string(),
            "\"signatures\" is \"checked\" (the default), \"required\" or \"pinned\"",
        ),
        (
            ",\n  \"signers\": [\"x\"]".to_string(),
            "\"signers\" must look like {\"github.com/acme/money\": [\"SHA256:...\"]}",
        ),
        (
            format!(",\n  \"signers\": {{\"{pkg}\": [\"abc\"]}}"),
            "\"signers\": \"abc\" isn't a key fingerprint",
        ),
        (
            format!(",\n  \"signers\": {{\"{pkg}\": []}}"),
            "lists no key: give at least one, or remove it",
        ),
        // By its name, or with a version, it would protect nothing.
        (
            format!(",\n  \"signers\": {{\"money\": [\"{author_fp}\"]}}"),
            "\"signers\" takes a package's address, not its name: write \"",
        ),
        (
            format!(",\n  \"signers\": {{\"{url}@1.1.0\": [\"{author_fp}\"]}}"),
            "\"signers\" takes a package's address without a version: write \"",
        ),
    ] {
        let app = lab.app(&url, "1.1.0", &extra);
        let o = lab.binx(&app, &["run", "main.bx"]);
        assert!(!o.status.success(), "{extra}");
        assert!(text(&o).contains(msg), "{extra}: {}", text(&o));
    }
}

/// A key listed for `https://github.com/acme/money.git` counted for nothing, without a word:
/// only the address exactly as BinX writes it was looked at.
#[test]
fn a_listed_key_counts_however_the_address_is_written() {
    let lab = Lab::new("spelled");
    let (author, author_fp) = lab.key("author");
    let (_, other_fp) = lab.key("other");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.1.0", 3, Some(&author));
    for written in [
        pkg.clone(),
        url.clone(),
        format!("{url}/"),
        url.trim_end_matches(".git").to_string(),
    ] {
        for (fp, fine) in [(&other_fp, false), (&author_fp, true)] {
            let extra = format!(",\n  \"signers\": {{\"{written}\": [\"{fp}\"]}}");
            let app = lab.app(&url, "1.1.0", &extra);
            let o = lab.binx(&app, &["run", "main.bx"]);
            assert_eq!(o.status.success(), fine, "{written}: {}", text(&o));
            let refused = text(&o).contains("which isn't one of the keys binx.json lists for it");
            assert_eq!(refused, !fine, "{written}: {}", text(&o));
        }
        let v = lab.binx(&lab.dir.join("app"), &["verify"]);
        assert!(
            text(&v).contains("(a signer binx.json lists)"),
            "{written}: {}",
            text(&v)
        );
    }

    // One that the program doesn't have: said, and nothing stops.
    let extra = format!(",\n  \"signers\": {{\"example.com/acme/monye\": [\"{author_fp}\"]}}");
    let app = lab.app(&url, "1.1.0", &extra);
    let o = lab.binx(&app, &["run", "main.bx"]);
    let said = "warning: binx.json: \"signers\" names example.com/acme/monye, and this program has no such package: it does nothing";
    assert!(
        o.status.success() && text(&o).contains(said),
        "{}",
        text(&o)
    );
}

#[test]
fn a_tag_changed_after_signing_is_refused() {
    let lab = Lab::new("tampered");
    let (author, _) = lab.key("author");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.0.0", 2, Some(&author));

    // Someone rewrites the tag's message, keeping the old signature.
    let raw = lab.ok("git", &src, &["cat-file", "tag", "v1.0.0"]);
    let forged = raw.replacen("1.0.0\n-----BEGIN", "1.0.0, now better\n-----BEGIN", 1);
    assert_ne!(raw, forged);
    let file = lab.dir.join("forged-tag");
    fs::write(&file, &forged).unwrap();
    let obj = Command::new("git")
        .args(["mktag"])
        .current_dir(&src)
        .stdin(fs::File::open(&file).unwrap())
        .output()
        .unwrap();
    assert!(obj.status.success(), "{}", text(&obj));
    let obj = String::from_utf8_lossy(&obj.stdout).trim().to_string();
    lab.ok("git", &src, &["update-ref", "refs/tags/v1.0.0", &obj]);
    lab.ok("git", &src, &["push", "-q", "--force", "origin", "v1.0.0"]);

    let app = lab.app(&url, "1.0.0", "");
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(
        text(&o).contains(&format!(
            "the signature on {pkg}'s tag v1.0.0 doesn't check out ("
        )),
        "{}",
        text(&o)
    );
    assert!(
        text(&o).contains("the tag was changed after it was signed"),
        "{}",
        text(&o)
    );
    // Nothing of it stays in the download cache.
    assert!(
        !lab.dir.join("home/packages").exists()
            || fs::read_dir(lab.dir.join("home/packages"))
                .unwrap()
                .all(|e| {
                    let p = e.unwrap().path();
                    walk_has_no_money(&p)
                })
    );
}

fn walk_has_no_money(p: &Path) -> bool {
    if p.join("money.bx").exists() {
        return false;
    }
    fs::read_dir(p)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .all(|e| !e.path().is_dir() || walk_has_no_money(&e.path()))
        })
        .unwrap_or(true)
}

#[test]
fn vendored_and_cached_copies_keep_their_signer() {
    let lab = Lab::new("vendor");
    let (author, author_fp) = lab.key("author");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.0.0", 2, Some(&author));
    let app = lab.app(&url, "1.0.0", "");
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["run", "main.bx"]);

    // A copy in vendor/: binx.lock's signer stands.
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["vendor"]);
    let _ = fs::remove_dir_all(lab.dir.join("home"));
    let v = lab.binx(&app, &["verify"]);
    assert!(
        text(&v).contains(&format!("{pkg} v1.0.0: signed by {author_fp}")),
        "{}",
        text(&v)
    );
    let _ = fs::remove_dir_all(app.join("vendor"));

    // A download cache made before signatures were checked (no
    // .binx-signer): downloaded again, and checked.
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["run", "main.bx"]);
    let mut found = None;
    let mut stack = vec![lab.dir.join("home/packages")];
    while let Some(d) = stack.pop() {
        if d.join(".binx-signer").exists() {
            found = Some(d.clone());
        }
        for e in fs::read_dir(&d).unwrap().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            }
        }
    }
    let cached = found.expect("a cached copy with its signer");
    assert_eq!(
        fs::read_to_string(cached.join(".binx-signer")).unwrap(),
        author_fp
    );
    fs::remove_file(cached.join(".binx-signer")).unwrap();
    let again = lab.binx(&app, &["run", "main.bx"]);
    assert!(again.status.success(), "{}", text(&again));
    assert!(text(&again).contains("downloading"), "{}", text(&again));
    assert_eq!(
        fs::read_to_string(cached.join(".binx-signer")).unwrap(),
        author_fp
    );
}

/// An old signed tag, listed again as a newer version by someone who can
/// push but hasn't the key, is refused: its author signed another number.
#[test]
fn an_old_signed_tag_cannot_return_as_a_new_version() {
    let lab = Lab::new("replay");
    let (author, _) = lab.key("author");
    let (url, src) = lab.package();
    lab.release(&src, "1.0.0", 2, Some(&author));
    lab.release(&src, "1.1.0", 3, Some(&author));
    let app = lab.app(&url, "1.1.0", "");
    lab.ok(env!("CARGO_BIN_EXE_binx"), &app, &["run", "main.bx"]);
    let before = fs::read_to_string(app.join("binx.lock")).unwrap();

    lab.ok(
        "git",
        &src,
        &["push", "-q", "origin", "v1.0.0:refs/tags/v1.9.0"],
    );
    let o = lab.binx(&app, &["update"]);
    assert!(!o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("tag v1.9.0 was signed as v1.0.0"),
        "{}",
        text(&o)
    );
    assert_eq!(fs::read_to_string(app.join("binx.lock")).unwrap(), before);
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(text(&o).ends_with("63\n"), "{}", text(&o));
}

/// A copy in vendor/ follows the same rules as a download: binx.lock says
/// who signed it, and a copy it has no signer for isn't signed.
#[test]
fn vendored_copies_follow_the_rules() {
    let lab = Lab::new("vendor-rules");
    let (author, author_fp) = lab.key("author");
    let (_, other_fp) = lab.key("other");
    let (url, src) = lab.package();
    let pkg = key_of(&url);
    lab.release(&src, "1.0.0", 2, None);
    lab.release(&src, "1.1.0", 3, Some(&author));
    let binx = env!("CARGO_BIN_EXE_binx");
    let settings = |app: &Path, version: &str, extra: &str| {
        fs::write(
            app.join("binx.json"),
            format!("{{\"name\": \"app\", \"dependencies\": {{\"money\": \"{url}@{version}\"}}{extra}}}"),
        )
        .unwrap();
    };
    let listed = |fp: &str| format!(", \"signers\": {{\"{pkg}\": [\"{fp}\"]}}");
    let refused = |app: &Path, why: &str| {
        for command in [&["run", "main.bx"][..], &["verify"], &["vendor"]] {
            let o = lab.binx(app, command);
            assert!(!o.status.success(), "{command:?}: {}", text(&o));
            assert!(text(&o).contains(why), "{command:?}: {}", text(&o));
        }
    };

    // Not signed.
    let app = lab.app(&url, "1.0.0", "");
    lab.ok(binx, &app, &["vendor"]);
    lab.ok(binx, &app, &["run", "main.bx"]);
    settings(&app, "1.0.0", ", \"signatures\": \"required\"");
    refused(&app, "binx.lock has no signer for it");
    settings(&app, "1.0.0", &listed(&author_fp));
    refused(&app, "binx.lock has no signer for it");
    settings(&app, "1.0.0", ", \"signatures\": \"pinned\"");
    refused(&app, "every package needs its signers listed");

    // Signed.
    let app = lab.app(&url, "1.1.0", "");
    lab.ok(binx, &app, &["vendor"]);
    settings(&app, "1.1.0", ", \"signatures\": \"required\"");
    lab.ok(binx, &app, &["run", "main.bx"]);
    settings(&app, "1.1.0", &listed(&author_fp));
    lab.ok(binx, &app, &["run", "main.bx"]);
    settings(&app, "1.1.0", &listed(&other_fp));
    refused(&app, "isn't one of the keys binx.json lists");

    // A copy binx.lock knows nothing about (its entry was removed): the
    // signature is read from the repository, never assumed.
    settings(&app, "1.1.0", "");
    fs::remove_file(app.join("binx.lock")).unwrap();
    let v = lab.binx(&app, &["verify"]);
    assert!(
        text(&v).contains(&format!("{pkg} v1.1.0: signed by {author_fp}")),
        "{}",
        text(&v)
    );
}

#[test]
fn binx_sign_explains_its_mistakes() {
    let lab = Lab::new("sign");
    let (author, _) = lab.key("author");
    let (_, src) = lab.package();
    lab.release(&src, "1.0.0", 2, Some(&author));

    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["sign"], "binx sign needs the version to release, like binx sign 1.2.0"),
        (vec!["sign", "1.2"], "binx sign 1.2: a version is three numbers, like 1.2.0"),
        (vec!["sign", "1.0.0", "2.0.0"], "binx sign takes one version, like binx sign 1.2.0"),
        (vec!["sign", "--fast"], "binx sign: unknown option --fast (usage: binx sign 1.2.0 [--key file])"),
        (vec!["sign", "2.0.0", "--key"], "--key needs the file of your SSH key, like --key ~/.ssh/id_ed25519.pub"),
        (vec!["sign", "1.0.0", "--key", &author], "binx sign: the tag v1.0.0 already exists: a released version never changes, so release the next one"),
    ];
    for (args, msg) in cases {
        let o = lab.binx(&src, &args);
        assert!(!o.status.success(), "{args:?}");
        assert!(text(&o).contains(msg), "{args:?}: {}", text(&o));
    }

    // Uncommitted changes, no key, not a package, not a repository.
    fs::write(src.join("notes.txt"), "draft").unwrap();
    let o = lab.binx(&src, &["sign", "2.0.0", "--key", &author]);
    assert!(
        text(&o).contains("binx sign: commit your changes first"),
        "{}",
        text(&o)
    );
    fs::remove_file(src.join("notes.txt")).unwrap();
    let o = lab.binx(&src, &["sign", "2.0.0"]);
    assert!(text(&o).contains("binx sign: no SSH key found: make one with `ssh-keygen -t ed25519`, or give yours with --key"), "{}", text(&o));
    let o = lab.binx(&lab.dir, &["sign", "2.0.0"]);
    assert!(
        text(&o).contains("binx sign: run it in a package's folder (one with a binx.json)"),
        "{}",
        text(&o)
    );
    let loose = lab.dir.join("loose");
    fs::create_dir_all(&loose).unwrap();
    fs::write(loose.join("binx.json"), "{\n  \"name\": \"loose\"\n}\n").unwrap();
    let o = lab.binx(&loose, &["sign", "1.0.0"]);
    assert!(
        text(&o).contains("binx sign: this folder isn't a git repository"),
        "{}",
        text(&o)
    );
    // A key git can't use.
    let o = lab.binx(&src, &["sign", "2.0.0", "--key", "/nonexistent/key"]);
    assert!(
        text(&o).contains("binx sign: there's no key file /nonexistent/key"),
        "{}",
        text(&o)
    );
    // A file that isn't a key: git refuses, and no tag is left behind.
    fs::write(lab.dir.join("not-a-key"), "hello").unwrap();
    let o = lab.binx(
        &src,
        &[
            "sign",
            "2.0.0",
            "--key",
            lab.dir.join("not-a-key").to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
    // (Some versions of git refuse; others make the tag unsigned, which
    // binx sign catches.)
    assert!(
        text(&o).contains("binx sign: git couldn't sign the tag")
            || text(&o).contains("binx sign: git made the tag v2.0.0, but didn't sign it"),
        "{}",
        text(&o)
    );
    assert_eq!(lab.ok("git", &src, &["tag"]), "v1.0.0\n");
    let o = lab.binx(&src, &["verify", "--all"]);
    assert!(
        text(&o).contains("binx verify: unknown option `--all` (it takes none)"),
        "{}",
        text(&o)
    );
}

/// Keys of the kind ssh-mldsa44-ed25519 (Ed25519 and ML-DSA together, both
/// needed) sign packages like any other SSH key, where OpenSSH has them.
#[test]
fn keys_that_hold_against_quantum_computers() {
    let kinds = Command::new("ssh").args(["-Q", "key-sig"]).output();
    if !kinds.is_ok_and(|o| text(&o).contains("ssh-mldsa44-ed25519\n")) {
        skip(
            "openssh-mldsa",
            "this computer's OpenSSH doesn't have ssh-mldsa44-ed25519 keys",
        );
        return;
    }
    let lab = Lab::new("quantum");
    let key = lab.dir.join("author").display().to_string();
    let make = ["-q", "-t", "mldsa44-ed25519", "-N", "", "-f", &key];
    lab.ok("ssh-keygen", &lab.dir, &make);
    let shown = lab.ok("ssh-keygen", &lab.dir, &["-lf", &format!("{key}.pub")]);
    let fp = shown.split_whitespace().nth(1).unwrap();

    let (url, src) = lab.package();
    lab.release(&src, "1.0.0", 2, Some(&key));
    let app = lab.app(&url, "v1.0.0", "");
    let o = lab.binx(&app, &["run", "main.bx"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("42"), "{}", text(&o));
    let lock = fs::read_to_string(app.join("binx.lock")).unwrap();
    assert!(lock.contains(fp), "{lock}");
}

/// An older OpenSSH can't check such a signature. That is refused, and said
/// as it is: nobody changed the tag.
#[test]
fn a_key_openssh_does_not_know_is_said_as_it_is() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new("older-ssh");
    let (author, _) = lab.key("author");
    let (url, src) = lab.package();
    lab.release(&src, "1.0.0", 2, Some(&author));
    let app = lab.app(&url, "v1.0.0", "");

    // What OpenSSH 9.2 answers for an ssh-mldsa44-ed25519 signature.
    let bin = lab.dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("ssh-keygen");
    fs::write(
        &fake,
        "#!/bin/sh\ncat >/dev/null\necho 'sshsig_wrap_verify: parse signature object: unknown or unsupported key type' >&2\necho 'Could not verify signature.'\nexit 255\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&app)
        .env("BINX_HOME", lab.dir.join("home"))
        .env("HOME", &lab.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!o.status.success());
    let said = text(&o);
    assert!(said.contains("'s tag v1.0.0 can't be checked here: it is signed with a kind of key this computer's OpenSSH doesn't know"), "{said}");
    assert!(!said.contains("was changed"), "{said}");
}

//! Signed packages. A package's author signs each release's tag with their
//! SSH key (`binx sign 1.2.0`, or git's own `git tag -s` with
//! `gpg.format=ssh`, the signatures GitHub shows as "Verified"). When BinX
//! downloads a version, it checks the tag's signature with the system's
//! `ssh-keygen` and records who signed it in binx.lock, as SSH records a
//! server's key the first time: a later version signed by another key, or
//! not signed at all, is refused, because someone else may have published
//! it. binx.json can go further: `"signers"` names the keys a package must
//! be signed with, and `"signatures": "required"` (or `"pinned"`) refuses
//! unsigned packages (or packages without listed signers).
//!
//! No cryptography is written here: git makes the signatures and OpenSSH
//! checks them, both of which security teams already trust.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::jsonv::J;

/// Who signed a downloaded version.
#[derive(Clone, Debug, PartialEq)]
pub enum Signer {
    /// Signed, by the key with this fingerprint (`SHA256:...`).
    Signed(String),
    /// No signed tag for this version (an unsigned or lightweight tag, a
    /// branch, or a commit).
    Unsigned,
    /// Not known from the files (a vendored copy): what binx.lock recorded
    /// for this same commit, when it was downloaded.
    FromLock(Option<String>),
}

impl Signer {
    /// As written in the download cache's `.binx-signer`.
    pub fn to_file(&self) -> String {
        match self {
            Signer::Signed(fp) => fp.clone(),
            _ => "unsigned".into(),
        }
    }

    pub fn from_file(text: &str) -> Signer {
        match text.trim() {
            t if t.starts_with("SHA256:") => Signer::Signed(t.to_string()),
            _ => Signer::Unsigned,
        }
    }
}

/// How strict the project is (`"signatures"` in binx.json).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    /// The default: check signatures when there are some, record the
    /// signer, and refuse a change of signer.
    Checked,
    /// Every downloaded package must be signed.
    Required,
    /// Every downloaded package must be signed by a key listed for it in
    /// `"signers"`.
    Pinned,
}

/// The project's signature settings: `"signatures"` and `"signers"`.
pub struct Policy {
    pub rule: Rule,
    pub signers: HashMap<String, Vec<String>>,
}

impl Policy {
    /// The keys listed for the package at `address`. GitHub and its like take it in any
    /// capitals, so these do too: else a capital would switch the protection off.
    pub fn keys_of(&self, address: &str) -> Option<&Vec<String>> {
        let mut all = self.signers.iter();
        self.signers.get(address).or_else(|| {
            all.find(|(k, _)| k.eq_ignore_ascii_case(address))
                .map(|(_, keys)| keys)
        })
    }
}

pub fn policy(json: &J, file: &Path) -> Result<Policy, String> {
    let rule = match json.get("signatures") {
        None => Rule::Checked,
        Some(v) => match v.str() {
            Some("checked") => Rule::Checked,
            Some("required") => Rule::Required,
            Some("pinned") => Rule::Pinned,
            _ => {
                return Err(format!(
                    "{}: \"signatures\" is \"checked\" (the default), \"required\" or \"pinned\"",
                    file.display()
                ))
            }
        },
    };
    let mut signers = HashMap::new();
    if let Some(s) = json.get("signers") {
        let bad = || {
            format!(
                "{}: \"signers\" must look like {{\"github.com/acme/money\": [\"SHA256:...\"]}}: each package, and the fingerprints of the keys that may sign it (`binx verify` shows them)",
                file.display()
            )
        };
        let J::Obj(kv) = s else { return Err(bad()) };
        for (pkg, v) in kv {
            let J::Arr(xs) = v else { return Err(bad()) };
            let mut fps = Vec::new();
            for x in xs {
                let fp = x.str().ok_or_else(bad)?;
                if !valid_fingerprint(fp) {
                    return Err(format!(
                        "{}: \"signers\": \"{fp}\" isn't a key fingerprint: they look like \"SHA256:\" and 43 letters and digits, as `binx verify` and `ssh-keygen -l` show them",
                        file.display()
                    ));
                }
                fps.push(fp.to_string());
            }
            if fps.is_empty() {
                return Err(format!(
                    "{}: \"signers\": `{pkg}` lists no key: give at least one, or remove it",
                    file.display()
                ));
            }
            signers.insert(pkg.clone(), fps);
        }
    }
    Ok(Policy { rule, signers })
}

fn valid_fingerprint(fp: &str) -> bool {
    fp.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 43
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("cannot run git ({e})"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// The version's tag at `commit`, in the clone at `repo` (`v1.2.0` or
/// `1.2.0`), if there is one.
fn tag_for(repo: &Path, commit: &str, version: &str) -> Option<String> {
    let out = git(repo, &["tag", "--points-at", commit]).ok()?;
    String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .find(|t| t.strip_prefix('v').unwrap_or(t) == version.strip_prefix('v').unwrap_or(version))
        .map(str::to_string)
}

/// Who signed `version` (its tag pointing at `commit`) in the clone at
/// `repo`. An error if the tag carries a signature that doesn't check out:
/// the tag was changed after it was signed.
pub fn signer(repo: &Path, commit: &str, version: &str, what: &str) -> Result<Signer, String> {
    let Some(tag) = tag_for(repo, commit, version) else {
        return Ok(Signer::Unsigned);
    };
    let kind = git(repo, &["cat-file", "-t", &tag])?;
    if String::from_utf8_lossy(&kind).trim() != "tag" {
        return Ok(Signer::Unsigned); // a lightweight tag: nothing to sign
    }
    let body = git(repo, &["cat-file", "tag", &tag])?;
    const BEGIN: &[u8] = b"-----BEGIN SSH SIGNATURE-----";
    let Some(at) = body.windows(BEGIN.len()).position(|w| w == BEGIN) else {
        return Ok(Signer::Unsigned); // not signed, or signed with GPG
    };
    let (payload, sig) = body.split_at(at);
    // The tag's own name is inside what was signed. The name git lists it
    // under isn't: anyone who can push could list an old signed tag again
    // as a new version.
    let signed_as = String::from_utf8_lossy(payload)
        .lines()
        .take_while(|l| !l.is_empty())
        .find_map(|l| l.strip_prefix("tag ").map(str::to_string))
        .unwrap_or_default();
    if signed_as != tag {
        return Err(format!(
            "{what}'s tag {tag} was signed as {signed_as}: someone published an old signed version again under a new number. Don't use this version"
        ));
    }
    check(payload, sig, "git").map(Signer::Signed).map_err(|why| {
        if why == NEWER_KEY {
            return format!("{what}'s tag {tag} can't be checked here: {why}");
        }
        format!("the signature on {what}'s tag {tag} doesn't check out ({why}): the tag was changed after it was signed, so these may not be its author's files. Don't use this version")
    })
}

/// Why `check` can't say anything about a signature: it isn't a bad one.
const NEWER_KEY: &str = "it is signed with a kind of key this computer's OpenSSH doesn't know. Keys that hold against quantum computers (ssh-mldsa44-ed25519) need OpenSSH 10.6 or newer";

/// Checks an SSH signature (`ssh-keygen -Y`) of `payload` in namespace
/// `ns`: the signing key's fingerprint, or why not.
pub fn check(payload: &[u8], sig: &[u8], ns: &str) -> Result<String, String> {
    let dir = crate::private_dir("sig")?;
    let sig_file = dir.join("sig");
    std::fs::write(&sig_file, sig).map_err(|e| e.to_string())?;
    let child = Command::new("ssh-keygen")
        .args(["-Y", "check-novalidate", "-n", ns, "-s"])
        .arg(&sig_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "cannot run ssh-keygen ({e}): checking signed packages needs OpenSSH 8.1 or newer installed"
            ));
        }
    };
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("piped");
        let _ = stdin.write_all(payload);
    }
    let out = child.wait_with_output().map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(&dir);
    let out = out?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        if text.contains("unknown or unsupported key type") {
            return Err(NEWER_KEY.to_string());
        }
        return Err(text
            .trim()
            .lines()
            .next()
            .unwrap_or("not valid")
            .to_string());
    }
    text.split_whitespace()
        .find(|w| w.starts_with("SHA256:"))
        .map(str::to_string)
        .ok_or_else(|| format!("ssh-keygen said: {}", text.trim()))
}

/// Applies the project's rules to `key` at `version`, signed by `got`,
/// knowing who signed its earlier versions (`seen`, from binx.lock). The
/// signer to record in binx.lock.
pub fn decide(
    key: &str,
    version: &str,
    got: &Signer,
    seen: Option<&str>,
    policy: &Policy,
) -> Result<Option<String>, String> {
    let mut unsigned = "isn't signed";
    let got = match got {
        Signer::FromLock(fp) => {
            unsigned = "is copied in vendor/, and binx.lock has no signer for it (if it was locked by an older binx, delete that copy and run `binx vendor` to check it)";
            fp.as_deref()
        }
        Signer::Signed(fp) => Some(fp.as_str()),
        Signer::Unsigned => None,
    };
    if let Some(listed) = policy.keys_of(key) {
        return match got {
            Some(fp) if listed.iter().any(|l| l == fp) => Ok(Some(fp.to_string())),
            Some(fp) => Err(format!(
                "{key} {version} is signed by {fp}, which isn't one of the keys binx.json lists for it under \"signers\" ({}). Someone else may have published this version: don't use it until its author confirms the new key",
                listed.join(", ")
            )),
            None => Err(format!(
                "{key} {version} {unsigned}, but binx.json lists the keys that sign it under \"signers\". Someone else may have published this version: don't use it until its author confirms it"
            )),
        };
    }
    if policy.rule == Rule::Pinned {
        return Err(format!(
            "binx.json says \"signatures\": \"pinned\", so every package needs its signers listed, and {key} has none. Run `binx verify` to see who signs it, check that key with its author, then add it: \"signers\": {{\"{key}\": [\"SHA256:...\"]}}"
        ));
    }
    match (got, seen) {
        (Some(fp), Some(old)) if fp != old => Err(format!(
            "{key} {version} is signed by {fp}, but binx.lock says its earlier versions were signed by {old}. Someone else may have published this version. If its author really changed keys (they'd say so somewhere you trust), add the new key to binx.json: \"signers\": {{\"{key}\": [\"{fp}\"]}}"
        )),
        (None, Some(old)) => Err(format!(
            "{key} {version} isn't signed, but binx.lock says its earlier versions were signed by {old}. Someone else may have published this version: don't use it until its author confirms it"
        )),
        (None, None) if policy.rule == Rule::Required => Err(format!(
            "{key} {version} {unsigned}, and binx.json says \"signatures\": \"required\". Pick a signed version, or ask its author to sign their releases (`binx sign`)"
        )),
        (fp, _) => Ok(fp.map(str::to_string)),
    }
}

/// `binx sign 1.2.0 [--key file]`, in a package's folder: makes the tag
/// `v1.2.0`, signed with the author's SSH key, and checks it.
pub fn sign_cmd(args: &[String]) -> Result<(), String> {
    let mut version: Option<&str> = None;
    let mut key: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--key" => key = Some(
                it.next()
                    .ok_or(
                        "--key needs the file of your SSH key, like --key ~/.ssh/id_ed25519.pub",
                    )?
                    .clone(),
            ),
            a if a.starts_with('-') => crate::mistyped(format!(
                "binx sign: unknown option {a} (usage: binx sign 1.2.0 [--key file])"
            )),
            v => {
                if version.is_some() {
                    crate::mistyped("binx sign takes one version, like binx sign 1.2.0");
                }
                version = Some(v);
            }
        }
    }
    let version = version.unwrap_or_else(|| {
        crate::mistyped("binx sign needs the version to release, like binx sign 1.2.0")
    });
    let v = version.strip_prefix('v').unwrap_or(version);
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!(
            "binx sign {version}: a version is three numbers, like 1.2.0"
        ));
    }
    let here = Path::new(".");
    if !here.join(crate::pkg::MANIFEST).is_file() {
        return Err("binx sign: run it in a package's folder (one with a binx.json)".into());
    }
    let name = crate::pkg::project_json(here)?
        .get("name")
        .and_then(J::str)
        .unwrap_or("")
        .to_string();
    git(here, &["rev-parse", "--git-dir"]).map_err(|_| {
        "binx sign: this folder isn't a git repository: a package is published as one".to_string()
    })?;
    let tag = format!("v{v}");
    if git(
        here,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/tags/{tag}"),
        ],
    )
    .is_ok()
    {
        return Err(format!("binx sign: the tag {tag} already exists: a released version never changes, so release the next one"));
    }
    if !git(here, &["status", "--porcelain"])?.is_empty() {
        return Err("binx sign: commit your changes first: the tag signs the last commit, and these files aren't in it".into());
    }
    // The key: --key, git's own setting, or the usual ed25519 key.
    let key = match key {
        Some(k) => k,
        None => match git(here, &["config", "user.signingkey"]) {
            Ok(k) if !k.is_empty() => String::from_utf8_lossy(&k).trim().to_string(),
            _ => {
                let home = std::env::var("HOME").unwrap_or_default();
                let def = format!("{home}/.ssh/id_ed25519.pub");
                if !Path::new(&def).is_file() {
                    return Err("binx sign: no SSH key found: make one with `ssh-keygen -t ed25519`, or give yours with --key".into());
                }
                def
            }
        },
    };
    let key = if let Some(rest) = key.strip_prefix("~/") {
        format!("{}/{rest}", std::env::var("HOME").unwrap_or_default())
    } else {
        key
    };
    if !key.starts_with("key::") && !Path::new(&key).is_file() {
        return Err(format!("binx sign: there's no key file {key}"));
    }
    let made = git(
        here,
        &[
            "-c",
            "gpg.format=ssh",
            "-c",
            &format!("user.signingkey={key}"),
            "tag",
            "-s",
            &tag,
            "-m",
            &format!("{name} {v}"),
        ],
    )
    .map_err(|e| format!("binx sign: git couldn't sign the tag: {e}"));
    // Whatever went wrong, no unsigned or half-made tag stays behind.
    let checked = made.and_then(|_| {
        let head = String::from_utf8_lossy(&git(here, &["rev-parse", "HEAD"])?)
            .trim()
            .to_string();
        match signer(here, &head, v, &name)? {
            Signer::Signed(fp) => Ok(fp),
            _ => Err(format!(
                "binx sign: git made the tag {tag}, but didn't sign it"
            )),
        }
    });
    let fp = match checked {
        Ok(fp) => fp,
        Err(e) => {
            let _ = git(here, &["tag", "-d", &tag]);
            return Err(e);
        }
    };
    let origin = git(here, &["remote", "get-url", "origin"])
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
        .unwrap_or_default();
    let pkg = origin
        .trim_start_matches("https://")
        .trim_start_matches("git@")
        .replacen(':', "/", 1)
        .trim_end_matches(".git")
        .to_string();
    let pkg = if pkg.is_empty() {
        format!("<where {name} is published>")
    } else {
        pkg
    };
    println!("signed {tag} with the key {fp}");
    println!("  publish it:   git push origin {tag}");
    println!("  users can require your key in their binx.json:");
    println!("    \"signers\": {{\"{pkg}\": [\"{fp}\"]}}");
    println!("  (publish that fingerprint where they can trust it: your README, your website)");
    Ok(())
}

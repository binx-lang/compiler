//! `binx audit`: the project's packages with known security problems, like
//! `npm audit`, `cargo audit` and `govulncheck`.
//!
//! The advisories are one public file, `advisories.json` in the
//! binx-packages/packages repository, where anyone can report a problem
//! (packages/README.md says how). `binx audit` downloads it, keeps a copy
//! in ~/.binx/cache for when there's no network, and checks every package
//! in binx.lock, the ones that come through other packages too.
//!
//! `BINX_ADVISORIES_URL` reads the list from elsewhere: a mirror, or a file.
//!
//! ```json
//! {"advisories": [{
//!   "id": "BINX-2027-0001",
//!   "package": "github.com/acme/money",
//!   "affected": [">= 1.0.0, < 1.2.3"],
//!   "fixed": "1.2.3",
//!   "severity": "high",
//!   "summary": "split() can lose a cent on negative amounts",
//!   "url": "https://github.com/acme/money/security/advisories/1"
//! }]}
//! ```
//!
//! A package used from a branch has no version to compare: an advisory can
//! list the affected `commits` for that, and otherwise it's reported as not
//! checked.

use std::env;
use std::fs;
use std::process::exit;

use crate::jsonv::{self, J};
use crate::{fail, pkg, update};

const LIST: &str = "https://raw.githubusercontent.com/binx-packages/packages/main/advisories.json";

struct Advisory {
    id: String,
    package: String,
    /// Each a set of conditions that all hold: [(">=", 1.0.0), ("<", 1.2.3)].
    affected: Vec<Vec<(String, [u64; 3])>>,
    commits: Vec<String>,
    fixed: Option<String>,
    severity: String,
    summary: String,
    url: Option<String>,
}

/// `v1.2`, `1.2.3` → [1, 2, 0], [1, 2, 3].
fn version(s: &str) -> Option<[u64; 3]> {
    let t = s.trim().trim_start_matches('v');
    let parts: Vec<&str> = t.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut v = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        v[i] = p.parse().ok()?;
    }
    Some(v)
}

/// `>= 1.0.0, < 1.2.3`.
fn range(s: &str) -> Option<Vec<(String, [u64; 3])>> {
    s.split(',')
        .map(|c| {
            let c = c.trim();
            let op = ["<=", ">=", "<", ">", "="]
                .into_iter()
                .find(|op| c.starts_with(op))?;
            Some((op.to_string(), version(&c[op.len()..])?))
        })
        .collect()
}

fn holds(v: [u64; 3], conds: &[(String, [u64; 3])]) -> bool {
    conds.iter().all(|(op, w)| match op.as_str() {
        "<" => v < *w,
        "<=" => v <= *w,
        ">" => v > *w,
        ">=" => v >= *w,
        _ => v == *w,
    })
}

/// `https://github.com/Acme/Money.git/` and `github.com/acme/money` alike.
fn same_package(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().to_lowercase();
        let s = s
            .split_once("://")
            .map_or(s.as_str(), |(_, r)| r)
            .to_string();
        s.trim_end_matches('/').trim_end_matches(".git").to_string()
    };
    norm(a) == norm(b)
}

fn parse(text: &str) -> Result<(Vec<Advisory>, Vec<String>), String> {
    let j = jsonv::parse(text).map_err(|e| format!("the advisories list isn't valid JSON: {e}"))?;
    let Some(J::Arr(items)) = j.get("advisories") else {
        return Err("the advisories list has no \"advisories\" list".into());
    };
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for (i, a) in items.iter().enumerate() {
        let s = |k: &str| a.get(k).and_then(J::str).map(str::to_string);
        let list = |k: &str| -> Vec<String> {
            match a.get(k) {
                Some(J::Arr(v)) => v.iter().filter_map(J::str).map(str::to_string).collect(),
                Some(J::Str(x)) => vec![x.clone()],
                _ => Vec::new(),
            }
        };
        let id = s("id").unwrap_or_else(|| format!("entry {}", i + 1));
        let (Some(package), Some(summary)) = (s("package"), s("summary")) else {
            skipped.push(format!("{id}: needs \"package\" and \"summary\""));
            continue;
        };
        let ranges: Option<Vec<_>> = list("affected").iter().map(|r| range(r)).collect();
        let Some(affected) = ranges else {
            skipped.push(format!(
                "{id}: \"affected\" ranges are like \">= 1.0.0, < 1.2.3\""
            ));
            continue;
        };
        let commits = list("commits");
        if affected.is_empty() && commits.is_empty() {
            skipped.push(format!("{id}: needs \"affected\" versions or \"commits\""));
            continue;
        }
        out.push(Advisory {
            id,
            package,
            affected,
            commits,
            fixed: s("fixed"),
            severity: s("severity")
                .unwrap_or_else(|| "unknown".into())
                .to_lowercase(),
            summary,
            url: s("url"),
        });
    }
    Ok((out, skipped))
}

/// The list's text, and where it came from (for the message).
fn load() -> (String, String) {
    let from = env::var("BINX_ADVISORIES_URL").unwrap_or_else(|_| LIST.to_string());
    let cache = pkg::home().join("cache").join("advisories.json");
    if !from.contains("://") {
        let text = fs::read_to_string(&from)
            .unwrap_or_else(|e| fail(format!("BINX_ADVISORIES_URL: cannot read {from}: {e}")));
        return (text, from);
    }
    match update::fetch(&from, None, 30) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if let Some(dir) = cache.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(&cache, &text);
            (text, from)
        }
        Err(e) => match fs::read_to_string(&cache) {
            Ok(text) => {
                let age = fs::metadata(&cache)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .map(|d| d.as_secs() / 86400)
                    .unwrap_or(0);
                eprintln!(
                    "note: {e}\n      checking with the copy downloaded {}",
                    match age {
                        0 => "today".to_string(),
                        1 => "yesterday".to_string(),
                        n => format!("{n} days ago"),
                    }
                );
                (text, format!("{} (saved copy)", cache.display()))
            }
            Err(_) => fail(format!(
                "{e}\n(binx audit needs the advisories list once; after that it keeps a copy)"
            )),
        },
    }
}

/// Does version `new` fix a known problem that `using` has? False when the
/// list can't be read.
pub fn fixes(key: &str, using: &str, new: &str) -> bool {
    let from = env::var("BINX_ADVISORIES_URL").unwrap_or_else(|_| LIST.to_string());
    let text = if from.contains("://") {
        update::fetch(&from, None, 10).map(|b| String::from_utf8_lossy(&b).into_owned())
    } else {
        fs::read_to_string(&from).map_err(|e| e.to_string())
    };
    let Some((all, _)) = text.ok().and_then(|t| parse(&t).ok()) else {
        return false;
    };
    let hit = |a: &Advisory, v: &str| {
        version(v).is_some_and(|v| a.affected.iter().any(|conds| holds(v, conds)))
    };
    let mut mine = all.iter().filter(|a| same_package(&a.package, key));
    let mut fixed = false;
    let clean = mine.all(|a| {
        fixed |= hit(a, using) && !hit(a, new);
        !hit(a, new)
    });
    fixed && clean
}

fn rank(severity: &str) -> u8 {
    match severity {
        "critical" => 0,
        "high" => 1,
        "medium" | "moderate" => 2,
        "low" => 3,
        _ => 4,
    }
}

pub fn command(args: &[String]) {
    if let Some(a) = args.first() {
        crate::mistyped(format!("binx audit: unknown option `{a}` (it takes none)"));
    }
    let root = pkg::project_root().unwrap_or_else(|e| fail(e));
    let packages = pkg::locked(&root).unwrap_or_else(|e| fail(e));
    let (text, from) = load();
    let (advisories, skipped) = parse(&text).unwrap_or_else(|e| fail(format!("{e} ({from})")));
    for s in &skipped {
        eprintln!("note: an advisory was skipped, it isn't complete: {s}");
    }
    if packages.is_empty() {
        println!("ok: this project uses no packages from git, so there's nothing to check");
        return;
    }
    let mut found: Vec<(&pkg::LockedPkg, &Advisory)> = Vec::new();
    let mut unchecked: Vec<&pkg::LockedPkg> = Vec::new();
    for p in &packages {
        let mine: Vec<&Advisory> = advisories
            .iter()
            .filter(|a| same_package(&a.package, &p.key))
            .collect();
        match version(&p.version) {
            Some(v) => {
                for a in mine {
                    let by_commit = a
                        .commits
                        .iter()
                        .any(|c| c.len() >= 7 && p.commit.starts_with(c.as_str()));
                    if by_commit || a.affected.iter().any(|r| holds(v, r)) {
                        found.push((p, a));
                    }
                }
            }
            None => {
                let mut hit = false;
                for a in &mine {
                    if a.commits
                        .iter()
                        .any(|c| c.len() >= 7 && p.commit.starts_with(c.as_str()))
                    {
                        found.push((p, a));
                        hit = true;
                    }
                }
                // A branch an advisory names by version only can't be compared.
                if !hit && mine.iter().any(|a| !a.affected.is_empty()) {
                    unchecked.push(p);
                }
            }
        }
    }
    found.sort_by_key(|(p, a)| (rank(&a.severity), p.key.clone()));
    let name = |p: &pkg::LockedPkg| match &p.alias {
        Some(a) => format!("{a} {} ({})", p.version, p.key),
        None => format!("{} {} (via a package)", p.key, p.version),
    };
    for (p, a) in &found {
        println!("{}: {}", name(p), a.id);
        println!("  {}: {}", a.severity, a.summary);
        match (&a.fixed, &p.alias) {
            (Some(f), Some(alias)) => {
                let same_major = version(f).zip(version(&p.version)).is_some_and(|(f, v)| f[0] == v[0]);
                if same_major {
                    println!("  fixed in {f}: run `binx update {alias}`");
                } else {
                    println!("  fixed in {f}, a new major version: read its changes, then `binx add {}@{f}`", p.key);
                }
            }
            (Some(f), None) => println!(
                "  fixed in {f}: it comes through another package (`binx why {}` shows which); update that one",
                p.key
            ),
            (None, _) => println!("  no fixed version yet: consider not using it until there is"),
        }
        if let Some(u) = &a.url {
            println!("  {u}");
        }
        println!();
    }
    for p in &unchecked {
        println!(
            "not checked: {} is used from a branch, and its advisories name versions: use a version (`binx add {}@<version>`)",
            name(p),
            p.key
        );
    }
    let n = packages.len();
    let s = if n == 1 { "" } else { "s" };
    if found.is_empty() {
        println!("ok: no known problems in {n} package{s} (advisories: {from})");
    } else {
        let k = found
            .iter()
            .map(|(p, _)| &p.key)
            .collect::<std::collections::HashSet<_>>()
            .len();
        println!(
            "{} known problem{} in {k} of {n} package{s} (advisories: {from})",
            found.len(),
            if found.len() == 1 { "" } else { "s" }
        );
        exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let r = range(">= 1.0.0, < 1.2.3").unwrap();
        assert!(holds([1, 0, 0], &r));
        assert!(holds([1, 2, 2], &r));
        assert!(!holds([1, 2, 3], &r));
        assert!(!holds([0, 9, 0], &r));
        assert!(holds([2, 0, 0], &range("= 2.0").unwrap()));
        assert!(range("about 1.0").is_none());
        assert!(range(">= one").is_none());
    }

    #[test]
    fn package_names() {
        assert!(same_package(
            "https://github.com/Acme/Money.git/",
            "github.com/acme/money"
        ));
        assert!(!same_package(
            "github.com/acme/money",
            "github.com/acme/moneyx"
        ));
    }
}

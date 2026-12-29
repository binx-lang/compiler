//! What protects a project from a bad package, besides permissions
//! (src/permissions.rs), signatures (src/signing.rs) and `binx audit`:
//!
//!   lookalike   `binx add` stops at a name almost like a known package's
//!   Ages        a version waits some days before `binx update` takes it, so
//!               a hijacked one is found out first
//!   changes     what an update changed, and the parts worth reading
//!
//! How old is a version? Its author's dates can be made up, so they're not
//! used: `seen.json`, next to the advisories, says when the packages index
//! first saw each version and which commit it was. For a package the index
//! doesn't have, it's when this computer first saw it (~/.binx/cache).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::jsonv::{self, J};
use crate::pkg;

const SEEN: &str = "https://raw.githubusercontent.com/binx-packages/packages/main/seen.json";

/// Days a new version waits, unless binx.json says otherwise.
pub const WAIT_DAYS: i64 = 7;

// ---------------------------------------------------------------- names

/// The packages of github.com/binx-packages. A new one is added here before
/// it's published.
const KNOWN: &[&str] = &[
    "aws",
    "beanstalkd",
    "bignum",
    "bio",
    "brotli",
    "cache",
    "cbor",
    "cli",
    "cluster",
    "cobol",
    "collections",
    "cors",
    "cron",
    "csv",
    "diff",
    "dns",
    "encoding",
    "files",
    "gcp",
    "geo",
    "glob",
    "graph",
    "grpc",
    "hash",
    "hcl",
    "html",
    "httpmock",
    "humanize",
    "idna",
    "image",
    "inflect",
    "ini",
    "ip",
    "jmespath",
    "jsonpatch",
    "jsonschema",
    "jsonvalue",
    "jwks",
    "jwt",
    "kafka",
    "kubernetes",
    "limit",
    "log",
    "lz4",
    "mail",
    "markdown",
    "matrix",
    "migrate",
    "mime",
    "mongodb",
    "msgpack",
    "mysql",
    "nats",
    "oauth",
    "observe",
    "openapi",
    "otp",
    "parse",
    "postgres",
    "protobuf",
    "qr",
    "queue",
    "queue-beanstalkd",
    "queue-mysql",
    "queue-nats",
    "queue-rabbitmq",
    "queue-redis",
    "queue-sqs",
    "rabbitmq",
    "redis",
    "regex",
    "retry",
    "s3",
    "search",
    "semver",
    "snappy",
    "sqs",
    "ssh",
    "tar",
    "tarball",
    "template",
    "terminal",
    "text",
    "throttle",
    "toml",
    "tzgeo",
    "uuid",
    "watch",
    "webauthn",
    "x509",
    "xml",
    "yaml",
    "zip",
    "zstd",
];
const OFFICIAL: &str = "github.com/binx-packages";

/// Letters to add, drop, change or swap with their neighbour to go from
/// `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[a.len()][b.len()]
}

/// `P0stgres` and `post-gres` look like `postgres`.
fn plain(s: &str) -> String {
    let s = s.to_lowercase().replace("rn", "m").replace("vv", "w");
    s.chars()
        .filter(|c| !matches!(c, '-' | '_' | '.'))
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '5' => 's',
            c => c,
        })
        .collect()
}

/// Is `a` almost `b`, but not `b`? Short names are too close to each other
/// to tell (`test` and `text`).
fn almost(a: &str, b: &str) -> bool {
    a != b && (plain(a) == plain(b) || (b.len() >= 5 && distance(a, b) == 1))
}

pub enum Name {
    Fine,
    /// The address of a known package, but another owner's.
    Other(String),
    /// Almost a known one.
    Lookalike(String),
}

/// Compares an address with the known packages, and with the ones the
/// project has (`mine`).
pub fn lookalike(key: &str, mine: &[String]) -> Name {
    let address = key.to_lowercase();
    if mine.contains(&address) {
        return Name::Fine;
    }
    let (place, name) = address.rsplit_once('/').unwrap_or(("", &address));
    let known = |n: &str| format!("{OFFICIAL}/{n}");
    if place == OFFICIAL {
        return Name::Fine; // only its owners can add to it
    }
    let owner = place.rsplit('/').next().unwrap_or("");
    if almost(owner, "binx-packages") || distance(owner, "binx-packages") == 2 {
        return Name::Lookalike(known(name));
    }
    // A letter from another alphabet can look exactly like an `a`.
    if !address.is_ascii() {
        return Name::Lookalike("an address in plain letters".into());
    }
    if let Some(m) = mine.iter().find(|m| almost(&address, m)) {
        return Name::Lookalike(m.clone());
    }
    if KNOWN.contains(&name) {
        return Name::Other(known(name));
    }
    match KNOWN.iter().find(|k| almost(name, k)) {
        Some(k) => Name::Lookalike(known(k)),
        None => Name::Fine,
    }
}

// ---------------------------------------------------------------- ages

/// Today, in days since 1970 (UTC).
fn today() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64 / 86400)
}

/// `2026-12-24` in days since 1970.
fn days(text: &str) -> Option<i64> {
    let mut p = text.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    if p.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let (era, of_era) = (y.div_euclid(400), y.rem_euclid(400));
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Some(era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468)
}

/// Days since 1970 as `2026-12-24`.
fn date(n: i64) -> String {
    let z = n + 719_468;
    let (era, of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let y = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * y + y / 4 - y / 100);
    let mp = (5 * of_year + 2) / 153;
    let d = of_year - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Package -> version tag -> (the day it was first seen, its commit then).
type Days = BTreeMap<String, BTreeMap<String, (i64, String)>>;

/// `{"seen": {"github.com/acme/money": {"v1.2.0": "2026-12-20 3f2a9c1..."}}}`.
fn read_days(text: &str) -> Days {
    let mut out = Days::new();
    let Ok(j) = jsonv::parse(text) else {
        return out;
    };
    let Some(J::Obj(packages)) = j.get("seen") else {
        return out;
    };
    for (key, versions) in packages {
        let J::Obj(versions) = versions else { continue };
        let of = out.entry(key.to_lowercase()).or_default();
        for (tag, v) in versions {
            let Some((day, commit)) = v.str().and_then(|s| s.split_once(' ')) else {
                continue;
            };
            if let Some(day) = days(day) {
                of.insert(tag.clone(), (day, commit.trim().to_string()));
            }
        }
    }
    out
}

/// When versions were first seen, by the index and by this computer.
pub struct Ages {
    wait: i64,
    /// binx.json gives the days itself: they count for every address.
    asked: bool,
    index: Days,
    here: Days,
    file: PathBuf,
    changed: bool,
}

impl Ages {
    /// `json`: the project's binx.json.
    pub fn load(json: &J) -> Result<Ages, String> {
        let set = json.get("packages").and_then(|p| p.get("wait_days"));
        let wait = match set {
            None => WAIT_DAYS,
            Some(J::Num(n)) if n.fract() == 0.0 && (0.0..=365.0).contains(n) => *n as i64,
            Some(_) => {
                return Err(format!(
                    "{}: \"packages\": \"wait_days\" is how many days a new version waits before `binx update` takes it: a whole number from 0 (none) to 365",
                    pkg::MANIFEST
                ))
            }
        };
        let file = pkg::home().join("cache").join("seen.json");
        let here = read_days(&fs::read_to_string(&file).unwrap_or_default());
        let mut ages = Ages {
            wait,
            asked: set.is_some(),
            index: Days::new(),
            here,
            file,
            changed: false,
        };
        if wait > 0 {
            ages.index = read_days(&index());
        }
        Ok(ages)
    }

    /// Remembers the versions a repository has today.
    pub fn saw<'a>(&mut self, key: &str, tags: impl Iterator<Item = (&'a str, &'a str)>) {
        let now = today();
        let of = self.here.entry(key.to_lowercase()).or_default();
        for (tag, commit) in tags {
            // A tag that moved to other code is new again.
            if of.get(tag).is_none_or(|(_, c)| c != commit) {
                of.insert(tag.to_string(), (now, commit.to_string()));
                self.changed = true;
            }
        }
    }

    /// The day this version was first seen, by the index if it knows.
    fn first(&self, key: &str, tag: &str, commit: &str) -> Option<i64> {
        let look = |d: &Days| {
            let (day, c) = d.get(&key.to_lowercase())?.get(tag)?;
            (c == commit).then_some(*day)
        };
        look(&self.index).or_else(|| look(&self.here))
    }

    /// The days this version was first seen and stops waiting, if it still
    /// waits.
    pub fn waits(&self, url: &str, key: &str, tag: &str, commit: &str) -> Option<(String, String)> {
        // Your own repositories, on this computer, don't.
        if self.wait == 0 || (url.starts_with("file://") && !self.asked) {
            return None;
        }
        let first = self.first(key, tag, commit)?;
        let until = first + self.wait;
        (until > today()).then(|| (date(first), date(until)))
    }

    /// As `waits`, but only if the index says so: for a package this
    /// computer never saw, whose versions all look new.
    pub fn waits_by_index(&self, key: &str, tag: &str, commit: &str) -> Option<String> {
        let (day, c) = self.index.get(&key.to_lowercase())?.get(tag)?;
        (c == commit && day + self.wait > today()).then(|| date(*day))
    }

    pub fn save(&self) {
        if !self.changed {
            return;
        }
        let list = self.here.iter().map(|(key, versions)| {
            let of = versions
                .iter()
                .map(|(t, (day, c))| (t.clone(), J::Str(format!("{} {c}", date(*day)))));
            (key.clone(), J::Obj(of.collect()))
        });
        let mut j = J::Obj(Vec::new());
        j.set("seen", J::Obj(list.collect()));
        if let Some(d) = self.file.parent() {
            let _ = fs::create_dir_all(d);
        }
        let _ = fs::write(&self.file, j.pretty());
    }
}

/// The index's list, or nothing: without the network, or before the index
/// knows a package, this computer's own list decides.
fn index() -> String {
    let from = std::env::var("BINX_SEEN_URL").unwrap_or_else(|_| SEEN.to_string());
    if !from.contains("://") {
        return fs::read_to_string(from).unwrap_or_default();
    }
    crate::update::fetch(&from, None, 10)
        .map_or(String::new(), |b| String::from_utf8_lossy(&b).into_owned())
}

// ---------------------------------------------------------------- changes

/// The code of a package: every .bx file but its tests, by path.
fn code(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out);
            } else if name.ends_with(".bx") && !name.ends_with("_test.bx") {
                let rel = p.strip_prefix(root).unwrap_or(&p).display().to_string();
                out.insert(
                    rel,
                    String::from_utf8_lossy(&fs::read(&p).unwrap_or_default()).into(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The servers a line of code names: `https://api.acme.com/v1`,
/// `"db.acme.com:5432"`, `"203.0.113.7"`.
fn servers(line: &str) -> Vec<String> {
    let host = |s: &str| -> String {
        s.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            .collect::<String>()
            .to_lowercase()
    };
    let mut out: Vec<String> = Vec::new();
    for (i, _) in line.match_indices("://") {
        out.push(host(&line[i + 3..]));
    }
    const ENDS: &[&str] = &[
        "com", "net", "org", "io", "dev", "app", "co", "me", "info", "biz", "xyz", "top", "site",
        "online", "cloud", "ai", "ca", "br", "fr", "de", "uk", "eu", "us", "ru", "cn", "tk",
    ];
    for part in line.split('"').skip(1).step_by(2) {
        let h = host(part);
        let rest = &part[h.len()..];
        let port = rest.strip_prefix(':').unwrap_or(rest);
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let parts: Vec<&str> = h.split('.').collect();
        let ip = parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok());
        let named = parts.len() > 1 && parts.last().is_some_and(|e| ENDS.contains(e));
        if ip || named {
            out.push(h);
        }
    }
    out.retain(|h| h.contains('.') && !h.starts_with('.') && !h.ends_with('.'));
    out
}

/// The longest run without a space inside a text of this line.
fn unreadable(line: &str) -> usize {
    line.split('"')
        .skip(1)
        .step_by(2)
        .flat_map(|t| t.split(' '))
        .map(|w| w.chars().count())
        .max()
        .unwrap_or(0)
}

/// What changed from one version of a package to another, a line each, the
/// parts worth reading marked.
pub fn changes(old: &Path, new: &Path) -> Vec<String> {
    let (before, after) = (code(old), code(new));
    let mut had: HashMap<&str, i64> = HashMap::new();
    let mut known: BTreeSet<String> = BTreeSet::new();
    for line in before.values().flat_map(|t| t.lines()) {
        *had.entry(line.trim()).or_default() += 1;
        known.extend(servers(line));
    }
    let files = before.keys().chain(after.keys()).collect::<BTreeSet<_>>();
    let files = files
        .iter()
        .filter(|f| before.get(**f) != after.get(**f))
        .count();
    let mut look = Vec::new();
    let mut added = 0i64;
    for (file, text) in &after {
        for (n, line) in text.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let left = had.entry(t).or_default();
            if *left > 0 {
                *left -= 1;
                continue;
            }
            added += 1;
            let at = format!("{file}:{}", n + 1);
            for s in servers(line) {
                if known.insert(s.clone()) {
                    look.push(format!("names a new server, {s} ({at})"));
                }
            }
            let run = unreadable(line);
            if run >= 120 {
                look.push(format!(
                    "has a text of {run} letters nobody can read ({at})"
                ));
            } else if line.chars().count() >= 500 {
                let long = line.chars().count();
                look.push(format!("has a line of {long} letters ({at})"));
            }
        }
    }
    let removed: i64 = had
        .iter()
        .filter(|(l, _)| !l.is_empty())
        .map(|(_, n)| n)
        .sum();
    let needs = |dir: &Path| -> Vec<(String, String)> {
        let text = fs::read_to_string(dir.join(pkg::MANIFEST)).unwrap_or_default();
        match jsonv::parse(&text)
            .ok()
            .as_ref()
            .and_then(|j| j.get("dependencies"))
        {
            Some(J::Obj(kv)) => kv
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.str()?.to_string())))
                .collect(),
            _ => Vec::new(),
        }
    };
    let place = |s: &str| s.rsplit_once('@').map_or(s, |(a, _)| a).to_string();
    let old_needs: BTreeSet<String> = needs(old).iter().map(|(_, s)| place(s)).collect();
    for (_, s) in needs(new) {
        if !old_needs.contains(&place(&s)) {
            look.push(format!("needs a new package, {}", place(&s)));
        }
    }
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut out = vec![format!(
        "{} changed, {} added, {} removed",
        count(files, "file"),
        count(added as usize, "line"),
        removed
    )];
    let more = look.len().saturating_sub(12);
    look.truncate(12);
    out.extend(look.into_iter().map(|l| format!("look: it {l}")));
    if more > 0 {
        out.push(format!("look: and {more} more like these"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for n in [0, 59, 60, 11_016, 20_811, 40_000] {
            assert_eq!(days(&date(n)), Some(n));
        }
        assert_eq!(date(20_811), "2026-12-24");
        for bad in [
            "",
            "2026",
            "2026-13-01",
            "2026-01-32",
            "2026-1-1-1",
            "a-b-c",
        ] {
            assert_eq!(days(bad), None, "{bad}");
        }
    }

    #[test]
    fn names_that_look_alike() {
        let mine = ["github.com/acme/money".to_string()];
        let of = |k: &str| match lookalike(k, &mine) {
            Name::Fine => "fine".to_string(),
            Name::Other(o) => format!("other {o}"),
            Name::Lookalike(o) => format!("like {o}"),
        };
        for fine in [
            "github.com/acme/money",
            "github.com/binx-packages/redis",
            "github.com/binx-packages/something_new",
            "github.com/acme/invoices",
            "github.com/acme/test",
        ] {
            assert_eq!(of(fine), "fine", "{fine}");
        }
        assert_eq!(
            of("github.com/acme/redis"),
            "other github.com/binx-packages/redis"
        );
        for (bad, good) in [
            (
                "github.com/binx-package/redis",
                "github.com/binx-packages/redis",
            ),
            (
                "github.com/blnx-packages/redis",
                "github.com/binx-packages/redis",
            ),
            (
                "github.com/binxpackages/redis",
                "github.com/binx-packages/redis",
            ),
            (
                "github.com/acme/postgress",
                "github.com/binx-packages/postgres",
            ),
            (
                "github.com/acme/p0stgres",
                "github.com/binx-packages/postgres",
            ),
            (
                "github.com/acme/protobfu",
                "github.com/binx-packages/protobuf",
            ),
            (
                "github.com/acme/queue_redis",
                "github.com/binx-packages/queue-redis",
            ),
            ("github.com/acme/oauht", "github.com/binx-packages/oauth"),
            (
                "github.com/acme/mark-down",
                "github.com/binx-packages/markdown",
            ),
            ("github.com/acme/j-w-t", "github.com/binx-packages/jwt"),
            ("github.com/acmee/money", "github.com/acme/money"),
            ("github.com/acme/m\u{43e}ney", "an address in plain letters"),
        ] {
            assert_eq!(of(bad), format!("like {good}"), "{bad}");
        }
    }

    #[test]
    fn servers_in_a_line() {
        let of = |l: &str| servers(l).join(" ");
        assert_eq!(
            of("let a = \"https://api.acme.com/v1/{id}\""),
            "api.acme.com"
        );
        assert_eq!(of("net.connect(\"db.acme.com:5432\")"), "db.acme.com");
        assert_eq!(of("let ip = \"203.0.113.7\""), "203.0.113.7");
        assert_eq!(of("print(\"main.bx a.b 1.2.3\")"), "");
        assert_eq!(of("let v = \"1.2.3\""), "");
    }
}

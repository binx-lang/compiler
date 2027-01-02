//! Packages: `binx.json`, `binx.lock`, and `binx init/add/remove/update`.
//!
//! A project's `binx.json` names its dependencies:
//!
//!   { "name": "app", "dependencies": { "money": "github.com/acme/money@1.2.0" } }
//!
//! The key is the name the code imports (`import money`). A source is a git
//! repository (`host/path`, or a URL with `://`) at a version, or a local
//! folder (`../money`). A package is a folder with its own `binx.json`
//! (`"name"`) and an entry file named after it (`money.bx`); its other `.bx`
//! files are its own modules, which only it can import.
//!
//! Versions are git tags (`v1.2.0`). `@1.2.0` means "1.2.0 or newer with the
//! same major version"; when several packages need one package, the highest
//! of their minimums is chosen (Go's minimal version selection), so a build
//! never picks a version nobody asked for. `@main` or `@<commit>` pin exactly.
//!
//! `binx.lock` records the commit and a SHA-256 of each package's files.
//! Builds use it as is: they are reproducible, a moved tag can't change them,
//! and changed files in the download cache stop the build.

use crate::edition;
use crate::jsonv::{self, J};
use crate::sha256::Sha256;
use crate::signing::Signer;
use crate::stdlib::STD;
use crate::trust;
use crate::waiting;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MANIFEST: &str = "binx.json";
pub const LOCK: &str = "binx.lock";

/// A resolved project: what the compiler needs to find every module.
pub struct Project {
    /// The folder binx.json is in.
    pub dir: PathBuf,
    /// The project's own edition (its binx.json's).
    pub edition: &'static str,
    /// The project's dependencies: import name -> index in `pkgs`.
    pub deps: HashMap<String, usize>,
    pub pkgs: Vec<Pkg>,
    /// Packages whose `@unchecked` settings apply: `"build": {"allow_unchecked":
    /// ["cobol"]}` in binx.json. Any other package's are ignored.
    pub allow_unchecked: Vec<String>,
    /// `"processes": {"memory": "256 MB"}`: the memory limit every process
    /// starts with, except `main`, as (bytes, what binx.json says).
    pub proc_memory: Option<(i64, String)>,
    /// `"processes": {"memory": {"together": "2 GB"}}`: the limit every
    /// process but `main` shares, as (bytes, what binx.json says).
    pub proc_together: Option<(i64, String)>,
    /// `"processes": {"cores": 4}`: the cores the whole program uses.
    pub proc_cores: Option<i64>,
    /// `"processes": {"free_at_once": 4096}`: how many values are freed
    /// before the other processes get their turn.
    pub free_at_once: Option<i64>,
    /// `"build": {"profile": "rust"}`: the checks to turn off in your code,
    /// as another language does (see `PROFILES`).
    pub profile: Option<&'static str>,
    /// `"build": {"top": false}`: programs `binx top` can't look into.
    pub top: Option<bool>,
    /// `"permissions": {"postgres": ["network"]}`: what each package may
    /// use (src/permissions.rs). One it doesn't list may use nothing; None
    /// (no "permissions" in binx.json) lists nobody.
    pub permissions: Option<HashMap<String, Vec<String>>>,
    /// Names in "permissions" that were given to another package than the one called so
    /// today: name -> that other one's address (`Owners`).
    pub anothers: HashMap<String, String>,
    /// The same of "allow_unchecked".
    pub unchecked_anothers: HashMap<String, String>,
    /// `"sandbox"`: what the program may do, enforced by the operating
    /// system from its first instruction (runtime/sandbox.c).
    pub sandbox: Option<Sandbox>,
    /// `"strict_network"`: the only servers the program may connect to
    /// (runtime/hosts.c). None: any.
    pub hosts: Option<Vec<Host>>,
    /// `"traps"`: variables and files nobody should touch (runtime/traps.c).
    pub traps: Option<Traps>,
    /// binx.behaviour, and binx.json's `"behaviour"` (src/behaviour.rs).
    pub behaviour: Option<(crate::behaviour::Behaviour, crate::behaviour::Mode)>,
    /// `"processes": {"channels": "sized"}`: every channel needs a size.
    pub sized_channels: bool,
    /// `"critical": true`: rules for programs that can't fail
    /// (src/critical.rs).
    pub critical: bool,
    /// `"c"`: how the project's own C is built, and whether packages may
    /// bring some (src/native.rs).
    pub c: crate::native::Settings,
    /// `"database"`: what the SQL is checked against (src/dbcheck.rs).
    pub database: crate::dbcheck::Settings,
}

/// The build profiles: the checks each language's usual fast build makes,
/// as (name, the build it copies, what it turns off).
pub const PROFILES: &[(&str, &str, &str)] = &[
    (
        "safe",
        "Zig's ReleaseSafe",
        "nothing: every check on (the default)",
    ),
    (
        "go",
        "Go",
        "no overflow checks in your code (overflow wraps around)",
    ),
    (
        "rust",
        "Rust's --release",
        "no overflow checks in your code (overflow wraps around), no time slices",
    ),
    (
        "c",
        "C's -O2",
        "no overflow or index checks in your code, no time slices",
    ),
];

/// `"safe", "go", "rust" and "c"`, for messages.
pub fn profile_list() -> String {
    let names: Vec<String> = PROFILES
        .iter()
        .map(|(n, _, _)| format!("\"{n}\""))
        .collect();
    format!(
        "{} and {}",
        names[..names.len() - 1].join(", "),
        names[names.len() - 1]
    )
}

/// A profile's name as the compiler keeps it, or None if there's no such profile.
pub fn profile_name(text: &str) -> Option<&'static str> {
    PROFILES.iter().map(|(n, _, _)| *n).find(|n| *n == text)
}

/// A memory size as `process.limit_memory` and binx.json write it: "64 MB",
/// "64mb", "64M", "512 KB", "2 GB", or a number of bytes. Same rules as the
/// runtime's (runtime/sched.c, bx_proc_limit_memory).
pub fn memory_size(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 15 {
        return None;
    }
    let n: i64 = t[..digits].parse().ok()?;
    let unit = t[digits..].trim().to_ascii_uppercase();
    let mul: i64 = match unit.as_str() {
        "B" => 1,
        "K" | "KB" => 1 << 10,
        "M" | "MB" => 1 << 20,
        "G" | "GB" => 1 << 30,
        _ => return None,
    };
    if n == 0 || n > (i64::MAX >> 30) {
        return None;
    }
    Some(n * mul)
}

pub struct Pkg {
    /// What it's called in this program, its entry module's name too (`labels`).
    pub name: String,
    /// Its own name, from its binx.json: its code begins in `entry.bx`.
    pub entry: String,
    pub dir: PathBuf,
    /// Its own dependencies: import name -> index in `Project::pkgs`.
    pub deps: HashMap<String, usize>,
    /// The edition its code is read in: its own binx.json's.
    pub edition: &'static str,
    /// Its binx.json's `"c"`: how its C code is built (src/native.rs).
    pub c: crate::native::Settings,
}

// ---------------------------------------------------------------- sources and versions

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Ver(u64, u64, u64);

impl Ver {
    /// `v1.2.3`, `1.2.3`, `1.2`, `1`. None for anything else (`main`, a commit).
    fn parse(s: &str) -> Option<Ver> {
        let t = s.strip_prefix('v').unwrap_or(s);
        let parts: Vec<&str> = t.split('.').collect();
        if parts.is_empty()
            || parts.len() > 3
            || parts
                .iter()
                .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let n = |i: usize| parts.get(i).map_or(Some(0), |p| p.parse().ok());
        Some(Ver(n(0)?, n(1)?, n(2)?))
    }
    fn show(&self) -> String {
        format!("{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Req {
    /// This version or newer, same major version.
    Min(Ver),
    /// Exactly this git ref (branch, tag or commit).
    Exact(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Git { key: String, url: String },
    Path(PathBuf),
}

impl Source {
    fn key(&self) -> String {
        match self {
            Source::Git { key, .. } => key.clone(),
            Source::Path(p) => format!("path:{}", p.display()),
        }
    }
}

/// A dependency as written: source and version (None: not yet chosen).
struct Spec {
    src: Source,
    req: Option<Req>,
}

/// Parses `github.com/acme/money@1.2.0`, `https://host/x.git@main`,
/// `file:///repos/money`, `../money`. Local paths are relative to `base`.
fn parse_spec(s: &str, base: &Path) -> Result<Spec, String> {
    let s = s.trim();
    if s.starts_with('.') || s.starts_with('/') || s.starts_with('~') {
        let p = base.join(s);
        let p = p
            .canonicalize()
            .map_err(|_| format!("folder `{s}` not found (from {})", base.display()))?;
        return Ok(Spec {
            src: Source::Path(p),
            req: None,
        });
    }
    if s.starts_with("git@") || s.contains(' ') {
        return Err(format!(
            "`{s}`: write a repository as host/path, like github.com/acme/money"
        ));
    }
    // The version is after the last `@` of the part after the host.
    let (loc, ver) = match s.rfind('@') {
        Some(i) if i > s.find('/').unwrap_or(0) => (&s[..i], Some(&s[i + 1..])),
        _ => (s, None),
    };
    let url = if loc.contains("://") {
        loc.to_string()
    } else {
        format!("https://{loc}")
    };
    check_address(s, &url)?;
    let key = loc
        .split_once("://")
        .map_or(loc, |(_, rest)| rest)
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string();
    if key.is_empty() || !key.contains('/') && !loc.starts_with("file://") {
        return Err(format!(
            "`{s}` isn't a repository: write it as host/path, like github.com/acme/money"
        ));
    }
    let req = match ver {
        None => None,
        Some("") => return Err(format!("`{s}`: nothing after `@`")),
        Some(v) => Some(Ver::parse(v).map_or_else(|| Req::Exact(v.to_string()), Req::Min)),
    };
    Ok(Spec {
        src: Source::Git { key, url },
        req,
    })
}

/// Refuses an address git could take for something else. It comes from a
/// binx.json, maybe one of a package deep in the tree that nobody read:
/// git would read `--upload-pack=...` as an option and run what it names,
/// and other schemes (`ext::...`) run a command too.
fn check_address(written: &str, url: &str) -> Result<(), String> {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    if !matches!(scheme, "https" | "ssh" | "file") {
        return Err(format!(
            "`{written}`: a repository's address starts with https://, ssh:// or file://"
        ));
    }
    if written.starts_with('-')
        || rest.starts_with('-')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!(
            "`{written}` isn't a repository: write it as host/path, like github.com/acme/money"
        ));
    }
    Ok(())
}

fn spec_text(src: &Source, req: &Req, base: &Path) -> String {
    let loc = match src {
        Source::Git { url, .. } => url.strip_prefix("https://").unwrap_or(url).to_string(),
        Source::Path(p) => return relative(p, base),
    };
    match req {
        Req::Min(v) => format!("{loc}@{}", v.show()),
        Req::Exact(r) => format!("{loc}@{r}"),
    }
}

/// `p` relative to `base` when it is inside or next to it, for binx.json.
fn relative(p: &Path, base: &Path) -> String {
    if let Ok(r) = p.strip_prefix(base) {
        return format!("./{}", r.display());
    }
    if let Some(parent) = base.parent() {
        if let Ok(r) = p.strip_prefix(parent) {
            return format!("../{}", r.display());
        }
    }
    p.display().to_string()
}

/// `p` as seen from `base`, the same on every computer that has both: `../../eve/payments`.
fn seen_from(p: &Path, base: &Path) -> String {
    let same = p
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    let up = base.components().count() - same;
    let mut out = PathBuf::from(if up == 0 { "." } else { "" });
    out.extend(std::iter::repeat_n("..", up));
    out.extend(p.components().skip(same));
    out.display().to_string()
}

pub fn is_ident(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(b'a'..=b'z'))
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

// ---------------------------------------------------------------- manifest and lock

struct Manifest {
    name: String,
    /// Import name -> source text, in file order.
    deps: Vec<(String, String)>,
    /// The rules its code is written in (src/edition.rs).
    edition: &'static str,
    /// `"replace"`: package address -> where to take it from instead. Only
    /// the project's own counts, not its packages'.
    replace: HashMap<String, String>,
    json: J,
}

impl Manifest {
    /// Where dependency `text`, written in the binx.json of `base`, comes
    /// from, in the project at `root` (whose manifest this is).
    fn source(&self, text: &str, base: &Path, root: &Path) -> Result<Spec, String> {
        // (Looked up first: what it replaces may not even be reachable.)
        if !self.replace.is_empty() && !text.trim().starts_with(['.', '/', '~']) {
            if let Some(to) = self.replace.get(&parse_spec(text, base)?.src.key()) {
                return parse_spec(to, root);
            }
        }
        parse_spec(text, base)
    }
}

/// binx.json's `"edition"`: none means the first edition, which every
/// project written before editions existed is in.
fn edition_of(json: &J, path: &Path) -> Result<&'static str, String> {
    match json.get("edition") {
        None => Ok(edition::FIRST),
        Some(v) => {
            let known = edition::EDITIONS.iter().find(|e| Some(**e) == v.str());
            known.copied().ok_or_else(|| {
                format!(
                    "{}: \"edition\" must be one of {} (this binx knows up to {}; a newer edition needs a newer binx)",
                    path.display(),
                    edition::EDITIONS.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", "),
                    edition::LATEST
                )
            })
        }
    }
}

/// `"binx": ">= 0.2"`: the oldest binx the project builds with, as
/// [major, minor, patch].
fn binx_needed(json: &J, path: &Path) -> Result<Option<[u64; 3]>, String> {
    let Some(v) = json.get("binx") else {
        return Ok(None);
    };
    let bad = || {
        format!(
            "{}: \"binx\" is the oldest binx the project needs, like \">= 0.2\" or \">= 0.2.1\"",
            path.display()
        )
    };
    let text = v.str().ok_or_else(bad)?;
    parse_min_version(text).map(Some).ok_or_else(bad)
}

/// `">= 0.2"`, `">=0.2.1"` or `"0.2"` (also a minimum) → [0, 2, 0].
pub fn parse_min_version(text: &str) -> Option<[u64; 3]> {
    let v = text.trim().strip_prefix(">=").unwrap_or(text.trim()).trim();
    let parts: Vec<u64> = v
        .split('.')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut out = [0; 3];
    out[..parts.len()].copy_from_slice(&parts);
    Some(out)
}

/// This binx's version as [major, minor, patch] (`0.1.0-dev` counts as 0.1.0).
pub fn this_version() -> [u64; 3] {
    let base = crate::VERSION.split(['-', '+']).next().unwrap_or("0");
    parse_min_version(base).unwrap_or([0; 3])
}

fn show_version(v: [u64; 3]) -> String {
    if v[2] == 0 {
        format!("{}.{}", v[0], v[1])
    } else {
        format!("{}.{}.{}", v[0], v[1], v[2])
    }
}

/// binx.json, checked like every command checks it (the oldest binx it
/// needs, its name, its packages), for commands that read other keys.
pub fn project_json(dir: &Path) -> Result<J, String> {
    read_manifest(dir).map(|m| m.json)
}

static OFFLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--offline`: binx doesn't touch the network. Packages come from
/// `vendor/` or the shared store, versions from binx.lock; anything missing
/// is an error that says what to fetch, instead of a download.
pub fn set_offline() {
    OFFLINE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Offline by `--offline`, `BINX_OFFLINE=1`, or the project's binx.json
/// (`"offline": true`, read when the project is).
pub fn offline() -> bool {
    OFFLINE.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var_os("BINX_OFFLINE").is_some_and(|v| !v.is_empty() && v != "0")
}

/// binx.json's `"offline"`: true makes every command offline for this
/// project, so it always builds from what it has (`vendor/`).
fn offline_setting(json: &J, path: &Path) -> Result<bool, String> {
    match json.get("offline") {
        None | Some(J::Bool(false)) => Ok(false),
        Some(J::Bool(true)) => Ok(true),
        Some(_) => Err(format!(
            "{}: \"offline\" must be true or false",
            path.display()
        )),
    }
}

/// Is the project in the current folder (or above) offline? For the steps
/// that run before it's read, like the daily update check.
pub fn project_offline() -> bool {
    project_root()
        .ok()
        .and_then(|r| {
            let text = fs::read_to_string(r.join(MANIFEST)).ok()?;
            let json = jsonv::parse(&text).ok()?;
            offline_setting(&json, &r.join(MANIFEST)).ok()
        })
        .unwrap_or(false)
}

/// Every name that the top of a binx.json can have: the settings, and then
/// those that only say something to a reader.
const NAMES: [&str; 31] = [
    "behaviour",
    "binx",
    "build",
    "c",
    "critical",
    "database",
    "dependencies",
    "edition",
    "name",
    "offline",
    "packages",
    "permissions",
    "processes",
    "replace",
    "sandbox",
    "signatures",
    "signers",
    "strict_network",
    "tasks",
    "traps",
    "$schema",
    "//",
    "authors",
    "description",
    "documentation",
    "homepage",
    "keywords",
    "license",
    "private",
    "repository",
    "version",
];

/// A name that BinX doesn't know stops the build: `"sanbox": true` would
/// leave the program without the sandbox that its author believes in. Only in
/// the project's own binx.json: a package may be written for a newer binx,
/// and its settings (but what it asks for) don't count here.
fn known_names(json: &J, path: &Path) -> Result<(), String> {
    let near = |k: &str, all: &[&str]| match crate::check::did_you_mean(k, all.iter().copied()) {
        Some(n) => format!("did you mean \"{n}\"?"),
        None => format!(
            "every name it can have is in {}",
            "docs/settings.md, https://binx-lang.org/docs/settings"
        ),
    };
    for (k, _) in json.obj().unwrap_or(&[]) {
        if !NAMES.contains(&k.as_str()) {
            return Err(format!(
                "{}: there is no setting \"{k}\" ({}). A note of your own goes in \"//\"",
                path.display(),
                near(k, &NAMES)
            ));
        }
    }
    for (k, _) in json.get("packages").and_then(J::obj).unwrap_or(&[]) {
        if k != "wait_days" {
            return Err(format!(
                "{}: \"packages\" doesn't know \"{k}\" (it has \"wait_days\": how many days a new version waits before `binx update` takes it)",
                path.display()
            ));
        }
    }
    // Used by one command each, and wrong long before somebody types it.
    crate::trust::wait_days(json)?;
    crate::task::tasks(json)?;
    Ok(())
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let json = jsonv::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    // First: an older binx can't be trusted to understand the rest.
    if let Some(need) = binx_needed(&json, &path)? {
        if this_version() < need {
            return Err(format!(
                "{}: this needs binx {} or newer, and this is binx {}: run `binx self-update` to get the newest",
                path.display(),
                show_version(need),
                crate::VERSION
            ));
        }
    }
    let name = json.get("name").and_then(J::str).unwrap_or("").to_string();
    if !is_ident(&name) {
        return Err(format!(
            "{}: \"name\" must be a lowercase name like \"money\" (letters, digits, _), not {:?}",
            path.display(),
            name
        ));
    }
    let mut deps = Vec::new();
    match json.get("dependencies") {
        None => {}
        Some(J::Obj(kv)) => {
            for (k, v) in kv {
                let Some(s) = v.str() else {
                    return Err(format!("{}: dependency `{k}` must be a string like \"github.com/acme/money@1.2.0\"", path.display()));
                };
                if !is_ident(k) {
                    return Err(format!(
                        "{}: `{k}` can't be imported: use a lowercase name like \"money\"",
                        path.display()
                    ));
                }
                if STD.iter().any(|(n, _)| n == k) {
                    return Err(format!(
                        "{}: `{k}` is a standard module; import this package under another name",
                        path.display()
                    ));
                }
                deps.push((k.clone(), s.to_string()));
            }
        }
        Some(_) => {
            return Err(format!(
                "{}: \"dependencies\" must be an object",
                path.display()
            ))
        }
    }
    let edition = edition_of(&json, &path)?;
    offline_setting(&json, &path)?;
    let mut replace = HashMap::new();
    let wrong = || {
        format!(
            "{}: \"replace\" says where to take a package from instead, like {{\"github.com/acme/money\": \"../money\"}}",
            path.display()
        )
    };
    match json.get("replace") {
        None => {}
        Some(J::Obj(kv)) => {
            for (from, to) in kv {
                let to = to.str().ok_or_else(wrong)?;
                if let Some((_, whole)) = deps.iter().find(|(name, _)| name == from) {
                    let address = parse_spec(whole, dir).map(|s| s.src.key());
                    return Err(format!(
                        "{}: \"replace\" takes a package's address, not its name: write \"{}\", not \"{from}\"",
                        path.display(),
                        address.unwrap_or_else(|_| whole.clone())
                    ));
                }
                let spec = parse_spec(from, dir)?;
                if let Some(req) = &spec.req {
                    return Err(format!(
                        "{}: \"replace\" takes a package's address without a version: write \"{}\", not \"{from}\" ({req:?})",
                        path.display(),
                        spec.src.key()
                    ));
                }
                replace.insert(spec.src.key(), to.to_string());
            }
        }
        Some(_) => return Err(wrong()),
    }
    Ok(Manifest {
        name,
        deps,
        edition,
        replace,
        json,
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Locked {
    version: String,
    commit: String,
    /// Of its code (`code_checksum`): what BinX 0.1.0 writes and checks.
    sha256: String,
    /// Of every file (`checksum`). None in a lock of BinX 0.1.0, which ignores it in ours:
    /// people with either version can work on one project.
    files: Option<String>,
    /// The fingerprint of the key that signed this version's tag, if it
    /// was signed (src/signing.rs).
    signer: Option<String>,
}

fn read_lock(dir: &Path) -> Result<BTreeMap<String, Locked>, String> {
    let path = dir.join(LOCK);
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(BTreeMap::new());
    };
    let json = jsonv::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for (k, v) in json.get("packages").and_then(J::obj).unwrap_or(&[]) {
        let field = |f: &str| v.get(f).and_then(J::str).map(str::to_string);
        match (field("version"), field("commit"), field("sha256")) {
            (Some(version), Some(commit), Some(sha256))
                if is_hex(&commit, 7)
                    && is_hex(&sha256, 64)
                    && v.get("files")
                        .is_none_or(|f| f.str().is_some_and(|f| is_hex(f, 64))) =>
            {
                out.insert(
                    k.clone(),
                    Locked {
                        version,
                        commit,
                        sha256,
                        files: field("files"),
                        signer: field("signer"),
                    },
                );
            }
            _ => {
                return Err(format!(
                    "{}: entry `{k}` is incomplete or damaged; delete that entry and build again",
                    path.display()
                ))
            }
        }
    }
    Ok(out)
}

/// Whose each name was, when binx.json's "permissions" and "allow_unchecked" got it: name ->
/// the package's address. A package of the same name that arrives later is another one, and
/// what the first was allowed isn't for it. In binx.lock, as `"allowed"` (BinX 0.1.0 passes
/// over it).
#[derive(Clone, Debug, Default, PartialEq)]
struct Owners {
    permissions: BTreeMap<String, String>,
    unchecked: BTreeMap<String, String>,
}

fn read_owners(dir: &Path) -> Owners {
    let text = fs::read_to_string(dir.join(LOCK)).unwrap_or_default();
    let json = jsonv::parse(&text).ok();
    let list = |name: &str| {
        let all = json
            .as_ref()
            .and_then(|j| j.get("allowed")?.get(name)?.obj());
        all.unwrap_or(&[])
            .iter()
            .filter_map(|(n, a)| Some((n.clone(), a.str()?.to_string())))
            .collect()
    };
    Owners {
        permissions: list("permissions"),
        unchecked: list("allow_unchecked"),
    }
}

fn write_lock(dir: &Path, lock: &BTreeMap<String, Locked>) -> Result<(), String> {
    write_lock_of(dir, lock, &read_owners(dir))
}

fn write_lock_of(
    dir: &Path,
    lock: &BTreeMap<String, Locked>,
    owners: &Owners,
) -> Result<(), String> {
    let pkgs = lock
        .iter()
        .map(|(k, l)| {
            (
                k.clone(),
                J::Obj({
                    let mut f = vec![
                        ("version".into(), J::Str(l.version.clone())),
                        ("commit".into(), J::Str(l.commit.clone())),
                        ("sha256".into(), J::Str(l.sha256.clone())),
                    ];
                    if let Some(s) = &l.files {
                        f.push(("files".into(), J::Str(s.clone())));
                    }
                    if let Some(s) = &l.signer {
                        f.push(("signer".into(), J::Str(s.clone())));
                    }
                    f
                }),
            )
        })
        .collect();
    let mut json = J::Obj(vec![
        (
            "comment".into(),
            J::Str("Written by binx: the exact version of every package. Commit it.".into()),
        ),
        ("packages".into(), J::Obj(pkgs)),
    ]);
    if *owners != Owners::default() {
        let list = |all: &BTreeMap<String, String>| {
            let each = all.iter().map(|(n, a)| (n.clone(), J::Str(a.clone())));
            J::Obj(each.collect())
        };
        let mut both = J::Obj(Vec::new());
        for (name, all) in [
            ("permissions", &owners.permissions),
            ("allow_unchecked", &owners.unchecked),
        ] {
            if !all.is_empty() {
                both.set(name, list(all));
            }
        }
        json.set("allowed", both);
    }
    let path = dir.join(LOCK);
    crate::replace_file(&path, json.pretty())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

// ---------------------------------------------------------------- git and the cache

/// BinX's own folder: `$BINX_HOME`, or `~/.binx`. Holds downloaded
/// packages and the compiled runtime.
pub fn home() -> PathBuf {
    if let Ok(h) = std::env::var("BINX_HOME") {
        return PathBuf::from(h);
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".binx")
}

/// Is `s` at least `min` hexadecimal digits, as a commit or a checksum is?
fn is_hex(s: &str, min: usize) -> bool {
    s.len() >= min && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The start of a commit or checksum, enough to tell two apart.
fn short(hex: &str) -> &str {
    hex.get(..12).unwrap_or(hex)
}

/// Runs git. Addresses and names that come from a binx.json go after a
/// `--`, so none is taken for an option.
fn git(args: &[&str]) -> Result<String, String> {
    // Only what goes over the network is given an address after `--`.
    let url = args.iter().skip_while(|a| **a != "--").nth(1);
    let _w = url.map(|u| waiting::on(format!("waiting for {}", waiting::address(u))));
    let out = Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
        .output()
        .map_err(|e| format!("cannot run git ({e}); packages need git installed"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            err.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Asking a repository what it has needs the network: refused offline.
fn online(url: &str) -> Result<(), String> {
    if offline() {
        return Err(format!(
            "binx is offline (--offline), so it can't ask {url} for its versions"
        ));
    }
    Ok(())
}

/// The branch a repository's HEAD points to (`master`, `main`...), if git
/// can tell.
fn default_branch(url: &str) -> Option<String> {
    let text = git(&["ls-remote", "--symref", "--", url, "HEAD"]).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/"))
        .and_then(|l| l.split('\t').next())
        .map(str::to_string)
}

/// Version tags of a repository: (version, tag, commit), oldest first.
fn tags(url: &str) -> Result<Vec<(Ver, String, String)>, String> {
    online(url)?;
    let text =
        git(&["ls-remote", "--tags", "--", url]).map_err(|e| format!("cannot reach {url}: {e}"))?;
    let mut by_tag: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let Some((sha, r)) = line.split_once('\t') else {
            continue;
        };
        let Some(tag) = r.strip_prefix("refs/tags/") else {
            continue;
        };
        match tag.strip_suffix("^{}") {
            // An annotated tag: this line has the commit it points to.
            Some(t) => {
                by_tag.insert(t.to_string(), sha.to_string());
            }
            None => {
                by_tag
                    .entry(tag.to_string())
                    .or_insert_with(|| sha.to_string());
            }
        }
    }
    let mut out: Vec<(Ver, String, String)> = by_tag
        .into_iter()
        .filter(|(t, _)| t.starts_with('v') || t.as_bytes()[0].is_ascii_digit())
        .filter_map(|(t, c)| Ver::parse(&t).map(|v| (v, t, c)))
        .collect();
    out.sort();
    Ok(out)
}

/// The commit of `r` (a branch, a tag, or a commit itself). Git lists every
/// ref that ends in `/r`, so `main` brings `feature/main` too: only the one
/// with exactly that name counts, a branch before a tag.
fn ref_commit(url: &str, r: &str) -> Result<String, String> {
    online(url)?;
    // `^{}`: the commit an annotated tag points to.
    let text = git(&["ls-remote", "--", url, r, &format!("{r}^{{}}")])
        .map_err(|e| format!("cannot reach {url}: {e}"))?;
    let refs: HashMap<&str, &str> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(sha, name)| (name, sha))
        .collect();
    let names = [
        format!("{r}^{{}}"),
        r.to_string(),
        format!("refs/{r}^{{}}"),
        format!("refs/{r}"),
        format!("refs/heads/{r}"),
        format!("refs/tags/{r}^{{}}"),
        format!("refs/tags/{r}"),
    ];
    match names.iter().find_map(|n| refs.get(n.as_str())) {
        Some(c) => Ok(c.to_string()),
        None if is_hex(r, 40) => Ok(r.to_lowercase()),
        None if is_hex(r, 7) => whole_commit(url, r),
        None => Err(format!("{url} has no branch, tag or commit `{r}`")),
    }
}

/// The whole commit for its first digits (`9ab99ad4`). Only the repository's
/// history can tell, so it is downloaded; binx.lock keeps the answer.
fn whole_commit(url: &str, start: &str) -> Result<String, String> {
    let tmp = crate::private_dir("commit")?;
    let t = tmp.to_string_lossy().into_owned();
    let found = git(&["clone", "--quiet", "--bare", "--", url, &t])
        .map_err(|e| format!("cannot download {url}: {e}"))
        .and_then(|_| {
            git(&["-C", &t, "rev-parse", "--verify", &format!("{start}^{{commit}}")])
                .map_err(|_| format!("{url} has no branch, tag or commit `{start}`, or more than one commit starts like that"))
        });
    let _ = fs::remove_dir_all(&tmp);
    found.map(|c| c.trim().to_string())
}

/// binx.json's `"c"` in the folder `dir`.
fn c_settings(m: &Manifest, dir: &Path) -> Result<crate::native::Settings, String> {
    match m.json.get("c") {
        None => Ok(Default::default()),
        Some(v) => crate::native::settings(v, &dir.join(MANIFEST)),
    }
}

/// What isn't the package's own in its folder: BinX's marks beside its files, git's
/// folder, and what the Mac's Finder leaves in each folder that somebody opens.
fn not_the_packages(name: &str, top: bool) -> bool {
    name == ".DS_Store"
        || top
            && matches!(
                name,
                ".git" | ".binx-complete" | ".binx-info" | ".binx-signer"
            )
}

/// SHA-256 of every file of a package, by its path in it: its code, its tests, its texts
/// and its pictures. So whatever changes there, however small, is noticed.
fn checksum(key: &str, dir: &Path) -> Result<String, String> {
    // Refuses a folder outside the package: nothing could vouch for its files.
    inner_folders(key, dir)?;
    let mut files = BTreeMap::new();
    let mut todo = vec![(String::new(), dir.to_path_buf())];
    while let Some((at, folder)) = todo.pop() {
        let inside =
            fs::read_dir(&folder).map_err(|e| format!("cannot read {}: {e}", folder.display()))?;
        for e in inside {
            let e = e.map_err(|e| format!("cannot read {}: {e}", folder.display()))?;
            let name = e.file_name().to_string_lossy().into_owned();
            if not_the_packages(&name, at.is_empty()) {
                continue;
            }
            let path = e.path();
            let kind = e
                .file_type()
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            if kind.is_symlink() {
                // Refused on download (`no_links`), so this one came later.
                return Err(format!(
                    "{} is a symbolic link, which a package can't have: delete that folder to download it again",
                    path.display()
                ));
            }
            if kind.is_dir() {
                todo.push((format!("{at}{name}/"), path));
            } else if kind.is_file() {
                files.insert(format!("{at}{name}"), path);
            } else {
                return Err(format!(
                    "{} is neither a file nor a folder: delete that folder to download it again",
                    path.display()
                ));
            }
        }
    }
    let mut h = Sha256::new();
    for (name, path) in files {
        hash_file(&mut h, &name, &path)?;
    }
    Ok(h.hex())
}

/// SHA-256 of a package's code: what is in its own folder, in `c/` and in the folders that
/// it uses as packages. All that BinX 0.1.0 looked at.
fn code_checksum(key: &str, dir: &Path) -> Result<String, String> {
    let mut h = Sha256::new();
    hash_folder(&mut h, dir, "")?;
    for (name, path) in inner_folders(key, dir)? {
        hash_folder(&mut h, &path, &format!("{name}/"))?;
    }
    Ok(h.hex())
}

fn hash_folder(h: &mut Sha256, dir: &Path, prefix: &str) -> Result<(), String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n == MANIFEST || n.ends_with(".bx"))
        .collect();
    names.sort();
    for n in names {
        // Refused on download (`no_links`), so this one came later.
        if dir.join(&n).is_symlink() {
            return Err(format!(
                "{} is a symbolic link, which a package can't have: delete that folder to download it again",
                dir.join(&n).display()
            ));
        }
        hash_file(h, &format!("{prefix}{n}"), &dir.join(&n))?;
    }
    for (n, path) in crate::native::files(dir)? {
        hash_file(h, &format!("{prefix}{n}"), &path)?;
    }
    Ok(())
}

fn hash_file(h: &mut Sha256, name: &str, path: &Path) -> Result<(), String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {name}: {e}"))?;
    h.update(name.as_bytes());
    h.update(&[0]);
    h.update(&(data.len() as u64).to_be_bytes());
    h.update(&data);
    Ok(())
}

/// The folders inside a downloaded package that it uses as packages, and
/// that those use, by their path in it. One outside the package is refused:
/// its files aren't in the download, so nothing could vouch for them.
fn inner_folders(key: &str, dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let root = dir
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut found = BTreeMap::new();
    let mut todo = vec![root.clone()];
    while let Some(at) = todo.pop() {
        // A binx.json that can't be read is reported where it's used.
        let Ok(manifest) = read_manifest(&at) else {
            continue;
        };
        for (alias, text) in &manifest.deps {
            let Source::Path(p) = parse_spec(text, &at)?.src else {
                continue; // from a repository: binx.lock has its own entry
            };
            let Ok(inside) = p.strip_prefix(&root) else {
                return Err(format!(
                    "package {key}: its dependency `{alias}` is the folder `{text}`, outside the package. Its author can name the repository it's published in instead, like \"github.com/acme/{alias}@1.0.0\""
                ));
            };
            let name = inside.to_string_lossy().into_owned();
            if p != root && found.insert(name, p.clone()).is_none() {
                todo.push(p);
            }
        }
    }
    Ok(found)
}

/// Where package `key` at `commit` lives, relative to the shared store
/// (or to a project's `vendor/`): `github.com/acme/money@<commit>`.
fn store_path(key: &str, commit: &str) -> Result<PathBuf, String> {
    // The key as a relative path: no leading `/`, no `..`.
    let safe: Vec<String> = key
        .split('/')
        .filter(|c| !c.is_empty())
        .map(|c| {
            if c == "." || c == ".." {
                "_".to_string()
            } else {
                c.replace(':', "_")
            }
        })
        .collect();
    if safe.is_empty() || commit.is_empty() || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{key}: invalid package or commit `{commit}`"));
    }
    Ok(PathBuf::from(format!("{}@{commit}", safe.join("/"))))
}

/// Refuses a package that holds a symbolic link, before its files are
/// written. A link can point anywhere on the reader's disk: what binx
/// writes next to the package's files would go through it, its target isn't
/// in the checksum, and `binx vendor` would copy it into the project.
fn no_links(repo: &str, commit: &str, key: &str) -> Result<(), String> {
    let tree = git(&["-C", repo, "ls-tree", "-r", "-z", commit])
        .map_err(|e| format!("{key} has no commit {commit}: {e}"))?;
    // Each entry: `mode type object<tab>path`; 120000 is a symbolic link.
    match tree.split('\0').find(|e| e.starts_with("120000 ")) {
        None => Ok(()),
        Some(e) => Err(format!(
            "{key}: `{}` is a symbolic link, which a package can't have: it could reach files outside the package. Its author can replace it with the file itself",
            e.split_once('\t').map_or("?", |(_, path)| path)
        )),
    }
}

/// `binx vendor` runs: a changed copy in vendor/ is no reason to stop, but what it repairs.
static COPY_AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The package's files at `commit`: from the project's `vendor/` if
/// `binx vendor` put them there, else from the shared store, downloading
/// them into it if needed. `version` is recorded for `binx packages`.
/// Also who signed that version's tag, checked when it was downloaded.
/// `vendor/` holds no signatures, so it is used only for the commit in
/// `locked`, whose signer binx.lock recorded.
fn fetch(
    root: &Path,
    locked: Option<&Locked>,
    key: &str,
    url: &str,
    version: &str,
    commit: &str,
    again: bool,
) -> Result<(PathBuf, Signer), String> {
    let rel = store_path(key, commit)?;
    if let Some(l) = locked.filter(|l| l.commit == commit && !again) {
        let v = root.join("vendor").join(&rel);
        // `binx vendor` copies again what was changed there.
        let whole = || {
            !COPY_AGAIN.load(std::sync::atomic::Ordering::Relaxed)
                || checksum(key, &v).is_ok_and(|s| l.files.as_ref() == Some(&s))
        };
        if v.join(MANIFEST).is_file() && whole() {
            return Ok((v, Signer::FromLock(l.signer.clone())));
        }
    }
    let dir = home().join("packages").join(&rel);
    if dir.join(".binx-complete").exists() && !again {
        if let Ok(s) = fs::read_to_string(dir.join(".binx-signer")) {
            return Ok((dir, Signer::from_file(&s)));
        }
        // Downloaded by a binx that didn't check signatures: again.
        let _ = fs::remove_dir_all(&dir);
    }
    if offline() {
        return Err(format!(
            "{key} {version} ({}) is neither in vendor/ nor in the shared store, and binx is offline (--offline): run `binx vendor` once with the network, and commit vendor/",
            &commit[..commit.len().min(12)]
        ));
    }
    eprintln!(
        "binx: downloading {key} ({})",
        &commit[..commit.len().min(12)]
    );
    let tmp = home()
        .join("tmp")
        .join(format!("{}-{}", std::process::id(), commit));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.parent().expect("has parent"))
        .map_err(|e| format!("cannot create {}: {e}", home().display()))?;
    let t = tmp.to_string_lossy().into_owned();
    git(&["clone", "--quiet", "--no-checkout", "--", url, &t])
        .map_err(|e| format!("cannot download {url}: {e}"))?;
    if let Err(e) = no_links(&t, commit, key) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    git(&["-C", &t, "checkout", "--quiet", "--detach", commit])
        .map_err(|e| format!("{url} has no commit {commit}: {e}"))?;
    let head = git(&["-C", &t, "rev-parse", "HEAD"])?;
    if head.trim() != commit {
        return Err(format!(
            "{url}: expected commit {commit}, got {}",
            head.trim()
        ));
    }
    let signer = crate::signing::signer(&tmp, commit, version, key);
    let _ = fs::remove_dir_all(tmp.join(".git"));
    let signer = signer.inspect_err(|_| {
        let _ = fs::remove_dir_all(&tmp);
    })?;
    let info = format!("{key}\n{version}\n{commit}\n");
    fs::write(tmp.join(".binx-info"), info).map_err(|e| e.to_string())?;
    fs::write(tmp.join(".binx-signer"), signer.to_file()).map_err(|e| e.to_string())?;
    fs::write(tmp.join(".binx-complete"), commit).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.parent().expect("has parent")).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&tmp, &dir)
        .map_err(|e| format!("cannot move the download into {}: {e}", dir.display()))?;
    Ok((dir, signer))
}

// ---------------------------------------------------------------- resolving

/// What resolving chose for one package.
struct Chosen {
    dir: PathBuf,
    manifest: Manifest,
    /// For git packages: the lock entry.
    lock: Option<Locked>,
}

#[derive(Clone, PartialEq)]
enum Mode {
    /// Use binx.lock wherever it still fits binx.json.
    Locked,
    /// Ignore the lock: choose versions again (`binx update`).
    Fresh,
    /// The same for this package alone (`binx update name`).
    FreshOnly(String),
}

/// What a package needs, and who says so (`binx.json`, `package queue`).
struct Need {
    req: Req,
    by: String,
}

/// Highest requirement of two for one package. Err if they can't both hold:
/// it says who asks for what, and what to change.
fn merge(key: &str, a: &Need, b: &Need) -> Result<Need, String> {
    let same = |n: &Need| Need {
        req: n.req.clone(),
        by: n.by.clone(),
    };
    let why = match (&a.req, &b.req) {
        (Req::Min(x), Req::Min(y)) if x.0 == y.0 => return Ok(same(if y > x { b } else { a })),
        (Req::Exact(x), Req::Exact(y)) if x == y => return Ok(same(a)),
        (Req::Min(_), Req::Min(_)) => "two major versions can't be mixed in one program",
        _ => "one program has one version of a package",
    };
    let show = |n: &Need| match &n.req {
        Req::Min(v) => format!("{} asks for {} or newer", n.by, v.show()),
        Req::Exact(r) => format!("{} asks for `{r}`", n.by),
    };
    // Your own binx.json is what you can change.
    let help = match (a.by == MANIFEST, b.by == MANIFEST) {
        (true, true) => format!("keep one of the two in {MANIFEST}"),
        (false, false) => format!(
            "their authors must agree on one, or {MANIFEST} says which with \"replace\": {{\"{key}\": \"../a-copy-of-it\"}}"
        ),
        (mine, _) => {
            let theirs = match if mine { &b.req } else { &a.req } {
                Req::Min(v) => v.show(),
                Req::Exact(r) => r.clone(),
            };
            format!("ask for the same in {MANIFEST}: \"{key}@{theirs}\"")
        }
    };
    Err(format!(
        "{key}: {}, and {}, but {why}. To fix it, {help}",
        show(a),
        show(b)
    ))
}

/// Chooses a version of a git package for `req`, using `lock` if it fits.
fn choose(
    key: &str,
    url: &str,
    req: &Req,
    lock: Option<&Locked>,
) -> Result<(String, String), String> {
    if let Some(l) = lock {
        let fits = match req {
            Req::Min(m) => Ver::parse(&l.version).is_some_and(|v| v.0 == m.0 && v >= *m),
            Req::Exact(r) => l.version == *r,
        };
        if fits {
            return Ok((l.version.clone(), l.commit.clone()));
        }
    }
    if offline() {
        return Err(format!(
            "{key}: binx.lock has no version that fits {}, and binx is offline (--offline) so it can't look one up: run `binx update` once with the network, then `binx vendor`",
            match req {
                Req::Min(m) => format!("{} or newer", m.show()),
                Req::Exact(r) => r.clone(),
            }
        ));
    }
    match req {
        Req::Min(m) => {
            // The oldest version that satisfies every minimum (MVS).
            let all = tags(url)?;
            all.iter()
                .find(|(v, _, _)| v.0 == m.0 && *v >= *m)
                .map(|(_, t, c)| (t.clone(), c.clone()))
                .ok_or_else(|| {
                    let have: Vec<String> = all.iter().map(|(_, t, _)| t.clone()).collect();
                    format!(
                        "{key} has no version {} or newer with major version {} (it has: {})",
                        m.show(),
                        m.0,
                        if have.is_empty() {
                            "no version tags".into()
                        } else {
                            have.join(", ")
                        }
                    )
                })
        }
        Req::Exact(r) => Ok((r.clone(), ref_commit(url, r)?)),
    }
}

/// `"signatures"` and `"signers"`, with each package by its address as BinX writes it:
/// `https://github.com/acme/money.git` is `github.com/acme/money`. A key listed for a name
/// that no package can have would protect nothing, and nobody would know.
fn signing_policy(manifest: &Manifest, root: &Path) -> Result<crate::signing::Policy, String> {
    let file = root.join(MANIFEST);
    let mut policy = crate::signing::policy(&manifest.json, &file)?;
    let mut signers: HashMap<String, Vec<String>> = HashMap::new();
    for (written, keys) in std::mem::take(&mut policy.signers) {
        let say = |why: String| format!("{}: \"signers\" {why}", file.display());
        if let Some((_, whole)) = manifest.deps.iter().find(|(name, _)| *name == written) {
            let address = parse_spec(whole, root).map(|s| s.src.key());
            return Err(say(format!(
                "takes a package's address, not its name: write \"{}\", not \"{written}\"",
                address.unwrap_or_else(|_| whole.clone())
            )));
        }
        // (A `file://` package is known by its path.)
        if written.starts_with('/') {
            signers.entry(written).or_default().extend(keys);
            continue;
        }
        let spec = parse_spec(&written, root).map_err(say)?;
        if spec.req.is_some() {
            return Err(say(format!(
                "takes a package's address without a version: write \"{}\", not \"{written}\"",
                spec.src.key()
            )));
        }
        signers.entry(spec.src.key()).or_default().extend(keys);
    }
    policy.signers = signers;
    Ok(policy)
}

/// What binx.json says about a package that this program doesn't have: a name with a
/// mistake in it, or one that isn't used any more.
fn says_who_is_unknown(
    policy: &crate::signing::Policy,
    manifest: &Manifest,
    chosen: &BTreeMap<String, Chosen>,
    root: &Path,
) {
    let has = |k: &String| chosen.keys().any(|c| c.eq_ignore_ascii_case(k));
    // (A replaced package is known by its new place.)
    let used = |to: &String| parse_spec(to, root).is_ok_and(|s| has(&s.src.key()));
    let signers = policy.signers.keys();
    let signers = signers.filter(|k| !has(k) && !manifest.replace.contains_key(*k));
    let replaced = manifest.replace.iter().filter(|(_, to)| !used(to));
    let mut unknown: Vec<(&str, &String)> = signers.map(|k| ("signers", k)).collect();
    unknown.extend(replaced.map(|(from, _)| ("replace", from)));
    unknown.sort();
    for (setting, k) in unknown {
        eprintln!("warning: {MANIFEST}: \"{setting}\" names {k}, and this program has no such package: it does nothing");
    }
}

/// Resolves every package the project at `root` needs. Downloads what is
/// missing and rewrites binx.lock if the choice changed.
fn resolve(root: &Path, mode: Mode) -> Result<(Manifest, BTreeMap<String, Chosen>), String> {
    let manifest = read_manifest(root)?;
    if offline_setting(&manifest.json, &root.join(MANIFEST))? {
        set_offline();
    }
    let policy = signing_policy(&manifest, root)?;
    // Who signed each package before: kept even when choosing versions
    // again (`binx update`), so a new version can't drop its signature.
    let history = read_lock(root)?;
    let mut lock = history.clone();
    match &mode {
        Mode::Locked => {}
        Mode::Fresh => lock.clear(),
        Mode::FreshOnly(key) => {
            lock.remove(key);
        }
    }
    let mut first_signed: BTreeSet<(String, String, String)> = BTreeSet::new();
    // Packages whose files a lock of BinX 0.1.0 covered only in part: those that were
    // downloaded again, and those that couldn't be.
    let mut renewed: BTreeSet<String> = BTreeSet::new();
    let mut not_renewed: BTreeSet<String> = BTreeSet::new();
    let mut chosen: BTreeMap<String, Chosen> = BTreeMap::new();
    // Repeat until the choice is stable: each round collects the
    // requirements of the project and of the packages chosen so far.
    for _round in 0..100 {
        let mut reqs: BTreeMap<String, (Source, Option<Need>)> = BTreeMap::new();
        let mut add = |spec: Spec, from: &str| -> Result<(), String> {
            let key = spec.src.key();
            if let Source::Git { .. } = &spec.src {
                if spec.req.is_none() {
                    return Err(format!("{from}: `{key}` needs a version, like {key}@1.0.0"));
                }
            }
            match reqs.get_mut(&key) {
                Some((_, Some(old))) => {
                    let new = Need {
                        req: spec.req.expect("git sources have one"),
                        by: from.to_string(),
                    };
                    *old = merge(&key, old, &new)?;
                }
                Some((_, None)) => {}
                None => {
                    let need = spec.req.map(|req| Need {
                        req,
                        by: from.to_string(),
                    });
                    reqs.insert(key, (spec.src, need));
                }
            }
            Ok(())
        };
        for (_, s) in &manifest.deps {
            add(manifest.source(s, root, root)?, MANIFEST)?;
        }
        for c in chosen.values() {
            for (_, s) in &c.manifest.deps {
                add(
                    manifest.source(s, &c.dir, root)?,
                    &format!("package {}", c.manifest.name),
                )?;
            }
        }
        let mut next: BTreeMap<String, Chosen> = BTreeMap::new();
        for (key, (src, req)) in &reqs {
            let c = match src {
                Source::Path(p) => Chosen {
                    dir: p.clone(),
                    manifest: read_manifest(p)?,
                    lock: None,
                },
                Source::Git { url, .. } => {
                    let req = &req.as_ref().expect("checked above").req;
                    // What the last round chose, else binx.lock, if it still fits.
                    let old = chosen.get(key).and_then(|c| c.lock.clone());
                    let (version, commit) = choose(key, url, req, old.as_ref().or(lock.get(key)))?;
                    // A release never changes: the same version with other
                    // files is a mistake, or somebody else's work.
                    if let Some(l) = history.get(key) {
                        if l.version == version
                            && l.commit != commit
                            && Ver::parse(&version).is_some()
                        {
                            return Err(format!(
                                "the tag {version} of {key} was moved: it was commit {} when binx.lock was written, and is {} now. A released version shouldn't change, so ask its author why, or use another version. If you trust the new files, delete the entry `{key}` from {LOCK} and run this again",
                                short(&l.commit),
                                short(&commit)
                            ));
                        }
                    }
                    let locked = history.get(key);
                    let (mut dir, mut got) =
                        fetch(root, locked, key, url, &version, &commit, false)?;
                    let mut code = code_checksum(key, &dir)?;
                    let mut files = Some(checksum(key, &dir)?);
                    // BinX 0.1.0's lock has no "files": only the code in some folders is
                    // covered, and nothing vouches for the rest of what is here. So it's
                    // downloaded once more: git knows a commit's files.
                    if let Some(l) = locked {
                        if l.commit == commit
                            && l.files.is_none()
                            && l.sha256 == code
                            && !renewed.contains(key)
                        {
                            let again = if dir.starts_with(root.join("vendor")) || offline() {
                                None
                            } else {
                                fetch(root, locked, key, url, &version, &commit, true).ok()
                            };
                            match again {
                                Some((d, g)) => {
                                    code = code_checksum(key, &d)?;
                                    files = Some(checksum(key, &d)?);
                                    (dir, got) = (d, g);
                                    renewed.insert(key.clone());
                                }
                                // As good as before, and no better: the lock keeps
                                // saying what it covers.
                                None => {
                                    files = None;
                                    not_renewed.insert(key.clone());
                                }
                            }
                        }
                    }
                    let seen = history.get(key).and_then(|l| l.signer.as_deref());
                    let signer = crate::signing::decide(key, &version, &got, seen, &policy)?;
                    if let (Some(fp), None) = (&signer, seen) {
                        first_signed.insert((key.clone(), version.clone(), fp.clone()));
                    }
                    // Against what binx.lock had, also when versions are chosen
                    // again: a changed cache must not get into a new lock.
                    if let Some(l) = history.get(key) {
                        let (had, is) = match (&l.files, &files) {
                            (Some(had), Some(is)) => (had, is),
                            _ => (&l.sha256, &code),
                        };
                        if l.commit == commit && had != is {
                            let fix = if dir.starts_with(root.join("vendor")) {
                                "the copy in vendor/ was changed. Run `binx vendor` to copy it again".to_string()
                            } else {
                                format!("the download cache in {} was changed. Delete that folder to download it again", dir.display())
                            };
                            return Err(format!(
                                "the files of {key} {version} don't match binx.lock (checksum {} instead of {}): {fix}.",
                                short(is),
                                short(had),
                            ));
                        }
                    }
                    let manifest =
                        read_manifest(&dir).map_err(|e| format!("package {key}: {e}"))?;
                    Chosen {
                        dir,
                        manifest,
                        lock: Some(Locked {
                            version,
                            commit,
                            sha256: code,
                            files,
                            signer,
                        }),
                    }
                }
            };
            next.insert(key.clone(), c);
        }
        let same = next.len() == chosen.len()
            && next.iter().all(|(k, c)| {
                chosen
                    .get(k)
                    .is_some_and(|o| o.lock == c.lock && o.dir == c.dir)
            });
        chosen = next;
        if same {
            one_copy_each(&manifest, &chosen, root)?;
            for (k, c) in &chosen {
                let n = c.manifest.name.as_str();
                // Its code is in <name>.bx: checked here, so `binx add`
                // refuses a package that has none.
                if !c.dir.join(format!("{n}.bx")).is_file() {
                    return Err(format!(
                        "package {k} has no {n}.bx: its code goes in a file named after the package"
                    ));
                }
            }
            let new_lock: BTreeMap<String, Locked> = chosen
                .iter()
                .filter_map(|(k, c)| c.lock.clone().map(|l| (k.clone(), l)))
                .collect();
            if new_lock != read_lock(root).unwrap_or_default() {
                write_lock(root, &new_lock)?;
            }
            says_who_is_unknown(&policy, &manifest, &chosen, root);
            if !renewed.is_empty() {
                eprintln!("binx: {LOCK} was written by an older binx and now covers every file of your packages: commit it");
            }
            if !not_renewed.is_empty() {
                let names: Vec<&str> = not_renewed.iter().map(String::as_str).collect();
                eprintln!(
                    "warning: {LOCK} was written by an older binx, and covers only the code of {}: run `binx vendor` (or `binx update`, without vendor/) once with the network, and commit what changes",
                    names.join(", ")
                );
            }
            // A package signed for the first time: say whose key it is now
            // bound to, as SSH does for a new server.
            for (key, version, fp) in &first_signed {
                if chosen
                    .get(key)
                    .and_then(|c| c.lock.as_ref())
                    .and_then(|l| l.signer.as_ref())
                    == Some(fp)
                {
                    eprintln!(
                        "binx: {key} {version} is signed by {fp}; binx.lock now records it, and a version signed by another key will be refused"
                    );
                }
            }
            return Ok((manifest, chosen));
        }
    }
    Err("package versions didn't settle; check for packages that depend on each other".into())
}

/// One package twice, by two addresses that mean the same: its types would be two kinds, and
/// nobody would understand the errors. Two packages that only share a name are fine.
fn one_copy_each(
    manifest: &Manifest,
    chosen: &BTreeMap<String, Chosen>,
    root: &Path,
) -> Result<(), String> {
    let mut small: HashMap<String, &String> = HashMap::new();
    for k in chosen.keys().filter(|k| !k.starts_with("path:")) {
        if let Some(other) = small.insert(k.to_lowercase(), k) {
            return Err(format!(
                "{other} and {k} are one address, written with other capitals: write it the same way everywhere"
            ));
        }
    }
    // Your own copy of a package that another package asks for by its address.
    let direct = direct_keys(manifest, root)?;
    for (alias, k) in &direct {
        let c = &chosen[k];
        if !k.starts_with("path:") || *alias != c.manifest.name {
            continue;
        }
        let theirs = chosen.iter().find(|(o, d)| {
            !o.starts_with("path:")
                && d.manifest.name == *alias
                && !direct.iter().any(|(_, mine)| mine == *o)
        });
        if let Some((theirs, _)) = theirs {
            let folder = relative(&c.dir, root);
            return Err(format!(
                "two packages are both named `{alias}`: {k} and {theirs}. If the first is your copy of the second, say so in {MANIFEST}: \"replace\": {{\"{theirs}\": \"{folder}\"}}. If it's another package, give it another name there: \"my_{alias}\": \"{folder}\""
            ));
        }
    }
    Ok(())
}

/// The project's dependencies, in the order of binx.json: import name, package key.
fn direct_keys(manifest: &Manifest, root: &Path) -> Result<Vec<(String, String)>, String> {
    let each = manifest.deps.iter();
    each.map(|(alias, s)| Ok((alias.clone(), manifest.source(s, root, root)?.src.key())))
        .collect()
}

/// Letters, digits and `_` of an address: `github.com/Ana/my-pay` is `github_com_ana_my_pay`.
fn as_name(address: &str) -> String {
    let plain: String = address
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let plain = plain.trim_matches('_');
    if plain.starts_with(|c: char| c.is_ascii_lowercase()) {
        plain.to_string()
    } else {
        format!("by_{plain}")
    }
}

/// The names that the package `name` at the address `key` can have in a project, the best
/// first: `payments`, `ana_payments`, `github_com_ana_payments`, and one with a few letters
/// of its address's checksum. Each depends on the package alone, never on the others.
fn names_for(name: &str, key: &str, dir: &Path, root: &Path) -> Vec<String> {
    let address = if key.starts_with("path:") {
        seen_from(dir, root)
    } else {
        key.to_string()
    };
    let mut parts: Vec<&str> = address
        .split('/')
        .filter(|p| !p.is_empty() && !p.starts_with('.'))
        .collect();
    // (The repository's own name says nothing new when it's the package's.)
    let repository = parts.pop();
    let mut out = vec![name.to_string()];
    if let Some(owner) = parts.last() {
        out.push(format!("{}_{name}", as_name(owner)));
        parts.extend(repository.filter(|r| as_name(r) != name));
        out.push(format!("{}_{name}", as_name(&parts.join("_"))));
    }
    let mut sum = Sha256::new();
    sum.update(address.as_bytes());
    let hex = sum.hex();
    out.push(format!("{}_{}", out[out.len() - 1], &hex[..8]));
    out.dedup();
    out
}

fn is_std(name: &str) -> bool {
    STD.iter().any(|(s, _)| *s == name)
}

/**
  What each package is called in this program: in its modules' names, in messages and in
  binx.json's "permissions". Key -> name.

  The project's own dependencies have the name that binx.json gives them, and can't share
  one. Another has its own name when nobody else wants it; of several that do, none has it.
*/
fn labels(
    manifest: &Manifest,
    chosen: &BTreeMap<String, Chosen>,
    root: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    let mut given: HashSet<String> = HashSet::new();
    for (alias, key) in direct_keys(manifest, root)? {
        given.insert(alias.clone());
        // (Twice under two names: its own, else the first.)
        if !all.contains_key(&key) || alias == chosen[&key].manifest.name {
            all.insert(key, alias);
        }
    }
    let mut others: Vec<(&String, Vec<String>, usize)> = chosen
        .iter()
        .filter(|(k, _)| !all.contains_key(*k))
        .map(|(k, c)| (k, names_for(&c.manifest.name, k, &c.dir, root), 0))
        .collect();
    loop {
        let mut wanted: HashMap<&str, usize> = HashMap::new();
        for (_, names, at) in &others {
            *wanted.entry(&names[*at]).or_default() += 1;
        }
        let taken = |n: &str| wanted[n] > 1 || given.contains(n) || is_std(n);
        let more: Vec<bool> = others
            .iter()
            .map(|(_, names, at)| *at + 1 < names.len() && taken(&names[*at]))
            .collect();
        if !more.contains(&true) {
            break;
        }
        for (o, more) in others.iter_mut().zip(more) {
            o.2 += usize::from(more);
        }
    }
    for (k, names, at) in others {
        all.insert(k.clone(), names[at].clone());
    }
    Ok(all)
}

/// Each package's address, the same on every computer. One that "replace" takes from
/// elsewhere keeps its own: it's still that package.
fn addresses(
    manifest: &Manifest,
    chosen: &BTreeMap<String, Chosen>,
    root: &Path,
) -> BTreeMap<String, String> {
    let mut all: BTreeMap<String, String> = chosen
        .iter()
        .map(|(k, c)| {
            let address = match k.starts_with("path:") {
                true => seen_from(&c.dir, root),
                false => k.clone(),
            };
            (k.clone(), address)
        })
        .collect();
    let mut replaced: Vec<(&String, &String)> = manifest.replace.iter().collect();
    replaced.sort();
    for (from, to) in replaced {
        if let Ok(to) = parse_spec(to, root) {
            if let Some(address) = all.get_mut(&to.src.key()) {
                *address = from.clone();
            }
        }
    }
    all
}

/// The packages of a program, to find the one that a name in binx.json means.
struct Known<'a> {
    root: &'a Path,
    names: &'a BTreeMap<String, String>,
    chosen: &'a BTreeMap<String, Chosen>,
    addresses: BTreeMap<String, String>,
}

impl Known<'_> {
    /// The package (its key) that `said`, in binx.json's "permissions" or "allow_unchecked",
    /// speaks of: the one with this address; else the one it was given to (`owners`); else,
    /// said for the first time, the one called so. None: it isn't here (any more).
    ///
    /// binx 0.1.0 wrote a package's own name, whatever you import it as: that still counts
    /// while only one package has it, and its name here isn't in the list too (`listed`).
    fn meant(
        &self,
        said: &str,
        owners: &BTreeMap<String, String>,
        listed: &dyn Fn(&str) -> bool,
    ) -> Option<&String> {
        let at = |address: &str| {
            let it = self.addresses.iter().find(|(_, a)| *a == address);
            it.map(|(k, _)| k)
        };
        // An address, as in "dependencies" (no name has a `/`).
        if said.contains('/') {
            let key = parse_spec(said, self.root).ok()?.src.key();
            // (One that "replace" takes from a folder has the folder's key, and still its address.)
            return self.names.keys().find(|k| **k == key).or_else(|| at(&key));
        }
        let free = |k: &&String| self.names[*k] == said || !listed(&self.names[*k]);
        if let Some(address) = owners.get(said) {
            return at(address).filter(free);
        }
        if let Some((k, _)) = self.names.iter().find(|(_, n)| *n == said) {
            return Some(k);
        }
        let mut own = self
            .chosen
            .iter()
            .filter(|(_, c)| c.manifest.name == said)
            .map(|(k, _)| k);
        match (own.next(), own.next()) {
            (Some(k), None) => Some(k).filter(free),
            _ => None,
        }
    }

    /// Whose each of these names is, to remember. One whose package is gone stays its: the
    /// next with that name must ask.
    fn owners<'n>(
        &self,
        said: impl Iterator<Item = &'n str> + Clone,
        before: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let listed = |n: &str| said.clone().any(|s| s == n);
        said.clone()
            .filter(|s| !s.contains('/'))
            .filter_map(|s| {
                let now = self.meant(s, before, &listed).map(|k| &self.addresses[k]);
                Some((s.to_string(), now.or_else(|| before.get(s))?.clone()))
            })
            .collect()
    }

    /// The names that are one package's in the list and another's in the program.
    fn anothers(&self, owners: &BTreeMap<String, String>) -> HashMap<String, String> {
        let wrong = owners.iter().filter(|(name, address)| {
            let today = self.names.iter().find(|(_, n)| n == name);
            today.is_some_and(|(k, _)| self.addresses[k] != **address)
        });
        wrong.map(|(n, a)| (n.clone(), a.clone())).collect()
    }
}

/// The names in binx.json's "permissions" that allow something, and in "allow_unchecked".
fn said_in(json: &J) -> (Vec<&str>, Vec<&str>) {
    let allowed = json.get("permissions").and_then(J::obj).unwrap_or(&[]);
    let allowed = allowed
        .iter()
        .filter(|(_, v)| !matches!(v, J::Arr(xs) if xs.is_empty()));
    let unchecked = match json.get("build").and_then(|b| b.get("allow_unchecked")) {
        Some(J::Arr(xs)) => xs.iter().filter_map(J::str).collect(),
        _ => Vec::new(),
    };
    (allowed.map(|(n, _)| n.as_str()).collect(), unchecked)
}

/// Notes in binx.lock whose each allowed name is, and gives it back.
fn remember(root: &Path, json: &J, known: &Known) -> Owners {
    let before = read_owners(root);
    let (allowed, unchecked) = said_in(json);
    let now = Owners {
        permissions: known.owners(allowed.iter().copied(), &before.permissions),
        unchecked: known.owners(unchecked.iter().copied(), &before.unchecked),
    };
    if now != before {
        // (A folder that can't be written, as in a container: the build goes on.)
        if let Ok(lock) = read_lock(root) {
            let _ = write_lock_of(root, &lock, &now);
        }
    }
    now
}

/// Before the packages change: whose each allowed name is today (a project of BinX 0.1.0
/// hasn't noted it yet).
fn remember_first(root: &Path) {
    let _ = project_for(&root.join("main.bx"));
}

/// The project that `file` belongs to: the nearest folder above it with a
/// binx.json. None if there is none (a program without packages).
pub fn project_for(file: &Path) -> Result<Option<Project>, String> {
    // A file an editor has open but not saved yet: its folder decides.
    let start = file.canonicalize().or_else(|e| {
        match (
            file.parent().map(|d| {
                if d.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    d
                }
            }),
            file.file_name(),
        ) {
            (Some(d), Some(n)) => d.canonicalize().map(|d| d.join(n)),
            _ => Err(e),
        }
    });
    let start = start.map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let Some(root) = start
        .ancestors()
        .skip(1)
        .find(|d| d.join(MANIFEST).is_file())
    else {
        return Ok(None);
    };
    let (manifest, chosen) = resolve(root, Mode::Locked)?;
    let names = labels(&manifest, &chosen, root)?;
    let known = Known {
        names: &names,
        chosen: &chosen,
        addresses: addresses(&manifest, &chosen, root),
        root,
    };
    let owners = remember(root, &manifest.json, &known);
    let keys: Vec<&String> = chosen.keys().collect();
    let index = |dir: &Path, spec: &str| -> Result<usize, String> {
        let k = manifest.source(spec, dir, root)?.src.key();
        Ok(keys.iter().position(|x| **x == k).expect("resolved"))
    };
    let mut pkgs = Vec::new();
    for (key, c) in &chosen {
        let mut deps = HashMap::new();
        for (alias, s) in &c.manifest.deps {
            deps.insert(alias.clone(), index(&c.dir, s)?);
        }
        pkgs.push(Pkg {
            name: names[key].clone(),
            entry: c.manifest.name.clone(),
            dir: c.dir.clone(),
            deps,
            edition: c.manifest.edition,
            c: c_settings(&c.manifest, &c.dir)?,
        });
    }
    known_names(&manifest.json, &root.join(MANIFEST))?;
    let mut deps = HashMap::new();
    for (alias, s) in &manifest.deps {
        deps.insert(alias.clone(), index(root, s)?);
    }
    let mut allow_unchecked = Vec::new();
    let mut profile = None;
    let mut top = None;
    if let Some(b) = manifest.json.get("build") {
        let bad = || {
            format!(
                "{}: \"build\" must look like {{\"profile\": \"rust\", \"allow_unchecked\": [\"cobol\"]}}",
                root.join(MANIFEST).display()
            )
        };
        let J::Obj(kv) = b else { return Err(bad()) };
        for (k, v) in kv {
            match (k.as_str(), v) {
                ("allow_unchecked", J::Arr(xs)) => {
                    for x in xs {
                        let said = x.str().ok_or_else(bad)?;
                        let listed = |n: &str| xs.iter().any(|x| x.str() == Some(n));
                        let it = known.meant(said, &owners.unchecked, &listed);
                        allow_unchecked.extend(it.map(|k| names[k].clone()));
                    }
                }
                ("top", J::Bool(b)) => top = Some(*b),
                ("top", _) => {
                    return Err(format!(
                        "{}: \"build\": \"top\" is true or false",
                        root.join(MANIFEST).display()
                    ))
                }
                ("profile", v) => {
                    let text = v.str().unwrap_or("");
                    profile = Some(profile_name(text).ok_or_else(|| {
                        format!(
                            "{}: \"build\": there is no profile \"{text}\" (the profiles are {})",
                            root.join(MANIFEST).display(),
                            profile_list()
                        )
                    })?);
                }
                _ => {
                    return Err(format!(
                        "{}: \"build\" doesn't know \"{k}\" (it has \"profile\": \"safe\", \"go\", \"rust\" or \"c\", \"top\": true or false, and \"allow_unchecked\": a list of package names)",
                        root.join(MANIFEST).display()
                    ))
                }
            }
        }
    }
    let mut permissions = None;
    if let Some(p) = manifest.json.get("permissions") {
        let file = root.join(MANIFEST);
        let bad = || {
            format!(
                "{}: \"permissions\" must look like {{\"postgres\": [\"network\"], \"bio\": []}}: each package's name, and what it may use ({})",
                file.display(),
                crate::permissions::names()
            )
        };
        let J::Obj(kv) = p else { return Err(bad()) };
        let mut m = HashMap::new();
        for (name, v) in kv {
            let J::Arr(xs) = v else { return Err(bad()) };
            let mut kinds = Vec::new();
            for x in xs {
                let k = x.str().ok_or_else(bad)?;
                if !crate::permissions::KINDS.iter().any(|(n, _)| *n == k) {
                    return Err(format!(
                        "{}: \"permissions\": \"{k}\" isn't a permission (they are {})",
                        file.display(),
                        crate::permissions::names()
                    ));
                }
                kinds.push(k.to_string());
            }
            let listed = |n: &str| kv.iter().any(|(k, _)| k == n);
            if let Some(k) = known.meant(name, &owners.permissions, &listed) {
                let all: &mut Vec<String> = m.entry(names[k].clone()).or_default();
                all.extend(kinds);
            }
        }
        permissions = Some(m);
    }
    let mut proc_memory = None;
    let mut proc_together = None;
    let mut proc_cores = None;
    let mut free_at_once = None;
    let mut sized_channels = false;
    if let Some(p) = manifest.json.get("processes") {
        let file = root.join(MANIFEST);
        let J::Obj(kv) = p else {
            return Err(format!(
                "{}: \"processes\" must look like {{\"memory\": \"256 MB\"}}",
                file.display()
            ));
        };
        for (k, v) in kv {
            match k.as_str() {
                "memory" => {
                    let size = |v: &J, what: &str| -> Result<(i64, String), String> {
                        let text = v.str().unwrap_or("");
                        let bytes = memory_size(text).ok_or_else(|| {
                            format!(
                                "{}: \"processes\": {what} must be a size: a number and B, KB, MB or GB, e.g. \"256 MB\"",
                                file.display()
                            )
                        })?;
                        Ok((bytes, text.trim().to_string()))
                    };
                    match v {
                        // "256 MB": each process's.
                        J::Str(_) => proc_memory = Some(size(v, "\"memory\"")?),
                        J::Obj(parts) if !parts.is_empty() => {
                            for (k, v) in parts {
                                match k.as_str() {
                                    "each" => proc_memory = Some(size(v, "\"each\"")?),
                                    "together" => proc_together = Some(size(v, "\"together\"")?),
                                    _ => return Err(format!(
                                        "{}: \"processes\": \"memory\" doesn't know \"{k}\" (it has \"each\": each process's limit, and \"together\": the limit they share)",
                                        file.display()
                                    )),
                                }
                            }
                        }
                        _ => {
                            return Err(format!(
                                "{}: \"processes\": \"memory\" must be a size like \"256 MB\", or {{\"each\": \"256 MB\", \"together\": \"2 GB\"}}",
                                file.display()
                            ))
                        }
                    }
                }
                "cores" => match v {
                    J::Num(n) if n.fract() == 0.0 && (1.0..=256.0).contains(n) => {
                        proc_cores = Some(*n as i64)
                    }
                    _ => {
                        return Err(format!(
                            "{}: \"processes\": \"cores\" must be how many CPU cores the program may use, from 1 to 256, like 4",
                            file.display()
                        ))
                    }
                },
                "free_at_once" => match v {
                    J::Num(n) if n.fract() == 0.0 && (1.0..=1e9).contains(n) => {
                        free_at_once = Some(*n as i64)
                    }
                    _ => {
                        return Err(format!(
                            "{}: \"processes\": \"free_at_once\" must be how many values are freed before other processes get their turn, from 1 to 1000000000, like 4096",
                            file.display()
                        ))
                    }
                },
                "channels" => match v.str() {
                    Some("sized") => sized_channels = true,
                    Some("any") => sized_channels = false,
                    _ => {
                        return Err(format!(
                            "{}: \"processes\": \"channels\" is \"sized\" (every channel needs a size: `channel(100)`) or \"any\" (the default)",
                            file.display()
                        ))
                    }
                },
                _ => {
                    return Err(format!(
                        "{}: \"processes\" doesn't know \"{k}\" (it has \"memory\": the limit each process starts with, e.g. \"256 MB\", \"cores\": how many the program uses, \"free_at_once\": how many values are freed before others get their turn, and \"channels\": \"sized\" or \"any\")",
                        file.display()
                    ))
                }
            }
        }
    }
    let sandbox = match manifest.json.get("sandbox") {
        None => None,
        Some(v) => sandbox(v, &root.join(MANIFEST))?,
    };
    let hosts = match manifest.json.get("strict_network") {
        None | Some(J::Bool(false)) => None,
        Some(v) => Some(strict_network(v, &root.join(MANIFEST))?),
    };
    let mode = crate::behaviour::mode(&manifest.json, &root.join(MANIFEST))?;
    let behaviour = crate::behaviour::read(root)?.map(|b| (b, mode));
    let traps = match manifest.json.get("traps") {
        None => None,
        Some(v) => Some(traps(v, &root.join(MANIFEST))?),
    };
    let c = c_settings(&manifest, root)?;
    let critical = match manifest.json.get("critical") {
        None | Some(J::Bool(false)) => false,
        Some(J::Bool(true)) => true,
        Some(_) => {
            return Err(format!(
                "{}: \"critical\" is true (code that breaks a rule for critical programs isn't built) or false",
                root.join(MANIFEST).display()
            ))
        }
    };
    let database = match manifest.json.get("database") {
        None => crate::dbcheck::Settings::by_default(root),
        Some(v) => crate::dbcheck::Settings::read(v, root, &root.join(MANIFEST))?,
    };
    Ok(Some(Project {
        dir: root.to_path_buf(),
        c,
        database,
        sandbox,
        hosts,
        traps,
        behaviour,
        edition: manifest.edition,
        deps,
        pkgs,
        allow_unchecked,
        proc_memory,
        proc_together,
        proc_cores,
        free_at_once,
        profile,
        top,
        permissions,
        anothers: known.anothers(&owners.permissions),
        unchecked_anothers: known.anothers(&owners.unchecked),
        sized_channels,
        critical,
    }))
}

// ---------------------------------------------------------------- commands

pub fn project_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    cwd.ancestors()
        .find(|d| d.join(MANIFEST).is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!("no {MANIFEST} here or in a folder above; create one with `binx init`")
        })
}

fn write_manifest(root: &Path, m: &Manifest) -> Result<(), String> {
    let path = root.join(MANIFEST);
    crate::replace_file(&path, m.json.pretty())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn set_dep(m: &mut Manifest, alias: &str, text: &str) {
    if m.json.get("dependencies").is_none() {
        m.json.set("dependencies", J::Obj(Vec::new()));
    }
    if let J::Obj(kv) = &mut m.json {
        if let Some((_, deps)) = kv.iter_mut().find(|(k, _)| k == "dependencies") {
            deps.set(alias, J::Str(text.to_string()));
        }
    }
    match m.deps.iter_mut().find(|(a, _)| a == alias) {
        Some(d) => d.1 = text.to_string(),
        None => m.deps.push((alias.to_string(), text.to_string())),
    }
}

/// `binx init [name]`: a binx.json for the current folder.
pub fn init(args: &[String]) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    if cwd.join(MANIFEST).exists() {
        return Err(format!("{MANIFEST} already exists here"));
    }
    let name = match args.first() {
        Some(n) => n.clone(),
        None => {
            let base = cwd
                .file_name()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let n: String = base
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            if n.starts_with(|c: char| c.is_ascii_lowercase()) {
                n
            } else {
                format!("app_{n}")
            }
        }
    };
    if !is_ident(&name) {
        return Err(format!(
            "`{name}` can't be a package name: use lowercase letters, digits and _"
        ));
    }
    fs::write(cwd.join(MANIFEST), new_manifest(&name)).map_err(|e| e.to_string())?;
    println!("created {MANIFEST} for `{name}`");
    println!(
        "  \"profile\": \"safe\" keeps every check on; \"go\", \"rust\" and \"c\" turn off the checks those languages skip (see the settings page of the docs)"
    );
    Ok(())
}

/// The binx.json of a new project (`binx init`, `binx new`).
pub fn new_manifest(name: &str) -> String {
    let json = J::Obj(vec![
        ("name".into(), J::Str(name.to_string())),
        ("edition".into(), J::Str(edition::LATEST.into())),
        (
            "binx".into(),
            J::Str(format!(
                ">= {}",
                show_version({
                    let v = this_version();
                    [v[0], v[1], 0]
                })
            )),
        ),
        ("dependencies".into(), J::Obj(Vec::new())),
        (
            "build".into(),
            J::Obj(vec![("profile".into(), J::Str("safe".into()))]),
        ),
    ]);
    json.pretty()
}

/// A name for a package being added, that nothing of this project has yet: `payments`, else
/// `rui_payments`, and so on (`names_for`).
fn free_name(
    root: &Path,
    m: &Manifest,
    name: &str,
    src: &Source,
    held: &HashMap<&str, &str>,
) -> Result<String, String> {
    let (_, chosen) = resolve(root, Mode::Locked)?;
    let key = src.key();
    // (One that another package brought is the same package, and keeps its name.)
    let others: HashSet<String> = labels(m, &chosen, root)?
        .into_iter()
        .filter(|(k, _)| *k != key)
        .map(|(_, n)| n)
        .collect();
    let dir = match src {
        Source::Path(p) => p.clone(),
        Source::Git { .. } => PathBuf::new(),
    };
    let names = names_for(name, &key, &dir, root);
    let free = |n: &String| {
        !held.contains_key(n.as_str())
            && !others.contains(n)
            && !is_std(n)
            && !root.join(format!("{n}.bx")).is_file()
    };
    Ok(names
        .iter()
        .find(|n| free(n))
        .unwrap_or(&names[names.len() - 1])
        .clone())
}

/// `binx add <source>[@version] [--as name]`.
pub fn add(args: &[String]) -> Result<(), String> {
    let root = project_root()?;
    let mut alias = None;
    let mut spec_text_in = None;
    let mut exact = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--exact" => exact = true,
            "--as" => alias = Some(it.next().ok_or("--as needs a name")?.clone()),
            _ if spec_text_in.is_none() => spec_text_in = Some(a.clone()),
            _ => crate::mistyped(format!("unexpected `{a}`")),
        }
    }
    let text = spec_text_in.ok_or(
        "usage: binx add <repository>[@version] [--as name]   e.g. binx add github.com/acme/money",
    )?;
    let spec = parse_spec(&text, &std::env::current_dir().map_err(|e| e.to_string())?)?;
    if let Source::Git { key, .. } = &spec.src {
        let project = read_manifest(&root)?;
        let mine: Vec<String> = project
            .deps
            .iter()
            .filter_map(|(_, s)| Some(parse_spec(s, &root).ok()?.src.key().to_lowercase()))
            .collect();
        match trust::lookalike(key, &mine) {
            trust::Name::Lookalike(known) if !exact => {
                return Err(format!(
                    "{key} looks like {known}, but isn't it: bad packages take names like that. If it's the one you want, say so: binx add --exact {text}"
                ))
            }
            trust::Name::Other(known) => {
                println!("note: this isn't BinX's own package, {known}")
            }
            _ => {}
        }
    }
    // Without a version: the newest one that has been out for some days.
    let req = match (&spec.src, spec.req) {
        (Source::Git { key, url }, None) => {
            let all = tags(url)?;
            let mut ages = trust::Ages::load(&read_manifest(&root)?.json)?;
            let young = |(_, t, c): &&(Ver, String, String)| ages.waits_by_index(key, t, c);
            let pick = all.iter().rev().find(|v| young(v).is_none());
            if let (Some(newest), Some(p)) = (all.last(), pick) {
                if let Some(day) = young(&newest) {
                    println!(
                        "{key} {} is out since {day}, and a new version waits some days, so a hijacked one is found out first: using {}. To have it now: binx add {text}@{}",
                        newest.1,
                        p.1,
                        newest.0.show()
                    );
                }
            }
            let pick = pick.or(all.last()).cloned();
            ages.saw(key, all.iter().map(|(_, t, c)| (t.as_str(), c.as_str())));
            ages.save();
            match pick {
                Some((v, _, _)) => Some(Req::Min(v)),
                None => {
                    let branch = default_branch(url).unwrap_or_else(|| "main".into());
                    return Err(format!(
                        "{key} has no version tags (like v1.0.0) yet; its author can tag one (`git tag v0.1.0 && git push --tags`), or add a branch or commit: binx add {text}@{branch}"
                    ));
                }
            }
        }
        (_, r) => r,
    };
    // Its name, from its own binx.json.
    let name = match &spec.src {
        Source::Path(p) => read_manifest(p)?.name,
        Source::Git { key, url } => {
            let (version, commit) = choose(key, url, req.as_ref().expect("set above"), None)?;
            read_manifest(&fetch(&root, None, key, url, &version, &commit, false)?.0)
                .map_err(|e| format!("package {key}: {e}"))?
                .name
        }
    };
    let mut m = read_manifest(&root)?;
    remember_first(&root);
    let key = spec.src.key();
    let direct = direct_keys(&m, &root)?;
    let held: HashMap<&str, &str> = direct
        .iter()
        .map(|(a, k)| (a.as_str(), k.as_str()))
        .collect();
    let alias = match alias {
        Some(a) => {
            if let Some(other) = held.get(a.as_str()).filter(|k| **k != key) {
                return Err(format!(
                    "`{a}` is {} in {MANIFEST} already: choose another name for {text}, or take that one out first (`binx remove {a}`)",
                    other.trim_start_matches("path:")
                ));
            }
            a
        }
        // Another version of one that's there already: under the name it has.
        None => match direct.iter().find(|(_, k)| *k == key) {
            Some((a, _)) => a.clone(),
            None => free_name(&root, &m, &name, &spec.src, &held)?,
        },
    };
    if !is_ident(&alias) {
        return Err(format!("`{alias}` can't be imported: use a lowercase name"));
    }
    let shown = match &req {
        Some(r) => spec_text(&spec.src, r, &root),
        None => match &spec.src {
            Source::Path(p) => relative(p, &root),
            Source::Git { .. } => unreachable!("git sources have a version"),
        },
    };
    let before = m.json.clone();
    set_dep(&mut m, &alias, &shown);
    write_manifest(&root, &m)?;
    let done = resolve(&root, Mode::Locked).and_then(|_| {
        let new = missing(&root, &m, Some(&alias))?;
        grant(&root, &mut m, &new)
    });
    match done {
        Ok(false) => {
            m.json = before;
            write_manifest(&root, &m)?;
            resolve(&root, Mode::Locked)?;
            Err(format!("{shown} wasn't added"))
        }
        Ok(true) => {
            let how = if alias == name {
                String::new()
            } else {
                format!(" as `{alias}`")
            };
            println!("added {shown}{how}: use it with `import {alias}`");
            if let Some(other) = direct.iter().find(|(a, k)| *a == name && *k != key) {
                println!(
                    "(`{name}` is {} here. Another name: binx remove {alias}, then binx add {text} --as your_name)",
                    other.1.trim_start_matches("path:")
                );
            }
            Ok(())
        }
        Err(e) => {
            // Leave binx.json as it was.
            m.json = before;
            let _ = write_manifest(&root, &m);
            Err(e)
        }
    }
}

/// `binx remove <name>`.
pub fn remove(args: &[String]) -> Result<(), String> {
    let root = project_root()?;
    let alias = args
        .first()
        .unwrap_or_else(|| crate::mistyped("usage: binx remove <name>"));
    let mut m = read_manifest(&root)?;
    let removed = match &mut m.json {
        J::Obj(kv) => kv
            .iter_mut()
            .find(|(k, _)| k == "dependencies")
            .is_some_and(|(_, d)| d.remove(alias)),
        _ => false,
    };
    if !removed {
        return Err(format!("`{alias}` isn't a dependency in {MANIFEST}"));
    }
    write_manifest(&root, &m)?;
    let (_, left) = resolve(&root, Mode::Locked)?;
    // What packages that are gone could use goes too: a later package with
    // the same name must ask again.
    let names = labels(&read_manifest(&root)?, &left, &root)?;
    if tidy(&root, &mut m, &names, &left) {
        write_manifest(&root, &m)?;
        remember_first(&root);
    }
    println!("removed `{alias}`");
    Ok(())
}

/// `binx update [name]`: the newest version of each dependency (or of one)
/// with the same major version, then everything they need.
pub fn update(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.iter().find(|a| a.starts_with('-')) {
        crate::mistyped(format!(
            "`binx update` has no option `{a}`: binx update, or binx update <name>"
        ));
    }
    let root = project_root()?;
    let only = args.first();
    let mut m = read_manifest(&root)?;
    remember_first(&root);
    let old_lock = read_lock(&root)?;
    let mut ages = trust::Ages::load(&m.json)?;
    if let Some(o) = only {
        if !m.deps.iter().any(|(a, _)| a == o) {
            return Err(format!("`{o}` isn't a dependency in {MANIFEST}"));
        }
    }
    for (alias, text) in m.deps.clone() {
        if only.is_some_and(|o| *o != alias) {
            continue;
        }
        let spec = parse_spec(&text, &root)?;
        if let (Source::Git { key, url }, Some(Req::Min(min))) = (&spec.src, &spec.req) {
            if m.replace.contains_key(key) {
                continue; // taken from somewhere else
            }
            let all = tags(url)?;
            let (pick, waiting) = newest(&mut ages, key, url, min, &all);
            if let Some(w) = waiting {
                println!(
                    "{key}: {} is out since {}, and waits until {} (a new version waits, so a hijacked one is found out first). To have it now: binx add {}",
                    w.tag,
                    w.first,
                    w.until,
                    spec_text(&spec.src, &Req::Min(w.version), &root)
                );
            }
            if let Some(v) = pick {
                set_dep(&mut m, &alias, &spec_text(&spec.src, &Req::Min(v), &root));
            }
        }
    }
    ages.save();
    // If the new versions can't be used (a signer changed, a package
    // can't be downloaded), binx.json goes back as it was.
    let before = fs::read(root.join(MANIFEST)).ok();
    write_manifest(&root, &m)?;
    let named = only.and_then(|o| m.deps.iter().find(|(a, _)| a == o));
    let mode = match named {
        Some((_, text)) => Mode::FreshOnly(parse_spec(text, &root)?.src.key()),
        None => Mode::Fresh,
    };
    if let Err(e) = resolve(&root, mode) {
        if let Some(b) = before {
            let _ = fs::write(root.join(MANIFEST), b);
        }
        return Err(e);
    }
    let new_lock = read_lock(&root)?;
    let g = graph(&root)?;
    // What changed in its code, from the copies in the store.
    let show = |k: &String, o: &Locked| {
        let (Some(c), Some(Source::Git { url, .. })) = (g.chosen.get(k), g.sources.get(k)) else {
            return;
        };
        match fetch(&root, Some(o), k, url, &o.version, &o.commit, false) {
            Ok((old, _)) => {
                for line in trust::changes(&old, &c.dir) {
                    println!("  {line}");
                }
                println!("  all of it: diff -r {} {}", old.display(), c.dir.display());
            }
            Err(e) => println!("  what changed can't be shown: {e}"),
        }
    };
    let mut changed = 0;
    for (k, l) in &new_lock {
        match old_lock.get(k) {
            Some(o) if o.version == l.version && o.commit == l.commit => {}
            // A branch that moved on.
            Some(o) if o.version == l.version => {
                println!(
                    "{k}: {} {} -> {}",
                    l.version,
                    short(&o.commit),
                    short(&l.commit)
                );
                show(k, o);
                changed += 1;
            }
            Some(o) => {
                println!("{k}: {} -> {}", o.version, l.version);
                show(k, o);
                changed += 1;
            }
            None => {
                println!("{k}: new, {}", l.version);
                changed += 1;
            }
        }
    }
    if changed == 0 {
        println!("everything is up to date");
    }
    // A new version that wants more isn't given it: that's for a person to
    // decide, and the build stops until then.
    let m = read_manifest(&root)?;
    for (name, kinds) in missing(&root, &m, None)? {
        println!(
            "{name} wants to use {}, which binx.json doesn't allow: if it should, run `binx allow {name}`",
            meanings(&kinds)
        );
    }
    Ok(())
}

/// A version that waits before `binx update` takes it.
struct Waiting {
    version: Ver,
    tag: String,
    first: String,
    until: String,
}

/// The newest version of a package that an update may take, if it's newer
/// than `using`, and the newest that has to wait. One that fixes a known
/// security problem of the version in use doesn't wait.
fn newest(
    ages: &mut trust::Ages,
    key: &str,
    url: &str,
    using: &Ver,
    all: &[(Ver, String, String)],
) -> (Option<Ver>, Option<Waiting>) {
    ages.saw(key, all.iter().map(|(_, t, c)| (t.as_str(), c.as_str())));
    let mut waiting = None;
    for (v, tag, commit) in all.iter().rev() {
        if v.0 != using.0 || v <= using {
            continue;
        }
        let Some((first, until)) = ages.waits(url, key, tag, commit) else {
            return (Some(v.clone()), waiting);
        };
        if crate::audit::fixes(key, &using.show(), &v.show()) {
            println!("{key}: {tag} fixes a known security problem, so it doesn't wait");
            return (Some(v.clone()), None);
        }
        waiting.get_or_insert(Waiting {
            version: v.clone(),
            tag: tag.clone(),
            first,
            until,
        });
    }
    (None, waiting)
}

/// A package's name, and the permissions it needs.
type Wants = Vec<(String, Vec<&'static str>)>;

/// What the project's packages use that binx.json doesn't allow them: of
/// all of them, or of dependency `only` and the packages it uses. Follows
/// the imports from each package's entry module, as a build does.
fn missing(root: &Path, m: &Manifest, only: Option<&str>) -> Result<Wants, String> {
    let Some(p) = project_for(&root.join("main.bx"))? else {
        return Ok(Vec::new());
    };
    // A package's own file, named after it.
    let first = |i: usize| (i, p.pkgs[i].dir.join(format!("{}.bx", p.pkgs[i].entry)));
    let mut queue: Vec<(usize, PathBuf)> = Vec::new();
    for (alias, _) in &m.deps {
        if only.is_none_or(|o| o == alias) {
            queue.push(first(p.deps[alias]));
        }
    }
    let mut seen: BTreeSet<(usize, PathBuf)> = queue.iter().cloned().collect();
    let mut uses: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    while let Some((i, file)) = queue.pop() {
        let pkg = &p.pkgs[i];
        // A file that isn't there or isn't valid is for the build to report.
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let Some((parsed, _)) = crate::lexer::lex(&text, 0)
            .ok()
            .and_then(|t| crate::parser::parse(t, 0, &pkg.name, false).ok())
        else {
            continue;
        };
        if parsed.funcs.iter().any(|f| f.is_extern) {
            uses.entry(pkg.name.clone()).or_default().insert("c");
        }
        let here = file.parent().unwrap_or(&pkg.dir).to_path_buf();
        let mut waiting = parsed.imports;
        while let Some(import) = waiting.pop() {
            let name = import.module.clone();
            let own = !import.folders.is_empty();
            if !own && crate::stdlib::STD.iter().any(|(n, _)| *n == name) {
                if let Some(kind) = crate::permissions::of_import(&name) {
                    uses.entry(pkg.name.clone()).or_default().insert(kind);
                }
                continue;
            }
            let next = match pkg.deps.get(&name).filter(|_| !own) {
                Some(&j) => first(j),
                None => {
                    match crate::imports::find(&import, &file, &[&here, &pkg.dir], &|f| f.is_file())
                    {
                        Ok(crate::imports::Found::File(f)) => (i, f),
                        Ok(crate::imports::Found::Each(each)) => {
                            waiting.extend(each);
                            continue;
                        }
                        _ => continue,
                    }
                }
            };
            if seen.insert(next.clone()) {
                queue.push(next);
            }
        }
    }
    let allowed = p.permissions.unwrap_or_default();
    Ok(uses
        .into_iter()
        .filter_map(|(name, kinds)| {
            let has = allowed.get(&name);
            let new: Vec<&'static str> = crate::permissions::KINDS
                .iter()
                .map(|(k, _)| *k)
                .filter(|k| kinds.contains(k) && !has.is_some_and(|h| h.iter().any(|x| x == k)))
                .collect();
            (!new.is_empty()).then_some((name, new))
        })
        .collect())
}

/// "the network and files", for messages.
fn meanings(kinds: &[&str]) -> String {
    let words: Vec<&str> = kinds
        .iter()
        .map(|k| crate::permissions::meaning(k))
        .collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => words.concat(),
    }
}

/// Takes out of "permissions" what names no package of this program, and gives an allowed
/// package the name it has now, when its old one is or could be another's. Did anything change?
fn tidy(
    root: &Path,
    m: &mut Manifest,
    names: &BTreeMap<String, String>,
    chosen: &BTreeMap<String, Chosen>,
) -> bool {
    let known = Known {
        names,
        chosen,
        addresses: addresses(m, chosen, root),
        root,
    };
    let mut owners = read_owners(root);
    // What `said` should say: None when it's nobody's.
    let now = |said: &str, whose: &BTreeMap<String, String>, all: &[String]| {
        let listed = |n: &str| all.iter().any(|x| x == n);
        let k = known.meant(said, whose, &listed)?;
        let others = chosen.iter().filter(|(o, _)| *o != k);
        let shared = others
            .clone()
            .any(|(o, c)| names[o] == said || c.manifest.name == said);
        Some(match shared && !said.contains('/') {
            true => names[k].clone(),
            false => said.to_string(),
        })
    };
    let before = m.json.clone();
    if let J::Obj(kv) = &mut m.json {
        if let Some((_, J::Obj(allowed))) = kv.iter_mut().find(|(k, _)| k == "permissions") {
            let all: Vec<String> = allowed.iter().map(|(n, _)| n.clone()).collect();
            allowed.retain_mut(|(name, _)| {
                let to = now(name, &owners.permissions, &all);
                let stays = to.is_some();
                *name = to.unwrap_or_default();
                stays
            });
        }
        let build = kv.iter_mut().find(|(k, _)| k == "build");
        if let Some((_, J::Obj(build))) = build {
            let list = build.iter_mut().find(|(k, _)| k == "allow_unchecked");
            if let Some((_, J::Arr(xs))) = list {
                let all: Vec<String> = xs
                    .iter()
                    .filter_map(|x| x.str().map(str::to_string))
                    .collect();
                for x in xs {
                    if let Some(to) = x.str().and_then(|n| now(n, &owners.unchecked, &all)) {
                        *x = J::Str(to);
                    }
                }
            }
        }
    }
    let changed = m.json != before;
    if changed {
        // A name that left is nobody's; one that came is the package's called so.
        let (allowed, unchecked) = said_in(&m.json);
        for (whose, said) in [
            (&mut owners.permissions, allowed),
            (&mut owners.unchecked, unchecked),
        ] {
            whose.retain(|n, _| said.contains(&n.as_str()));
        }
        if let Ok(lock) = read_lock(root) {
            let _ = write_lock_of(root, &lock, &owners);
        }
    }
    changed
}

/// Shows what packages want and writes it in binx.json's "permissions". In
/// a terminal it asks first: false when the answer is no. Without one (a
/// script, an assistant), the command itself is the answer.
fn grant(root: &Path, m: &mut Manifest, new: &Wants) -> Result<bool, String> {
    if new.is_empty() {
        return Ok(true);
    }
    for (name, kinds) in new {
        println!("{name} wants to use {}", meanings(kinds));
    }
    use std::io::{BufRead, IsTerminal, Write};
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        print!("allow it? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            return Ok(false);
        }
    }
    if m.json.get("permissions").is_none() {
        m.json.set("permissions", J::Obj(Vec::new()));
    }
    // (A name that no package has any more could be another one's later.)
    let (_, chosen) = resolve(root, Mode::Locked)?;
    let names = labels(m, &chosen, root)?;
    tidy(root, m, &names, &chosen);
    if let J::Obj(kv) = &mut m.json {
        if let Some((_, allowed)) = kv.iter_mut().find(|(k, _)| k == "permissions") {
            for (name, kinds) in new {
                let mut list = match allowed.get(name) {
                    Some(J::Arr(old)) => old.clone(),
                    _ => Vec::new(),
                };
                list.extend(kinds.iter().map(|k| J::Str(k.to_string())));
                allowed.set(name, J::Arr(list));
            }
        }
    }
    write_manifest(root, m)?;
    // These names are these packages' from now on, whoever had them before.
    let all = addresses(m, &chosen, root);
    let mut owners = read_owners(root);
    for (name, _) in new {
        if let Some((k, _)) = names.iter().find(|(_, n)| *n == name) {
            owners.permissions.insert(name.clone(), all[k].clone());
        }
    }
    write_lock_of(root, &read_lock(root)?, &owners)?;
    println!("allowed, in {MANIFEST}'s \"permissions\"");
    Ok(true)
}

/// `binx install`: what binx.json lists is here, as binx.lock has it, and may do what it
/// needs. (Every build gets the packages too; this is for before one, and says what came.)
pub fn install(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.first() {
        crate::mistyped(format!(
            "`binx install` takes no arguments: it gets what {MANIFEST} lists. A new package: binx add {a}"
        ));
    }
    let root = project_root()?;
    let before = read_lock(&root).unwrap_or_default();
    let (mut m, chosen) = resolve(&root, Mode::Locked)?;
    let names = labels(&m, &chosen, &root)?;
    let direct = direct_keys(&m, &root)?;
    for (key, c) in &chosen {
        let (version, how) = match &c.lock {
            None => ("local folder".to_string(), ""),
            Some(l) => (
                l.version.clone(),
                match before.get(key) {
                    None => ", new",
                    Some(b) if b.commit != l.commit => ", changed",
                    _ => "",
                },
            ),
        };
        let whose = if direct.iter().any(|(_, k)| k == key) {
            ""
        } else {
            ", for another package"
        };
        let address = key.trim_start_matches("path:");
        println!("{} {version} ({address}{whose}{how})", names[key]);
    }
    for key in before.keys().filter(|k| !chosen.contains_key(*k)) {
        println!("{key} is gone: nothing needs it");
    }
    if chosen.is_empty() {
        println!("no packages in {MANIFEST}: `binx add` and an address adds one");
        return Ok(());
    }
    let new = missing(&root, &m, None)?;
    use std::io::IsTerminal;
    let asks = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    // A script can't answer for you: on a build server it would let anything in.
    if !new.is_empty() && !(asks && grant(&root, &mut m, &new)?) {
        let each: Vec<String> = new
            .iter()
            .map(|(name, kinds)| format!("{name} wants to use {}", meanings(kinds)))
            .collect();
        return Err(format!(
            "{}, which {MANIFEST} doesn't allow: if it should, run `binx allow`",
            each.join("; ")
        ));
    }
    Ok(())
}

/// `binx allow [package...]`: lets packages use what their code uses today.
pub fn allow(args: &[String]) -> Result<(), String> {
    let root = project_root()?;
    let mut m = read_manifest(&root)?;
    let (_, chosen) = resolve(&root, Mode::Locked)?;
    let names = labels(&m, &chosen, &root)?;
    for a in args {
        if !names.values().any(|n| n == a) {
            return Err(format!(
                "`{a}` isn't a package of this project (`binx deps` lists them)"
            ));
        }
    }
    let mut new = missing(&root, &m, None)?;
    new.retain(|(name, _)| args.is_empty() || args.contains(name));
    if new.is_empty() {
        println!("nothing to allow: binx.json already covers what they use");
        return Ok(());
    }
    if !grant(&root, &mut m, &new)? {
        return Err("nothing was allowed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However the package is written, its keys are found: one that is missed protects nothing.
    #[test]
    fn signers_by_any_way_to_write_an_address() {
        let root = std::env::temp_dir().join(format!("binx-signers-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let policy = |written: &str| {
            let app = format!(
                r#"{{"name": "app", "dependencies": {{"money": "github.com/acme/money@1.0.0"}}, "signers": {{"{written}": ["SHA256:{}"]}}}}"#,
                "a".repeat(43)
            );
            fs::write(root.join(MANIFEST), app).unwrap();
            signing_policy(&read_manifest(&root).unwrap(), &root)
        };
        for written in [
            "github.com/acme/money",
            "https://github.com/acme/money",
            "https://github.com/acme/money.git",
            "github.com/acme/money/",
            "GitHub.com/Acme/Money",
        ] {
            let p = policy(written).unwrap();
            let keys = p.keys_of("github.com/acme/money").map(|k| k.len());
            assert_eq!(keys, Some(1), "{written}");
            assert!(p.keys_of("github.com/acme/other").is_none(), "{written}");
        }
        for written in ["money", "github.com/acme/money@1.0.0"] {
            let why = policy(written).err().unwrap();
            assert!(why.contains("write \"github.com/acme/money\""), "{why}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// A lock of BinX 0.1.0, which covers a package's code alone, is told apart from
    /// changed files, and doesn't say more than it knows.
    #[test]
    fn a_lock_that_covers_the_code_alone() {
        let root = std::env::temp_dir().join(format!("binx-old-lock-{}", std::process::id()));
        let commit = "0123456789abcdef";
        let dir = root.join(format!("vendor/github.com/acme/tax@{commit}"));
        fs::create_dir_all(dir.join("rates")).unwrap();
        fs::create_dir_all(dir.join("parts")).unwrap();
        let write = |p: PathBuf, text: &str| fs::write(p, text).unwrap();
        write(
            root.join(MANIFEST),
            r#"{"name": "app", "dependencies": {"tax": "github.com/acme/tax@1.0.0"}}"#,
        );
        write(
            dir.join(MANIFEST),
            r#"{"name": "tax", "dependencies": {"rates": "./rates"}}"#,
        );
        write(dir.join("tax.bx"), "");
        write(dir.join("parts/names.bx"), "");
        write(dir.join("rates").join(MANIFEST), r#"{"name": "rates"}"#);
        write(dir.join("rates/rates.bx"), "");
        let lock = |sha256: &str, files: Option<&str>| {
            let l = Locked {
                version: "v1.0.0".into(),
                commit: commit.into(),
                sha256: sha256.into(),
                files: files.map(str::to_string),
                signer: None,
            };
            write_lock(&root, &BTreeMap::from([("github.com/acme/tax".into(), l)])).unwrap();
            let e = resolve(&root, Mode::Locked).err().unwrap_or_default();
            let now = read_lock(&root).map(|l| l["github.com/acme/tax"].clone());
            (e, now)
        };
        let code = code_checksum("tax", &dir).unwrap();
        let all = checksum("tax", &dir).unwrap();
        let none = "0".repeat(64);
        // Both, and 0.1.0's alone (a copy in vendor/ can't be downloaded again).
        for files in [Some(all.as_str()), None] {
            let (e, now) = lock(&code, files);
            assert_eq!(e, "");
            assert_eq!(now.unwrap().files.as_deref(), files);
        }
        for (sha256, files) in [(&none, None), (&code, Some(none.as_str())), (&all, None)] {
            let (e, _) = lock(sha256, files);
            assert!(e.contains("don't match binx.lock"), "{e}");
        }
        // A sum that isn't one isn't taken for a lock of 0.1.0.
        for odd in ["", "x", &all[1..]] {
            let (e, _) = lock(&code, Some(odd));
            assert!(e.contains("incomplete or damaged"), "{odd}: {e}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn specs_and_versions() {
        let base = Path::new("/");
        let s = parse_spec("github.com/acme/money@1.2", base).unwrap();
        assert_eq!(
            s.src,
            Source::Git {
                key: "github.com/acme/money".into(),
                url: "https://github.com/acme/money".into()
            }
        );
        assert_eq!(s.req, Some(Req::Min(Ver(1, 2, 0))));
        let s = parse_spec("https://gitlab.com/a/b.git@main", base).unwrap();
        assert_eq!(s.src.key(), "gitlab.com/a/b");
        assert_eq!(s.req, Some(Req::Exact("main".into())));
        assert!(parse_spec("git@github.com:a/b", base).is_err());
        assert!(parse_spec("money", base).is_err());
        assert_eq!(Ver::parse("v2.10.3"), Some(Ver(2, 10, 3)));
        assert_eq!(Ver::parse("main"), None);
        assert!(Ver(1, 10, 0) > Ver(1, 9, 9));
        let need = |by: &str, req: Req| Need { req, by: by.into() };
        let min = |a, b, c| Req::Min(Ver(a, b, c));
        let main = || Req::Exact("main".into());
        let (mine, theirs) = ("binx.json", "package mail");
        let both = |a: &Need, b: &Need| merge("x", a, b).map(|n| n.req);
        let (old, new) = (need(mine, min(1, 2, 0)), need(theirs, min(1, 4, 1)));
        assert_eq!(both(&old, &new), Ok(min(1, 4, 1)));
        assert_eq!(both(&new, &old), Ok(min(1, 4, 1)));
        assert_eq!(both(&need(mine, main()), &need(theirs, main())), Ok(main()));
        for (a, b, want) in [
            (
                need(mine, min(1, 0, 0)),
                need(theirs, min(2, 0, 0)),
                "x: binx.json asks for 1.0.0 or newer, and package mail asks for 2.0.0 or newer, but two major versions can't be mixed in one program. To fix it, ask for the same in binx.json: \"x@2.0.0\"",
            ),
            (
                need(theirs, min(0, 1, 0)),
                need(mine, main()),
                "x: package mail asks for 0.1.0 or newer, and binx.json asks for `main`, but one program has one version of a package. To fix it, ask for the same in binx.json: \"x@0.1.0\"",
            ),
            (
                need(mine, min(0, 1, 0)),
                need(theirs, main()),
                "ask for the same in binx.json: \"x@main\"",
            ),
            (
                need("package shop", min(1, 0, 0)),
                need(theirs, main()),
                "To fix it, their authors must agree on one, or binx.json says which with \"replace\": {\"x\": \"../a-copy-of-it\"}",
            ),
            (
                need(mine, min(1, 0, 0)),
                need(mine, main()),
                "To fix it, keep one of the two in binx.json",
            ),
        ] {
            let e = both(&a, &b).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }
}

// ---------------------------------------------------------- the shared store

/// One package version in the shared store.
struct Stored {
    key: String,
    version: String,
    commit: String,
    dir: PathBuf,
    bytes: u64,
    modified: std::time::SystemTime,
}

fn dir_size(d: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(d) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map_or(0, |m| m.len()),
            Err(_) => 0,
        })
        .sum()
}

/// Every complete package folder under `dir` (the store's layout: the
/// key as folders, then `name@commit`).
fn find_stored(base: &Path, dir: &Path, out: &mut Vec<Stored>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        if p.join(".binx-complete").is_file() {
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            let (key, commit) = rel.rsplit_once('@').unwrap_or((&rel, ""));
            let info = fs::read_to_string(p.join(".binx-info")).unwrap_or_default();
            let version = info.lines().nth(1).unwrap_or("").to_string();
            out.push(Stored {
                key: key.to_string(),
                version,
                commit: commit.to_string(),
                bytes: dir_size(&p),
                modified: e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH),
                dir: p,
            });
        } else {
            find_stored(base, &p, out);
        }
    }
}

fn stored() -> Vec<Stored> {
    let base = home().join("packages");
    let mut v = Vec::new();
    find_stored(&base, &base, &mut v);
    v.sort_by(|a, b| (&a.key, &a.version, &a.commit).cmp(&(&b.key, &b.version, &b.commit)));
    v
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

/// `2026-12-15`: a date from a file time, in UTC.
fn day(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    // Civil from days (Howard Hinnant's algorithm).
    let z = secs.div_euclid(86400) + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `binx packages [list | remove <name>[@<version>] | clean]`: the shared
/// store of downloaded packages, used by every project on this computer.
pub fn packages(args: &[String]) -> Result<(), String> {
    let store = home().join("packages");
    match args.first().map(String::as_str) {
        None | Some("list") => {
            let all = stored();
            if all.is_empty() {
                println!("no packages downloaded yet ({})", store.display());
                return Ok(());
            }
            let kw = all.iter().map(|s| s.key.len()).max().unwrap_or(0).max(7);
            let vw = all.iter().map(|s| s.version.len()).max().unwrap_or(0).max(7);
            println!("{:<kw$}  {:<vw$}  {:<12}  {:>8}  {}", "PACKAGE", "VERSION", "COMMIT", "SIZE", "DOWNLOADED");
            let mut total = 0;
            for s in &all {
                total += s.bytes;
                let v = if s.version.is_empty() { "?" } else { &s.version };
                println!(
                    "{:<kw$}  {:<vw$}  {:<12}  {:>8}  {}",
                    s.key,
                    v,
                    &s.commit[..s.commit.len().min(12)],
                    human(s.bytes),
                    day(s.modified)
                );
            }
            println!(
                "\n{} package version{}, {} in {}",
                all.len(),
                if all.len() == 1 { "" } else { "s" },
                human(total),
                store.display()
            );
            Ok(())
        }
        Some("remove") => {
            let Some(target) = args.get(1) else {
                crate::mistyped("binx packages remove needs a package: `binx packages remove money` or `money@1.2.0`");
            };
            if args.len() > 2 {
                crate::mistyped(format!("unexpected `{}`: remove one package at a time", args[2]));
            }
            let (name, ver) = match target.rsplit_once('@') {
                Some((n, v)) => (n, Some(v.trim_start_matches('v'))),
                None => (target.as_str(), None),
            };
            let all = stored();
            let matches: Vec<&Stored> = all
                .iter()
                .filter(|s| s.key == name || s.key.ends_with(&format!("/{name}")))
                .filter(|s| {
                    ver.is_none_or(|v| s.version.trim_start_matches('v') == v || (v.len() >= 7 && s.commit.starts_with(v)))
                })
                .collect();
            if matches.is_empty() {
                return Err(format!(
                    "no downloaded package matches `{target}`; `binx packages` lists them"
                ));
            }
            let keys: std::collections::BTreeSet<&str> = matches.iter().map(|s| s.key.as_str()).collect();
            if keys.len() > 1 {
                return Err(format!(
                    "`{name}` matches several packages: {}; give the full name",
                    keys.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            for s in &matches {
                fs::remove_dir_all(&s.dir).map_err(|e| format!("cannot remove {}: {e}", s.dir.display()))?;
                let v = if s.version.is_empty() { &s.commit[..s.commit.len().min(12)] } else { &s.version };
                println!("removed {} {v}", s.key);
            }
            prune_empty(&store);
            println!("Projects that use it download it again on their next build, at the exact version in their binx.lock.");
            Ok(())
        }
        Some("clean") => {
            if args.len() > 1 {
                crate::mistyped(format!("unexpected `{}`: `binx packages clean` removes everything", args[1]));
            }
            let all = stored();
            let total: u64 = all.iter().map(|s| s.bytes).sum();
            if store.exists() {
                fs::remove_dir_all(&store).map_err(|e| format!("cannot remove {}: {e}", store.display()))?;
            }
            println!(
                "removed {} package version{} ({})",
                all.len(),
                if all.len() == 1 { "" } else { "s" },
                human(total)
            );
            println!("Projects download what they need again on their next build, at the exact versions in their binx.lock.");
            Ok(())
        }
        Some(other) => crate::mistyped(format!(
            "unknown `binx packages {other}`: use `binx packages` to list, `binx packages remove <name>[@<version>]`, or `binx packages clean`"
        )),
    }
}

/// Removes folders left empty under the store after a removal.
fn prune_empty(dir: &Path) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && !p.join(".binx-complete").exists() {
                prune_empty(&p);
                let _ = fs::remove_dir(&p); // only succeeds when empty
            }
        }
    }
}

/// `binx vendor`: copies the project's packages into `vendor/`, so it builds
/// with no download and no shared store (offline, or on a build server that
/// can't reach the repositories). Builds use `vendor/` when it has the
/// locked version; the checksums in binx.lock still apply.
pub fn vendor(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.first() {
        crate::mistyped(format!(
            "unexpected `{a}`: `binx vendor` takes no arguments"
        ));
    }
    let root = project_root()?;
    COPY_AGAIN.store(true, std::sync::atomic::Ordering::Relaxed);
    let (_, chosen) = resolve(&root, Mode::Locked)?;
    let vdir = root.join("vendor");
    let mut keep = std::collections::BTreeSet::new();
    let mut n = 0;
    for (key, c) in &chosen {
        let Some(l) = &c.lock else { continue }; // local folders aren't copied
        let rel = store_path(key, &l.commit)?;
        let dest = vdir.join(&rel);
        keep.insert(dest.clone());
        if dest != c.dir {
            let _ = fs::remove_dir_all(&dest);
            copy_package(&c.dir, &dest, true)?;
        }
        println!("vendor/{}  ({key} {})", rel.display(), l.version);
        n += 1;
    }
    // Versions no longer used.
    let mut old = Vec::new();
    find_vendored(&vdir, &mut old);
    for d in old.into_iter().filter(|d| !keep.contains(d)) {
        let _ = fs::remove_dir_all(&d);
    }
    prune_empty(&vdir);
    if n == 0 {
        println!("no packages from repositories to vendor");
        let _ = fs::remove_dir(&vdir);
    } else {
        println!("\n{n} package{} in vendor/. Commit the folder to build without downloading; delete it to go back to the shared store.", if n == 1 { "" } else { "s" });
    }
    Ok(())
}

fn find_vendored(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        if p.file_name()
            .is_some_and(|n| n.to_string_lossy().contains('@'))
        {
            out.push(p);
        } else {
            find_vendored(&p, out);
        }
    }
}

/// A package's files (binx.json, its .bx files, and the rest, but not the
/// store's own markers).
fn copy_package(from: &Path, to: &Path, top: bool) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    for e in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if not_the_packages(&name, top) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        if e.file_type().is_ok_and(|t| t.is_symlink()) {
            return Err(format!(
                "{} is a symbolic link, which a package can't have: it could reach files outside the package",
                src.display()
            ));
        }
        if src.is_dir() {
            copy_package(&src, &dst, false)?;
        } else {
            fs::copy(&src, &dst).map_err(|e| format!("cannot copy {}: {e}", src.display()))?;
        }
    }
    Ok(())
}

// ------------------------------------------- outdated, deps and why: the graph

/// The project's packages as a graph: who needs whom, at what version.
struct Graph {
    /// The project's name (from binx.json).
    name: String,
    /// Package key -> what was chosen.
    chosen: BTreeMap<String, Chosen>,
    /// Package key -> where it comes from.
    sources: BTreeMap<String, Source>,
    /// "" for the project, or a package key -> (import name, key, requirement as written).
    edges: BTreeMap<String, Vec<(String, String, String)>>,
}

fn graph(root: &Path) -> Result<Graph, String> {
    let (manifest, chosen) = resolve(root, Mode::Locked)?;
    let mut sources = BTreeMap::new();
    let mut edges = BTreeMap::new();
    let mut add = |from: String, m: &Manifest, base: &Path| -> Result<(), String> {
        let mut out = Vec::new();
        for (alias, text) in &m.deps {
            let spec = manifest.source(text, base, root)?;
            let key = spec.src.key();
            let req = match &spec.req {
                Some(Req::Min(v)) => format!("{} or newer", v.show()),
                Some(Req::Exact(r)) => r.clone(),
                None => "its folder".into(),
            };
            sources.insert(key.clone(), spec.src);
            out.push((alias.clone(), key, req));
        }
        edges.insert(from, out);
        Ok(())
    };
    add(String::new(), &manifest, root)?;
    for (key, c) in &chosen {
        add(key.clone(), &c.manifest, &c.dir)?;
    }
    Ok(Graph {
        name: manifest.name.clone(),
        chosen,
        sources,
        edges,
    })
}

impl Graph {
    /// "v1.2.0", "main (3f2a9c1)", or "local folder".
    fn version(&self, key: &str) -> String {
        match self.chosen.get(key).and_then(|c| c.lock.as_ref()) {
            Some(l) if Ver::parse(&l.version).is_some() => l.version.clone(),
            Some(l) => format!("{} ({})", l.version, &l.commit[..l.commit.len().min(7)]),
            None => "local folder".into(),
        }
    }

    /// Every path from the project to `key`, as import names.
    fn paths_to(&self, key: &str) -> Vec<Vec<(String, String)>> {
        let mut out = Vec::new();
        let mut stack: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
        while let Some((at, path)) = stack.pop() {
            for (alias, to, req) in self.edges.get(&at).into_iter().flatten() {
                if path.iter().any(|(_, k)| k == to) {
                    continue; // a cycle: already on this path
                }
                let mut p = path.clone();
                p.push((format!("{alias}|{req}"), to.clone()));
                if to == key {
                    out.push(p);
                } else if out.len() < 50 {
                    stack.push((to.clone(), p));
                }
            }
        }
        out.sort();
        out
    }
}

/// `binx deps`: the project's packages as a tree.
/// `binx verify`: who signed each package's version, checked again
/// against the project's rules.
pub fn verify(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.first() {
        crate::mistyped(format!("binx verify: unknown option `{a}` (it takes none)"));
    }
    let root = project_root()?;
    let (manifest, chosen) = resolve(&root, Mode::Locked)?;
    let policy = signing_policy(&manifest, &root)?;
    let rule = match policy.rule {
        crate::signing::Rule::Checked => "checked: a signer, once seen, can't change",
        crate::signing::Rule::Required => "required: every package must be signed",
        crate::signing::Rule::Pinned => {
            "pinned: every package must be signed by a key listed in binx.json"
        }
    };
    println!("signatures: {rule}");
    let mut any = false;
    for (key, c) in &chosen {
        let Some(l) = &c.lock else { continue };
        any = true;
        let how = match &l.signer {
            Some(fp) if policy.keys_of(key).is_some_and(|s| s.contains(fp)) => {
                format!("signed by {fp} (a signer binx.json lists)")
            }
            Some(fp) => format!("signed by {fp} (recorded in binx.lock)"),
            None => "not signed".to_string(),
        };
        println!("  {key} {}: {how}", l.version);
    }
    if !any {
        println!("  (no downloaded packages)");
    }
    Ok(())
}

pub fn deps(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.iter().find(|a| *a != "--tree") {
        crate::mistyped(format!(
            "binx deps: unknown option `{a}` (try: binx deps, binx why <package>)"
        ));
    }
    let root = project_root()?;
    let g = graph(&root)?;
    println!("{}", g.name);
    if g.edges.get("").is_none_or(|e| e.is_empty()) {
        println!("(no packages)");
        return Ok(());
    }
    let mut shown = HashSet::new();
    fn walk(g: &Graph, at: &str, prefix: &str, shown: &mut HashSet<String>, depth: usize) {
        let kids = g.edges.get(at).cloned().unwrap_or_default();
        for (i, (alias, key, _)) in kids.iter().enumerate() {
            let last = i + 1 == kids.len();
            let has_kids = g.edges.get(key).is_some_and(|e| !e.is_empty());
            let again = has_kids && !shown.insert(key.clone());
            println!(
                "{prefix}{} {alias} {} ({key}){}",
                if last { "└──" } else { "├──" },
                g.version(key),
                if again {
                    ", its packages are shown above"
                } else {
                    ""
                }
            );
            if has_kids && !again && depth < 32 {
                let next = format!("{prefix}{}", if last { "    " } else { "│   " });
                walk(g, key, &next, shown, depth + 1);
            }
        }
    }
    walk(&g, "", "", &mut shown, 0);
    Ok(())
}

/// `binx why <package>`: every chain of packages that brings it in.
pub fn why(args: &[String]) -> Result<(), String> {
    let [wanted] = args else {
        crate::mistyped("usage: binx why <package> (its import name, like money, or its address, like github.com/acme/money)");
    };
    let root = project_root()?;
    let g = graph(&root)?;
    let wanted_key = wanted.trim_end_matches('/');
    let mut keys: Vec<&String> = g
        .sources
        .keys()
        .filter(|k| {
            *k == wanted_key
                || g.edges
                    .values()
                    .flatten()
                    .any(|(a, kk, _)| a == wanted && kk == *k)
                || g.chosen.get(*k).is_some_and(|c| c.manifest.name == *wanted)
        })
        .collect();
    keys.dedup();
    if keys.is_empty() {
        let mut names: Vec<String> = g
            .edges
            .values()
            .flatten()
            .map(|(a, _, _)| a.clone())
            .collect();
        names.sort();
        names.dedup();
        return Err(format!(
            "`{wanted}` isn't one of this project's packages{}",
            if names.is_empty() {
                " (it has none)".to_string()
            } else {
                format!(" (they are: {})", names.join(", "))
            }
        ));
    }
    for key in keys {
        println!("{key} {} is used because:", g.version(key));
        for path in g.paths_to(key) {
            let mut line = g.name.clone();
            for (i, (label, _)) in path.iter().enumerate() {
                let (alias, req) = label.split_once('|').unwrap_or((label, ""));
                if i + 1 == path.len() {
                    line.push_str(&format!(" → {alias} (wants {req})"));
                } else {
                    line.push_str(&format!(" → {alias}"));
                }
            }
            println!("  {line}");
        }
    }
    Ok(())
}

/// One of the project's packages from git, as binx.lock has it.
pub struct LockedPkg {
    /// Where it comes from: `github.com/acme/money`.
    pub key: String,
    /// The name the project imports it by; none when it comes through
    /// another package.
    pub alias: Option<String>,
    /// `1.2.0`, or a branch's name.
    pub version: String,
    pub commit: String,
}

/// The project's packages from git (local folders have no versions).
pub fn locked(root: &Path) -> Result<Vec<LockedPkg>, String> {
    let g = graph(root)?;
    let direct: HashMap<&String, &String> = g
        .edges
        .get("")
        .into_iter()
        .flatten()
        .map(|(alias, key, _)| (key, alias))
        .collect();
    let mut out = Vec::new();
    for (key, c) in &g.chosen {
        let (Some(lock), Some(Source::Git { .. })) = (&c.lock, g.sources.get(key)) else {
            continue;
        };
        out.push(LockedPkg {
            key: key.clone(),
            alias: direct.get(key).map(|a| a.to_string()),
            version: lock.version.clone(),
            commit: lock.commit.clone(),
        });
    }
    Ok(out)
}

/// One package for `binx sbom`.
pub struct SbomPkg {
    /// Its key in the package graph (what `uses` refers to).
    pub id: String,
    /// The name it's imported by (its binx.json's).
    pub name: String,
    /// Where it comes from: `github.com/acme/money`, or a local folder.
    pub key: String,
    /// A git URL to fetch it from; none for a local folder.
    pub url: Option<String>,
    pub version: Option<String>,
    pub commit: Option<String>,
    /// SHA-256 of its files, as binx.lock records it.
    pub sha256: Option<String>,
    /// The fingerprint of the key that signed its version, if signed.
    pub signer: Option<String>,
    pub dir: PathBuf,
    /// Its binx.json's "license", if it says.
    pub license: Option<String>,
    /// The keys of the packages it uses.
    pub uses: Vec<String>,
}

/// Every package the project builds with, from binx.lock: for `binx sbom`.
/// `dir` as it's reached from `root`, like `../kit`: the same on every computer.
fn from_folder(root: &Path, dir: &Path) -> String {
    let whole = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (root, dir) = (whole(root), whole(dir));
    let (a, b): (Vec<_>, Vec<_>) = (root.components().collect(), dir.components().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = vec!["..".to_string(); a.len() - same];
    out.extend(
        b[same..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    out.join("/")
}

pub fn sbom_pkgs(root: &Path) -> Result<(String, Vec<SbomPkg>, Vec<String>), String> {
    let g = graph(root)?;
    let mut out = Vec::new();
    for (key, c) in &g.chosen {
        let url = match g.sources.get(key) {
            Some(Source::Git { url, .. }) => Some(url.clone()),
            _ => None,
        };
        let uses = g
            .edges
            .get(key)
            .into_iter()
            .flatten()
            .map(|(_, k, _)| k.clone())
            .collect();
        out.push(SbomPkg {
            id: key.clone(),
            name: c.manifest.name.clone(),
            key: if url.is_some() {
                key.clone()
            } else {
                from_folder(root, &c.dir)
            },
            url,
            version: c.lock.as_ref().map(|l| l.version.clone()),
            commit: c.lock.as_ref().map(|l| l.commit.clone()),
            sha256: c
                .lock
                .as_ref()
                .map(|l| l.files.as_ref().unwrap_or(&l.sha256).clone()),
            signer: c.lock.as_ref().and_then(|l| l.signer.clone()),
            dir: c.dir.clone(),
            license: c
                .manifest
                .json
                .get("license")
                .and_then(J::str)
                .map(str::to_string),
            uses,
        });
    }
    let direct = g
        .edges
        .get("")
        .into_iter()
        .flatten()
        .map(|(_, k, _)| k.clone())
        .collect();
    Ok((g.name, out, direct))
}

/// `binx outdated`: packages with newer versions.
pub fn outdated(args: &[String]) -> Result<(), String> {
    if let Some(a) = args.first() {
        crate::mistyped(format!("binx outdated: unknown option `{a}`"));
    }
    let root = project_root()?;
    let g = graph(&root)?;
    let mut ages = trust::Ages::load(&read_manifest(&root)?.json)?;
    let direct: HashMap<&String, &String> = g
        .edges
        .get("")
        .into_iter()
        .flatten()
        .map(|(alias, key, _)| (key, alias))
        .collect();
    // package, using, newest that binx update can pick, newest of all
    let mut rows: Vec<[String; 4]> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for (key, c) in &g.chosen {
        let (Some(lock), Some(Source::Git { url, .. })) = (&c.lock, g.sources.get(key)) else {
            continue; // a local folder: always its current files
        };
        let name = direct.get(key).map_or_else(
            || format!("{key} (via a package)"),
            |a| format!("{a} ({key})"),
        );
        match Ver::parse(&lock.version) {
            Some(using) => {
                let all = tags(url)?;
                let (_, waiting) = newest(&mut ages, key, url, &using, &all);
                let fits = all.iter().rfind(|(v, _, _)| v.0 == using.0);
                let newest = all.last();
                let fits_newer = fits.filter(|(v, _, _)| *v > using);
                let newest_newer = newest.filter(|(v, _, _)| v.0 > using.0);
                if fits_newer.is_none() && newest_newer.is_none() {
                    continue;
                }
                rows.push([
                    name,
                    lock.version.clone(),
                    match &waiting {
                        Some(w) => format!("{} (waits until {})", w.tag, w.until),
                        None => fits_newer.map_or("-".into(), |(_, t, _)| t.clone()),
                    },
                    newest_newer.map_or("-".into(), |(_, t, _)| t.clone()),
                ]);
                if let (Some((v, _, _)), Some(alias)) = (newest_newer, direct.get(key)) {
                    notes.push(format!(
                        "{alias} {} changes its major version, which can break your code: read its changes, then `binx add {}@{}`",
                        v.show(),
                        url.strip_prefix("https://").unwrap_or(url),
                        v.show()
                    ));
                }
            }
            None => {
                let now = ref_commit(url, &lock.version)?;
                if now != lock.commit {
                    rows.push([
                        name,
                        format!(
                            "{} ({})",
                            lock.version,
                            &lock.commit[..lock.commit.len().min(7)]
                        ),
                        format!("{} ({})", lock.version, &now[..now.len().min(7)]),
                        "-".into(),
                    ]);
                }
            }
        }
    }
    ages.save();
    if rows.is_empty() {
        println!("everything is up to date");
        return Ok(());
    }
    let head = [
        "package",
        "using",
        "newer, same major",
        "newer major version",
    ];
    let w: Vec<usize> = (0..4)
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |r: [&str; 4]| {
        let mut s = String::new();
        for i in 0..4 {
            s.push_str(&format!("{:<width$}  ", r[i], width = w[i]));
        }
        println!("{}", s.trim_end());
    };
    line(head);
    for r in &rows {
        line([&r[0], &r[1], &r[2], &r[3]]);
    }
    println!();
    if rows
        .iter()
        .any(|r| r[2] != "-" && !r[0].ends_with("(via a package)"))
    {
        println!("`binx update` moves your packages to the \"same major\" versions: nothing should break.");
    }
    if rows.iter().any(|r| r[0].ends_with("(via a package)")) {
        println!("A package marked \"via a package\" stays at the version the package that needs it asks for (`binx why` shows which); to use a newer one, add it yourself: `binx add <address>@<version>`.");
    }
    for n in notes {
        println!("{n}");
    }
    Ok(())
}

/// binx.json's `"traps"`.
#[derive(Clone, Debug, PartialEq)]
pub struct Traps {
    pub env: Vec<String>,
    pub files: Vec<String>,
    /// Stop the program, instead of only warning.
    pub stop: bool,
    /// Seconds between two warnings about the same trap.
    pub every: i64,
}

/// runtime/traps.c holds this many.
const MAX_TRAPS: usize = 64;

impl Traps {
    /// What the runtime reads (runtime/traps.c, bx_opt_traps).
    pub fn encode(&self) -> String {
        let then = if self.stop { "stop" } else { "warn" };
        let mut s = format!("then {then}\nevery {}\n", self.every);
        for e in &self.env {
            s.push_str(&format!("env {e}\n"));
        }
        for f in &self.files {
            s.push_str(&format!("file {f}\n"));
        }
        s
    }
}

/// `"traps": {"env": ["OLD_ADMIN_KEY"], "files": ["config/passwords.txt"],
/// "then": "stop", "every": 60}`.
pub fn traps(v: &J, file: &Path) -> Result<Traps, String> {
    let bad = |why: String| format!("{}: \"traps\" {why}", file.display());
    let J::Obj(fields) = v else {
        return Err(bad("is an object, like {\"env\": [\"OLD_ADMIN_KEY\"], \"files\": [\"config/passwords.txt\"]}".into()));
    };
    let names = |k: &str, v: &J| -> Result<Vec<String>, String> {
        let want = || {
            bad(format!(
                "needs a list of names in \"{k}\", each on one line and not empty"
            ))
        };
        let J::Arr(xs) = v else { return Err(want()) };
        xs.iter()
            .map(|x| match x.str() {
                Some(s) if !s.is_empty() && !s.contains(['\n', '\0']) => Ok(s.to_string()),
                _ => Err(want()),
            })
            .collect()
    };
    let mut t = Traps {
        env: Vec::new(),
        files: Vec::new(),
        stop: false,
        every: 60,
    };
    for (k, v) in fields {
        match k.as_str() {
            "env" => t.env = names(k, v)?,
            "files" => t.files = names(k, v)?,
            "then" => {
                t.stop = match v.str() {
                    Some("warn") => false,
                    Some("stop") => true,
                    _ => return Err(bad("\"then\" is \"warn\" (the default) or \"stop\"".into())),
                }
            }
            "every" => {
                t.every = match v {
                    J::Num(n) => n.to_string().parse::<i64>().ok(),
                    _ => None,
                }
                .filter(|n| (0..=86_400).contains(n))
                .ok_or_else(|| {
                    bad("\"every\" is the seconds between two warnings about the same trap, from 0 to 86400".into())
                })?
            }
            _ => {
                return Err(bad(format!(
                    "doesn't know \"{k}\" (it has \"env\", \"files\", \"then\" and \"every\")"
                )))
            }
        }
    }
    if t.env.len() + t.files.len() > MAX_TRAPS {
        return Err(bad(format!("can list up to {MAX_TRAPS}")));
    }
    Ok(t)
}

/// One entry of binx.json's `"strict_network"`: `api.stripe.com`,
/// `*.example.com:443`, `https://api.example.com/v1/*`.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    /// As binx.json says it.
    pub written: String,
    /// `http`, `https`, `any`, or `unix` (a Unix socket: only its path counts).
    scheme: &'static str,
    host: String,
    /// 0: any.
    port: u16,
    /// Empty: any.
    path: String,
}

/// What the runtime reads (runtime/hosts.c, bx_opt_hosts).
pub fn encode_hosts(hosts: &[Host]) -> String {
    let mut s = String::from("strict\n");
    for h in hosts {
        let path = if h.path.is_empty() { "-" } else { &h.path };
        s.push_str(&format!("{} {} {} {path}\n", h.scheme, h.host, h.port));
    }
    s
}

/// `"strict_network": ["https://api.stripe.com", "*.example.com"]`; `true`
/// is an empty list (no server at all).
pub fn strict_network(v: &J, file: &Path) -> Result<Vec<Host>, String> {
    let bad = |why: &str| format!("{}: \"strict_network\" {why}", file.display());
    let list = match v {
        J::Bool(true) => return Ok(Vec::new()),
        J::Arr(xs) => xs,
        _ => {
            return Err(bad(
                "lists the servers the program may connect to, like [\"https://api.stripe.com\", \"*.example.com\"]",
            ))
        }
    };
    list.iter()
        .map(|x| {
            let text = x.str().ok_or_else(|| {
                bad("lists addresses, each a text like \"https://api.stripe.com\"")
            })?;
            host_entry(text).map_err(|why| bad(&format!("can't use \"{text}\": {why}")))
        })
        .collect()
}

fn host_entry(text: &str) -> Result<Host, String> {
    if text.is_empty() || !text.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return Err("an address has no spaces or accents (write a name like münchen.de as xn--mnchen-3ya.de)".into());
    }
    // unix:/run/shop.sock, as nginx writes it.
    // (`unix:443` is a computer called unix.)
    if let Some(path) = text.strip_prefix("unix:").filter(|p| p.contains('/')) {
        if !path.starts_with('/') || path.ends_with('/') || path.contains("..") {
            return Err(
                "a Unix socket is written with its whole path, like unix:/run/shop.sock".into(),
            );
        }
        return Ok(Host {
            written: text.to_string(),
            scheme: "unix",
            host: "-".into(),
            port: 0,
            path: path.to_string(),
        });
    }
    let (scheme, rest) = match text.split_once("://") {
        None => ("any", text),
        Some(("http", r)) => ("http", r),
        Some(("https", r)) => ("https", r),
        Some((s, _)) => {
            return Err(format!(
                "`{s}://` isn't http:// or https://; for another kind of server, write its name and port, like db.example.com:5432"
            ))
        }
    };
    let (place, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if !path.is_empty() && scheme == "any" {
        return Err("a path needs http:// or https:// in front".into());
    }
    if rest.contains(['?', '#', '@']) {
        return Err("leave out what follows `?` or `#`, and any user name: only the server and the path are compared".into());
    }
    // [::1]:8080, host:8080, host
    let (host, port) = if let Some(r) = place.strip_prefix('[') {
        let (h, after) = r.split_once(']').ok_or("the `[` isn't closed")?;
        if !after.is_empty() && !after.starts_with(':') {
            return Err(format!(
                "after the `]` comes a `:` and the port, as in [::1]:8080, not `{after}`"
            ));
        }
        (h, after.strip_prefix(':'))
    } else {
        match place.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (place, None),
        }
    };
    if host.is_empty() {
        return Err("it has no server name".into());
    }
    let port = match port {
        None => match scheme {
            "http" => 80,
            "https" => 443,
            _ => 0,
        },
        Some("*") => 0,
        Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| {
            format!("`{p}` isn't a port: a number from 1 to 65535, or `*` for any")
        })?,
    };
    Ok(Host {
        written: text.to_string(),
        scheme,
        host: host.to_lowercase(),
        port,
        // `https://example.com/` is the whole site, as people write it.
        path: if path == "/" {
            String::new()
        } else {
            path.to_string()
        },
    })
}

/// binx.json's `"sandbox"`: what the operating system lets the program do.
#[derive(Clone, Debug, PartialEq)]
pub struct Sandbox {
    /// May it use the network?
    pub network: bool,
    /// Folders (or files) it may read, relative to where it runs.
    pub read: Vec<String>,
    /// Folders (or files) it may read and write.
    pub write: Vec<String>,
    /// It has a folder of its own for temporary files (fs.temp_dir).
    pub temp: bool,
    /// Where the system can't enforce it: start anyway, with a warning
    /// (`"unsupported": "warn"`), instead of refusing (the default).
    pub warn: bool,
}

impl Sandbox {
    /// What the runtime reads (runtime/sandbox.c, bx_opt_sandbox).
    pub fn encode(&self) -> String {
        let mut s = format!(
            "net {}\nmiss {}\n",
            self.network as u8,
            if self.warn { "warn" } else { "refuse" }
        );
        if self.temp {
            s += "temp\n";
        }
        for p in &self.read {
            s += &format!("r {p}\n");
        }
        for p in &self.write {
            s += &format!("w {p}\n");
        }
        s
    }
}

/// `"sandbox": true` (nothing: no network, no files), `false` (none), or
/// `{"network": true, "read": ["config"], "write": ["data"], "unsupported": "warn"}`.
pub fn sandbox(v: &J, file: &Path) -> Result<Option<Sandbox>, String> {
    let shape = format!(
        "{}: \"sandbox\" is true, false, or like {{\"network\": true, \"read\": [\"config\"], \"write\": [\"data\"]}}",
        file.display()
    );
    let mut sb = Sandbox {
        network: false,
        read: Vec::new(),
        write: Vec::new(),
        temp: false,
        warn: false,
    };
    let kv = match v {
        J::Bool(false) => return Ok(None),
        J::Bool(true) => return Ok(Some(sb)),
        J::Obj(kv) => kv,
        _ => return Err(shape),
    };
    for (k, v) in kv {
        match (k.as_str(), v) {
            ("network", J::Bool(b)) => sb.network = *b,
            ("network", _) => {
                return Err(format!("{}: \"sandbox\": \"network\" is true or false", file.display()))
            }
            ("temp", J::Bool(b)) => sb.temp = *b,
            ("temp", _) => {
                return Err(format!("{}: \"sandbox\": \"temp\" is true or false", file.display()))
            }
            ("read" | "write", J::Arr(items)) => {
                for item in items {
                    let p = match item.str() {
                        Some(p) if !p.trim().is_empty() && !p.contains('\n') && !p.contains('\0') => p.trim().to_string(),
                        _ => {
                            return Err(format!(
                                "{}: \"sandbox\": \"{k}\" lists folders, like [\"data\", \"/var/log/app\"]",
                                file.display()
                            ))
                        }
                    };
                    if k == "read" { sb.read.push(p) } else { sb.write.push(p) }
                }
            }
            ("read" | "write", _) => {
                return Err(format!(
                    "{}: \"sandbox\": \"{k}\" lists folders, like [\"data\", \"/var/log/app\"]",
                    file.display()
                ))
            }
            ("unsupported", J::Str(s)) if s == "refuse" || s == "warn" => sb.warn = s == "warn",
            ("unsupported", _) => {
                return Err(format!(
                    "{}: \"sandbox\": \"unsupported\" is \"refuse\" (the default: a system that can't enforce the sandbox doesn't run the program) or \"warn\"",
                    file.display()
                ))
            }
            _ => {
                return Err(format!(
                    "{}: \"sandbox\" doesn't know \"{k}\" (it has \"network\", \"read\", \"write\", \"temp\" and \"unsupported\")",
                    file.display()
                ))
            }
        }
    }
    if sb.read.len() + sb.write.len() > 48 {
        return Err(format!(
            "{}: \"sandbox\" lists more than 48 folders: list their parent instead",
            file.display()
        ));
    }
    Ok(Some(sb))
}

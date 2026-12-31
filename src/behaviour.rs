//! What a program does outside itself, for runtime/acts.c: which package may
//! reach what while the program runs, and `binx.behaviour`, the list of what
//! it's known to do. `binx test --record` writes that file from what the
//! tests do; you read it, commit it, and a built program warns about
//! anything it doesn't list.

use std::collections::BTreeMap;
use std::path::Path;

use crate::jsonv::{self, J};
use crate::permissions;

pub const FILE: &str = "binx.behaviour";

/// The kinds of action, in the order of ACT_* in runtime/bx.h.
const KINDS: &[&str] = &["connect", "listen", "read", "write", "env", "run"];

/// More files than this in one folder are written as `folder/*`.
const MANY: usize = 8;

/// One thing somebody does: (package, or "" for your code; kind; what).
pub type Act = (String, String, String);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Behaviour {
    pub acts: Vec<Act>,
}

/// binx.json's `"behaviour"`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Off,
    Warn,
    Refuse,
}

pub fn mode(json: &J, file: &Path) -> Result<Mode, String> {
    match json.get("behaviour") {
        None => Ok(Mode::Warn),
        Some(v) => match v.str() {
            Some("warn") => Ok(Mode::Warn),
            Some("refuse") => Ok(Mode::Refuse),
            Some("off") => Ok(Mode::Off),
            _ => Err(format!(
                "{}: \"behaviour\" is \"warn\" (the default), \"refuse\" or \"off\": what happens when the program does something {FILE} doesn't list",
                file.display()
            )),
        },
    }
}

/// `binx.behaviour` in the project's folder, if there is one.
pub fn read(root: &Path) -> Result<Option<Behaviour>, String> {
    let file = root.join(FILE);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    let json = jsonv::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    parse(&json)
        .map(Some)
        .map_err(|e| format!("{}: {e}", file.display()))
}

fn parse(json: &J) -> Result<Behaviour, String> {
    let shape = "it looks like {\"app\": {\"connect\": [\"db.example.com:5432\"]}, \"packages\": {\"postgres\": {...}}}";
    let top = json.obj().ok_or_else(|| shape.to_string())?;
    let mut acts = Vec::new();
    for (k, v) in top {
        match k.as_str() {
            "app" => one("", v, &mut acts)?,
            "packages" => {
                for (name, v) in v.obj().ok_or_else(|| shape.to_string())? {
                    one(name, v, &mut acts)?;
                }
            }
            _ => return Err(format!("it doesn't know \"{k}\"; {shape}")),
        }
    }
    Ok(Behaviour { acts })
}

fn one(who: &str, v: &J, acts: &mut Vec<Act>) -> Result<(), String> {
    let name = if who.is_empty() { "app" } else { who };
    let kinds = v
        .obj()
        .ok_or_else(|| format!("\"{name}\" needs an object, like {{\"read\": [\"config/*\"]}}"))?;
    for (kind, list) in kinds {
        if !KINDS.contains(&kind.as_str()) {
            return Err(format!(
                "\"{name}\" doesn't know \"{kind}\" (it has {})",
                KINDS
                    .iter()
                    .map(|k| format!("\"{k}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let bad = || format!("\"{name}\": \"{kind}\" needs a list of texts");
        let J::Arr(items) = list else {
            return Err(bad());
        };
        for i in items {
            let s = i.str().ok_or_else(bad)?;
            if s.is_empty() || s.contains('\n') {
                return Err(bad());
            }
            if kind == "connect" && !s.contains(':') {
                return Err(format!(
                    "\"{name}\": \"connect\" needs a port too: \"{s}:443\", or \"{s}:*\" for any"
                ));
            }
            acts.push((who.to_string(), kind.clone(), s.to_string()));
        }
    }
    Ok(())
}

/// What runtime/acts.c reads (bx_opt_acts). `packages`: each one's name and
/// permissions, in the order of the owners codegen gives (from 1).
pub fn encode(
    packages: &[(String, Vec<String>)],
    list: Option<(&Behaviour, Mode)>,
    record: bool,
) -> String {
    let mut s = String::new();
    for (i, (name, may)) in packages.iter().enumerate() {
        let bits: u32 = permissions::KINDS
            .iter()
            .enumerate()
            .filter(|(_, k)| may.iter().any(|m| m == k.0))
            .map(|(bit, _)| 1 << bit)
            .sum();
        s.push_str(&format!("package {} {bits} {name}\n", i + 1));
    }
    if record {
        s.push_str("record\n");
    }
    if let Some((b, mode)) = list {
        let then = match mode {
            Mode::Off => return s,
            Mode::Warn => "warn",
            Mode::Refuse => "refuse",
        };
        s.push_str(&format!("then {then}\n"));
        for (who, kind, what) in &b.acts {
            // A package the program doesn't use does nothing.
            let owner = match packages.iter().position(|p| p.0 == *who) {
                _ if who.is_empty() => 0,
                Some(i) => i + 1,
                None => continue,
            };
            let k = KINDS.iter().position(|k| k == kind).expect("checked");
            let what = if kind == "connect" && !what.starts_with("unix:/") {
                what.to_ascii_lowercase()
            } else {
                what.clone()
            };
            s.push_str(&format!("may {owner} {k} {what}\n"));
        }
    }
    s
}

/// The owner of a function that nobody wrote (src/held.rs), as NOBODYS in
/// runtime/sched.c.
pub const NOBODYS: i64 = -1000;

/// The owner of a module's functions, for the frame table: 0 your code, from
/// 1 a package, -1 the standard library, or lower for a standard module that
/// needs a permission (the first in permissions::KINDS is -2).
pub fn owner(module: &str, std: bool, packages: &[(String, Vec<String>)]) -> i64 {
    if std {
        let kind = permissions::of_import(module)
            .and_then(|k| permissions::KINDS.iter().position(|x| x.0 == k));
        return kind.map_or(-1, |k| -2 - k as i64);
    }
    // `money$rates` is the package money's; `money$$rates` is yours, in a
    // folder that happens to be called money.
    let first = match module.split_once('$') {
        Some((_, rest)) if rest.starts_with('$') => return 0,
        Some((first, _)) => first,
        None => module,
    };
    packages
        .iter()
        .position(|p| p.0 == first)
        .map_or(0, |i| i as i64 + 1)
}

// ---------------------------------------------------------------- recording

/// What the tests did (`BINX_RECORD`'s lines), in the form the file has.
pub fn recorded(lines: &str) -> Vec<Act> {
    let mut all: Vec<Act> = Vec::new();
    for l in lines.lines() {
        let mut p = l.splitn(3, '\t');
        let (Some(who), Some(kind), Some(what)) = (p.next(), p.next(), p.next()) else {
            continue;
        };
        let what = if what.starts_with("$TMP") {
            "$TMP/**".to_string() // names there change at every run
        } else if what.starts_with("localhost:") && kind == "connect" {
            "localhost:*".to_string()
        } else {
            what.to_string()
        };
        let a = (who.to_string(), kind.to_string(), what);
        if !all.contains(&a) {
            all.push(a);
        }
    }
    // Many files of one folder: the folder.
    let folder = |a: &Act| {
        (a.1 == "read" || a.1 == "write")
            .then(|| a.2.rsplit_once('/'))
            .flatten()
            .filter(|(_, name)| !name.contains('*'))
            .map(|(dir, _)| (a.0.clone(), a.1.clone(), dir.to_string()))
    };
    let mut count: BTreeMap<Act, usize> = BTreeMap::new();
    for a in &all {
        if let Some(f) = folder(a) {
            *count.entry(f).or_default() += 1;
        }
    }
    let mut out: Vec<Act> = Vec::new();
    for a in all {
        let a = match folder(&a) {
            Some(f) if count[&f] > MANY => (f.0, f.1, format!("{}/*", f.2)),
            _ => a,
        };
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// As runtime/acts.c's path_matches: `*` within one folder, `**` anything.
fn glob(p: &[u8], s: &[u8]) -> bool {
    if p.is_empty() {
        return s.is_empty();
    }
    if p[0] == b'*' {
        let deep = p.get(1) == Some(&b'*');
        let rest = &p[if deep { 2 } else { 1 }..];
        for i in 0..=s.len() {
            if glob(rest, &s[i..]) {
                return true;
            }
            if i < s.len() && !deep && s[i] == b'/' {
                return false;
            }
        }
        return false;
    }
    !s.is_empty() && p[0] == s[0] && glob(&p[1..], &s[1..])
}

impl Behaviour {
    /// Whether the list already covers `a`.
    pub fn covers(&self, a: &Act) -> bool {
        self.acts.iter().any(|b| {
            b.0 == a.0
                && (b.1 == a.1 || (a.1 == "read" && b.1 == "write"))
                && glob(b.2.as_bytes(), a.2.as_bytes())
        })
    }

    /// What it doesn't list yet.
    pub fn new_in(&self, acts: &[Act]) -> Vec<Act> {
        acts.iter().filter(|a| !self.covers(a)).cloned().collect()
    }

    pub fn write(&self, root: &Path) -> Result<(), String> {
        let mut acts = self.acts.clone();
        acts.sort();
        let of = |who: &str| {
            let kinds = KINDS
                .iter()
                .filter_map(|k| {
                    let l: Vec<J> = acts
                        .iter()
                        .filter(|a| a.0 == who && a.1 == *k)
                        .map(|a| J::Str(a.2.clone()))
                        .collect();
                    (!l.is_empty()).then(|| (k.to_string(), J::Arr(l)))
                })
                .collect();
            J::Obj(kinds)
        };
        let mut names: Vec<&String> = acts
            .iter()
            .map(|a| &a.0)
            .filter(|n| !n.is_empty())
            .collect();
        names.dedup();
        let packages = names.iter().map(|n| (n.to_string(), of(n))).collect();
        let json = J::Obj(vec![
            ("app".into(), of("")),
            ("packages".into(), J::Obj(packages)),
        ]);
        let file = root.join(FILE);
        std::fs::write(&file, json.pretty())
            .map_err(|e| format!("cannot write {}: {e}", file.display()))
    }
}

/// "the package postgres connects to db.example.com:5432"
pub fn say(a: &Act) -> String {
    let who = if a.0.is_empty() {
        "your code".to_string()
    } else {
        format!("the package {}", a.0)
    };
    let does = match a.1.as_str() {
        "connect" => "connects to",
        "listen" if a.2.starts_with("unix:/") => "listens on",
        "listen" => "listens on port",
        "read" => "reads",
        "write" => "writes",
        "env" => "reads the variable",
        _ => "starts",
    };
    format!("{who} {does} {}", a.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(who: &str, kind: &str, what: &str) -> Act {
        (who.into(), kind.into(), what.into())
    }

    #[test]
    fn recorded_acts_are_tidied() {
        let mut lines = String::from("\tconnect\tlocalhost:5432\n\tconnect\tlocalhost:41234\nlogs\twrite\t$TMP/a1/x\nlogs\twrite\t$TMP/b2\nnonsense\n");
        for i in 0..9 {
            lines.push_str(&format!("\tread\tmenus/{i}.txt\n"));
        }
        lines.push_str("\tread\tconfig/app.json\n");
        assert_eq!(
            recorded(&lines),
            [
                act("", "connect", "localhost:*"),
                act("logs", "write", "$TMP/**"),
                act("", "read", "menus/*"),
                act("", "read", "config/app.json"),
            ]
        );
    }

    /// THROUGH_ENV in runtime/acts.c.
    #[test]
    fn owners() {
        let packages = [("money".to_string(), vec![]), ("store".to_string(), vec![])];
        assert_eq!(owner("env", true, &packages), -4);
        assert_eq!(owner("time", true, &packages), -1);
        assert_eq!(owner("store$shelf", false, &packages), 2);
        assert_eq!(owner("", false, &packages), 0);
    }

    #[test]
    fn the_list_covers_by_pattern() {
        let b = Behaviour {
            acts: vec![act("", "read", "menus/*"), act("logs", "write", "var/**")],
        };
        assert!(b.covers(&act("", "read", "menus/a.txt")));
        assert!(!b.covers(&act("", "read", "menus/old/a.txt")));
        assert!(!b.covers(&act("", "write", "menus/a.txt")));
        assert!(!b.covers(&act("", "read", "menus")));
        assert!(b.covers(&act("logs", "read", "var/x/y")));
        assert!(!b.covers(&act("", "read", "var/x/y")));
        assert_eq!(b.new_in(&[act("", "env", "CITY")]).len(), 1);
    }
}

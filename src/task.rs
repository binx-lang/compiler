//! `binx task`: the project's own commands, kept in binx.json, like
//! Composer's and npm's `scripts` or `deno task`.
//!
//! ```json
//! "tasks": {
//!   "dev": "binx run --watch server.bx",
//!   "check": ["binx fmt --check", "binx test"],
//!   "deploy": ["@check", "binx build --target linux-x86_64 server.bx -o build/server", "scp build/server prod:/srv/app"]
//! }
//! ```
//!
//! A task is one command, or a list run in order that stops at the first
//! that fails. `@name` in a list runs another task. Commands run with the
//! system shell (`sh -c`) in the project's folder, so `&&`, pipes and
//! `$VARS` work as in a terminal; `binx` in them is this same binx. Words
//! after the task's name are added to its (last) command:
//! `binx task test --coverage`.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

use crate::fail;
use crate::jsonv::J;
use crate::pkg;

/// One task: its commands, `@name` meaning another task.
fn commands(name: &str, v: &J) -> Result<Vec<String>, String> {
    match v {
        J::Str(s) if !s.trim().is_empty() => Ok(vec![s.clone()]),
        J::Arr(items) if !items.is_empty() => items
            .iter()
            .map(|i| match i {
                J::Str(s) if !s.trim().is_empty() => Ok(s.clone()),
                _ => Err(format!("task `{name}`: each step is a command in quotes, like \"binx test\"")),
            })
            .collect(),
        _ => Err(format!(
            "task `{name}` must be a command (\"binx test\") or a list of them ([\"binx fmt --check\", \"binx test\"])"
        )),
    }
}

/// The project's tasks, in file order.
pub fn tasks(json: &J) -> Result<Vec<(String, Vec<String>)>, String> {
    match json.get("tasks") {
        None => {
            if json.get("scripts").is_some() {
                return Err("binx.json: BinX's project commands are under \"tasks\" (Composer and npm call them \"scripts\"): rename the key".into());
            }
            Ok(Vec::new())
        }
        Some(J::Obj(kv)) => kv
            .iter()
            .map(|(k, v)| {
                if !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':')
                    || k.is_empty()
                {
                    return Err(format!(
                        "task `{k}`: a task's name is letters, digits, `-`, `_` and `:` (\"deploy\", \"db:seed\")"
                    ));
                }
                Ok((k.clone(), commands(k, v)?))
            })
            .collect(),
        Some(_) => Err("binx.json: \"tasks\" must be an object of names and commands".into()),
    }
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn unknown(name: &str, all: &[(String, Vec<String>)]) -> String {
    if all.is_empty() {
        return format!(
            "this project has no task `{name}`: add it to binx.json, under \"tasks\": {{\"{name}\": \"binx test\"}}"
        );
    }
    let close = all
        .iter()
        .map(|(n, _)| (distance(name, n), n))
        .filter(|(d, n)| *d <= 2 && *d < n.len())
        .min()
        .map(|(_, n)| format!("; did you mean `{n}`?"))
        .unwrap_or_default();
    format!(
        "this project has no task `{name}`{close} (its tasks: {})",
        all.iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The steps of `name`, with `@other` replaced by other's steps.
fn expand(
    name: &str,
    all: &[(String, Vec<String>)],
    path: &mut Vec<String>,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    if path.iter().any(|p| p == name) {
        path.push(name.to_string());
        return Err(format!(
            "tasks call each other in a circle: {}",
            path.join(" → ")
        ));
    }
    let Some((_, steps)) = all.iter().find(|(n, _)| n == name) else {
        return Err(unknown(name, all));
    };
    path.push(name.to_string());
    for s in steps {
        match s.trim().strip_prefix('@') {
            Some(other) => expand(other.trim(), all, path, out)?,
            None => out.push((name.to_string(), s.clone())),
        }
    }
    path.pop();
    Ok(())
}

/// `word` as the shell reads it: as it is when plain, else in single quotes.
fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c))
    {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The project's folder and binx.json (checked like every command does).
fn project() -> (PathBuf, J) {
    let root = pkg::project_root().unwrap_or_else(|e| fail(e));
    let json = pkg::project_json(&root).unwrap_or_else(|e| fail(e));
    (root, json)
}

pub fn command(args: &[String]) {
    let (root, json) = project();
    let all = tasks(&json).unwrap_or_else(|e| fail(e));
    let Some(name) = args.first() else {
        if all.is_empty() {
            println!("this project has no tasks yet. Add them to binx.json:\n\n  \"tasks\": {{\n    \"dev\": \"binx run --watch main.bx\",\n    \"check\": [\"binx fmt --check\", \"binx test\"]\n  }}\n\nthen run one with `binx task dev`.");
            return;
        }
        let width = all.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
        for (n, steps) in &all {
            println!("{n:<width$}  {}", steps.join(" && "));
        }
        return;
    };
    // `binx task test -- --coverage` and `binx task test --coverage` alike.
    let extra: Vec<&String> = args[1..].iter().skip_while(|a| *a == "--").collect();
    let mut steps = Vec::new();
    expand(name, &all, &mut Vec::new(), &mut steps).unwrap_or_else(|e| fail(e));
    if !extra.is_empty() {
        if let Some(last) = steps.last_mut() {
            for w in &extra {
                last.1.push(' ');
                last.1.push_str(&quote(w));
            }
        }
    }
    // `binx` inside a task is this binx, wherever it's installed.
    let me = crate::update::me().ok();
    let path = match (&me, env::var_os("PATH")) {
        (Some(exe), Some(p)) => {
            let mut dirs: Vec<PathBuf> = exe.parent().map(Path::to_path_buf).into_iter().collect();
            dirs.extend(env::split_paths(&p));
            env::join_paths(dirs).ok()
        }
        _ => None,
    };
    for (task, cmd) in &steps {
        eprintln!("> {task}: {cmd}");
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(cmd)
            .current_dir(&root)
            .env("BINX_TASK", task);
        if let Some(p) = &path {
            c.env("PATH", p);
        }
        let status = c
            .status()
            .unwrap_or_else(|e| fail(format!("cannot run the shell `sh`: {e}")));
        if !status.success() {
            let code = {
                // Stopped by a signal: 128 and its number, as a shell says it.
                use std::os::unix::process::ExitStatusExt;
                let signal = status.signal().map_or(1, |s| 128 + s);
                status.code().unwrap_or(signal)
            };
            if steps.len() > 1 {
                eprintln!("binx: task `{name}` stopped: `{cmd}` failed (exit code {code})");
            }
            exit(if code == 0 { 1 } else { code });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Vec<(String, Vec<String>)> {
        tasks(&crate::jsonv::parse(s).unwrap()).unwrap()
    }

    #[test]
    fn steps_expand_other_tasks() {
        let all = parse(r#"{"tasks": {"a": "echo a", "b": ["@a", "echo b"], "c": ["@b", "@a"]}}"#);
        let mut out = Vec::new();
        expand("c", &all, &mut Vec::new(), &mut out).unwrap();
        let cmds: Vec<&str> = out.iter().map(|s| s.1.as_str()).collect();
        assert_eq!(cmds, ["echo a", "echo b", "echo a"]);
        assert_eq!(out[1].0, "b");
    }

    #[test]
    fn circles_and_typos() {
        let all = parse(r#"{"tasks": {"a": ["@b"], "b": ["@a"], "deploy": "x"}}"#);
        let e = expand("a", &all, &mut Vec::new(), &mut Vec::new()).unwrap_err();
        assert_eq!(e, "tasks call each other in a circle: a → b → a");
        let e = expand("deplyo", &all, &mut Vec::new(), &mut Vec::new()).unwrap_err();
        assert!(e.contains("did you mean `deploy`?"), "{e}");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("--coverage"), "--coverage");
        assert_eq!(quote("Montréal"), "'Montréal'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
    }
}

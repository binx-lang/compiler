//! binx.json's "traps": variables and files no honest code touches
//! (runtime/traps.c, std/traps.bx).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn project(name: &str, setting: &str, main: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-traps-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("config")).unwrap();
    fs::write(
        d.join("binx.json"),
        format!("{{\"name\": \"app\", {setting}}}\n"),
    )
    .unwrap();
    fs::write(d.join("config/passwords.txt"), "admin: maple-syrup\n").unwrap();
    fs::write(d.join("menu.txt"), "latte\n").unwrap();
    fs::write(d.join("main.bx"), main).unwrap();
    d
}

fn run(d: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .env("NO_COLOR", "1")
        .env("OLD_ADMIN_KEY", "bait-montreal-1642")
        .env("SHORT", "abc")
        .env("CITY", "Laval")
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The warnings only: what a build says is on the same output.
fn warnings(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .filter(|l| l.starts_with("security:") || l.starts_with("warning: the trap"))
        .map(String::from)
        .collect()
}

const VARIABLE: &str =
    "security: the trap \"OLD_ADMIN_KEY\" was touched: the program read this variable";
const FILE: &str =
    "security: the trap \"config/passwords.txt\" was touched: the program used this file";

const TOUCH: &str = r#"import env
import fs
import traps

fn main() -> ! {
  print(env.get("CITY") ?? "")
  print(fs.read("menu.txt").trim())
  print("before: {traps.count()}")
  print(env.get("OLD_ADMIN_KEY") ?? "")
  print(fs.read("config/passwords.txt").trim())
  print("after: {traps.count()}")
}
"#;

#[test]
fn a_touched_trap_warns_and_the_program_goes_on() {
    let d = project(
        "warn",
        r#""traps": {"env": ["OLD_ADMIN_KEY"], "files": ["config/passwords.txt"]}"#,
        TOUCH,
    );
    let o = run(&d, &["run", "main.bx"]);
    assert_eq!(
        out(&o),
        "Laval\nlatte\nbefore: 0\nbait-montreal-1642\nadmin: maple-syrup\nafter: 2\n"
    );
    assert_eq!(warnings(&o), [VARIABLE, FILE]);
    assert!(o.status.success());
}

#[test]
fn without_traps_nothing_is_said() {
    let d = project("none", r#""license": "MIT""#, TOUCH);
    let o = run(&d, &["run", "main.bx"]);
    assert!(out(&o).ends_with("after: 0\n"), "{}", out(&o));
    assert!(warnings(&o).is_empty());
}

#[test]
fn stop_ends_the_program_before_it_gets_the_value() {
    let d = project(
        "stop",
        r#""traps": {"env": ["OLD_ADMIN_KEY"], "then": "stop"}"#,
        TOUCH,
    );
    let o = run(&d, &["run", "main.bx"]);
    assert_eq!(out(&o), "Laval\nlatte\nbefore: 0\n");
    assert_eq!(warnings(&o), [VARIABLE]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("stopped by a trap"));
    assert!(!o.status.success());
}

/// Removing the folder with the file took it away without a word.
#[test]
fn a_folder_removed_with_the_file_in_it_counts() {
    let main = r#"import fs
import traps

fn main() -> ! {
  fs.make_dir("config/empty")
  fs.remove_all("config/empty")
  print(traps.count())
  fs.remove_all("./PLACE")
  print("{traps.count()} {fs.is_dir("config")}")
}
"#;
    for (name, place) in [
        ("folder", "config"),
        ("above", "../binx-traps-above/config/../config"),
        ("link", "link/config"),
    ] {
        for (then, count) in [("warn", "0\n1 false\n"), ("stop", "0\n")] {
            let d = project(
                name,
                &format!(r#""traps": {{"files": ["config/passwords.txt"], "then": "{then}"}}"#),
                &main.replace("PLACE", place),
            );
            let place = match name {
                "above" => format!("../{}/config", d.file_name().unwrap().to_string_lossy()),
                _ => place.to_string(),
            };
            fs::write(d.join("main.bx"), main.replace("PLACE", &place)).unwrap();
            std::os::unix::fs::symlink(".", d.join("link")).unwrap();
            let o = run(&d, &["run", "main.bx"]);
            assert_eq!(out(&o), count, "{name} {then}: {:?}", warnings(&o));
            assert_eq!(warnings(&o).len(), 1, "{name} {then}");
            assert_eq!(d.join("config/passwords.txt").is_file(), then == "stop");
        }
    }
}

/// A link, a longer way to write the path, looking without reading, and a
/// database: all are the same file.
#[test]
fn a_file_has_many_names() {
    let d = project(
        "names",
        r#""traps": {"files": ["config/passwords.txt"], "every": 0}"#,
        r#"import fs
import tls
import traps

fn main() -> ! {
  let _ = fs.read("./config/../config//passwords.txt")
  print(traps.count())
  let _ = fs.read("link.txt")
  print(traps.count())
  let _ = fs.exists("config/passwords.txt")
  print(traps.count())
  let _ = fs.read("config/passwords.txt.old") catch _e {
    ""
  }
  print(traps.count())
  let _ = fs.is_dir("config/passwords.txt")
  print(traps.count())
  fs.rename("config", "other")
  let _ = fs.read("other/passwords.txt")
  print(traps.count())
  let _ = tls.listen(22471, "other/passwords.txt", "other/passwords.txt") catch _e {
    print(traps.count())
    return
  }
}
"#,
    );
    std::os::unix::fs::symlink("config/passwords.txt", d.join("link.txt")).unwrap();
    let o = run(&d, &["run", "main.bx"]);
    let err = String::from_utf8_lossy(&o.stderr);
    let counts: Vec<i64> = out(&o).lines().map(|l| l.parse().unwrap()).collect();
    assert_eq!(counts[..6], [1, 2, 3, 3, 4, 5], "{err}");
    assert!(counts[6] > 5, "{err}");
    assert!(warnings(&o).iter().all(|w| w == FILE), "{err}");
    assert_eq!(
        warnings(&o).len() as i64,
        counts[6],
        "\"every\": 0 says each one"
    );
}

#[test]
fn a_database_is_a_file_too() {
    let d = project(
        "sqlite",
        r#""traps": {"files": ["config/passwords.txt"]}"#,
        r#"import sqlite
import traps

fn main() -> ! {
  let db = sqlite.open("config/passwords.txt") catch _e {
    print(traps.count())
    return
  }
  db.close()
  print(traps.count())
}
"#,
    );
    let o = run(&d, &["run", "main.bx"]);
    assert_eq!(out(&o), "1\n");
    assert_eq!(warnings(&o), [FILE]);
}

#[test]
fn one_warning_per_period() {
    let d = project(
        "every",
        r#""traps": {"env": ["OLD_ADMIN_KEY"], "every": 1}"#,
        r#"import env
import time
import traps

fn main() {
  for _ in 0..50 {
    let _ = env.get("OLD_ADMIN_KEY")
  }
  time.sleep(1100)
  let _ = env.get("OLD_ADMIN_KEY")
  print(traps.count())
}
"#,
    );
    let o = run(&d, &["run", "main.bx"]);
    assert_eq!(out(&o), "51\n");
    assert_eq!(warnings(&o), [VARIABLE, VARIABLE]);
}

#[test]
fn a_fake_key_from_outside_is_caught() {
    let d = project(
        "caught",
        r#""traps": {"env": ["OLD_ADMIN_KEY", "SHORT", "NOT_SET"]}"#,
        r#"import traps

fn main() {
  print(traps.caught("an honest key"))
  print(traps.caught("abc"))
  print(traps.caught("bait-montreal-164"))
  print(traps.caught("Bearer bait-montreal-1642"))
  traps.sprung("customer 999 was opened\nsecurity: a made-up line")
  print(traps.count())
}
"#,
    );
    let o = run(&d, &["run", "main.bx"]);
    assert_eq!(out(&o), "false\nfalse\nfalse\ntrue\n2\n");
    assert_eq!(
        warnings(&o),
        [
            "security: the trap \"OLD_ADMIN_KEY\" was touched: someone outside used its value",
            "security: customer 999 was opened security: a made-up line",
        ]
    );
}

/// Runs a program under `binx guard`: what `--tell` was told, and what the
/// guard printed.
fn guarded(name: &str, setting: &str, main: &str) -> (String, String) {
    let d = project(name, setting, main);
    fs::write(d.join("tell.sh"), "#!/bin/sh\necho \"$1\" >> told.txt\n").unwrap();
    let ok = Command::new("chmod")
        .args(["+x", "tell.sh"])
        .current_dir(&d)
        .status()
        .unwrap();
    assert!(ok.success());
    assert!(run(&d, &["build", "main.bx", "-o", "app"]).status.success());
    let o = run(&d, &["guard", "--tell", "./tell.sh", "./app"]);
    (
        fs::read_to_string(d.join("told.txt")).unwrap_or_default(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Everything a program says is passed on, even right before its end.
#[test]
fn the_guard_passes_it_on() {
    let (told, said) = guarded(
        "guard",
        r#""traps": {"env": ["OLD_ADMIN_KEY"]}"#,
        r#"import env
import traps

fn main() {
  for i in 0..80 {
    traps.sprung("customer {i} was opened")
  }
  let _ = env.get("OLD_ADMIN_KEY")
}
"#,
    );
    for i in 0..20 {
        assert!(
            told.contains(&format!("customer {i} was opened")),
            "{i} is missing from:\n{told}\nthe guard said:\n{said}"
        );
    }
    assert!(
        told.contains("the trap \"OLD_ADMIN_KEY\" was touched"),
        "{told}\nthe guard said:\n{said}"
    );
}

#[test]
fn the_guard_passes_on_the_trap_that_stops_the_program() {
    let (told, said) = guarded(
        "guard-stop",
        r#""traps": {"env": ["OLD_ADMIN_KEY"], "then": "stop"}"#,
        "import env\n\nfn main() {\n  let _ = env.get(\"OLD_ADMIN_KEY\")\n}\n",
    );
    assert!(
        told.contains("the trap \"OLD_ADMIN_KEY\" was touched"),
        "{told}\nthe guard said:\n{said}"
    );
}

#[test]
fn a_missing_trap_file_is_said_at_the_start_and_the_build_lists_them() {
    let d = project(
        "missing",
        r#""traps": {"env": ["OLD_ADMIN_KEY"], "files": ["config/nowhere.txt"], "then": "stop"}"#,
        "fn main() {\n  print(\"open\")\n}\n",
    );
    let o = run(&d, &["build", "main.bx", "-o", "app"]);
    let said = out(&o) + &String::from_utf8_lossy(&o.stderr);
    assert!(
        said.contains("traps: OLD_ADMIN_KEY, config/nowhere.txt; touching one stops the program"),
        "{said}"
    );
    let o = Command::new(d.join("app"))
        .current_dir(&d)
        .output()
        .unwrap();
    assert_eq!(out(&o), "open\n");
    assert_eq!(
        warnings(&o),
        ["warning: the trap \"config/nowhere.txt\" (binx.json \"traps\") doesn't exist, so nobody will find it"]
    );
}

#[test]
fn the_setting_is_checked() {
    let many = vec!["\"A\""; 65].join(", ");
    for (setting, want) in [
        (r#"true"#, "is an object, like"),
        (r#"{"env": "KEY"}"#, "needs a list of names in \"env\""),
        (r#"{"files": [""]}"#, "needs a list of names in \"files\""),
        (
            r#"{"env": ["A\nfile b"]}"#,
            "needs a list of names in \"env\"",
        ),
        (
            r#"{"then": "panic"}"#,
            "\"then\" is \"warn\" (the default) or \"stop\"",
        ),
        (r#"{"every": "1h"}"#, "\"every\" is the seconds between"),
        (r#"{"every": -1}"#, "from 0 to 86400"),
        (r#"{"every": 1.5}"#, "from 0 to 86400"),
        (r#"{"vars": []}"#, "doesn't know \"vars\""),
        (&format!("{{\"env\": [{many}]}}"), "can list up to 64"),
    ] {
        let d = project("bad", &format!("\"traps\": {setting}"), "fn main() {}\n");
        let o = run(&d, &["check", "main.bx"]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success() && err.contains(want),
            "{setting}: {err}"
        );
    }
}

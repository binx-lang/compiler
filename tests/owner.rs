//! `--sanitize owner`: every value knows which process it belongs to, and the
//! first touch by another one stops the program (runtime/runtime.c, "owners").
//! Compiled code also finds nothing left in the registers that a call may
//! use, where it otherwise is right by luck.
//!
//! So everything here that runs, runs once more that way: the examples, the
//! regression programs, and one whose processes share all they can.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[path = "share/mod.rs"]
mod share;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-owner-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// In its own BINX_HOME: another compiler of this version may have left its
/// programs in the usual one.
fn command(d: &Path, home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(args)
        .current_dir(d)
        .env("BINX_HOME", home)
        .stdin(Stdio::null());
    c
}

fn binx(d: &Path, home: &Path, args: &[&str]) -> Output {
    command(d, home, args).output().unwrap()
}

/// The program's `// test-env: NAME=value` lines: `priorities` shows who
/// goes first on one worker, and with more of them the order may differ.
fn asked_env(program: &Path) -> Vec<(String, String)> {
    let src = std::fs::read_to_string(program).unwrap();
    src.lines()
        .filter_map(|l| l.strip_prefix("// test-env: ")?.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The modules in a folder of the programs' own (`import own_types.{shop}`).
fn copy_modules(from: &Path, to: &Path) {
    for f in std::fs::read_dir(from).unwrap() {
        let f = f.unwrap().path();
        if f.extension().is_some_and(|e| e == "bx") {
            std::fs::create_dir_all(to).unwrap();
            std::fs::copy(&f, to.join(f.file_name().unwrap())).unwrap();
        }
    }
}

/// Every program of a folder that has a NAME.out must still print it.
fn all_of(folder: &str) {
    let d = dir(folder);
    let home = d.join("home");
    let mut names = Vec::new();
    for f in std::fs::read_dir(format!("tests/{folder}"))
        .or_else(|_| std::fs::read_dir(folder))
        .unwrap()
    {
        let from = f.unwrap().path();
        if from.is_dir() {
            copy_modules(&from, &d.join(from.file_name().unwrap()));
            continue;
        }
        std::fs::copy(&from, d.join(from.file_name().unwrap())).unwrap();
        if from.extension().is_some_and(|e| e == "bx") && from.with_extension("out").exists() {
            names.push(from.file_stem().unwrap().to_str().unwrap().to_string());
        }
    }
    names.sort();
    assert!(names.len() > 50, "only {} programs", names.len());
    let names = share::mine(names);
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let file = format!("{name}.bx");
                    let o = command(&d, &home, &["run", "--sanitize", "owner", &file])
                        .envs(asked_env(&d.join(&file)))
                        .output()
                        .unwrap();
                    let want = std::fs::read(d.join(format!("{name}.out"))).unwrap();
                    let err = text(&o.stderr);
                    // After the file's name the flag was the program's own
                    // argument: nothing here was checked, for weeks.
                    assert!(
                        err.contains("sanitizers: owner"),
                        "{name} ran without the check:\n{err}"
                    );
                    if o.stdout != want
                        || err.contains("owner: ")
                        || err.contains("freed a value twice")
                    {
                        let got = text(&o.stdout);
                        let want = text(&want);
                        let at = got
                            .lines()
                            .zip(want.lines())
                            .take_while(|(a, b)| a == b)
                            .count();
                        wrong.lock().unwrap().push(format!(
                            "{name}: line {} is {:?}, not {:?}\n{}",
                            at + 1,
                            got.lines().nth(at).unwrap_or(""),
                            want.lines().nth(at).unwrap_or(""),
                            err.lines().take(12).collect::<Vec<_>>().join("\n")
                        ));
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_examples_keep_to_their_own_values() {
    all_of("examples");
}

#[test]
fn the_regression_programs_keep_to_their_own_values() {
    all_of("regressions");
}

/// tests/frees/shared_items.bx crashed for a week, now and then: values that
/// one core freed held others that their process still used.
#[test]
fn processes_that_share_all_they_can() {
    let d = dir("shared");
    std::fs::copy("tests/frees/shared_items.bx", d.join("main.bx")).unwrap();
    for at_once in ["7", "100", "4096"] {
        std::fs::write(
            d.join("binx.json"),
            format!("{{\"name\": \"shared\", \"edition\": \"2027\", \"processes\": {{\"free_at_once\": {at_once}}}}}"),
        )
        .unwrap();
        let o = binx(
            &d,
            &d.join("home"),
            &["run", "--sanitize", "owner", "main.bx"],
        );
        assert!(o.status.success(), "{at_once}: {}", text(&o.stderr));
        assert_eq!(text(&o.stdout), "16000000\n");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The mistakes it's there for, made on purpose.
#[test]
fn each_mistake_stops_the_program() {
    let d = dir("prove");
    std::fs::write(
        d.join("main.bx"),
        "fn main() {\n  print(\"still here\")\n}\n",
    )
    .unwrap();
    let home = d.join("home");
    let built = binx(
        &d,
        &home,
        &["build", "main.bx", "--sanitize", "owner", "-o", "main"],
    );
    assert!(built.status.success(), "{}", text(&built.stderr));
    let run = |how: Option<&str>| {
        let mut c = Command::new(d.join("main"));
        if let Some(how) = how {
            c.env("BINX_OWNER_PROVE", how);
        }
        let o = c.output().unwrap();
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    };
    assert_eq!(run(None), (Some(0), "still here\n".into(), "".into()));
    for (how, says) in [
        ("touch", "touched a text that belongs to process"),
        ("used", "used a value that was freed"),
        ("twice", "freed a value twice"),
        ("hands", "two cores have the values of process"),
    ] {
        let (code, out, err) = run(Some(how));
        assert_eq!((code, out.as_str()), (Some(101), ""), "{how}: {err}");
        assert!(err.contains(says), "{how}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

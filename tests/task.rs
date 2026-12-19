//! `binx task`: the project's commands from binx.json's "tasks".

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn temp(name: &str, manifest: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-task-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src/deep")).unwrap();
    fs::write(d.join("binx.json"), manifest).unwrap();
    d
}

fn task(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("task")
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        // Not this binx's folder: tasks must find it themselves.
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("binx runs")
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

const TASKS: &str = r#"{
  "name": "shop",
  "tasks": {
    "hello": "echo \"bonjour from $BINX_TASK in $(basename $PWD)\"",
    "version": "binx --version | cut -d' ' -f1",
    "args": "printf '[%s]' one",
    "check": ["@hello", "echo checked"],
    "stops": ["echo first", "exit 3", "echo never"],
    "all": ["@check", "@version"]
  }
}"#;

#[test]
fn runs_tasks() {
    let d = temp("run", TASKS);
    // From a folder inside the project: it runs in the project's folder.
    let o = task(&d.join("src/deep"), &["hello"]);
    assert!(o.status.success(), "{}", err(&o));
    let name = d.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(out(&o), format!("bonjour from hello in {name}\n"));
    assert!(err(&o).contains("> hello: echo"), "{}", err(&o));

    // `binx` in a task is this binx, even when it isn't on PATH.
    let o = task(&d, &["version"]);
    assert_eq!(out(&o), "binx\n", "{}", err(&o));

    // Words after the name go at the end of the command, quoted.
    let o = task(&d, &["args", "two", "Saint-Laurent street", "it's"]);
    assert_eq!(
        out(&o),
        "[one][two][Saint-Laurent street][it's]",
        "{}",
        err(&o)
    );
    let o = task(&d, &["args", "--", "--flag"]);
    assert_eq!(out(&o), "[one][--flag]", "{}", err(&o));

    // A list runs in order; @name runs another task.
    let o = task(&d, &["all"]);
    assert!(o.status.success(), "{}", err(&o));
    let name = d.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(
        out(&o),
        format!("bonjour from hello in {name}\nchecked\nbinx\n")
    );

    // The first failure stops the list, with its exit code.
    let o = task(&d, &["stops"]);
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(out(&o), "first\n");
    assert!(
        err(&o).contains("task `stops` stopped: `exit 3` failed (exit code 3)"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn lists_tasks() {
    let d = temp("list", TASKS);
    let o = task(&d, &[]);
    assert!(o.status.success(), "{}", err(&o));
    let text = out(&o);
    assert!(text.starts_with("hello    echo"), "{text}");
    assert!(
        text.contains("\ncheck    @hello && echo checked\n"),
        "{text}"
    );
    let d2 = temp("none", r#"{"name": "shop"}"#);
    let o = task(&d2, &[]);
    assert!(
        out(&o).contains("this project has no tasks yet"),
        "{}",
        out(&o)
    );
    let _ = fs::remove_dir_all(&d);
    let _ = fs::remove_dir_all(&d2);
}

#[test]
fn mistakes() {
    let d = temp("mistakes", TASKS);
    let o = task(&d, &["helo"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("this project has no task `helo`; did you mean `hello`?"),
        "{}",
        err(&o)
    );
    for (manifest, want) in [
        (
            r#"{"name": "a", "scripts": {"x": "y"}}"#,
            "are under \"tasks\" (Composer and npm call them \"scripts\")",
        ),
        (
            r#"{"name": "a", "tasks": ["x"]}"#,
            "\"tasks\" must be an object",
        ),
        (
            r#"{"name": "a", "tasks": {"x": 1}}"#,
            "task `x` must be a command",
        ),
        (
            r#"{"name": "a", "tasks": {"x": ["ok", 2]}}"#,
            "each step is a command in quotes",
        ),
        (
            r#"{"name": "a", "tasks": {"a b": "x"}}"#,
            "a task's name is letters",
        ),
        (
            r#"{"name": "a", "tasks": {"x": ["@y"], "y": ["@x"]}}"#,
            "tasks call each other in a circle: x → y → x",
        ),
    ] {
        fs::write(d.join("binx.json"), manifest).unwrap();
        let o = task(&d, &["x"]);
        assert!(!o.status.success(), "{manifest}");
        assert!(err(&o).contains(want), "{manifest}: {}", err(&o));
    }
    let outside = std::env::temp_dir().join(format!("binx-task-outside-{}", std::process::id()));
    fs::create_dir_all(&outside).unwrap();
    let o = task(&outside, &["x"]);
    assert!(
        err(&o).contains("no binx.json here or in a folder above"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
    let _ = fs::remove_dir_all(&outside);
}

//! The command-line paths the other CLI tests don't reach: `binx new`
//! asking questions in a terminal, `binx report` opening (or failing to
//! open) a browser and describing a project's packages, and `binx skills`
//! refusing what it can't do.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-paths-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    c
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Runs binx in a terminal (a pseudo-terminal made by `script`), typing
/// `input`: for the questions `binx new` asks only in a terminal.
fn in_terminal(dir: &Path, args: &[&str], input: &str) -> String {
    let binx = env!("CARGO_BIN_EXE_binx");
    let mut cmd = Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.arg("-q").arg("/dev/null").arg(binx).args(args);
    } else {
        let line = std::iter::once(binx)
            .chain(args.iter().copied())
            .map(|a| format!("'{a}'"))
            .collect::<Vec<_>>()
            .join(" ");
        cmd.args(["-qec", &line, "/dev/null"]);
    }
    let mut child = cmd
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("script runs");
    // Typed a line at a time, as a person would: `script` on macOS
    // passes the end of input on before text that came with it.
    let mut stdin = child.stdin.take().unwrap();
    let pause = std::time::Duration::from_millis(400);
    std::thread::sleep(pause);
    for line in input.split_inclusive('\n') {
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.flush().unwrap();
        std::thread::sleep(pause);
    }
    drop(stdin);
    let o = child.wait_with_output().unwrap();
    text(&o).replace("\r\n", "\n")
}

#[test]
fn new_asks_in_a_terminal() {
    let dir = temp("new");

    // No name: asked, then the kind; a wrong answer is asked again.
    let t = in_terminal(&dir, &["new"], "shop\n9\n3\n");
    assert!(t.contains("Project name:"), "{t}");
    assert!(t.contains("Which kind of project?"), "{t}");
    assert!(dir.join("shop/binx.json").is_file(), "{t}");

    // A name: only the kind is asked.
    let t = in_terminal(&dir, &["new", "laval"], "2\n");
    assert!(dir.join("laval/binx.json").is_file(), "{t}");

    // A template: only the name is asked.
    let t = in_terminal(&dir, &["new", "web"], "quebec\n");
    assert!(dir.join("quebec/binx.json").is_file(), "{t}");

    // Nothing typed (end of input).
    let t = in_terminal(&dir, &["new"], "");
    assert!(t.contains("no name given"), "{t}");
    let t = in_terminal(&dir, &["new", "gatineau"], "");
    assert!(t.contains("no template chosen"), "{t}");
    let t = in_terminal(&dir, &["new", "web"], "\n");
    assert!(t.contains("needs a name for the project"), "{t}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn new_outside_a_terminal() {
    let dir = temp("new-plain");
    let o = binx(&dir, &["new"]).output().unwrap();
    assert!(!o.status.success());
    assert!(
        text(&o).contains("`binx new` needs a template and a name"),
        "{}",
        text(&o)
    );
    let o = binx(&dir, &["new", "web", "a", "b"]).output().unwrap();
    assert!(
        text(&o).contains("takes a template and a name"),
        "{}",
        text(&o)
    );
    let o = binx(&dir, &["new", "--list"]).output().unwrap();
    assert!(
        o.status.success() && text(&o).contains("web"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A folder holding a fake `open` and `xdg-open` that succeed or fail, to
/// stand in for the browser.
fn fake_browser(dir: &Path, works: bool) -> String {
    let bin = dir.join(if works { "bin-ok" } else { "bin-no" });
    fs::create_dir_all(&bin).unwrap();
    for name in ["open", "xdg-open"] {
        let p = bin.join(name);
        fs::write(
            &p,
            format!("#!/bin/sh\nexit {}\n", if works { 0 } else { 1 }),
        )
        .unwrap();
        Command::new("chmod").arg("+x").arg(&p).status().unwrap();
    }
    format!("{}:/usr/bin:/bin", bin.display())
}

#[test]
fn report_opens_the_browser_or_says_why_not() {
    let dir = temp("report");

    // A project with packages in its lock file.
    fs::write(dir.join("binx.json"), "{\n  \"name\": \"shop\"\n}\n").unwrap();
    fs::write(
        dir.join("binx.lock"),
        "{\n  \"packages\": {\n    \"github.com/binx-packages/postgres\": {\n      \"version\": \"main\",\n      \"commit\": \"a519d78b392ea7f96a2cf98ec5e7ad67de534a07\"\n    }\n  }\n}\n",
    )
    .unwrap();

    let opened = |works: bool| {
        binx(&dir, &["report"])
            .env("PATH", fake_browser(&dir, works))
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_TTY")
            .env("DISPLAY", ":0")
            .output()
            .unwrap()
    };
    let t = text(&opened(true));
    assert!(t.contains("ok: opened a new issue in your browser"), "{t}");
    assert!(
        t.contains("packages: github.com/binx-packages/postgres@main (a519d78b3)"),
        "{t}"
    );
    let t = text(&opened(false));
    assert!(t.contains("Couldn't open a browser"), "{t}");

    // Over SSH there's no browser to open: the link instead.
    let o = binx(&dir, &["report"])
        .env("SSH_CONNECTION", "1.2.3.4 22 5.6.7.8 22")
        .output()
        .unwrap();
    assert!(text(&o).contains("This is a remote shell"), "{}", text(&o));

    // A binx.json that doesn't read is reported, not fatal.
    fs::write(dir.join("binx.json"), "{ nope").unwrap();
    let o = binx(&dir, &["report", "--info"]).output().unwrap();
    assert!(
        text(&o).contains("project: binx.json doesn't read"),
        "{}",
        text(&o)
    );

    // Outside any project.
    let bare = temp("report-bare");
    let o = binx(&bare, &["report", "--info"]).output().unwrap();
    assert!(text(&o).contains("project: none"), "{}", text(&o));

    let o = binx(&dir, &["report", "a", "b"]).output().unwrap();
    assert!(
        text(&o).contains("takes one program at most"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&bare);
}

#[test]
fn skills_refuses_what_it_cant_do() {
    let dir = temp("skills");
    let o = binx(&dir, &["skills", "bogus"]).output().unwrap();
    assert!(!o.status.success());
    assert!(
        text(&o).contains("use `binx skills install`"),
        "{}",
        text(&o)
    );

    let o = binx(&dir, &["skills", "install", "--dir"])
        .output()
        .unwrap();
    assert!(text(&o).contains("`--dir` needs a folder"), "{}", text(&o));

    let o = binx(&dir, &["skills", "install"])
        .env_remove("HOME")
        .output()
        .unwrap();
    assert!(text(&o).contains("HOME isn't set"), "{}", text(&o));

    // A file where the folder should go.
    fs::write(dir.join("taken"), "").unwrap();
    let o = binx(&dir, &["skills", "install", "--dir", "taken"])
        .output()
        .unwrap();
    assert!(text(&o).contains("can't create"), "{}", text(&o));
    let _ = fs::remove_dir_all(&dir);
}

/// docs/cli.md, "Exit statuses": 2 is for a command typed wrong. Some gave 1, as a
/// program with a mistake does.
#[test]
fn a_command_typed_wrong_ends_with_2() {
    let dir = std::env::temp_dir().join(format!("binx-mistyped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t.bx"), "fn main() {\n}\n").unwrap();
    for args in [
        &["run", "--nope", "t.bx"][..],
        &["build", "--target", "windows", "t.bx"],
        &["build", "--target=windows", "t.bx"],
        &["bench", "--nope"],
        &["test", "--nope"],
        &["nope"],
    ] {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

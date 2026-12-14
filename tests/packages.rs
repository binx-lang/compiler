//! Packages end to end: local git repositories with version tags, a project
//! that uses them, version selection, the lock, and tampering.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("git runs")
        .status
        .success();
    assert!(ok, "git {args:?}");
}

/// A package repository with one commit and tag per version: (tag, files).
fn repo(root: &Path, name: &str, versions: &[(&str, &[(&str, &str)])]) -> String {
    let src = root.join("src").join(name);
    fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    for (tag, files) in versions {
        for (f, text) in *files {
            fs::write(src.join(f), text).unwrap();
        }
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-qm", tag]);
        git(&src, &["tag", tag]);
    }
    let bare = root.join("repos").join(format!("{name}.git"));
    fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            src.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    format!("file://{}", bare.display())
}

struct Env {
    home: PathBuf,
    app: PathBuf,
}

impl Env {
    fn binx(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&self.app)
            .env("BINX_HOME", &self.home)
            .output()
            .expect("binx runs")
    }
    fn run(&self, file: &str) -> String {
        let o = self.binx(&["run", file]);
        assert!(
            o.status.success(),
            "binx run {file}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

#[test]
fn packages_end_to_end() {
    let root = std::env::temp_dir().join(format!("binx-pkg-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let fmtx = repo(
        &root,
        "fmtx",
        &[
            (
                "v1.0.0",
                &[
                    ("binx.json", r#"{"name": "fmtx"}"#),
                    (
                        "fmtx.bx",
                        "fn money(c: Int) -> String {\n  \"old {c}\"\n}\n",
                    ),
                ],
            ),
            (
                "v1.2.0",
                &[(
                    "fmtx.bx",
                    "fn money(c: Int) -> String {\n  \"new {c}\"\n}\n",
                )],
            ),
        ],
    );
    let money_json = format!(r#"{{"name": "money", "dependencies": {{"fmtx": "{fmtx}@1.0.0"}}}}"#);
    let money = repo(
        &root,
        "money",
        &[(
            "v1.0.0",
            &[
                ("binx.json", money_json.as_str()),
                // An internal module named like one of the app's own, and an
                // unused variable: neither may break the app's build.
                ("util.bx", "fn twice(c: Int) -> Int {\n  c * 2\n}\n"),
                ("money.bx", "import util\nimport fmtx\n\nfn show(c: Int) -> String {\n  let unused = 1\n  fmtx.money(util.twice(c))\n}\n"),
            ],
        )],
    );
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("util.bx"),
        "fn hello() -> String {\n  \"app util\"\n}\n",
    )
    .unwrap();
    fs::write(app.join("main.bx"), "import money\nimport util\n\nfn main() {\n  print(util.hello())\n  print(money.show(21))\n}\n").unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };

    assert!(env.binx(&["init"]).status.success());
    let o = env.binx(&["add", &format!("{money}@1.0.0")]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(env.run("main.bx"), "app util\nold 42\n");

    // The app needs fmtx 1.2.0: money gets it too (the highest minimum).
    assert!(env
        .binx(&["add", &format!("{fmtx}@1.2.0")])
        .status
        .success());
    assert_eq!(env.run("main.bx"), "app util\nnew 42\n");
    let lock = fs::read_to_string(app.join("binx.lock")).unwrap();
    assert!(lock.contains("\"version\": \"v1.2.0\""), "{lock}");

    // A tag moved upstream doesn't change the build, even after the cache is gone.
    let src = root.join("src").join("fmtx");
    fs::write(
        src.join("fmtx.bx"),
        "fn money(c: Int) -> String {\n  \"moved\"\n}\n",
    )
    .unwrap();
    git(&src, &["commit", "-qam", "moved"]);
    git(&src, &["tag", "-f", "v1.2.0"]);
    let bare = fmtx.trim_start_matches("file://").to_string();
    git(&src, &["push", "-q", "-f", &bare, "main", "v1.2.0"]);
    fs::remove_dir_all(root.join("home").join("packages")).unwrap();
    assert_eq!(env.run("main.bx"), "app util\nnew 42\n");

    // Changed files in the cache stop the build.
    let cached = walk(&root.join("home").join("packages"))
        .into_iter()
        .find(|p| p.ends_with("fmtx.bx"))
        .unwrap();
    fs::write(&cached, "fn money(c: Int) -> String {\n  \"tampered\"\n}\n").unwrap();
    let o = env.binx(&["run", "main.bx"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("don't match binx.lock"));

    // Removing a dependency: its import is an error again, and the lock forgets it.
    fs::remove_dir_all(root.join("home").join("packages")).unwrap();
    assert!(env.binx(&["remove", "money"]).status.success());
    let o = env.binx(&["run", "main.bx"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("module `money` not found"));
    assert!(!fs::read_to_string(app.join("binx.lock"))
        .unwrap()
        .contains("money"));

    let _ = fs::remove_dir_all(&root);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

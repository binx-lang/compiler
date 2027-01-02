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
        self.with(args, &[])
    }
    fn with(&self, args: &[&str], vars: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&self.app)
            .env("BINX_HOME", &self.home)
            .envs(vars.iter().copied())
            .output()
            .expect("binx runs")
    }
    #[track_caller]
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

impl Env {
    /// Runs binx and returns stdout; fails the test if binx fails.
    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let o = self.binx(args);
        assert!(
            o.status.success(),
            "binx {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    /// Runs binx, which must fail with `want` in its error.
    #[track_caller]
    fn fails(&self, args: &[&str], want: &str) {
        let o = self.binx(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success() && err.contains(want),
            "binx {args:?} should fail with {want:?}, got: {err}"
        );
    }
    /// A fresh project folder.
    fn project(root: &Path, name: &str) -> Env {
        let app = root.join(name);
        fs::create_dir_all(&app).unwrap();
        Env {
            home: root.join("home"),
            app,
        }
    }
    fn manifest(&self, text: &str) {
        fs::write(self.app.join("binx.json"), text).unwrap();
    }
}

/// Every way `init`, `add`, `remove`, `update` and a build can refuse a
/// project or a package, each with a message that says what to do, and the
/// commands not used above: local-folder dependencies, `@main`, `--as`,
/// and `update` finding a newer version.
#[test]
fn package_commands_and_errors() {
    let root = std::env::temp_dir().join(format!("binx-pkg-errors-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let lib = |name: &str| -> Vec<(String, String)> {
        vec![
            ("binx.json".into(), format!(r#"{{"name": "{name}"}}"#)),
            (format!("{name}.bx"), "fn one() -> Int {\n  1\n}\n".into()),
        ]
    };
    let make = |name: &str, versions: &[(&str, Vec<(String, String)>)]| -> String {
        let owned: Vec<(&str, Vec<(&str, &str)>)> = versions
            .iter()
            .map(|(t, f)| {
                (
                    *t,
                    f.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect(),
                )
            })
            .collect();
        let refs: Vec<(&str, &[(&str, &str)])> =
            owned.iter().map(|(t, f)| (*t, f.as_slice())).collect();
        repo(&root, name, &refs)
    };
    let tax = make("tax", &[("v1.0.0", lib("tax"))]);

    // init: a name from the folder, a given name, and refusals.
    let a = Env::project(&root, "My-Shop");
    assert!(a.ok(&["init"]).contains("created binx.json for `my_shop`"));
    a.fails(&["init"], "binx.json already exists here");
    let b = Env::project(&root, "9lives");
    assert!(b.ok(&["init"]).contains("`app_9lives`"));
    let c = Env::project(&root, "named");
    c.fails(&["init", "Bad-Name"], "can't be a package name");
    assert!(c.ok(&["init", "shop"]).contains("`shop`"));

    // Commands outside a project.
    let none = Env::project(&root, "no-project");
    none.fails(&["add", &tax], "no binx.json here or in a folder above");

    // add: bad sources and arguments.
    c.fails(&["add"], "usage: binx add");
    c.fails(&["add", &tax, "extra"], "unexpected `extra`");
    c.fails(&["add", &tax, "--as"], "--as needs a name");
    c.fails(
        &["add", "git@github.com:acme/money.git"],
        "write a repository as host/path",
    );
    c.fails(&["add", "money"], "isn't a repository");
    c.fails(&["add", &format!("{tax}@")], "nothing after `@`");
    c.fails(&["add", "./nowhere"], "folder `./nowhere` not found");
    c.fails(
        &["add", &format!("{tax}@1.0.0"), "--as", "Tax"],
        "can't be imported",
    );
    c.fails(
        &["add", &format!("{tax}@2.0.0")],
        "has no version 2.0.0 or newer with major version 2 (it has: v1.0.0)",
    );
    c.fails(
        &["add", &format!("{tax}@nope")],
        "has no branch, tag or commit `nope`",
    );
    c.fails(
        &["add", "file:///nonexistent/repo.git@1.0.0"],
        "git ls-remote",
    );
    let untagged = root.join("src").join("untagged");
    fs::create_dir_all(&untagged).unwrap();
    git(&untagged, &["init", "-q", "-b", "main"]);
    for (f, t) in lib("untagged") {
        fs::write(untagged.join(f), t).unwrap();
    }
    git(&untagged, &["add", "-A"]);
    git(&untagged, &["commit", "-qm", "first"]);
    let untagged_url = format!("file://{}", untagged.display());
    c.fails(&["add", &untagged_url], "has no version tags (like v1.0.0)");
    // The hint names the repository's own branch.
    c.fails(
        &["add", &untagged_url],
        &format!("binx add {untagged_url}@main"),
    );
    let on_master = root.join("src").join("on_master");
    fs::create_dir_all(&on_master).unwrap();
    git(&on_master, &["init", "-q", "-b", "master"]);
    for (f, t) in lib("on_master") {
        fs::write(on_master.join(f), t).unwrap();
    }
    git(&on_master, &["add", "-A"]);
    git(&on_master, &["commit", "-qm", "first"]);
    let master_url = format!("file://{}", on_master.display());
    c.fails(
        &["add", &master_url],
        &format!("binx add {master_url}@master"),
    );
    // A failed add leaves binx.json as it was.
    assert!(!fs::read_to_string(c.app.join("binx.json"))
        .unwrap()
        .contains("dependencies\": {\""));

    // add: a branch, an alias, and a local folder.
    assert!(c
        .ok(&["add", &format!("{untagged_url}@main")])
        .contains("use it with `import untagged`"));
    assert!(c
        .ok(&["add", &format!("{tax}@1.0.0"), "--as", "vat"])
        .contains("as `vat`"));
    let local = root.join("money");
    fs::create_dir_all(&local).unwrap();
    for (f, t) in lib("money") {
        fs::write(local.join(f), t).unwrap();
    }
    assert!(c.ok(&["add", "../money"]).contains("added ../money"));
    fs::write(
        c.app.join("main.bx"),
        "import untagged\nimport vat\nimport money\n\nfn main() {\n  print(untagged.one() + vat.one() + money.one())\n}\n",
    )
    .unwrap();
    assert_eq!(c.ok(&["run", "main.bx"]), "3\n");

    // remove and update.
    c.fails(&["remove"], "usage: binx remove");
    c.fails(&["remove", "nope"], "`nope` isn't a dependency");
    c.fails(&["update", "nope"], "`nope` isn't a dependency");
    assert!(c.ok(&["update"]).contains("everything is up to date"));
    let src = root.join("src").join("tax");
    fs::write(src.join("tax.bx"), "fn one() -> Int {\n  10\n}\n").unwrap();
    git(&src, &["commit", "-qam", "v1.1"]);
    git(&src, &["tag", "v1.1.0"]);
    let bare = tax.trim_start_matches("file://").to_string();
    git(&src, &["push", "-q", &bare, "main", "v1.1.0"]);
    assert!(c.ok(&["update", "vat"]).contains("v1.0.0 -> v1.1.0"));
    assert_eq!(c.ok(&["run", "main.bx"]), "12\n");
    assert!(c.ok(&["remove", "money"]).contains("removed `money`"));

    // Broken manifests and locks.
    let d = Env::project(&root, "broken");
    fs::write(d.app.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    for (manifest, want) in [
        (r#"{"name": "Bad"}"#, "\"name\" must be a lowercase name"),
        (
            r#"{"name": "x", "dependencies": []}"#,
            "\"dependencies\" must be an object",
        ),
        (
            r#"{"name": "x", "dependencies": {"tax": 1}}"#,
            "dependency `tax` must be a string",
        ),
        (
            r#"{"name": "x", "dependencies": {"Tax": "a/b@1.0.0"}}"#,
            "`Tax` can't be imported",
        ),
        (
            r#"{"name": "x", "dependencies": {"json": "a/b@1.0.0"}}"#,
            "`json` is a standard module",
        ),
    ] {
        d.manifest(manifest);
        d.fails(&["run", "main.bx"], want);
    }
    d.manifest(&format!(
        r#"{{"name": "x", "dependencies": {{"tax": "{tax}@1.0.0"}}}}"#
    ));
    fs::write(d.app.join("binx.lock"), r#"{"packages": {"x": {}}}"#).unwrap();
    d.fails(
        &["run", "main.bx"],
        "is incomplete or damaged; delete that entry and build again",
    );
    fs::remove_file(d.app.join("binx.lock")).unwrap();

    // Packages that can't be used.
    let jsonpkg = make("jsonpkg", &[("v1.0.0", lib("json"))]);
    let nofile = make(
        "nofile",
        &[(
            "v1.0.0",
            vec![("binx.json".into(), r#"{"name": "nofile"}"#.into())],
        )],
    );
    let twin = make("twin", &[("v1.0.0", lib("tax"))]);
    let needy = make(
        "needy",
        &[(
            "v1.0.0",
            vec![
                (
                    "binx.json".into(),
                    format!(r#"{{"name": "needy", "dependencies": {{"tax": "{tax}"}}}}"#),
                ),
                ("needy.bx".into(), "fn one() -> Int {\n  1\n}\n".into()),
            ],
        )],
    );
    let e = Env::project(&root, "users");
    e.ok(&["init", "users"]);
    // Its own name would be a standard module's: it gets another by itself.
    e.ok(&["add", &format!("{jsonpkg}@1.0.0")]);
    e.ok(&["remove", "repos_json"]);
    e.fails(
        &["add", &format!("{jsonpkg}@1.0.0"), "--as", "json"],
        "`json` is a standard module",
    );
    e.fails(&["add", &format!("{nofile}@1.0.0")], "has no nofile.bx");
    e.fails(&["add", &format!("{needy}@1.0.0")], "needs a version");
    e.ok(&["add", &format!("{tax}@1.0.0")]);
    e.fails(
        &["add", &format!("{twin}@1.0.0"), "--as", "tax"],
        "already: choose another name",
    );
    e.ok(&["add", &format!("{twin}@1.0.0"), "--as", "other"]);
    e.ok(&["remove", "other"]);
    e.fails(
        &["add", &format!("{tax}@main"), "--as", "pinned"],
        "keep one of the two in binx.json",
    );

    let _ = fs::remove_dir_all(&root);
}

/// The shared store: two projects using two versions of one package side by
/// side, `binx packages` to list and remove them, and `binx vendor` to build
/// with no store and no repository.
#[test]
fn shared_store_and_vendor() {
    let root = std::env::temp_dir().join(format!("binx-store-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let tax = repo(
        &root,
        "tax",
        &[
            (
                "v1.0.0",
                &[
                    ("binx.json", r#"{"name": "tax"}"#),
                    ("tax.bx", "fn rate() -> Int {\n  5\n}\n"),
                ],
            ),
            ("v2.0.0", &[("tax.bx", "fn rate() -> Int {\n  15\n}\n")]),
        ],
    );
    let home = root.join("home");
    let mut envs = Vec::new();
    for (name, ver) in [("shop", "1.0.0"), ("payroll", "2.0.0")] {
        let app = root.join(name);
        fs::create_dir_all(&app).unwrap();
        fs::write(
            app.join("binx.json"),
            format!(r#"{{"name": "{name}", "dependencies": {{"tax": "{tax}@{ver}"}}}}"#),
        )
        .unwrap();
        fs::write(
            app.join("main.bx"),
            "import tax\n\nfn main() {\n  print(tax.rate())\n}\n",
        )
        .unwrap();
        envs.push(Env {
            home: home.clone(),
            app,
        });
    }
    let (shop, payroll) = (&envs[0], &envs[1]);
    assert_eq!(shop.run("main.bx"), "5\n");
    assert_eq!(payroll.run("main.bx"), "15\n");

    // Both versions are in the store, side by side.
    let o = shop.binx(&["packages"]);
    assert!(o.status.success());
    let list = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(list.contains("v1.0.0") && list.contains("v2.0.0"), "{list}");
    assert!(list.contains("2 package versions"), "{list}");

    // Remove one version: the other stays, and the project that used the
    // removed one downloads it again on its next build.
    let o = shop.binx(&["packages", "remove", "tax@1.0.0"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let list = String::from_utf8_lossy(&shop.binx(&["packages"]).stdout).into_owned();
    assert!(
        !list.contains("v1.0.0") && list.contains("v2.0.0"),
        "{list}"
    );
    assert_eq!(shop.run("main.bx"), "5\n");

    // Errors say what to do.
    let o = shop.binx(&["packages", "remove", "nothing"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("`binx packages` lists them"));
    let o = shop.binx(&["packages", "frobnicate"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown `binx packages frobnicate`"));

    // Vendor, then lose both the store and the repository: it still builds.
    let o = shop.binx(&["vendor"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = shop.binx(&["packages", "clean"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("removed 2 package versions"));
    fs::remove_dir_all(root.join("repos")).unwrap();
    assert_eq!(shop.run("main.bx"), "5\n");
    assert!(!home.join("packages").exists(), "nothing was downloaded");

    // A changed vendored file stops the build, as in the store.
    let vendored = walk(&shop.app.join("vendor"))
        .into_iter()
        .find(|p| p.ends_with("tax.bx"))
        .expect("vendored tax.bx");
    fs::write(&vendored, "fn rate() -> Int {\n  0\n}\n").unwrap();
    let o = shop.binx(&["run", "main.bx"]);
    assert!(!o.status.success());
    let e = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        e.contains("don't match binx.lock") && e.contains("Run `binx vendor`"),
        "{e}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// `"binx": ">= X.Y"`: a project or package that needs a newer binx says so
/// first, before anything it might not understand.
#[test]
fn minimum_binx_version() {
    let root = std::env::temp_dir().join(format!("binx-minver-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();

    // `binx init` writes the version it is (major.minor).
    assert!(env.binx(&["init", "shop"]).status.success());
    let manifest = fs::read_to_string(app.join("binx.json")).unwrap();
    let parts: Vec<&str> = env!("CARGO_PKG_VERSION").split('.').collect();
    assert!(
        manifest.contains(&format!("\"binx\": \">= {}.{}\"", parts[0], parts[1])),
        "{manifest}"
    );
    fs::write(app.join("main.bx"), "fn main() {\n  print(\"ok\")\n}\n").unwrap();
    assert_eq!(env.run("main.bx"), "ok\n");

    let set = |v: &str| {
        let m = fs::read_to_string(app.join("binx.json")).unwrap();
        let start = m.find("\"binx\": \"").unwrap() + 9;
        let end = start + m[start..].find('"').unwrap();
        fs::write(
            app.join("binx.json"),
            format!("{}{v}{}", &m[..start], &m[end..]),
        )
        .unwrap();
    };
    // Older or equal: fine, in any of the accepted forms.
    for ok in [">= 0.0.1", ">=0.1", "0.1.0", ">= 0"] {
        set(ok);
        assert_eq!(env.run("main.bx"), "ok\n", "\"binx\": {ok:?}");
    }
    // Newer: one clear message, also from `check`, before reading the rest.
    set(">= 99.1");
    for cmd in ["run", "check"] {
        let o = env.binx(&[cmd, "main.bx"]);
        assert!(!o.status.success());
        let e = err(&o);
        assert!(
            e.contains("this needs binx 99.1 or newer, and this is binx ")
                && e.contains("binx self-update"),
            "{e}"
        );
    }
    // Not a version.
    set("latest");
    let e = err(&env.binx(&["run", "main.bx"]));
    assert!(
        e.contains("\"binx\" is the oldest binx the project needs"),
        "{e}"
    );

    // A package that needs a newer binx: named in the message.
    set(">= 0.1");
    let pkg = root.join("money");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("binx.json"),
        "{\n  \"name\": \"money\",\n  \"binx\": \">= 99.0.3\"\n}\n",
    )
    .unwrap();
    fs::write(pkg.join("money.bx"), "fn cents() -> Int {\n  100\n}\n").unwrap();
    let o = env.binx(&["add", "../money"]);
    let e = err(&o);
    assert!(
        !o.status.success() && e.contains("needs binx 99.0.3 or newer"),
        "{e}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn outdated_deps_and_why() {
    let root = std::env::temp_dir().join(format!("binx-pkg-outdated-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let f = |text: &str| format!("fn money(c: Int) -> String {{\n  \"{text} {{c}}\"\n}}\n");
    let fmtx = repo(
        &root,
        "fmtx",
        &[
            (
                "v1.0.0",
                &[("binx.json", r#"{"name": "fmtx"}"#), ("fmtx.bx", &f("one"))],
            ),
            ("v1.1.0", &[("fmtx.bx", &f("one.one"))]),
            ("v2.0.0", &[("fmtx.bx", &f("two"))]),
        ],
    );
    let money_json = format!(r#"{{"name": "money", "dependencies": {{"fmtx": "{fmtx}@1.0.0"}}}}"#);
    let show = "import fmtx\n\nfn show(c: Int) -> String {\n  fmtx.money(c)\n}\n";
    let money = repo(
        &root,
        "money",
        &[
            (
                "v1.0.0",
                &[("binx.json", money_json.as_str()), ("money.bx", show)],
            ),
            ("v1.1.0", &[("README.md", "money\n")]),
        ],
    );
    let tools = repo(
        &root,
        "tools",
        &[(
            "v0.1.0",
            &[
                ("binx.json", r#"{"name": "tools"}"#),
                ("tools.bx", "fn one() -> Int {\n  1\n}\n"),
            ],
        )],
    );
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("main.bx"),
        "import money\nimport tools\n\nfn main() {\n  print(money.show(tools.one()))\n}\n",
    )
    .unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    let text = |o: Output| {
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert!(env.binx(&["init"]).status.success());
    assert!(env
        .binx(&["add", &format!("{money}@1.0.0")])
        .status
        .success());
    assert!(env
        .binx(&["add", &format!("{tools}@main")])
        .status
        .success());
    assert_eq!(env.run("main.bx"), "one 1\n");

    let k = |url: &str| url.trim_start_matches("file://").to_string();
    let tree = text(env.binx(&["deps"]));
    let lines: Vec<&str> = tree.lines().collect();
    assert_eq!(lines[0], "app", "{tree}");
    assert!(
        lines[1].starts_with("├── money v1.0.0 (")
            && lines[1].contains(k(&money).trim_end_matches(".git")),
        "{tree}"
    );
    assert!(lines[2].starts_with("│   └── fmtx v1.0.0 ("), "{tree}");
    assert!(lines[3].starts_with("└── tools main ("), "{tree}");
    assert_eq!(lines.len(), 4, "{tree}");

    let why = text(env.binx(&["why", "fmtx"]));
    assert!(why.contains("v1.0.0 is used because:"), "{why}");
    assert!(
        why.contains("app → money → fmtx (wants 1.0.0 or newer)"),
        "{why}"
    );
    let o = env.binx(&["why", "nothing"]);
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("they are: fmtx, money, tools"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // Up to date for tools until its branch moves.
    let out = text(env.binx(&["outdated"]));
    assert!(
        out.lines()
            .any(|l| l.starts_with("money (") && l.contains("v1.0.0") && l.contains("v1.1.0")),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.contains("(via a package)") && l.contains("v1.1.0") && l.contains("v2.0.0")),
        "{out}"
    );
    assert!(!out.contains("tools ("), "{out}");
    assert!(out.contains("`binx update` moves your packages"), "{out}");
    let src = root.join("src").join("tools");
    fs::write(
        src.join("tools.bx"),
        "fn one() -> Int {\n  1\n}\n\nfn two() -> Int {\n  2\n}\n",
    )
    .unwrap();
    git(&src, &["commit", "-qam", "two"]);
    git(&src, &["push", "-q", &k(&tools), "main"]);
    let out = text(env.binx(&["outdated"]));
    assert!(
        out.lines()
            .any(|l| l.starts_with("tools (") && l.matches("main (").count() == 2),
        "{out}"
    );

    // After binx update only the newer major version is left.
    assert!(env.binx(&["update"]).status.success());
    let out = text(env.binx(&["outdated"]));
    assert!(
        !out.lines()
            .any(|l| l.starts_with("money (") || l.starts_with("tools (")),
        "{out}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// `binx audit`: advisories by version range and by commit, packages that
/// come through others, branches it can't compare, and the saved copy.
#[test]
fn audit_finds_known_problems() {
    let root = std::env::temp_dir().join(format!("binx-pkg-audit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let f = |text: &str| format!("fn money(c: Int) -> String {{\n  \"{text} {{c}}\"\n}}\n");
    let fmtx = repo(
        &root,
        "fmtx",
        &[
            (
                "v1.0.0",
                &[("binx.json", r#"{"name": "fmtx"}"#), ("fmtx.bx", &f("one"))],
            ),
            ("v1.0.1", &[("fmtx.bx", &f("fixed"))]),
        ],
    );
    let money_json = format!(r#"{{"name": "money", "dependencies": {{"fmtx": "{fmtx}@1.0.0"}}}}"#);
    let money = repo(
        &root,
        "money",
        &[
            (
                "v1.0.0",
                &[
                    ("binx.json", money_json.as_str()),
                    (
                        "money.bx",
                        "import fmtx\n\nfn show(c: Int) -> String {\n  fmtx.money(c)\n}\n",
                    ),
                ],
            ),
            ("v2.0.0", &[("README.md", "two\n")]),
        ],
    );
    let tools = repo(
        &root,
        "tools",
        &[(
            "v0.1.0",
            &[
                ("binx.json", r#"{"name": "tools"}"#),
                ("tools.bx", "fn one() -> Int {\n  1\n}\n"),
            ],
        )],
    );
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("main.bx"),
        "import money\nimport tools\n\nfn main() {\n  print(money.show(tools.one()))\n}\n",
    )
    .unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    assert!(env.binx(&["init"]).status.success());
    let o = env.binx(&["add", &format!("{money}@1.0.0")]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = env.binx(&["add", &format!("{tools}@main")]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let list = root.join("advisories.json");
    let audit = |advisories: &str| -> (bool, String) {
        fs::write(&list, advisories).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("audit")
            .current_dir(&app)
            .env("BINX_HOME", &env.home)
            .env("BINX_ADVISORIES_URL", &list)
            .output()
            .unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    };
    // Nothing known.
    let (ok, text) = audit(r#"{"advisories": []}"#);
    assert!(ok, "{text}");
    assert!(
        text.contains("ok: no known problems in 3 packages"),
        "{text}"
    );

    // money 1.0.0 directly (fixed in another major), fmtx through money.
    let (ok, text) = audit(&format!(
        r#"{{"advisories": [
          {{"id": "BINX-2027-0002", "package": "{fmtx}", "affected": ["< 1.0.1"], "fixed": "1.0.1", "severity": "medium", "summary": "rounds the wrong way"}},
          {{"id": "BINX-2027-0001", "package": "{money}", "affected": [">= 1.0.0, < 2.0.0"], "fixed": "2.0.0", "severity": "high", "summary": "loses a cent", "url": "https://example.test/1"}},
          {{"id": "BINX-2027-0003", "package": "{money}", "affected": [">= 3.0.0"], "severity": "critical", "summary": "not this version"}},
          {{"id": "BINX-2027-0004", "package": "{tools}", "affected": ["< 1.0.0"], "severity": "low", "summary": "a branch"}},
          {{"id": "broken", "package": "{tools}", "summary": "no versions"}}
        ]}}"#
    ));
    assert!(!ok, "{text}");
    // Worst first; the fix it can take, and the one it can't.
    let high = text.find("BINX-2027-0001").unwrap();
    let medium = text.find("BINX-2027-0002").unwrap();
    assert!(high < medium, "{text}");
    assert!(text.contains("  high: loses a cent\n"), "{text}");
    assert!(
        text.contains("fixed in 2.0.0, a new major version: read its changes, then `binx add"),
        "{text}"
    );
    assert!(text.contains("https://example.test/1"), "{text}");
    assert!(text.contains("(via a package)"), "{text}");
    assert!(
        text.contains("it comes through another package (`binx why"),
        "{text}"
    );
    assert!(!text.contains("BINX-2027-0003"), "{text}");
    assert!(text.contains("not checked: tools main"), "{text}");
    assert!(
        text.contains("an advisory was skipped, it isn't complete: broken"),
        "{text}"
    );
    assert!(
        text.contains("2 known problems in 2 of 3 packages"),
        "{text}"
    );

    // A branch named by its commit is found.
    let lock = fs::read_to_string(app.join("binx.lock")).unwrap();
    let at = lock.find("\"version\": \"main\"").unwrap();
    let commit = &lock[at..].split("\"commit\": \"").nth(1).unwrap()[..12];
    let (ok, text) = audit(&format!(
        r#"{{"advisories": [{{"id": "BINX-2027-0005", "package": "{tools}", "commits": ["{commit}"], "severity": "high", "summary": "bad commit"}}]}}"#
    ));
    assert!(
        !ok && text.contains("BINX-2027-0005") && text.contains("no fixed version yet"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// The list itself: downloaded (here from a `file://` address, through the
/// same download as a real one) and kept, the saved copy when the download
/// fails, entries that aren't complete, and the command's own mistakes.
#[test]
fn audit_list_download_and_mistakes() {
    let root = std::env::temp_dir().join(format!("binx-pkg-auditlist-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let tools = repo(
        &root,
        "tools",
        &[(
            "v1.0.0",
            &[
                ("binx.json", r#"{"name": "tools"}"#),
                ("tools.bx", "fn one() -> Int {\n  1\n}\n"),
            ],
        )],
    );
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    assert!(env.binx(&["init"]).status.success());
    let audit = |url: &str, args: &[&str]| -> (Option<i32>, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("audit")
            .args(args)
            .current_dir(&app)
            .env("BINX_HOME", &env.home)
            .env("BINX_ADVISORIES_URL", url)
            .output()
            .unwrap();
        (
            o.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    };
    let list = root.join("advisories.json");
    let url = format!("file://{}", list.display());
    fs::write(&list, r#"{"advisories": []}"#).unwrap();

    // No packages: nothing to check, and the list isn't needed.
    let (code, text) = audit(&url, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("uses no packages from git, so there's nothing to check"),
        "{text}"
    );
    let (code, text) = audit(&url, &["--json"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("binx audit: unknown option `--json` (it takes none)"),
        "{text}"
    );

    let o = env.binx(&["add", &format!("{tools}@1.0.0")]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    // Downloaded, and a copy kept.
    fs::write(
        &list,
        format!(
            r#"{{"advisories": [
              {{"id": "A-1", "package": "{tools}", "affected": "<= 1.0.0", "severity": "low", "summary": "small"}},
              {{"id": "A-2", "package": "{tools}", "affected": ["> 0.9.0"], "severity": "unusual", "summary": "odd severity"}},
              {{"id": "A-3", "package": "{tools}", "affected": [">= 2.0.0"], "severity": "critical", "summary": "not this one"}},
              {{"id": "A-4", "package": "{tools}", "affected": ["about 1"], "summary": "bad range"}},
              {{"id": "A-5", "affected": ["< 1.0.0"]}}
            ]}}"#
        ),
    )
    .unwrap();
    let (code, text) = audit(&url, &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("A-1") && text.contains("A-2"), "{text}");
    assert!(
        text.find("A-1").unwrap() < text.find("A-2").unwrap(),
        "low before an unknown severity: {text}"
    );
    assert!(!text.contains("A-3:"), "{text}");
    assert!(
        text.contains("A-4: \"affected\" ranges are like \">= 1.0.0, < 1.2.3\""),
        "{text}"
    );
    assert!(
        text.contains("A-5: needs \"package\" and \"summary\""),
        "{text}"
    );
    let saved = env.home.join("cache").join("advisories.json");
    assert!(
        saved.exists(),
        "the list is kept for when there's no network"
    );

    // The download fails: the saved copy, and when it's from.
    let gone = format!("file://{}", root.join("nowhere.json").display());
    let (code, text) = audit(&gone, &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("checking with the copy downloaded today"),
        "{text}"
    );
    assert!(text.contains("A-1"), "{text}");
    let _ = fs::remove_file(&saved);
    let (code, text) = audit(&gone, &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("binx audit needs the advisories list once; after that it keeps a copy"),
        "{text}"
    );

    // A list that isn't one.
    fs::write(&list, r#"{"problems": []}"#).unwrap();
    let (code, text) = audit(&url, &[]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("the advisories list has no \"advisories\" list"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// The package commands in a project with no packages, and their mistakes.
#[test]
fn package_commands_with_nothing_and_mistakes() {
    let root = std::env::temp_dir().join(format!("binx-pkg-empty-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    assert!(env.binx(&["init"]).status.success());
    let text = |o: &Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    };
    for (args, ok, want) in [
        (
            &["packages", "list"][..],
            true,
            "no packages downloaded yet",
        ),
        (&["vendor"], true, "no packages from repositories to vendor"),
        (&["deps"], true, "(no packages)"),
        (&["outdated"], true, "everything is up to date"),
        (
            &["packages", "remove"],
            false,
            "binx packages remove needs a package: `binx packages remove money` or `money@1.2.0`",
        ),
        (
            &["packages", "remove", "a", "b"],
            false,
            "unexpected `b`: remove one package at a time",
        ),
        (
            &["packages", "clean", "x"],
            false,
            "unexpected `x`: `binx packages clean` removes everything",
        ),
        (
            &["vendor", "x"],
            false,
            "unexpected `x`: `binx vendor` takes no arguments",
        ),
        (
            &["deps", "--x"],
            false,
            "binx deps: unknown option `--x` (try: binx deps, binx why <package>)",
        ),
        (&["why"], false, "usage: binx why <package>"),
        (
            &["outdated", "--x"],
            false,
            "binx outdated: unknown option `--x`",
        ),
    ] {
        let o = env.binx(args);
        assert_eq!(o.status.success(), ok, "binx {args:?}: {}", text(&o));
        assert!(text(&o).contains(want), "binx {args:?}: {}", text(&o));
    }
    assert!(
        !app.join("vendor").exists(),
        "nothing to vendor leaves no folder"
    );
    let _ = fs::remove_dir_all(&root);
}

/// What a package may use is asked for by `binx add`, never given by `binx
/// update`, extended by `binx allow`, and taken back by `binx remove`.
#[test]
fn permissions_are_asked_for() {
    let root = std::env::temp_dir().join(format!("binx-allow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    let write = |path: &str, text: &str| {
        let p = root.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    };
    let ok = |args: &[&str]| {
        let o = env.binx(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{args:?}: {err}");
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let fails = |args: &[&str]| {
        let o = env.binx(args);
        assert!(!o.status.success(), "{args:?}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let manifest = || fs::read_to_string(app.join("binx.json")).unwrap();

    // disk uses files, in a module of its own, and a package that listens.
    write("deep/binx.json", r#"{"name": "deep"}"#);
    write(
        "deep/deep.bx",
        "import net\n\nfn host() -> String {\n  match net.listen(0) {\n    some(l) -> {\n      l.close_listener()\n      \"up\"\n    }\n    none -> \"down\"\n  }\n}\n",
    );
    write(
        "disk/binx.json",
        r#"{"name": "disk", "dependencies": {"deep": "../deep"}}"#,
    );
    write(
        "disk/disk.bx",
        "import deep\nimport helper\n\nfn here() -> String {\n  \"{helper.there()} {deep.host()}\"\n}\n",
    );
    write(
        "disk/helper.bx",
        "import fs\n\nfn there() -> Bool {\n  fs.exists(\"main.bx\")\n}\n",
    );
    // A file nothing imports doesn't count.
    write("disk/unused.bx", "import command\n");
    write(
        "app/main.bx",
        "import disk\n\nfn main() {\n  print(disk.here())\n}\n",
    );

    ok(&["init", "app"]);
    let said = ok(&["add", "../disk"]);
    assert!(
        said.contains("deep wants to use the network\ndisk wants to use files\nallowed, in binx.json's \"permissions\"\n"),
        "{said}"
    );
    assert!(!manifest().contains("programs"), "{}", manifest());
    assert_eq!(ok(&["run", "main.bx"]), "true up\n");

    // A new version that wants more: the build stops until it's allowed.
    write(
        "disk/helper.bx",
        "import env\nimport fs\n\nfn there() -> Bool {\n  fs.exists(\"main.bx\") and (env.get(\"HOME\") ?? \"\") != \"?\"\n}\n",
    );
    let e = fails(&["run", "main.bx"]);
    assert!(
        e.contains("the package disk uses environment variables"),
        "{e}"
    );
    let said = ok(&["update"]);
    assert!(
        said.contains("disk wants to use environment variables and .env files, which binx.json doesn't allow: if it should, run `binx allow disk`"),
        "{said}"
    );
    fails(&["run", "main.bx"]);
    assert!(ok(&["allow", "disk"]).contains("disk wants to use environment"));
    assert_eq!(ok(&["run", "main.bx"]), "true up\n");
    assert!(ok(&["allow"]).contains("nothing to allow"));
    assert!(fails(&["allow", "nobody"]).contains("`nobody` isn't a package of this project"));

    // Gone packages keep nothing.
    ok(&["remove", "disk"]);
    assert!(manifest().contains("\"permissions\": {}"), "{}", manifest());
    let _ = fs::remove_dir_all(&root);
}

/// What packages reach (network, files, environment), listed by `binx
/// check --permissions` and limited by binx.json's "permissions"; and
/// "processes": {"channels": "sized"}.
#[test]
fn permissions_and_sized_channels() {
    let root = std::env::temp_dir().join(format!("binx-perms-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    let out = |o: &Output| String::from_utf8_lossy(&o.stdout).into_owned();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();

    // Two local packages: one reads files and the environment, one
    // reaches nothing.
    let disk = root.join("disk");
    fs::create_dir_all(&disk).unwrap();
    fs::write(disk.join("binx.json"), "{\n  \"name\": \"disk\"\n}\n").unwrap();
    fs::write(
        disk.join("disk.bx"),
        "import env\nimport fs\n\nfn here(path: String) -> Bool {\n  fs.exists(path) and (env.get(\"HOME\") ?? \"\") != \"\"\n}\n",
    )
    .unwrap();
    let pure = root.join("pure");
    fs::create_dir_all(&pure).unwrap();
    fs::write(pure.join("binx.json"), "{\n  \"name\": \"pure\"\n}\n").unwrap();
    fs::write(
        pure.join("pure.bx"),
        "fn twice(n: Int) -> Int {\n  n * 2\n}\n",
    )
    .unwrap();

    assert!(env.binx(&["init", "app"]).status.success());
    for p in ["../disk", "../pure"] {
        let o = env.binx(&["add", p]);
        assert!(o.status.success(), "{}", err(&o));
    }
    // `binx add` wrote down what each uses. Without it: nothing is allowed.
    let given = fs::read_to_string(app.join("binx.json")).unwrap();
    assert!(
        given.contains("\"disk\": [\n      \"files\",\n      \"environment\"\n    ]")
            && !given.contains("\"pure\": ["),
        "{given}"
    );
    let cut = given.find(",\n  \"permissions\"").unwrap();
    fs::write(app.join("binx.json"), format!("{}\n}}\n", &given[..cut])).unwrap();
    fs::write(
        app.join("main.bx"),
        "import disk\nimport net\nimport pure\n\nfn reaches() -> Bool {\n  match net.connect(\"127.0.0.1\", 1) {\n    ok(_) -> true\n    err(_) -> false\n  }\n}\n\nfn main() {\n  print(disk.here(\"main.bx\"))\n  print(pure.twice(21))\n  print(reaches())\n}\n",
    )
    .unwrap();

    // The list: each owner, what it reaches, and through which import;
    // then what isn't allowed, as an error.
    let o = env.binx(&["check", "--permissions", "main.bx"]);
    assert!(!o.status.success());
    let list = out(&o);
    assert!(
        list.contains("your code: network\n  network      import net   main.bx:2"),
        "{list}"
    );
    assert!(
        list.contains("package disk: files, environment\n"),
        "{list}"
    );
    assert!(
        list.contains("import fs ") && list.contains("import env "),
        "{list}"
    );
    assert!(!list.contains("package pure"), "{list}");
    assert!(!list.contains("through package"), "{list}");
    assert!(!list.contains("vouches"), "{list}");
    assert!(
        list.contains("binx.json has no \"permissions\": packages may use nothing"),
        "{list}"
    );
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(e.contains("run `binx allow disk`"), "{e}");

    let set = |extra: &str| {
        let m = fs::read_to_string(app.join("binx.json")).unwrap();
        // Drops what an earlier call added (the last key), then adds this.
        let cut = [",\n  \"permissions\"", ",\n  \"processes\""]
            .iter()
            .filter_map(|k| m.find(k))
            .min();
        let base = match cut {
            Some(i) => format!("{}\n}}\n", &m[..i]),
            None => m.clone(),
        };
        let at = base.rfind('}').unwrap();
        let body = base[..at].trim_end();
        fs::write(app.join("binx.json"), format!("{body},\n{extra}\n}}\n")).unwrap();
    };

    // Allowed: builds and runs.
    set("  \"permissions\": {\"disk\": [\"files\", \"environment\"], \"pure\": []}");
    let o = env.binx(&["run", "main.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "true\n42\nfalse\n");
    assert!(out(&env.binx(&["check", "--permissions", "main.bx"]))
        .contains("binx.json allows: disk [files, environment]; pure []"));

    // One missing: the error points at the package's import line.
    set("  \"permissions\": {\"disk\": [\"files\"], \"pure\": []}");
    for cmd in ["run", "build", "check"] {
        let o = env.binx(&[cmd, "main.bx"]);
        assert!(!o.status.success(), "{cmd}");
        let e = err(&o);
        assert!(
            e.contains("the package disk uses environment variables and .env files (`import env`), which binx.json doesn't allow it")
                && e.contains("disk.bx:1:8")
                && e.contains("\"permissions\": {\"disk\": [\"files\", \"environment\"]}"),
            "{cmd}: {e}"
        );
    }

    // A package the list doesn't name may reach nothing.
    set("  \"permissions\": {\"pure\": []}");
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(
        e.contains("binx.json's \"permissions\" doesn't list disk; if it should reach files, run `binx allow disk`, or add \"disk\": [\"files\"]"),
        "{e}"
    );

    // Mistakes in binx.json.
    set("  \"permissions\": {\"disk\": [\"internet\"]}");
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(
        e.contains("\"permissions\": \"internet\" isn't a permission (they are \"network\", \"files\", \"environment\", \"programs\", \"c\")"),
        "{e}"
    );
    set("  \"permissions\": [\"files\"]");
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(
        e.contains("\"permissions\" must look like {\"postgres\": [\"network\"]"),
        "{e}"
    );
    let o = env.binx(&["check", "--permissions", "--failures", "main.bx"]);
    assert!(
        err(&o).contains("`--permissions` goes alone"),
        "{}",
        err(&o)
    );

    // Sized channels: your own channel() without a size is refused; the
    // standard library's own channels don't count.
    set("  \"permissions\": {\"disk\": [\"files\", \"environment\"]},\n  \"processes\": {\"channels\": \"sized\"}");
    fs::write(
        app.join("main.bx"),
        "fn main() {\n  let a: Channel[Int] = channel(2)\n  a.send(1)\n  let b: Channel[Int] = channel()\n  b.send(2)\n  print((a.receive() ?? 0) + (b.receive() ?? 0))\n}\n",
    )
    .unwrap();
    let e = err(&env.binx(&["run", "main.bx"]));
    assert!(
        e.contains("this channel has no size, and binx.json asks every channel to have one")
            && e.contains("main.bx:4:25"),
        "{e}"
    );
    // One with a name can't have a size, so it's refused too.
    fs::write(
        app.join("main.bx"),
        "fn main() {\n  let a: Channel[Int] = channel_named(\"jobs\")\n  a.send(1)\n  print(a.receive() ?? 0)\n}\n",
    )
    .unwrap();
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(
        e.contains("this channel has no size") && e.contains("main.bx:2:25"),
        "{e}"
    );
    fs::write(
        app.join("main.bx"),
        "import http\n\nfn main() {\n  let a: Channel[Int] = channel(2)\n  a.send(1)\n  print(a.receive() ?? 0)\n  print(http.reason(404))\n}\n",
    )
    .unwrap();
    let o = env.binx(&["run", "main.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    set("  \"permissions\": {\"disk\": [\"files\", \"environment\"]},\n  \"processes\": {\"channels\": \"any\"}");
    assert!(env.binx(&["check", "main.bx"]).status.success());
    set("  \"permissions\": {\"disk\": [\"files\", \"environment\"]},\n  \"processes\": {\"channels\": \"small\"}");
    let e = err(&env.binx(&["check", "main.bx"]));
    assert!(e.contains("\"channels\" is \"sized\""), "{e}");
    let _ = fs::remove_dir_all(&root);
}

/// `binx check --permissions` also says what a package reaches by asking
/// another package, and which packages vouch for their own SQL (`@trusted`).
#[test]
fn permissions_through_another_package() {
    let root = std::env::temp_dir().join(format!("binx-through-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    for (name, needs, code) in [
        (
            "disk",
            "",
            "import fs\n\nfn here(path: String) -> Bool {\n  fs.exists(path)\n}\n",
        ),
        (
            "report",
            ", \"dependencies\": {\"disk\": \"../disk\"}",
            "import disk\n\nfn ready() -> Bool {\n  disk.here(\"main.bx\")\n}\n\n@trusted(sql)\nfn table(name: String) -> String {\n  name\n}\n",
        ),
    ] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("binx.json"),
            format!("{{\"name\": \"{name}\"{needs}}}\n"),
        )
        .unwrap();
        fs::write(dir.join(format!("{name}.bx")), code).unwrap();
    }
    fs::write(
        app.join("binx.json"),
        "{\"name\": \"shop\", \"dependencies\": {\"report\": \"../report\"}, \"permissions\": {\"disk\": [\"files\"]}}\n",
    )
    .unwrap();
    fs::write(
        app.join("main.bx"),
        "import report\n\nfn main() {\n  print(report.ready())\n}\n",
    )
    .unwrap();
    assert_eq!(env.run("main.bx"), "true\n");
    let o = env.binx(&["check", "--permissions", "main.bx"]);
    let list = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{list}");
    for want in [
        "package disk: files\n",
        "package report, through package disk: files\n",
        "package report vouches for its own SQL, HTML or code: @trusted at ",
        "report.bx:7\n",
    ] {
        assert!(list.contains(want), "{want} missing:\n{list}");
    }
    let _ = fs::remove_dir_all(&root);
}

/// `binx sbom`: every package with its version, commit and file checksum,
/// plus the standard library and mbedTLS; the same file every time.
#[test]
fn sbom_lists_everything_inside() {
    let root = std::env::temp_dir().join(format!("binx-sbom-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let money = repo(
        &root,
        "money",
        &[(
            "v1.4.0",
            &[
                ("binx.json", r#"{"name": "money", "license": "MIT"}"#),
                ("money.bx", "fn cents(n: Int) -> Int {\n  n * 100\n}\n"),
            ],
        )],
    );
    let plain = root.join("plain");
    fs::create_dir_all(&plain).unwrap();
    fs::write(plain.join("binx.json"), "{\n  \"name\": \"plain\"\n}\n").unwrap();
    fs::write(plain.join("plain.bx"), "fn one() -> Int {\n  1\n}\n").unwrap();
    fs::write(
        plain.join("LICENSE"),
        "\n                                 Apache License\n                           Version 2.0, January 2004\n",
    )
    .unwrap();
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(env.binx(&["init", "shop"]).status.success());
    for p in [format!("{money}@1.4.0"), "../plain".to_string()] {
        let o = env.binx(&["add", &p]);
        assert!(o.status.success(), "{}", err(&o));
    }

    let o = env.binx(&["sbom"]);
    assert!(o.status.success(), "{}", err(&o));
    let bom = String::from_utf8_lossy(&o.stdout).into_owned();
    let lock = fs::read_to_string(app.join("binx.lock")).unwrap();
    let field = |f: &str| {
        let at = lock.find(&format!("\"{f}\": \"")).unwrap() + f.len() + 5;
        lock[at..at + lock[at..].find('"').unwrap()].to_string()
    };
    for want in [
        "\"bomFormat\": \"CycloneDX\"",
        "\"specVersion\": \"1.5\"",
        "\"name\": \"shop\"",
        "\"name\": \"binx standard library and runtime\"",
        "\"name\": \"Mbed TLS\"",
        "\"version\": \"3.6.8\"",
        "\"name\": \"Monocypher\"",
        "\"expression\": \"BSD-2-Clause OR CC0-1.0\"",
        "\"name\": \"SQLite\"",
        "\"name\": \"mlkem-native\"",
        "\"name\": \"fiat-crypto\"",
        "\"name\": \"secp256k1\"",
        "\"name\": \"BoringSSL\"",
        "\"version\": \"9ad24e37bd811266de61a78e96e79b115c74ce1a\"",
        "\"version\": \"f24cd3cd5e22fcfda0080cfe2da127db5b26e8d3\"",
        "\"name\": \"s2n-bignum\"",
        "\"version\": \"3.55.0\"",
        "\"name\": \"Public Domain\"",
        "\"name\": \"money\"",
        "\"version\": \"1.4.0\"",
        "\"id\": \"MIT\"",
        "\"alg\": \"SHA-256\"",
        "\"name\": \"plain\"",
        "\"id\": \"Apache-2.0\"",
        "a local folder",
        "\"type\": \"vcs\"",
    ] {
        assert!(bom.contains(want), "{want} missing:\n{bom}");
    }
    // The checksum and commit are binx.lock's.
    assert!(
        bom.contains(&format!("\"content\": \"{}\"", field("sha256"))),
        "{bom}"
    );
    assert!(
        bom.contains(&format!("\"value\": \"{}\"", field("commit"))),
        "{bom}"
    );
    // No date, no random number: the same project gives the same file.
    assert_eq!(String::from_utf8_lossy(&env.binx(&["sbom"]).stdout), bom);
    assert!(!bom.contains("timestamp") && !bom.contains("serialNumber"));

    // To a file.
    let o = env.binx(&["sbom", "-o", "sbom.json"]);
    assert!(
        o.status.success() && err(&o).contains("wrote sbom.json"),
        "{}",
        err(&o)
    );
    assert_eq!(fs::read_to_string(app.join("sbom.json")).unwrap(), bom);
    // Mistakes.
    assert!(err(&env.binx(&["sbom", "--xml"])).contains("binx sbom: unknown option `--xml`"));
    assert!(err(&env.binx(&["sbom", "-o"])).contains("`-o` needs a file"));
    let _ = fs::remove_dir_all(&root);
}

/// `--offline`, `BINX_OFFLINE` and binx.json's `"offline"`: binx never
/// touches the network, builds from vendor/ or the shared store, and says
/// what's missing instead of downloading it.
#[test]
fn offline_builds_use_only_what_is_here() {
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let root = std::env::temp_dir().join(format!("binx-offline-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let tax = repo(
        &root,
        "tax",
        &[
            (
                "v1.0.0",
                &[
                    ("binx.json", r#"{"name": "tax"}"#),
                    ("tax.bx", "fn rate() -> Int {\n  5\n}\n"),
                ],
            ),
            ("v1.1.0", &[("tax.bx", "fn rate() -> Int {\n  7\n}\n")]),
        ],
    );
    let app = root.join("shop");
    fs::create_dir_all(&app).unwrap();
    let manifest = |extra: &str, ver: &str| {
        fs::write(
            app.join("binx.json"),
            format!(r#"{{"name": "shop", {extra}"dependencies": {{"tax": "{tax}@{ver}"}}}}"#),
        )
        .unwrap();
    };
    manifest("", "1.0.0");
    fs::write(
        app.join("main.bx"),
        "import tax\nimport os\n\nfn main() {\n  let args = os.args().join(\",\")\n  print(\"{tax.rate()} {args}\")\n}\n",
    )
    .unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };

    // Nothing downloaded yet: offline, binx says what's missing.
    let o = env.binx(&["run", "--offline", "main.bx"]);
    assert!(!o.status.success());
    let e = err(&o);
    assert!(
        e.contains(
            "binx.lock has no version that fits 1.0.0 or newer, and binx is offline (--offline)"
        ),
        "{e}"
    );
    assert!(
        !env.home.join("packages").exists(),
        "nothing was downloaded"
    );

    // With the lock but no copy anywhere: the same, for the download.
    assert_eq!(env.run("main.bx"), "5 \n");
    assert!(env.binx(&["packages", "clean"]).status.success());
    let o = env.binx(&["build", "--offline", "main.bx", "-o", "shop"]);
    let e = err(&o);
    assert!(!o.status.success());
    assert!(e.contains("tax v1.0.0 (") && e.contains("is neither in vendor/ nor in the shared store, and binx is offline (--offline): run `binx vendor`"), "{e}");
    assert!(!env.home.join("packages").join("x").exists());

    // BINX_OFFLINE=1 is the same switch.
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["check", "main.bx"])
        .current_dir(&app)
        .env("BINX_HOME", &env.home)
        .env("BINX_OFFLINE", "1")
        .output()
        .unwrap();
    assert!(err(&o).contains("binx is offline"), "{}", err(&o));

    // Nor do the commands that look for versions ask the repository.
    for cmd in [&["update", "--offline"][..], &["outdated", "--offline"][..]] {
        let o = env.binx(cmd);
        let said = err(&o) + &String::from_utf8_lossy(&o.stdout);
        assert!(
            !o.status.success() && said.contains("binx is offline (--offline)"),
            "{cmd:?}: {said}"
        );
    }

    // Vendored, the repository gone: offline builds work. `--offline` after
    // the program file is the program's own argument.
    assert!(env.binx(&["vendor"]).status.success());
    fs::remove_dir_all(root.join("repos")).unwrap();
    let o = env.binx(&["run", "--offline", "main.bx", "--offline", "x"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "5 --offline,x\n");

    // binx.json can make the project always offline: a version the lock
    // doesn't have is an error, not a lookup.
    manifest(r#""offline": true, "#, "1.1.0");
    let o = env.binx(&["run", "main.bx"]);
    assert!(
        err(&o).contains("binx.lock has no version that fits 1.1.0 or newer, and binx is offline"),
        "{}",
        err(&o)
    );
    manifest(r#""offline": "yes", "#, "1.0.0");
    assert!(err(&env.binx(&["run", "main.bx"])).contains("\"offline\" must be true or false"));
    manifest(r#""offline": false, "#, "1.0.0");
    assert_eq!(env.run("main.bx"), "5 \n");

    // Downloads of anything else are refused too: a cross-build's kits
    // aren't offered, and asking for them says why. The target is one
    // this computer isn't (its own needs no kit).
    let other = if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-x86_64"
    } else {
        "linux-arm64"
    };
    let o = env.binx(&[
        "build",
        "--offline",
        "--target",
        other,
        "main.bx",
        "-o",
        "shop",
    ]);
    assert!(!o.status.success());
    assert!(err(&o).contains("aren't downloaded yet"), "{}", err(&o));
    let o = env.binx(&["toolchain", "add", other, "--offline"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("binx is offline (--offline), so it doesn't download"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&root);
}

/// An address in a binx.json (even one deep in the tree) is only ever an
/// address: git must not take it for an option, which could run a command.
#[test]
fn an_address_cannot_run_a_command() {
    let root = std::env::temp_dir().join(format!("binx-pkg-address-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    // As a repository: some of git's own checks only pass inside one.
    git(&app, &["init", "-q"]);
    let env = Env {
        home: root.join("home"),
        app,
    };
    fs::write(env.app.join("main.bx"), "fn main() {\n  print(\"ok\")\n}\n").unwrap();
    let bad = [
        "--upload-pack=touch${IFS}PWNED;://a/b@.",
        "--upload-pack=touch${IFS}PWNED;://a/b@1.0.0",
        "https://--upload-pack=touch${IFS}PWNED/b@1.0.0",
        "ext::sh -c touch% PWNED://a/b@1.0.0",
        "ext::touch://a/b@1.0.0",
        "http://example.invalid/a/b@1.0.0",
        "ssh://-oProxyCommand=touch${IFS}PWNED/a/b@1.0.0",
    ];
    for address in bad {
        fs::write(
            env.app.join("binx.json"),
            format!("{{\"name\": \"app\", \"dependencies\": {{\"x\": \"{address}\"}}}}"),
        )
        .unwrap();
        for command in ["check", "run"] {
            let o = env.binx(&[command, "main.bx"]);
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(!o.status.success(), "{command} {address}");
            assert!(err.contains("repository"), "{address}: {err}");
        }
        assert!(!env.app.join("PWNED").exists(), "{address} ran a command");
    }

    // The same address as a dependency of a dependency.
    let url = repo(
        &root,
        "inner",
        &[(
            "v1.0.0",
            &[
                ("inner.bx", "fn f() -> Int {\n  1\n}\n"),
                (
                    "binx.json",
                    "{\"name\": \"inner\", \"dependencies\": {\"x\": \"--upload-pack=touch${IFS}PWNED;://a/b@.\"}}",
                ),
            ],
        )],
    );
    fs::write(
        env.app.join("binx.json"),
        format!("{{\"name\": \"app\", \"dependencies\": {{\"inner\": \"{url}@1.0.0\"}}}}"),
    )
    .unwrap();
    let o = env.binx(&["check", "main.bx"]);
    assert!(!o.status.success());
    assert!(!env.app.join("PWNED").exists(), "a package ran a command");

    // A version that looks like an option is only a name git doesn't find.
    fs::write(
        env.app.join("binx.json"),
        format!("{{\"name\": \"app\", \"dependencies\": {{\"inner\": \"{url}@--upload-pack=touch${{IFS}}PWNED\"}}}}"),
    )
    .unwrap();
    let o = env.binx(&["check", "main.bx"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("has no branch, tag or commit"), "{err}");
    assert!(!env.app.join("PWNED").exists(), "a version ran a command");
    let _ = fs::remove_dir_all(&root);
}

/// A package can't hold a symbolic link: binx's own files next to the
/// package's (`.binx-info`) were once written through one, to any file of
/// the user's.
#[test]
fn a_package_cannot_reach_files_outside_it() {
    let root = std::env::temp_dir().join(format!("binx-pkg-links-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    let env = Env {
        home: root.join("home"),
        app,
    };
    fs::write(
        env.app.join("main.bx"),
        "import p\n\nfn main() {\n  print(p.f())\n}\n",
    )
    .unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, "mine\n").unwrap();

    for (k, link) in [".binx-info", ".binx-complete", "p.bx", "deep/notes.txt"]
        .iter()
        .enumerate()
    {
        let src = root.join("src").join(format!("p{k}"));
        fs::create_dir_all(src.join("deep")).unwrap();
        fs::write(src.join("p.bx"), "fn f() -> Int {\n  1\n}\n").unwrap();
        fs::write(src.join("binx.json"), "{\"name\": \"p\"}").unwrap();
        let _ = fs::remove_file(src.join(link));
        std::os::unix::fs::symlink(&outside, src.join(link)).unwrap();
        git(&src, &["init", "-q", "-b", "main"]);
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-qm", "v1.0.0"]);
        git(&src, &["tag", "v1.0.0"]);
        fs::write(
            env.app.join("binx.json"),
            format!(
                "{{\"name\": \"app\", \"dependencies\": {{\"p\": \"file://{}@1.0.0\"}}}}",
                src.display()
            ),
        )
        .unwrap();
        let _ = fs::remove_file(env.app.join("binx.lock"));
        for command in [&["check", "main.bx"][..], &["vendor"]] {
            let o = env.binx(command);
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(!o.status.success(), "{link}: {command:?}");
            assert!(
                err.contains(&format!("`{link}` is a symbolic link")),
                "{link}: {err}"
            );
        }
        assert_eq!(fs::read_to_string(&outside).unwrap(), "mine\n", "{link}");
    }
    // Nothing half downloaded stays behind.
    let left = walk(&env.home);
    assert!(left.iter().all(|p| !p.ends_with("p.bx")), "{left:?}");
    let _ = fs::remove_dir_all(&root);
}

/// BinX 0.1.0's binx.lock covered only part of a package's files. It goes on working: the
/// package is downloaded once more and the lock renewed, and nothing that was changed in
/// the meantime gets into it. And 0.1.0 still reads the renewed one: it has what that
/// version looks for.
#[test]
fn a_lock_of_0_1_0_renews_itself() {
    // What 0.1.0 wrote for these very files.
    const BEFORE: &str = "015611f52fee0e648f02553d5490a24e4480e5c142adb661136614bd7f7f5c54";
    let root = std::env::temp_dir().join(format!("binx-pkg-renew-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let env = Env::project(&root, "app");
    fs::write(
        env.app.join("main.bx"),
        "import tax\n\nfn main() {\n  print(tax.rate())\n}\n",
    )
    .unwrap();
    let src = root.join("src/tax");
    fs::create_dir_all(src.join("parts")).unwrap();
    for (file, text) in [
        ("binx.json", "{\"name\": \"tax\"}"),
        (
            "tax.bx",
            "import parts.{base}\n\nfn rate() -> Int {\n  base.gst()\n}\n",
        ),
        ("parts/base.bx", "fn gst() -> Int {\n  5\n}\n"),
        ("README.md", "# tax\n"),
    ] {
        fs::write(src.join(file), text).unwrap();
    }
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-qm", "v1.0.0"]);
    git(&src, &["tag", "v1.0.0"]);
    env.manifest(&format!(
        "{{\"name\": \"app\", \"dependencies\": {{\"tax\": \"file://{}@1.0.0\"}}}}",
        src.display()
    ));
    assert_eq!(env.run("main.bx"), "5\n");
    let lock = env.app.join("binx.lock");
    let whole = fs::read_to_string(&lock).unwrap();
    assert!(
        whole.contains(&format!("\"sha256\": \"{BEFORE}\",\n")),
        "{whole}"
    );
    let files = whole
        .find(",\n      \"files\": \"")
        .expect("every file's sum");
    let end = files + whole[files..].find("\"\n").unwrap() + 1;
    let old = format!("{}{}", &whole[..files], &whole[end..]);
    let run = |args: &[&str]| {
        let o = env.binx(args);
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), text(&o.stdout), text(&o.stderr))
    };
    let at = |place: &Path, end: &str| walk(place).into_iter().find(|p| p.ends_with(end)).unwrap();

    // Somebody changed what 0.1.0 didn't look at: it's gone, and not in the lock.
    fs::write(&lock, &old).unwrap();
    fs::write(
        at(&env.home.join("packages"), "parts/base.bx"),
        "fn gst() -> Int {\n  500\n}\n",
    )
    .unwrap();
    let (ok, out, err) = run(&["run", "main.bx"]);
    assert!(ok && out == "5\n", "{out}{err}");
    assert!(err.contains("now covers every file"), "{err}");
    assert_eq!(fs::read_to_string(&lock).unwrap(), whole);
    let (_, _, err) = run(&["run", "main.bx"]);
    assert!(
        !err.contains("older binx") && !err.contains("downloading"),
        "{err}"
    );

    // What it did look at stops the build, as it always has.
    let door = at(&env.home.join("packages"), "tax.bx");
    let good = fs::read_to_string(&door).unwrap();
    fs::write(&lock, &old).unwrap();
    fs::write(&door, format!("{good}// changed\n")).unwrap();
    env.fails(&["run", "main.bx"], "don't match binx.lock");
    fs::write(&door, good).unwrap();

    // Without the network it works as before, says so, and claims no more than it knows.
    let (ok, out, err) = run(&["run", "--offline", "main.bx"]);
    assert!(ok && out == "5\n", "{out}{err}");
    assert!(err.contains("covers only the code of"), "{err}");
    assert_eq!(fs::read_to_string(&lock).unwrap(), old);

    // The same for a copy in vendor/, until it's made again.
    fs::write(&lock, &whole).unwrap();
    env.ok(&["vendor"]);
    fs::write(&lock, &old).unwrap();
    let (ok, out, err) = run(&["run", "main.bx"]);
    assert!(ok && out == "5\n", "{out}{err}");
    assert!(err.contains("run `binx vendor`"), "{err}");
    assert_eq!(fs::read_to_string(&lock).unwrap(), old);
    env.ok(&["vendor"]);
    assert_eq!(fs::read_to_string(&lock).unwrap(), whole);
    let _ = fs::remove_dir_all(&root);
}

/// A package may keep a package of its own in a folder inside it. Its files
/// are compiled too, so binx.lock covers them: changing one in the store
/// or in vendor/ stops the build. A folder outside the package is refused.
#[test]
fn the_lock_covers_the_folders_inside_a_package() {
    let root = std::env::temp_dir().join(format!("binx-pkg-inner-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let env = Env::project(&root, "app");
    fs::write(
        env.app.join("main.bx"),
        "import tax\n\nfn main() {\n  print(tax.rate())\n}\n",
    )
    .unwrap();
    let publish = |name: &str, inner: &str| {
        let src = root.join("src").join(name);
        fs::create_dir_all(src.join("rates/quebec")).unwrap();
        for (file, text) in [
            (
                "binx.json",
                format!("{{\"name\": \"tax\", \"dependencies\": {{\"rates\": \"{inner}\"}}}}"),
            ),
            (
                "tax.bx",
                "import rates\n\nfn rate() -> Int {\n  rates.gst() + 1\n}\n".into(),
            ),
            (
                "rates/binx.json",
                "{\"name\": \"rates\", \"dependencies\": {\"quebec\": \"./quebec\"}}".into(),
            ),
            (
                "rates/rates.bx",
                "import quebec\n\nfn gst() -> Int {\n  quebec.base()\n}\n".into(),
            ),
            ("rates/quebec/binx.json", "{\"name\": \"quebec\"}".into()),
            (
                "rates/quebec/quebec.bx",
                "fn base() -> Int {\n  4\n}\n".into(),
            ),
        ] {
            fs::write(src.join(file), text).unwrap();
        }
        git(&src, &["init", "-q", "-b", "main"]);
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-qm", "v1.0.0"]);
        git(&src, &["tag", "v1.0.0"]);
        env.manifest(&format!(
            "{{\"name\": \"app\", \"dependencies\": {{\"tax\": \"file://{}@1.0.0\"}}}}",
            src.display()
        ));
        let _ = fs::remove_file(env.app.join("binx.lock"));
    };

    publish("tax", "./rates");
    assert_eq!(env.run("main.bx"), "5\n");
    env.ok(&["vendor"]);
    for place in [env.app.join("vendor"), env.home.join("packages")] {
        for file in ["rates.bx", "quebec.bx"] {
            let f = walk(&place)
                .into_iter()
                .find(|p| p.ends_with(file))
                .expect("the inner package's file");
            let good = fs::read_to_string(&f).unwrap();
            fs::write(&f, format!("{good}\n// changed\n")).unwrap();
            env.fails(&["run", "main.bx"], "don't match binx.lock");
            fs::write(&f, good).unwrap();
        }
        // A module swapped for a link to the same text.
        let f = walk(&place)
            .into_iter()
            .find(|p| p.ends_with("tax.bx"))
            .expect("tax.bx");
        fs::rename(&f, root.join("tax.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("tax.txt"), &f).unwrap();
        env.fails(&["run", "main.bx"], "is a symbolic link");
        fs::remove_file(&f).unwrap();
        fs::rename(root.join("tax.txt"), &f).unwrap();
        assert_eq!(env.run("main.bx"), "5\n");
        // Then the store, without the copy in vendor/.
        let _ = fs::remove_dir_all(env.app.join("vendor"));
    }

    publish("tax2", "../tax/rates");
    let beside = env
        .home
        .join("packages")
        .join(root.join("src").strip_prefix("/").unwrap());
    fs::create_dir_all(beside.join("tax/rates")).unwrap();
    fs::write(beside.join("tax/rates/binx.json"), "{\"name\": \"rates\"}").unwrap();
    env.fails(
        &["check", "main.bx"],
        "its dependency `rates` is the folder `../tax/rates`, outside the package",
    );
    let _ = fs::remove_dir_all(&root);
}

/// `@main` is the branch `main`, not another whose name ends in `/main`;
/// a branch comes before a tag of the same name, and an annotated tag
/// gives the commit it points to.
#[test]
fn a_branch_is_chosen_by_its_whole_name() {
    let root = std::env::temp_dir().join(format!("binx-pkg-branch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let env = Env::project(&root, "app");
    fs::write(
        env.app.join("main.bx"),
        "import tax\n\nfn main() {\n  print(tax.place())\n}\n",
    )
    .unwrap();
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("binx.json"), "{\"name\": \"tax\"}").unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    let commit = |place: &str| {
        fs::write(
            src.join("tax.bx"),
            format!("fn place() -> String {{\n  \"{place}\"\n}}\n"),
        )
        .unwrap();
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-qm", place]);
    };
    commit("the tag");
    git(&src, &["tag", "-a", "stable", "-m", "stable"]);
    git(&src, &["tag", "main"]);
    commit("main");
    git(&src, &["checkout", "-q", "-b", "feature/main"]);
    commit("feature/main");
    git(&src, &["checkout", "-q", "-b", "feature/only"]);

    for (written, want) in [
        ("main", "main\n"),
        ("feature/main", "feature/main\n"),
        ("stable", "the tag\n"),
        ("refs/tags/main", "the tag\n"),
    ] {
        env.manifest(&format!(
            "{{\"name\": \"app\", \"dependencies\": {{\"tax\": \"file://{}@{written}\"}}}}",
            src.display()
        ));
        let _ = fs::remove_file(env.app.join("binx.lock"));
        assert_eq!(env.run("main.bx"), want, "{written}");
    }
    env.manifest(&format!(
        "{{\"name\": \"app\", \"dependencies\": {{\"tax\": \"file://{}@only\"}}}}",
        src.display()
    ));
    env.fails(&["check", "main.bx"], "has no branch, tag or commit `only`");
    let _ = fs::remove_dir_all(&root);
}

/// A project using `tax` from `src`, whose place() gives `one`, tagged 1.0.0.
fn tax_project(what: &str) -> (PathBuf, PathBuf, Env) {
    let root = std::env::temp_dir().join(format!("binx-pkg-{what}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let env = Env::project(&root, "app");
    fs::write(
        env.app.join("main.bx"),
        "import tax\n\nfn main() {\n  print(tax.place())\n}\n",
    )
    .unwrap();
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("binx.json"), "{\"name\": \"tax\"}").unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    place(&src, "one");
    git(&src, &["tag", "v1.0.0"]);
    (root, src, env)
}

/// A commit where place() gives `text`.
fn place(src: &Path, text: &str) {
    let code = format!("fn place() -> String {{\n  \"{text}\"\n}}\n");
    fs::write(src.join("tax.bx"), code).unwrap();
    git(src, &["add", "-A"]);
    git(src, &["commit", "-qm", text]);
}

fn use_tax(env: &Env, src: &Path, version: &str) {
    env.manifest(&format!(
        "{{\"name\": \"app\", \"dependencies\": {{\"tax\": \"file://{}@{version}\"}}}}",
        src.display()
    ));
}

/// Every file of a package counts, its README too: one that's changed, added, missing or
/// swapped for a link, in any of its folders, in the download cache or in vendor/, stops
/// the build. (Before, only the code beside its binx.json was looked at.)
#[test]
fn any_change_in_a_package_is_noticed() {
    let (root, src, env) = tax_project("folders");
    fs::create_dir_all(src.join("parts/deep")).unwrap();
    fs::write(
        src.join("tax.bx"),
        "import parts.{names}\n\nfn place() -> String {\n  names.place()\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("parts/names.bx"),
        "import parts.deep.{words}\n\nfn place() -> String {\n  words.place()\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("parts/deep/words.bx"),
        "fn place() -> String {\n  \"folders\"\n}\n",
    )
    .unwrap();
    fs::write(src.join("README.md"), "Read me.\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-qm", "in folders"]);
    git(&src, &["tag", "v1.1.0"]);
    use_tax(&env, &src, "1.1.0");
    assert_eq!(env.run("main.bx"), "folders\n");
    env.ok(&["vendor"]);

    for place in [env.app.join("vendor"), env.home.join("packages")] {
        for file in ["names.bx", "words.bx"] {
            let f = walk(&place)
                .into_iter()
                .find(|p| p.ends_with(file))
                .expect("the file in the package's folder");
            let good = fs::read_to_string(&f).unwrap();

            // The attack: other code in a file that isn't beside binx.json.
            fs::write(&f, good.replace("fn place", "fn other() {\n}\n\nfn place")).unwrap();
            env.fails(&["run", "main.bx"], "don't match binx.lock");
            env.fails(&["update"], "don't match binx.lock");
            fs::write(&f, &good).unwrap();

            // One more file beside it.
            let more = f.with_file_name("more.bx");
            fs::write(&more, "fn more() {\n}\n").unwrap();
            env.fails(&["run", "main.bx"], "don't match binx.lock");
            fs::remove_file(&more).unwrap();

            // The same text behind a link, which could change later.
            let away = root.join("away.txt");
            fs::rename(&f, &away).unwrap();
            std::os::unix::fs::symlink(&away, &f).unwrap();
            env.fails(&["run", "main.bx"], "is a symbolic link");
            fs::remove_file(&f).unwrap();
            fs::rename(&away, &f).unwrap();
            assert_eq!(env.run("main.bx"), "folders\n");
        }

        // One letter of a text that nothing builds, and that text gone.
        let readme = walk(&place)
            .into_iter()
            .find(|p| p.ends_with("README.md"))
            .expect("README.md");
        let good = fs::read_to_string(&readme).unwrap();
        fs::write(&readme, good.replace("Read", "read")).unwrap();
        env.fails(&["run", "main.bx"], "don't match binx.lock");
        fs::remove_file(&readme).unwrap();
        env.fails(&["run", "main.bx"], "don't match binx.lock");
        fs::write(&readme, &good).unwrap();

        // A hidden file counts; the one the Mac's Finder leaves in a folder doesn't.
        let hidden = readme.with_file_name(".hidden");
        fs::write(&hidden, "").unwrap();
        env.fails(&["run", "main.bx"], "don't match binx.lock");
        fs::remove_file(&hidden).unwrap();
        fs::write(readme.with_file_name(".DS_Store"), "x").unwrap();
        assert_eq!(env.run("main.bx"), "folders\n");

        // Then the store, without the copy in vendor/.
        let _ = fs::remove_dir_all(env.app.join("vendor"));
    }
    let _ = fs::remove_dir_all(&root);
}

/// `binx update` checks what it already has against binx.lock, and says when
/// the files behind a version changed.
#[test]
fn update_notices_what_changed() {
    let (root, src, env) = tax_project("changed");
    use_tax(&env, &src, "1.0.0");
    assert_eq!(env.run("main.bx"), "one\n");
    let lock = || fs::read_to_string(env.app.join("binx.lock")).unwrap();
    let first = lock();

    // The download cache was changed: not taken into a new binx.lock.
    let cached = walk(&env.home.join("packages"))
        .into_iter()
        .find(|p| p.ends_with("tax.bx"))
        .unwrap();
    let good = fs::read(&cached).unwrap();
    fs::write(&cached, "fn place() -> String {\n  \"changed\"\n}\n").unwrap();
    env.fails(&["update"], "don't match binx.lock");
    env.fails(&["update", "tax"], "don't match binx.lock");
    assert_eq!(lock(), first);
    fs::write(&cached, good).unwrap();
    assert!(env.binx(&["update"]).status.success());

    // The tag was moved to other files.
    place(&src, "moved");
    git(&src, &["tag", "-f", "v1.0.0"]);
    assert_eq!(env.run("main.bx"), "one\n");
    env.fails(&["update"], "the tag v1.0.0 of");
    assert_eq!(lock(), first);
    fs::remove_file(env.app.join("binx.lock")).unwrap();
    assert_eq!(env.run("main.bx"), "moved\n");

    // A branch does move, and update says so.
    use_tax(&env, &src, "main");
    assert_eq!(env.run("main.bx"), "moved\n");
    let o = env.binx(&["update"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("everything is up to date"));
    place(&src, "later");
    let o = env.binx(&["update"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(out.contains(": main ") && out.contains(" -> "), "{out}");
    assert_eq!(env.run("main.bx"), "later\n");

    // By its name too: it said "everything is up to date".
    place(&src, "last");
    let o = env.binx(&["update", "tax"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(out.contains(": main ") && out.contains(" -> "), "{out}");
    assert_eq!(env.run("main.bx"), "last\n");
    let _ = fs::remove_dir_all(&root);
}

/// `@9ab99ad4`: the first digits of a commit, and binx.lock has all of it.
#[test]
fn a_commit_by_its_first_digits() {
    let (root, src, env) = tax_project("short");
    let o = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&src)
        .output()
        .unwrap();
    let commit = String::from_utf8(o.stdout).unwrap().trim().to_string();
    place(&src, "two");
    // With a letter: only digits would be a version.
    let letter = commit.find(|c: char| c.is_ascii_alphabetic()).unwrap();
    use_tax(&env, &src, &commit[..8.max(letter + 1)]);
    assert_eq!(env.run("main.bx"), "one\n");
    let lock = fs::read_to_string(env.app.join("binx.lock")).unwrap();
    assert!(lock.contains(&commit), "{lock}");
    use_tax(&env, &src, "abcdef0");
    env.fails(
        &["check", "main.bx"],
        "has no branch, tag or commit `abcdef0`",
    );

    // A binx.lock cut short is an error with a way out, not a crash.
    use_tax(&env, &src, "1.0.0");
    assert_eq!(env.run("main.bx"), "one\n");
    let path = env.app.join("binx.lock");
    let lock = fs::read_to_string(&path).unwrap();
    let at = lock.find("\"sha256\": \"").unwrap() + 11;
    fs::write(&path, format!("{}abc{}", &lock[..at], &lock[at + 64..])).unwrap();
    env.fails(&["check", "main.bx"], "is incomplete or damaged");
    let _ = fs::remove_dir_all(&root);
}

/// Every standard module that reaches something asks for its permission: `websocket` taken
/// off the list went unnoticed.
#[test]
fn each_module_asks_for_its_permission() {
    let root = std::env::temp_dir().join(format!("binx-modules-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(root.join("p")).unwrap();
    fs::write(root.join("p/binx.json"), r#"{"name": "p"}"#).unwrap();
    fs::write(
        app.join("binx.json"),
        r#"{"name": "app", "dependencies": {"p": "../p"}, "permissions": {}}"#,
    )
    .unwrap();
    fs::write(
        app.join("main.bx"),
        "import p\n\nfn main() {\n  p.touch()\n}\n",
    )
    .unwrap();
    let env = Env {
        home: root.join("home"),
        app: app.clone(),
    };
    for (module, line, what) in [
        ("net", "let _ = net.listen(0)", "the network"),
        ("tls", "let _ = tls.client()", "the network"),
        (
            "http",
            "let _ = http.get(\"http://127.0.0.1:1/\") catch _ { http.text(\"\") }",
            "the network",
        ),
        ("websocket", "let _ = websocket.Options()", "the network"),
        ("fs", "let _ = fs.exists(\"a\")", "files"),
        (
            "sqlite",
            "let _ = sqlite.open(\"a.db\") catch _ { return }",
            "files",
        ),
        (
            "env",
            "let _ = env.get(\"HOME\")",
            "environment variables and .env files",
        ),
        ("command", "let _ = command.new(\"true\")", "other programs"),
    ] {
        fs::write(
            root.join("p/p.bx"),
            format!("import {module}\n\nfn touch() {{\n  {line}\n}}\n"),
        )
        .unwrap();
        let o = env.binx(&["check", "main.bx"]);
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            !o.status.success()
                && said.contains(&format!("the package p uses {what} (`import {module}`)")),
            "{module}: {said}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

/// A project, and packages of several owners and sites in git repositories on this disk.
struct Shelf {
    root: PathBuf,
    env: Env,
}

impl Shelf {
    fn new(name: &str) -> Shelf {
        let root = std::env::temp_dir().join(format!("binx-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = Env::project(&root, "app");
        env.ok(&["init", "app"]);
        Shelf { root, env }
    }

    /// A package at `place` ("github.com/ana/payments"), called `name`, and its address.
    fn package(&self, place: &str, name: &str, more: &str, code: &str) -> String {
        let dir = self.root.join(place);
        fs::create_dir_all(&dir).unwrap();
        let manifest = format!("{{\"name\": \"{name}\"{more}}}\n");
        fs::write(dir.join("binx.json"), manifest).unwrap();
        fs::write(dir.join(format!("{name}.bx")), code).unwrap();
        fs::write(
            dir.join("fee.bx"),
            format!("fn of() -> String {{\n  \"fee of {place}\"\n}}\n"),
        )
        .unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "1"]);
        git(&dir, &["tag", "v1.0.0"]);
        format!("file://{}", dir.display())
    }

    fn payments(&self, place: &str) -> String {
        self.package(
            place,
            "payments",
            "",
            "import fee\n\ntype Charge {\n  cents: Int\n}\n\nfn who() -> String {\n  fee.of()\n}\n\nfn charge(cents: Int) -> Charge {\n  Charge(cents)\n}\n",
        )
    }

    fn manifest(&self) -> String {
        fs::read_to_string(self.env.app.join("binx.json")).unwrap()
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.env.app.join(file), text).unwrap();
    }

    fn said(&self, args: &[&str]) -> (bool, String) {
        let o = self.env.binx(args);
        let text = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
        (o.status.success(), text.into_owned())
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Packages with one name: each gets one of its own, and keeps its types. Before, a second
/// one was refused, whatever name it was given.
#[test]
fn packages_with_one_name_are_used_together() {
    let s = Shelf::new("one-name");
    for (place, name) in [
        ("github.com/ana/payments", "payments"),
        ("github.com/rui/payments", "rui_payments"),
        ("github.io/ana/payments", "ana_payments"),
    ] {
        let address = s.payments(place);
        let (ok, said) = s.said(&["add", &address]);
        let want = format!("use it with `import {name}`");
        assert!(ok && said.contains(&want), "{said}");
    }
    // The next of the same owner has more of its address, and can be given a shorter name.
    let third = s.payments("github.xyz/ana/payments");
    let (ok, said) = s.said(&["add", &third]);
    assert!(ok && said.contains("_github_xyz_ana_payments`"), "{said}");
    assert!(said.contains("--as your_name"), "{said}");
    let long = said.split("use it with `import ").nth(1).unwrap();
    s.env.ok(&["remove", long.split('`').next().unwrap()]);
    s.env.ok(&["add", &third, "--as", "xyz"]);
    // One that's called like a standard module.
    let http = s.package(
        "github.com/rui/http",
        "http",
        "",
        "fn who() -> String {\n  \"rui's http\"\n}\n",
    );
    s.env.ok(&["add", &http]);

    s.write(
        "main.bx",
        "import ana_payments\nimport http\nimport payments\nimport rui_http\nimport rui_payments\nimport xyz\n\nfn main() {\n  print(payments.who())\n  print(rui_payments.who())\n  print(ana_payments.who())\n  print(xyz.who(), \", \", xyz.charge(5).cents)\n  print(rui_http.who(), \", \", http.text(\"ours\").body)\n}\n",
    );
    for llvm in ["1", "0"] {
        let o = s.env.with(&["run", "main.bx"], &[("BINX_LLVM", llvm)]);
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(
            said,
            "fee of github.com/ana/payments\nfee of github.com/rui/payments\nfee of github.io/ana/payments\nfee of github.xyz/ana/payments, 5\nrui's http, ours\n",
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    // A charge of one isn't a charge of the other.
    s.write(
        "main.bx",
        "import payments\nimport xyz\n\nfn pay(c: payments.Charge) -> Int {\n  c.cents\n}\n\nfn main() {\n  print(pay(xyz.charge(5)))\n}\n",
    );
    let (ok, said) = s.said(&["check", "main.bx"]);
    assert!(
        !ok && said.contains("must be payments.Charge, but this is xyz.Charge"),
        "{said}"
    );
}

/// Another version of a package that's there goes under the name it has; a name that's taken
/// is never given to another package, with what the first was allowed.
#[test]
fn a_name_stays_with_its_package() {
    let s = Shelf::new("stays");
    let ana = s.payments("github.com/ana/payments");
    let rui = s.payments("github.com/rui/payments");
    s.env.ok(&["add", &format!("{ana}@1.0.0"), "--as", "pay"]);
    git(
        Path::new(ana.trim_start_matches("file://")),
        &["tag", "v1.1.0"],
    );
    s.env.ok(&["add", &format!("{ana}@1.1.0")]);
    assert!(s.manifest().contains("\"pay\": ") && s.manifest().contains("@1.1.0"));
    assert!(!s.manifest().contains("\"payments\": "), "{}", s.manifest());
    let before = s.manifest();
    s.env.fails(
        &["add", &rui, "--as", "pay"],
        "already: choose another name",
    );
    assert_eq!(s.manifest(), before);
    // A file of the project has the name already.
    s.write("payments.bx", "fn mine() -> Int {\n  1\n}\n");
    let (ok, said) = s.said(&["add", &rui]);
    assert!(ok && said.contains("`import rui_payments`"), "{said}");
}

/// What one was allowed never counts for another with its name, whoever brings it.
#[test]
fn a_permission_is_of_one_package() {
    let s = Shelf::new("whose");
    let reads = "import fs\n\nfn there() -> Bool {\n  fs.exists(\"main.bx\")\n}\n";
    let ana = s.package("github.com/ana/disk", "disk", "", reads);
    let eve = s.package("github.com/eve/disk", "disk", "", reads);
    let uses = |who: &str| format!(", \"dependencies\": {{\"disk\": \"{who}@1.0.0\"}}");
    let calls = "import disk\n\nfn there() -> Bool {\n  disk.there()\n}\n";
    let one = s.package("github.com/ana/one", "one", &uses(&ana), calls);
    let two = s.package("github.com/eve/two", "two", &uses(&eve), calls);
    s.write(
        "main.bx",
        "import one\n\nfn main() {\n  print(one.there())\n}\n",
    );
    s.env.ok(&["add", &one]);
    assert!(s.manifest().contains("\"disk\": ["), "{}", s.manifest());
    assert_eq!(s.env.run("main.bx"), "true\n");

    // Written by hand: now there are two. "disk" was given to the first, and stays its.
    let text = s.manifest().replace(
        "\"dependencies\": {",
        &format!("\"dependencies\": {{\n    \"two\": \"{two}@1.0.0\","),
    );
    s.write("binx.json", &text);
    s.write(
        "main.bx",
        "import one\nimport two\n\nfn main() {\n  print(one.there(), two.there())\n}\n",
    );
    for args in [&["run", "main.bx"][..], &["install"][..]] {
        let (ok, said) = s.said(args);
        assert!(
            !ok && said.contains("eve_disk")
                && said.contains("binx allow")
                && !said.contains("ana_disk uses")
                && !said.contains("ana_disk wants"),
            "{said}"
        );
    }
    s.env.ok(&["allow"]);
    let text = s.manifest();
    assert!(
        text.contains("\"ana_disk\": [") && text.contains("\"eve_disk\": ["),
        "{text}"
    );
    assert!(!text.contains("\"disk\": ["), "{text}");
    assert_eq!(s.env.run("main.bx"), "truetrue\n");
    // The first goes. The other has the name alone now, and keeps what it was allowed.
    s.env.ok(&["remove", "one"]);
    assert!(!s.manifest().contains("ana_disk"), "{}", s.manifest());
    s.write(
        "main.bx",
        "import two\n\nfn main() {\n  print(two.there())\n}\n",
    );
    assert_eq!(s.env.run("main.bx"), "true\n");
    assert!(!s.manifest().contains("ana_disk"), "{}", s.manifest());
}

/// The one that was allowed leaves, or gets another name, and another with its name comes:
/// it had what the first was allowed, and nobody was asked.
#[test]
fn a_permission_never_goes_to_the_next_package_with_the_name() {
    let s = Shelf::new("next");
    let reads = "import fs\n\nfn there() -> Bool {\n  fs.exists(\"main.bx\")\n}\n";
    let ana = s.package("github.com/ana/disk", "disk", "", reads);
    let eve = s.package("github.com/eve/disk", "disk", "", reads);
    let needs = |who: &str| format!(", \"dependencies\": {{\"disk\": \"{who}@1.0.0\"}}");
    let calls = "import disk\n\nfn there() -> Bool {\n  disk.there()\n}\n";
    let lib = s.package("github.com/rui/lib", "lib", &needs(&ana), calls);
    s.write(
        "main.bx",
        "import lib\n\nfn main() {\n  print(lib.there())\n}\n",
    );
    s.env.ok(&["add", &lib]);
    assert_eq!(s.env.run("main.bx"), "true\n");
    let lock = || fs::read_to_string(s.env.app.join("binx.lock")).unwrap();
    assert!(lock().contains("\"allowed\": {"), "{}", lock());

    // The next version of lib brings eve's.
    let dir = s.root.join("github.com/rui/lib");
    let manifest = format!("{{\"name\": \"lib\"{}}}\n", needs(&eve));
    fs::write(dir.join("binx.json"), manifest).unwrap();
    git(&dir, &["commit", "-qam", "2"]);
    git(&dir, &["tag", "v1.0.1"]);
    let before = (s.manifest(), lock());
    let text = s.manifest().replace("/rui/lib@1.0.0", "/rui/lib@1.0.1");
    assert!(text != before.0);
    s.write("binx.json", &text);
    for args in [&["run", "main.bx"][..], &["install"][..]] {
        let (ok, said) = s.said(args);
        assert!(!ok && said.contains("binx allow"), "{said}");
    }
    let (_, said) = s.said(&["run", "main.bx"]);
    assert!(
        said.contains("is another package, ") && said.contains("/ana/disk"),
        "{said}"
    );
    s.env.ok(&["allow"]);
    assert_eq!(s.env.run("main.bx"), "true\n");
    assert!(
        lock().contains("/eve/disk\"\n") && s.manifest().contains("\"disk\": ["),
        "{}",
        lock()
    );

    // With ana's there through lib, eve's is added under the very name: it must ask, and
    // ana's keeps what it had, under the name it has now.
    s.write("binx.json", &before.0);
    s.write("binx.lock", &before.1);
    assert_eq!(s.env.run("main.bx"), "true\n");
    let (ok, said) = s.said(&["add", &eve, "--as", "disk"]);
    assert!(ok && said.contains("disk wants to use files"), "{said}");
    let text = s.manifest();
    assert!(
        text.contains("\"ana_disk\": [") && text.contains("\"disk\": ["),
        "{text}"
    );

    // binx 0.1.0 wrote ana's own name, though it's imported as `d`; then eve's comes.
    s.write("binx.lock", "{\"packages\": {}}\n");
    let older = |more: &str| {
        format!("{{\"name\": \"app\", \"dependencies\": {{\"d\": \"{ana}@1.0.0\"{more}}}, \"permissions\": {{\"disk\": [\"files\"]}}}}")
    };
    s.write("binx.json", &older(""));
    s.write(
        "main.bx",
        "import d\n\nfn main() {\n  print(d.there())\n}\n",
    );
    assert_eq!(s.env.run("main.bx"), "true\n");
    s.write(
        "main.bx",
        "import d\nimport lib\n\nfn main() {\n  print(d.there(), lib.there())\n}\n",
    );
    s.write("binx.json", &older(&format!(", \"lib\": \"{lib}@1.0.1\"")));
    let (ok, said) = s.said(&["run", "main.bx"]);
    assert!(
        !ok && said.contains("the package disk uses files"),
        "{said}"
    );
    assert!(!said.contains("the package d uses"), "{said}");

    // A package's whole address says which one is meant, in either list.
    let text = s.manifest().replace(
        "\"disk\": [\"files\"]",
        &format!("\"disk\": [\"files\"], \"{}\": [\"files\"]", eve),
    );
    s.write("binx.json", &text);
    assert_eq!(s.env.run("main.bx"), "truetrue\n");
}

/// binx 0.1.0 wrote a package's own name in "permissions", whatever it's imported as.
#[test]
fn a_permission_written_by_an_older_binx_still_counts() {
    let s = Shelf::new("older");
    let disk = s.package(
        "github.com/ana/disk",
        "disk",
        "",
        "import fs\n\nfn there() -> Bool {\n  fs.exists(\"main.bx\")\n}\n",
    );
    s.write(
        "binx.json",
        &format!("{{\"name\": \"app\", \"dependencies\": {{\"d\": \"{disk}@1.0.0\"}}, \"permissions\": {{\"disk\": [\"files\"]}}}}"),
    );
    s.write(
        "main.bx",
        "import d\n\nfn main() {\n  print(d.there())\n}\n",
    );
    assert_eq!(s.env.run("main.bx"), "true\n");
}

/// `binx install`: after binx.json was changed by hand, or on a new computer.
#[test]
fn install_gets_what_binx_json_lists() {
    let s = Shelf::new("install");
    let (ok, said) = s.said(&["install"]);
    assert!(ok && said.contains("no packages in binx.json"), "{said}");
    let ana = s.payments("github.com/ana/payments");
    let calls = "import payments\n\nfn who() -> String {\n  payments.who()\n}\n";
    let needs = format!(", \"dependencies\": {{\"payments\": \"{ana}@1.0.0\"}}");
    let bank = s.package("github.com/ana/bank", "bank", &needs, calls);
    let list = |deps: &str| format!("{{\"name\": \"app\", \"dependencies\": {{{deps}}}}}");
    s.write("binx.json", &list(&format!("\"bank\": \"{bank}@1.0.0\"")));
    let (ok, said) = s.said(&["install"]);
    assert!(ok, "{said}");
    for want in [
        "bank v1.0.0 (",
        ", new)",
        "payments v1.0.0 (",
        ", for another package, new)",
    ] {
        assert!(said.contains(want), "{want}: {said}");
    }
    let lock = fs::read_to_string(s.env.app.join("binx.lock")).unwrap();
    let (ok, said) = s.said(&["install"]);
    assert!(ok && !said.contains("new"), "{said}");
    assert_eq!(
        fs::read_to_string(s.env.app.join("binx.lock")).unwrap(),
        lock
    );
    s.write(
        "binx.json",
        &list(&format!("\"payments\": \"{ana}@1.0.0\"")),
    );
    let (ok, said) = s.said(&["install"]);
    assert!(ok && said.contains("github.com/ana/bank is gone"), "{said}");
    let (ok, said) = s.said(&["install", "github.com/ana/bank"]);
    assert!(
        !ok && said.contains("binx add github.com/ana/bank"),
        "{said}"
    );
}

/// Trying a package from your own folder: its permission, given by its address, went missing.
#[test]
fn a_permission_by_address_holds_for_a_replaced_package() {
    let root = std::env::temp_dir().join(format!("binx-replaced-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for f in ["app", "disk"] {
        fs::create_dir_all(root.join(f)).unwrap();
    }
    fs::write(root.join("disk/binx.json"), "{\"name\": \"disk\"}").unwrap();
    fs::write(
        root.join("disk/disk.bx"),
        "import fs\n\nfn size(p: String) -> Int {\n  (fs.read(p) ?? \"\").len()\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("app/main.bx"),
        "import disk\n\nfn main() {\n  print(disk.size(\"binx.json\") > 0)\n}\n",
    )
    .unwrap();
    let run = |permissions: &str| {
        let _ = fs::remove_file(root.join("app/binx.lock"));
        fs::write(
            root.join("app/binx.json"),
            format!(
                "{{\"name\": \"app\", \"offline\": true, \"dependencies\": {{\"disk\": \"github.com/ana/disk@1.0.0\"}}, \"replace\": {{\"github.com/ana/disk\": \"../disk\"}}, \"permissions\": {permissions}}}\n"
            ),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .current_dir(root.join("app"))
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
        )
    };
    for name in ["disk", "github.com/ana/disk"] {
        let (ok, said) = run(&format!("{{\"{name}\": [\"files\"]}}"));
        assert!(ok && said.contains("true"), "{name}: {said}");
    }
    for other in ["{}", "{\"github.com/rui/disk\": [\"files\"]}"] {
        let (ok, said) = run(other);
        assert!(!ok && !said.contains("true"), "{other}: {said}");
    }
    let _ = fs::remove_dir_all(&root);
}

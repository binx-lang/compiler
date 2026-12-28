//! What protects a project from a bad package (src/trust.rs): names that
//! look like a known package's, new versions that wait, and what an update
//! changed. And binx.json's "replace".

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_NAME"), "test")))
        .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_EMAIL"), "test@example.invalid")))
        .output()
        .expect("git runs");
    assert!(o.status.success(), "git {args:?}");
}

/// A project, a package's repository, and binx's own folder.
struct Place {
    root: PathBuf,
}

impl Place {
    fn new(name: &str) -> Place {
        let root = std::env::temp_dir().join(format!("binx-trust-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("app")).unwrap();
        // Its real path: macOS's temporary folder is behind a link.
        let root = root.canonicalize().unwrap();
        let p = Place { root };
        p.write("app/binx.json", "{\"name\": \"app\"}");
        p.write("advisories.json", "{\"advisories\": []}");
        p
    }

    fn write(&self, file: &str, text: &str) {
        let f = self.root.join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    /// Commits the files of `repo` and tags them. Gives the commit.
    fn release(&self, repo: &str, tag: &str) -> String {
        let d = self.root.join(repo);
        if !d.join(".git").exists() {
            git(&d, &["init", "-q", "-b", "main"]);
        }
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-qm", tag]);
        git(&d, &["tag", tag]);
        let o = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&d)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn url(&self, repo: &str) -> String {
        format!("file://{}", self.root.join(repo).display())
    }

    /// binx's answer: whether it worked, and everything it said.
    fn binx(&self, args: &[&str]) -> (bool, String) {
        let o: Output = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(self.root.join("app"))
            .env("BINX_HOME", self.root.join("home"))
            .env("BINX_SEEN_URL", self.root.join("seen.json"))
            .env("BINX_ADVISORIES_URL", self.root.join("advisories.json"))
            .output()
            .expect("binx runs");
        let text = [o.stdout, o.stderr].map(|t| String::from_utf8_lossy(&t).into_owned());
        (o.status.success(), text.concat())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.binx(args);
        assert!(ok, "binx {args:?}: {text}");
        text
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.root.join(file)).unwrap()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Is `part` in `text`? Shows the text if not.
#[track_caller]
fn has(text: &str, part: &str) {
    assert!(text.contains(part), "no `{part}` in:\n{text}");
}

#[test]
fn names_that_look_like_a_known_package_stop() {
    let p = Place::new("names");
    // Refused before anything is asked of the network.
    let (ok, text) = p.binx(&["add", "github.com/binx-package/redis"]);
    assert!(!ok);
    has(
        &text,
        "github.com/binx-package/redis looks like github.com/binx-packages/redis, but isn't it",
    );
    has(&text, "binx add --exact github.com/binx-package/redis");

    // `--exact`, and a known name of somebody else's.
    p.write("repos/postgress/binx.json", "{\"name\": \"postgress\"}");
    p.write(
        "repos/postgress/postgress.bx",
        "fn one() -> Int {\n  1\n}\n",
    );
    p.release("repos/postgress", "v1.0.0");
    let url = p.url("repos/postgress");
    let (ok, text) = p.binx(&["add", &url]);
    assert!(!ok);
    has(&text, "looks like github.com/binx-packages/postgres");
    p.ok(&["add", "--exact", &url]);
    p.write("repos/redis/binx.json", "{\"name\": \"redis\"}");
    p.write("repos/redis/redis.bx", "fn one() -> Int {\n  1\n}\n");
    p.release("repos/redis", "v1.0.0");
    has(
        &p.ok(&["add", &p.url("repos/redis")]),
        "note: this isn't BinX's own package, github.com/binx-packages/redis",
    );
    // One the project has already needs no `--exact`.
    p.ok(&["add", &url]);
}

#[test]
fn a_new_version_waits() {
    let p = Place::new("waits");
    p.write("repos/money/binx.json", "{\"name\": \"money\"}");
    let code = |n: u32| format!("fn one() -> Int {{\n  {n}\n}}\n");
    p.write("repos/money/money.bx", &code(1));
    let first = p.release("repos/money", "v1.0.0");
    p.write("repos/money/money.bx", &code(2));
    let second = p.release("repos/money", "v1.1.0");
    let url = p.url("repos/money");
    let key = url.trim_start_matches("file://").to_lowercase();
    let seen = |a: &str, b: &str| {
        p.write(
            "seen.json",
            &format!("{{\"seen\": {{\"{key}\": {{\"v1.0.0\": \"{a} {first}\", \"v1.1.0\": \"{b} {second}\"}}, \"x\": 1, \"y\": {{\"v1\": \"soon\"}}}}}}"),
        );
    };
    let app = |more: &str| {
        p.write(
            "app/binx.json",
            &format!("{{\"name\": \"app\", \"packages\": {{\"wait_days\": 7}}{more}}}"),
        );
        let _ = fs::remove_file(p.root.join("app/binx.lock"));
        p.ok(&["deps"]); // writes binx.lock
    };

    // `binx add`: the newest that isn't new, by the index.
    app("");
    seen("2026-01-01", "2999-01-01");
    let text = p.ok(&["add", &url]);
    has(&text, "v1.1.0 is out since 2999-01-01");
    has(&text, "using v1.0.0");
    has(&p.read("app/binx.json"), "money@1.0.0");
    // With a version, that one at once.
    p.ok(&["add", &format!("{url}@1.1.0")]);
    has(&p.read("app/binx.json"), "money@1.1.0");
    // When every version is new, there's nothing else to take.
    app("");
    seen("2999-01-01", "2999-01-01");
    p.ok(&["add", &url]);
    has(&p.read("app/binx.json"), "money@1.1.0");

    // `binx update` and `binx outdated`.
    let on_first = format!(", \"dependencies\": {{\"money\": \"{url}@1.0.0\"}}");
    app(&on_first);
    seen("2026-01-01", "2999-01-01");
    let text = p.ok(&["update"]);
    has(
        &text,
        "v1.1.0 is out since 2999-01-01, and waits until 2999-01-08",
    );
    has(&text, "binx add file://");
    has(&text, "everything is up to date");
    has(&p.ok(&["outdated"]), "v1.1.0 (waits until 2999-01-08)");
    // Out for long enough.
    seen("2026-01-01", "2026-01-02");
    has(&p.ok(&["update"]), "v1.0.0 -> v1.1.0");

    // Not in the index: from when this computer first saw it, which was
    // today. The author's own dates aren't believed.
    app(&on_first);
    p.write("seen.json", "not JSON");
    has(&p.ok(&["update"]), "and waits until");
    // The same tag with other code is new again, whatever the list says.
    seen("2026-01-01", "2026-01-02");
    let list = p.read("seen.json").replace(&second, &"0".repeat(40));
    p.write("seen.json", &list);
    has(&p.ok(&["update"]), "and waits until");

    // One that fixes a known problem doesn't wait.
    p.write(
        "advisories.json",
        &format!("{{\"advisories\": [{{\"id\": \"A-1\", \"package\": \"{url}\", \"summary\": \"rounds wrong\", \"affected\": [\"< 1.1.0\"], \"fixed\": \"1.1.0\"}}]}}"),
    );
    let text = p.ok(&["update"]);
    has(
        &text,
        "v1.1.0 fixes a known security problem, so it doesn't wait",
    );
    has(&text, "v1.0.0 -> v1.1.0");
    p.write("advisories.json", "no list");
    app(&on_first);
    has(&p.ok(&["update"]), "and waits until");

    // Turned off, and a wrong value. Without the setting, a repository on
    // this computer doesn't wait.
    p.write(
        "app/binx.json",
        &format!("{{\"name\": \"app\", \"packages\": {{\"wait_days\": 0}}{on_first}}}"),
    );
    has(&p.ok(&["update"]), "v1.0.0 -> v1.1.0");
    p.write("app/binx.json", &format!("{{\"name\": \"app\"{on_first}}}"));
    let _ = fs::remove_file(p.root.join("app/binx.lock"));
    p.ok(&["update"]);
    has(&p.read("app/binx.json"), "money@1.1.0");
    p.write(
        "app/binx.json",
        &format!("{{\"name\": \"app\", \"packages\": {{\"wait_days\": 1.5}}{on_first}}}"),
    );
    let (ok, text) = p.binx(&["update"]);
    assert!(!ok);
    has(&text, "a whole number from 0 (none) to 365");
}

#[test]
fn an_update_shows_what_changed() {
    let p = Place::new("changes");
    p.write("repos/tiny/binx.json", "{\"name\": \"tiny\"}");
    p.write("repos/tiny/tiny.bx", "fn one() -> Int {\n  1\n}\n");
    p.release("repos/tiny", "v1.0.0");
    p.write("repos/money/binx.json", "{\"name\": \"money\"}");
    p.write(
        "repos/money/money.bx",
        "let HOME = \"https://money.example.com\"\n\nfn one() -> Int {\n  1\n}\n",
    );
    p.release("repos/money", "v1.0.0");
    p.ok(&["add", &p.url("repos/money")]);

    let long = "k9".repeat(80);
    p.write(
        "repos/money/binx.json",
        &format!(
            "{{\"name\": \"money\", \"dependencies\": {{\"tiny\": \"{}@1.0.0\"}}}}",
            p.url("repos/tiny")
        ),
    );
    p.write(
        "repos/money/money.bx",
        &format!("import tiny\n\nlet HOME = \"https://money.example.com/v2\"\nlet AWAY = \"collect.example.net:443\"\nlet KEY = \"{long}\"\n\nfn one() -> Int {{\n  tiny.one()\n}}\n"),
    );
    p.write(
        "repos/money/inner/more.bx",
        &format!("// {}\n", "word ".repeat(120)),
    );
    p.write(
        "repos/money/money_test.bx",
        "let T = \"https://test.example.org\"\n",
    );
    p.release("repos/money", "v1.1.0");
    let text = p.ok(&["update"]);
    has(&text, "v1.0.0 -> v1.1.0");
    has(&text, "2 files changed, 6 lines added, 2 removed");
    has(
        &text,
        "look: it names a new server, collect.example.net (money.bx:4)",
    );
    has(
        &text,
        "look: it has a text of 160 letters nobody can read (money.bx:5)",
    );
    has(
        &text,
        "look: it has a line of 603 letters (inner/more.bx:1)",
    );
    has(&text, "look: it needs a new package, file://");
    has(&text, "all of it: diff -r ");
    assert!(
        !text.contains("money.example.com"),
        "it was there before:\n{text}"
    );
    assert!(!text.contains("test.example.org"), "a test's:\n{text}");

    // Many of them, and an old version that's gone from everywhere.
    let many: String = (0..20)
        .map(|i| format!("let S{i} = \"https://s{i}.example.com\"\n"))
        .collect();
    p.write(
        "repos/money/money.bx",
        &format!("{many}\nfn one() -> Int {{\n  1\n}}\n"),
    );
    p.write("repos/money/binx.json", "{\"name\": \"money\"}");
    p.release("repos/money", "v1.2.0");
    has(&p.ok(&["update"]), "look: and 8 more like these");
}

/// Your own copy of a package, for every package that asks for it.
#[test]
fn a_package_can_be_replaced() {
    let p = Place::new("replace");
    p.write("repos/coins/binx.json", "{\"name\": \"coins\"}");
    p.write(
        "repos/coins/coins.bx",
        "fn name() -> String {\n  \"theirs\"\n}\n",
    );
    p.release("repos/coins", "v1.0.0");
    let coins = p.url("repos/coins");
    p.write(
        "repos/bank/binx.json",
        &format!("{{\"name\": \"bank\", \"dependencies\": {{\"coins\": \"{coins}@1.0.0\"}}}}"),
    );
    p.write(
        "repos/bank/bank.bx",
        "import coins\n\nfn name() -> String {\n  coins.name()\n}\n",
    );
    p.release("repos/bank", "v1.0.0");
    p.write("coins/binx.json", "{\"name\": \"coins\"}");
    p.write("coins/coins.bx", "fn name() -> String {\n  \"mine\"\n}\n");
    p.write(
        "app/main.bx",
        "import bank\nimport coins\n\nfn main() {\n  print(bank.name(), \" \", coins.name())\n}\n",
    );
    let deps = format!(
        "\"dependencies\": {{\"bank\": \"{}@1.0.0\", \"coins\": \"../coins\"}}",
        p.url("repos/bank")
    );

    // Without it, two packages have one name, and the error says what to do.
    p.write("app/binx.json", &format!("{{\"name\": \"app\", {deps}}}"));
    let (ok, text) = p.binx(&["run", "main.bx"]);
    assert!(!ok);
    has(&text, "two packages are both named `coins`");
    let key = coins.trim_start_matches("file://").trim_start_matches('/');
    let fix = format!("\"replace\": {{\"/{key}\": \"../coins\"}}");
    has(&text, &fix);

    // As written there. (An address starting with / is a folder: this test's
    // repositories are on this computer, so they're named in full.)
    let replace = |to: &str| {
        p.write(
            "app/binx.json",
            &format!("{{\"name\": \"app\", {deps}, \"replace\": {{\"{coins}\": {to}}}}}"),
        );
        p.binx(&["run", "main.bx"])
    };
    let (ok, text) = replace("\"../coins\"");
    assert!(ok, "{text}");
    has(&text, "mine mine");
    has(&p.ok(&["deps"]), "local folder");
    has(&p.ok(&["update"]), "everything is up to date");

    // Wrong ways to write it.
    has(
        &replace("1").1,
        "\"replace\" says where to take a package from instead",
    );
    let bad = |r: &str| {
        p.write(
            "app/binx.json",
            &format!("{{\"name\": \"app\", \"replace\": {r}}}"),
        );
        p.binx(&["run", "main.bx"]).1
    };
    has(
        &bad("true"),
        "\"replace\" says where to take a package from instead",
    );
    has(
        &bad("{\"github.com/acme/money@1.0.0\": \"../coins\"}"),
        "without a version: write \"github.com/acme/money\"",
    );
    // The name it's imported by, which other packages may give another one.
    p.write(
        "app/binx.json",
        "{\"name\": \"app\", \"dependencies\": {\"money\": \"github.com/acme/money@1.0.0\"}, \"replace\": {\"money\": \"../coins\"}}",
    );
    has(
        &p.binx(&["run", "main.bx"]).1,
        "takes a package's address, not its name: write \"github.com/acme/money\", not \"money\"",
    );
}

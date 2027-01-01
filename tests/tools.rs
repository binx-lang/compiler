//! What the tools leave alone, and what they leave behind: copies of packages in vendor/,
//! links to folders, programs that a test started, output without end, files that no test
//! imports, and the exit status of a wrong use.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_NO_UPDATE_CHECK", "1")
        .env("BINX_HOME", dir.join("../home"))
        .stdin(Stdio::null())
        .output()
        .expect("binx runs")
}

fn all(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let o = binx(dir, args);
    assert!(o.status.success(), "{args:?}: {}", all(&o));
    all(&o)
}

/// An empty project folder, with room beside it.
fn project(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-tools-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("app")).unwrap();
    d.join("app")
}

fn write(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.name=x", "-c", "user.email=x@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", all(&o));
}

/// A project that uses the package `money`, whose files aren't as `binx fmt` writes them.
fn with_a_package(name: &str) -> PathBuf {
    let app = project(name);
    let money = app.join("../money");
    write(&money, "binx.json", r#"{"name": "money"}"#);
    write(&money, "money.bx", "fn rate() -> Int { 7+7 }\n");
    write(
        &money,
        "money_test.bx",
        "import money\n\nfn test_needs_a_server() {\n  assert_eq(money.rate(), 15)\n}\n",
    );
    git(&money, &["init", "-q", "-b", "main"]);
    git(&money, &["add", "-A"]);
    git(&money, &["commit", "-q", "-m", "one"]);
    git(&money, &["tag", "v1.0.0"]);
    let from = fs::canonicalize(&money).unwrap();
    write(
        &app,
        "binx.json",
        &format!(
            r#"{{"name": "app", "dependencies": {{"money": "file://{}@1.0.0"}}}}"#,
            from.display()
        ),
    );
    write(
        &app,
        "main.bx",
        "import money\n\nfn main() {\n  print(money.rate())\n}\n",
    );
    ok(&app, &["vendor"]);
    app
}

fn vendored(dir: &Path, file: &str) -> PathBuf {
    let mut dirs = vec![dir.join("vendor")];
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if e.file_name() == file {
                return e.path();
            }
        }
    }
    panic!("no {file} in vendor/");
}

/// `binx fmt` wrote over the copies, whose checksums binx.lock knows: every build stopped.
#[test]
fn copies_of_packages_are_left_alone() {
    let app = with_a_package("vendor");
    ok(&app, &["fmt", "--check"]);
    ok(&app, &["fmt"]);
    ok(&app, &["check", "main.bx"]);
    // Their tests aren't the project's either: this one fails.
    write(
        &app,
        "a_test.bx",
        "fn test_a() {\n  assert_eq(1 + 1, 2)\n}\n",
    );
    assert!(ok(&app, &["test"]).contains("1 passed"));
}

/// The message said to run `binx vendor`, which stopped with the same message.
#[test]
fn vendor_copies_again_what_was_changed() {
    let app = with_a_package("again");
    let copy = vendored(&app, "money.bx");
    let right = fs::read_to_string(&copy).unwrap();
    fs::write(&copy, format!("{right}// a change\n")).unwrap();
    let o = binx(&app, &["check", "main.bx"]);
    assert!(all(&o).contains("Run `binx vendor`"), "{}", all(&o));
    ok(&app, &["vendor"]);
    assert_eq!(fs::read_to_string(&copy).unwrap(), right);
    ok(&app, &["check", "main.bx"]);
}

/// A link to the folder above went round 33 times, and two of them 2 to the 32.
#[test]
fn links_to_folders_are_not_followed() {
    let app = project("links");
    write(&app, "binx.json", r#"{"name": "app"}"#);
    write(&app, "a.bx", "fn a(){}");
    write(&app, "a_test.bx", "fn test_a() {\n  nope()\n}\n");
    write(&app, "../other/b.bx", "fn b(){}");
    fs::create_dir(app.join("sub")).unwrap();
    symlink("..", app.join("sub/one")).unwrap();
    symlink("..", app.join("sub/two")).unwrap();
    symlink("../../other", app.join("sub/other")).unwrap();
    let start = Instant::now();
    let said = all(&binx(&app, &["fmt", "--check"]));
    assert_eq!(
        said.matches("\n--- ").count() + said.starts_with("--- ") as usize,
        1,
        "{said}"
    );
    ok(&app, &["fmt"]);
    assert_eq!(
        fs::read_to_string(app.join("../other/b.bx")).unwrap(),
        "fn b(){}"
    );
    binx(&app, &["tags"]);
    binx(&app, &["upgrade"]);
    binx(&app, &["test"]);
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// One file that can't be read, and the ones after it weren't looked at.
#[test]
fn fmt_goes_on_after_a_file_it_cannot_read() {
    let app = project("unreadable");
    write(&app, "a.bx", "fn a(){}");
    fs::write(app.join("b.bx"), b"// \xff\n").unwrap();
    write(&app, "c.bx", "fn c(){}");
    write(&app, "notes.txt", "hello");
    let o = binx(&app, &["fmt"]);
    assert_eq!(o.status.code(), Some(1));
    let said = all(&o);
    assert!(said.contains("b.bx"), "{said}");
    assert!(
        said.contains("formatted: ./c.bx") || said.contains("formatted: c.bx"),
        "{said}"
    );
    let o = binx(&app, &["fmt", "notes.txt"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(all(&o).contains("isn't a .bx file"), "{}", all(&o));
}

fn runs(program: &str) -> bool {
    let o = Command::new("ps")
        .args(["-A", "-o", "args="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .any(|l| l.trim() == program)
}

/// A server that a test started kept its port, and the next run spoke to it.
#[test]
fn what_a_test_started_ends_with_the_test() {
    let app = project("started");
    let id = std::process::id();
    write(
        &app,
        "a_test.bx",
        &format!(
            r#"import command

fn test_passes() -> ! {{
  let p = command.new("sleep").arg("23.{id}").start()?
  assert(p.running())
}}

fn test_runs_out_of_time() -> ! {{
  let p = command.new("sleep").arg("24.{id}").run()?
  print(p.code)
}}
"#
        ),
    );
    let start = Instant::now();
    let said = all(&binx(&app, &["test", "--timeout", "2"]));
    assert!(said.contains("1 passed, 1 failed"), "{said}");
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "it waited for them"
    );
    for n in [23, 24] {
        let program = format!("sleep {n}.{id}");
        let end = Instant::now() + Duration::from_secs(5);
        while runs(&program) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!runs(&program), "{program} goes on");
    }
}

/// The text of the panic was printed before another panic, and the test passed.
#[test]
fn a_printed_text_is_not_the_panic() {
    let app = project("printed");
    write(
        &app,
        "a_test.bx",
        r#"// test-panic: bad digit
fn test_another_panic() {
  print("panic: soon\nreading: bad digit")
  let xs = [1]
  print(xs[xs.len() + 3])
}

// test-panic: bad digit
fn test_the_panic() {
  panic("line 1\na bad digit")
}
"#,
    );
    for args in [&["test"][..], &["test", "--seeds", "3"]] {
        let said = all(&binx(&app, args));
        assert!(said.contains("1 passed, 1 failed"), "{args:?}: {said}");
        assert!(said.contains("✗ another panic"), "{args:?}: {said}");
    }
}

/// The largest memory that a binx process `id` takes until `until`, in MB.
fn peak(id: u32, done: impl Fn() -> bool) -> u64 {
    let mut most = 0;
    while !done() {
        let o = Command::new("ps")
            .args(["-o", "rss=", "-p", &id.to_string()])
            .output()
            .unwrap();
        let kb: u64 = String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        most = most.max(kb / 1024);
        std::thread::sleep(Duration::from_millis(20));
    }
    most
}

/// What an endless `print` says was all kept: some hundred MB for each second.
#[test]
fn output_without_end_does_not_fill_the_memory() {
    let app = project("endless");
    write(
        &app,
        "a_test.bx",
        &format!(
            "fn test_a() {{\n  while true {{\n    print(\"{}\")\n  }}\n}}\n",
            "0123456789".repeat(20)
        ),
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["test", "--timeout", "3"])
        .current_dir(&app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let id = child.id();
    let over = std::sync::atomic::AtomicBool::new(false);
    let most = std::thread::scope(|s| {
        let look = s.spawn(|| peak(id, || over.load(std::sync::atomic::Ordering::SeqCst)));
        assert_eq!(child.wait().unwrap().code(), Some(1));
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        look.join().unwrap()
    });
    assert!(most < 200, "binx took {most} MB");
}

/// A file that no test imports wasn't in the list at all: "Total 100.0%".
#[test]
fn coverage_shows_forgotten_files() {
    let app = project("forgotten");
    write(&app, "tested.bx", "fn a() -> Int {\n  1\n}\n");
    write(
        &app,
        "forgotten.bx",
        "fn b(n: Int) -> Int {\n  let x = n + 1\n  let y = x * 2\n  y - 3\n}\n",
    );
    write(
        &app,
        "main.bx",
        "import tested\nimport forgotten\n\nfn main() {\n  print(tested.a() + forgotten.b(1))\n}\n",
    );
    write(&app, "examples/one.bx", "fn c() -> Int {\n  1\n}\n");
    write(
        &app,
        "tested_test.bx",
        "import tested\n\nfn test_a() {\n  assert_eq(tested.a(), 1)\n}\n",
    );
    let o = binx(&app, &["test", "--min", "100"]);
    let said = all(&o);
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert!(
        said.contains("forgotten.bx    0.0%  not run: 2..4"),
        "{said}"
    );
    assert!(said.contains("Total          25.0%"), "{said}");
    assert!(said.contains("no test can import: main.bx"), "{said}");
    assert!(!said.contains("examples"), "{said}");
    // One file's tests speak for that file.
    ok(&app, &["test", "--min", "100", "tested_test.bx"]);
}

/// 1 is for a program that's wrong, 2 for a command that is: for `binx audit`, 1 means that
/// it found something.
#[test]
fn a_wrong_use_ends_with_2() {
    let app = project("status");
    write(&app, "binx.json", r#"{"name": "app"}"#);
    for args in [
        &["sbom", "--nope"][..],
        &["sbom", "-o"],
        &["verify", "--nope"],
        &["tags", "--nope"],
        &["outdated", "--nope"],
        &["audit", "--nope"],
        &["deps", "--nope"],
        &["update", "--nope"],
        &["vendor", "nope"],
        &["new", "--nope", "shop"],
        &["new", "nope", "shop"],
        &["skills", "nope"],
        &["toolchain", "nope"],
        &["packages", "nope"],
        &["packages", "remove"],
        &["remove"],
        &["why"],
        &["sign"],
        &["sign", "--nope"],
        &["profile"],
        &["profile", "--nope", "a.bx"],
        &["build", "a.bx", "--profile"],
        &["check", "--nope"],
        &["fmt", "-x"],
        &["mcp", "nope"],
    ] {
        let o = binx(&app, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", all(&o));
        assert!(!all(&o).trim().is_empty(), "{args:?} says nothing");
    }
    for cmd in ["build", "check", "fmt", "test", "audit"] {
        assert!(ok(&app, &[cmd, "--help"]).contains("binx build"), "{cmd}");
    }
}

/// The list had the folder of a package on this computer, with the user's name in it.
#[test]
fn a_parts_list_is_the_same_everywhere() {
    let lists: Vec<String> = ["ana", "zoe"]
        .iter()
        .map(|who| {
            let app = project(&format!("parts-{who}"));
            write(
                &app,
                "../kit/binx.json",
                r#"{"name": "kit", "license": "MIT"}"#,
            );
            write(&app, "../kit/kit.bx", "fn a() -> Int {\n  1\n}\n");
            write(
                &app,
                "binx.json",
                r#"{"name": "app", "dependencies": {"kit": "../kit"}}"#,
            );
            ok(&app, &["sbom"])
        })
        .collect();
    assert_eq!(lists[0], lists[1]);
    assert!(lists[0].contains("\"../kit@local\""), "{}", lists[0]);
}

/// A second long text that begins where the first one ends.
#[test]
fn two_long_texts_in_one_call() {
    let app = project("texts");
    let right = r#"fn main() {
  let sql = """
    select name
    """ + """
    from cities
    """ + " where x"
  let t = ["""
    select 1
    """, """
    select 2
    """, "z"]
  print("{sql} {t.len()}")
}
"#;
    write(&app, "a.bx", right);
    ok(&app, &["fmt"]);
    assert_eq!(fs::read_to_string(app.join("a.bx")).unwrap(), right);
}

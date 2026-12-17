//! Editions and `binx upgrade`: a 2026 project keeps compiling with
//! reserved words as names, edition 2027 refuses them (but not as fields
//! or after a dot), editions mix in one program, and `binx upgrade` shows
//! and makes the move.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn binx(dir: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_HOME", home)
        .stdin(Stdio::null())
        .output()
        .expect("binx runs")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-ed-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn ok(o: &Output) {
    assert!(o.status.success(), "{}{}", out(o), err(o));
}

const HELPER: &str = "# Finds where a word appears.
fn where(text: String, word: String) -> Int {
  text.find(word) ?? -1
}
";

const MAIN: &str = "import helper

type Job {
  select: Int
  name: String
}

fn total(unsafe: Int, n: Int) -> Int {
  unsafe + n
}

fn main() {
  let where = helper.where(\"Montreal, Quebec\", \"Quebec\")
  let j = Job(select: 2, name: \"pack\")
  print(\"found at {where}, job {j.name} picks {j.select}\")
  print(total(where, j.select))
}
";

const OUTPUT: &str = "found at 10, job pack picks 2\n12\n";

#[test]
fn upgrade_moves_a_project_to_2027() {
    let d = temp("upgrade");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    // A project from before editions: no "edition" means 2026.
    let manifest = "{\n  \"name\": \"shop\",\n  \"dependencies\": {}\n}\n";
    fs::write(app.join("binx.json"), manifest).unwrap();
    fs::write(app.join("helper.bx"), HELPER).unwrap();
    fs::write(app.join("main.bx"), MAIN).unwrap();
    let run = binx(&app, &home, &["run", "main.bx"]);
    ok(&run);
    assert_eq!(
        out(&run),
        OUTPUT,
        "2026 code with reserved names still runs"
    );

    // The report: every place, why, and nothing written.
    let r = binx(&app, &home, &["upgrade"]);
    ok(&r);
    let e = err(&r);
    for want in [
        "`shop` is on edition 2026; the newest is 2027.",
        "Moving to 2027 changes 7 places in 2 files:",
        "error: `where` is a reserved word in edition 2027\n --> helper.bx:2:4",
        "--> main.bx:8:10",
        "--> main.bx:15:20",
        "conditions on shared behavior, as in Rust and Swift",
        "and 1 call from other files to what's renamed",
        "Run `binx upgrade --fix`",
    ] {
        assert!(e.contains(want), "expected {want:?} in:\n{e}");
    }
    // Fields and members keep their names: not listed.
    assert!(!e.contains("`select` is a reserved"), "{e}");
    assert_eq!(fs::read_to_string(app.join("main.bx")).unwrap(), MAIN);

    // Without a terminal, --fix shows the diff but needs --yes.
    let r = binx(&app, &home, &["upgrade", "--fix"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(
        err(&r).contains("not applied: run with --yes"),
        "{}",
        err(&r)
    );
    assert!(
        out(&r).contains("+   \"edition\": \"2027\","),
        "{}",
        out(&r)
    );
    assert!(out(&r).contains("- fn where(text"), "{}", out(&r));
    assert_eq!(fs::read_to_string(app.join("binx.json")).unwrap(), manifest);

    let r = binx(&app, &home, &["upgrade", "--fix", "--yes"]);
    ok(&r);
    assert!(
        err(&r).contains("upgraded `shop` to edition 2027: 7 changes in your code, and binx.json"),
        "{}",
        err(&r)
    );
    assert_eq!(
        fs::read_to_string(app.join("binx.json")).unwrap(),
        "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\",\n  \"dependencies\": {}\n}\n"
    );
    assert_eq!(
        fs::read_to_string(app.join("helper.bx")).unwrap(),
        HELPER.replace("fn where(", "fn where_(")
    );
    assert_eq!(
        fs::read_to_string(app.join("main.bx")).unwrap(),
        MAIN.replace("unsafe", "unsafe_")
            .replace("let where", "let where_")
            .replace("helper.where(", "helper.where_(")
            .replace("{where}", "{where_}")
            .replace("total(where,", "total(where_,")
    );
    let run = binx(&app, &home, &["run", "main.bx"]);
    ok(&run);
    assert_eq!(out(&run), OUTPUT, "the same program after the move");
    let r = binx(&app, &home, &["upgrade"]);
    ok(&r);
    assert!(
        err(&r).contains("ok: `shop` is on edition 2027, the newest"),
        "{}",
        err(&r)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn edition_2027_refuses_reserved_names() {
    let d = temp("refuse");
    let home = d.join("home");
    // Outside a project: the newest edition. Fields and members are fine.
    let src = "type T {\n  select: Int\n}\n\nfn main() {\n  let select_ = 5\n  let select = T(select: 1).select\n  print(select + select_)\n}\n";
    fs::write(d.join("app.bx"), src).unwrap();
    for cmd in ["run", "interp"] {
        let r = binx(&d, &home, &[cmd, "app.bx"]);
        assert_eq!(r.status.code(), Some(1), "{cmd}: {}", err(&r));
        let e = err(&r);
        assert!(
            e.contains("error: `select` is a reserved word") && e.contains("app.bx:7:7"),
            "{cmd}: {e}"
        );
        assert!(
            e.contains("waiting on several channels at once, as in Go"),
            "{cmd}: {e}"
        );
    }
    let e = err(&binx(&d, &home, &["run", "app.bx"]));
    assert!(e.contains("app.bx:8:9"), "every use is listed: {e}");
    assert!(
        e.contains(
            "2 names use a word reserved in edition 2027: `binx upgrade --fix` renames them"
        ),
        "{e}"
    );
    // `select_` is taken: the new name is `select_2`.
    let r = binx(&d, &home, &["upgrade", "--fix", "--yes", "app.bx"]);
    ok(&r);
    assert!(
        err(&r).contains("isn't in a project (no binx.json)"),
        "{}",
        err(&r)
    );
    assert!(err(&r).contains("renamed 2 names"), "{}", err(&r));
    assert_eq!(
        fs::read_to_string(d.join("app.bx")).unwrap(),
        src.replace("let select =", "let select_2 =")
            .replace("print(select +", "print(select_2 +")
    );
    let r = binx(&d, &home, &["run", "app.bx"]);
    ok(&r);
    assert_eq!(out(&r), "6\n");
    let r = binx(&d, &home, &["upgrade", "app.bx"]);
    ok(&r);
    assert!(
        err(&r).contains("ok: nothing in it needs to change"),
        "{}",
        err(&r)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn editions_mix_and_are_checked() {
    let d = temp("mix");
    let home = d.join("home");
    // A package still on 2026 names a function `select`...
    let lib = d.join("lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("binx.json"), "{\"name\": \"lib\"}\n").unwrap();
    fs::write(
        lib.join("lib.bx"),
        "fn select(n: Int) -> Int {\n  n * 2\n}\n",
    )
    .unwrap();
    // ...and a 2027 project calls it: after a dot, that's allowed.
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    let r = binx(&app, &home, &["init", "app"]);
    ok(&r);
    let manifest = fs::read_to_string(app.join("binx.json")).unwrap();
    assert!(
        manifest.contains("\"edition\": \"2027\""),
        "new projects start on the newest: {manifest}"
    );
    assert!(
        manifest.contains("\"build\": {\n    \"profile\": \"safe\"\n  }"),
        "new projects show their profile: {manifest}"
    );
    assert!(
        String::from_utf8_lossy(&r.stdout).contains("\"profile\": \"safe\" keeps every check on")
    );
    ok(&binx(&app, &home, &["add", "../lib"]));
    fs::write(
        app.join("main.bx"),
        "import lib\n\nfn main() {\n  print(lib.select(21))\n}\n",
    )
    .unwrap();
    let r = binx(&app, &home, &["run", "main.bx"]);
    ok(&r);
    assert_eq!(out(&r), "42\n");
    // `binx interp` reads a file in its project's edition too.
    fs::write(
        lib.join("try.bx"),
        "fn main() {\n  let where = 3\n  print(where)\n}\n",
    )
    .unwrap();
    let r = binx(&lib, &home, &["interp", "try.bx"]);
    ok(&r);
    assert_eq!(out(&r), "3\n");

    // An edition this binx doesn't know.
    fs::write(
        lib.join("binx.json"),
        "{\"name\": \"lib\", \"edition\": \"2099\"}\n",
    )
    .unwrap();
    let r = binx(&lib, &home, &["run", "try.bx"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(
        err(&r).contains("\"edition\" must be one of \"2026\", \"2027\" (this binx knows up to 2027; a newer edition needs a newer binx)"),
        "{}",
        err(&r)
    );
    let v = binx(&d, &home, &["--version"]);
    assert!(out(&v).contains("(editions 2026, 2027)"), "{}", out(&v));
    let _ = fs::remove_dir_all(&d);
}

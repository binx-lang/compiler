//! Editions and `binx upgrade`: edition 2027 (the first) refuses reserved
//! words as names (but not as fields or after a dot), editions this binx
//! doesn't know are refused, and `binx upgrade` shows and makes the move.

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

/// `q.where` without a call became `where_`, the name of another function: the program
/// compiled, and gave something else. `Query.select(4)` kept its old name.
#[test]
fn upgrade_keeps_which_function_is_meant() {
    let d = temp("meant");
    let home = d.join("home");
    let src = "type Query {
  step: Int

  fn where(self, n: Int) -> Int {
    n + self.step
  }

  fn select(n: Int) -> Int {
    n * 2
  }
}

fn where(n: Int) -> Int {
  n * 1000
}

fn twice(f: fn(Int) -> Int) -> Int {
  f(f(1))
}

fn main() {
  let q = Query(1)
  print(twice(q.where))
  print(where(2) + q.where(0))
  print(Query.select(4))
  print(twice(Query.select))
}
";
    fs::write(d.join("app.bx"), src).unwrap();
    ok(&binx(&d, &home, &["upgrade", "--fix", "--yes", "app.bx"]));
    assert_eq!(
        fs::read_to_string(d.join("app.bx")).unwrap(),
        src.replace("where", "where_").replace("select", "select_")
    );
    let r = binx(&d, &home, &["run", "app.bx"]);
    ok(&r);
    assert_eq!(out(&r), "3\n2001\n8\n4\n");
}

#[test]
fn upgrade_renames_reserved_words_in_a_project() {
    let d = temp("upgrade");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    // Code that names things with reserved words (pasted in from elsewhere,
    // say): it doesn't compile, and `binx upgrade` renames them.
    let manifest =
        "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\",\n  \"dependencies\": {}\n}\n";
    fs::write(app.join("binx.json"), manifest).unwrap();
    fs::write(app.join("helper.bx"), HELPER).unwrap();
    fs::write(app.join("main.bx"), MAIN).unwrap();
    let run = binx(&app, &home, &["run", "main.bx"]);
    assert_eq!(run.status.code(), Some(1));
    assert!(
        err(&run).contains("is a reserved word in edition 2027"),
        "{}",
        err(&run)
    );

    // The report: every place, why, and nothing written.
    let r = binx(&app, &home, &["upgrade"]);
    ok(&r);
    let e = err(&r);
    for want in [
        "`shop` is on edition 2027, the newest.",
        "Renaming reserved words changes 7 places in 2 files:",
        "error: `where` is a reserved word in edition 2027\n --> helper.bx:2:4",
        "--> main.bx:8:10",
        "--> main.bx:15:20",
        "conditions on shared behavior",
        "and 1 call to what's renamed",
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
    assert!(out(&r).contains("- fn where(text"), "{}", out(&r));
    assert!(
        !out(&r).contains("binx.json"),
        "the edition stays: {}",
        out(&r)
    );

    let r = binx(&app, &home, &["upgrade", "--fix", "--yes"]);
    ok(&r);
    assert!(err(&r).contains("renamed 7 names"), "{}", err(&r));
    assert_eq!(fs::read_to_string(app.join("binx.json")).unwrap(), manifest);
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
    assert_eq!(out(&run), OUTPUT, "the program runs after the renames");
    let r = binx(&app, &home, &["upgrade"]);
    ok(&r);
    assert!(
        err(&r).contains("ok: nothing in it needs to change"),
        "{}",
        err(&r)
    );
    let _ = fs::remove_dir_all(&d);
}

/// Found by a hunt: only the uses of a closure's parameter were renamed.
#[test]
fn upgrade_renames_the_parameter_of_a_closure() {
    let d = temp("closure");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("binx.json"),
        "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\"\n}\n",
    )
    .unwrap();
    let text = "fn main() {\n  let more = fn(yield: Int) => yield + 1\n  let sum = fn(a: Int, where: Int) -> Int {\n    a + where\n  }\n  print(more(1) + sum(2, 3))\n}\n";
    fs::write(app.join("main.bx"), text).unwrap();
    ok(&binx(&app, &home, &["upgrade", "--fix", "--yes"]));
    assert_eq!(
        fs::read_to_string(app.join("main.bx")).unwrap(),
        text.replace("yield", "yield_").replace("where", "where_")
    );
    let run = binx(&app, &home, &["run", "main.bx"]);
    ok(&run);
    assert_eq!(out(&run), "7\n");
    let _ = fs::remove_dir_all(&d);
}

/// A function that an import lists can also be written with its module's name.
#[test]
fn upgrade_renames_a_listed_name_written_in_full() {
    let d = temp("listed");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    let json = "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\"\n}\n";
    fs::write(app.join("binx.json"), json).unwrap();
    let util = "fn where(n: Int) -> Int {\n  n + 1\n}\n\nfn as(n: Int) -> Int {\n  n * 2\n}\n";
    fs::write(app.join("util.bx"), util).unwrap();
    let text = "import util.{where, as}\n\nfn main() {\n  print(where(3) + util.where(4) + as(1) + util.as(2))\n}\n";
    fs::write(app.join("main.bx"), text).unwrap();
    ok(&binx(&app, &home, &["upgrade", "--fix", "--yes"]));
    let run = binx(&app, &home, &["run", "main.bx"]);
    ok(&run);
    assert_eq!(out(&run), "15\n");
    let _ = fs::remove_dir_all(&d);
}

/// The calls of a method that is renamed are renamed with it, but not a field
/// of that name. Libraries and tests, which no program uses, are changed and
/// compiled too.
#[test]
fn upgrade_renames_the_calls_of_a_method() {
    let d = temp("upgrade-methods");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("binx.json"),
        "{\n  \"name\": \"app\",\n  \"edition\": \"2027\"\n}\n",
    )
    .unwrap();
    let query = "type Row {
  where: Int
}

type Query {
  text: String
  n: Int = 0

  fn where(self, c: String) -> Query {
    Query(text: \"{self.text} {c}\", n: self.n + 1)
  }

  var fn yield(self, n: Int) {
    self.text = \"{self.text}:{n}\"
  }

  fn both(self) -> Query {
    self.where(\"a\").where(\"b\")
  }
}

fn is(q: Query) -> Bool {
  let row = Row(where: q.n)
  row.where > 0
}

fn users() -> String {
  var q = Query(text: \"select\").both()
  q.yield(3)
  \"{q.where(\"c\").text} {q.n} {is(q)}\"
}
";
    fs::write(app.join("query.bx"), query).unwrap();
    // A library no program imports, a test, and a program that calls the
    // module by another name.
    let lib = "import query\n\ntype Row {\n  n: Int\n}\n\nfn first(q: query.Query) -> String {\n  let f = fn(r: Row) => q.where(\"r{r.n}\").text\n  f(Row(1))\n}\n";
    fs::write(app.join("lib.bx"), lib).unwrap();
    let test = "import query\n\nfn test_where() {\n  assert_eq(query.Query(text: \"x\").where(\"y\").text, \"x y\")\n}\n";
    fs::write(app.join("query_test.bx"), test).unwrap();
    let main = "import query as q\n\nfn main() {\n  print(q.users())\n  print(q.is(q.Query(text: \"m\").where(\"n\")))\n}\n";
    fs::write(app.join("main.bx"), main).unwrap();

    let r = binx(&app, &home, &["upgrade", "--fix", "--yes"]);
    ok(&r);
    let read = |f: &str| fs::read_to_string(app.join(f)).unwrap();
    assert_eq!(
        read("query.bx"),
        query
            .replace("fn where(", "fn where_(")
            .replace(".where(", ".where_(")
            .replace("yield(", "yield_(")
            .replace("fn is(", "fn is_(")
            .replace("{is(", "{is_(")
    );
    assert_eq!(read("lib.bx"), lib.replace(".where(", ".where_("));
    assert_eq!(read("query_test.bx"), test.replace(".where(", ".where_("));
    assert_eq!(
        read("main.bx"),
        main.replace("q.is(", "q.is_(")
            .replace(".where(", ".where_(")
    );
    let r = binx(&app, &home, &["run", "main.bx"]);
    ok(&r);
    assert_eq!(out(&r), "select a b:3 c 2 true\ntrue\n");
    ok(&binx(&app, &home, &["check", "lib.bx"]));
    ok(&binx(&app, &home, &["test"]));

    // A program with an error of its own: that error, and nothing written.
    fs::write(app.join("main.bx"), main.replace("print(", "prin(")).unwrap();
    fs::write(app.join("query.bx"), query).unwrap();
    let r = binx(&app, &home, &["upgrade", "--fix", "--yes"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(err(&r).contains("`prin` is not defined"), "{}", err(&r));
    assert_eq!(read("query.bx"), query);

    // A library with one is changed, and a note says what may be missed.
    let bad = d.join("bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("binx.json"), "{\n  \"name\": \"bad\"\n}\n").unwrap();
    let text = "type P {\n  n: Int\n\n  fn is(self) -> Int {\n    self.n\n  }\n}\n\nfn f(p: P) -> Int {\n  p.is() + missing()\n}\n";
    fs::write(bad.join("bad.bx"), text).unwrap();
    let r = binx(&bad, &home, &["upgrade", "--fix", "--yes"]);
    assert!(
        err(&r).contains("bad.bx doesn't compile, so calls in it may be missed"),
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
            e.contains("`select` waits for the first of several channels"),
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
fn editions_are_checked() {
    let d = temp("mix");
    let home = d.join("home");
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
    // A package without "edition" is read in the first one, 2027: a
    // reserved word can't name its function, but works after a dot.
    let lib = d.join("lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("binx.json"), "{\"name\": \"lib\"}\n").unwrap();
    fs::write(
        lib.join("lib.bx"),
        "fn double(n: Int) -> Int {\n  n * 2\n}\n",
    )
    .unwrap();
    ok(&binx(&app, &home, &["add", "../lib"]));
    fs::write(
        app.join("main.bx"),
        "import lib\n\nfn main() {\n  print(lib.double(21))\n}\n",
    )
    .unwrap();
    let r = binx(&app, &home, &["run", "main.bx"]);
    ok(&r);
    assert_eq!(out(&r), "42\n");
    fs::write(
        lib.join("try.bx"),
        "fn main() {\n  let where = 3\n  print(where)\n}\n",
    )
    .unwrap();
    let r = binx(&lib, &home, &["interp", "try.bx"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(
        err(&r).contains("`where` is a reserved word in edition 2027"),
        "{}",
        err(&r)
    );

    // Editions this binx doesn't know: a year before the first (there's no
    // 2026 edition), and a newer one.
    for ed in ["2026", "2099"] {
        fs::write(
            lib.join("binx.json"),
            format!("{{\"name\": \"lib\", \"edition\": \"{ed}\"}}\n"),
        )
        .unwrap();
        let r = binx(&lib, &home, &["run", "try.bx"]);
        assert_eq!(r.status.code(), Some(1));
        assert!(
            err(&r).contains("\"edition\" must be one of \"2027\" (this binx knows up to 2027; a newer edition needs a newer binx)"),
            "{}",
            err(&r)
        );
    }
    let v = binx(&d, &home, &["--version"]);
    assert!(out(&v).contains("(edition 2027)"), "{}", out(&v));
    let _ = fs::remove_dir_all(&d);
}

/// Runs binx in a terminal (a pseudo-terminal made by `script`), typing
/// `input` a line at a time: for the question `binx upgrade --fix` asks.
fn in_terminal(dir: &Path, home: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let exe = env!("CARGO_BIN_EXE_binx");
    let mut cmd = Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.arg("-q").arg("/dev/null").arg(exe).args(args);
    } else {
        let line = std::iter::once(exe)
            .chain(args.iter().copied())
            .map(|a| format!("'{a}'"))
            .collect::<Vec<_>>()
            .join(" ");
        cmd.args(["-qec", &line, "/dev/null"]);
    }
    let mut child = cmd
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("script runs");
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
    format!("{}{}", out(&o), err(&o)).replace("\r\n", "\n")
}

#[test]
fn upgrade_asks_and_refuses() {
    let d = temp("upgrade-ask");
    let home = d.join("home");
    let manifest = "{\n  \"name\": \"shop\"\n}\n";
    let code = "fn main() {\n  let where = 1\n  print(where)\n}\n";

    // In a terminal it asks; anything but yes changes nothing.
    let no = d.join("no");
    fs::create_dir_all(&no).unwrap();
    fs::write(no.join("binx.json"), manifest).unwrap();
    fs::write(no.join("main.bx"), code).unwrap();
    let t = in_terminal(&no, &home, &["upgrade", "--fix"], "n\n");
    assert!(t.contains("Apply these changes to 1 file? [y/N]"), "{t}");
    assert!(t.contains("nothing changed"), "{t}");
    assert_eq!(fs::read_to_string(no.join("main.bx")).unwrap(), code);
    let t = in_terminal(&no, &home, &["upgrade", "--fix"], "y\n");
    assert!(t.contains("renamed 2 names"), "{t}");
    assert_eq!(
        fs::read_to_string(no.join("main.bx")).unwrap(),
        code.replace("where", "where_")
    );

    // A module file named with a reserved word: renamed by hand first.
    let m = d.join("module");
    fs::create_dir_all(&m).unwrap();
    fs::write(m.join("binx.json"), manifest).unwrap();
    fs::write(m.join("where.bx"), "fn x() -> Int {\n  1\n}\n").unwrap();
    fs::write(
        m.join("main.bx"),
        "import where\n\nfn main() {\n  print(where.x())\n}\n",
    )
    .unwrap();
    let r = binx(&m, &home, &["upgrade", "--fix", "--yes"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(
        err(&r).contains("1 module file is named with a reserved word: rename it first"),
        "{}",
        err(&r)
    );

    // Code that doesn't read: its error first.
    let s = d.join("broken-code");
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join("binx.json"), manifest).unwrap();
    fs::write(s.join("main.bx"), "fn main() {\n  print(\"Montreal)\n}\n").unwrap();
    let r = binx(&s, &home, &["upgrade"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(err(&r).contains("fix this error first"), "{}", err(&r));

    // Wrong arguments, a missing file, a binx.json that doesn't read.
    let r = binx(&d, &home, &["upgrade", "--bogus"]);
    assert!(!r.status.success());
    let r = binx(&d, &home, &["upgrade", "nope.bx"]);
    assert!(err(&r).contains("cannot read nope.bx"), "{}", err(&r));
    let b = d.join("broken-json");
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join("binx.json"), "{ nope").unwrap();
    let r = binx(&b, &home, &["upgrade"]);
    assert!(err(&r).contains("binx.json: line 1"), "{}", err(&r));
    let _ = fs::remove_dir_all(&d);
}

/// A module in a folder: only its declaration was renamed, so the program didn't
/// compile any more, and nothing was written.
#[test]
fn upgrade_renames_what_is_called_in_folders() {
    let d = temp("upgrade-folders");
    let home = d.join("home");
    let app = d.join("app");
    fs::create_dir_all(app.join("parts/deep")).unwrap();
    fs::write(
        app.join("binx.json"),
        "{\"name\": \"shop\", \"edition\": \"2027\"}\n",
    )
    .unwrap();
    fs::write(app.join("parts/helper.bx"), "fn where() -> Int {\n  5\n}\n").unwrap();
    fs::write(
        app.join("parts/deep/other.bx"),
        "fn where() -> Int {\n  6\n}\n",
    )
    .unwrap();
    fs::write(app.join("parts/third.bx"), "fn where() -> Int {\n  7\n}\n").unwrap();
    fs::write(
        app.join("main.bx"),
        "import parts.helper\nimport parts.deep.other as o\nimport parts.{third}\n\nfn main() {\n  print(helper.where(), o.where(), third.where())\n}\n",
    )
    .unwrap();
    let r = binx(&app, &home, &["upgrade", "--fix", "--yes"]);
    assert_eq!(r.status.code(), Some(0), "{}", err(&r));
    let run = binx(&app, &home, &["run", "main.bx"]);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "567\n",
        "{}",
        err(&run)
    );
    let _ = fs::remove_dir_all(&d);
}

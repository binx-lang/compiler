//! Settings on functions end to end: `binx build`, `run`, `check` and
//! `test` print them; `--strict` turns `@unchecked` back off; `binx test`
//! compares code with `@unchecked` against a build with every check on; a
//! package's `@unchecked` applies only when binx.json allows it.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("BINX_HOME", dir.join(".home"))
        .output()
        .expect("binx runs")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const WRAP: &str = "@unchecked(overflow)\nfn double(n: Int) -> Int {\n  n * 2\n}\n\nfn main() {\n  print(double(9223372036854775807))\n}\n";

#[test]
fn settings_end_to_end() {
    let root = std::env::temp_dir().join(format!("binx-settings-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("wrap.bx"), WRAP).unwrap();

    // `run` and `check` print the setting and where it is; the overflow wraps.
    let o = binx(&root, &["run", "wrap.bx"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(
        t.contains("settings:\n  @unchecked(overflow) on `double` (wrap.bx:1)"),
        "{t}"
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout), "-2\n");
    let t = text(&binx(&root, &["check", "wrap.bx"]));
    assert!(t.contains("@unchecked(overflow) on `double`"), "{t}");

    // `--strict`: every check on, and the summary says so.
    let o = binx(&root, &["run", "--strict", "wrap.bx"]);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(
        t.contains("off, --strict checks everything")
            && t.contains("panic: integer overflow (at wrap.bx:3)"),
        "{t}"
    );
    let t = text(&binx(&root, &["run", "--strict", "--unchecked", "wrap.bx"]));
    assert!(t.contains("use one of them"), "{t}");

    // `binx build` prints them too.
    let o = binx(&root, &["build", "wrap.bx", "-o", "wrap"]);
    assert!(
        text(&o).contains("@unchecked(overflow) on `double`"),
        "{}",
        text(&o)
    );

    // `binx test` runs code with `@unchecked` twice, and a test that only
    // passes because the check is off fails.
    fs::write(
        root.join("wrap_test.bx"),
        "import wrap\n\nfn test_small() {\n  assert_eq(wrap.double(4), 8)\n}\n\nfn test_huge() {\n  print(wrap.double(9223372036854775807))\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("wrap.bx"),
        WRAP.replace(
            "\n\nfn main() {\n  print(double(9223372036854775807))\n}\n",
            "\n",
        ),
    )
    .unwrap();
    fs::remove_file(root.join("wrap")).ok();
    let o = binx(&root, &["test"]);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    for want in [
        "  ✓ small",
        "  ✗ huge",
        "It passes with your @unchecked settings only because that turns off the check that caught this",
        "each test ran twice: with every check on (--strict) and with your @unchecked settings",
        "1 passed, 1 failed",
    ] {
        assert!(t.contains(want), "missing {want:?} in:\n{t}");
    }
    // `--no-compare` skips that, with the warning box.
    let o = binx(&root, &["test", "--no-compare"]);
    let t = text(&o);
    assert!(
        o.status.success() && t.contains("WARNING: --no-compare"),
        "{t}"
    );

    // A package's `@unchecked` is ignored unless binx.json allows it.
    let pkg = root.join("fast");
    let app = root.join("app");
    fs::create_dir_all(&pkg).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::write(pkg.join("binx.json"), r#"{"name": "fast"}"#).unwrap();
    fs::write(
        pkg.join("fast.bx"),
        "@unchecked(overflow)\nfn double(n: Int) -> Int {\n  once(n) * 2\n}\n\n@inline\nfn once(n: Int) -> Int {\n  apart(rare(n))\n}\n\n@noinline\nfn apart(n: Int) -> Int {\n  n\n}\n\n@cold\nfn rare(n: Int) -> Int {\n  careful(n)\n}\n\n@checked\nfn careful(n: Int) -> Int {\n  n\n}\n",
    )
    .unwrap();
    fs::write(
        app.join("main.bx"),
        "import fast\n\nfn main() {\n  print(fast.double(9223372036854775807))\n}\n",
    )
    .unwrap();
    fs::write(
        app.join("binx.json"),
        r#"{"name": "app", "dependencies": {"fast": "../fast"}}"#,
    )
    .unwrap();
    let o = binx(&app, &["run", "main.bx"]);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(
        t.contains("@unchecked in package `fast` ignored")
            && t.contains("\"allow_unchecked\": [\"fast\"]")
            && t.contains("panic: integer overflow"),
        "{t}"
    );
    fs::write(
        app.join("binx.json"),
        r#"{"name": "app", "dependencies": {"fast": "../fast"}, "build": {"allow_unchecked": ["fast"]}}"#,
    )
    .unwrap();
    let o = binx(&app, &["run", "main.bx"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert_eq!(String::from_utf8_lossy(&o.stdout), "-2\n", "{t}");
    assert!(
        t.contains("@unchecked(overflow) on `fast.double`")
            && !t.contains("ignored")
            && !t.contains("@inline")
            && !t.contains("@noinline")
            && !t.contains("@cold") // how a package is fast is its own business
            && !t.contains("@checked"), // and so is where it's careful
        "{t}"
    );
    fs::write(
        app.join("binx.json"),
        r#"{"name": "app", "dependencies": {"fast": "../fast"}, "build": {"fast": true}}"#,
    )
    .unwrap();
    let t = text(&binx(&app, &["run", "main.bx"]));
    assert!(t.contains("\"build\" doesn't know \"fast\""), "{t}");

    let _ = fs::remove_dir_all(&root);
}

/// A name that BinX doesn't know was skipped: `"sanbox": true` left the program
/// without the sandbox that its author believed in.
#[test]
fn a_misspelled_setting_stops_the_build() {
    let root = std::env::temp_dir().join(format!("binx-misspelled-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bx"), "fn main() {\n  print(\"ran\")\n}\n").unwrap();
    let with = |line: &str| {
        let text = format!("{{\"name\": \"shop\", \"edition\": \"2027\", {line}}}\n");
        fs::write(root.join("binx.json"), text).unwrap();
        let o = binx(&root, &["run", "main.bx"]);
        (o.status.code(), text_of(&o))
    };
    fn text_of(o: &Output) -> String {
        text(o)
    }
    for (line, meant) in [
        ("\"sanbox\": true", "sandbox"),
        ("\"critcal\": true", "critical"),
        ("\"strict_networks\": []", "strict_network"),
        ("\"signature\": \"required\"", "signatures"),
        ("\"ofline\": true", "offline"),
    ] {
        let (code, said) = with(line);
        assert_eq!(code, Some(1), "{line}: {said}");
        assert!(
            said.contains("there is no setting")
                && said.contains(&format!("did you mean \"{meant}\"?"))
                && !said.contains("ran"),
            "{line}: {said}"
        );
    }
    let (code, said) = with("\"frobnicate\": 1");
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("docs/settings.md"), "{said}");
    let (code, said) = with("\"packages\": {\"wait\": 3}");
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("\"packages\" doesn't know \"wait\" (it has \"wait_days\""),
        "{said}"
    );
    // What's only for a reader.
    let (code, said) = with(
        "\"//\": \"a note\", \"license\": \"MIT\", \"version\": \"1.2.0\", \"description\": \"a shop\", \"packages\": {\"wait_days\": 3}",
    );
    assert_eq!(code, Some(0), "{said}");
    // A size without its unit: 256 bytes, which stopped every process but main.
    let (code, said) = with("\"processes\": {\"memory\": \"256\"}");
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("must be a size: a number and B, KB, MB or GB"),
        "{said}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// The list of settings never hides one: a method called like a hidden function of the
/// compiler was left out.
#[test]
fn a_method_called_default_is_listed() {
    let d = std::env::temp_dir().join(format!("binx-settings-default-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("main.bx"),
        "type Table {
  n: Int

  @unchecked
  fn default(i: Int) -> Int {
    i * 2
  }

  @unchecked
  fn let(i: Int) -> Int {
    i * 3
  }
}

fn main() {
  print(Table.default(1) + Table.let(2))
}
",
    )
    .unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["check", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    let said =
        String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout);
    assert!(
        said.contains("`Table.default` (main.bx:4)") && said.contains("`Table.let` (main.bx:9)"),
        "{said}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// ATTACK: a package that puts `@unchecked` wherever a function can stand, to read behind the
/// end of a list. Above a function of its own mark it was taken, without a word in binx.json.
#[test]
fn a_package_cannot_turn_checks_off_from_any_place() {
    let root = std::env::temp_dir().join(format!("binx-places-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for dir in ["dep/more", "app"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let at = |head: &str| {
        format!("  @unchecked\n  fn at({head}xs: List[Int], i: Int) -> Int {{\n    xs[i]\n  }}\n")
    };
    fs::write(root.join("dep/binx.json"), r#"{"name": "dep"}"#).unwrap();
    let dep = format!(
        "import more.box.{{Box}}\n\n#[Mark]\ntype Fast {{\n  on: Bool = true\n}}\n\nextend #[Fast] {{\n{}\n  @trusted\n  fn raw(self, text: String) -> String {{\n    text\n  }}\n}}\n\ntype Plain {{\n  id: Int = 0\n\n{}}}\n\nextend Box {{\n{}}}\n\ninterface Reads {{\n{}}}\n\n{}\nfn boxed(xs: List[Int], i: Int) -> Int {{\n  Box().at(xs, i)\n}}\n",
        at("self, "), at("self, "), at("self, "), at("self, "), at("")
    );
    fs::write(root.join("dep/dep.bx"), dep).unwrap();
    fs::write(
        root.join("dep/more/box.bx"),
        "type Box {\n  id: Int = 0\n}\n",
    )
    .unwrap();
    let asks = [
        "Order().at(xs, 9)",
        "dep.Plain().at(xs, 9)",
        "dep.boxed(xs, 9)",
        "Shelf().at(xs, 9)",
        "dep.at(xs, 9)",
    ];
    let mut main = String::from("import dep\nimport process\n\n#[dep.Fast]\ntype Order {\n  id: Int = 0\n}\n\ntype Shelf implements dep.Reads {\n  id: Int = 0\n}\n\n");
    for (n, ask) in asks.iter().enumerate() {
        main += &format!("fn ask{n}(xs: List[Int]) {{\n  print(\"READ {n}: {{{ask}}}\")\n}}\n\n");
    }
    main += "fn main() {\n  let xs = [1, 2, 3]\n";
    for n in 0..asks.len() {
        main += &format!("  let _ = process.wait(spawn ask{n}(xs))\n");
    }
    main += "}\n";
    fs::write(root.join("app/main.bx"), main).unwrap();
    fs::write(
        root.join("app/binx.json"),
        r#"{"name": "app", "dependencies": {"dep": "../dep"}}"#,
    )
    .unwrap();
    let t = text(&binx(&root.join("app"), &["run", "main.bx"]));
    assert_eq!(t.matches("the index is 9").count(), asks.len(), "{t}");
    assert!(!t.contains("READ"), "{t}");
    assert_eq!(
        t.matches("in package `dep` ignored").count(),
        asks.len(),
        "{t}"
    );

    // And what it vouches for through the mark is listed.
    let t = text(&binx(
        &root.join("app"),
        &["check", "--permissions", "main.bx"],
    ));
    assert!(t.contains("@trusted at") && t.contains("dep.bx:14"), "{t}");
    let _ = fs::remove_dir_all(&root);
}

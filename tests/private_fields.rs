//! `private cents: Int` in a type: only the type's own file, its parts
//! (`extend`) and the project's tests read it, change it or give it a value.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BANK: &str = r#"import parts.{statement}

type Account {
  owner: String
  private cents: Int = 0
  city: String = "Montreal"

  fn balance(self) -> Int {
    self.cents
  }

  var fn put(self, more: Int) {
    self.cents += more
  }

  fn text(self) -> String {
    self.line()
  }
}

type Key {
  private bits: List[Int]
}

type Box[T] {
  private held: T

  fn get(self) -> T {
    self.held
  }
}

fn key() -> Key {
  Key([1, 2])
}

fn open(owner: String) -> Account {
  Account(owner, 100)
}

fn box[T](x: T) -> Box[T] {
  Box(x)
}
"#;

/// A part of `Account`, in another file.
const STATEMENT: &str = r#"import bank

extend bank.Account {
  fn line(self) -> String {
    "{self.owner}: {self.cents}"
  }
}
"#;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-fields-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("parts")).unwrap();
    fs::write(d.join("bank.bx"), BANK).unwrap();
    fs::write(d.join("parts/statement.bx"), STATEMENT).unwrap();
    d
}

fn binx(d: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .output()
        .unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn its_own_file_and_its_parts_use_them() {
    let d = dir("own");
    let main = r#"import bank

fn main() {
  var a = bank.open("Ana")
  a.put(50)
  let b = bank.Account("Bia")
  let c = bank.Account(owner: "Caio", city: "Laval")
  print("{a.text()}, {b.balance()}, {c.city}, {a == b}, {bank.box(5).get()}")
  dump(a)
  let _ = bank.key()
}
"#;
    fs::write(d.join("main.bx"), main).unwrap();
    let o = binx(&d, &["run", "main.bx"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        out.starts_with("Ana: 150, 0, Laval, false, 5\n"),
        "{out}{}",
        err(&o)
    );
    // It hides nothing: that's what `#[Sensitive]` is for.
    assert!((out + &err(&o)).contains("cents: 150"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn other_files_are_refused() {
    let d = dir("other");
    let closed = "error: the field `cents` of `bank.Account` is private to the `bank` module";
    let cases = [
        ("print(a.cents)", closed),
        ("a.cents = 5", closed),
        ("a.cents += 5", closed),
        ("let _ = bank.Account(\"Bia\", 5)", closed),
        ("let _ = bank.Account(\"Bia\", cents: 5)", closed),
        ("let _ = bank.Account(owner: \"Bia\", cents: 5)", closed),
        ("var l = [a]\n  l.sort_by(fn(x) => x.cents)", closed),
        (
            "bank.key().bits.len()",
            "error: the field `bits` of `bank.Key` is private to the `bank` module",
        ),
        (
            "let _ = bank.Key([1])",
            "error: the field `bits` of `bank.Key` is private to the `bank` module",
        ),
        (
            "let _ = bank.Key()",
            "error: a `bank.Key` can't be made here: its field `bits` is private",
        ),
        (
            "print(bank.box(5).held)",
            "error: the field `held` of `bank.Box[Int]` is private to the `bank` module",
        ),
        (
            "print(json.encode(a))",
            "error: `bank.Account` (its field `cents` is private) cannot be converted to JSON",
        ),
        (
            "print(json.encode({\"a\": [a]}))",
            "error: `bank.Account` (its field `cents` is private) cannot be converted to JSON",
        ),
        (
            "let b: bank.Account? = json.decode(\"\")\n  print(b.is_some())",
            "error: `bank.Account` (its field `cents` is private) cannot be read from JSON",
        ),
    ];
    for (code, want) in cases {
        let src = format!(
            "import bank\nimport json\n\nfn main() {{\n  var a = bank.open(\"Ana\")\n  a.put(1)\n  {code}\n}}\n"
        );
        fs::write(d.join("main.bx"), &src).unwrap();
        let said = err(&binx(&d, &["check", "main.bx"]));
        assert!(said.contains(want), "for {code}:\n{said}");
    }
    // A constant, and a field's default, are this file's own code too.
    for src in [
        "import bank\n\nlet A = bank.Account(\"Bia\", cents: 5)\n\nfn main() {\n  print(A.balance())\n}\n",
        "import bank\n\ntype Safe {\n  a: bank.Account = bank.Account(\"Bia\", 5)\n}\n\nfn main() {\n  print(Safe().a.balance())\n}\n",
    ] {
        fs::write(d.join("main.bx"), src).unwrap();
        let said = err(&binx(&d, &["check", "main.bx"]));
        assert!(said.contains(closed), "for {src}:\n{said}");
    }
    // Without the private field, both are fine.
    let src = "import bank\n\nlet A = bank.Account(\"Bia\")\n\ntype Safe {\n  a: bank.Account = bank.Account(\"Caio\")\n}\n\nfn main() {\n  print(A.balance(), Safe().a.owner)\n}\n";
    fs::write(d.join("main.bx"), src).unwrap();
    let o = binx(&d, &["run", "main.bx"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout), "0Caio\n", "{}", err(&o));
    // The names it lists are those this file can use.
    let src = "import bank\n\nfn main() {\n  print(bank.open(\"Ana\").money)\n  print(bank.key().bit)\n  let _ = bank.Account(name: \"x\")\n}\n";
    for (line, want) in [
        ("money", "its fields are: owner, city"),
        ("bit)", "it has none that other files can use"),
        ("name:", "its fields are: owner, city"),
    ] {
        let one: String = src
            .lines()
            .filter(|l| !l.starts_with("  ") || l.contains(line))
            .map(|l| format!("{l}\n"))
            .collect();
        fs::write(d.join("main.bx"), one).unwrap();
        let said = err(&binx(&d, &["check", "main.bx"]));
        assert!(said.contains(want), "for {line}:\n{said}");
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn rows_and_forms_do_not_fill_them() {
    let d = dir("rows");
    for (code, want) in [
        (
            "let db = sqlite.open(\":memory:\")?\n  let a: List[bank.Account] = db.query(\"select 1\")\n  print(a.len())",
            "a row can't be read as `bank.Account` (its field `cents` is private)",
        ),
        (
            "let a: bank.Account = http.incoming(\"GET\", \"/\").validated()\n  print(a.owner)",
            "`bank.Account` (its field `cents` is private) can't be filled from a form or JSON",
        ),
    ] {
        let used = if code.contains("sqlite") { "sqlite" } else { "http" };
        let src = format!("import bank\nimport {used}\n\nfn main() -> ! {{\n  {code}\n}}\n");
        fs::write(d.join("main.bx"), &src).unwrap();
        let said = err(&binx(&d, &["check", "main.bx"]));
        assert!(said.contains(want), "for {code}:\n{said}");
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_projects_tests_use_them() {
    let d = dir("test");
    fs::write(
        d.join("bank_test.bx"),
        "import bank\n\nfn test_cents() {\n  let a = bank.Account(\"Ana\", cents: 7)\n  assert_eq(a.cents, 7)\n  assert_eq(bank.Key([1]).bits.len(), 1)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "bank_test.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

/// What the standard library keeps in a shared number is its own.
#[test]
fn a_shared_number_keeps_its_channel() {
    let d = dir("std");
    for code in ["n.inner.send(5)", "let _ = shared.Number(channel())"] {
        let src = format!(
            "import shared\n\nfn main() {{\n  let n = shared.number(1)\n  print(n.get())\n  {code}\n}}\n"
        );
        fs::write(d.join("main.bx"), &src).unwrap();
        let said = err(&binx(&d, &["check", "main.bx"]));
        let want = "the field `inner` of `shared.Number` is private to the `shared` module";
        assert!(said.contains(want), "for {code}:\n{said}");
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn one_file_alone() {
    let d = dir("alone");
    // `private` is still a name like any other.
    let src = "type Room {\n  private beds: Int = 2\n  private: Bool = true\n}\n\nfn main() {\n  let r = Room()\n  print(\"{r.beds} {r.private}\")\n}\n";
    fs::write(d.join("main.bx"), src).unwrap();
    let o = binx(&d, &["run", "main.bx"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "2 true\n",
        "{}",
        err(&o)
    );
    let mark = "#[Mark]\ntype Model {\n  private table: String = \"\"\n}\n\nfn main() {}\n";
    fs::write(d.join("main.bx"), mark).unwrap();
    let said = err(&binx(&d, &["check", "main.bx"]));
    assert!(
        said.contains("error: a mark's field can't be private"),
        "{said}"
    );
    let _ = fs::remove_dir_all(&d);
}

//! Marks: `#[Mark]` types, `extend #[Model]`, and what they add to types in
//! other files (tests/marks/ is a small framework and a program that uses
//! it). The mistakes are in tests/errors/marks.bx.

use std::path::{Path, PathBuf};
use std::process::Command;

const SAYS: &str = "Order(id: Int, city: String, total: Decimal, note: String? or none) 3
1 | Montreal | 14.37
1 order, 2 lines
OrderLine(id: Int, order_id -> number, item: String) 3
croissant
no first order
";

const FILES: [&str; 4] = [
    "framework.bx",
    "main.bx",
    "models/order.bx",
    "models/order_line.bx",
];

/// A copy of tests/marks/ to run and to change.
fn project(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-marks-{name}-{}", std::process::id()));
    std::fs::create_dir_all(d.join("models")).unwrap();
    for f in FILES {
        std::fs::copy(Path::new("tests/marks").join(f), d.join(f)).unwrap();
    }
    d
}

fn binx(d: &Path, args: &[&str], llvm: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (text(&out.stdout), text(&out.stderr))
}

fn change(d: &Path, file: &str, from: &str, to: &str) {
    let text = std::fs::read_to_string(d.join(file)).unwrap();
    assert!(text.contains(from), "{file} has no {from}");
    std::fs::write(d.join(file), text.replace(from, to)).unwrap();
}

#[test]
fn both_code_generators_agree() {
    for llvm in ["1", "0"] {
        let d = project(&format!("run{llvm}"));
        let (said, err) = binx(&d, &["run", "main.bx"], llvm);
        assert_eq!(said, SAYS, "BINX_LLVM={llvm}: {err}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// Values of every kind, closures, a `var fn`, loops inside loops, a private
/// type: the same in the playground.
#[test]
fn every_back_end_agrees_on_the_corners() {
    let says =
        "11.00 0 3 true\n5 10 2.50\n2\n0 10\nidsize idcost sizeid sizecost costid costsize \n";
    for (how, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
        let (said, err) = binx(Path::new("."), &[how, "tests/marks/corners.bx"], llvm);
        assert_eq!(said, says, "{how}, BINX_LLVM={llvm}: {err}");
    }
}

/// With migrations/, the SQL a mark writes is checked for each type, and
/// what's wrong is shown at the type.
#[test]
fn the_sql_is_checked_for_each_type() {
    let d = project("sql");
    std::fs::create_dir_all(d.join("migrations")).unwrap();
    let tables = "create table old_orders (id integer primary key, city text not null, total text not null, note text, deleted integer not null);\ncreate table order_lines (id integer primary key, order_id integer not null, item text not null);\n";
    std::fs::write(d.join("migrations/001.sql"), tables).unwrap();
    std::fs::write(d.join("binx.json"), "{\"name\": \"shop\"}\n").unwrap();
    // (A table that the program itself makes isn't checked.)
    let main = "import models.{Order, OrderLine}\n\nfn main() -> ! {\n  print(Order.find(1).describe())\n  print(OrderLine.find(1).describe())\n}\n";
    std::fs::write(d.join("main.bx"), main).unwrap();
    let (said, err) = binx(&d, &["check", "main.bx"], "1");
    assert_eq!(said + &err, "ok: main.bx\n");

    // At the field, once, though several functions read it.
    change(&d, "models/order_line.bx", "item: String", "itm: String");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(err.contains("--> models/order_line.bx:9:3"), "{err}");
    assert!(
        err.contains("`#[Model]` on `OrderLine` asks: select id, order_id, itm from order_lines"),
        "{err}"
    );
    assert_eq!(err.matches("error:").count(), 1, "{err}");
    change(&d, "models/order_line.bx", "itm: String", "item: String");

    // At the mark, when it's the table.
    change(&d, "models/order.bx", "old_orders", "old_order");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(err.contains("there is no table `old_order`"), "{err}");
    assert!(err.contains("--> models/order.bx:3:1"), "{err}");
    change(&d, "models/order.bx", "old_order", "old_orders");

    // The type of a column.
    change(&d, "models/order.bx", "city: String", "city: Int");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(
        err.contains("`city` holds text, and `Order.city` is a whole number"),
        "{err}"
    );
    std::fs::remove_dir_all(&d).unwrap();
}

/// Marks of another file: listed, by the module's name, or neither.
#[test]
fn a_mark_is_named_like_a_type() {
    let d = project("names");
    let import = "import framework.{Model}";
    let order = "models/order.bx";
    change(&d, order, import, "import framework");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(
        err.contains("`Model` is a mark of `framework`: write `#[framework.Model]`"),
        "{err}"
    );

    change(&d, order, "#[Model(", "#[framework.Model(");
    let (said, err) = binx(&d, &["run", "main.bx"], "1");
    assert_eq!(said, SAYS, "{err}");

    // An import that only a mark uses is used; one that nothing uses isn't.
    change(
        &d,
        order,
        "import framework",
        "import framework.{BelongsTo}\nimport json",
    );
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(
        err.contains("`BelongsTo`") && err.contains("`json`"),
        "{err}"
    );

    change(
        &d,
        order,
        "import framework.{BelongsTo}\nimport json",
        "import framework",
    );
    change(
        &d,
        "framework.bx",
        "#[Mark]\ntype Model",
        "#[Mark]\nprivate type Model",
    );
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(
        err.contains("`framework.Model` is private to its file"),
        "{err}"
    );
    std::fs::remove_dir_all(&d).unwrap();
}

/// A mistake in the framework's own function says which type it's for.
#[test]
fn a_mistake_in_the_mark_names_the_type() {
    let d = project("inside");
    change(
        &d,
        "framework.bx",
        "Hidden(self.values().len())",
        "Hidden(self.valus().len())",
    );
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(err.contains("--> framework.bx:"), "{err}");
    assert!(
        err.contains("This is what `#[Model]` adds to `Order"),
        "{err}"
    );
    assert!(!err.contains("mark$$") && !err.contains("mark."), "{err}");

    // Private to the mark's own functions.
    change(&d, "framework.bx", "self.valus()", "self.values()");
    change(&d, "main.bx", "order.describe()", "order.hidden()");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(err.contains("`hidden` is a private method of"), "{err}");

    // A function that isn't there: those of the type are named.
    change(&d, "main.bx", "order.hidden()", "order.describe()");
    change(&d, "main.bx", "Order.find(1)", "Order.fnd(1)");
    let (_, err) = binx(&d, &["check", "main.bx"], "1");
    assert!(err.contains("find"), "{err}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_formatter_leaves_marks_as_written() {
    for f in FILES {
        let path = Path::new("tests/marks").join(f);
        let (_, err) = binx(
            Path::new("."),
            &["fmt", "--check", path.to_str().unwrap()],
            "1",
        );
        assert_eq!(err, "", "{f}");
    }
}

/// A library's mark, before any type has it: what its functions need isn't
/// unused, and its default values aren't lines that no test ran.
#[test]
fn a_mark_that_no_type_has_yet() {
    let d = std::env::temp_dir().join(format!("binx-marks-alone-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let lib = "import json

#[Mark]
type Saved {
  folder: String = \"data\"
}

extend #[Saved] {
  fn as_text(self) -> String {
    json.encode(self)
  }
}

fn hello() -> String {
  \"hello\"
}

fn usual() -> Saved {
  Saved()
}
";
    std::fs::write(d.join("saved.bx"), lib).unwrap();
    std::fs::write(
        d.join("saved_test.bx"),
        "import saved\n\nfn test_hello() {\n  assert_eq(saved.hello(), \"hello\")\n  assert_eq(saved.usual().folder, \"data\")\n}\n",
    )
    .unwrap();
    let (out, err) = binx(&d, &["check", "saved.bx"], "1");
    assert_eq!(err, "ok: saved.bx\n", "{out}");
    let (out, err) = binx(&d, &["test", "--coverage", "--min", "100"], "1");
    assert!(out.contains("Total     100.0%"), "{out}{err}");
}

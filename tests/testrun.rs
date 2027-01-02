//! `binx test` end to end: a small project with passing and failing tests,
//! a crash, an endless loop, --filter, and the errors for bad test files.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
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

#[test]
fn binx_test() {
    let root = std::env::temp_dir().join(format!("binx-testrun-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("more")).unwrap();
    fs::write(
        root.join("money.bx"),
        "fn with_taxes(amount: Decimal) -> Decimal {\n  (amount * 1.14975).round(2)\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("money_test.bx"),
        "import money

fn test_taxes_are_rounded_to_the_cent() {
  assert_eq(money.with_taxes(10.00), 11.50)
}

fn test_cheaper_with_taxes() {
  let bill = money.with_taxes(100.00)
  print(\"the bill is {bill}\")
  assert(bill < 100.00, \"taxes can't make a bill cheaper\")
}

fn test_out_of_bounds() {
  let xs = [1, 2, 3]
  print(xs[5])
}

fn test_never_ends() {
  var i = 0
  while true {
    i += 1
  }
}

fn helper() -> Int {
  42
}

fn test_uses_a_helper() {
  assert_eq(helper(), 42)
}
",
    )
    .unwrap();
    fs::write(
        root.join("more/strings_test.bx"),
        "fn test_join() {\n  assert_eq(\"Mont\" + \"real\", \"Montreal\")\n}\n",
    )
    .unwrap();
    // Not a test file: never run.
    fs::write(root.join("app.bx"), "fn main() {\n  print(1)\n}\n").unwrap();

    let o = binx(&root, &["test", "--timeout", "2"]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    for want in [
        "money_test.bx\n",
        "  ✓ taxes are rounded to the cent",
        "  ✗ cheaper with taxes\n      the bill is 114.98\n      panic: taxes can't make a bill cheaper (at money_test.bx:10)\n",
        "  ✗ out of bounds\n      panic: list index out of bounds: the index is 5, but the list has 3 items (indexes 0 to 2) (at money_test.bx:15)\n        --> money_test.bx:15:12\n",
        "  ✗ never ends\n      still running after 2 s",
        "  ✓ uses a helper",
        "more/strings_test.bx\n  ✓ join",
        "3 passed, 3 failed",
    ] {
        assert!(t.contains(want), "missing {want:?} in:\n{t}");
    }
    // Files in order, tests in source order.
    let m = t.find("money_test.bx").unwrap();
    let s = t.find("more/strings_test.bx").unwrap();
    assert!(
        m < s && t.find("taxes are").unwrap() < t.find("cheaper").unwrap(),
        "{t}"
    );

    // --filter, by test name or by file; all passing exits 0.
    let o = binx(&root, &["test", "--filter", "taxes_are"]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(0), "{t}");
    assert!(
        t.contains("✓ taxes are rounded") && t.contains("1 passed") && !t.contains("join"),
        "{t}"
    );
    let o = binx(&root, &["test", "more"]);
    let t = text(&o);
    assert!(
        o.status.success() && t.contains("✓ join") && !t.contains("money"),
        "{t}"
    );

    // --coverage: which lines of your code the tests ran; --min fails below it.
    fs::write(
        root.join("more/shapes.bx"),
        "fn area(w: Int, h: Int) -> Int {\n  if w < 0 or h < 0 {\n    panic(\"negative\")\n  }\n  w * h\n}\n\nfn kind(w: Int, h: Int) -> String {\n  if w == h {\n    \"square\"\n  } else {\n    \"rectangle\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("more/shapes_test.bx"),
        "import shapes\n\nfn test_area() {\n  assert_eq(shapes.area(3, 4), 12)\n}\n\nfn test_square() {\n  assert_eq(shapes.kind(2, 2), \"square\")\n}\n",
    )
    .unwrap();
    let o = binx(&root.join("more"), &["test", "--coverage"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("shapes.bx   66.7%  not run: 3, 12"), "{t}");
    assert!(
        !t.contains("strings_test.bx  "),
        "test files aren't counted: {t}"
    );
    let o = binx(&root.join("more"), &["test", "--min", "90"]);
    let t = text(&o);
    assert!(
        !o.status.success() && t.contains("below the minimum of 90%"),
        "{t}"
    );
    let o = binx(&root.join("more"), &["test", "--min", "60"]);
    assert!(o.status.success(), "{}", text(&o));

    // One line of 2,500 is missing: that's 99.9%, not "100.0% is below 100%".
    let long = "  n += 1\n".repeat(2_500);
    fs::create_dir_all(root.join("long")).unwrap();
    fs::write(
        root.join("long/long.bx"),
        format!("fn steps(from: Int) -> Int {{\n  var n = from\n  if n < 0 {{\n    n = 0\n  }}\n{long}  n\n}}\n"),
    )
    .unwrap();
    fs::write(
        root.join("long/long_test.bx"),
        "import long\n\nfn test_steps() {\n  assert_eq(long.steps(1), 2_501)\n}\n",
    )
    .unwrap();
    let o = binx(&root.join("long"), &["test", "--coverage", "--min", "100"]);
    let t = text(&o);
    assert!(
        !o.status.success()
            && t.contains("long.bx   99.9%  not run: 4")
            && t.contains("Coverage 99.9% is below the minimum of 100%"),
        "{t}"
    );

    // A test file can't have its own main, and tests take nothing.
    fs::write(
        root.join("more/bad_test.bx"),
        "fn test_add(a: Int) {\n  assert(a > 0)\n}\n",
    )
    .unwrap();
    let o = binx(&root, &["test", "more"]);
    let t = text(&o);
    assert!(
        !o.status.success() && t.contains("test `test_add` must take nothing and return nothing"),
        "{t}"
    );
    fs::write(
        root.join("more/bad_test.bx"),
        "fn main() {\n  print(1)\n}\n",
    )
    .unwrap();
    let o = binx(&root, &["test", "more"]);
    let t = text(&o);
    assert!(
        !o.status.success() && t.contains("a test file can't have its own `fn main()`"),
        "{t}"
    );

    // A test written `-> !` fails with the failure it returns, and nothing
    // else: no source line, since the failure was made elsewhere.
    fs::write(
        root.join("more/bad_test.bx"),
        "fn find(id: Int) -> Int! {\n  if id > 9 {\n    return NotFound(\"no order {id}\")\n  }\n  id\n}\n\nfn test_found() -> ! {\n  assert_eq(find(3), 3)\n}\n\nfn test_missing() -> ! {\n  assert_eq(find(42), 42)\n}\n",
    )
    .unwrap();
    let o = binx(&root, &["test", "more/bad_test.bx"]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("  ✓ found"), "{t}");
    assert!(
        t.contains("  ✗ missing\n      the test returned a failure: no order 42\n"),
        "{t}"
    );
    assert!(t.contains("1 passed, 1 failed"), "{t}");

    // `# test-panic: text`: passes only on a panic with that text, and
    // the panicking lines count for coverage.
    let _ = fs::remove_file(root.join("more/bad_test.bx"));
    fs::write(
        root.join("more/shapes_test.bx"),
        "import shapes

# test-panic: negative
fn test_negative_sides_stop() {
  print(shapes.area(-1, 4))
}

# test-panic: something else
fn test_wrong_message() {
  print(shapes.area(-1, 4))
}

# test-panic: negative
fn test_no_panic_at_all() {
  print(shapes.area(1, 4))
}

fn test_square() {
  assert_eq(shapes.kind(2, 2), \"square\")
}
",
    )
    .unwrap();
    let o = binx(&root.join("more"), &["test", "--coverage"]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    for want in [
        "  ✓ negative sides stop",
        "  ✗ wrong message\n      panic: negative",
        "The test is marked `// test-panic: something else`, but it stopped with another message.",
        "  ✗ no panic at all\n      the test is marked `// test-panic: negative`, but it finished without a panic",
        "3 passed, 2 failed",
        "shapes.bx   83.3%  not run: 12",
    ] {
        assert!(t.contains(want), "missing {want:?} in:\n{t}");
    }

    // No test files.
    let empty = root.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let o = binx(&empty, &["test"]);
    assert!(
        o.status.success() && text(&o).contains("no test files"),
        "{}",
        text(&o)
    );

    let _ = fs::remove_dir_all(&root);
}

/// `os.exit(0)` under a test counted as a test that passed.
#[test]
fn a_test_that_ends_the_program_has_not_passed() {
    let root = std::env::temp_dir().join(format!("binx-exit-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("shop_test.bx"),
        "import os\nimport process\n\nfn pay(code: Int) -> Int {\n  os.exit(code)\n  1\n}\n\n\
         fn test_zero() {\n  assert_eq(pay(0), 12345)\n}\n\n\
         fn test_from_another_process() {\n  let _ = (spawn leaves()).wait()\n  assert_eq(1, 2)\n}\n\n\
         fn leaves() {\n  os.exit(0)\n}\n\n\
         fn test_three() {\n  assert_eq(pay(3), 1)\n}\n\n\
         fn test_fine() {\n  assert_eq(1, 1)\n}\n",
    )
    .unwrap();
    let o = binx(&root, &["test"]);
    let said = text(&o);
    assert!(said.contains("1 passed, 3 failed"), "{said}");
    assert_eq!(
        said.matches("os.exit(0) ended this test before it was over")
            .count(),
        2,
        "{said}"
    );
    assert!(said.contains("exit status 3"), "{said}");
    assert!(!o.status.success());
    let _ = fs::remove_dir_all(&root);
}

/// The end of a `var fn` is written by the compiler (it hands back the
/// changed value): when every way out is a `return`, it is neither "code
/// that never runs" nor a line coverage counts.
#[test]
fn the_end_of_a_var_fn_is_not_your_code() {
    let root = std::env::temp_dir().join(format!("binx-varfn-end-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("binx.json"), "{\n  \"name\": \"retry\"\n}\n").unwrap();
    let module = |cond: &str| {
        format!(
            "type Tries {{\n  n: Int\n  state: String\n\n  var fn connect(self) {{\n    while {cond} {{\n      for i in 0..3 {{\n        self.n += 1\n        if self.n > 2 {{\n          self.state = \"up\"\n          return\n        }}\n      }}\n    }}\n  }}\n}}\n\nfn run() -> Int {{\n  var t = Tries(0, \"down\")\n  t.connect()\n  t.n\n}}\n"
        )
    };
    fs::write(
        root.join("retry_test.bx"),
        "import retry\n\nfn test_it() {\n  assert_eq(retry.run(), 3)\n}\n",
    )
    .unwrap();
    for cond in ["true", "self.state == \"down\""] {
        fs::write(root.join("retry.bx"), module(cond)).unwrap();
        let o = binx(&root, &["check", "retry.bx"]);
        assert!(o.status.success(), "while {cond}: {}", text(&o));
        let o = binx(&root, &["test", "--coverage", "--min", "100"]);
        assert!(o.status.success(), "while {cond}: {}", text(&o));
        assert!(
            text(&o).contains("retry.bx  100.0%"),
            "while {cond}: {}",
            text(&o)
        );
    }
    let _ = fs::remove_dir_all(&root);
}

/// A constant counts as run when a test's code asks for it, though a
/// finished program has its value in place (consts.rs).
#[test]
fn coverage_of_constants() {
    let dir = std::env::temp_dir().join(format!("binx-const-coverage-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("limits.bx"),
        "let USED = 3\n\nlet NOT_USED = 4\n\nfn over(n: Int) -> Bool {\n  n > USED\n}\n\nfn far_over(n: Int) -> Bool {\n  n > NOT_USED\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("limits_test.bx"),
        "import limits\n\nfn test_over() {\n  assert(limits.over(4))\n}\n",
    )
    .unwrap();
    let o = binx(&dir, &["test", "--coverage"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("not run: 3, 10"), "{t}");
    let _ = fs::remove_dir_all(&dir);
}

/// The function given to `map`, `filter` or `sort_with` is written into the
/// loop, so its own lines counted as not run.
#[test]
fn coverage_of_functions_given_to_a_list() {
    let dir = std::env::temp_dir().join(format!("binx-list-coverage-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("parts.bx"),
        r##"type Item {
  a: String
  n: Int = 0
}

type Box {
  name: String
  items: List[Item]
}

fn boxed(name: String, all: List[String]) -> Box {
  Box(
    name: name,
    items: all.map(fn(s) => Item(s.upper())),
  )
}

fn long_ones(all: List[String]) -> List[String] {
  all.filter(fn(s) {
    s.len() > 1
  })
}

fn sorted(all: List[Item]) -> List[Item] {
  var out = all
  out.sort_with(fn(a, b) {
    a.n < b.n
  })
  out.sort_by(fn(x) {
    x.a
  })
  out
}

fn nobody(all: List[String]) -> List[Int] {
  all.map(fn(s) {
    s.len()
  })
}
"##,
    )
    .unwrap();
    fs::write(
        dir.join("parts_test.bx"),
        r##"import parts.{Item, boxed, long_ones, sorted}

fn test_it() {
  assert_eq(boxed("b", ["x"]).items[0].a, "X")
  assert_eq(long_ones(["a", "bb"]), ["bb"])
  assert_eq(sorted([Item("b"), Item("a", 5)])[0].a, "a")
}
"##,
    )
    .unwrap();
    let o = binx(&dir, &["test", "--coverage"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    // `nobody`, which no test calls, and nothing else.
    assert!(t.contains("not run: 36..37\n"), "{t}");
    let _ = fs::remove_dir_all(&dir);
}

/// `assert_eq` shows whole values when they differ, as `dump` does.
#[test]
fn assert_eq_shows_whole_values() {
    let dir = std::env::temp_dir().join(format!("binx-assert-whole-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("whole_test.bx"),
        r##"enum Payment {
  Cash
  Card(last4: String)
}

type Line {
  item: String
  cents: Int
}

type Order {
  id: Int
  paid: Payment = Cash
  lines: List[Line] = []
  #[Sensitive]
  note: String = "private"
}

fn list() -> List[Int] {
  [1, 2, 3]
}

fn test_equal() {
  assert_eq(list(), [1, 2, 3])
  assert_eq(Order(1), Order(1))
  assert_eq({"a": 1}, {"a": 1})
  assert_eq("hé".to_bytes(), "hé".to_bytes())
}

fn test_lists() {
  assert_eq(list(), [1, 2])
}

fn test_words() {
  let words = ["latte", "a \"b\""]
  assert_eq(words, [])
}

fn test_types() {
  let o = Order(id: 7, lines: [Line("latte", 525), Line("croissant aux amandes", 725)])
  assert_eq(o, Order(id: 7, paid: Card("4242")))
}

fn test_maps() {
  assert_eq({"Laval": 1}, {"Laval": 2})
}

fn test_enums() {
  let p: Payment = Card("4242")
  assert_eq(p, Cash)
}

fn test_bytes() {
  assert_eq("ab".to_bytes(), "ac".to_bytes())
}

fn test_numbers() {
  let price = 1.50
  assert_eq(price, 2.00)
  assert_eq([price], [2.00])
}

fn test_decimals() {
  assert_eq([19.99], [20.00])
}
"##,
    )
    .unwrap();
    let t = text(&binx(&dir, &["test"]));
    for want in [
        "1 passed, 8 failed",
        "got [1, 2, 3], expected [1, 2] (at",
        r#"got ["latte", "a \"b\""], expected [] (at"#,
        r#"lines: [
          Line { item: "latte", cents: 525 },
          Line { item: "croissant aux amandes", cents: 725 },
        ],
        note: [hidden],
      }, expected Order { id: 7, paid: Card { last4: "4242" }, lines: [], note: [hidden] } (at"#,
        r#"got {"Laval": 1}, expected {"Laval": 2} (at"#,
        r#"got Card { last4: "4242" }, expected Cash (at"#,
        "got <2 bytes: 61 62>, expected <2 bytes: 61 63> (at",
        "got 1.5, expected 2.0 (at",
        "got [19.99], expected [20.0] (at",
    ] {
        assert!(t.contains(want), "{want}\nisn't in:\n{t}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A test that filled its memory without end took 30 GB of a Mac with 16,
/// which froze and restarted. (The list here ends by itself at 640 MB: when
/// the limit doesn't work, this test fails, and nothing else.)
#[test]
fn a_test_that_eats_the_memory_is_stopped() {
    let root = std::env::temp_dir().join(format!("binx-testmemory-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("eats_test.bx"),
        "fn test_eats() {
  var all: List[Int] = []
  for i in 0..80_000_000 {
    all.push(i)
  }
  for i in 0..80_000_000 {
    all[i] = all[i] + 1
  }
  assert_eq(all.len(), 80_000_000)
}

fn test_small() {
  assert_eq(1 + 1, 2)
}
",
    )
    .unwrap();
    let o = binx(&root, &["test", "--timeout", "60", "--memory", "150 MB"]);
    let said = text(&o);
    assert!(!o.status.success(), "{said}");
    assert!(
        said.contains("used more than 150 MB of memory, so it was stopped"),
        "{said}"
    );
    assert!(said.contains("help: look for a list"), "{said}");
    assert!(said.contains("1 passed, 1 failed"), "{said}");
    // It's the same with seeds, which say how to get there again.
    let o = binx(
        &root,
        &[
            "test",
            "--memory",
            "150MB",
            "--seeds",
            "2",
            "--timeout",
            "60",
        ],
    );
    let said = text(&o);
    assert!(said.contains("used more than 150 MB"), "{said}");
    assert!(said.contains("replay it exactly"), "{said}");
    // And without a limit it's a test as any other.
    let o = binx(&root, &["test", "--memory", "none", "--timeout", "60"]);
    assert!(o.status.success(), "{}", text(&o));
    let _ = fs::remove_dir_all(&root);
}

//! Values passed to a function without being counted: a caller that still
//! holds a value lends it (src/codegen.rs, `lookers`). `tests/sanitize.rs`
//! runs the same program with garbage in freed memory.

mod skip;

use skip::skip;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx(args: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
    (text(&out.stdout), text(&out.stderr))
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-borrowed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn every_way_a_call_can_take_a_value() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/borrowed");
    let (out, _) = binx(&["run", tests.join("all.bx").to_str().unwrap()]);
    let expected = std::fs::read_to_string(tests.join("all.out")).unwrap();
    assert_eq!(out, expected);
}

/// The code of the function named `name` in the assembly `asm`: from its
/// first line to the next function's.
fn code<'a>(asm: &'a str, name: &str) -> &'a str {
    // The one that only looks at its values, when there are two: `$look`.
    let start = format!("// fn {name}\n");
    let from = match asm.find(&format!("{name}$look:")) {
        Some(label) => asm[..label].rfind(&start).expect(name),
        None => asm.find(&start).expect(name),
    };
    let rest = &asm[from + 3..];
    &rest[..rest.find("// fn ").unwrap_or(rest.len())]
}

#[test]
fn what_is_only_looked_at_is_not_counted() {
    let d = dir("asm");
    let file = d.join("shop.bx");
    std::fs::write(
        &file,
        r#"type Order {
  cents: Int
  city: String

  // Too much for one calculation: a call.
  fn total(self) -> Int {
    var sum = self.cents
    if self.city.len() > 5 {
      sum += 100
    }
    sum
  }

  // One calculation: written out where it's called.
  fn double(self) -> Int {
    self.cents * 2
  }

  // The same, but asked not to be.
  @noinline
  fn triple(self) -> Int {
    self.cents * 3
  }
}

fn add_up(orders: List[Order]) -> Int {
  var sum = 0
  for o in orders {
    sum += o.total() + o.double() + o.triple()
  }
  sum
}

fn main() {
  print(add_up([Order(100, "Montreal"), Order(200, "Laval")]))
}
"#,
    )
    .unwrap();
    let exe = d.join("shop");
    let paths = [file.to_str().unwrap(), exe.to_str().unwrap()];
    binx(&["build", "--emit-asm", paths[0], "-o", paths[1]]);
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1900\n");

    let asm = std::fs::read_to_string(d.join("shop.s")).unwrap();
    assert!(asm.contains("$total$look"));
    if !asm.contains("// fn ") {
        // Intel: made from the same code, line by line, without its comments.
        skip(
            "arm-assembly",
            "only the code for ARM has comments to look for",
        );
        let _ = std::fs::remove_dir_all(&d);
        return;
    }
    let total = code(&asm, "Order$total");
    assert!(total.contains("$total$look:"), "{total}");
    assert!(!total.contains("_bx_release"), "{total}");
    // It calls nothing: no look at the stack's room, no frame.
    assert!(!total.contains("_bx_morestack"), "{total}");
    assert!(!total.contains("ldp x29"), "{total}");
    let sum = code(&asm, "add_up");
    assert!(sum.contains("$total$look\n"), "{sum}");
    assert!(sum.contains("$triple$look\n"), "{sum}");
    assert!(!sum.contains("$double"), "{sum}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Changing a value through a function, and one inside a Map or a list, takes
/// as long as the change, however big the value is. (Each of these copied all
/// of it, every time: a minute and more.)
#[test]
fn a_change_does_not_copy_the_rest() {
    let d = dir("changes");
    let file = d.join("changes.bx");
    std::fs::write(
        &file,
        r#"import time

type Order {
  id: Int
  lines: List[Int] = []
}

type Shop {
  by_city: Map[String, Map[Int, Int]] = {}

  var fn add(self, city: String, id: Int) {
    var inner = self.by_city[city] ?? {}
    inner[id] = id
    self.by_city[city] = inner
  }
}

fn added(xs: List[Int], n: Int) -> List[Int] {
  var out = xs
  out.push(n)
  out
}

fn put(m: Map[Int, Int], n: Int) -> Map[Int, Int] {
  var out = m
  out[n] = n
  out
}

fn renamed(m: Map[Int, Int], n: Int) -> Map[Int, Int] {
  var other = m
  var out: Map[Int, Int] = {}
  out = other
  out[n] = n
  out
}

fn main() {
  let n = 100_000
  let start = time.now()

  var xs: List[Int] = []
  var m: Map[Int, Int] = {}
  var again: Map[Int, Int] = {}
  for i in 0..n {
    xs = added(xs, i)
    m = put(m, i)
    again = renamed(again, i)
  }
  print("{xs.len()} {m.len()} {again.len()}")

  var groups: Map[Int, List[Int]] = {}
  var shop = Shop()
  var orders = [Order(1), Order(2)]
  for i in 0..n {
    var one = groups[7] ?? []
    one.push(i)
    groups[7] = one

    shop.add("Montreal", i)

    var o = orders[1]
    o.lines.push(i)
    orders[1] = o
  }
  let city = shop.by_city["Montreal"] ?? {}
  print("{(groups[7] ?? []).len()} {city.len()} {orders[1].lines.len()}")
  print(start.since().in_ms() < 5_000)
}
"#,
    )
    .unwrap();
    for how in ["run", "interp"] {
        let (out, _) = binx(&[how, file.to_str().unwrap()]);
        assert_eq!(
            out, "100000 100000 100000\n100000 100000 100000\ntrue\n",
            "{how}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// `names.CITIES.contains(...)` made the list again at each use, and nobody
/// let go of it. The same constant of the file itself didn't.
#[test]
fn a_constant_of_another_file_is_made_once() {
    let d = dir("constants");
    std::fs::write(
        d.join("names.bx"),
        "let CITIES = [\"Montreal\", \"Laval\"]\nlet PRICES = {\"latte\": 525, \"croissant\": 725}\n",
    )
    .unwrap();
    let file = d.join("main.bx");
    std::fs::write(
        &file,
        r#"import names.{PRICES}
import process

fn uses(i: Int) -> Int {
  var n = 0
  if names.CITIES.contains("Laval") {
    n += names.CITIES.len() + names.CITIES[i % 2].len()
  }
  for c in names.CITIES {
    n += c.len()
  }
  n + (names.PRICES["latte"] ?? 0) + PRICES.keys().len() + (PRICES["latte"] ?? 0)
}

fn main() {
  let first = uses(0)
  let before = process.memory()
  var same = 0
  for i in 0..1000 {
    if uses(i * 2) == first {
      same++
    }
  }
  // (Less than one use took.)
  print("{first} {same} {process.memory() - before < 100}")
}
"#,
    )
    .unwrap();
    let (out, _) = binx(&["run", file.to_str().unwrap()]);
    assert_eq!(out, "1075 1000 true\n");
    let _ = std::fs::remove_dir_all(&d);
}

/// Comparing two values of an enum whose cases hold nothing, or a value with
/// such a case, is comparing two numbers: no call, and nothing is counted.
#[test]
fn enums_are_compared_as_numbers() {
    let d = dir("enums");
    let file = d.join("shop.bx");
    std::fs::write(
        &file,
        r#"enum Status {
  Draft
  Paid
}

enum Payment {
  Free
  Card(last: String)
}

type Order {
  status: Status
  payment: Payment
}

@noinline
fn paid(orders: List[Order]) -> Int {
  var n = 0
  var last = Draft
  for o in orders {
    if o.status == Paid and o.status != last or o.payment == Free {
      n += 1
    }
    last = o.status
  }
  n
}

fn main() {
  print("{paid([Order(Paid, Free), Order(Paid, Card("4242"))])}")
}
"#,
    )
    .unwrap();
    let exe = d.join("shop");
    let paths = [file.to_str().unwrap(), exe.to_str().unwrap()];
    binx(&["build", "--emit-asm", paths[0], "-o", paths[1]]);
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1\n");

    let asm = std::fs::read_to_string(d.join("shop.s")).unwrap();
    assert!(!asm.contains("$list"), "a function that compares");
    // (On Intel it's made from the same code, without its comments.)
    if asm.contains("// fn ") {
        let paid = code(&asm, "paid");
        // Once, for the list: the loop holds it.
        assert_eq!(paid.matches("bl _bx_retain").count(), 1, "{paid}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The copy of a generic function is made like a function written for that
/// type: it answers in two registers, and its loop is LLVM's.
#[test]
fn a_generic_copy_is_as_quick_as_the_function_itself() {
    let d = dir("copies");
    let file = d.join("box.bx");
    std::fs::write(
        &file,
        r#"type Few[T] {
  held: List[T] = []

  fn first(self) -> T? {
    if self.held.len() == 0 {
      return none
    }
    self.held[0]
  }
}

fn count[T](xs: List[T], x: T) -> Int {
  var n = 0
  for y in xs {
    if y == x {
      n += 1
    }
  }
  n
}

fn main() {
  let few = Few([4, 9, 4])
  print("{few.first() ?? 0} {count(few.held, 4)}")
}
"#,
    )
    .unwrap();
    let exe = d.join("box");
    let paths = [file.to_str().unwrap(), exe.to_str().unwrap()];
    binx(&["build", "--emit-asm", paths[0], "-o", paths[1]]);
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "4 2\n");

    let asm = std::fs::read_to_string(d.join("box.s")).unwrap();
    let first = asm.lines().find(|l| l.contains("$first$look$bare:"));
    assert!(first.is_some(), "Few[Int].first() makes a box");
    // (Without clang there's no fast code to look at.)
    if let Ok(ir) = std::fs::read_to_string(d.join("box.ll")) {
        assert!(ir.contains("@bxl_0count$5bInt$5d"), "{ir}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

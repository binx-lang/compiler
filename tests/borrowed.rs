//! Values passed to a function without being counted: a caller that still
//! holds a value lends it (src/codegen.rs, `lookers`). `tests/sanitize.rs`
//! runs the same program with garbage in freed memory.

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
    let from = asm.find(&format!("// fn {name}\n")).expect(name);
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

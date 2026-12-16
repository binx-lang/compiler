//! `for rec in b.records(size)` end to end (src/records.rs): a mistake
//! stops with the error a copy of the record would give, at the same place,
//! in every back end; the loop really reads in place (no copies, no list);
//! unused names are still reported; coverage counts the lines that ran.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn binx(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_HOME", dir.join(".home"));
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().expect("binx runs")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn temp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("binx-records-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// (program, the first two lines of the error)
const ERRORS: &[(&str, &str)] = &[
    // A read past the end of a record of a size written in the code.
    (
        "fn main() {\n  let b = \"Montreal, QC\".to_bytes()\n  var n = 0\n  for rec in b.records(4) {\n    n += rec.byte(4)\n  }\n  print(n)\n}\n",
        "panic: byte index out of bounds: the index is 4, but there are 4 bytes (indexes 0 to 3) (at app.bx:5)\n --> app.bx:5:19",
    ),
    // A wider read, with a size that changes.
    (
        "fn main() {\n  let b = \"Montreal, QC\".to_bytes()\n  var size = 4\n  size = size + 2\n  var n = 0\n  for rec in b.records(size) {\n    n += rec.int32_be(3)\n  }\n  print(n)\n}\n",
        "panic: byte index out of bounds: reading 4 bytes from index 3, but there are 6 bytes (indexes 0 to 5) (at app.bx:7)\n --> app.bx:7:23",
    ),
    // A negative index.
    (
        "fn main() {\n  let b = \"Montreal\".to_bytes()\n  var n = 0\n  var i = 0 - 1\n  for rec in b.records(4) {\n    n += rec.byte(i)\n  }\n  print(n)\n}\n",
        "panic: byte index out of bounds: the index is -1, but there are 4 bytes (indexes 0 to 3) (at app.bx:6)\n --> app.bx:6:19",
    ),
    // Inside a function the record is passed to (it reads in place too).
    (
        "fn total(r: Bytes, at: Int) -> Int {\n  var n = 0\n  for k in 0..3 {\n    n += r.byte(at + k)\n  }\n  n\n}\n\nfn main() {\n  let b = \"Montreal, QC\".to_bytes()\n  var n = 0\n  for rec in b.records(6) {\n    n += total(rec, 4)\n  }\n  print(n)\n}\n",
        "panic: byte index out of bounds: the index is 6, but there are 6 bytes (indexes 0 to 5) (at app.bx:4)\n --> app.bx:4:17",
    ),
    // An error that isn't a read, in such a function: shown under its own name.
    (
        "fn share(r: Bytes, people: Int) -> Int {\n  r.byte(0) / people\n}\n\nfn main() {\n  let b = \"Quebec\".to_bytes()\n  var n = 0\n  for rec in b.records(3) {\n    n += share(rec, n - n)\n  }\n  print(n)\n}\n",
        "panic: division by zero (at app.bx:2)\n --> app.bx:2:3",
    ),
    // A size under 1, in a loop and not.
    (
        "fn main() {\n  let b = \"Montreal\".to_bytes()\n  let size = 0\n  var n = 0\n  for rec in b.records(size + 0) {\n    n += rec.byte(0)\n  }\n  print(n)\n}\n",
        "panic: record size must be at least 1, but it is 0 (at app.bx:5)\n --> app.bx:5:24",
    ),
    (
        "fn main() {\n  let b = \"Montreal\".to_bytes()\n  let n = 0\n  print(b.records(n).len())\n}\n",
        "panic: record size must be at least 1, but it is 0 (at app.bx:4)\n --> app.bx:4:19",
    ),
];

/// The same error, at the same place, natively (with and without LLVM)
/// and in the playground's interpreter.
#[test]
fn errors_are_those_of_a_copy() {
    let dir = temp("errors");
    for (src, want) in ERRORS {
        fs::write(dir.join("app.bx"), src).unwrap();
        let runs: [(&[&str], &[(&str, &str)]); 3] = [
            (&["run", "app.bx"], &[]),
            (&["run", "app.bx"], &[("BINX_LLVM", "0")]),
            (&["interp", "app.bx"], &[]),
        ];
        for (args, env) in runs {
            let o = binx(&dir, args, env);
            let t = text(&o);
            assert_eq!(o.status.code(), Some(101), "binx {args:?} {env:?}: {t}");
            assert!(
                t.contains(want),
                "binx {args:?} {env:?} should print\n{want}\ngot:\n{t}"
            );
            assert!(!t.contains("$r"), "an internal name shows: {t}");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The loop reads the buffer in place: no list of records, no copies, and
/// the function it passes the record to has a copy that takes it in place.
#[test]
fn loops_read_in_place() {
    let dir = temp("inplace");
    fs::write(
        dir.join("app.bx"),
        "fn code(r: Bytes) -> Int {\n  r.uint16_be(0)\n}\n\nfn main() {\n  let b = \"Montreal, QC\".to_bytes()\n  var n = 0\n  for rec in b.records(4) {\n    n += code(rec) + rec.byte(3)\n  }\n  print(n)\n}\n",
    )
    .unwrap();
    for env in [&[][..], &[("BINX_LLVM", "0")][..]] {
        let o = binx(&dir, &["build", "app.bx", "-o", "app", "--emit-asm"], env);
        assert!(o.status.success(), "{}", text(&o));
        let mut code = fs::read_to_string(dir.join("app.s")).unwrap();
        if let Ok(ir) = fs::read_to_string(dir.join("app.ll")) {
            code.push_str(&ir);
        }
        for f in ["bx_bytes_records", "bx_bytes_slice"] {
            assert!(!code.contains(f), "{env:?}: the loop calls {f}");
        }
        assert!(
            code.contains("code$r"),
            "{env:?}: no in-place copy of `code`"
        );
        let run = Command::new(dir.join("app")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stdout), "60695\n");
        let _ = fs::remove_file(dir.join("app.ll"));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The rewrite happens after checking: an unused name in the loop is
/// still reported, and a function used only through a record isn't
/// "unused".
#[test]
fn warnings_are_those_of_the_code_as_written() {
    let dir = temp("warnings");
    fs::write(
        dir.join("app.bx"),
        "fn main() {\n  let b = \"Montreal\".to_bytes()\n  var n = 0\n  for rec in b.records(4) {\n    let first = rec.byte(0)\n    n++\n  }\n  print(n)\n}\n",
    )
    .unwrap();
    let o = binx(&dir, &["check", "app.bx"], &[]);
    let t = text(&o);
    assert!(!o.status.success() && t.contains("`first`"), "{t}");
    fs::write(
        dir.join("app.bx"),
        "fn first(r: Bytes) -> Int {\n  r.byte(0)\n}\n\nfn main() {\n  let b = \"Montreal\".to_bytes()\n  var n = 0\n  for rec in b.records(4) {\n    n += first(rec)\n  }\n  print(n)\n}\n",
    )
    .unwrap();
    let o = binx(&dir, &["check", "app.bx"], &[]);
    assert!(o.status.success(), "{}", text(&o));
    let _ = fs::remove_dir_all(&dir);
}

/// Coverage counts the lines of a function that ran only as its in-place
/// copy.
#[test]
fn coverage_counts_in_place_copies() {
    let dir = temp("coverage");
    fs::write(
        dir.join("fields.bx"),
        "fn code(r: Bytes) -> Int {\n  r.uint16_be(0)\n}\n\nfn total(b: Bytes) -> Int {\n  var n = 0\n  for rec in b.records(4) {\n    n += code(rec) + rec.byte(3)\n  }\n  n\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("fields_test.bx"),
        "import fields\n\nfn test_total() {\n  let b = Bytes.from_list([0, 1, 9, 2, 0, 3, 9, 4, 7]) ?? panic(\"bytes\")\n  assert(fields.total(b) == 10, \"total\")\n}\n",
    )
    .unwrap();
    let o = binx(&dir, &["test", "--coverage"], &[]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("fields.bx  100.0%"), "{t}");
    let _ = fs::remove_dir_all(&dir);
}

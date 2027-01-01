//! Build profiles: `--profile go|rust|c|safe` and binx.json's
//! `"build": {"profile": ...}` turn off the checks that language's usual fast
//! build skips, in your own code only; `@checked` keeps a function checked.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-profiles-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// `grow` overflows; `careful` overflows too, but is `@checked`; `pick`
/// reads past the end of a list.
const PROGRAM: &str = r#"import os

fn grow(x: Int) -> Int {
  x * 4611686018427387904
}

@checked
fn careful(x: Int) -> Int {
  x * 4611686018427387904
}

fn pick(xs: List[Int], i: Int) -> Int {
  xs[i]
}

fn main() {
  let what = os.args()[0]
  if what == "grow" {
    print(grow(4))
  } else if what == "careful" {
    print(careful(4))
  } else {
    print(pick([1, 2, 3], 5))
  }
}
"#;

fn build(d: &Path, flags: &[&str]) -> String {
    let mut args = vec!["build"];
    args.extend(flags);
    args.extend(["main.bx", "-o", "app"]);
    let o = binx(d, &args);
    let (_, err) = text(&o);
    assert!(o.status.success(), "{err}");
    err
}

fn run(d: &Path, what: &str) -> (bool, String, String) {
    let o = Command::new(d.join("app")).arg(what).output().unwrap();
    let (out, err) = text(&o);
    (o.status.success(), out, err)
}

#[test]
fn each_profile_turns_off_its_checks() {
    let d = dir("each");
    fs::write(d.join("main.bx"), PROGRAM).unwrap();

    // safe (the default): every check on.
    for flags in [&[][..], &["--profile", "safe"][..]] {
        let notes = build(&d, flags);
        assert!(!notes.contains("profile"), "{notes}");
        let (ok, _, err) = run(&d, "grow");
        assert!(!ok && err.contains("integer overflow"), "{err}");
    }

    // go, rust and c: overflow wraps around in your code, as in those languages.
    for p in ["go", "rust", "c"] {
        let notes = build(&d, &["--profile", p]);
        assert!(notes.contains(&format!("profile {p} (as ")), "{notes}");
        let (ok, out, err) = run(&d, "grow");
        assert!(ok && out == "0\n", "{p}: {out}{err}");
        // @checked keeps every check, whatever the profile.
        let (ok, _, err) = run(&d, "careful");
        assert!(
            !ok && err.contains("integer overflow (at main.bx:9)"),
            "{p}: {err}"
        );
    }

    // go and rust still check indexes, as Go and Rust do.
    for p in ["go", "rust"] {
        build(&d, &["--profile", p]);
        let (ok, _, err) = run(&d, "pick");
        assert!(!ok && err.contains("index out of bounds"), "{p}: {err}");
    }

    // The settings line says what each one turns off.
    let notes = build(&d, &["--profile=rust"]);
    assert!(
        notes.contains("profile rust (as Rust's --release): no overflow checks in your code (overflow wraps around), no time slices"),
        "{notes}"
    );
    let notes = build(&d, &["--profile", "c"]);
    assert!(
        notes.contains(
            "profile c (as C's -O2): no overflow or index checks in your code, no time slices"
        ),
        "{notes}"
    );
    assert!(notes.contains("@checked on `careful`"), "{notes}");
}

#[test]
fn binx_json_sets_the_profile_and_the_flag_wins() {
    let d = dir("json");
    fs::write(d.join("main.bx"), PROGRAM).unwrap();
    fs::write(
        d.join("binx.json"),
        r#"{"name": "shop", "build": {"profile": "go"}}"#,
    )
    .unwrap();
    let notes = build(&d, &[]);
    assert!(notes.contains("profile go (as Go)"), "{notes}");
    let (ok, out, _) = run(&d, "grow");
    assert!(ok && out == "0\n");

    // --profile on the command line wins over binx.json.
    let notes = build(&d, &["--profile", "safe"]);
    assert!(!notes.contains("profile go"), "{notes}");
    let (ok, _, err) = run(&d, "grow");
    assert!(!ok && err.contains("integer overflow"), "{err}");

    // binx check shows it too.
    let (_, err) = text(&binx(&d, &["check", "main.bx"]));
    assert!(err.contains("profile go (as Go)"), "{err}");

    // --strict checks everything, whatever the profile.
    let o = binx(&d, &["build", "--strict", "main.bx", "-o", "app"]);
    let (_, err) = text(&o);
    assert!(
        err.contains("profile go (as Go): off, --strict checks everything"),
        "{err}"
    );
    let (ok, _, _) = run(&d, "grow");
    assert!(!ok);
}

#[test]
fn a_wrong_profile_says_what_to_write() {
    let d = dir("wrong");
    fs::write(d.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let (_, err) = text(&binx(&d, &["build", "--profile", "java", "main.bx"]));
    assert!(
        err.contains(
            r#"there is no profile `java`: the profiles are "safe", "go", "rust" and "c""#
        ),
        "{err}"
    );
    let (_, err) = text(&binx(&d, &["build", "main.bx", "--profile"]));
    assert!(err.contains("`--profile` needs a profile"), "{err}");

    fs::write(
        d.join("binx.json"),
        r#"{"name": "shop", "build": {"profile": "fast"}}"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "main.bx"]);
    let (_, err) = text(&o);
    assert!(!o.status.success());
    assert!(
        err.contains(
            r#""build": there is no profile "fast" (the profiles are "safe", "go", "rust" and "c")"#
        ),
        "{err}"
    );

    fs::write(
        d.join("binx.json"),
        r#"{"name": "shop", "build": {"speed": "rust"}}"#,
    )
    .unwrap();
    let (_, err) = text(&binx(&d, &["build", "main.bx"]));
    assert!(
        err.contains(r#""build" doesn't know "speed" (it has "profile""#),
        "{err}"
    );
}

#[test]
fn binx_test_compares_the_profile_with_every_check_on() {
    let d = dir("test");
    fs::write(
        d.join("hash_test.bx"),
        "fn spread(x: Int) -> Int {\n  x * 1000003\n}\n\nfn test_small() {\n  assert_eq(spread(2), 2000006)\n}\n\nfn test_wraps() {\n  assert_eq(spread(9223372036854775807), 9223372036853775805)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "--profile", "rust", "hash_test.bx"]);
    let (out, err) = text(&o);
    let all = format!("{out}{err}");
    // test_wraps passes only because overflow wraps: the run with every
    // check on stops with an overflow, so the test fails and says why.
    assert!(!o.status.success(), "{all}");
    assert!(
        all.contains(
            "each test ran twice: with every check on (--strict) and with the rust profile"
        ),
        "{all}"
    );
    assert!(all.contains("integer overflow"), "{all}");
}

/// A function given to `map` or `filter` is put into their loop: with its settings.
#[test]
fn checked_functions_stay_checked_in_a_map() {
    let d = dir("map");
    let code = r#"import os

@checked
fn price(x: Int) -> Int {
  x * 4611686018427387904
}

@checked
fn large(x: Int) -> Bool {
  x * 4611686018427387904 > 5
}

@checked
fn inside(xs: List[Int]) -> List[Int] {
  xs.map(fn(x) => x * 4611686018427387904)
}

let PRICES = [1, 2, 3]

@checked
fn known(i: Int) -> Int {
  PRICES[i]
}

fn main() {
  let xs = [4]
  match os.args()[0] {
    "map" -> print(xs.map(price)[0])
    "filter" -> print(xs.filter(large).len())
    "closure" -> print(inside(xs)[0])
    _ -> print(xs.map(known)[0])
  }
}
"#;
    fs::write(d.join("map.bx"), code).unwrap();
    let o = binx(&d, &["build", "map.bx", "--profile", "c", "-o", "map"]);
    let notes = text(&o).1;
    assert!(o.status.success(), "{notes}");
    assert!(notes.contains("@checked on `price`"), "{notes}");
    assert!(!notes.contains('$'), "names nobody wrote: {notes}");
    for (what, stops) in [
        ("map", "integer overflow"),
        ("filter", "integer overflow"),
        ("closure", "integer overflow"),
        ("index", "list index out of bounds"),
    ] {
        let o = Command::new(d.join("map")).arg(what).output().unwrap();
        let (out, err) = text(&o);
        assert!(err.contains(stops), "{what}: {out}{err}");
    }
    let _ = fs::remove_dir_all(&d);
}

/// The flags are about the program's own code: the standard library keeps its checks, which
/// is what the message says ("not checked in your code"). Nothing tested it.
#[test]
fn the_standard_library_stays_checked_in_an_unchecked_program() {
    let d = dir("std");
    let code = r#"import http
import os

fn main() {
  let most = 9_223_372_036_854_775_800 + os.args().len() + 7
  let mine = most + 1
  print("mine went on: {mine}")
  print(http.Cookie("a", "b", days: most).encode_cookie())
  print("the library went on with a wrong number")
}
"#;
    fs::write(d.join("main.bx"), code).unwrap();
    for flag in ["--unchecked", "--like-c"] {
        let o = binx(&d, &["run", flag, "main.bx"]);
        let (out, err) = text(&o);
        assert!(
            out.contains("mine went on: -9223372036854775808"),
            "{flag}: {out}{err}"
        );
        assert!(!out.contains("the library went on"), "{flag}: {out}{err}");
        assert!(
            err.contains("integer overflow (at ") && err.contains("http.bx:"),
            "{flag}: {out}{err}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// `--unchecked` and `--like-c` turn checks off in the whole program, and never looked at
/// `@checked`: a number got wrong and a list was written past its end in the very
/// functions that asked not to be. Each kind of code is made by another part of the
/// compiler. (Found by the package blake3.)
#[test]
fn checked_functions_stay_checked_in_an_unchecked_program() {
    let d = dir("flags");
    let code = r#"import os

// Only numbers: LLVM makes it.
@checked
fn total(xs: List[Int]) -> Int {
  var sum = 0
  for x in xs {
    sum += x
  }
  sum
}

@checked
fn filled(size: Int, more: Int) -> List[Int] {
  var out: List[Int] = List.filled(size, 0)
  for i in 0..size {
    out[i + more] = i
  }
  out
}

@checked
fn read(xs: List[Int], i: Int) -> Int {
  xs[i]
}

@checked
fn again(n: Int, x: Int) -> Int {
  n == 0 ? x : again(n - 1, x * 4)
}

// Texts too: BinX's own part makes it, and LLVM the loop inside.
@checked
fn told(xs: List[Int], name: String) -> String {
  var sum = 0
  for x in xs {
    sum += x
  }
  "{name}: {sum}"
}

@checked
fn letter(names: List[String], i: Int) -> String {
  "{names[i]}!"
}

@checked
fn inside(xs: List[Int], more: Int) -> List[Int] {
  xs.map(fn(x) => x + more)
}

@checked
fn first_after[T](xs: List[T], i: Int) -> T {
  xs[i + 1]
}

type Till {
  cents: Int

  @checked
  fn times(self, n: Int) -> Int {
    self.cents * n
  }
}

// Nobody asked for these.
fn wraps(x: Int) -> Int {
  x + 1
}

fn main() {
  let large = [9_223_372_036_854_775_807, 1]
  match os.args()[0] {
    "total" -> print(total(large))
    "filled" -> print(filled(4, 1).len())
    "read" -> print(read(large, 2))
    "again" -> print(again(40, 1))
    "told" -> print(told(large, "cents"))
    "letter" -> print(letter(["a"], 1))
    "inside" -> print(inside(large, 1)[0])
    "generic" -> print(first_after(large, 1))
    "method" -> print(Till(large[0]).times(2))
    _ -> print(wraps(large[0]))
  }
}
"#;
    fs::write(d.join("main.bx"), code).unwrap();
    for (flag, llvm) in [
        ("--unchecked", "1"),
        ("--unchecked", "0"),
        ("--like-c", "1"),
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .current_dir(&d)
            .env("BINX_LLVM", llvm)
            .args(["build", flag, "main.bx", "-o", "app"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o).1);
        for (what, stops) in [
            ("total", "integer overflow"),
            ("filled", "out of bounds"),
            ("read", "out of bounds"),
            ("again", "integer overflow"),
            ("told", "integer overflow"),
            ("letter", "out of bounds"),
            ("inside", "integer overflow"),
            ("generic", "out of bounds"),
            ("method", "integer overflow"),
        ] {
            let (ok, out, err) = run(&d, what);
            assert!(
                !ok && err.contains(stops),
                "{flag}, LLVM {llvm}: {what}: {out}{err}"
            );
        }
        // The flag still does what it says everywhere else.
        if flag == "--unchecked" {
            let (ok, out, err) = run(&d, "wraps");
            assert!(ok && out.trim() == "-9223372036854775808", "{out}{err}");
        }
    }
    let _ = fs::remove_dir_all(&d);
}

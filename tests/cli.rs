//! The command line itself: `binx build`, `binx fmt` and `binx check --fix`
//! in the cases the other tests don't reach, and the usage and error
//! messages for wrong arguments.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("binx runs")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn fails_with(o: &Output, code: i32, want: &str) {
    assert_eq!(o.status.code(), Some(code), "{}", err(o));
    assert!(err(o).contains(want), "expected {want:?} in:\n{}", err(o));
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn usage_errors() {
    let d = temp("usage");
    for args in [
        &[][..],
        &["nonsense"],
        &["run"],
        &["build"],
        &["build", "a.bx", "b.bx"],
        &["build", "a.bx", "-o"],
        &["check"],
    ] {
        fails_with(&binx(&d, args), 2, "binx build");
    }
    fs::write(d.join("lib.bx"), "fn helper() -> Int {\n  1\n}\n").unwrap();
    fails_with(
        &binx(&d, &["build", "lib.bx"]),
        1,
        "this program has no `main` function",
    );
    fails_with(
        &binx(&d, &["interp", "lib.bx"]),
        1,
        "this program has no `main` function",
    );
    fails_with(&binx(&d, &["run", "missing.bx"]), 1, "missing.bx");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn build_writes_a_program_and_its_assembly() {
    let d = temp("build");
    fs::write(
        d.join("app.bx"),
        "fn fib(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  fib(n - 1) + fib(n - 2)\n}\n\nfn main() {\n  print(\"Montreal \", fib(20))\n}\n",
    )
    .unwrap();
    let o = binx(
        &d,
        &[
            "build",
            "app.bx",
            "-o",
            "out/app",
            "--emit-asm",
            "--unchecked",
        ],
    );
    assert!(o.status.success(), "{}", err(&o));
    // A setting that weakens safety is always shown.
    assert!(
        err(&o).contains("note: built with --unchecked"),
        "{}",
        err(&o)
    );
    let run = Command::new(d.join("out/app")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Montreal 6765\n");
    assert!(
        fs::read_to_string(d.join("out/app.s"))
            .unwrap()
            .contains("_main")
            || cfg!(target_os = "linux")
    );
    // Without -o, the program is named after the file.
    let o = binx(&d, &["build", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        !err(&o).contains("note:"),
        "a default build prints no note: {}",
        err(&o)
    );
    assert!(d.join("app").is_file());
    let o = binx(&d, &["check", "app.bx"]);
    assert!(
        o.status.success() && err(&o).contains("ok: app.bx"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn fmt_command() {
    let d = temp("fmt");
    let messy = "fn main() {\n    let x = 1+2\n  print(x)\n}\n";
    let tidy = "fn main() {\n  let x = 1 + 2\n  print(x)\n}\n";
    fs::write(d.join("a.bx"), messy).unwrap();
    fs::write(d.join("b.bx"), messy).unwrap();
    // --check shows the diff and changes nothing.
    let o = binx(&d, &["fmt", "--check", "a.bx", "b.bx"]);
    fails_with(&o, 1, "2 files not formatted: run `binx fmt` on them");
    assert!(String::from_utf8_lossy(&o.stdout).contains("-     let x = 1+2\n+   let x = 1 + 2"));
    assert_eq!(fs::read_to_string(d.join("a.bx")).unwrap(), messy);
    let o = binx(&d, &["fmt", "--check", "a.bx"]);
    fails_with(&o, 1, "1 file not formatted: run `binx fmt` on it");
    // Without --check it rewrites the files.
    let o = binx(&d, &["fmt", "."]);
    assert!(
        o.status.success() && err(&o).contains("formatted: ./a.bx"),
        "{}",
        err(&o)
    );
    assert_eq!(fs::read_to_string(d.join("b.bx")).unwrap(), tidy);
    // Code that doesn't parse isn't touched.
    fs::write(d.join("bad.bx"), "fn main() {\n  let = 1\n}\n").unwrap();
    fails_with(&binx(&d, &["fmt", "bad.bx"]), 1, "expected a name");
    fails_with(
        &binx(&d, &["fmt", "nowhere.bx"]),
        1,
        "nowhere.bx does not exist",
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn check_fix_outcomes() {
    let d = temp("fix");
    // Nothing to fix.
    fs::write(d.join("clean.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let o = binx(&d, &["check", "--fix", "clean.bx"]);
    assert!(
        o.status.success() && err(&o).contains("nothing unused"),
        "{}",
        err(&o)
    );
    // Without --yes and no one to answer: nothing is written.
    let src = "fn make() -> Int {\n  print(\"made\")\n  1\n}\n\nfn main() {\n  let x = make()\n  print(2)\n}\n";
    fs::write(d.join("app.bx"), src).unwrap();
    fails_with(
        &binx(&d, &["check", "--fix", "app.bx"]),
        1,
        "not applied: run with --yes",
    );
    assert_eq!(fs::read_to_string(d.join("app.bx")).unwrap(), src);
    // A value with a call that must still run is renamed, not deleted.
    let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(fs::read_to_string(d.join("app.bx"))
        .unwrap()
        .contains("let _x = make()"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn dd_and_dump() {
    let d = temp("dump");
    fs::write(
        d.join("app.bx"),
        r#"type Address {
  street: String
  city: String
}

type User {
  name: String
  email: String?
  balance: Decimal
  address: Address
  tags: List[String]
}

fn main() {
  let u = User(name: "Ana \"Nana\"", email: none, balance: 1234.50, address: Address("123 Rue Sainte-Catherine", "Montreal"), tags: ["admin"])
  let ages = {"Ana": 31, "Bruno": 45}
  let maybe: Int? = 7
  print("before")
  dump(ages, maybe, 2.5, 40 + 2)
  dump(u)
  dd(u.address)
  print("never printed")
}
"#,
    )
    .unwrap();
    let want = r#"dump at app.bx:19
  ages = {"Ana": 31, "Bruno": 45}
  maybe = 7
  2.5 = 2.5
  40 + 2 = 42
dump at app.bx:20
  u = User {
    name: "Ana \"Nana\"",
    email: none,
    balance: 1234.50,
    address: Address { street: "123 Rue Sainte-Catherine", city: "Montreal" },
    tags: ["admin"],
  }
dd at app.bx:21
  u.address = Address { street: "123 Rue Sainte-Catherine", city: "Montreal" }
"#;
    // Native and the interpreter (the playground's path) print the same.
    for cmd in ["run", "interp"] {
        let o = binx(&d, &[cmd, "app.bx"]);
        assert_eq!(
            o.status.code(),
            Some(1),
            "binx {cmd}: dd stops with status 1"
        );
        assert_eq!(String::from_utf8_lossy(&o.stdout), "before\n", "binx {cmd}");
        assert_eq!(err(&o), want, "binx {cmd}");
    }
    // Allowed while checking; never in a build.
    let o = binx(&d, &["check", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    let o = binx(&d, &["build", "app.bx"]);
    fails_with(&o, 1, "`dd` is for debugging and can't be in a build");
    assert!(err(&o).contains("`dump` is for debugging"), "{}", err(&o));
    assert!(!d.join("app").exists(), "a refused build writes no program");
    let _ = fs::remove_dir_all(&d);
}

/// `--bare-metal` (experimental): same results as a normal build, the
/// note on stderr, and a clear message when a process runs out of its
/// fixed stack (built without LLVM, which would turn the recursion into a loop).
#[test]
fn bare_metal() {
    let d = temp("bare");
    fs::write(
        d.join("app.bx"),
        "fn fib(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  fib(n - 1) + fib(n - 2)\n}\n\nfn main() {\n  let marks = List.filled(10, true)\n  print(fib(25), marks.len())\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "--bare-metal", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "7502510\n");
    assert!(
        err(&o).is_empty() || !err(&o).contains("panic"),
        "{}",
        err(&o)
    );
    let o = binx(&d, &["build", "--bare-metal", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains("note: built with --bare-metal"),
        "{}",
        err(&o)
    );
    let run = Command::new(d.join("app")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7502510\n");

    fs::write(
        d.join("deep.bx"),
        "fn down(n: Int) -> Int {\n  if n == 0 {\n    return 0\n  }\n  down(n - 1) + 1\n}\n\nfn main() {\n  print(down(100_000_000))\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "--bare-metal", "deep.bx"])
        .current_dir(&d)
        .env("BINX_LLVM", "0")
        .output()
        .unwrap();
    fails_with(&o, 1, "ran out of its fixed 8 MB stack");
}

/// `binx test --unchecked` also runs every test in a default build, so a
/// test that only passes because a check is off still fails, and says why.
#[test]
fn test_compares_flagged_builds() {
    let d = temp("cmpflags");
    fs::write(
        d.join("money.bx"),
        "fn add_cents(a: Int, b: Int) -> Int {\n  a + b\n}\n",
    )
    .unwrap();
    fs::write(
        d.join("money_test.bx"),
        "import money\n\nfn test_small() {\n  assert_eq(money.add_cents(150, 250), 400)\n}\n\nfn test_huge() {\n  let total = money.add_cents(9223372036854775807, 1)\n  assert(total != 0)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "--unchecked"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("✓ small"), "{out}");
    assert!(out.contains("integer overflow"), "{out}");
    assert!(
        out.contains("It passes with --unchecked only because --unchecked turns off the check"),
        "{out}"
    );
    assert!(out.contains("each test ran twice"), "{out}");
    assert!(out.contains("1 passed, 1 failed"), "{out}");
}

/// A whole number just past Int's range is fine as a Decimal, and the error
/// for an Int says to use one.
#[test]
fn big_whole_numbers() {
    let d = temp("bignum");
    fs::write(
        d.join("ok.bx"),
        "fn main() {\n  let a: Decimal = 9223372036854775808\n  let b = -9223372036854775808\n  print(\"{a} {b}\")\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "ok.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "9223372036854775808 -9223372036854775808\n"
    );
    fs::write(
        d.join("bad.bx"),
        "fn main() {\n  let n = 9223372036854775808\n  print(n)\n}\n",
    )
    .unwrap();
    fails_with(
        &binx(&d, &["run", "bad.bx"]),
        1,
        "for bigger whole numbers use a Decimal",
    );
}

/// `--no-compare` skips the default build: the wrapped overflow passes, and
/// a warning says what wasn't checked.
#[test]
fn test_no_compare() {
    let d = temp("nocmp");
    fs::write(
        d.join("money_test.bx"),
        "fn add(a: Int, b: Int) -> Int {\n  a + b\n}\n\nfn test_huge() {\n  assert(add(9223372036854775807, 1) != 0)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "--unchecked", "--no-compare"]);
    assert!(o.status.success(), "{}", err(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        out.matches("WARNING: --no-compare: these results can be wrong")
            .count(),
        2,
        "{out}"
    );
    assert!(!out.contains("ran twice"), "{out}");
    fails_with(
        &binx(&d, &["test", "--no-compare"]),
        1,
        "--no-compare only makes sense with",
    );
}

/// On Linux a build is one self-contained file by default (no C library
/// needed where it runs); `--system-libc` uses the system's.
#[cfg(target_os = "linux")]
#[test]
fn static_by_default_on_linux() {
    let d = temp("static");
    fs::write(d.join("app.bx"), "fn main() {\n  print(\"hi\")\n}\n").unwrap();
    for (flags, want_static) in [(vec![], true), (vec!["--system-libc"], false)] {
        let mut args = vec!["build"];
        args.extend(flags);
        args.extend(["app.bx", "-o", "app"]);
        let o = binx(&d, &args);
        assert!(o.status.success(), "{}", err(&o));
        let run = Command::new(d.join("app")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stdout), "hi\n");
        // A dynamically linked ELF names its loader in a PT_INTERP header.
        let elf = fs::read(d.join("app")).unwrap();
        let has_interp = elf.windows(15).any(|w| w == b"/lib/ld-linux-a");
        assert_eq!(!has_interp, want_static, "args {args:?}");
        // A --system-libc build says which glibc it needs; a static one is silent.
        let note = err(&o).contains("this program needs glibc 2.");
        assert_eq!(note, !want_static, "args {args:?}: {}", err(&o));
    }
}

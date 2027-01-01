//! `private fn` at the top of a file: the file itself and the test files
//! next to it (`shop_test.bx`, `prices_test.bx`...) call it; any other file
//! is refused, by call, as a value or in an import list, and so is a test
//! file reaching into a package.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SHOP: &str = "// Prices with Quebec's taxes.

fn total(price: Int) -> Int {
  price + taxes(price)
}

private fn taxes(price: Int) -> Int {
  price * 14975 / 100000
}

@inline
private fn round(n: Int) -> Int {
  n
}

fn rounded(price: Int) -> Int {
  round(total(price))
}
";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-private-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("shop.bx"), SHOP).unwrap();
    d
}

fn binx(d: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(d)
        .output()
        .unwrap()
}

fn first_line(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

#[test]
fn the_file_itself_uses_them() {
    let d = dir("own");
    fs::write(
        d.join("main.bx"),
        "import shop\n\nfn main() {\n  print(shop.total(100))\n  print(shop.rounded(100))\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "main.bx"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "114\n114\n",
        "{}",
        first_line(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn other_files_are_refused() {
    let d = dir("other");
    let cases = [
        (
            "import shop\n\nfn main() {\n  print(shop.taxes(100))\n}\n",
            "error: `shop.taxes` is private to the `shop` module",
        ),
        (
            "import shop\n\nfn apply(f: fn(Int) -> Int) -> Int {\n  f(1)\n}\n\nfn main() {\n  print(apply(shop.taxes))\n}\n",
            "error: `shop.taxes` is private to the `shop` module",
        ),
        (
            "import shop.{taxes}\n\nfn main() {\n  print(taxes(100))\n}\n",
            "error: `taxes` is private to the `shop` module",
        ),
        (
            "import shop as s\n\nfn main() {\n  print(s.round(1))\n}\n",
            "error: `s.round` is private to the `shop` module",
        ),
    ];
    for (src, want) in cases {
        fs::write(d.join("main.bx"), src).unwrap();
        let o = binx(&d, &["check", "main.bx"]);
        assert_eq!(first_line(&o), want, "for:\n{src}");
    }
    // Only `_test.bx` files get the exception: `tests.bx` isn't one.
    fs::write(
        d.join("tests.bx"),
        "import shop\n\nfn main() {\n  print(shop.taxes(100))\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["check", "tests.bx"]);
    assert_eq!(
        first_line(&o),
        "error: `shop.taxes` is private to the `shop` module"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn its_test_file_tests_them() {
    let d = dir("test");
    fs::write(
        d.join("shop_test.bx"),
        "import shop.{taxes}\n\nfn test_taxes() {\n  assert_eq(shop.taxes(100), 14)\n  assert_eq(taxes(1000), 149)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "shop_test.bx"]);
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn any_test_file_next_to_it_tests_them() {
    let d = dir("split");
    fs::write(
        d.join("prices_test.bx"),
        "import shop\n\nfn test_taxes() {\n  assert_eq(shop.taxes(100), 14)\n  assert_eq(shop.round(3), 3)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "prices_test.bx"]);
    assert!(o.status.success(), "{}", first_line(&o));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_test_file_never_reaches_into_a_package() {
    let d = dir("pkg");
    let pkg = d.join("shop");
    fs::create_dir_all(&pkg).unwrap();
    fs::rename(d.join("shop.bx"), pkg.join("shop.bx")).unwrap();
    fs::write(pkg.join("binx.json"), "{\n  \"name\": \"shop\"\n}\n").unwrap();
    let app = d.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("binx.json"),
        "{\n  \"name\": \"app\",\n  \"dependencies\": {\n    \"shop\": \"../shop\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        app.join("app_test.bx"),
        "import shop\n\nfn test_total() {\n  assert_eq(shop.total(100), 114)\n  assert_eq(shop.taxes(100), 14)\n}\n",
    )
    .unwrap();
    let o = binx(&app, &["test", "app_test.bx"]);
    assert_eq!(
        first_line(&o),
        "error: `shop.taxes` is private to the `shop` module"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn private_goes_on_functions_and_types() {
    let d = dir("only");
    for (src, want) in [
        (
            "private let MAX = 5\n",
            "error: `private` goes before `fn`, `type`, `enum` or `interface`, but this is `let`",
        ),
        (
            "@inline\ntype T {\n  n: Int\n}\n",
            "error: a setting like `@inline` goes right before a function, but this is `type`",
        ),
        (
            "@inline\nprivate type T {\n  n: Int\n}\n",
            "error: a setting like `@inline` goes right before a function, but this is `type`",
        ),
    ] {
        fs::write(d.join("lib.bx"), src).unwrap();
        let o = binx(&d, &["check", "lib.bx"]);
        assert_eq!(first_line(&o), want, "for:\n{src}");
    }
    let _ = fs::remove_dir_all(&d);
}

/// `private type` and `private enum`: named only by their own file and its
/// tests, whatever way the name is used.
#[test]
fn private_types_stay_in_their_file() {
    let d = dir("types");
    fs::write(
        d.join("shop.bx"),
        "private type Draft {\n  n: Int = 0\n}\n\nprivate enum Step {\n  Start\n  Stop(n: Int)\n}\n\nfn total() -> Int {\n  match Stop(2) {\n    Start -> Draft().n\n    Stop(n) -> n\n  }\n}\n\nfn step() -> Step {\n  Start\n}\n",
    )
    .unwrap();
    for (line, name) in [
        ("let x = shop.Draft(n: 1)", "shop.Draft"),
        ("let x: List[shop.Draft] = []", "shop.Draft"),
        ("let x = shop.Start", "shop.Start"),
        ("let x = shop.Stop(1)", "shop.Stop"),
        ("let x: shop.Step? = none", "shop.Step"),
    ] {
        fs::write(
            d.join("main.bx"),
            format!("import shop\n\nfn main() {{\n  {line}\n  dump(x)\n}}\n"),
        )
        .unwrap();
        let o = binx(&d, &["check", "main.bx"]);
        let want = format!("error: `{name}` is private to the `shop` module");
        assert_eq!(first_line(&o), want, "for: {line}");
    }
    // In a `match` too.
    fs::write(
        d.join("main.bx"),
        "import shop\n\nfn main() {\n  match shop.step() {\n    Start -> print(1)\n    _ -> print(2)\n  }\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["check", "main.bx"]);
    assert_eq!(
        first_line(&o),
        "error: `Start` is private to the `shop` module"
    );
    fs::write(
        d.join("shop_test.bx"),
        "import shop\n\nfn test_draft() {\n  assert_eq(shop.Draft(n: 3).n, 3)\n  assert_eq(shop.total(), 2)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["test", "shop_test.bx"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let _ = fs::remove_dir_all(&d);
}

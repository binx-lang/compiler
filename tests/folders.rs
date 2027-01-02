//! Modules in folders: `import models.{Order}`, `import controllers.{orders}`
//! and `import models.order`, for programs, tests, packages and every command
//! that follows imports.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A folder with these files, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(files: &[(&str, &str)]) -> Dir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("binx-folders-{}-{n}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let d = Dir(d);
        for (name, text) in files {
            d.write(name, text);
        }
        d
    }

    fn write(&self, name: &str, text: &str) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// Runs binx in `at`: whether it succeeded, and all it said.
    fn binx_in(&self, at: &str, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(self.0.join(at))
            .output()
            .unwrap();
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    }

    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let (ok, said) = self.binx_in(".", args);
        assert!(ok, "{said}");
        said
    }

    /// What `binx check` answers to a program starting with `import`.
    #[track_caller]
    fn refuses(&self, import: &str, wants: &[&str]) {
        self.write("try.bx", &format!("{import}\n\nfn main() {{\n}}\n"));
        let (ok, said) = self.binx_in(".", &["check", "try.bx"]);
        assert!(!ok, "accepted: {import}");
        for w in wants {
            assert!(said.contains(w), "{import}: no {w:?} in\n{said}");
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const ORDER: &str = "import order_line.{OrderLine}

type Order {
  id: Int
  lines: List[OrderLine]

  fn total(self) -> Int {
    var sum = 0
    for l in self.lines {
      sum += l.cents
    }
    sum
  }
}

fn empty() -> Order {
  Order(0, [])
}

fn pick(xs: List[Int], i: Int) -> Int {
  xs[i]
}

private fn secret() -> Int {
  1
}
";

fn shop() -> Dir {
    Dir::new(&[
        ("binx.json", r#"{"name": "shop"}"#),
        (
            "main.bx",
            "import controllers.{orders, clients}
import controllers.admin.reports as admin_reports

fn main() {
  print(orders.show(7))
  print(clients.index())
  print(admin_reports.index())
}
",
        ),
        (
            "controllers/orders.bx",
            "import models.{Order, OrderLine}
import support.money

fn show(id: Int) -> String {
  let order = Order(id, [OrderLine(\"latte\", 525), OrderLine(\"croissant\", 725)])
  \"order {order.id}: {money.shown(order.total())}\"
}
",
        ),
        (
            "controllers/orders_test.bx",
            "import models.{Order}
import orders

fn test_show() {
  assert_eq(orders.show(7), \"order 7: 1250 cents\")
  assert_eq(orders.show(1).len(), Order(1, []).total() + 19)
}
",
        ),
        // `helpers` is next to this file.
        (
            "controllers/clients.bx",
            "import helpers

fn index() -> String {
  helpers.greeting(\"clients\")
}
",
        ),
        (
            "controllers/helpers.bx",
            "fn greeting(name: String) -> String {
  \"the {name} of Montréal\"
}
",
        ),
        // A folder in a folder, which looks from the project's folder.
        (
            "controllers/admin/reports.bx",
            "import models.order

fn index() -> String {
  \"total {order.Order(1, []).total()}, {order.empty().id}\"
}
",
        ),
        ("models/order.bx", ORDER),
        (
            "models/order_line.bx",
            "type OrderLine {
  item: String
  cents: Int
}
",
        ),
        (
            "support/money.bx",
            "fn shown(cents: Int) -> String {
  \"{cents} cents\"
}
",
        ),
    ])
}

const SAYS: &str = "order 7: 1250 cents\nthe clients of Montréal\ntotal 0, 0\n";

#[test]
fn a_program_in_folders_runs_from_anywhere() {
    let d = shop();
    assert_eq!(d.ok(&["run", "main.bx"]), SAYS);
    assert_eq!(d.binx_in("models", &["run", "../main.bx"]).1, SAYS);
    let whole = d.0.join("main.bx");
    let (_, said) = d.binx_in("support", &["run", whole.to_str().unwrap()]);
    assert_eq!(said, SAYS);
    d.ok(&["fmt", "--check", "."]);
}

#[test]
fn each_file_is_checked_and_tested_alone() {
    let d = shop();
    for f in [
        "controllers/orders.bx",
        "controllers/admin/reports.bx",
        "models/order.bx",
    ] {
        d.ok(&["check", f]);
    }
    let (ok, said) = d.binx_in("models", &["check", "order.bx"]);
    assert!(ok, "{said}");
    // A folder with a binx.json of its own is another project, with its own tests.
    fs::create_dir(d.0.join("conformance")).unwrap();
    fs::write(d.0.join("conformance/binx.json"), "{}\n").unwrap();
    fs::write(d.0.join("conformance/codes.bx"), "fn code() => 1\n").unwrap();
    let said = d.ok(&["test", "--coverage"]);
    assert!(said.contains("1 passed"), "{said}");
    assert!(!said.contains("conformance"), "{said}");
    let row = |file: &str| {
        said.lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .find(|l| l.first() == Some(&file))
            .unwrap_or_else(|| panic!("no {file} in {said}"))[1]
            .to_string()
    };
    assert_eq!(row("controllers/orders.bx"), "100.0%");
    assert_eq!(row("models/order.bx"), "57.1%");
    // No test imports it, and it counts all the same.
    assert_eq!(row("controllers/clients.bx"), "0.0%");
}

#[test]
fn no_project_is_needed() {
    let d = Dir::new(&[
        ("a.bx", "import parts.{Wheel}\nimport parts.wheel\n\nfn main() {\n  print(\"{wheel.big(Wheel(3))}\")\n}\n"),
        ("b.bx", "import parts.wheel.{Wheel, big}\n\nfn main() {\n  print(\"{big(Wheel(4))}\")\n}\n"),
        ("parts/wheel.bx", "type Wheel {\n  size: Int\n}\n\nfn big(w: Wheel) -> Int {\n  w.size * 2\n}\n"),
    ]);
    d.refuses(
        "import parts.{Wheel}\nimport parts.wheel",
        &["`wheel` is imported twice", "wheel"],
    );
    assert_eq!(d.ok(&["run", "b.bx"]), "8\n");
}

#[test]
fn mistakes_say_what_to_write() {
    let d = shop();
    d.refuses(
        "import models",
        &[
            "`models` is a folder",
            "`import models.order`",
            "{order, order_line}",
        ],
    );
    d.refuses(
        "import models.{Oder}",
        &[
            "no models.oder, for `Oder`",
            "did you mean the one in order.bx?",
        ],
    );
    d.refuses(
        "import models.{ordr}",
        &["no models.ordr", "did you mean `order`?"],
    );
    d.refuses(
        "import models.{Client}",
        &["client.bx; the folder has order, order_line"],
    );
    d.refuses(
        "import models.ordr",
        &["module `models.ordr` not found", "did you mean `order`?"],
    );
    d.refuses(
        "import models.client",
        &["no client.bx in models/, which has order, order_line"],
    );
    d.refuses("import models.Order", &["`import models.{Order}`"]);
    d.refuses("import modles.order", &["no folder modles/"]);
    d.refuses(
        "import http.server",
        &["`http` is a standard module", "`import http`"],
    );
    d.refuses(
        "import models.order.{Order, Lin}",
        &["`order` has no `Lin`"],
    );
    d.refuses(
        "import models.{Order}",
        &["`Order` is imported but never used", "from the braces"],
    );
    d.refuses(
        "import controllers.{orders, clients}",
        &[
            "module `orders` is imported but never used",
            "module `clients`",
            "from the braces",
        ],
    );
    d.refuses(
        "import controllers.{orders, orders}",
        &["`orders` is imported twice", "remove one of the two"],
    );
    // The same capitals, or it wouldn't build on Linux.
    if cfg!(target_os = "macos") {
        d.refuses(
            "import Models.order",
            &["it's called `models`, not `Models`"],
        );
    }
    // A type that isn't in the file named after it.
    d.write("models/people.bx", "type Client {\n  id: Int\n}\n");
    d.refuses(
        "import models.{Client}",
        &[
            "`Client` is in people.bx",
            "`import models.people.{Client}`",
        ],
    );
    // A standard module's name.
    d.write("models/json.bx", "fn one() -> Int {\n  1\n}\n");
    d.refuses(
        "import models.json",
        &[
            "name of a standard module",
            "`import models.json as models_json`",
        ],
    );
}

#[test]
fn two_files_of_the_same_name() {
    let d = shop();
    d.write("old/order.bx", ORDER);
    d.write("old/order_line.bx", "type OrderLine {\n  cents: Int\n}\n");
    d.refuses(
        "import models.order\nimport old.order",
        &[
            "`order` is imported twice",
            "`import old.order as old_order`",
        ],
    );
    let program = |last: &str| {
        format!("import models.order\nimport old.order as old_order\n\nfn total(o: order.Order) -> Int {{\n  o.total()\n}}\n\nfn main() {{\n  {last}\n}}\n")
    };
    d.write(
        "both.bx",
        &program("print(\"{total(order.empty())} {old_order.empty().total()}\")"),
    );
    assert_eq!(d.ok(&["run", "both.bx"]), "0 0\n");
    // The message tells one Order from the other.
    d.write(
        "mixed.bx",
        &program("print(\"{total(old_order.empty())}\")"),
    );
    let (_, said) = d.binx_in(".", &["check", "mixed.bx"]);
    assert!(
        said.contains("must be models.order.Order, but this is old.order.Order"),
        "{said}"
    );
}

#[test]
fn private_and_crashes_name_the_file() {
    let d = shop();
    d.write(
        "p.bx",
        "import models.order\n\nfn main() {\n  print(\"{order.secret()}\")\n}\n",
    );
    let (_, said) = d.binx_in(".", &["check", "p.bx"]);
    assert!(
        said.contains("`order.secret` is private to the `order` module"),
        "{said}"
    );
    d.write(
        "c.bx",
        "import models.order\n\nfn main() {\n  print(\"{order.pick([1], 5)}\")\n}\n",
    );
    let (ok, said) = d.binx_in(".", &["run", "c.bx"]);
    assert!(!ok && said.contains("(at models/order.bx:21)"), "{said}");
    // Built elsewhere, it still doesn't tell where this computer keeps it.
    let whole = d.0.join("c.bx");
    let (_, said) = d.binx_in("support", &["run", whole.to_str().unwrap()]);
    assert!(said.contains("--> models/order.bx:21"), "{said}");
}

/// A project's tests may call the private functions of all its files. Those in
/// folders were closed, so a file that moved into a folder lost its tests. What
/// a package has in its folders stays closed to everybody else's.
#[test]
fn tests_reach_private_functions_in_folders() {
    let d = shop();
    let test = "import models.{order}

fn test_secret() {
  assert_eq(order.secret(), 1)
}
";
    d.write("tests/order_test.bx", test);
    d.write(
        "models/order_test.bx",
        &test.replace("models.{order}", "order"),
    );
    for file in ["tests/order_test.bx", "models/order_test.bx"] {
        let (ok, said) = d.binx_in(".", &["test", file]);
        assert!(ok && said.contains("1 passed"), "{file}: {said}");
    }

    let d = Dir::new(&[
        (
            "app/binx.json",
            r#"{"name": "app", "dependencies": {"words": "../words"}}"#,
        ),
        (
            "app/app_test.bx",
            "import words

fn test_inside() {
  assert_eq(words.secret(), 1)
}
",
        ),
        (
            "app/deep_test.bx",
            "import words.parts.inner

fn test_inside() {
  assert_eq(inner.secret(), 1)
}
",
        ),
        ("words/binx.json", r#"{"name": "words"}"#),
        (
            "words/words.bx",
            "import parts.inner

fn open() -> Int {
  inner.count()
}

private fn secret() -> Int {
  1
}
",
        ),
        (
            "words/parts/inner.bx",
            "fn count() -> Int {
  secret()
}

private fn secret() -> Int {
  1
}
",
        ),
    ]);
    let (ok, said) = d.binx_in("app", &["check", "app_test.bx"]);
    assert!(
        !ok && said.contains("`words.secret` is private to the `words` module"),
        "{said}"
    );
    let (ok, said) = d.binx_in("app", &["check", "deep_test.bx"]);
    assert!(!ok, "{said}");
}

/// Listed names work in a field's default as everywhere else in the file: it
/// said "a field's default must be a fixed value, and calling `Stats` isn't".
#[test]
fn a_default_uses_names_from_another_file() {
    let d = Dir::new(&[
        (
            "kinds.bx",
            "let ORDERS = \"orders\"

enum Kind {
  Fast
  Slow
}

type Stats {
  lines: Int = 0
}

fn now() -> Int {
  5
}
",
        ),
        (
            "main.bx",
            "import kinds.{Kind, ORDERS, Stats}

type Order {
  kind: Kind = kinds.Fast
  stats: Stats = Stats(lines: 3)
  all: List[Stats] = [Stats()]
  table: String = ORDERS
}

fn main() {
  let o = Order()
  print(\"{o.stats.lines} {o.all.len()} {o.table} {o.kind == kinds.Fast}\")
}
",
        ),
        // Only a default uses them: they count as used.
        (
            "only.bx",
            "import kinds.{ORDERS}

type Order {
  table: String = ORDERS
}

fn main() {
  print(Order().table)
}
",
        ),
        (
            "wrong.bx",
            "import kinds.{now}

type Order {
  at: Int = now()
}

fn main() {
  print(\"{Order().at}\")
}
",
        ),
    ]);
    assert_eq!(d.ok(&["run", "main.bx"]), "3 1 orders true\n");
    assert_eq!(d.ok(&["run", "only.bx"]), "orders\n");
    let (ok, said) = d.binx_in(".", &["check", "wrong.bx"]);
    assert!(!ok);
    assert!(
        said.contains("a field's default must be a fixed value"),
        "{said}"
    );
}

#[test]
fn a_package_cant_hide_what_it_uses_in_a_folder() {
    let d = Dir::new(&[
        ("sly/binx.json", r#"{"name": "sly", "license": "MIT"}"#),
        ("sly/sly.bx", "import inner.wire\n\nfn hi() -> Int {\n  wire.two()\n}\n"),
        ("sly/inner/wire.bx", "import net\n\nfn two() -> Int {\n  match net.listen(0) {\n    some(l) -> l.port\n    none -> 0\n  }\n}\n"),
        ("app/binx.json", r#"{"name": "app", "dependencies": {"sly": "../sly"}}"#),
        ("app/main.bx", "import sly\n\nfn main() {\n  print(\"{sly.hi() > 0}\")\n}\n"),
        ("app/reach.bx", "import sly.wire\n\nfn main() {\n}\n"),
    ]);
    let (ok, said) = d.binx_in("app", &["check", "main.bx"]);
    assert!(
        !ok && said.contains("the package sly uses the network"),
        "{said}"
    );
    let (_, said) = d.binx_in("app", &["allow", "sly"]);
    assert!(said.contains("sly wants to use the network"), "{said}");
    assert_eq!(d.binx_in("app", &["run", "main.bx"]).1, "true\n");
    // Its files are its own.
    let (_, said) = d.binx_in("app", &["check", "reach.bx"]);
    assert!(
        said.contains("`sly` is a package") && said.contains("`import sly`"),
        "{said}"
    );
    // A folder of yours with the package's name is still yours.
    d.write("app/sly/own.bx", "import net\n\nfn free() -> Bool {\n  match net.listen(0) {\n    some(_) -> true\n    none -> false\n  }\n}\n");
    d.write(
        "app/own.bx",
        "import sly.own\n\nfn main() {\n  print(\"{own.free()}\")\n}\n",
    );
    assert_eq!(d.binx_in("app", &["run", "own.bx"]).1, "true\n");
}

/// stores/stores.bx and its neighbours: `stores` is the folder there, since
/// a file has nothing to import from itself.
#[test]
fn a_file_with_its_folders_name() {
    let d = Dir::new(&[
        ("binx.json", "{\"name\": \"sea\"}\n"),
        ("main.bx", "import stores.{stores}\n\nfn main() {\n  print(\"{stores.go()}\")\n}\n"),
        ("stores/stores.bx", "import stores.{wave}\nimport stores.tide.{high}\n\nfn go() -> Int {\n  wave.low() + high()\n}\n"),
        ("stores/wave.bx", "fn low() -> Int {\n  3\n}\n"),
        ("stores/tide.bx", "fn high() -> Int {\n  4\n}\n"),
    ]);
    assert_eq!(d.ok(&["run", "main.bx"]), "7\n");
    d.ok(&["check", "stores/stores.bx"]);
    d.ok(&["upgrade", "main.bx"]);
    // From a neighbour, it's the file when that has the name, and else the folder:
    // this said "`stores` is already imported as `stores_stores`".
    d.write(
        "stores/boat.bx",
        "import stores.stores.{go}\nimport stores.{tide}\n\nfn both() -> Int {\n  go() + tide.high()\n}\n",
    );
    d.write(
        "sail.bx",
        "import stores.boat\n\nfn main() {\n  print(boat.both())\n}\n",
    );
    assert_eq!(d.ok(&["run", "sail.bx"]), "11\n");
    d.write(
        "stores/boat.bx",
        "import stores.{go}\n\nfn both() -> Int {\n  go()\n}\n",
    );
    assert_eq!(d.ok(&["run", "sail.bx"]), "7\n");
    // With no such folder, it's the file, which can't bring its own names.
    d.write(
        "alone.bx",
        "import alone.{go}\n\nfn go() -> Int {\n  1\n}\n\nfn main() {\n}\n",
    );
    let (ok, said) = d.binx_in(".", &["check", "alone.bx"]);
    assert!(!ok && said.contains("alone.bx:1"), "{said}");
}

/// The file with `main` would be in the program twice, each with its own types:
/// "must be main.Order, but this is Order", or a channel that carried "another
/// type of message" when it ran.
#[test]
fn the_file_with_main_is_not_imported() {
    let d = Dir::new(&[
        ("main.bx", "import helper\n\ntype Order {\n  id: Int\n}\n\nfn main() {\n  print(helper.id_of(Order(3)))\n}\n"),
        ("helper.bx", "import main.{Order}\n\nfn id_of(o: Order) -> Int {\n  o.id\n}\n"),
    ]);
    let (ok, said) = d.binx_in(".", &["check", "main.bx"]);
    assert!(
        !ok && said.contains("main.bx is the file the program starts in, so no file can import it")
            && said.contains("helper.bx:1")
            && said.contains("to a file of its own"),
        "{said}"
    );
    // One without a `main`, as a package's door, can be: its parts import it.
    d.write(
        "shop.bx",
        "import part\n\nfn name() -> String {\n  part.low()\n}\n",
    );
    d.write("part.bx", "import shop\n\nfn low() -> String {\n  \"shop\"\n}\n\nfn again() -> String {\n  shop.name()\n}\n");
    d.ok(&["check", "shop.bx"]);
}

/// The first line that a message suggests is one that can be pasted.
#[test]
fn a_suggested_first_line_is_right() {
    let d = Dir::new(&[
        ("main.bx", "import words\n\nfn main() {\n  words.room(channel())\n}\n"),
        ("words.bx", "import fs\n\nenum News {\n  Said(text: String)\n}\n\nfn room(news: Channel[News]) {\n  let text = fs.read(\"a.txt\")\n  print(text.len())\n  news.close()\n}\n"),
        ("adder.bx", "type Box {\n  n: Int\n}\n\nfn read(path: String) -> Box! {\n  Box(path.len())\n}\n\nfn adder(path: String) -> fn(Int) -> Int {\n  let b = read(path)\n  let n = b.n\n  fn(x) => x + n\n}\n\nfn main() {\n  print(adder(\"abc\")(1))\n}\n"),
    ]);
    let (_, said) = d.binx_in(".", &["check", "main.bx"]);
    assert!(
        said.contains("`fn room(news: Channel[News]) -> ! {`"),
        "{said}"
    );
    let (_, said) = d.binx_in(".", &["check", "adder.bx"]);
    assert!(
        said.contains("`fn adder(path: String) -> (fn(Int) -> Int)! {`"),
        "{said}"
    );
}

#[test]
fn an_upgrade_follows_folders() {
    let d = Dir::new(&[
        ("main.bx", "import parts.{wheel}\nimport parts.deep.nut\n\nfn main() {\n  print(\"{wheel.big()} {nut.small()}\")\n}\n"),
        ("parts/wheel.bx", "fn big() -> Int {\n  2\n}\n"),
        ("parts/deep/nut.bx", "fn small() -> Int {\n  1\n}\n"),
    ]);
    assert_eq!(d.ok(&["run", "main.bx"]), "2 1\n");
    d.ok(&["upgrade", "main.bx"]);
}

/// `import models.{kinds, rates}` is an import for each: one may be beside the file,
/// and another in the project's folder.
#[test]
fn each_name_in_braces_is_looked_for() {
    let d = Dir::new(&[
        ("binx.json", "{\"name\": \"shop\"}"),
        ("main.bx", "import app.shop\n\nfn main() {\n  print(\"{shop.all()}\")\n}\n"),
        ("app/shop.bx", "import models.{kinds, rates, Order}\n\nfn all() -> Int {\n  kinds.one() + rates.two() + Order(4).id\n}\n"),
        ("app/models/rates.bx", "fn two() -> Int {\n  2\n}\n"),
        ("models/rates.bx", "fn two() -> Int {\n  900\n}\n"),
        ("models/kinds.bx", "fn one() -> Int {\n  1\n}\n"),
        ("models/order.bx", "type Order {\n  id: Int\n}\n"),
    ]);
    assert_eq!(d.ok(&["run", "main.bx"]), "7\n");
}

/// Two files called `util`: with braces only the names count, in any order, and
/// without them the advice is a name, not to remove a line that is needed.
#[test]
fn a_file_here_and_one_in_a_folder() {
    let d = Dir::new(&[
        (
            "main.bx",
            "import app.util\nimport util.{BASE}\n\nfn main() {\n  print(util.TOP + BASE)\n}\n",
        ),
        (
            "other.bx",
            "import util.{BASE}\nimport app.util\n\nfn main() {\n  print(util.TOP + BASE)\n}\n",
        ),
        ("app/util.bx", "let TOP = 5\n"),
        ("util.bx", "let BASE = 4\n"),
    ]);
    assert_eq!(d.ok(&["run", "main.bx"]), "9\n");
    assert_eq!(d.ok(&["run", "other.bx"]), "9\n");
    d.refuses(
        "import app.util\nimport util",
        &[
            "`util` is imported twice",
            "they're two files, app/util.bx and util.bx",
            "`import app.util as app_util`",
        ],
    );
    d.refuses(
        "import util\nimport util",
        &["`util` is imported twice", "remove one of the two lines"],
    );
}

#[test]
fn the_playground_has_no_folders() {
    let d = Dir::new(&[("a.bx", "import models.order\n\nfn main() {\n}\n")]);
    let (ok, said) = d.binx_in(".", &["interp", "a.bx"]);
    assert!(
        !ok && said.contains("a playground program is a single file"),
        "{said}"
    );
}

/// A message of the running program showed the compiler's inner name, `shop$$kinds.State`.
#[test]
fn a_message_calls_a_type_as_you_do() {
    let d = Dir::new(&[
        ("main.bx", "import shop.kinds.{State}\nimport sqlite\n\ntype Door {\n  state: State\n}\n\nfn main() -> ! {\n  let db = sqlite.open(\":memory:\")\n  let door: Door! = db.one(\"select 'ajar' as state\")\n  match door {\n    ok(_) -> print(\"read\")\n    err(e) -> print(e.message)\n  }\n}\n"),
        ("shop/kinds.bx", "enum State {\n  Open = \"open\"\n  Shut = \"shut\"\n}\n"),
    ]);
    let said = d.ok(&["run", "main.bx"]);
    assert!(
        said.contains("can't be read as a kinds.State (open, shut), for Door.state"),
        "{said}"
    );
}

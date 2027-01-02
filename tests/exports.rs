//! `export parts.message.{Message}`: a file offers names of its project's
//! other files as its own (src/exports.rs). And a type over several files:
//! what the files that its own imports add with `extend` is a part of it.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new(files: &[(&str, &str)]) -> Dir {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let nth = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("binx-exports-{}-{nth}", std::process::id());
        let d = Dir(std::env::temp_dir().join(name));
        for (path, text) in files {
            d.write(path, text);
        }
        d
    }

    fn write(&self, path: &str, text: &str) {
        let to = self.0.join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, text).unwrap();
    }

    /// Runs binx in a folder: whether it went well, and all it printed.
    fn binx(&self, folder: &str, llvm: &str, args: &[&str]) -> (bool, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(self.0.join(folder))
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&o.stdout).into_owned();
        (
            o.status.success(),
            said + &String::from_utf8_lossy(&o.stderr),
        )
    }

    fn check(&self, file: &str) -> (bool, String) {
        self.binx(".", "1", &["check", file])
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The package `letter`, whose types are in inner files, and a project that
/// uses it.
const LETTER: &[(&str, &str)] = &[
    (
        "letter/binx.json",
        r##"{"name": "letter"}
"##,
    ),
    (
        "letter/letter.bx",
        r##"// The door of the package.
export parts.{Message}
export parts.state.{State, LIMIT, Page, Sender, sent_when, Model}

fn hello(to: String) -> Message {
  Message(to, "Hello").signed("Letter")
}

fn status(m: Message) -> State {
  if m.to == "" { state.Draft } else { state.Sent(3) }
}
"##,
    ),
    (
        "letter/letter_test.bx",
        r##"import letter.{Message}

fn test_all() {
  assert_eq(letter.hello("Ana").text(), "[Hello -- Letter -- ]")
  assert_eq(Message.parse("x").to, "someone")
}
"##,
    ),
    (
        "letter/parts/message.bx",
        r##"import message_text
import state.{Sender}

type Message implements Sender {
  to: String
  body: String = ""

  fn signed(self, who: String) -> Message {
    var m = self
    m.body = self.body + self.dash() + who
    m
  }

  private fn dash(self) -> String {
    " -- "
  }

  fn send(self) -> String {
    "to {self.to}: {self.text()}"
  }

  fn empty() -> Message {
    Message("")
  }
}
"##,
    ),
    (
        "letter/parts/message_text.bx",
        r##"import message.{Message}

extend Message {
  // The whole text.
  fn text(self) -> String {
    self.lined(self.body + self.dash())
  }

  private fn lined(self, s: String) -> String {
    "[" + s + "]"
  }

  fn parse(text: String) -> Message {
    Message("someone", text)
  }
}
"##,
    ),
    (
        "letter/parts/state.bx",
        r##"let LIMIT = 50

enum State {
  Draft
  Sent(times: Int)
}

type Page[T] {
  items: List[T]

  fn count(self) -> Int {
    self.items.len()
  }
}

interface Sender {
  fn send(self) -> String
}

#[Mark]
type Model {
  table: String = "x"
}

extend #[Model] {
  fn place(self) -> String {
    Self.table
  }
}

fn sent_when(n: Int) -> State {
  Sent(n)
}
"##,
    ),
    (
        "app/binx.json",
        r##"{"name": "app", "dependencies": {"letter": "../letter"}}
"##,
    ),
    (
        "app/main.bx",
        r##"import letter

type Order {
  id: Int
  note: letter.Message = letter.Message("nobody")
}

#[letter.Model(table: "clients")]
type Client {
  id: Int
}

let BEST = letter.LIMIT * 2

fn say(s: letter.State) -> String {
  match s {
    Draft -> "draft"
    Sent(n) -> "sent {n}"
  }
}

fn pass(x: letter.Sender) -> String {
  x.send()
}

extend letter.Message {
  fn loud(self) -> String {
    self.text().upper()
  }
}

fn main() {
  let m = letter.hello("Ana")
  print(m.text())
  print(m.loud())
  print(say(letter.status(m)))
  print(say(letter.Sent(9)))
  print(say(letter.sent_when(4)))
  let when = letter.sent_when
  print(say(when(5)))
  print("{BEST} {letter.LIMIT}")
  let page: letter.Page[letter.Message] = letter.Page([m, letter.Message.empty()])
  print("{page.count()} {Order(1).note.to} {Client(3).place()}")
  print(pass(m))
  print(letter.Message.parse("hi").text())
  let make = fn(to: String) => letter.Message(to)
  print(make("Laval").to)
  let letter = letter.hello("shadow")
  print(letter.to + letter.text())
}
"##,
    ),
];

/// Everything a package can offer from an inner file, used in every way.
#[test]
fn a_package_offers_what_its_inner_files_declare() {
    let d = Dir::new(LETTER);
    let want = "[Hello -- Letter -- ]
[HELLO -- LETTER -- ]
sent 3
sent 9
sent 4
sent 5
100 50
2 nobody clients
to Ana: [Hello -- Letter -- ]
[hi -- ]
Laval
shadow[Hello -- Letter -- ]
";
    for llvm in ["0", "1"] {
        let (ok, said) = d.binx("app", llvm, &["run", "main.bx"]);
        assert!(ok && said.contains(want), "BINX_LLVM={llvm}: {said}");
    }
    // Inside the package too, and each of its files alone.
    let (ok, said) = d.binx("letter", "1", &["test"]);
    assert!(ok && said.contains("1 passed"), "{said}");
    for file in ["letter.bx", "parts/message.bx", "parts/message_text.bx"] {
        let (ok, said) = d.binx("letter", "1", &["check", file]);
        assert!(ok, "{file}: {said}");
    }
}

/// Messages name a type as people reach it, not by the file it's in.
#[test]
fn messages_use_the_exported_name() {
    let d = Dir::new(LETTER);
    d.write(
        "app/bad.bx",
        "import letter\n\nfn main() {\n  let n: Int = letter.hello(\"Ana\")\n  print(\"{n}\")\n}\n",
    );
    let (ok, said) = d.binx("app", "1", &["check", "bad.bx"]);
    assert!(
        !ok && said.contains("must be Int, but this is letter.Message"),
        "{said}"
    );
    // A part's private functions are the type's.
    d.write(
        "app/bad.bx",
        "import letter\n\nfn main() {\n  print(letter.hello(\"Ana\").lined(\"x\"))\n}\n",
    );
    let (ok, said) = d.binx("app", "1", &["check", "bad.bx"]);
    assert!(
        !ok && said.contains("`lined` is a private method of `Message`"),
        "{said}"
    );
    // What isn't exported stays inside.
    d.write(
        "app/bad.bx",
        "import letter.{Hidden}\n\nfn main() {\n  print(\"{Hidden(1).n}\")\n}\n",
    );
    let (ok, said) = d.binx("app", "1", &["check", "bad.bx"]);
    assert!(!ok && said.contains("`letter` has no `Hidden`"), "{said}");
}

/// A guessed name: the file that has it, or the functions, never a type
/// that only looks like it.
#[test]
fn a_guessed_function_gets_a_useful_answer() {
    let d = Dir::new(&[
        ("app/pace.bx", "fn per_minute(n: Int) -> Int {\n  n\n}\n"),
        (
            "app/store.bx",
            "type Memo {\n  n: Int\n}\n\nfn new(n: Int) -> Memo {\n  Memo(n)\n}\n",
        ),
    ]);
    let main = |call: &str| {
        format!("import pace\nimport store\n\nfn main() {{\n  print(pace.per_minute(store.new(1).n))\n  {call}\n}}\n")
    };
    for (call, answer) in [
        (
            "print(store.per_minute(5))",
            "`pace` has it: `pace.per_minute`",
        ),
        ("print(store.memory().n)", "`store` offers new, Memo"),
        ("print(store.memo(1).n)", "did you mean `Memo`?"),
        ("print(store.neww(1).n)", "did you mean `new`?"),
    ] {
        d.write("app/main.bx", &main(call));
        let (ok, said) = d.binx("app", "1", &["check", "main.bx"]);
        assert!(!ok && said.contains(answer), "{call}: {said}");
    }
}

const X: &str = "\nfn x() -> Int {\n  1\n}\n";

/// A project with two inner files, and `door.bx`, which offers them.
fn door() -> Dir {
    Dir::new(&[
        ("binx.json", r#"{"name": "shop"}"#),
        (
            "parts/a.bx",
            "type A {
  n: Int
}

private type Hidden {
  n: Int
}

enum Kind {
  Big
  Small
}

fn make() -> A {
  A(1)
}

private fn step() -> Int {
  1
}
",
        ),
        ("parts/b.bx", "type A {\n  s: String\n}\n"),
        (
            "main.bx",
            "import door\n\nfn main() {\n  print(\"{door.x()}\")\n}\n",
        ),
    ])
}

#[test]
fn mistakes_say_what_to_do() {
    let d = door();
    for (written, wrong, help) in [
        (
            "export parts.a",
            "`export` says which names it offers",
            "export parts.a.{",
        ),
        (
            "export parts.{a}",
            "`export` says which names it offers",
            "export parts.a.{",
        ),
        (
            "export parts.a.{Nothing}",
            "`a` has no `Nothing`",
            "can be listed",
        ),
        (
            "export parts.a.{A}\nexport parts.b.{A}",
            "`A` is exported from both `a` and `b`",
            "export one of the two",
        ),
        (
            "export parts.a.{Hidden}",
            "`Hidden` is private to the `a` module",
            "remove `private`",
        ),
        (
            "export parts.a.{step}",
            "`step` is private to the `a` module",
            "remove `private`",
        ),
        (
            "export json.{encode}",
            "`json` is a module of BinX, so its names can't be exported",
            "use `import json`",
        ),
        (
            "import parts.a\nexport parts.a.{make}",
            "`a` is brought twice",
            "one line is enough",
        ),
        (
            "export parts.a as b",
            "an `export` gives no new name",
            "export parts.a.{",
        ),
        (
            "export parts.a.{make}\n\nfn make() -> Int {\n  2\n}",
            "`make` is both exported from `a` and a function of this file",
            "rename one of the two",
        ),
        (
            "export parts.a.{Kind}\n\nenum Size {\n  Big\n  Tiny\n}",
            "`Kind` has a case `Big`, and this file offers something else with that name",
            "rename one of the two",
        ),
    ] {
        d.write("door.bx", &format!("{written}\n{X}"));
        let (ok, said) = d.check("main.bx");
        assert!(
            !ok && said.contains(wrong) && said.contains(help),
            "{written}: {said}"
        );
    }
    // Names nobody uses here are for others.
    d.write("door.bx", &format!("export parts.a.{{A, Kind, make}}\n{X}"));
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");
    // Two lines for one file: each group of names under its own heading.
    d.write(
        "door.bx",
        &format!("export parts.a.{{A, Kind}}\n// The steps.\nexport parts.a.{{make}}\n{X}"),
    );
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");
    d.write(
        "door.bx",
        &format!("export parts.a.{{A, Kind, make}}\nexport parts.a.{{make}}\n{X}"),
    );
    let (ok, said) = d.check("main.bx");
    assert!(
        !ok && said.contains("`make` is listed twice")
            && said.contains("remove one of them: `export parts.a.{make}`"),
        "{said}"
    );
    // `export` is a word only there.
    d.write("door.bx", &format!("let export = 5\n{X}"));
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");
}

/// A wrong name of a package pointed to docs/stdlib.md, which is about
/// BinX's own modules, and a type's private fields were listed.
#[test]
fn a_wrong_name_lists_what_the_package_offers() {
    let d = Dir::new(&[
        ("parcel/binx.json", r#"{"name": "parcel"}"#),
        (
            "parcel/parcel.bx",
            "export parts.{Weight}\n\nlet MOST = 30\n\ntype Parcel {\n  city: String\n  private grams: Int = 0\n\n  fn heavy(self) -> Bool {\n    self.grams > MOST\n  }\n}\n\nfn wrap(city: String) -> Parcel {\n  Parcel(city)\n}\n\nfn first_of[T](all: List[T]) -> T? {\n  all.first()\n}\n\nprivate fn step() -> Int {\n  1\n}\n",
        ),
        (
            "parcel/parts/weight.bx",
            "type Weight {\n  grams: Int\n}\n\nfn inside() -> Int {\n  1\n}\n",
        ),
        (
            "app/binx.json",
            r#"{"name": "app", "dependencies": {"parcel": "../parcel"}}"#,
        ),
    ]);
    let all = "`parcel` offers first_of, wrap, MOST, Parcel, Weight\n";
    for (line, help) in [
        ("let p = parcel.send(1)", all),
        ("let p = parcel.send", all),
        (
            "let p: parcel.Letter = 1",
            "`parcel` offers Parcel, Weight\n",
        ),
        ("let p = parcel.warp(\"Laval\")", "did you mean `wrap`?"),
        ("let p = parcel.warp", "did you mean `parcel.wrap`?"),
        ("let p: parcel.Parcl = 1", "did you mean `parcel.Parcel`?"),
        (
            "parcel.wrap(\"Laval\").open()",
            "parcel.Parcel's methods: heavy; its fields: city\n",
        ),
    ] {
        let text = format!("import parcel\n\nfn main() {{\n  {line}\n}}\n");
        d.write("app/app.bx", &text);
        let (ok, said) = d.binx("app", "1", &["check", "app.bx"]);
        assert!(!ok && said.contains(help), "{line}: {said}");
    }
}

/// The code BinX writes itself (sorting, comparing lists, an enum's texts) had
/// variables called `j`, `at` and `text`: a file that imported such a name, or
/// had a constant of it, was refused for a variable nobody could see.
#[test]
fn names_of_yours_never_meet_those_of_the_compiler() {
    let d = Dir::new(&[
        ("binx.json", r#"{"name": "clash"}"#),
        (
            "names.bx",
            r#"fn j(t: String) -> String { t + "!" }
fn n(t: String) -> String { t + "!" }
fn call(t: String) -> String { t + "!" }
fn xs(t: String) -> String { t + "!" }
fn v(t: String) -> String { t + "!" }
fn text(t: String) -> String { t + "!" }
fn value(t: String) -> String { t + "!" }
"#,
        ),
        (
            "shop.bx",
            r#"import names.{text, value}

enum Status {
  Paid = "paid"
  Open = "open"
}

type Line {
  city: String
  at: Int
}

fn less(a: Int, b: Int) -> Bool {
  a < b
}

fn sorted(all: List[Line]) -> List[Line] {
  var out = all
  out.sort_with(fn(a, b) => less(a.at, b.at))
  out
}

fn by_city(all: List[Line]) -> List[Line] {
  var out = all
  out.sort_with(fn(a, b) => a.city < b.city)
  out.sort_by(fn(l) => l.at / 10)
  out
}

fn status(from: String) -> Status! {
  Status.from(from)
}

fn both() -> String {
  text("a") + value("b")
}
"#,
        ),
        (
            "main.bx",
            r#"import names.{j, n, call, xs, v}
import shop

let a = 1
let b = 2
let i = 3
let at = 4
let start = 5
let out = 6

fn main() -> ! {
  let all = [shop.Line("Laval", 12), shop.Line("Gatineau", 7), shop.Line("Laval", 3)]
  for l in shop.sorted(all) {
    print("{l.city} {l.at}")
  }
  for l in shop.by_city(all) {
    print("{l.city} {l.at}")
  }
  var many: List[shop.Line] = []
  for k in 0..20 {
    many.push(shop.Line("Longueuil", k * 7 % 20))
  }
  var last = -1
  for l in shop.sorted(many) {
    if l.at < last {
      print("not sorted")
    }
    last = l.at
  }
  print("{all == shop.sorted(all)} {all.contains(shop.Line("Laval", 3))} {all.find(shop.Line("Laval", 3)) ?? -1}")
  print("{shop.status("paid")} {shop.Status.all().len()} {shop.both()}")
  print(j("j") + n("n") + call("c") + xs("x") + v("v") + "{a + b + i + at + start + out}")
}
"#,
        ),
    ]);
    for llvm in ["1", "0"] {
        let (ok, said) = d.binx("", llvm, &["run", "main.bx"]);
        assert!(ok, "{said}");
        assert_eq!(
            said,
            "Laval 3\nGatineau 7\nLaval 12\nGatineau 7\nLaval 3\nLaval 12\nfalse true 2\npaid 2 a!b!\nj!n!c!x!v!21\n"
        );
    }
}

/// The hint offered `import node.{Literal}`, and that is refused: a case comes
/// with its enum.
#[test]
fn a_case_without_its_file_shows_how_to_write_it() {
    let d = Dir::new(&[
        ("binx.json", r#"{"name": "app"}"#),
        (
            "node.bx",
            "enum Node {\n  Literal(n: Int)\n  Call(name: String)\n}\n\nfn made() -> Int {\n  1\n}\n",
        ),
    ]);
    for (text, help) in [
        (
            "fn main() {\n  dump(Literal(5))\n}\n",
            "it's in `node`: write `node.Literal(...)`\n",
        ),
        (
            "let FIRST = Literal(5)\n\nfn main() {\n  dump(FIRST)\n}\n",
            "it's in `node`: write `node.Literal(...)`\n",
        ),
        // A function can come by its name.
        (
            "fn main() {\n  dump(made())\n}\n",
            "write `node.made(...)`, or import it by its name: `import node.{made}`",
        ),
    ] {
        d.write("app.bx", &format!("import node\n\n{text}"));
        let (ok, said) = d.binx("", "1", &["check", "app.bx"]);
        assert!(!ok && said.contains(help), "{text}: {said}");
    }
}

/// `files` takes a rule of `glob`: whoever used it had to add `glob` too, just
/// to write the type's name.
#[test]
fn names_of_another_package() {
    let d = Dir::new(&[
        ("glob/binx.json", r#"{"name": "glob"}"#),
        (
            "glob/glob.bx",
            "enum Case {\n  Exact\n  Any\n}\n\ntype Matching {\n  depth: Int = 5\n  letters: Case = Exact\n\n  fn twice(self) -> Int {\n    self.depth * 2\n  }\n}\n\nfn deep(n: Int) -> Matching {\n  Matching(n)\n}\n\nprivate fn inside() -> Int {\n  1\n}\n",
        ),
        (
            "files/binx.json",
            r#"{"name": "files", "dependencies": {"glob": "../glob"}}"#,
        ),
        (
            "files/files.bx",
            "export glob.{Matching, Case, deep}\n\nfn find(m: Matching) -> String {\n  match m.letters {\n    Exact -> \"exact {m.twice()}\"\n    Any -> \"any {m.twice()}\"\n  }\n}\n",
        ),
        // Only `files`.
        (
            "one/binx.json",
            r#"{"name": "one", "dependencies": {"files": "../files"}}"#,
        ),
        (
            "one/one.bx",
            "import files\n\nfn main() {\n  print(files.find(files.Matching(depth: 7, letters: files.Any)))\n  print(files.find(files.deep(3)))\n}\n",
        ),
        (
            "one/wrong.bx",
            "import files\n\nfn main() {\n  print(files.find(\"*.bx\"))\n}\n",
        ),
        // Both: it's one type.
        (
            "both/binx.json",
            r#"{"name": "both", "dependencies": {"files": "../files", "glob": "../glob"}}"#,
        ),
        (
            "both/both.bx",
            "import files\nimport glob\n\nfn main() {\n  let m: glob.Matching = files.deep(4)\n  print(files.find(m), files.find(glob.Matching(letters: glob.Any)))\n}\n",
        ),
        ("files/hidden.bx", "export glob.{inside}\n\nfn main() {\n}\n"),
    ]);
    for llvm in ["0", "1"] {
        let said = d.binx("one", llvm, &["run", "one.bx"]);
        assert_eq!(said, (true, "any 14\nexact 6\n".to_string()));
        let said = d.binx("both", llvm, &["run", "both.bx"]);
        assert_eq!(said, (true, "exact 8any 10\n".to_string()));
    }
    let (ok, said) = d.binx("one", "1", &["check", "wrong.bx"]);
    assert!(!ok && said.contains("must be files.Matching"), "{said}");
    let (ok, said) = d.binx("files", "1", &["check", "hidden.bx"]);
    assert!(!ok && said.contains("private"), "{said}");
}

#[test]
fn an_export_of_an_export() {
    let d = door();
    d.write("ring.bx", "export parts.a.{A, Kind, make}\n");
    d.write("door.bx", "export ring.{A, Kind, make}\n");
    d.write(
        "main.bx",
        "import door.{A, Kind, make}

fn kind(a: A) -> Kind {
  if a.n > 0 { door.Big } else { door.Small }
}

fn main() {
  match kind(make()) {
    Big -> print(\"big\")
    Small -> print(\"small\")
  }
}
",
    );
    let (ok, said) = d.binx(".", "1", &["run", "main.bx"]);
    assert!(ok && said.contains("big"), "{said}");
    // Two files that point at each other, and nobody declares it.
    d.write("ring.bx", "export door.{A}\n");
    d.write("door.bx", "export ring.{A}\n");
    let (ok, said) = d.check("main.bx");
    assert!(
        !ok && said.contains("`ring` has no `A`") || said.contains("`door` has no `A`"),
        "{said}"
    );
}

/// A type's own file imports the files with the rest of it, so two of them
/// can't add the same name: every call would be unclear.
#[test]
fn a_type_over_several_files() {
    let part = |name: &str| {
        format!("import order.{{Order}}\n\nextend Order {{\n  fn {name}(self) -> Int {{\n    self.n * 2\n  }}\n}}\n")
    };
    let d = Dir::new(&[
        ("binx.json", r#"{"name": "shop"}"#),
        (
            "order.bx",
            "import order_text\nimport order_sums\n\ntype Order {\n  n: Int\n}\n",
        ),
        ("order_text.bx", &part("twice")),
        ("order_sums.bx", &part("twice")),
        (
            "main.bx",
            "import order\n\nfn main() {\n  print(\"{order.Order(4).twice()}\")\n}\n",
        ),
    ]);
    let (ok, said) = d.check("main.bx");
    assert!(
        !ok && said.contains("`Order` has a method named `twice` already")
            && said.contains("both files are parts of the type"),
        "{said}"
    );
    d.write("order_sums.bx", &part("sum"));
    let (ok, said) = d.binx(".", "1", &["run", "main.bx"]);
    assert!(ok && said.contains("8"), "{said}");
    // A file that the type's own doesn't import adds only for whoever
    // imports it, as before.
    d.write(
        "order.bx",
        "import order_text\n\ntype Order {\n  n: Int\n}\n",
    );
    d.write(
        "main.bx",
        "import order\nimport order_sums\n\nfn main() {\n  print(\"{order.Order(4).sum()}\")\n}\n",
    );
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");
    d.write(
        "main.bx",
        "import order\n\nfn main() {\n  print(\"{order.Order(4).sum()}\")\n}\n",
    );
    let (ok, said) = d.check("main.bx");
    assert!(!ok && said.contains("no method `sum`"), "{said}");
}

/// The formatter keeps the line, and an older edition's words are read in it.
#[test]
fn the_formatter_and_the_upgrade_know_the_line() {
    let d = door();
    d.write("door.bx", &format!("export   parts.a.{{A,make}}\n{X}"));
    let (ok, said) = d.binx(".", "1", &["fmt", "door.bx"]);
    assert!(ok, "{said}");
    let text = fs::read_to_string(d.0.join("door.bx")).unwrap();
    assert!(text.starts_with("export parts.a.{A, make}\n"), "{text}");
    let (ok, said) = d.binx(".", "1", &["upgrade"]);
    assert!(ok, "{said}");
}

/// `providers/mailgun.bx` offers `mailgun(...)`: with parentheses it's the
/// function, before a dot the file. In the door, in another inner file and
/// for the people who import the package.
#[test]
fn a_function_may_have_its_files_name() {
    let d = Dir::new(&[
        ("post/binx.json", r#"{"name": "post"}"#),
        (
            "post/post.bx",
            "export providers.mailgun.{Kind, Mailer, mailgun}\n\n\
             fn both() -> Int { mailgun(1).n + mailgun.LIMIT + mailgun.mailgun(2).n }\n\n\
             fn slow() -> Mailer { mailgun.Mailer(9, kind: mailgun.Slow) }\n",
        ),
        (
            "post/providers/mailgun.bx",
            "import providers.other.{twice}\n\nlet LIMIT = 10\n\n\
             enum Kind {\n  Fast = \"fast\"\n  Slow = \"slow\"\n}\n\n\
             type Mailer {\n  n: Int\n  kind: Kind = Fast\n}\n\n\
             fn mailgun(n: Int) -> Mailer { Mailer(twice(n)) }\n",
        ),
        (
            "post/providers/other.bx",
            "import providers.mailgun.{Mailer, mailgun}\n\n\
             fn twice(n: Int) -> Int { n * 2 }\n\n\
             fn made(ns: List[Int], how: fn(Int) -> Mailer) -> Int {\n  var sum = 0\n  \
             for n in ns {\n    sum += how(n).n\n  }\n  sum\n}\n\n\
             fn all() -> Int { made([1, 2], mailgun) + mailgun.LIMIT + mailgun(3).n }\n",
        ),
        (
            "post/tests/post_test.bx",
            "import post\nimport providers.{other}\n\n\
             fn test_all() {\n  assert_eq(other.all(), 22)\n  assert_eq(post.both(), 16)\n}\n",
        ),
        (
            "shop/binx.json",
            r#"{"name": "shop", "dependencies": {"post": "../post"}}"#,
        ),
        (
            "shop/shop.bx",
            "import post.{mailgun}\n\nfn main() {\n  \
             print(\"{mailgun(4).n} {post.both()} {post.slow().kind} {post.mailgun(5).kind == post.Fast}\")\n}\n",
        ),
    ]);
    for llvm in ["1", "0"] {
        let (ok, said) = d.binx("shop", llvm, &["run", "shop.bx"]);
        assert!(ok && said.contains("8 16 slow true"), "{said}");
    }
    let (ok, said) = d.binx("post", "1", &["test", "tests"]);
    assert!(ok && said.contains("1 passed"), "{said}");

    // A value isn't called, so `prices.` could be either: still refused.
    d.write(
        "post/providers/prices.bx",
        "let prices = {\"latte\": 525}\n",
    );
    d.write(
        "post/wrong.bx",
        "import providers.prices.{prices}\n\nfn main() { print(\"{prices.len()}\") }\n",
    );
    let (ok, said) = d.binx("post", "1", &["check", "wrong.bx"]);
    let want = "`prices` is the name of a module imported here";
    assert!(!ok && said.contains(want), "{said}");
}

/// `import kit.{Quotes}` and then only `kit.Double`: that uses `Quotes`,
/// and it's what the compiler says to write.
#[test]
fn a_case_uses_the_enum_that_was_listed() {
    let d = Dir::new(&[
        (
            "kit.bx",
            "enum Quotes {\n  Single\n  Double\n}\n\nenum Size {\n  Big(n: Int)\n  Small\n}\n\n\
             fn quoted(q: Quotes, s: Size) -> Int {\n  \
             if q == Double and s == Small { 1 } else { 0 }\n}\n",
        ),
        (
            "main.bx",
            "import kit.{Quotes, Size, quoted}\n\nfn main() {\n  \
             print(\"{quoted(kit.Double, kit.Small)} {quoted(kit.Single, kit.Big(3))}\")\n}\n",
        ),
    ]);
    let (ok, said) = d.binx(".", "1", &["run", "main.bx"]);
    assert!(ok && said.contains("1 0"), "{said}");
    d.write(
        "main.bx",
        "import kit.{Quotes, Size, quoted}\n\nfn main() {\n  \
         print(\"{quoted(kit.Double, kit.Small)}\")\n}\n",
    );
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");
    d.write(
        "main.bx",
        "import kit.{Quotes, Size}\n\nfn main() {\n  let _ = kit.Double\n}\n",
    );
    let (ok, said) = d.check("main.bx");
    assert!(
        !ok && said.contains("`Size` is imported but never used"),
        "{said}"
    );
    assert!(!said.contains("`Quotes` is imported"), "{said}");
}

/// Only the names in braces are wanted, so two files may have one name, a
/// file may be called like a standard module, or like a function that comes
/// from another file. (Each was refused.)
#[test]
fn names_in_braces_dont_need_the_files_name() {
    let d = Dir::new(&[
        ("x/settings.bx", "fn one() -> Int { 1 }\n"),
        ("y/settings.bx", "fn two() -> Int { 2 }\n\ntype Two {\n  n: Int = 20\n}\n"),
        ("x/websocket.bx", "fn frame() -> Int { 4 }\n"),
        ("x/dialing.bx", "fn connect() -> Int { 8 }\n"),
        ("x/connect.bx", "fn names() -> Int { 16 }\n"),
        (
            "kit.bx",
            "export x.dialing.{connect}\nexport x.connect.{names}\n",
        ),
        (
            "main.bx",
            "import kit\nimport x.connect.{names}\nimport x.dialing.{connect}\nimport x.settings.{one}\n\
             import x.websocket.{frame}\nimport y.settings.{Two, two}\n\nfn main() {\n  \
             let t: Two = Two()\n  \
             print(\"{one() + two() + frame() + connect() + names()} {kit.connect() + kit.names()} {t.n}\")\n}\n",
        ),
    ]);
    for llvm in ["1", "0"] {
        let (ok, said) = d.binx(".", llvm, &["run", "main.bx"]);
        assert!(ok && said.contains("31 24 20"), "{said}");
    }

    // With its name, it has to say which.
    let which = |imports: &str, call: &str| {
        d.write(
            "which.bx",
            &format!("{imports}\nfn main() {{\n  print(\"{{{call}}}\")\n}}\n"),
        );
        d.check("which.bx")
    };
    let both = "import x.settings.{one}\nimport y.settings.{two}\n";
    let (ok, said) = which(both, "one() + two() + settings.one()");
    assert!(
        !ok && said.contains("`settings` could mean more than one thing here"),
        "{said}"
    );
    assert!(said.contains("two files here have that name"), "{said}");
    assert!(said.contains("`import x.settings as x_settings`"), "{said}");
    // As it says.
    let named = "import x.settings as x_settings\nimport y.settings.{two}\n";
    let (ok, said) = which(named, "two() + x_settings.one()");
    assert!(ok, "{said}");
    // Without braces the name is all there is, so it counts.
    let (ok, said) = which("import x.settings\nimport y.settings\n", "settings.one()");
    assert!(
        !ok && said.contains("`settings` is imported twice"),
        "{said}"
    );
    let (ok, said) = which(
        "import x.settings\nimport y.settings.{two}\n",
        "settings.one() + two()",
    );
    assert!(ok, "{said}");
    let (ok, said) = which(
        "import x.websocket.{frame}\n",
        "frame() + websocket.frame()",
    );
    assert!(
        !ok && said.contains("also the name of something else"),
        "{said}"
    );
}

/// `replies.Nil`, where `replies` is a variable as well as a file.
#[test]
fn a_variable_called_like_a_file() {
    let d = Dir::new(&[
        (
            "replies.bx",
            "enum Reply {\n  Nil\n  Text(s: String)\n}\n\nfn none_yet() -> Reply { Nil }\n",
        ),
        (
            "main.bx",
            "import replies.{Reply}\n\nfn main() {\n  var replies: List[Reply] = []\n  \
             replies.push(replies.Nil)\n}\n",
        ),
        (
            "call.bx",
            "import replies.{Reply}\n\nfn main() {\n  var replies: List[Reply] = []\n  \
             replies.push(replies.none_yet())\n}\n",
        ),
    ]);
    for file in ["main.bx", "call.bx"] {
        let (ok, said) = d.check(file);
        let want = "`replies` is the variable here, not the file: give the variable another name";
        assert!(!ok && said.contains(want), "{said}");
    }
}

/// A program with a generic function is read twice, and says it once.
#[test]
fn a_name_that_nobody_uses_is_said_once() {
    let d = Dir::new(&[
        (
            "inner.bx",
            "type A {\n  x: Int = 0\n}\n\ntype B {\n  x: Int = 0\n}\n",
        ),
        (
            "door.bx",
            "export inner.{A, B}\n\nfn same[T](x: T) -> T { x }\n",
        ),
        (
            "main.bx",
            "import door.{A, B}\n\nfn main() {\n  print(\"{B().x}\")\n}\n",
        ),
    ]);
    let (ok, said) = d.check("main.bx");
    let times = said.matches("`A` is imported but never used").count();
    assert!(!ok && times == 1, "{said}");
    assert!(!said.contains("`B`"), "{said}");
}

/// A mark from a package's door was used only as `#[Schema]`, and the
/// import that brought it was called unused.
#[test]
fn a_mark_from_the_door_counts_as_used() {
    let d = Dir::new(&[
        (
            "inner/marks.bx",
            "#[Mark]\ntype Schema {\n  text: String = \"\"\n}\n\nextend #[Schema] {\n  \
             fn hello() -> String {\n    Self.text\n  }\n}\n",
        ),
        ("kit.bx", "export inner.marks.{Schema}\n"),
        (
            "main.bx",
            "import kit.{Schema}\n\n#[Schema(text: \"hi\")]\ntype Order {\n  id: Int\n}\n\n\
             fn main() {\n  print(Order.hello())\n}\n",
        ),
        (
            "unused.bx",
            "import kit.{Schema}\n\ntype Order {\n  id: Int\n}\n\n\
             fn main() {\n  print(Order(1).id)\n}\n",
        ),
    ]);
    let (ok, said) = d.check("main.bx");
    assert!(ok, "{said}");

    let (ok, said) = d.check("unused.bx");
    assert!(!ok && said.contains("is imported but never used"), "{said}");
}

/// `dump` said `letter$parts$$message.Message` of a package's type, where
/// people write `letter.Message`. The types that a package keeps to itself,
/// lists of them, and a failing `assert_eq` too.
#[test]
fn a_value_is_shown_with_the_names_people_write() {
    let d = Dir::new(&[
        ("letter/binx.json", r#"{"name": "letter"}"#),
        (
            "letter/letter.bx",
            "export parts.message.{Message}\n\nfn hello() -> Message {\n  Message(\"Ana\")\n}\n",
        ),
        (
            "letter/parts/message.bx",
            "type Stamp {\n  cents: Int\n}\n\ntype Message {\n  to: String\n  stamps: List[Stamp] = [Stamp(5)]\n}\n",
        ),
        (
            "app/binx.json",
            r#"{"name": "app", "dependencies": {"letter": "../letter"}}"#,
        ),
        ("app/models/order.bx", "type Order {\n  id: Int\n}\n"),
        (
            "app/main.bx",
            "import letter\nimport models.{Order}\n\nfn main() {\n  dump(letter.hello())\n  dump([Order(5)])\n}\n",
        ),
        (
            "app/main_test.bx",
            "import letter\n\nfn test_it() {\n  assert_eq(letter.hello(), letter.Message(\"Léa\"))\n}\n",
        ),
    ]);
    for llvm in ["1", "0"] {
        let (ok, said) = d.binx("app", llvm, &["run", "main.bx"]);
        assert!(ok, "{llvm}: {said}");
        for want in [
            "letter.Message { to: \"Ana\", stamps: [message.Stamp { cents: 5 }] }",
            "[order.Order { id: 5 }]",
        ] {
            assert!(said.contains(want), "{llvm}: {want}: {said}");
        }
        assert!(!said.contains('$'), "{llvm}: {said}");
    }
    let (ok, said) = d.binx("app", "1", &["test"]);
    assert!(!ok && said.contains("letter.Message {"), "{said}");
    assert!(!said.contains('$'), "{said}");
}

/// Importing a package that only another package lists talked about a file of
/// yours that nobody had.
#[test]
fn a_package_that_only_another_one_lists() {
    let d = Dir::new(&[
        ("ink/binx.json", r#"{"name": "ink"}"#),
        ("ink/ink.bx", "fn black() -> Int {\n  5\n}\n"),
        (
            "letter/binx.json",
            r#"{"name": "letter", "dependencies": {"ink": "../ink"}}"#,
        ),
        (
            "letter/letter.bx",
            "import ink\n\nfn color() -> Int {\n  ink.black()\n}\n",
        ),
        (
            "app/binx.json",
            r#"{"name": "app", "dependencies": {"letter": "../letter"}}"#,
        ),
        (
            "app/main.bx",
            "import ink\nimport letter\n\nfn main() {\n  print(letter.color() + ink.black())\n}\n",
        ),
    ]);
    let (ok, said) = d.binx("app", "1", &["check", "main.bx"]);
    assert!(!ok, "{said}");
    assert!(
        said.contains(
            "the package `ink` is here for another package, and binx.json doesn't list it"
        ) && said.contains("binx.json's \"dependencies\""),
        "{said}"
    );
    // With such a file, it's yours, and the other package keeps its own.
    d.write("app/ink.bx", "fn black() -> Int {\n  1\n}\n");
    for llvm in ["1", "0"] {
        let (ok, said) = d.binx("app", llvm, &["run", "main.bx"]);
        assert!(ok && said.ends_with("6\n"), "{said}");
    }
    // Listed, it's used.
    let _ = fs::remove_file(d.0.join("app/ink.bx"));
    d.write(
        "app/binx.json",
        r#"{"name": "app", "dependencies": {"letter": "../letter", "ink": "../ink"}}"#,
    );
    let (ok, said) = d.binx("app", "1", &["run", "main.bx"]);
    assert!(ok && said.contains("10"), "{said}");
}

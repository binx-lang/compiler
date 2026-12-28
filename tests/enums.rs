//! Enums as text (enums.rs): across files, with functions of their own, in
//! SQL that is checked against the migrations, and what they cost. What one
//! file shows is in tests/regressions/enum_*.bx, the mistakes in
//! tests/errors/enum_texts.bx, the editor in tests/lsp.rs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// (it worked, stdout, stderr)
fn binx(dir: &Path, llvm: &str, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.success(), text(&o.stdout), text(&o.stderr))
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> Temp {
    let d = std::env::temp_dir().join(format!("binx-enums-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("migrations")).unwrap();
    Temp(d)
}

#[test]
fn enums_of_another_file_and_their_own_functions() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/enums");
    for llvm in ["1", "0"] {
        let (ok, out, err) = binx(&dir, llvm, &["run", "main.bx"]);
        assert!(ok, "{err}");
        assert_eq!(
            out,
            "S, THE HIGH ONE, 2
High is the high one, High, Low
mtl is the city mtl, qc, 2
{\"from\":\"mtl\",\"to\":[\"qc\"]}
to.1 must be one of mtl, qc
mtl 0
paid qc true
"
        );
    }
}

const PROGRAM: &str = "import sqlite

enum Status {
  Pending = \"pending\"
  Paid = \"paid\"
}

enum Level {
  Low = \"1\"
  High = \"2\"
}

type Order {
  id: Int
  FIELD
}

fn go(db: sqlite.Conn, maybe: Status?) -> ! {
  BODY
}

fn main() -> ! {
  go(sqlite.open(\"none.db\"), Paid)
  print(\"{Low}\")
}
";

#[test]
fn the_sql_is_checked_with_enums() {
    let d = temp("sql");
    let table = "create table orders (id integer primary key, status text not null, note text, level integer not null);\n";
    fs::write(d.0.join("migrations/0001_orders.sql"), table).unwrap();
    let says = |field: &str, body: &str| {
        let text = PROGRAM.replace("FIELD", field).replace("BODY", body);
        fs::write(d.0.join("main.bx"), text).unwrap();
        let (ok, _, err) = binx(&d.0, "1", &["check", "main.bx"]);
        let line = |has: &str| err.lines().find_map(|l| l.trim().strip_prefix(has));
        match ok {
            true => "fine".to_string(),
            false => format!(
                "{} | {}",
                line("error: ").unwrap_or_default(),
                line("= help: ").unwrap_or_default()
            ),
        }
    };
    let all = "let all: List[Order] = db.query(\"select * from orders\")\n  print(\"{all.len()}\")";
    let numbers = "| an enum is a text in the database: make it a column of text, or write the number each case has there, like `High = \"2\"`";
    let value = "`level` holds a whole number, and this value is text ";
    for (field, body, want) in [
        ("status: Status", all, "fine".to_string()),
        ("note: Status?", all, "fine".into()),
        ("level: Level", all, "fine".into()),
        ("level: Status", all, format!("`level` holds a number, and `Order.level` must be one of pending, paid {numbers}")),
        ("note: Status", all, "`note` can be empty (NULL), and `Order.note` must have a value | make the field optional (`note: Status?`), or never let it be empty in the query: `coalesce(note, ...) as note`".into()),
        ("", "let _ = db.exec(\"insert into orders (status, level) values ({Paid}, {High})\")", "fine".into()),
        ("", "let _ = db.exec(\"update orders set status = {Paid} where status in ({[Paid, Pending]})\")", "fine".into()),
        ("", "let _ = db.exec(\"update orders set level = {Paid}\")", format!("{value}{numbers}")),
        ("", "let _ = db.exec(\"update orders set level = {maybe}\")", format!("{value}{numbers}")),
        ("", "let _ = db.exec(\"update orders set level = {\"a\"}\")", format!("{value}| turn it into one first: `value.to_int()` gives an `Int?`")),
        ("", "let _ = db.exec(\"update orders set status = {maybe}\")", "`status` can't be empty (NULL), and this value may be none | give it a value for that case: `{value ?? Pending}`".into()),
        ("card: Card", all, "`Order.card` can't be read from a column: it's Card | a field can be text, a number, Bool, Bytes, time.Time, an enum whose cases have no fields, or an optional of those (`String?`); a list, a Map or another type of yours is read from a JSON column".into()),
    ] {
        let body = body.to_string();
        let field = match field {
            "card: Card" => "card: Card\n}\n\nenum Card {\n  Visa(last: String)\n  Cash",
            f => f,
        };
        assert_eq!(says(field, &body), want, "{field}\n{body}");
    }
}

/// A program that never uses an enum's text doesn't have it.
#[test]
fn what_isnt_used_isnt_there() {
    let d = temp("size");
    let program = |body: &str| {
        format!("enum Status {{\n  Pending = \"it is pending\"\n  Paid\n}}\n\nfn name(s: Status) -> String {{\n  match s {{\n    Pending -> \"a\"\n    Paid -> \"b\"\n  }}\n}}\n\nfn main() {{\n  print({body})\n}}\n")
    };
    let has = |body: &str| {
        fs::write(d.0.join("main.bx"), program(body)).unwrap();
        let (ok, _, err) = binx(&d.0, "0", &["build", "main.bx", "-o", "app"]);
        assert!(ok, "{err}");
        let app = fs::read(d.0.join("app")).unwrap();
        app.windows(13).any(|w| w == b"it is pending")
    };
    assert!(!has("name(Paid)"));
    // One text is used, and it's another case's (src/known.rs).
    assert!(!has("name(Paid), Paid"));
    assert!(has("name(Paid), Pending"));
    // Which case it is, only the running program knows.
    assert!(has("[Paid, Pending][name(Paid).len()]"));
}

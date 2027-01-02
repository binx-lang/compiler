//! Database rows that fill a type, values inside the SQL, and the SQL
//! checked against the project's migrations (rows.rs, sql.rs, schema.rs,
//! query.rs, dbcheck.rs).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const TABLES: &str = "-- migrate: up
create table users (
  id integer primary key,
  name text not null,
  city text,
  age integer not null default 0,
  joined timestamp not null default current_timestamp
);
-- migrate: down
drop table users;
";

impl Project {
    /// `setting` goes in binx.json; `files` are written too.
    fn new(name: &str, setting: &str, files: &[(&str, &str)]) -> Project {
        let d = std::env::temp_dir().join(format!("binx-database-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = Project(d);
        p.write("binx.json", &format!("{{\"name\": \"app\"{setting}}}\n"));
        for (f, text) in files {
            p.write(f, text);
        }
        p
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// (it worked, stdout, stderr)
    fn binx(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&self.0)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), text(&o.stdout), text(&o.stderr))
    }

    /// The program with `body` in a function that has a database, checked:
    /// "" when it's right, or the message, `[what it points at]` and the
    /// help.
    fn says(&self, body: &str) -> String {
        self.write("main.bx", &program(body));
        let (ok, _, err) = self.binx(&["check", "main.bx"]);
        if ok {
            assert_eq!(err, "ok: main.bx\n", "{body}");
            return String::new();
        }
        short(&err)
    }
}

fn program(body: &str) -> String {
    format!(
        "import sqlite\nimport time\n
type User {{\n  id: Int\n  name: String\n}}
type Odd {{\n  id: Int\n  how: fn(Int) -> Int\n}}
type Bare {{\n}}
type Late {{\n  id: Int\n  level: Int = 1\n}}
type Seen {{\n  city: String?\n  joined: time.Time\n}}
fn go(db: sqlite.Conn, city: String, n: Int, maybe: String?, ids: List[Int], f: fn(Int) -> Int) -> ! {{\n{body}\n}}
fn main() -> ! {{
  go(sqlite.open(\":memory:\"), \"Laval\", 1, none, [], fn(x) => x)
  print(\"{{User(1, \"a\").id}} {{Odd(1, fn(x) => x).id}} {{Late(1).level}} {{Seen(none, time.now()).city ?? \"\"}}\")
  let _ = Bare()
}}\n"
    )
}

/// `message [pointed at] help`, from an error as it's shown.
fn short(err: &str) -> String {
    let lines: Vec<&str> = err.lines().collect();
    let msg = lines.first().copied().unwrap_or_default();
    let help = lines.iter().find_map(|l| l.trim().strip_prefix("= help: "));
    let carets = lines.iter().position(|l| l.contains('^')).unwrap_or(0);
    let mut pointed = String::new();
    if carets > 0 {
        let from = lines[carets].chars().position(|c| c == '^').unwrap();
        let len = lines[carets].chars().filter(|c| *c == '^').count();
        pointed = lines[carets - 1].chars().skip(from).take(len).collect();
    }
    let msg = msg.trim_start_matches("error: ");
    format!("{msg} [{pointed}] {}", help.unwrap_or_default())
}

const QUERY: &str = "  let u: List[User] = db.query(\"SQL\")\n  print(\"{u.len()}\")";

fn query(sql: &str) -> String {
    QUERY.replace("SQL", sql)
}

const TYPED: &str = "inserted 1
changed 1
1 Ana Montréal 12.50 true 2026-12-26T10:30:00Z admin+fr 7
  Rue Rachel, Montréal
2 Robert'); drop table users; -- - 3 false 2026-12-26T10:30:00Z admin+fr 7
  no address
Ana
";

#[test]
fn rows_fill_types_and_values_stay_values() {
    let p = Project::new(
        "typed",
        "",
        &[("typed.bx", include_str!("database/typed.bx"))],
    );
    let (ok, out, err) = p.binx(&["run", "typed.bx"]);
    assert!(ok, "{err}");
    assert!(out.starts_with(TYPED), "{out}");
    let rest: Vec<&str> = out[TYPED.len()..].lines().collect();
    assert!(rest[0].contains("no row"), "{out}");
    assert_eq!(
        rest[1..=9],
        [
            "7",
            "nobody",
            "2 Robert'); drop table users; -- | Ana",
            "2",
            "0",
            "1",
            "Robert'); drop table users; --",
            "1",
            rest[9]
        ]
    );
    assert!(
        rest[9].contains("\"name\"") && rest[9].contains("NULL"),
        "{out}"
    );
    assert_eq!(rest[10], "?");
    assert!(
        rest[11].contains("no column \"name\"") && rest[12] == "0",
        "{out}"
    );
    // The other ways to build it say the same.
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "typed.bx"])
        .current_dir(&p.0)
        .env("BINX_LLVM", "0")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), out);
}

#[test]
fn what_cant_fill_a_type_or_be_a_value_is_said() {
    // No migrations here: this is about the types alone.
    let p = Project::new("types", "", &[]);
    for (body, says) in [
        (
            "  let u: User = db.query(\"select id, name from users\")\n  print(u.name)",
            "this gives a list of rows, and User is wanted here [db.query(\"select id, name from users\")] a list is `List[User]`; for one row, call `one`",
        ),
        (
            "  let u: List[User] = db.one(\"select id, name from users\")\n  print(\"{u.len()}\")",
            "this gives one row, and List[User] is wanted here [db.one(\"select id, name from users\")] for a list, call `query`",
        ),
        (
            "  let u: Odd = db.one(\"select id, how from users\")\n  print(\"{u.id}\")",
            "`Odd.how` can't be read from a column: it's fn(Int) -> Int [db.one(\"select id, how from users\")] a field can be text,",
        ),
        (
            "  let u: Bare = db.one(\"select id from users\")\n  let _ = u",
            "Bare has no fields to fill [db.one(\"select id from users\")] give it a field",
        ),
        (
            "  let u: fn(Int) -> Int = db.one(\"select id from users\")\n  print(\"{u(1)}\")",
            "a row can't be read as fn(Int) -> Int [db.one(\"select id from users\")] ask for a type of yours",
        ),
        (
            "  let _ = db.exec(\"delete from users where id = {f}\")",
            "fn(Int) -> Int can't be a value in SQL [f] a value is text,",
        ),
        (
            "  let _ = db.exec(\"delete from users where name = '{city}'\")",
            "this value is inside quotes, where the database reads only text [city] take the quotes away",
        ),
        (
            "  let _ = db.exec(\"delete from {city}\")",
            "a value can't go where a table's name goes: the database needs a name there [city] write the name in the SQL.",
        ),
        (
            "  let _ = db.exec(\"delete from users where id = ?\")",
            "the SQL has a `?`, but `exec` got no list of values",
        ),
        (
            "  let sql = \"delete from users\"\n  let _ = db.exec(sql)",
            "`exec` needs its list of values here, since the SQL isn't written in the call",
        ),
    ] {
        let got = p.says(body);
        assert!(got.starts_with(says), "{body}\n  {got}\n  wanted {says}");
    }
    // A name with capitals gives its field, as the database does: `name as userName`.
    let camel = "  let r: List[Camel] = db.query(\"select id as userId from anything\")\n  print(\"{r.len()}\")\n}\n\ntype Camel {\n  userId: Int\n}\n\nfn unused() {";
    assert_eq!(p.says(camel), "");
    // Without migrations, only what the query itself names is compared.
    assert_eq!(p.says(&query("select id, name from anything")), "");
    assert_eq!(p.says(&query("select * from anything")), "");
    assert!(p.says(&query("select id, nam from anything")).starts_with(
        "the query gives no column `name`, which `User.name` needs [nam] `nam` is there: did you mean that?"
    ));
}

#[test]
fn queries_are_checked_against_the_migrations() {
    let p = Project::new("checked", "", &[("migrations/0001_users.sql", TABLES)]);
    for (sql, says) in [
        ("select id, nmae from users", "the table `users` has no column `nmae` [nmae] did you mean `name`? (migrations/0001_users.sql)"),
        ("select id, name from user", "there is no table `user` [user] did you mean `users`? The tables are the ones in migrations/"),
        ("select id, city as name from users", "`city` can be empty (NULL), and `User.name` must have a value [city] make the field optional (`name: String?`), or never let it be empty in the query: `coalesce(city, ...) as name`"),
        ("select * , 1 as x from users u where u.nam = {city}", "the table `users` has no column `nam` [nam]"),
        ("select id from users", "the query gives no column `name`, which `User.name` needs [id] add it to the query, or give the field a default value. The query gives id"),
        ("select name as id, name from users", "`name` holds text, and `User.id` is a whole number [name] change the field's type"),
        ("select id, name from users where age = {city}", "`age` holds a whole number, and this value is text [{city}] turn it into one first"),
        // After an escape, a value and a letter of two bytes.
        ("select id, name from users where name = 'é\\n' and city = {city} and nme = 1", "the table `users` has no column `nme` [nme]"),
        ("select id, name from users where id in ({ids}) and agee > {n + 1}", "the table `users` has no column `agee` [agee]"),
    ] {
        let got = p.says(&query(sql));
        assert!(got.starts_with(says), "{sql}\n  {got}\n  wanted {says}");
    }
    for (body, says) in [
        ("  let c: String = db.one(\"select city from users\")\n  print(c)", "`city` can be empty (NULL), and the value wanted here must have a value [city] ask for an optional"),
        ("  let c: Int = db.one(\"select id, age from users\")\n  print(\"{c}\")", "this query gives 2 columns, where one value is wanted [id, age] ask for one column"),
        ("  let c: Int = db.one(\"select name from users\")\n  print(\"{c}\")", "`name` holds text, and the value wanted here is a whole number [name]"),
        ("  let _ = db.exec(\"insert into users (city) values ({city})\")", "`users` needs a value for `name`, and this gives none [(city)] add `name`, or give it a default"),
        // Found by a hunt: a table that the program also makes wasn't checked at all.
        ("  db.run(\"create table if not exists users (id integer primary key, name text not null, nick text)\")\n  let r = db.query(\"select nmae from users\", [])\n  print(\"{r.len()}\")", "the table `users` has no column `nmae` [nmae]"),
        ("  let _ = db.exec(\"update users set name = {maybe}\")", "`name` can't be empty (NULL), and this value may be none [{maybe}]"),
        ("  let r = db.query(\"select nmae from users where id = ?\", [\"1\"])\n  print(\"{r.len()}\")", "the table `users` has no column `nmae` [nmae]"),
        ("  let u: List[User] = db.query(\"\"\"\n    select id,\n           nam as name\n    from users\n  \"\"\")\n  print(\"{u.len()}\")", "the table `users` has no column `nam` [nam]"),
    ] {
        let got = p.says(body);
        assert!(got.starts_with(says), "{body}\n  {got}\n  wanted {says}");
    }
    for fine in [
        query("select * from users where city = {city} order by joined desc limit {n}"),
        query("select u.id, coalesce(u.city, u.name) as name from users u where u.id in ({ids})"),
        "  let u: List[Late] = db.query(\"select id from users\")\n  print(\"{u.len()}\")".into(),
        "  let u: Seen = db.one(\"select city, joined from users\")\n  print(u.city ?? \"\")".into(),
        "  let u: User? = db.one(\"select id, name from users where id = {n}\")\n  print((u ?? User(0, \"\")).name)".into(),
        // A column that only the program's own `create table` has.
        "  db.run(\"create table if not exists users (id integer primary key, name text not null, nick text)\")\n  let r = db.query(\"select nick, city from users\", [])\n  print(\"{r.len()}\")".into(),
        // A table the program makes itself, and a query built of pieces.
        "  let _ = db.exec(\"create temp table mine (id int)\")\n  let _ = db.exec(\"insert into mine (id, more) values (1, 2)\")".into(),
        "  let end = \"nope\"\n  let r = db.query(\"select id from users where {end}\", [])\n  print(\"{r.len()}\")".into(),
    ] {
        let got = p.says(&fine);
        assert_eq!(got, "", "{fine}");
    }
}

#[test]
fn several_mistakes_are_said_at_once() {
    let p = Project::new("several", "", &[("migrations/1.sql", TABLES)]);
    p.write(
        "main.bx",
        &program("  let _ = db.exec(\"delete from users where agee = 1\")\n  let _ = db.exec(\"delete from usres\")\n  print(\"{city}{n}{maybe ?? \"\"}{ids.len()}{f(1)}\")"),
    );
    let (ok, _, err) = p.binx(&["check", "main.bx"]);
    let first = err.find("no column `agee`").expect(&err);
    assert!(
        !ok && first < err.find("no table `usres`").expect(&err),
        "{err}"
    );
}

#[test]
fn binx_json_says_how() {
    const WRONG: &str = "select id, nmae from users";
    let with = |name: &str, setting: &str| {
        Project::new(
            &format!("settings-{name}"),
            &format!(", \"database\": {setting}"),
            &[
                ("migrations/1.sql", TABLES),
                (
                    "db/schema.sql",
                    "create table cities (id int not null, name text not null);",
                ),
            ],
        )
    };
    // Off, in both ways.
    for (name, setting) in [("false", "false"), ("off", "{\"check\": \"off\"}")] {
        assert_eq!(with(name, setting).says(&query(WRONG)), "", "{setting}");
    }
    // Said, and built.
    let p = with("warn", "{\"check\": \"warn\"}");
    p.write("main.bx", &program(&query(WRONG)));
    let (ok, _, err) = p.binx(&["check", "main.bx"]);
    assert!(
        ok && err.starts_with("warning: the table `users` has no column `nmae`"),
        "{err}"
    );
    // Another place.
    let p = with("file", "{\"schema\": \"db/schema.sql\"}");
    assert_eq!(p.says(&query("select id, name from cities")), "");
    assert!(p
        .says(&query(WRONG))
        .starts_with("there is no table `users` [users] no file in db/schema.sql creates it."));
    // Two databases: a query is right when it is for one.
    let p = with(
        "both",
        "{\"schema\": [\"migrations/\", \"db/schema.sql\"], \"check\": \"error\"}",
    );
    assert_eq!(p.says(&query("select id, name from cities")), "");
    assert_eq!(p.says(&query("select id, name from users")), "");
    assert!(p
        .says(&query(WRONG))
        .starts_with("the table `users` has no column `nmae`"));
    // No migrations at all.
    assert_eq!(
        with("none", "{\"schema\": []}").says(&query("select id, name from nowhere")),
        ""
    );
    // Tables made somewhere else.
    let p = with("ignore", "{\"ignore\": [\"old_*\", \"Audit\", \"users\"]}");
    for sql in [
        "select id, name from old_things",
        "select id, name from audit",
        "select id, name, more from users",
    ] {
        assert_eq!(p.says(&query(sql)), "", "{sql}");
    }
    assert!(p
        .says(&query("select id, name from older"))
        .starts_with("there is no table `older`"));
    for (name, setting, says) in [
        ("bad-1", "5", "is an object, like {\"schema\": \"schema.sql\"}, or false to check no SQL"),
        ("bad-2", "{\"check\": \"maybe\"}", "has \"check\": \"error\" (the default: a mistake stops the build), \"warn\" (it's only said) or \"off\""),
        ("bad-3", "{\"schema\": 5}", "has \"schema\": a folder of migrations, or a file with the schema"),
        ("bad-4", "{\"schema\": \"nope.sql\"}", "says the schema is in \"nope.sql\", and it isn't there"),
        ("bad-5", "{\"ignore\": [1]}", "has \"ignore\": the names of tables made somewhere else"),
        ("bad-6", "{\"tables\": 1}", "doesn't know \"tables\" (it has \"schema\", \"check\" and \"ignore\")"),
    ] {
        let p = with(name, setting);
        p.write("main.bx", "fn main() {\n}\n");
        let (ok, _, err) = p.binx(&["check", "main.bx"]);
        assert!(!ok && err.contains(&format!("\"database\" {says}")), "{setting}: {err}");
    }
}

/// A driver of someone's own, with what `marks` changes in it.
fn driver(from: &str, to: &str) -> String {
    let text = "import json\nimport time
type Row {\n  n: Int
  fn size(self) -> Int {\n    self.n\n  }
}
type Db {\n  n: Int
  @fills(blocks)\n  @sql(q)\n  @values(vs, sqlite)
  fn query(self, q: String, vs: List[String]) -> List[Row]! {\n    let _ = q\n    let _ = vs\n    [Row(self.n)]\n  }
  fn blocks(self, q: String, vs: List[String]) -> List[Row]! {\n    self.query(q, vs)\n  }
  fn few(self) -> List[Row]! {\n    self.query(\"\", [])\n  }
}
fn main() {\n  print(\"{Db(1).n} {json.encode(1)} {time.now().unix()}\")\n}\n";
    assert!(from.is_empty() || text.contains(from), "{from}");
    text.replacen(from, to, 1)
}

#[test]
fn a_driver_is_told_what_it_misses() {
    let p = Project::new("driver", "", &[]);
    for (from, to, says) in [
        ("", "", "`@fills` needs `Row` to have the method `"),
        (
            "List[Row]!",
            "Int!",
            "`@fills` is for a function that gives rows, and",
        ),
        (
            "(vs, sqlite)",
            "(vs)",
            "`@values` needs a parameter and a database",
        ),
        (
            "(vs, sqlite)",
            "(q, sqlite)",
            "`q` isn't the last parameter of",
        ),
        (
            "(vs, sqlite)",
            "(vs, oracle)",
            "`@values` doesn't know the database `oracle`",
        ),
        (
            "@sql(q)\n",
            "\n",
            "`@values` goes on a method that has `@sql(...)` too",
        ),
    ] {
        let text = if from.is_empty() {
            driver("", "")
        } else {
            driver(from, to)
        };
        // (The mark that isn't about rows is read first.)
        let text = if says.starts_with("`@values") || says.starts_with("`q`") {
            text.replace("  @fills(blocks)\n", "")
        } else {
            text
        };
        p.write("main.bx", &text);
        let (ok, _, err) = p.binx(&["check", "main.bx"]);
        assert!(
            !ok && err.starts_with(&format!("error: {says}")),
            "{says}\n{err}"
        );
    }
}

/// The driver of docs/databases.md, in several files: `blocks` in an
/// `extend` of another one, and what writes the values brought by name.
fn split_driver(dialect: &str) -> Vec<(&'static str, String)> {
    let doc = include_str!("../docs/databases.md");
    let from = doc.find("```binx\nimport time\n\ntype Row {").unwrap() + 8;
    let whole = &doc[from..from + doc[from..].find("type Client {").unwrap()];
    let cut = whole.find("  // Here a driver sends").unwrap();
    let block = whole.find("// Many rows, their").unwrap();
    let row = whole.find("type Conn {").unwrap();
    let blocks = whole[cut..block].trim_end().trim_end_matches('}');
    let conn = whole[row..cut].replace("(params, postgres)", &format!("(params, {dialect})"));
    vec![
        (
            "inner/conn.bx",
            format!(
                "import inner.rows.{{Row}}\nimport inner.{{sending}}\nimport inner.values.{{time_text, bytea, array}}\n\n{conn}}}\n"
            ),
        ),
        (
            "inner/sending.bx",
            format!(
                "import inner.conn.{{Conn}}\nimport inner.rows.{{Block}}\n\nextend Conn {{\n{}}}\n",
                blocks.replace("{params.len()} values", "{params.len()}: {shown(params)}")
            ) + "
private fn shown(params: List[String?]) -> String {
  var out: List[String] = []
  for p in params {
    out.push(p ?? \"nothing\")
  }
  out.join(\" | \")
}
",
        ),
        (
            "inner/rows.bx",
            whole[..row].to_string() + &whole[block..],
        ),
        (
            "inner/values.bx",
            "import time

fn time_text(t: time.Time) -> String {
  \"at {t.unix()}\"
}

fn bytea(b: Bytes) -> String {
  \"bytes {b.hex()}\"
}

fn array(items: List[String?]) -> String {
  var out: List[String] = []
  for i in items {
    out.push(i ?? \"-\")
  }
  \"[{out.join(\", \")}]\"
}
"
            .to_string(),
        ),
        (
            "door.bx",
            "// What people use.\nexport inner.conn.{Conn}\nexport inner.values.{time_text}\n\n// The rest.\nexport inner.values.{bytea}\n".to_string(),
        ),
        (
            "main.bx",
            "import door
import time

type Client {
  id: Int
  city: String?
}

fn main() -> ! {
  let db = door.Conn(\"example\")
  let at = time.from_unix(5)
  let days = [at, time.from_unix(6)]
  let photo = \"hi\".to_bytes()
  let maybe: time.Time? = none
  let city = \"Laval\"
  let clients: List[Client] = db.query(\"select id, city from clients where a = {at} and b in ({days}) and c = {photo} and d = {maybe} and city = {city}\")
  for c in clients {
    print(\"{c.id} {c.city ?? \"somewhere\"}\")
  }
  print(\"{door.time_text(at)} {door.bytea(photo)}\")
}
"
            .to_string(),
        ),
    ]
}

#[test]
fn a_driver_in_several_files() {
    let p = Project::new("split-driver", "", &[]);
    for (dialect, sent) in [
        (
            "postgres",
            "where a = $1 and b = any($2) and c = $3 and d = $4 and city = $5 with 5: at 5 | [at 5, at 6] | bytes 6869 | nothing | Laval",
        ),
        ("mysql", "where a = ? and b in (?, ?) and c = unhex(?) and d = ? and city = ? with 6: at 5 | at 5 | at 6 | 6869 | nothing | Laval"),
    ] {
        for (file, text) in split_driver(dialect) {
            p.write(file, &text);
        }
        let (ok, out, err) = p.binx(&["run", "main.bx"]);
        assert!(ok, "{err}");
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].ends_with(sent), "{out}");
        assert_eq!(lines[1..], ["1 Laval", "2 somewhere", "at 5 bytes 6869"]);
    }
}

/// A driver without the function that writes a value: said where the value
/// is, with the function to add. Those it has work.
#[test]
fn a_driver_that_cannot_send_a_value() {
    let p = Project::new("driver-values", "", &[]);
    for (file, text) in split_driver("postgres") {
        p.write(file, &text);
    }
    let conn = fs::read_to_string(p.0.join("inner/conn.bx")).unwrap();
    let values = fs::read_to_string(p.0.join("inner/values.bx")).unwrap();
    let lacks = |text: &str, wrong: &str, help: &str| {
        let (ok, _, err) = p.binx(&["check", "main.bx"]);
        assert!(
            !ok && err.contains(wrong) && err.contains(help),
            "{text}\n{err}"
        );
    };
    for (name, wrong, help) in [
        (
            "time_text",
            "can't send time.Time yet",
            "`fn time_text(t: time.Time) -> String`",
        ),
        (
            "bytea",
            "can't send Bytes yet",
            "`fn bytea(b: Bytes) -> String`",
        ),
        (
            "array",
            "can't send List[time.Time] yet",
            "`fn array(items: List[String?]) -> String`",
        ),
    ] {
        let list = "{time_text, bytea, array}";
        let without: Vec<&str> = ["time_text", "bytea", "array"]
            .into_iter()
            .filter(|n| *n != name)
            .collect();
        p.write(
            "inner/conn.bx",
            &conn.replace(list, &format!("{{{}}}", without.join(", "))),
        );
        lacks(name, wrong, help);
    }
    p.write("inner/conn.bx", &conn);
    // It's there, with another shape.
    p.write(
        "inner/values.bx",
        &values.replace("fn bytea(b: Bytes)", "fn bytea(b: Bytes, _n: Int)"),
    );
    lacks(
        "bytea",
        "can't send Bytes yet",
        "`fn bytea(b: Bytes) -> String`",
    );
}

/// A name that a file imports could be one of those that the code which fills
/// a type had for itself: `import words.{first}` stopped every query of that
/// file, with an error inside of the standard library.
#[test]
fn imported_names_dont_meet_the_code_that_fills_a_type() {
    let names = [
        "text", "first", "read", "out", "block", "blocks", "columns", "got", "r", "v", "x", "p",
        "p0", "c0", "d1", "v0", "items", "sql", "on",
    ];
    let all: String = names
        .iter()
        .map(|n| format!("fn {n}() -> Int {{\n  1\n}}\n\n"))
        .collect();
    let sum: Vec<String> = names.iter().map(|n| format!("{n}()")).collect();
    let main = format!(
        "import sqlite\nimport words.{{{}}}\n\ntype Cafe {{\n  city: String\n  seats: Int\n  tags: List[String]\n  owner: String?\n}}\n\nfn main() -> ! {{\n  let db = sqlite.open(\":memory:\")\n  let cafes: List[Cafe] = db.query(\"select 'Laval' as city, 5 as seats, '[]' as tags, null as owner\")\n  let ids = [1, 5]\n  let one: Int? = db.one(\"select 7 where 5 in ({{ids}})\")\n  let sum = {}\n  print(\"{{cafes[0].seats}} {{one ?? 0}} {{sum}}\")\n}}\n",
        names.join(", "),
        sum.join(" + ")
    );
    let p = Project::new("names", "", &[("words.bx", &all), ("main.bx", &main)]);
    let (ok, out, err) = p.binx(&["run", "main.bx"]);
    assert!(ok, "{err}");
    assert_eq!(out, format!("5 7 {}\n", names.len()));
}

/// `@fills` on a `var fn` stopped the compiler ("a method's call"). The rows
/// fill the type, and the value keeps its change.
#[test]
fn a_method_that_changes_its_value_fills_a_type() {
    let main = r##"import blocks.{Walk}

type Cafe {
  city: String
}

type Tour {
  walk: Walk
  seen: Int = 0

  var fn more(self) -> Int! {
    let cafes: List[Cafe] = self.walk.next()
    self.seen += cafes.len()
    self.walk.at
  }
}

fn main() -> ! {
  var walk = Walk()
  let cafes: List[Cafe] = walk.next()
  print("{cafes.len()} {cafes[1].city} {walk.at}")
  let again: List[Cafe]! = walk.next()
  match again {
    ok(all) -> print("{all.len()} {walk.at}")
    err(e) -> print(e.message)
  }
  var tour = Tour(walk)
  let at = tour.more()
  print("{at} {tour.seen}")
}
"##;
    let p = Project::new("varfn", "", &[("blocks.bx", BLOCKS), ("main.bx", main)]);
    let (ok, out, err) = p.binx(&["run", "main.bx"]);
    assert!(ok, "{err}");
    assert_eq!(out, "2 1 1\n2 2\n3 2\n");
}

/// A list in the SQL needs `json`, which the file with the query doesn't
/// import, nor does the driver.
#[test]
fn a_list_in_the_sql_brings_json_along() {
    let main = "import conn\n\nfn main() -> ! {\n  let ids = [1, 2]\n  let _ = conn.Conn(\"here\").query(\"select a from t where id in ({ids})\")\n}\n";
    let p = Project::new("nojson", "", &[("conn.bx", CONN), ("main.bx", main)]);
    let (ok, out, err) = p.binx(&["run", "main.bx"]);
    assert!(ok, "{err}");
    assert_eq!(
        out,
        "here select a from t where id in (select value from json_each(?)) 1\n"
    );
}

/// Rows that come in blocks, one after the other.
const BLOCKS: &str = r##"import time

type Block {
  n: Int

  fn size(self) -> Int { self.n }
  fn columns_of(self) -> List[String] { ["city"] }
  fn place(self, _name: String) -> Int { 0 }
  fn spot(self, row: Int, _column: Int) -> Int { row }
  fn direct(self, _column: Int) -> Int { 0 }
  fn int_now(self, spot: Int, _column: Int) -> Int { spot }
  fn bool_now(self, _spot: Int, _column: Int) -> Bool { true }
  fn float_now(self, _spot: Int, _column: Int) -> Float { 0.0 }
  fn string_at(self, spot: Int, _column: Int) -> String? { "{spot}" }
  fn int_at(self, spot: Int, _column: Int) -> Int? { spot }
  fn float_at(self, _spot: Int, _column: Int) -> Float? { none }
  fn decimal_at(self, _spot: Int, _column: Int) -> Decimal? { none }
  fn bool_at(self, _spot: Int, _column: Int) -> Bool? { none }
  fn bytes_at(self, _spot: Int, _column: Int) -> Bytes? { none }
  fn time_at(self, _spot: Int, _column: Int) -> time.Time? { none }
  fn json_at(self, _spot: Int, _column: Int) -> String? { none }
  fn refused(self, _spot: Int, _column: Int, _field: String, _want: String) -> ! { return Failed("no") }
  fn missing(self, _name: String, _field: String) -> ! { return Failed("no") }
}

type Row {
  n: Int
}

type Walk {
  at: Int = 0

  @fills(next_blocks)
  var fn next(self) -> List[Row]! {
    self.at += 1
    []
  }

  var fn next_blocks(self) -> List[Block]! {
    self.at += 1
    [Block(2)]
  }
}
"##;

/// A driver that imports nothing.
const CONN: &str = r##"type Row {
  names: List[String]
}

enum Value {
  Null
  Text(s: String)
}

fn text(s: String) -> Value {
  Text(s)
}

type Conn {
  address: String

  @sql(sql)
  @values(values, sqlite, query_with)
  fn query(self, sql: String, values: List[String?]) -> List[Row]! {
    print("{self.address} {sql} {values.len()}")
    []
  }

  @sql(sql)
  fn query_with(self, sql: String, values: List[Value]) -> List[Row]! {
    print("{self.address} {sql} {values.len()}")
    []
  }
}
"##;

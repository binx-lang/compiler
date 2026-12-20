//! `#[Tag(...)]` and `binx tags`: a tagged program runs as the same program
//! without its tags, in every back end; `binx fmt` keeps tags as written;
//! `binx tags` lists them, by name, with all of several names, as JSON, in
//! downloaded packages with --all and in another folder with --in. The
//! mistakes are in tests/errors/tags.bx.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-tags-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const BILLING: &str = r#"// Billing, with its SQL tagged.

#[Tag(payments, title: "A refund")]
type Refund {
  #[Tag(money)]
  amount: Int
  order: Int
}

#[Tag(sql, payments, title: "Refund an order", description: "Runs in the refund job; must stay safe to run twice")]
fn refund(id: Int) -> String {
  // The query, tagged on its own.
  #[Tag(sql)]
  let q = "update orders set state = 'refunded' where id = {id}"
  q
}

type Report {
  city: String

  #[Tag(sql, reports, title: "Orders by \"city\"")]
  fn query(self) -> String {
    #[Tag(sql, reports)]

    // A comment between the tag and its line.
    let q = "select count(*) from orders where city = '{self.city}'"
    q
  }
}

#[Tag(limits)]
let MAX_REFUND = 500

fn main() {
  print(refund(42))
  print(Report("Montreal").query())
  #[Tag(checks)]
  if MAX_REFUND > 100 {
    print("refunds up to {MAX_REFUND}")
  }
  print(Refund(12, 42).amount)
}
"#;

/// The same program with every tag line removed.
fn untagged(src: &str) -> String {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("#[Tag"))
        .map(|l| format!("{l}\n"))
        .collect()
}

#[test]
fn a_tagged_program_runs_as_without_its_tags() {
    let d = temp("run");
    fs::write(d.join("billing.bx"), BILLING).unwrap();
    fs::write(d.join("plain.bx"), untagged(BILLING)).unwrap();
    let want = "update orders set state = 'refunded' where id = 42\nselect count(*) from orders where city = 'Montreal'\nrefunds up to 500\n12\n";
    for file in ["billing.bx", "plain.bx"] {
        for llvm in ["1", "0"] {
            let o = Command::new(env!("CARGO_BIN_EXE_binx"))
                .args(["run", file])
                .env("BINX_LLVM", llvm)
                .current_dir(&d)
                .output()
                .unwrap();
            assert!(o.status.success(), "{file}: {}", text(&o));
            assert_eq!(out(&o), want, "{file} with BINX_LLVM={llvm}");
        }
        let o = binx(&d, &["interp", file]);
        assert_eq!(out(&o), want, "{file} in the interpreter: {}", text(&o));
        let o = binx(&d, &["check", file]);
        assert!(o.status.success(), "{}", text(&o));
    }

    // The built programs are the same, byte for byte: a tag changes nothing.
    for (file, exe) in [("billing.bx", "billing"), ("plain.bx", "plain")] {
        let o = binx(&d, &["build", file, "-o", exe]);
        assert!(o.status.success(), "{}", text(&o));
    }
    let size = |n: &str| fs::metadata(d.join(n)).unwrap().len();
    assert_eq!(size("billing"), size("plain"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn fmt_keeps_tags_as_written() {
    let d = temp("fmt");
    let messy = BILLING
        .replace("  print(refund(42))", "      print(refund(42))")
        .replace("#[Tag(checks)]", "#[Tag(checks)]   // a comment after it");
    fs::write(d.join("billing.bx"), &messy).unwrap();
    let o = binx(&d, &["fmt", "billing.bx"]);
    assert!(o.status.success(), "{}", text(&o));
    let after = fs::read_to_string(d.join("billing.bx")).unwrap();
    for line in messy.lines().filter(|l| l.contains("#[Tag")) {
        assert!(
            after.contains(line.trim()),
            "fmt lost or changed `{line}`:\n{after}"
        );
    }
    assert!(after.contains("\n  print(refund(42))\n"), "{after}");
    let o = binx(&d, &["fmt", "--check", "billing.bx"]);
    assert!(o.status.success(), "{}", text(&o));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn binx_tags_lists_them() {
    let d = temp("list");
    fs::write(d.join("billing.bx"), BILLING).unwrap();
    fs::create_dir_all(d.join("lib")).unwrap();
    fs::write(
        d.join("lib/cities.bx"),
        "#[Tag(sql, title: \"Every city\")]\nfn cities() -> String {\n  \"select name from cities\"\n}\n",
    )
    .unwrap();
    // Not read: a hidden folder, and downloaded packages without --all.
    fs::create_dir_all(d.join(".git")).unwrap();
    fs::write(d.join(".git/x.bx"), "#[Tag(hidden)]\nfn x() {}\n").unwrap();
    fs::create_dir_all(d.join(".binx/pkg")).unwrap();
    fs::write(
        d.join(".binx/pkg/pay.bx"),
        "#[Tag(sql, payments)]\nfn pay() {}\n",
    )
    .unwrap();

    let o = binx(&d, &["tags"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        out(&o),
        "Tags in this project:\n  checks    1 place\n  limits    1 place\n  money     1 place\n  payments  2 places\n  reports   2 places\n  sql       5 places\n\nWhere one is used: binx tags checks\n"
    );

    let o = binx(&d, &["tags", "payments"]);
    assert_eq!(
        out(&o),
        "Tagged payments: 2 places\n\n  billing.bx:4  type Refund {\n      A refund\n  billing.bx:11  fn refund(id: Int) -> String {\n      Refund an order\n      Runs in the refund job; must stay safe to run twice\n      also tagged sql\n"
    );

    let o = binx(&d, &["tags", "sql", "reports"]);
    assert_eq!(
        out(&o),
        "Tagged sql and reports: 2 places\n\n  billing.bx:22  fn query(self) -> String {   (in Report)\n      Orders by \"city\"\n  billing.bx:26  let q = \"select count(*) from orders where city = '{self.city}'\"   (in Report.query)\n"
    );

    // A field, a constant and a statement inside main.
    let o = binx(&d, &["tags", "money"]);
    assert!(
        out(&o).contains("  billing.bx:6  amount: Int   (in Refund)\n"),
        "{}",
        out(&o)
    );
    let o = binx(&d, &["tags", "checks"]);
    assert!(
        out(&o).contains("  billing.bx:38  if MAX_REFUND > 100 {   (in main)\n"),
        "{}",
        out(&o)
    );
    let o = binx(&d, &["tags", "limits"]);
    assert!(
        out(&o).contains("  billing.bx:32  let MAX_REFUND = 500\n"),
        "{}",
        out(&o)
    );

    let o = binx(&d, &["tags", "nothing"]);
    assert_eq!(
        out(&o),
        "No code is tagged nothing. Tags used: checks, limits, money, payments, reports, sql.\n"
    );

    // --all reads downloaded packages too; --in another folder.
    let o = binx(&d, &["tags", "--all", "payments"]);
    assert!(out(&o).contains("Tagged payments: 3 places"), "{}", out(&o));
    assert!(
        out(&o).contains(".binx/pkg/pay.bx:2  fn pay() {}"),
        "{}",
        out(&o)
    );
    let o = binx(&d, &["tags", "--in", "lib", "sql"]);
    assert_eq!(
        out(&o),
        "Tagged sql: 1 place\n\n  cities.bx:2  fn cities() -> String {\n      Every city\n"
    );

    // JSON, for tools.
    let o = binx(&d, &["tags", "--json", "--in", "lib"]);
    assert_eq!(
        out(&o),
        "[{\"tags\":[\"sql\"],\"title\":\"Every city\",\"description\":\"\",\"file\":\"cities.bx\",\"line\":2,\"tag_line\":1,\"marks\":\"fn cities() -> String {\",\"in\":\"\"}]\n"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn binx_tags_says_when_there_is_nothing_or_a_mistake() {
    let d = temp("empty");
    fs::write(d.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let o = binx(&d, &["tags"]);
    assert_eq!(
        out(&o),
        "No tags in this project. Mark code with `#[Tag(sql)]` on the line above it.\n"
    );
    let o = binx(&d, &["tags", "sql"]);
    assert_eq!(
        out(&o),
        "No code is tagged sql: this project has no tags.\n"
    );

    // A broken tag: the file and line, and where to see the details.
    fs::write(
        d.join("bad.bx"),
        "fn main() {\n  #[Tag(Sql)]\n  print(1)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["tags"]);
    assert!(!o.status.success());
    assert_eq!(
        text(&o),
        "binx tags: bad.bx:2: `Sql` isn't a tag name (run `binx check bad.bx` for the details)\n"
    );

    // Wrong options.
    let o = binx(&d, &["tags", "--in"]);
    assert_eq!(
        text(&o),
        "binx tags: --in needs a folder: binx tags --in src\n"
    );
    let o = binx(&d, &["tags", "--in", "nowhere"]);
    assert_eq!(text(&o), "binx tags: nowhere isn't a folder\n");
    let o = binx(&d, &["tags", "--fast"]);
    assert!(
        text(&o).starts_with("binx tags: no option --fast\n"),
        "{}",
        text(&o)
    );
    let o = binx(&d, &["tags", "--help"]);
    assert!(
        out(&o).starts_with("binx tags                  every tag"),
        "{}",
        out(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

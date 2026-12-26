//! `extend`: methods that one file adds to another file's type, used by the
//! files that import it. What a single file can show is in tests/errors.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx(args: &[&str], dir: &Path) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = [o.stdout, o.stderr].concat();
    (o.status.success(), String::from_utf8_lossy(&text).into())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-extend-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The first line of the error for `main`, beside these other files.
fn refused(name: &str, files: &[(&str, &str)], main: &str) -> (String, String) {
    let d = dir(name);
    for (file, text) in files {
        fs::write(d.join(file), text).unwrap();
    }
    fs::write(d.join("main.bx"), main).unwrap();
    let (ok, out) = binx(&["check", "main.bx"], &d);
    fs::remove_dir_all(&d).unwrap();
    assert!(!ok, "{name} was accepted:\n{main}");
    let line = |start: &str| {
        let found = out.lines().find(|l| l.trim_start().starts_with(start));
        found.unwrap_or_default().trim_start().to_string()
    };
    (line("error:"), line("= help:"))
}

#[test]
fn methods_added_to_other_types() {
    let here = Path::new("tests/extend");
    for how in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .env("BINX_LLVM", how)
            .current_dir(here)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "html /orders/{id}\n[\"json\",\"abc\"]\nhello-big-world\n42\n84 3\n19.05 $\n2.50 $\n3\n",
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    assert!(binx(&["fmt", "--check", "web.bx", "main.bx"], here).0);
}

const SHOUT: &str = "extend String {\n  fn shout(self) -> String {\n    self.upper()\n  }\n\n  private fn hush(self) -> String {\n    self.lower()\n  }\n}\n";

#[test]
fn two_files_adding_one_name_are_refused_where_it_is_used() {
    let (e, h) = refused(
        "two",
        &[("a.bx", SHOUT), ("b.bx", SHOUT)],
        "import a\nimport b\n\nfn main() {\n  print(\"x\".shout())\n}\n",
    );
    assert!(e.contains("`shout` could be two methods"), "{e}");
    assert!(e.contains("`a`") && e.contains("`b`"), "{e}");
    assert!(
        h.contains("say which one: `a.shout(...)`, with the value first"),
        "{h}"
    );
    // Under the name it's imported as; and this file's own can't be named.
    let main = "import a as loud\nimport b as louder\n\nfn main() {\n  print(\"x\".shout())\n}\n";
    let (_, h) = refused("two-as", &[("a.bx", SHOUT), ("b.bx", SHOUT)], main);
    assert!(h.contains("say which one: `loud.shout(...)`"), "{h}");
}

#[test]
fn the_files_name_says_which_one() {
    let adds = |said: &str| {
        format!("extend String {{\n  fn said(self, times: Int) -> String {{\n    \"{said} {{self}} {{times}}\"\n  }}\n\n  private fn hush(self) -> String {{\n    self\n  }}\n}}\n\nextend List[Int] {{\n  fn said(self, times: Int) -> String {{\n    \"{said} a list {{times}}\"\n  }}\n\n  var fn grow(self) {{\n    self.push(1)\n  }}\n}}\n")
    };
    let (a, b) = (adds("a"), adds("b"));
    let files = [("a.bx", a.as_str()), ("b.bx", b.as_str())];
    let d = dir("which");
    for (file, text) in files {
        fs::write(d.join(file), text).unwrap();
    }
    let main = "import a\nimport b as other\n\nfn main() {\n  print(a.said(\"Laval\", 1))\n  print(other.said(\"Laval\", 2))\n  print(other.said([1, 2], 3))\n  let f = fn(s: String) => a.said(s, 4)\n  print(f(\"Quebec\"))\n}\n";
    fs::write(d.join("main.bx"), main).unwrap();
    for how in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .env("BINX_LLVM", how)
            .current_dir(&d)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "a Laval 1\nb Laval 2\nb a list 3\na Quebec 4\n",
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    fs::remove_dir_all(&d).unwrap();

    for (call, error, help) in [
        (
            "print(a.said())",
            "`a.said` needs the value it's for",
            "put the",
        ),
        (
            "print(a.said(3, 1))",
            "but this is Int",
            "a method added to",
        ),
        (
            "print(a.said(\"x\"))",
            "takes 1 argument(s), but 0 were given",
            "it is declared as",
        ),
        (
            "a.grow([1])",
            "`a.grow` is a `var fn`",
            "call it on the value: `x.grow(...)`",
        ),
        (
            "print(a.hush(\"x\"))",
            "function `a.hush` is not defined",
            "",
        ),
    ] {
        let main = format!("import a\n\nfn main() {{\n  {call}\n}}\n");
        let (e, h) = refused("which-wrong", &files, &main);
        assert!(e.contains(error), "{call}: {e}");
        assert!(h.contains(help), "{call}: {h}");
    }
}

#[test]
fn only_files_that_import_it_have_it() {
    let (e, h) = refused(
        "far",
        &[
            ("a.bx", SHOUT),
            (
                "c.bx",
                "import a\n\nfn loud() -> String {\n  \"x\".shout()\n}\n",
            ),
        ],
        "import c\n\nfn main() {\n  print(c.loud())\n  print(\"x\".shout())\n}\n",
    );
    assert_eq!(e, "error: String has no method `shout` here");
    assert!(h.contains("`import a` at the top of this file"), "{h}");
}

#[test]
fn what_the_main_file_adds_stays_there() {
    let (e, h) = refused(
        "main",
        &[("c.bx", "fn loud() -> String {\n  \"x\".shout()\n}\n")],
        &format!("import c\n\n{SHOUT}\nfn main() {{\n  print(c.loud())\n}}\n"),
    );
    assert_eq!(e, "error: String has no method `shout` here");
    assert!(h.contains("move it to a file of its own"), "{h}");
}

#[test]
fn private_ones_are_for_their_own_file() {
    let (e, _) = refused(
        "private",
        &[("a.bx", SHOUT)],
        "import a\n\nfn main() {\n  print(\"X\".hush())\n}\n",
    );
    assert_eq!(e, "error: String has no method `hush`");
}

#[test]
fn an_unused_import_is_still_said() {
    let (e, _) = refused(
        "unused",
        &[("a.bx", SHOUT)],
        "import a\n\nfn main() {\n  print(\"X\")\n}\n",
    );
    assert!(e.contains("a"), "{e}");
}

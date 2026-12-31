//! Generic types, enums and functions (docs/generics-and-interfaces.md):
//! the programs in tests/generics print their `.out` with every back end.
//! The mistakes are in tests/errors/generics.bx.

use std::process::Command;

fn binx(args: &[&str], llvm: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn prints(name: &str, playground: bool) {
    let file = format!("tests/generics/{name}.bx");
    let expected = std::fs::read_to_string(format!("tests/generics/{name}.out")).unwrap();
    for llvm in ["1", "0"] {
        let (out, err) = binx(&["run", &file], llvm);
        assert_eq!(out, expected, "{name}, BINX_LLVM={llvm}: {err}");
    }
    if playground {
        let (out, err) = binx(&["interp", &file], "1");
        assert_eq!(out, expected, "{name}, interp: {err}");
    }
}

#[test]
fn types_and_functions() {
    prints("pages", true);
}

#[test]
fn enums_functions_of_a_type_and_methods_with_their_own() {
    prints("kinds", true);
}

#[test]
fn defaults_belong_to_each_copy() {
    prints("defaults", true);
}

#[test]
fn bytes_values_branches_and_comparing() {
    prints("corners", true);
}

#[test]
fn across_files() {
    prints("files/main", false);
}

/// `extend box.Box { fn plus[T: box.Sized](self, x: T) }` wasn't found from
/// another file.
#[test]
fn methods_with_their_own_types_added_by_another_file() {
    prints("added/main", false);
    for (file, says, help) in [
        (
            "both",
            "`times` could be two methods: `one` and `two` both add one to box.Box",
            "import only one of the two in this file",
        ),
        (
            "taken",
            "`box.Box` has a method named `plus` already",
            "`extend` adds methods and never replaces one",
        ),
        (
            "unseen",
            "box.Box has no method `times` here",
            "`one` adds one: `import one` at the top of this file",
        ),
    ] {
        let (_, err) = binx(
            &["check", &format!("tests/generics/added_wrong/{file}.bx")],
            "1",
        );
        assert!(err.contains(says) && err.contains(help), "{file}: {err}");
    }
}

/// A long line of Maps inside Maps took a time that grew with its square.
#[test]
fn a_long_line_is_read_once() {
    let d = std::env::temp_dir().join(format!("binx-generics-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let n = 100_000;
    let maps = format!("{}x{}", "{\"a\": ".repeat(n), "}".repeat(n));
    let lists = format!("{}x{}", "[".repeat(n), "](1)".repeat(n));
    for code in [maps, lists] {
        let file = d.join("long.bx");
        std::fs::write(&file, format!("fn f(x: Int) {{\n  let m = {code}\n}}\n")).unwrap();
        let start = std::time::Instant::now();
        let (_, err) = binx(&["check", file.to_str().unwrap()], "1");
        assert!(err.contains("nested more than 1000 levels"), "{err:.300}");
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }
    // Many texts on one line, in both kinds of quotes.
    for quote in ['"', '\''] {
        let file = d.join("texts.bx");
        let texts = format!("{quote}a{quote}, ").repeat(2 * n);
        let code = format!("fn main() {{\n  let m = [{texts}]\n  print(m.len())\n}}\n");
        std::fs::write(&file, code).unwrap();
        let start = std::time::Instant::now();
        let (_, err) = binx(&["check", file.to_str().unwrap()], "1");
        assert!(!err.contains("error"), "{err:.300}");
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }
    std::fs::remove_dir_all(&d).unwrap();
}

/// A type's methods in the help: `read[T]` is there as `read`, once, however
/// many copies the program made of it; a private one isn't.
#[test]
fn help_lists_generic_methods() {
    let d = std::env::temp_dir().join(format!("binx-generic-help-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let kept = "type Kept {\n  note: String\n\n  fn plain(self) -> String { self.note }\n\n  \
                fn read[T](self, other: T) -> T { self.hidden(other) }\n\n  \
                private fn hidden[T](self, other: T) -> T { other }\n}\n\n";
    for (call, help) in [
        ("k.zzz()", "Kept's methods: plain, read; its fields: note\n"),
        ("k.raed(1)", "did you mean `read`?"),
    ] {
        let text = format!(
            "{kept}fn main() {{\n  let k = Kept(\"a\")\n  print(k.read(5))\n  print(k.read(\"b\"))\n  print({call})\n}}\n"
        );
        std::fs::write(d.join("kept.bx"), text).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["check", "kept.bx"])
            .current_dir(&d)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(help), "{call}: {err}");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

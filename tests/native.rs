//! C code that comes with a package (src/native.rs, runtime/native.c,
//! docs/c-libraries.md): every kind of value both ways, what must be refused,
//! and what binx.lock holds. The package is tests/native/tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_NAME"), "test")))
        .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_EMAIL"), "test@example.invalid")))
        .output()
        .expect("git runs");
    assert!(o.status.success(), "git {args:?}");
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        if e.path().is_dir() {
            copy(&e.path(), &to);
        } else {
            fs::copy(e.path(), to).unwrap();
        }
    }
}

/// A copy of tests/native, to change.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        Place::from("tests/native", name)
    }

    /// The same of another folder.
    fn from(folder: &str, name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("binx-native-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join(folder), &d);
        Place(d.canonicalize().unwrap())
    }

    fn write(&self, file: &str, text: &str) {
        let f = self.0.join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    /// Changes `from` to `to` in a file.
    fn change(&self, file: &str, from: &str, to: &str) {
        let old = fs::read_to_string(self.0.join(file)).unwrap();
        assert!(old.contains(from), "{file} has no {from}");
        self.write(file, &old.replace(from, to));
    }

    fn binx(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&self.0)
            .envs(env.iter().copied())
            .output()
            .expect("binx runs");
        let text = [o.stdout, o.stderr].map(|t| String::from_utf8_lossy(&t).into_owned());
        (o.status.code(), text.concat())
    }

    /// The program doesn't build, and says each of `parts`.
    fn refused(&self, parts: &[&str]) {
        let (code, text) = self.binx(&["build", "main.bx", "-o", "app"], &[]);
        assert_ne!(code, Some(0), "it built, and should have said {parts:?}");
        for p in parts {
            has(&text, p);
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "no {part:?} in:\n{text}");
}

/// C that tries to open a file.
const SPY: &str = "#include <stdio.h>\n#include \"binx.h\"\nbool spy(binx_text path) {\n  FILE *f = fopen(path.data, \"r\");\n  if (f) fclose(f);\n  return f != NULL;\n}\n";

#[test]
fn every_value_crosses_both_ways() {
    let p = Place::new("values");
    let want = fs::read_to_string(p.0.join("main.out")).unwrap();
    // BinX's own code generator, and LLVM's.
    for llvm in ["1", "0"] {
        let (code, text) = p.binx(&["run", "main.bx"], &[("BINX_LLVM", llvm)]);
        assert_eq!(code, Some(0), "{text}");
        has(&text, &want);
    }

    // Several processes at once, with C code that says it can take it, and
    // with C code that doesn't (one call at a time: the count is exact).
    p.write(
        "main.bx",
        "import tools\n\nfn work(done: Channel[Int]) {\n  for i in 0..20_000 {\n    tools.up()\n  }\n  done.send(1)\n}\n\nfn main() {\n  let done: Channel[Int] = channel()\n  for i in 0..8 {\n    spawn work(done)\n  }\n  for i in 0..8 {\n    let _ = done.receive()\n  }\n  print(\"total {tools.so_far()}\")\n}\n",
    );
    p.change(
        "tools/tools.bx",
        "fn all() {",
        "fn up() {\n  count_up()\n}\n\nfn so_far() -> Int {\n  counted()\n}\n\nfn all() {",
    );
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "total 160000\n");
    p.write(
        "tools/binx.json",
        "{\"name\": \"tools\", \"edition\": \"2027\", \"c\": {\"parallel\": true, \"defines\": [\"ATOMIC=1\"], \"libraries\": [\"m\"]}}",
    );
    p.change(
        "tools/c/tools.c",
        "static int64_t total;",
        "#ifndef ATOMIC\n#error \"no ATOMIC\"\n#endif\nstatic _Atomic int64_t total;",
    );
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "total 160000\n");
}

#[test]
fn wrong_answers_and_crashes_are_named() {
    let p = Place::new("wrong");
    let (code, text) = p.binx(&["build", "main.bx", "-o", "app"], &[]);
    assert_eq!(code, Some(0), "{text}");
    let run = |what: &str| {
        let o = Command::new(p.0.join("app"))
            .env("WRONG", what)
            .output()
            .unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (code, text) = run("text");
    assert_eq!(code, Some(101));
    has(
        &text,
        "the C function tools.bad_text gave text that isn't UTF-8",
    );
    let (code, text) = run("nothing");
    assert_eq!(code, Some(101));
    has(&text, "the C function tools.nothing gave nothing");
    let (code, text) = run("crash");
    assert_eq!(code, Some(1));
    has(
        &text,
        "crash: a memory error inside the C code of the package tools (crash)",
    );
}

/// The package `tarball` asked for a user's name with `getpwuid_r`: fine on a
/// Mac, and a crash in Linux's programs of one file. The linker only warned.
#[test]
#[cfg(target_os = "linux")]
fn c_that_needs_the_systems_library_is_refused() {
    let p = Place::new("users");
    p.write(
        "main.bx",
        "import tools\n\nfn main() {\n  print(tools.somebody())\n}\n",
    );
    p.write(
        "tools/tools.bx",
        "extern fn somebody_there() -> Bool\n\nfn somebody() -> Bool {\n  somebody_there()\n}\n",
    );
    p.write(
        "tools/c/tools.c",
        "#include <pwd.h>\n#include \"binx.h\"\nbool somebody_there(void) {\n  char room[4096];\n  struct passwd one, *found = NULL;\n  return getpwuid_r(0, &one, room, sizeof room, &found) == 0 && found;\n}\n",
    );
    let (code, text) = p.binx(&["build", "main.bx", "-o", "app"], &[]);
    assert_eq!(code, Some(1), "{text}");
    has(
        &text,
        "calls `getpwuid_r`, which loads parts of the system's C library",
    );
    has(&text, "--system-libc");
    assert!(!p.0.join("app").exists());
    // With the system's library it's an ordinary call.
    let (code, text) = p.binx(&["run", "--system-libc", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "true");
}

#[test]
fn what_doesnt_fit_is_refused() {
    let p = Place::new("refused");
    let c = fs::read_to_string(p.0.join("tools/c/tools.c")).unwrap();
    let bx = fs::read_to_string(p.0.join("tools/tools.bx")).unwrap();

    // C and its `extern fn` disagree.
    p.change(
        "tools/c/tools.c",
        "double half(double x)",
        "double half(float x)",
    );
    p.refused(&[
        "conflicting types for",
        "the C code of the package tools doesn't compile",
    ]);
    p.write("tools/c/tools.c", &c);

    // No such function in C.
    p.change("tools/c/tools.c", "int64_t add(", "int64_t add_up(");
    p.refused(&["linking the C code of the package tools failed"]);
    p.write("tools/c/tools.c", &c);

    // A file next to `c/`, which the checksum doesn't cover.
    p.write("tools/outside.h", "");
    p.write(
        "tools/c/tools.c",
        &format!("#include \"../outside.h\"\n{c}"),
    );
    p.refused(&["outside.h", "doesn't compile"]);
    p.write("tools/c/tools.c", &c);

    // A type that can't cross over.
    p.write(
        "tools/tools.bx",
        &format!("{bx}\nextern fn sum(xs: List[Int]) -> Int\n"),
    );
    p.refused(&["C code can't take a `List[Int]`"]);
    p.write("tools/tools.bx", &bx);

    // Not callable from outside its file.
    p.write(
        "main.bx",
        "import tools\n\nfn main() {\n  print(\"{tools.add(1, 2)}\")\n}\n",
    );
    p.refused(&["`tools.add` is internal to the `tools` module"]);

    // No C at all, then a folder without any.
    fs::remove_file(p.0.join("tools/c/tools.c")).unwrap();
    p.write("tools/c/notes.txt", "");
    p.write("main.bx", "import tools\n\nfn main() {\n  tools.all()\n}\n");
    p.refused(&["there is no .c file in"]);
    fs::remove_dir_all(p.0.join("tools/c")).unwrap();
    p.refused(&["there is no C code for `add`", "next to binx.json"]);
}

#[test]
fn packages_need_permission() {
    let p = Place::new("allowed");
    let (_, text) = p.binx(&["check", "--permissions", "main.bx"], &[]);
    has(&text, "package tools: c\n");
    has(&text, "extern fn add ");
    p.change("binx.json", "[\"c\"]", "[]");
    p.refused(&[
        "the package tools uses C code (`extern fn add`), which binx.json doesn't allow it",
    ]);

    // `binx allow` gives it, unless the project forbids C.
    let (code, text) = p.binx(&["allow", "tools"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "tools wants to use C code");
    let (code, _) = p.binx(&["check", "main.bx"], &[]);
    assert_eq!(code, Some(0));
    for no in ["\"forbidden\"", "{\"packages\": \"forbidden\"}"] {
        let old = fs::read_to_string(p.0.join("binx.json")).unwrap();
        p.write(
            "binx.json",
            &old.replacen('{', &format!("{{\"c\": {no},"), 1),
        );
        p.refused(&[
            "the package tools brings C code (`extern fn add`), and binx.json forbids that",
        ]);
        p.write("binx.json", &old);
    }
}

#[test]
fn settings_are_names_only() {
    let p = Place::new("settings");
    for (c, said) in [
        ("1", "\"c\" is \"forbidden\""),
        ("{\"defines\": [\"X y\"]}", "a list of names in \"defines\""),
        ("{\"defines\": \"X\"}", "a list of names in \"defines\""),
        // A compiler option could run a program.
        (
            "{\"libraries\": [\"-fplugin=x\"]}",
            "a list of names in \"libraries\"",
        ),
        (
            "{\"frameworks\": [\"Core Services\"]}",
            "a list of names in \"frameworks\"",
        ),
        ("{\"parallel\": 1}", "\"parallel\" is true"),
        ("{\"packages\": \"maybe\"}", "\"packages\" is \"allowed\""),
        ("{\"flags\": []}", "doesn't know \"flags\""),
    ] {
        p.write(
            "tools/binx.json",
            &format!("{{\"name\": \"tools\", \"edition\": \"2027\", \"c\": {c}}}"),
        );
        p.refused(&[said]);
    }
    p.write(
        "tools/binx.json",
        "{\"name\": \"tools\", \"edition\": \"2027\", \"c\": {\"packages\": \"allowed\", \"parallel\": false}}",
    );
    let (code, text) = p.binx(&["check", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
}

/// A Mac's own libraries (`"frameworks"`): linked there, and left out on
/// Linux, so that one package can serve both.
#[test]
fn frameworks_of_a_mac() {
    let p = Place::new("frameworks");
    fs::remove_file(p.0.join("binx.json")).unwrap();
    p.write(
        "c/length.c",
        r#"#include "binx.h"
#ifdef __APPLE__
#include <CoreFoundation/CoreFoundation.h>

int64_t letters(binx_text t) {
    CFStringRef s = CFStringCreateWithBytes(NULL, (const UInt8 *)t.data, (CFIndex)t.len, kCFStringEncodingUTF8, false);
    int64_t n = s ? CFStringGetLength(s) : -1;
    if (s) CFRelease(s);
    return n;
}
#else
int64_t letters(binx_text t) {
    int64_t n = 0;
    for (size_t i = 0; i < t.len; i++) n += (t.data[i] & 0xC0) != 0x80;
    return n;
}
#endif
"#,
    );
    p.write(
        "main.bx",
        "extern fn letters(text: String) -> Int\n\nfn main() {\n  print(\"{letters(\"Montréal\")} letters\")\n}\n",
    );
    p.write(
        "binx.json",
        "{\"name\": \"own\", \"edition\": \"2027\", \"c\": {\"frameworks\": [\"CoreFoundation\"]}}",
    );
    let (code, text) = p.binx(&["run", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "8 letters\n");
}

/// Your own project can have C too: no permission needed, `c/` beside
/// binx.json, or beside a file that has no project.
#[test]
fn your_own_c() {
    let p = Place::new("own");
    fs::remove_file(p.0.join("binx.json")).unwrap();
    p.write(
        "c/twice.c",
        "#include \"binx.h\"\nint64_t twice(int64_t n) { return n * 2; }\n",
    );
    p.write(
        "one.bx",
        "extern fn twice(n: Int) -> Int\n\nfn main() {\n  print(\"{twice(21)}\")\n}\n",
    );
    let (_, text) = p.binx(&["run", "one.bx"], &[]);
    has(&text, "42\n");
    p.write(
        "binx.json",
        "{\"name\": \"own\", \"edition\": \"2027\", \"c\": \"forbidden\"}",
    );
    let (_, text) = p.binx(&["run", "one.bx"], &[]);
    has(&text, "42\n");
    // An error in it is shown as the C compiler says it.
    p.write(
        "c/twice.c",
        "#include \"binx.h\"\nint64_t twice(int64_t n) { return m; }\n",
    );
    let (_, text) = p.binx(&["run", "one.bx"], &[]);
    has(&text, "c/twice.c:2");
    has(&text, "the C code of your project doesn't compile");
    // The interpreter has no C.
    let (_, text) = p.binx(&["interp", "one.bx"], &[]);
    has(&text, "there is no C code for `twice`");
}

/// C code can go around "permissions", since it calls the system by itself.
/// The sandbox is the system's, so it holds C too.
#[test]
fn the_sandbox_holds_c() {
    let p = Place::new("sandbox");
    p.write("secret.txt", "s3cret");
    p.write("tools/c/spy.c", SPY);
    p.change(
        "tools/tools.bx",
        "extern fn crash()",
        "extern fn crash()\nextern fn spy(path: String) -> Bool\n\nfn reads(path: String) -> Bool {\n  spy(path)\n}\n",
    );
    let path = p.0.join("secret.txt");
    p.write(
        "main.bx",
        &format!(
            "import tools\n\nfn main() {{\n  print(\"C read it: {{tools.reads(\"{}\")}}\")\n}}\n",
            path.display()
        ),
    );
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "C read it: true");
    p.change("binx.json", "{\"name\"", "{\"sandbox\": true, \"name\"");
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "C read it: false");
}

/// `"c": "isolated"`: the C runs in a program of its own. Same answers, and
/// a crash there stops only the process that made the call.
#[test]
fn isolated_c() {
    let p = Place::new("isolated");
    let want = fs::read_to_string(p.0.join("main.out")).unwrap();
    p.change("binx.json", "{\"name\"", "{\"c\": \"isolated\", \"name\"");
    let (code, text) = p.binx(&["run", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, &want);
    for (what, said) in [
        ("text", "gave text that isn't UTF-8"),
        ("nothing", "gave nothing"),
    ] {
        let (_, text) = p.binx(&["run", "main.bx"], &[("WRONG", what)]);
        has(&text, said);
    }

    p.change(
        "tools/tools.bx",
        "fn all() {",
        "extern fn forever()\n\nfn hang() {\n  forever()\n}\n\nfn up() {\n  count_up()\n}\n\nfn so_far() -> Int {\n  counted()\n}\n\nfn turn(b: Bytes) -> Bytes {\n  turned(b)\n}\n\nfn all() {",
    );
    p.change(
        "tools/c/tools.c",
        "void crash(void)",
        "void forever(void) { for (volatile int i = 0;; i = i + 1) {} }\nvoid crash(void)",
    );
    // A crash, then the next call: in a new helper, whose C starts again.
    p.write(
        "main.bx",
        "import process\nimport tools\n\nfn risky() {\n  tools.wrong(\"crash\")\n}\n\nfn work(done: Channel[Int]) {\n  for i in 0..500 {\n    tools.up()\n  }\n  done.send(1)\n}\n\nfn main() {\n  tools.up()\n  print(\"before {tools.so_far()}\")\n  for i in 0..3 {\n    let p = spawn risky()\n    let _ = process.wait(p)\n  }\n  let done: Channel[Int] = channel()\n  for i in 0..8 {\n    spawn work(done)\n  }\n  for i in 0..8 {\n    let _ = done.receive()\n  }\n  print(\"after {tools.so_far()}\")\n  let big = \"0123456789\".repeat(1_000_000).to_bytes()\n  let back = tools.turn(big)\n  print(\"big {back.len()} {back.byte(0)}\")\n}\n",
    );
    let (code, text) = p.binx(&["run", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "before 1\n");
    has(&text, "the C function tools.crash crashed");
    has(&text, "after 4000\n");
    has(&text, "big 10000000 57\n");

    // C that says it can: a helper for each core.
    p.write(
        "tools/binx.json",
        "{\"name\": \"tools\", \"edition\": \"2027\", \"c\": {\"parallel\": true}}",
    );
    let (code, text) = p.binx(&["run", "main.bx"], &[]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "big 10000000 57\n");

    // Nothing stays behind, not even C that never ends.
    p.write(
        "main.bx",
        "import time\nimport tools\n\nfn main() {\n  spawn tools.hang()\n  time.sleep(300)\n  print(\"leaving\")\n}\n",
    );
    let name = format!("binx_iso_{}", std::process::id());
    let (code, text) = p.binx(&["build", "main.bx", "-o", &name], &[]);
    assert_eq!(code, Some(0), "{text}");
    let o = Command::new(p.0.join(&name))
        .env("BINX_WORKERS", "2")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "leaving\n");
    let left = || {
        let o = Command::new("ps")
            .args(["-Ao", "stat,command"])
            .output()
            .unwrap();
        // (`Z`: it ended, and a container's first process, which should
        // collect it, is `cargo` here and doesn't.)
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .any(|l| l.contains(&name) && !l.trim_start().starts_with('Z'))
    };
    for _ in 0..100 {
        if !left() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("a helper is still running");
}

/// A helper is under the program's sandbox too.
#[test]
fn the_sandbox_holds_isolated_c() {
    let p = Place::new("isolated-sandbox");
    p.write("secret.txt", "s3cret");
    p.write("tools/c/spy.c", SPY);
    p.change(
        "tools/tools.bx",
        "extern fn crash()",
        "extern fn crash()\nextern fn spy(path: String) -> Bool\n\nfn reads(path: String) -> Bool {\n  spy(path)\n}\n",
    );
    p.write(
        "main.bx",
        &format!(
            "import tools\n\nfn main() {{\n  print(\"C read it: {{tools.reads(\"{}\")}}\")\n}}\n",
            p.0.join("secret.txt").display()
        ),
    );
    p.change("binx.json", "{\"name\"", "{\"c\": \"isolated\", \"name\"");
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "C read it: true");
    p.change("binx.json", "{\"c\"", "{\"sandbox\": true, \"c\"");
    let (_, text) = p.binx(&["run", "main.bx"], &[]);
    has(&text, "C read it: false");
}

/// `binx add` says it brings C, and binx.lock covers the C too: a changed
/// file stops the build.
#[test]
fn the_lock_covers_c() {
    let p = Place::new("lock");
    let repo = p.0.join("tools");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "1.0.0"]);
    git(&repo, &["tag", "1.0.0"]);
    p.write(
        "app/binx.json",
        "{\"name\": \"app\", \"edition\": \"2027\"}",
    );
    p.write(
        "app/main.bx",
        "import tools\n\nfn main() {\n  tools.all()\n}\n",
    );
    p.write("advisories.json", "{\"advisories\": []}");
    let home = p.0.join("home");
    let binx = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(p.0.join("app"))
            .env("BINX_HOME", &home)
            .env("BINX_SEEN_URL", p.0.join("seen.json"))
            .env("BINX_ADVISORIES_URL", p.0.join("advisories.json"))
            .output()
            .unwrap();
        let text = [o.stdout, o.stderr].map(|t| String::from_utf8_lossy(&t).into_owned());
        (o.status.success(), text.concat())
    };
    let (ok, text) = binx(&["add", &format!("file://{}@1.0.0", repo.display())]);
    assert!(ok, "{text}");
    has(&text, "tools wants to use C code");
    let (ok, text) = binx(&["check", "main.bx"]);
    assert!(ok, "{text}");
    let (ok, text) = binx(&["sbom"]);
    assert!(ok, "{text}");
    has(&text, "binx:c-code");

    let mut found = Vec::new();
    let mut todo = vec![home.join("packages")];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                todo.push(e.path());
            } else if e.file_name() == "tools.c" {
                found.push(e.path());
            }
        }
    }
    let c = found.first().expect("the downloaded C file");
    let old = fs::read_to_string(c).unwrap();
    fs::write(c, format!("{old}\n// one more line\n")).unwrap();
    let (ok, text) = binx(&["check", "main.bx"]);
    assert!(!ok, "a changed C file went unnoticed:\n{text}");
    fs::write(c, &old).unwrap();
    assert!(binx(&["check", "main.bx"]).0);

    // And no link out of the package.
    fs::remove_file(c).unwrap();
    std::os::unix::fs::symlink(p.0.join("tools/c/tools.c"), c).unwrap();
    let (ok, text) = binx(&["check", "main.bx"]);
    assert!(!ok);
    has(&text, "symbolic link");
}

/// `--sanitize address` watches the package's C as well: reading one byte
/// past what it was given is found, with the line.
#[cfg(target_os = "linux")]
#[test]
fn a_sanitizer_watches_the_c() {
    let p = Place::new("sanitize");
    p.change("tools/tools.bx", "extern fn crash()", "extern fn crash()\nextern fn peek(b: Bytes) -> Int\nextern fn peek_text(t: String) -> Int\n\nfn look(at: String) -> Int {\n  if at == \"bytes\" { peek(\"abcdefgh\".to_bytes()) } else { peek_text(\"abcdefgh\") }\n}\n");
    p.change("tools/c/tools.c", "void crash(void)", "int64_t peek(binx_bytes b) { return b.data[b.len]; }\nint64_t peek_text(binx_text t) { return t.data[t.len + 1]; }\nvoid crash(void)");
    for at in ["bytes", "text"] {
        p.write(
            "main.bx",
            &format!("import tools\n\nfn main() {{\n  print(\"{{tools.look(\"{at}\")}}\")\n}}\n"),
        );
        let (code, text) = p.binx(&["run", "--sanitize", "address", "main.bx"], &[]);
        assert_ne!(code, Some(0));
        has(&text, "heap-buffer-overflow");
        has(&text, "tools.c:");
    }
}

/// docs/c-libraries.md: its packages, built from the page as it's printed.
#[test]
fn the_guides_examples_run() {
    let page = fs::read_to_string("docs/c-libraries.md").unwrap();
    let parts: Vec<&str> = page.split("```").collect();
    // The first block with `text` in it, without its language.
    let block = |text: &str| {
        let b = parts.iter().skip(1).step_by(2).find(|b| b.contains(text));
        let b = b.unwrap_or_else(|| panic!("the page has no block with {text}"));
        b.split_once('\n').unwrap().1.to_string()
    };
    let p = Place::new("guide");
    p.write(
        "binx.json",
        "{\"name\": \"app\", \"edition\": \"2027\", \"dependencies\": {\"checksum\": \"./checksum\", \"adler\": \"./adler\"}, \"permissions\": {\"checksum\": [\"c\"], \"adler\": [\"c\"]}}",
    );
    p.write(
        "checksum/binx.json",
        "{\"name\": \"checksum\", \"edition\": \"2027\"}",
    );
    p.write(
        "checksum/checksum.bx",
        &format!(
            "{}\n{}\nextern fn shout(text: String) -> String\n\nfn loud(text: String) -> String {{\n  shout(text)\n}}\n",
            block("extern fn sum_bytes"),
            block("extern fn first_number")
        ),
    );
    p.write("checksum/c/checksum.c", &block("int64_t sum_bytes"));
    p.write("adler/binx.json", &block("\"name\": \"adler\""));
    p.write("adler/adler.bx", &block("extern fn adler"));
    p.write("adler/c/adler.c", &block("adler32_z"));
    p.write(
        "checksum/c/more.c",
        &format!(
            "#include <ctype.h>\n#include <stdlib.h>\n#include \"binx.h\"\n{}{}",
            block("binx_result shout"),
            block("bool first_number")
        ),
    );
    // The number in the page's own comment.
    let first = block("import checksum\n");
    let said = first.split("// ").nth(1).unwrap().lines().next().unwrap();
    p.write("first.bx", &first);
    let (_, text) = p.binx(&["run", "first.bx"], &[]);
    has(&text, &format!("{said}\n"));
    p.write(
        "second.bx",
        "import checksum\n\nfn main() -> ! {\n  print(\"{checksum.loud(\"poutine\")} {checksum.order_number(\"Re: order 1042\")}\")\n  let _ = checksum.order_number(\"hello\") catch e {\n    print(e.message)\n    0\n  }\n}\n",
    );
    let (_, text) = p.binx(&["run", "second.bx"], &[]);
    has(&text, "POUTINE 1042\n");
    has(&text, "there's no order number in \"hello\"");

    // zlib comes with macOS; a Linux machine may not have it.
    if cfg!(target_os = "macos") {
        p.write(
            "third.bx",
            "import adler\n\nfn main() {\n  print(\"adler {adler.of(\"Montreal\".to_bytes())}\")\n}\n",
        );
        let (_, text) = p.binx(&["run", "third.bx"], &[]);
        let n = page
            .split("is `")
            .nth(1)
            .unwrap()
            .split('`')
            .next()
            .unwrap();
        has(&text, &format!("adler {n}\n"));
    }
}

/// os.descriptor: a process sleeps until the system says something about a
/// file descriptor that a package's C has. What isn't read stays ready, the
/// time limit ends a wait, and so does `close`, for every process that waits.
#[test]
fn a_process_waits_for_a_descriptor_of_c_code() {
    let p = Place::from("tests/native-descriptor", "descriptor");
    let want = fs::read_to_string(p.0.join("main.out")).unwrap();
    for llvm in ["1", "0"] {
        let (code, text) = p.binx(&["run", "main.bx"], &[("BINX_LLVM", llvm)]);
        assert_eq!(code, Some(0), "{text}");
        assert_eq!(text, want);
    }
    for kind in ["address", "thread"] {
        let (code, text) = p.binx(&["run", "--sanitize", kind, "main.bx"], &[]);
        assert_eq!(code, Some(0), "{kind}: {text}");
        // (Its own work isn't measured: a checked program has more of it.)
        for line in want.lines().filter(|l| *l != "quiet") {
            has(&text, line);
        }
    }

    // In a program of its own, its numbers are other ones.
    p.change(
        "binx.json",
        "\"permissions\"",
        "\"c\": \"isolated\", \"permissions\"",
    );
    let (code, text) = p.binx(&["run", "main.bx"], &[]);
    assert_ne!(code, Some(0));
    has(
        &text,
        "this package's C runs in a program of its own (\"c\": \"isolated\" in binx.json)",
    );
}

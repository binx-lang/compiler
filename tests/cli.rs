//! The command line itself: `binx build`, `binx fmt` and `binx check --fix`
//! in the cases the other tests don't reach, and the usage and error
//! messages for wrong arguments.

mod skip;

use skip::skip;
use std::fs;
use std::os::unix::process::CommandExt;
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

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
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
    // What's wrong comes first, and only the lines of that command.
    for (args, want) in [
        (&[][..], "binx self-update"),
        (&["nonsense"], "there's no command `binx nonsense`"),
        (&["buld", "a.bx"], "did you mean `binx build`?"),
        (&["a.bx"], "to run a program: `binx run a.bx`"),
        (&["run"], "  binx run   [options] <file.bx>"),
        (&["build"], "  binx build <file.bx> [-o <output>]"),
        (
            &["build", "a.bx", "b.bx"],
            "`binx build` isn't used like this",
        ),
        (
            &["build", "a.bx", "-o"],
            "`binx build` isn't used like this",
        ),
        (
            &["build", "a.bx", "--foo"],
            "`binx build` has no option `--foo`",
        ),
        (&["check"], "  binx check <file.bx>"),
    ] {
        let o = binx(&d, args);
        fails_with(&o, 2, want);
        assert!(
            args.is_empty() || err(&o).lines().count() < 16,
            "{}",
            err(&o)
        );
    }
    // Asked for, the help is the answer: it can go into `less`.
    for args in [["--help"], ["-h"], ["help"]] {
        let o = binx(&d, &args);
        assert!(o.status.success() && out(&o).contains("binx self-update"));
    }
    assert!(out(&binx(&d, &["version"])).starts_with("binx "));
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

/// The linker's "errno=21" and "this is a compiler bug" reached the user.
#[test]
fn build_into_a_folder() {
    let d = temp("build-folder");
    fs::write(d.join("app.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    fs::create_dir_all(d.join("out")).unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "out"]);
    fails_with(
        &o,
        1,
        "`out` is a folder: name the program's file, like `binx build app.bx -o out/app`",
    );
    fs::create_dir_all(d.join("app")).unwrap();
    let o = binx(&d, &["build", "app.bx"]);
    fails_with(
        &o,
        1,
        "`app` is a folder, and the program would have its name",
    );
    let o = binx(&d, &["build", "app.bx", "-o", "out/app"]);
    assert!(o.status.success(), "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

/// `binx build app`, for a program kept in a file named `app`, wrote the program
/// over its own code; so did `-o` with the name of a file of the program.
#[test]
fn build_never_writes_over_the_code() {
    let d = temp("build-over");
    let src = "import other\n\nfn main() {\n  print(other.one())\n}\n";
    let other = "fn one() -> Int {\n  1\n}\n";
    for name in ["app", "app.bx"] {
        fs::write(d.join(name), src).unwrap();
    }
    fs::write(d.join("other.bx"), other).unwrap();
    std::os::unix::fs::symlink("app.bx", d.join("link")).unwrap();
    for args in [
        &["build", "app"][..],
        &["build", "app.bx", "-o", "app.bx"],
        &["build", "app.bx", "-o", "link"],
    ] {
        fails_with(&binx(&d, args), 1, "written over its own code");
    }
    let o = binx(&d, &["build", "app.bx", "-o", "other.bx"]);
    fails_with(&o, 1, "`other.bx` is the name of a file with BinX code");
    assert_eq!(fs::read_to_string(d.join("app")).unwrap(), src);
    assert_eq!(fs::read_to_string(d.join("app.bx")).unwrap(), src);
    assert_eq!(fs::read_to_string(d.join("other.bx")).unwrap(), other);

    // A place where nothing can be written: said plainly, not "a compiler bug".
    let o = binx(&d, &["build", "app.bx", "-o", "other.bx/app"]);
    fails_with(&o, 1, "cannot create other.bx");
    assert!(!err(&o).contains("compiler bug"), "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

/// `import shared` brings the standard module: a file of yours with that name
/// was ignored without a word.
#[test]
fn a_file_named_like_a_standard_module() {
    let d = temp("shadow");
    fs::write(
        d.join("shared.bx"),
        "fn greeting() -> String {\n  \"hi\"\n}\n",
    )
    .unwrap();
    let src = "import shared\n\nfn main() {\n  print(shared.greeting())\n}\n";
    fs::write(d.join("app.bx"), src).unwrap();
    let o = binx(&d, &["check", "app.bx"]);
    fails_with(
        &o,
        1,
        "so your file shared.bx isn't read: give it another name",
    );
    for name in ["http", "json", "match", "where"] {
        fails_with(
            &binx(&d, &["new", "lib", name]),
            1,
            "a library can't be called",
        );
        assert!(!d.join(name).exists());
    }
    let _ = fs::remove_dir_all(&d);
}

/// A command that stops at a mistake, after it made its temporary folder,
/// left the folder there. They were found by the thousand.
/// What a build that was stopped in the middle left behind goes a day later, and
/// nothing else in the temporary folder does.
#[test]
fn folders_of_stopped_builds_are_removed() {
    let d = temp("stopped-builds");
    fs::write(d.join("hello.bx"), "fn main() {\n  print(\"hello\")\n}\n").unwrap();
    let tmp = d.join("tmp");
    fs::create_dir(&tmp).unwrap();

    // A process that has ended, and one that hasn't: this one.
    let mut child = Command::new("true").spawn().unwrap();
    let gone = child.id();
    child.wait().unwrap();
    let here = std::process::id();
    let digits = "0123456789abcdef01234567";
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
    let folder = |name: String, aged: bool| {
        let at = tmp.join(name);
        fs::create_dir(&at).unwrap();
        fs::write(at.join("program.s"), "x").unwrap();
        if aged {
            fs::File::open(&at).unwrap().set_modified(old).unwrap();
        }
        at
    };

    let left = folder(format!("binx-build-{gone}-{digits}"), true);
    let kept = [
        // Stopped a moment ago: in a container its number would mean nothing here.
        folder(
            format!("binx-build-{gone}-{}", digits.replace('0', "f")),
            false,
        ),
        folder(format!("binx-build-{here}-{digits}"), true),
        folder(format!("binx-build-{gone}-mine"), true),
        folder(
            format!(
                "binx-build-{gone}-{}",
                digits.replace('2', "d").to_uppercase()
            ),
            true,
        ),
        folder(format!("binx-build-0-{digits}"), true),
        folder(format!("binx-build--1-{digits}"), true),
        folder(format!("my-binx-build-{gone}-{digits}"), true),
        folder("photos".into(), true),
    ];
    // A link with such a name: neither it nor what it points to is touched.
    let link = tmp.join(format!("binx-build-{gone}-{}", digits.replace('1', "e")));
    std::os::unix::fs::symlink(&kept[7], &link).unwrap();

    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "hello.bx"])
        .current_dir(&d)
        .env("TMPDIR", &tmp)
        .output()
        .unwrap();
    assert_eq!(out(&o), "hello\n", "{}", err(&o));
    assert!(!left.exists(), "the stopped build's folder is still there");
    for k in &kept {
        assert!(k.join("program.s").exists(), "{} is gone", k.display());
    }
    assert!(link.symlink_metadata().is_ok());
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_mistake_leaves_no_temporary_folder() {
    let d = temp("left");
    fs::write(
        d.join("app.bx"),
        "extern fn nope(a: Int) -> Int\n\nfn main() {\n  print(nope(1))\n}\n",
    )
    .unwrap();
    fs::create_dir_all(d.join("c")).unwrap();
    fs::create_dir_all(d.join("tmp")).unwrap();
    for command in ["run", "build"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args([command, "app.bx"])
            .current_dir(&d)
            .env("TMPDIR", d.join("tmp"))
            .output()
            .unwrap();
        fails_with(&o, 1, "there is no .c file in");
        let left: Vec<_> = fs::read_dir(d.join("tmp")).unwrap().flatten().collect();
        assert!(left.is_empty(), "binx {command} left {left:?}");
    }
    let _ = fs::remove_dir_all(&d);
}

/// Linux takes the thread-local variables of a package's C from the stack of
/// each thread. With 1 MB of them, no program started any more: "binx: cannot
/// start a thread: Invalid argument".
#[test]
fn c_code_may_keep_large_buffers_for_each_thread() {
    let d = temp("locals");
    fs::create_dir_all(d.join("c")).unwrap();
    fs::write(
        d.join("c/room.c"),
        "#include \"binx.h\"\n\nint64_t room_use(int64_t n) {\n    static __thread volatile unsigned char room[12 << 20];\n    room[n] = 1;\n    room[sizeof room - 1] = 2;\n    return room[n] + room[sizeof room - 1];\n}\n",
    )
    .unwrap();
    fs::write(
        d.join("app.bx"),
        "extern fn room_use(n: Int) -> Int\n\nfn use_it(n: Int, done: Channel[Int]) {\n  done.send(room_use(n))\n}\n\nfn main() {\n  let done: Channel[Int] = channel()\n  for n in 0..100 {\n    spawn use_it(n, done)\n  }\n\n  var sum = 0\n  for _ in 0..100 {\n    sum += done.receive() ?? 0\n  }\n  print(sum)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "--with-top", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", err(&o));
    for _ in 0..5 {
        let run = Command::new(d.join("app")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stderr), "");
        assert_eq!(String::from_utf8_lossy(&run.stdout), "300\n");
    }
    let _ = fs::remove_dir_all(&d);
}

/// A library's C may ignore the ends of other programs, or ask for them first. `command`
/// waited for ever, whatever its time limit.
#[test]
fn a_program_ends_for_command_whatever_c_code_does() {
    let d = temp("children");
    fs::create_dir_all(d.join("c")).unwrap();
    fs::write(
        d.join("c/ends.c"),
        "#include \"binx.h\"\n#include <errno.h>\n#include <signal.h>\n#include <sys/wait.h>\n\nint64_t ends_ignore(void) {\n    signal(SIGCHLD, SIG_IGN);\n    return 0;\n}\n\nint64_t ends_take(void) {\n    pid_t got;\n    do got = waitpid(-1, 0, 0);\n    while (got < 0 && errno == EINTR);\n    return got > 0 ? 1 : -errno;\n}\n",
    )
    .unwrap();
    fs::write(
        d.join("app.bx"),
        "import command\n\nextern fn ends_ignore() -> Int\n\nextern fn ends_take() -> Int\n\nfn main() -> ! {\n  let _ = ends_ignore()\n  let out = command.new(\"echo\").arg(\"hello\").within(5_000).run()\n  print(out.code, \" \", out.output().trim())\n  let other = command.new(\"sleep\").arg(\"0.2\").within(5_000).start()\n  print(ends_take())\n  print(other.wait().code)\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", err(&o));
    let mut run = Command::new(d.join("app"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if run.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = run.kill();
    let o = run.wait_with_output().unwrap();
    // Who asks first hears how it ended: the C code (1), or BinX (the C code finds no child).
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(
        said == "0 hello\n1\n255\n" || said == "0 hello\n-10\n0\n",
        "{said}"
    );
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
    // Without a path: this folder, as `binx test`.
    fs::write(d.join("b.bx"), messy).unwrap();
    fails_with(&binx(&d, &["fmt", "--check"]), 1, "1 file not formatted");
    assert!(binx(&d, &["fmt"]).status.success());
    assert!(binx(&d, &["fmt", "--check"]).status.success());
    fails_with(&binx(&d, &["fmt", "--chekc"]), 2, "no option `--chekc`");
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

/// `--fix` puts a calculation over several lines in parentheses, whatever is
/// in it, and the program does what it did.
#[test]
fn check_fix_writes_parentheses() {
    let d = temp("fix-split");
    let before = r#"fn find(id: Int) -> Int? {
  id > 1 ? id : none
}

fn main() {
  let price = 100
  let tax = 5
  let total = price * 2 +
    tax - // the discount
    30
  let same = (price + 1) *
    (tax +
      1)
  if total > 0 and
    not
      (same < 0) or
    tax == 0 {
    print("{total} {same}")
  }
  var n = find(1) ??
    find(2) ??
    0
  n += if tax > 1 and
    tax < 9 {
    let part = 10 -
      1
    part
  } else {
    0
  }
  let f = fn(x: Int) => x +
    1
  while n +
    1 < 20 {
    n = f(n) +
      -1 -
      -2
  }
  print(n)
}
"#;
    let after = r#"fn find(id: Int) -> Int? {
  id > 1 ? id : none
}

fn main() {
  let price = 100
  let tax = 5
  let total = (
    price * 2
    + tax // the discount
    - 30
  )
  let same = (
    (price + 1)
    * (tax +
      1)
  )
  if (
    total > 0
    and not
    (same < 0)
    or tax == 0
  ) {
    print("{total} {same}")
  }
"#;
    fs::write(d.join("app.bx"), before).unwrap();
    // `binx fmt` takes it as it is; a tidy file stays tidy.
    let o = binx(&d, &["fmt", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    let o = binx(&d, &["check", "app.bx"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("calculations without parentheses: run `binx check --fix app.bx`"),
        "{}",
        err(&o)
    );
    let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    let new = fs::read_to_string(d.join("app.bx")).unwrap();
    assert!(new.starts_with(after), "{new}");
    let o = binx(&d, &["fmt", "--check", "app.bx"]);
    assert!(o.status.success(), "{new}\n{}", err(&o));
    let o = binx(&d, &["run", "app.bx"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "175 606\n19\n",
        "{new}\n{}",
        err(&o)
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
        o.status.success() && err(&o).contains("nothing to fix"),
        "{}",
        err(&o)
    );
    // An import with a name of its own goes as a whole.
    let src = "import json as j\nimport math   as   m // for later\nimport time\n\nfn main() {\n  print(time.now_ms() > 0)\n}\n";
    fs::write(d.join("alias.bx"), src).unwrap();
    let o = binx(&d, &["check", "--fix", "--yes", "alias.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(d.join("alias.bx")).unwrap(),
        "import time\n\nfn main() {\n  print(time.now_ms() > 0)\n}\n"
    );
    // A name alone on its line goes with the comment beside it.
    fs::write(
        d.join("shapes.bx"),
        "let LIMIT = 5\n\nfn area(n: Int) -> Int {\n  n * n\n}\n",
    )
    .unwrap();
    let src = "import shapes.{\n  area, // in square metres\n  // the most\n  LIMIT,\n}\n\nfn main() {\n  print(\"{LIMIT}\")\n}\n";
    fs::write(d.join("listed.bx"), src).unwrap();
    let o = binx(&d, &["check", "--fix", "--yes", "listed.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(d.join("listed.bx")).unwrap(),
        src.replace("  area, // in square metres\n", "")
    );
    // A line with only a comment isn't a name that stays: an import without names was written.
    let src = "import shapes.{\n  /* areas */\n  area, // m2\n}\n\nfn main() {\n  print(1)\n}\n";
    fs::write(d.join("only.bx"), src).unwrap();
    binx(&d, &["check", "--fix", "--yes", "only.bx"]);
    let now = fs::read_to_string(d.join("only.bx")).unwrap();
    assert!(now == src || !now.contains("import"), "{now}");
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

/// Values can be linked without end: `dump` shows a number of them, the same
/// text from every back end.
#[test]
fn dump_shows_a_number_of_levels() {
    let d = temp("dumpdepth");
    fs::write(
        d.join("app.bx"),
        "type Node {
  n: Int
  next: Node?
}

type Folder {
  inside: Map[String, List[Folder]]
}

fn main() {
  var head: Node? = none
  var folder = Folder({})
  for i in 0..200_000 {
    head = Node(i, head)
    folder = Folder({\"Laval\": [folder]})
  }
  dump(head)
  dump(folder)
}
",
    )
    .unwrap();
    for (depth, brackets) in [("2", 2), ("", 100), ("1000", 1000)] {
        for (command, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
            let o = Command::new(env!("CARGO_BIN_EXE_binx"))
                .args([command, "app.bx"])
                .current_dir(&d)
                .env("BINX_LLVM", llvm)
                .env("BINX_DUMP_DEPTH", depth)
                .output()
                .unwrap();
            let e = err(&o);
            assert!(o.status.success(), "{command} {llvm}: {e}");
            let (nodes, folders) = e.split_once("\ndump at").unwrap();
            // The last node shown says it holds another.
            assert_eq!(nodes.matches("Node {").count(), brackets + 1, "{e}");
            assert_eq!(nodes.matches("Node { ... }").count(), 1, "{e}");
            assert_eq!(folders.matches("...").count(), 1, "{e}");
            if depth == "2" {
                assert_eq!(
                    e,
                    "dump at app.bx:17
  head = Node { n: 199999, next: Node { n: 199998, next: Node { ... } } }
dump at app.bx:18
  folder = Folder { inside: {\"Laval\": [...]} }
"
                );
            }
        }
    }
    let _ = fs::remove_dir_all(&d);
}

/// `--fix` never removes a line that could stop the program: it would run on
/// where it used to end.
#[test]
fn check_fix_keeps_what_can_stop_the_program() {
    let d = temp("fixpanic");
    let src = "fn div(n: Int, f: Float, price: Decimal, s: String) -> Int {
  let bad = 10 / n
  let sum = n + 1
  let minus = -n
  let shift = 1 << n
  let total = price * price
  let text = \"{n * 2}\"
  let list = [1, n - 1]
  var late = 0
  late = n * n
  let gone = 10 / 5 + 7 % 3
  let ten = 10
  let hundred = ten * 10
  let half = f / 0.0
  let name = s + \"!\"
  let small = n < 3 and not (n == 4)
  let mask = ~n & 0xFF | n << 3 ^ n +% 1
  let max = 9223372036854775807
  let more = max + 1
  let two = 2 /* over
    two lines */
  5
}

fn main() {
  print(div(0, 1.0, 1.5, \"a\"))
}
";
    fs::write(d.join("app.bx"), src).unwrap();
    let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
    // `late` and `two` are left to the person.
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains("its value calls a function or could stop the program"),
        "{}",
        err(&o)
    );
    assert_eq!(
        fs::read_to_string(d.join("app.bx")).unwrap(),
        "fn div(n: Int, f: Float, price: Decimal, s: String) -> Int {
  let _bad = 10 / n
  let _sum = n + 1
  let _minus = -n
  let _shift = 1 << n
  let _total = price * price
  let _text = \"{n * 2}\"
  let _list = [1, n - 1]
  var late = 0
  late = n * n
  let max = 9223372036854775807
  let _more = max + 1
  let two = 2 /* over
    two lines */
  5
}

fn main() {
  print(div(0, 1.0, 1.5, \"a\"))
}
"
    );
    let _ = fs::remove_dir_all(&d);
}

/// Names listed in an import's braces: `--fix` takes out the unused ones,
/// and the whole line when none is left.
#[test]
fn check_fix_names_in_braces() {
    let d = temp("fixnames");
    fs::create_dir_all(d.join("models")).unwrap();
    for (file, name) in [("order", "Order"), ("line", "Line"), ("city", "City")] {
        fs::write(
            d.join(format!("models/{file}.bx")),
            format!("type {name} {{\n  id: Int\n}}\n"),
        )
        .unwrap();
    }
    fs::create_dir_all(d.join("tools")).unwrap();
    for file in ["paint", "print", "tape"] {
        fs::write(
            d.join(format!("tools/{file}.bx")),
            "fn use_it() -> Int {\n  1\n}\n",
        )
        .unwrap();
    }
    fs::write(
        d.join("tools/tape.bx"),
        "type Reel {\n  id: Int\n}\n\ntype Tape {\n  id: Int\n}\n\nfn use_it() -> Int {\n  1\n}\n",
    )
    .unwrap();
    let fixed = |imports: &str, uses: &str| {
        let main = format!("{imports}\nfn main() {{\n  print(\"{{{uses}}}\")\n}}\n");
        fs::write(d.join("app.bx"), &main).unwrap();
        let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
        let now = fs::read_to_string(d.join("app.bx")).unwrap();
        let end = now.find("fn main").unwrap();
        (o.status.success(), now[..end].to_string(), err(&o))
    };
    let two = "Line(1).id + City(2).id";
    for (imports, uses, want) in [
        (
            "import models.{Order, Line, City}\n",
            two,
            "import models.{Line, City}\n\n",
        ),
        (
            "import models.{Line, Order, City}\n",
            two,
            "import models.{Line, City}\n\n",
        ),
        (
            "import models.{Line, City, Order}\n",
            two,
            "import models.{Line, City}\n\n",
        ),
        (
            "import models.{Order, Line, City}\n",
            "Line(1).id",
            "import models.{Line}\n\n",
        ),
        ("import models.{Order, City}\n", "1", ""),
        (
            "import models.{\n  Order,\n  Line,\n  City\n}\n",
            two,
            "import models.{\n  Line,\n  City\n}\n\n",
        ),
        (
            "import tools.{paint, tape, print}\n",
            "tape.use_it()",
            "import tools.{tape}\n\n",
        ),
        // The file of a name can be used without it: it stays imported.
        (
            "import tools.tape.{use_it, Reel}\n",
            "tape.use_it()",
            "import tools.tape\n\n",
        ),
        (
            "import tools.tape.{use_it, Reel}\n",
            "tape.use_it() + Reel(1).id",
            "import tools.tape.{Reel}\n\n",
        ),
        (
            "import tools.{Tape, paint}\n",
            "tape.use_it() + paint.use_it()",
            "import tools.{tape, paint}\n\n",
        ),
        ("import time.{Time}\n", "time.now_ms()", "import time\n\n"),
    ] {
        let (ok, now, said) = fixed(imports, uses);
        assert!(ok, "{imports}{said}");
        assert_eq!(now, want, "{imports}");
    }
    // Whose comment is it? That one is left to the person.
    let list = "import models.{\n  Order, Line, // the old ones\n  City\n}\n";
    let (ok, now, said) = fixed(list, two);
    assert!(!ok && said.contains("remove `Order`"), "{said}");
    assert_eq!(now, format!("{list}\n"));
    let _ = fs::remove_dir_all(&d);
}

/// A package's module and its test file have no `main`: `--fix` checks them
/// as `binx check` does (through a wrapper, or with the tests' `main`), and
/// never writes either.
#[test]
fn check_fix_without_main() {
    let d = temp("fixlib");
    fs::write(d.join("binx.json"), "{\n  \"name\": \"orders\"\n}\n").unwrap();
    fs::write(
        d.join("orders.bx"),
        "fn count(xs: List[Int]) -> Int {\n  let spare = 3\n  xs.len()\n}\n",
    )
    .unwrap();
    let test = "import orders\n\nfn test_count() {\n  let unused = 1\n  assert_eq(orders.count([1]), 1)\n}\n";
    fs::write(d.join("orders_test.bx"), test).unwrap();

    let o = binx(&d, &["check", "--fix", "--yes", "orders.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(d.join("orders.bx")).unwrap(),
        "fn count(xs: List[Int]) -> Int {\n  xs.len()\n}\n"
    );
    let o = binx(&d, &["check", "--fix", "--yes", "orders_test.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(d.join("orders_test.bx")).unwrap(),
        "import orders\n\nfn test_count() {\n  assert_eq(orders.count([1]), 1)\n}\n"
    );
    // Neither the wrapper nor the tests' `main` was written.
    assert!(!d.join("__binx_check__.bx").exists());
    let o = binx(&d, &["check", "--fix", "orders.bx"]);
    assert!(err(&o).contains("nothing to fix"), "{}", err(&o));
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

/// A result whose value has no box in memory is shown with its `ok` all the
/// same, by every engine.
#[test]
fn dump_shows_the_ok_of_every_result() {
    let d = std::path::Path::new("tests/shown");
    let want = fs::read_to_string(d.join("results.txt")).unwrap();
    for (cmd, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args([cmd, "results.bx"])
            .current_dir(d)
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        assert_eq!(err(&o), want, "binx {cmd}, BINX_LLVM={llvm}");
    }
}

/// `--like-c` (experimental): same results as a normal build, the
/// note on stderr, and a clear message when a process runs out of its
/// fixed stack (built without LLVM, which would turn the recursion into a loop).
#[test]
fn like_c() {
    let d = temp("bare");
    fs::write(
        d.join("app.bx"),
        "fn fib(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  fib(n - 1) + fib(n - 2)\n}\n\nfn main() {\n  let marks = List.filled(10, true)\n  print(fib(25), marks.len())\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "--like-c", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "7502510\n");
    assert!(
        err(&o).is_empty() || !err(&o).contains("panic"),
        "{}",
        err(&o)
    );
    let o = binx(&d, &["build", "--like-c", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("note: built with --like-c"), "{}", err(&o));
    let run = Command::new(d.join("app")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7502510\n");

    fs::write(
        d.join("deep.bx"),
        "fn down(n: Int) -> Int {\n  if n == 0 {\n    return 0\n  }\n  down(n - 1) + 1\n}\n\nfn main() {\n  print(down(100_000_000))\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "--like-c", "deep.bx"])
        .current_dir(&d)
        .env("BINX_LLVM", "0")
        .output()
        .unwrap();
    fails_with(&o, 1, "ran out of its fixed 8 MB stack");

    // The old name says where it went.
    let o = binx(&d, &["run", "--bare-metal", "app.bx"]);
    fails_with(&o, 1, "`--bare-metal` is now `--like-c`");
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
        out.contains("It passes with --unchecked only because that turns off the check"),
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

/// On a Linux without clang 15 or newer, `binx build` works and says, once,
/// what installing it would give.
#[cfg(target_os = "linux")]
#[test]
fn a_missing_clang_is_said_once() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("noclang");
    fs::write(d.join("app.bx"), "fn main() {\n  print(\"hi\")\n}\n").unwrap();
    let cases = [
        ("exit 127", Some("there is no clang")),
        (
            "echo 'Debian clang version 14.0.6'",
            Some("older than version 15"),
        ),
        ("echo 'clang version 19.1.0'", None),
    ];
    for (k, (script, says)) in cases.iter().enumerate() {
        // A `clang` of ours, found before the system's.
        let bin = d.join(format!("bin{k}"));
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("clang"), format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(bin.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let build = || {
            let o = Command::new(env!("CARGO_BIN_EXE_binx"))
                .args(["build", "app.bx", "-o", "app"])
                .current_dir(&d)
                .env("PATH", &path)
                .env("BINX_HOME", d.join(format!("home{k}")))
                .env_remove("BINX_CLANG")
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", err(&o));
            let run = Command::new(d.join("app")).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&run.stdout), "hi\n");
            err(&o)
        };
        let first = build();
        match says {
            Some(s) => assert!(first.contains(s) && first.contains("BINX_CLANG"), "{first}"),
            None => assert!(!first.contains("clang"), "{first}"),
        }
        let second = build();
        assert!(!second.contains("clang"), "said twice: {second}");
    }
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
        // A dynamically linked ELF names its loader in a PT_INTERP (type 3)
        // program header; a static one has none. Any processor.
        let elf = fs::read(d.join("app")).unwrap();
        let u = |at: usize, n: usize| {
            elf[at..at + n]
                .iter()
                .rev()
                .fold(0u64, |v, b| v << 8 | *b as u64) as usize
        };
        let (phoff, phsize, phnum) = (u(0x20, 8), u(0x36, 2), u(0x38, 2));
        let has_interp = (0..phnum).any(|i| u(phoff + i * phsize, 4) == 3);
        assert_eq!(!has_interp, want_static, "args {args:?}");
        // A --system-libc build says which glibc it needs; a static one is silent.
        let note = err(&o).contains("this program needs glibc 2.");
        assert_eq!(note, !want_static, "args {args:?}: {}", err(&o));
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A gzip member holding `data` in one stored (uncompressed) block.
fn stored_member(data: &[u8]) -> Vec<u8> {
    let mut g = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1];
    let n = data.len() as u16;
    g.extend(n.to_le_bytes());
    g.extend((!n).to_le_bytes());
    g.extend(data);
    g.extend(crc32(data).to_le_bytes());
    g.extend((data.len() as u32).to_le_bytes());
    g
}

/// `fs` reads gzip as it streams (several members, compressed and stored
/// blocks), reports damaged data and missing files clearly, `env.load()`
/// reads `.env` without overriding the real environment, and `os` gives
/// the arguments and the exit status.
#[test]
fn files_env_and_args() {
    let d = temp("files");
    let text: String = (0..300)
        .map(|i| {
            format!(
                "@read{i} Montreal\nACGT{}\n+\nIIII{}\n",
                "GATC".repeat(i % 9),
                "IIII".repeat(i % 9)
            )
        })
        .collect();
    let (a, b) = text.as_bytes().split_at(text.len() / 2);
    fs::write(d.join("a.txt"), a).unwrap();
    // The first half compressed by the system's gzip, the second stored.
    let gz = Command::new("gzip")
        .args(["-9", "-c", "a.txt"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(gz.status.success());
    let mut whole = gz.stdout.clone();
    whole.extend(stored_member(b));
    fs::write(d.join("reads.fq.gz"), &whole).unwrap();
    let mut damaged = whole.clone();
    // The first member's checksum (the 8 bytes before its end: CRC, size).
    damaged[gz.stdout.len() - 8] ^= 0x10;
    fs::write(d.join("damaged.gz"), &damaged).unwrap();
    fs::write(d.join("cut.gz"), &whole[..whole.len() - 10]).unwrap();
    fs::write(
        d.join(".env"),
        "# settings\nCITY=Montreal\nexport GREETING=\"bonjour\\nmonde\"   # a comment\nQUOTED='a # b'\nTRAIL=value # a comment\nKEPT=from-file\n",
    )
    .unwrap();
    fs::write(d.join("bad.env"), "CITY=Laval\nthis line is wrong\n").unwrap();
    fs::write(
        d.join("app.bx"),
        r#"import fs
import env
import os

fn count(path: String) -> Int! {
  let f = fs.open(path)?
  var n = 0
  while true {
    match f.read_line()? {
      some(_) -> n += 1
      none -> break
    }
  }
  f.close()?
  n
}

fn show(label: String, r: Int!) {
  match r {
    ok(n) -> print("{label}: {n}")
    err(e) -> print("{label}: {e.message}")
  }
}

fn main() {
  let args = os.args()
  print("args: {args.len()} {args[0]} {args[1]}")
  print("cores: {os.cores()}")
  match fs.open("reads.fq.gz") {
    ok(g) -> {
      match g.seek(10) {
        ok -> print("seek in gzip?")
        err(e) -> print(e.message)
      }
    }
    err(e) -> print(e.message)
  }
  show("lines", count("reads.fq.gz"))
  match fs.read("reads.fq.gz") {
    ok(t) -> print("bytes: {t.len()}")
    err(e) -> print(e.message)
  }
  show("damaged", count("damaged.gz"))
  show("cut", count("cut.gz"))
  show("missing", count("nope.gz"))
  match env.load() {
    ok -> print("loaded")
    err(e) -> print(e.message)
  }
  print(env.get("CITY") ?? "-")
  print(env.get("GREETING") ?? "-")
  print(env.get("QUOTED") ?? "-")
  print(env.get("TRAIL") ?? "-")
  print(env.get("KEPT") ?? "-")
  print(env.get("NOT_SET_ANYWHERE") ?? "unset")
  match env.load_file("bad.env") {
    ok -> print("loaded bad?")
    err(e) -> print(e.message)
  }
  match fs.remove_all(".") {
    ok -> print("removed .?")
    err(e) -> print(e.message)
  }
  os.exit(3)
  print("not reached")
}
"#,
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "app.bx", "first arg", "--two"])
        .current_dir(&d)
        .env("KEPT", "from-environment")
        .env("BINX_WORKERS", "3")
        .env_remove("CITY")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", err(&o));
    let lines = text.lines().count();
    let want = format!(
        "args: 2 first arg --two\n\
         cores: 3\n\
         a gzip file can only be read from its start\n\
         lines: {lines}\n\
         bytes: {}\n\
         damaged: could not read \"damaged.gz\": its checksum doesn't match: the data is damaged\n\
         cut: could not read \"cut.gz\": the file ends too early (it is truncated)\n\
         missing: could not open \"nope.gz\": no such file or folder\n\
         loaded\n\
         Montreal\n\
         bonjour\nmonde\n\
         a # b\n\
         value\n\
         from-environment\n\
         unset\n\
         bad.env line 2: expected NAME=value\n\
         could not remove \".\": refusing to remove this path\n",
        text.len()
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout), want);
    assert!(d.join("app.bx").exists());
}

/// Builds `src` as `name` in `d` and starts it, with its output in a pipe.
fn start(d: &Path, name: &str, src: &str) -> std::process::Child {
    fs::write(d.join(format!("{name}.bx")), src).unwrap();
    let o = binx(d, &["build", &format!("{name}.bx"), "-o", name]);
    assert!(o.status.success(), "{}", err(&o));
    Command::new(d.join(name))
        .current_dir(d)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn signal(child: &std::process::Child, sig: &str) {
    let ok = Command::new("kill")
        .args([&format!("-{sig}"), &child.id().to_string()])
        .status()
        .unwrap();
    assert!(ok.success());
}

/// Connects to `port`, retrying while the server starts.
fn connect(port: u16) -> std::net::TcpStream {
    for _ in 0..200 {
        if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            return s;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the server on port {port} didn't start");
}

fn finish(child: std::process::Child) -> (Option<i32>, String, String) {
    let o = child.wait_with_output().unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// `http.serve` shuts down gracefully on SIGTERM (the request in progress
/// is answered, new connections are refused, `serve` returns), `Immediate`
/// stops at once, `os.signals()` delivers signals as messages, and a second
/// Ctrl+C always stops the program.
#[test]
fn signals_and_graceful_shutdown() {
    use std::io::{Read, Write};
    let d = temp("signals");
    let slow = "import http\nimport time\n\nfn route(req: http.Request) -> http.Response {\n  time.sleep(800)\n  http.text(\"done {req.path}\")\n}\n\n";

    // Graceful (the default).
    let port = 18000 + (std::process::id() % 1000) as u16 * 2;
    let srv = start(
        &d,
        "graceful",
        &format!("{slow}fn main() -> ! {{\n  http.serve({port}, route)?\n  print(\"server stopped cleanly\")\n}}\n"),
    );
    let mut c = connect(port);
    c.write_all(b"GET /montreal HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    signal(&srv, "TERM");
    // It stops accepting at once (a busy machine takes a little longer), and
    // before the request in progress has its answer.
    c.set_nonblocking(true).unwrap();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(
            c.peek(&mut [0]).is_err(),
            "a new connection was accepted while shutting down"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    c.set_nonblocking(false).unwrap();
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("done /montreal"), "{answer}");
    assert!(answer.contains("Connection: close"), "{answer}");
    let (code, out, errs) = finish(srv);
    assert_eq!(code, Some(0), "{errs}");
    assert_eq!(out, "server stopped cleanly\n");

    // Immediate.
    let port = port + 1;
    let srv = start(
        &d,
        "immediate",
        &format!("{slow}fn main() -> ! {{\n  http.serve_with({port}, route, http.Immediate)?\n  print(\"not reached\")\n}}\n"),
    );
    // An answer first: until it accepts connections, a server may not listen
    // for signals yet, and TERM simply ends it.
    let mut first = connect(port);
    first
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    first.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("done /"), "{answer}");
    let mut c = connect(port);
    c.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    signal(&srv, "TERM");
    let (code, out, _) = finish(srv);
    assert_eq!(code, Some(143));
    assert_eq!(out, "");
    let mut answer = String::new();
    let _ = c.read_to_string(&mut answer);
    assert!(!answer.contains("done"), "{answer}");

    // os.signals(), then a second Ctrl+C during a slow cleanup.
    let mut p = start(
        &d,
        "listen",
        "import os\nimport time\n\nfn main() {\n  let stop = os.signals()\n  print(\"ready\")\n  match stop.receive() {\n    some(sig) -> print(\"got {sig}\")\n    none -> {}\n  }\n  match stop.receive() {\n    some(sig) -> print(\"got {sig}, cleaning up\")\n    none -> {}\n  }\n  time.sleep(10000)\n  print(\"not reached\")\n}\n",
    );
    let mut out = std::io::BufReader::new(p.stdout.take().unwrap());
    for (line, next) in [
        ("ready\n", "HUP"),
        ("got HUP\n", "INT"),
        ("got INT, cleaning up\n", "INT"),
    ] {
        let mut got = String::new();
        std::io::BufRead::read_line(&mut out, &mut got).unwrap();
        assert_eq!(got, line);
        // (Two within a tenth of a second are one stop: runtime/signal.c.)
        std::thread::sleep(std::time::Duration::from_millis(150));
        signal(&p, next);
    }
    let (code, _, errs) = finish(p);
    assert_eq!(code, Some(130), "{errs}");
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "");
    assert!(errs.contains("second stop signal: stopping now"), "{errs}");
}

/// Loops in functions that also print are compiled by LLVM on their own
/// (src/outline.rs), and the checks that can be tested once before a loop
/// are (`range_loop`): the outputs alone wouldn't show if either stopped
/// happening, so this looks at the LLVM code itself.
#[test]
fn loops_outlined_and_guarded() {
    let d = temp("outline");
    fs::copy("examples/outlined_loops.bx", d.join("app.bx")).unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success(), "{}", err(&o));
    let Ok(ir) = fs::read_to_string(d.join("app.ll")) else {
        // No clang here (some Linux systems): everything stays on BinX's
        // own back end, which tests/examples.rs covers.
        assert!(!cfg!(target_os = "macos"), "macOS always has clang");
        skip("clang", "no clang here: nothing went through LLVM");
        let _ = fs::remove_dir_all(&d);
        return;
    };
    for f in [
        "bases$loop0",
        "histogram$loop0",
        "kmers$loop0",
        "kmers$loop1",
        "scan$loop0",
        "scan$loop1",
        "table$loop0",
    ] {
        assert!(
            ir.contains(&format!("@bxl_0{f}(ptr %env)")),
            "{f} not outlined"
        );
    }
    // A quick copy, behind its test, for each loop with checks to move:
    // bases, histogram, kmers (2), scan's byte sum, and table's rows.
    let fast = ir.lines().filter(|l| l.starts_with("fast")).count();
    assert!(fast >= 6, "only {fast} guarded loops");
    let run = Command::new(d.join("app")).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        fs::read_to_string("examples/outlined_loops.out").unwrap()
    );
    let _ = fs::remove_dir_all(&d);
}

/// A tally list's `+= 1` has no overflow check (see `tally_ids` in
/// src/llvm.rs); a list that isn't one keeps it.
#[test]
fn tally_lists_skip_only_their_overflow_check() {
    let d = temp("tally");
    fs::copy("examples/tally.bx", d.join("app.bx")).unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success(), "{}", err(&o));
    let Ok(ir) = fs::read_to_string(d.join("app.ll")) else {
        assert!(!cfg!(target_os = "macos"), "macOS always has clang");
        skip("clang", "no clang here: nothing went through LLVM");
        let _ = fs::remove_dir_all(&d);
        return;
    };
    let body = |f: &str| -> String {
        let start = ir
            .find(&format!("@bxl_0{f}("))
            .unwrap_or_else(|| panic!("{f} not compiled by LLVM"));
        let end = start + ir[start..].find("\n}\n").unwrap();
        ir[start..end].to_string()
    };
    let checked = |b: &str| {
        b.lines()
            .filter(|l| l.contains("sadd.with.overflow.i64(") && l.trim_end().ends_with(", i64 1)"))
            .count()
    };
    assert_eq!(
        checked(&body("histogram")),
        0,
        "histogram's counts are a tally list"
    );
    assert!(
        checked(&body("shifted")) >= 1,
        "shifted sets an item: its + 1 stays checked"
    );
    let run = Command::new(d.join("app")).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        fs::read_to_string("examples/tally.out").unwrap()
    );
    let _ = fs::remove_dir_all(&d);
}

/// A loop of Decimal arithmetic is compiled by LLVM, with the values in
/// registers: no call to the runtime's `bx_dec_add`, `bx_dec_mul`, ...
/// (only to the rare-case `_v` helpers), and the same output.
#[test]
fn decimal_loops_compile_inline() {
    let d = temp("decloops");
    fs::copy("examples/decimal_loops.bx", d.join("app.bx")).unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success(), "{}", err(&o));
    let Ok(ir) = fs::read_to_string(d.join("app.ll")) else {
        assert!(!cfg!(target_os = "macos"), "macOS always has clang");
        skip("clang", "no clang here: nothing went through LLVM");
        let _ = fs::remove_dir_all(&d);
        return;
    };
    assert!(
        ir.contains("main$loop0"),
        "the invoice loop isn't compiled by LLVM"
    );
    let asm = fs::read_to_string(d.join("app.s")).unwrap();
    // (`round` is still called by the last `print`, outside any loop.)
    for f in [
        "bx_dec_add",
        "bx_dec_sub",
        "bx_dec_mul",
        "bx_dec_div",
        "bx_dec_cmp",
    ] {
        assert!(
            !asm.contains(&format!("_{f}\n")) && !asm.contains(&format!("{f}@PLT")),
            "the loops still call {f}"
        );
    }
    let run = Command::new(d.join("app")).output().unwrap();
    let want = fs::read_to_string("examples/decimal_loops.out").unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), want);
    let _ = fs::remove_dir_all(&d);
}

/// A small innermost loop's time-sliced copy (the one that runs past 64
/// turns) is unrolled 8 times; a big body isn't. Results stay the same at
/// every length: under a chunk, around its 4096 turns, past it.
#[test]
fn time_sliced_loops_unroll_small_bodies() {
    let d = temp("unroll");
    fs::write(
        d.join("app.bx"),
        r#"# Time-sliced loops with small bodies are unrolled; results must not change
# at any length: shorter than a chunk, around a chunk's 4096, past it.
fn main() {
  var xs = List.filled(10003, 0)
  for i in 0..xs.len() {
    xs[i] = i % 5
  }
  for n in [5, 64, 65, 4095, 4096, 4097, 10003] {
    var t = 0
    for i in 0..n {
      if xs[i] == 3 {
        t += i
      } else {
        t += 1
      }
    }
    var u = 0
    for i in 0..n {
      u += xs[i]
      u += xs[i] + 1
      u += xs[i] + 2
      u += xs[i] + 3
      u += xs[i] + 4
      u += xs[i] + 5
      u += xs[i] + 6
      u += xs[i] + 7
      u += xs[i] + 8
      u += xs[i] + 9
      u += xs[i] + 10
      u += xs[i] + 11
      u += xs[i] + 12
      u += xs[i] + 13
      u += xs[i] + 14
      u += xs[i] + 15
      u += xs[i] + 16
    }
    print("{n}: {t} {u}")
  }
}
"#,
    )
    .unwrap();
    let o = binx(&d, &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success(), "{}", err(&o));
    let want = "5: 7 850\n64: 480 10846\n65: 481 11050\n4095: 1680588 696150\n4096: 1680589 696286\n4097: 1680590 696439\n10003: 10009003 1700459\n";
    let run = Command::new(d.join("app")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), want);
    let Ok(ir) = fs::read_to_string(d.join("app.ll")) else {
        assert!(!cfg!(target_os = "macos"), "macOS always has clang");
        skip("clang", "no clang here: nothing went through LLVM");
        let _ = fs::remove_dir_all(&d);
        return;
    };
    // Each loop's hint, by the function it's in.
    let hinted: Vec<String> = ir
        .lines()
        .filter(|l| l.ends_with(", !15}") && l.contains("= distinct !{"))
        .map(|l| l.split(' ').next().unwrap().to_string())
        .collect();
    let funcs: Vec<&str> = ir.split("\ndefine ").skip(1).collect();
    let uses = |f: &str| {
        hinted
            .iter()
            .any(|m| f.contains(&format!("!llvm.loop {m}\n")))
    };
    let small: Vec<bool> = funcs.iter().map(|f| uses(f)).collect();
    // loop0 fills the list, loop1 is the small loop, loop2 the big one.
    assert_eq!(small, [true, true, false], "unroll hints: {small:?}");
    // The program is the same with the native back end.
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "app.bx"])
        .env("BINX_LLVM", "0")
        .current_dir(&d)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), want);
    let _ = fs::remove_dir_all(&d);
}

/// `fn main() -> !`: a failure that reaches `main` prints `error: message`
/// and exits with the code for its kind, natively and in the interpreter;
/// what was written before is kept, and a main that finishes exits 0.
#[test]
fn a_failing_main_exits_with_the_code_for_its_kind() {
    let d = temp("failing-main");
    let kinds = [
        ("NotFound", 66),
        ("Invalid", 65),
        ("Unauthorized", 77),
        ("Forbidden", 77),
        ("Conflict", 75),
        ("Unavailable", 69),
        ("Failed", 1),
    ];
    for (kind, code) in kinds {
        let src = format!(
            "fn step(n: Int) -> Int! {{\n  if n > 1 {{\n    return {kind}(\"step {{n}} went wrong\")\n  }}\n  n\n}}\n\nfn main() -> ! {{\n  print(\"before\")\n  let a = step(1)\n  let b = step(a + 1)\n  print(\"not reached {{b}}\")\n}}\n"
        );
        fs::write(d.join("main.bx"), src).unwrap();
        for mode in ["run", "interp"] {
            let o = binx(&d, &[mode, "main.bx"]);
            assert_eq!(o.status.code(), Some(code), "{kind} in {mode}: {}", err(&o));
            assert_eq!(
                String::from_utf8_lossy(&o.stdout),
                "before\n",
                "{kind} in {mode}"
            );
            assert!(
                err(&o).contains("error: step 2 went wrong"),
                "{kind} in {mode}: {}",
                err(&o)
            );
        }
    }
    fs::write(
        d.join("main.bx"),
        "fn main() -> ! {\n  print(\"fine\")\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["run", "main.bx"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "fine\n");
    let _ = fs::remove_dir_all(&d);
}

/// The report follows an `Error` that a function gives back: one it caught,
/// one it makes itself, and one somebody else made.
#[test]
fn check_failures_follows_an_error_given_back() {
    let d = temp("failures-back");
    let text = r#"fn find(id: Int) -> Int! {
  if id < 0 {
    return Invalid("ids are positive")
  }
  id
}

fn again(id: Int) -> Int! {
  let n = find(id) catch e {
    print(e.message)
    return e
  }
  n
}

fn matched(id: Int) -> Int! {
  match find(id) {
    ok(n) -> n
    err(e) -> {
      print(e.message)
      return e
    }
  }
}

fn only(id: Int) -> Int! {
  find(id) catch NotFound(e) {
    return id > 5 ? Conflict("taken") : e
  }
}

fn lost(host: String) -> Error {
  Unavailable("{host} is gone")
}

fn ask(host: String) -> Int! {
  if host == "" {
    return lost(host)
  }
  5
}

fn main() {
  print((again(1) ?? 0) + (matched(1) ?? 0) + (only(1) ?? 0) + (ask("a") ?? 0))
}
"#;
    fs::write(d.join("main.bx"), text).unwrap();
    let o = binx(&d, &["check", "--failures", "main.bx"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    for want in [
        "again    can fail           Invalid  (from find, line 9)",
        "matched  can fail           Invalid  (from find, line 17)",
        "only     can fail           Invalid  (from find, line 27)",
        "         can fail           Conflict  (line 28)",
        "ask      can fail           some other failure  (line 38)",
        "5 function(s) can fail",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    assert!(!out.contains("lost"), "it gives a value:\n{out}");
}

/// Found by a hunt: a call like `rule.test(5)` was listed as a function of the
/// program, `call$12`; and `binx explain` showed an entry about something else as
/// if it were the answer.
#[test]
fn nothing_made_inside_is_named_and_a_guess_is_called_one() {
    let d = temp("inside");
    fs::write(
        d.join("main.bx"),
        "type Rule {\n  test: fn(Int) -> Int!\n}\n\nfn strict(n: Int) -> Int! {\n  if n < 0 {\n    return Invalid(\"no\")\n  }\n  n\n}\n\nfn main() -> ! {\n  let rule = Rule(strict)\n  print(rule.test(5))\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["check", "--failures", "main.bx"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(text.contains("strict") && !text.contains("call$"), "{text}");

    let says = |query: &str| {
        let o = binx(&d, &["explain", query]);
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert!(
        says("this ends the whole program, and this is a critical program")
            .starts_with("No entry has this message. The closest one")
    );
    assert!(!says("a closure can't change `count`").contains("No entry has this message"));
}

/// `binx check --failures`: what each function can fail with and from
/// where, what is handled, what reaches `fn main() -> !`; `--strict` fails
/// when something can stop the program; `--since` shows what a change added.
#[test]
fn check_failures_reports_where_failures_go() {
    let d = temp("failures");
    let v1 = "type Order {\n  id: Int\n}\n\nfn find(id: Int) -> Order! {\n  if id < 0 {\n    return Invalid(\"ids are positive\")\n  }\n  if id > 99 {\n    return NotFound(\"order {id}\")\n  }\n  Order(id)\n}\n\nfn total(id: Int) -> Int! {\n  let o = find(id) catch NotFound {\n    return 0\n  }\n  o.id\n}\n\nfn main() {\n  print(total(5) ?? 0)\n}\n";
    fs::write(d.join("main.bx"), v1).unwrap();
    let o = binx(&d, &["check", "--failures", "main.bx"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    for want in [
        "find    can fail           Invalid  (line 7)",
        "        can fail           NotFound  (line 10)",
        "total   can fail           Invalid  (from find, line 16)",
        "        handled            NotFound  (catch from find, line 16)",
        "main    handled            Invalid  (?? from total, line 23)",
        "2 function(s) can fail; 2 place(s) handle a failure; nothing can stop the program.",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    let o = binx(&d, &["check", "--failures", "--strict", "main.bx"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));

    // A failing main: what reaches it stops the program, and --strict says no.
    let v2 = v1.replace(
        "fn main() {\n  print(total(5) ?? 0)\n}",
        "fn main() -> ! {\n  print(total(5))\n}",
    );
    fs::write(d.join("main.bx"), &v2).unwrap();
    let o = binx(&d, &["check", "--failures", "main.bx"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        out.contains("main    stops the program  Invalid  (from total, line 23)"),
        "{out}"
    );
    assert!(out.contains("Invalid can stop the program"), "{out}");
    fails_with(
        &binx(&d, &["check", "--failures", "--strict", "main.bx"]),
        1,
        "failures can stop the program",
    );
    fails_with(
        &binx(&d, &["check", "--strict", "main.bx"]),
        2,
        "go with `--failures`",
    );

    // --since: what changed since a git revision.
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&d)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
    };
    if git(&["--version"]).is_ok_and(|o| o.status.success()) {
        fs::write(d.join("main.bx"), v1).unwrap();
        git(&["init", "-q"]).unwrap();
        git(&["add", "main.bx"]).unwrap();
        git(&["commit", "-q", "-m", "v1"]).unwrap();
        git(&["tag", "v1"]).unwrap();
        let v3 = v1.replace(
            "  Order(id)\n}",
            "  if id == 13 {\n    return Unavailable(\"database restarting\")\n  }\n  Order(id)\n}",
        );
        fs::write(d.join("main.bx"), v3).unwrap();
        let o = binx(&d, &["check", "--failures", "--since", "v1", "main.bx"]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(out.contains("Since v1:"), "{out}");
        assert!(
            out.contains("find  can now fail with Unavailable (line 13)"),
            "{out}"
        );
        assert!(
            out.contains("total  can now fail with Unavailable (from find, line 19)"),
            "{out}"
        );
        fails_with(
            &binx(
                &d,
                &["check", "--failures", "--since", "no-such-tag", "main.bx"],
            ),
            1,
            "--since no-such-tag",
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// `binx check` on a file without `main`: a module is checked as a library
/// (its functions aren't "unused": they're what it offers), a test file with
/// the `main` that `binx test` gives it; errors point into the file itself.
#[test]
fn check_a_module_or_a_test_file_without_main() {
    let d = temp("check-module");
    fs::write(
        d.join("pricing.bx"),
        "fn total(a: Int, b: Int) -> Int {\n  a + b\n}\n\nfn twice(a: Int) -> Int {\n  total(a, a)\n}\n",
    )
    .unwrap();
    fs::write(
        d.join("pricing_test.bx"),
        "import pricing\n\nfn test_total() {\n  assert_eq(pricing.total(1, 2), 3)\n}\n",
    )
    .unwrap();
    for f in ["pricing.bx", "pricing_test.bx"] {
        let o = binx(&d, &["check", f]);
        assert!(o.status.success(), "{f}: {}", err(&o));
        assert!(err(&o).contains(&format!("ok: {f}")), "{}", err(&o));
    }
    fs::write(d.join("broken.bx"), "fn bad() -> Int {\n  \"text\"\n}\n").unwrap();
    let o = binx(&d, &["check", "broken.bx"]);
    fails_with(&o, 1, "broken.bx:2:3");
    // A module's own unused import is still reported.
    fs::write(
        d.join("extra.bx"),
        "import math\n\nfn one() -> Int {\n  1\n}\n",
    )
    .unwrap();
    let o = binx(&d, &["check", "extra.bx"]);
    fails_with(&o, 1, "math");
    let _ = fs::remove_dir_all(&d);
}

/// `binx report`: the setup for a bug report, and the note every built
/// program carries about how it was built.
#[test]
fn report_info_and_build_notes() {
    let dir = temp("report");
    fs::write(
        dir.join("binx.json"),
        "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\",\n  \"build\": {\"profile\": \"rust\"}\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.bx"),
        "fn main() {\n  print(\"Bonjour Montreal\")\n}\n",
    )
    .unwrap();

    let o = binx(&dir, &["report", "--info"]);
    assert!(o.status.success(), "{}", err(&o));
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    for want in [
        "- binx: binx ",
        "edition 2027",
        "- system: ",
        "- C compiler (cc): ",
        "- project: shop, edition 2027, build {\"profile\":\"rust\"}",
    ] {
        assert!(text.contains(want), "expected {want:?} in:\n{text}");
    }
    // The home folder is written as `~`.
    if let Ok(home) = std::env::var("HOME") {
        assert!(!text.contains(&format!("{home}/")), "{text}");
    }

    // A program built with the defaults, and one with other settings.
    assert!(binx(
        &dir,
        &["build", "--profile", "safe", "main.bx", "-o", "plain"]
    )
    .status
    .success());
    assert!(
        binx(&dir, &["build", "--unchecked", "main.bx", "-o", "fast"])
            .status
            .success()
    );
    let note = |p: &str| {
        let o = binx(&dir, &["report", "--info", p]);
        assert!(o.status.success(), "{}", err(&o));
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .last()
            .unwrap_or("")
            .to_string()
    };
    let plain = note("plain");
    assert!(
        plain.starts_with("- program plain: built by binx "),
        "{plain}"
    );
    assert!(!plain.contains("--unchecked"), "{plain}");
    let fast = note("fast");
    assert!(
        fast.contains("--unchecked") && fast.contains("profile rust"),
        "{fast}"
    );
    // The note doesn't change what the program does.
    let run = Command::new(dir.join("plain")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Bonjour Montreal\n");

    // A file binx didn't build, and wrong arguments.
    fs::write(dir.join("other"), "not a program").unwrap();
    assert!(note("other").contains("no binx note"));
    fails_with(&binx(&dir, &["report", "--nope"]), 1, "takes `--info`");
    fails_with(
        &binx(&dir, &["report", "--info", "missing"]),
        1,
        "cannot read missing",
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `binx explain`: an error from the errors page, by its message or part of it.
#[test]
fn explain_errors() {
    let dir = temp("explain");
    let out = |args: &[&str]| {
        let o = binx(&dir, args);
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            err(&o),
        )
    };
    // The whole message, with your own name in it: the page's example.
    let (code, text, _) = out(&["explain", "error: a closure can't change `count`: it works on its own copy, made when the closure was created"]);
    assert_eq!(code, Some(0));
    assert!(text.starts_with("a closure can't change total"), "{text}");
    assert!(
        text.contains("This program:") && text.contains("gives:") && text.contains("= help:"),
        "{text}"
    );
    // A name typed without backquotes picks that entry.
    let (_, text, _) = out(&[
        "explain",
        "time.zone",
        "is",
        "missing",
        "its",
        "parentheses",
    ]);
    assert!(
        text.starts_with("time.zone is missing its parentheses"),
        "{text}"
    );
    assert!(text.contains("Also close"), "{text}");
    // Every entry, by group.
    let (code, text, _) = out(&["explain", "--list"]);
    assert_eq!(code, Some(0));
    assert!(
        text.contains("\nClosures\n") && text.lines().count() > 300,
        "{}",
        text.lines().count()
    );
    // Nothing like it, and nothing asked.
    let (code, _, e) = out(&["explain", "flux capacitor"]);
    assert_eq!(code, Some(1));
    assert!(
        e.contains("no error matches \"flux capacitor\"") && e.contains("--list"),
        "{e}"
    );
    fails_with(&binx(&dir, &["explain"]), 2, "needs an error message");
    // Errors in a pipe or a file don't get the hint (it's for people).
    fs::write(dir.join("c.bx"), "fn main() {\n  print \"a\"\n}\n").unwrap();
    assert!(!err(&binx(&dir, &["check", "c.bx"])).contains("binx explain"));
    let _ = fs::remove_dir_all(&dir);
}

/// `binx repl` fed from a pipe: values, statements, declarations, errors
/// that leave the session as it was, and commands.
#[test]
fn repl_session() {
    use std::io::Write as _;
    let dir = temp("repl");
    let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("repl")
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = "1 + 2 * 3\nlet cities = [\"Montreal\", \"Laval\"]\nfor c in cities {\n  print(c.upper())\n}\ncities.len()\nfn double(x: Int) -> Int {\n  x * 2\n}\ndouble(21)\nlet n: Int = \"no\"\nn\n:nope\n:show\n:quit\nprint(\"never\")\n";
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", err(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    let want_in_order = [
        "7\n",
        "MONTREAL\nLAVAL\n",
        "2\n",
        "ok: fn double\n",
        "42\n",
        "error: the value of `n` must be Int, but this is String",
        "error: `n` is not declared",
        "error: there's no `:nope`",
        "let cities = [\"Montreal\", \"Laval\"]\nfor c in cities {\n  print(c.upper())\n}\n",
    ];
    let mut at = 0;
    for w in want_in_order {
        let Some(i) = out[at..].find(w) else {
            panic!("expected {w:?} after byte {at} in:\n{out}")
        };
        at += i + w.len();
    }
    // The loop's output isn't shown again on later lines.
    assert_eq!(out.matches("MONTREAL").count(), 1, "{out}");
    assert!(!out.contains("never"), "{out}");
    fails_with(&binx(&dir, &["repl", "extra"]), 2, "takes nothing");
    let _ = fs::remove_dir_all(&dir);
}

/// Ctrl+C while it builds: it spoke of an error to fix, and there was none.
#[test]
fn ctrl_c_while_a_watch_builds() {
    let dir = temp("watchstop");
    fs::write(dir.join("app.bx"), "fn main() {\n  print(\"hi\")\n}\n").unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "--watch", "app.bx"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    // As a terminal does: to the whole group, the build included.
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    assert_eq!(unsafe { kill(-(child.id() as i32), 2) }, 0);
    let o = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(!said.contains("fix the error"), "{said}");
    let _ = fs::remove_dir_all(&dir);
}

/// `binx run --watch`: a save rebuilds and reruns, a save with a mistake
/// shows the error and keeps watching, and stopping the watch ends it.
#[test]
fn run_watch() {
    use std::io::Read as _;
    use std::time::{Duration, Instant};
    let dir = temp("watch");
    let app = dir.join("app.bx");
    fs::write(&app, "fn main() {\n  print(\"version 1\")\n}\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "--watch", "app.bx"])
        .current_dir(&dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let wait_for = |path: &Path, needle: &str| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            if fs::read_to_string(path)
                .unwrap_or_default()
                .contains(needle)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{needle:?} never appeared");
    };
    // The program's output goes to the pipe; read it on a thread into a file.
    let log = dir.join("out.txt");
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let (l1, l2) = (log.clone(), log.clone());
    let t1 = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&l1)
                .unwrap();
            std::io::Write::write_all(&mut f, &buf[..n]).unwrap();
        }
    });
    let t2 = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = err.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&l2)
                .unwrap();
            std::io::Write::write_all(&mut f, &buf[..n]).unwrap();
        }
    });
    wait_for(&log, "version 1");
    wait_for(&log, "the program ended; waiting for a change");
    std::thread::sleep(Duration::from_millis(1100));
    fs::write(&app, "fn main() {\n  print(\"version 2\")\n}\n").unwrap();
    wait_for(&log, "version 2");
    std::thread::sleep(Duration::from_millis(1100));
    fs::write(&app, "fn main() {\n  print(version 3)\n}\n").unwrap();
    wait_for(&log, "the watch goes on");
    std::thread::sleep(Duration::from_millis(1100));
    fs::write(&app, "fn main() {\n  print(\"version 3\")\n}\n").unwrap();
    wait_for(&log, "version 3");
    // Asked to stop, it stops.
    Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    let start = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the watch didn't stop"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    t1.join().unwrap();
    t2.join().unwrap();
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("app.bx changed: rebuilding"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

/// `binx new`: each template is a project whose tests pass and that runs.
#[test]
fn new_projects() {
    let dir = temp("new");
    for t in ["none", "web", "cli", "lib"] {
        let name = format!("my-{t}");
        let o = binx(&dir, &["new", t, &name]);
        assert!(o.status.success(), "{}", err(&o));
        let p = dir.join(&name);
        let manifest = fs::read_to_string(p.join("binx.json")).unwrap();
        assert!(
            manifest.contains(&format!("\"name\": \"my_{t}\"")),
            "{manifest}"
        );
        let o = binx(&p, &["test"]);
        assert!(o.status.success(), "{t}: {}{}", out(&o), err(&o));
        if t != "none" {
            assert!(out(&o).contains("passed"), "{}", out(&o));
        }
        let o = binx(&p, &["fmt", "--check", "."]);
        assert!(
            o.status.success(),
            "{t} isn't formatted: {}{}",
            out(&o),
            err(&o)
        );
    }
    assert!(dir.join("my-lib/my_lib.bx").is_file());
    // Starting tasks in binx.json: `binx task test` runs the tests.
    let manifest = fs::read_to_string(dir.join("my-web/binx.json")).unwrap();
    assert!(
        manifest.contains("\"build\": \"binx build main.bx -o build/my_web\""),
        "{manifest}"
    );
    // Programs start in the sandbox, with only what the template needs; a
    // package leaves it to the projects that use it.
    let sandbox = |t: &str| {
        let m = fs::read_to_string(dir.join(format!("my-{t}/binx.json"))).unwrap();
        let network = |on: bool| m.contains(&format!("\"network\": {on}"));
        (m.contains("\"sandbox\""), network(true), network(false))
    };
    assert_eq!(sandbox("web"), (true, true, false));
    assert_eq!(sandbox("cli"), (true, false, true));
    assert_eq!(sandbox("none"), (true, false, true));
    assert_eq!(sandbox("lib"), (false, false, false));
    let reads = "import fs\n\nfn main() -> ! {\n  print(fs.read(\"/etc/passwd\").len())\n}\n";
    fs::write(dir.join("my-web/reads.bx"), reads).unwrap();
    fails_with(
        &binx(&dir.join("my-web"), &["build", "reads.bx"]),
        1,
        "which binx.json's sandbox doesn't allow",
    );
    let o = binx(&dir.join("my-lib"), &["task", "test"]);
    assert!(
        o.status.success() && out(&o).contains("passed"),
        "{}{}",
        out(&o),
        err(&o)
    );
    let o = binx(&dir.join("my-cli"), &["run", "main.bx", "Montreal"]);
    assert_eq!(out(&o), "Bonjour, Montreal!\n");
    let o = binx(&dir.join("my-web"), &["check", "main.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    fails_with(&binx(&dir, &["new", "web", "my-web"]), 1, "already exists");
    fails_with(
        &binx(&dir, &["new", "rust", "x"]),
        2,
        "there's no template `rust`",
    );
    fails_with(&binx(&dir, &["new", "web"]), 1, "needs a name");
    // Without a terminal there's no one to ask.
    fails_with(
        &binx(&dir, &["new", "shop"]),
        1,
        "asks which kind of project in a terminal",
    );
    let o = binx(&dir.join("my-none"), &["run", "main.bx"]);
    assert_eq!(out(&o), "Bonjour from my_none!\n");
    fails_with(
        &binx(&dir, &["new", "web", "9lives"]),
        1,
        "can't be a project name",
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `binx bench`: times each `bench_...`, compares with the last run, keeps
/// speed-flag results apart, and checks the functions' shapes.
#[test]
fn bench_runs_and_compares() {
    let dir = temp("bench");
    let home = dir.join("home");
    fs::write(
        dir.join("calc_test.bx"),
        "fn add(a: Int, b: Int) -> Int {\n  a + b\n}\n\nfn test_add() {\n  assert_eq(add(2, 3), 5)\n}\n\nfn bench_add() -> Int {\n  add(2, 3)\n}\n\nfn bench_join() {\n  let _ = \"Mont\" + \"real\"\n}\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&dir)
            .env("BINX_HOME", &home)
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    };
    let o = run(&["bench"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let text = out(&o);
    assert!(text.contains("calc_test.bx"), "{text}");
    assert!(
        text.contains("  add ") && text.contains("  join "),
        "{text}"
    );
    assert!(text.contains("/call") && text.contains(" calls"), "{text}");
    assert!(!text.contains("last time"), "{text}");
    let o = run(&["bench", "--filter", "add"]);
    let text = out(&o);
    assert!(text.contains("last time"), "{text}");
    assert!(!text.contains("  join "), "{text}");
    // Another build is another series.
    let o = run(&["bench", "--unchecked", "--filter", "add"]);
    assert!(
        out(&o).contains("(--unchecked)") && !out(&o).contains("last time"),
        "{}",
        out(&o)
    );
    // binx test runs only the tests.
    let o = run(&["test"]);
    assert!(out(&o).contains("1 passed"), "{}", out(&o));
    // Shapes that can't be timed.
    fs::write(dir.join("bad_bench.bx"), "fn bench_with(n: Int) {\n}\n").unwrap();
    fails_with(&run(&["bench", "bad_bench.bx"]), 1, "must take nothing");
    fs::write(
        dir.join("bad_bench.bx"),
        "fn bench_text() -> String {\n  \"x\"\n}\n",
    )
    .unwrap();
    fails_with(
        &run(&["bench", "bad_bench.bx"]),
        1,
        "must return nothing or an Int",
    );
    fs::write(
        dir.join("bad_bench.bx"),
        "fn bench_boom() {\n  panic(\"no Laval today\")\n}\n",
    )
    .unwrap();
    let o = run(&["bench", "bad_bench.bx"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        out(&o).contains("failed:") && out(&o).contains("no Laval today"),
        "{}",
        out(&o)
    );
    fs::remove_file(dir.join("bad_bench.bx")).unwrap();
    fs::remove_file(dir.join("calc_test.bx")).unwrap();
    assert!(out(&run(&["bench"])).contains("no benchmarks"));
    let _ = fs::remove_dir_all(&dir);
}

/// `binx profile` names the loop where the time goes when the fastest code
/// can't take it, and LLVM's version of a function by the function's name.
#[test]
fn profile_says_which_loop_could_be_faster() {
    let dir = temp("profile-loops");
    fs::write(
        dir.join("app.bx"),
        "type Line {\n  cents: Int\n  count: Int\n}\n\nfn total(lines: List[Line]) -> Int {\n  var sum = 0\n  for i in 0..lines.len() {\n    sum += lines[i].cents * lines[i].count\n  }\n  sum\n}\n\nfn squares(xs: List[Int]) -> Int {\n  var sum = 0\n  for x in xs {\n    sum += x * x % 7\n  }\n  sum\n}\n\nfn main() {\n  var lines: List[Line] = []\n  var xs: List[Int] = []\n  for i in 0..1000 {\n    lines.push(Line(i, 2))\n    xs.push(i)\n  }\n  var all = 0\n  for i in 0..60000 {\n    all += total(lines) + squares(xs) + i\n  }\n  print(all)\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["profile", "--no-open", "app.bx"])
        .current_dir(&dir)
        .env("BINX_HOME", dir.join("home"))
        .output()
        .unwrap();
    let text = err(&o);
    assert!(o.status.success(), "{text}");
    assert!(text.contains("  total, app.bx:8: `lines`\n"), "{text}");
    assert!(!text.contains("squares, app.bx"), "{text}");
    // Each function under its own name, not `[system] bxl_...`.
    assert!(text.lines().any(|l| l.ends_with("%   squares")), "{text}");
    assert!(!text.contains("bxl_") && !text.contains("$look"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

/// `binx profile`: the time goes to the right functions, memory is credited
/// to the function that allocated it, and the flame graph is written.
#[test]
fn profile_finds_the_hot_functions() {
    let dir = temp("profile");
    let home = dir.join("home");
    fs::write(
        dir.join("app.bx"),
        "fn fib(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  fib(n - 1) + fib(n - 2)\n}\n\nfn build(rows: Int) -> Int {\n  var lines: List[String] = []\n  for i in 0..rows {\n    lines.push(\"Montreal,{i}\")\n  }\n  lines.len()\n}\n\nfn main() {\n  print(fib(38))\n  var n = 0\n  for _ in 0..10 {\n    n += build(50000)\n  }\n  print(n)\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["profile", "--no-open", "app.bx"])
        .current_dir(&dir)
        .env("BINX_HOME", &home)
        .output()
        .unwrap();
    let text = err(&o);
    assert!(o.status.success(), "{text}");
    assert_eq!(out(&o), "39088169\n500000\n");
    assert!(text.contains("Time: "), "{text}");
    // fib is where most of the time goes (the first line, by its own
    // time), and it shows by its BinX name. Not a fixed share: on a busy
    // machine the sampler runs less often and the shares move. fib(38)
    // runs long enough (a few hundred samples) to come first even then.
    let first = text
        .lines()
        .skip_while(|l| !l.contains("own   with calls"))
        .nth(1)
        .unwrap_or_else(|| panic!("{text}"));
    assert!(first.ends_with("   fib"), "fib isn't first:\n{text}");
    assert!(text.contains("Memory allocated: about"), "{text}");
    assert!(text.lines().any(|l| l.contains("%   build")), "{text}");
    let pages: Vec<_> = fs::read_dir(home.join("profiles"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(pages.len(), 1);
    let html = fs::read_to_string(pages[0].path()).unwrap();
    assert!(
        html.contains("binx profile: app") && html.contains("\"fib\""),
        "{html:.300}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Reads Protocol Buffers fields: (field, wire type, number or bytes).
fn pb_fields(mut b: &[u8]) -> Vec<(u64, u64, u64, Vec<u8>)> {
    fn varint(b: &mut &[u8]) -> u64 {
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let byte = b[0];
            *b = &b[1..];
            v |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return v;
            }
            shift += 7;
        }
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let key = varint(&mut b);
        match key & 7 {
            0 => out.push((key >> 3, 0, varint(&mut b), Vec::new())),
            2 => {
                let n = varint(&mut b) as usize;
                out.push((key >> 3, 2, 0, b[..n].to_vec()));
                b = &b[n..];
            }
            w => panic!("wire type {w} isn't used by pprof"),
        }
    }
    out
}

/// A packed list of numbers.
fn pb_packed(b: &[u8]) -> Vec<u64> {
    let mut out = Vec::new();
    let mut v = 0u64;
    let mut shift = 0;
    for &byte in b {
        v |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            out.push(v);
            v = 0;
            shift = 0;
        } else {
            shift += 7;
        }
    }
    out
}

/// `binx profile --pprof`: the samples in pprof's format, as profile.proto
/// defines it: CPU time and memory as two sample types, every location and
/// function a sample names present, CPU time the default view. Checked by
/// decoding the file here, and by `go tool pprof` too where Go is installed.
#[test]
fn profile_writes_pprof() {
    let dir = temp("pprof");
    let home = dir.join("home");
    fs::write(
        dir.join("app.bx"),
        "fn fib(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  fib(n - 1) + fib(n - 2)\n}\n\nfn build(rows: Int) -> Int {\n  var lines: List[String] = []\n  for i in 0..rows {\n    lines.push(\"Montreal,{i}\")\n  }\n  lines.len()\n}\n\nfn main() {\n  print(fib(35))\n  print(build(200000))\n}\n",
    )
    .unwrap();
    let profile = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("profile")
            .args(args)
            .current_dir(&dir)
            .env("BINX_HOME", &home)
            .output()
            .unwrap()
    };

    // Both spellings of the flag.
    let o = profile(&["--no-open", "--pprof", "cpu.pb", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains("pprof: cpu.pb (go tool pprof -http=: cpu.pb)"),
        "{}",
        err(&o)
    );
    let o = profile(&["--no-open", "--pprof=again.pb", "app.bx"]);
    assert!(
        o.status.success() && dir.join("again.pb").exists(),
        "{}",
        err(&o)
    );

    // The file, field by field.
    let file = fs::read(dir.join("cpu.pb")).unwrap();
    let top = pb_fields(&file);
    let strings: Vec<String> = top
        .iter()
        .filter(|f| f.0 == 6)
        .map(|f| String::from_utf8(f.3.clone()).unwrap())
        .collect();
    assert_eq!(strings[0], "", "the string table starts empty");
    let name = |i: u64| strings[i as usize].clone();
    let types: Vec<(String, String)> = top
        .iter()
        .filter(|f| f.0 == 1)
        .map(|f| {
            let vt = pb_fields(&f.3);
            (name(vt[0].2), name(vt[1].2))
        })
        .collect();
    assert_eq!(
        types,
        [
            ("cpu".to_string(), "nanoseconds".to_string()),
            ("alloc_space".to_string(), "bytes".to_string())
        ]
    );
    let default = top.iter().find(|f| f.0 == 14).unwrap().2;
    assert_eq!(name(default), "cpu");
    assert_eq!(top.iter().find(|f| f.0 == 12).unwrap().2, 1_000_000);
    assert!(top.iter().find(|f| f.0 == 9).unwrap().2 > 1_700_000_000_000_000_000);

    // Functions and locations: every id a sample uses exists, and names
    // come from the string table.
    let mut funcs = std::collections::HashMap::new();
    for f in top.iter().filter(|f| f.0 == 5) {
        let fs_ = pb_fields(&f.3);
        funcs.insert(fs_[0].2, name(fs_[1].2));
    }
    let mut locs = std::collections::HashMap::new();
    for f in top.iter().filter(|f| f.0 == 4) {
        let l = pb_fields(&f.3);
        let line = pb_fields(&l[1].3);
        locs.insert(l[0].2, funcs[&line[0].2].clone());
    }
    let (mut cpu, mut mem) = (0u64, 0u64);
    let (mut fib_cpu, mut build_mem) = (0u64, 0u64);
    for f in top.iter().filter(|f| f.0 == 2) {
        let s = pb_fields(&f.3);
        let ids = pb_packed(&s[0].3);
        let values = pb_packed(&s[1].3);
        assert_eq!(values.len(), 2);
        let names: Vec<&String> = ids.iter().map(|i| &locs[i]).collect();
        cpu += values[0];
        mem += values[1];
        if names.iter().any(|n| *n == "fib") {
            fib_cpu += values[0];
        }
        if names.iter().any(|n| *n == "build") {
            build_mem += values[1];
        }
    }
    assert!(cpu > 0 && mem > 0, "cpu {cpu} memory {mem}");
    assert!(fib_cpu * 2 > cpu, "fib: {fib_cpu} of {cpu} ns");
    assert!(build_mem * 2 > mem, "build: {build_mem} of {mem} bytes");

    // Google's own reader, where it's installed.
    if let Ok(go) = Command::new("go")
        .args(["tool", "pprof", "-top", "cpu.pb"])
        .current_dir(&dir)
        .output()
    {
        if go.status.success() {
            let text = String::from_utf8_lossy(&go.stdout);
            assert!(text.contains("Type: cpu") && text.contains("fib"), "{text}");
        }
    }

    // Mistakes.
    let o = profile(&["--pprof"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err(&o).contains("--pprof needs a file to write, like --pprof cpu.pb"),
        "{}",
        err(&o)
    );
    let o = profile(&["--no-open", "--pprof", "no/such/folder/cpu.pb", "app.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains("binx: cannot write no/such/folder/cpu.pb:"),
        "{}",
        err(&o)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Signals arriving all the time while a process computes: the program
/// still finishes with the right answer. (Signal handlers run on a stack of
/// their own, bx_alt_stack: a process's stack starts at 256 bytes and the
/// kernel's signal frame is bigger. `binx profile`'s 1000 signals a second
/// crashed without it; this flood of SIGHUPs guards the shutdown handlers.)
#[test]
fn signals_during_work_are_safe() {
    let dir = temp("sigwork");
    fs::write(
        dir.join("busy.bx"),
        "import os\n\nfn busy(n: Int) -> Int {\n  if n < 2 {\n    return n\n  }\n  busy(n - 1) + busy(n - 2)\n}\n\nfn main() {\n  let _ = os.signals()\n  print(\"ready\")\n  var total = 0\n  for _ in 0..30 {\n    total += busy(28)\n  }\n  print(total)\n}\n",
    )
    .unwrap();
    let o = binx(&dir, &["build", "busy.bx", "-o", "busy"]);
    assert!(o.status.success(), "{}", err(&o));
    let mut child = Command::new(dir.join("busy"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Signals are sent once it listens for them.
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut stdout, &mut first).unwrap();
    assert_eq!(first, "ready\n");
    let pid = child.id().to_string();
    // As many signals as a shell can send (its built-in kill), until the
    // program ends.
    let sender = std::thread::spawn(move || {
        let _ = Command::new("sh")
            .args([
                "-c",
                &format!("while kill -HUP {pid} 2>/dev/null; do :; done"),
            ])
            .status();
    });
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
    let o = child.wait_with_output().unwrap();
    sender.join().unwrap();
    assert!(o.status.success(), "{:?} {}", o.status, err(&o));
    assert_eq!(rest, format!("{}\n", 30 * 317811));
    let _ = fs::remove_dir_all(&dir);
}

/// `binx test` and `binx upgrade` say what's wrong with what they're given.
#[test]
fn test_and_upgrade_mistakes() {
    let d = temp("mistakes");
    for (args, want) in [
        (&["test", "--filter"][..], "--filter needs some text"),
        (&["test", "--timeout"], "--timeout needs a time, like --timeout 30s or 2m"),
        (&["test", "--timeout", "x"], "--timeout x: expected a time, like 30s or 2m"),
        (&["test", "--timeout", "60000"], "--timeout 60000: a plain number is seconds, so that's 1000 minutes. Write 60s if you meant milliseconds"),
        (&["test", "--memory"], "--memory needs a size, like --memory \"4 GB\", or none"),
        (&["test", "--memory", "much"], "--memory much: expected a size, like \"4 GB\" or 500MB, or none"),
        (&["test", "--min"], "--min needs a percentage, like --min 80"),
        (&["test", "--min", "abc"], "--min abc: expected a percentage"),
        (&["test", "nothere.bx"], "nothere.bx not found"),
        (
            &["upgrade"],
            "no binx.json here or in a folder above: give the file to upgrade, like `binx upgrade app.bx`",
        ),
    ] {
        // A command written wrong is 2, as everywhere; a file that isn't there, 1.
        let code = if want.starts_with("--") { 2 } else { 1 };
        fails_with(&binx(&d, args), code, want);
    }
    // A project that doesn't name its edition is on the newest, and stays
    // as it is.
    let p = d.join("plain");
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("binx.json"), "{\n  \"name\": \"plain\"\n}\n").unwrap();
    fs::write(p.join("main.bx"), "fn main() {\n  print(1)\n}\n").unwrap();
    let r = binx(&p, &["upgrade", "--fix", "--yes"]);
    assert!(r.status.success(), "{}", err(&r));
    assert!(
        err(&r).contains("`plain` is on edition 2027, the newest."),
        "{}",
        err(&r)
    );
    assert!(
        err(&r).contains("ok: nothing in it needs to change"),
        "{}",
        err(&r)
    );
    assert_eq!(
        fs::read_to_string(p.join("binx.json")).unwrap(),
        "{\n  \"name\": \"plain\"\n}\n"
    );
    let _ = fs::remove_dir_all(&d);
}

/// Big programs build and run: over 8 MB of text (on macOS a string label
/// must be a symbol of its own to be reached), a function longer than a
/// conditional jump reaches (on ARM ±1 MB: the jumps are rewritten), and
/// more local variables than a 4 KB frame holds.
#[test]
fn big_programs() {
    let d = temp("big");
    let mut text = String::from("fn main() {\n  var t = 0\n");
    for i in 0..2000 {
        text.push_str(&format!(
            "  t += \"{i:05}{}\".len()\n",
            "Montreal".repeat(560)
        ));
    }
    text.push_str("  print(t)\n}\n");
    fs::write(d.join("text.bx"), text).unwrap();
    let o = binx(&d, &["run", "text.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), format!("{}\n", 2000 * (5 + 8 * 560)));

    let mut long = String::from("fn big(n: Int) -> Int {\n  var x = 0\n  if n > 0 {\n");
    let mut want = 0i64;
    for i in 0..8000 {
        long.push_str(&format!("    x = x * 3 % 1000003 + {} + n\n", i % 97));
        want = want * 3 % 1000003 + i % 97 + 1;
    }
    long.push_str("  }\n  x\n}\n\nfn main() {\n  print(big(1))\n  print(big(0))\n}\n");
    fs::write(d.join("long.bx"), long).unwrap();
    // BinX's own back end: LLVM would place the jumps itself.
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "--emit-asm", "long.bx", "-o", "long"])
        .current_dir(&d)
        .env("BINX_LLVM", "0")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    if cfg!(target_arch = "aarch64") {
        let asm = fs::read_to_string(d.join("long.s")).unwrap();
        assert!(
            asm.contains("Lfar"),
            "the long function's jumps are far jumps"
        );
    }
    let o = Command::new(d.join("long")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{want}\n0\n"));

    let mut wide = String::from("fn wide(n: Int) -> Int {\n");
    for i in 0..700 {
        wide.push_str(&format!("  let v{i} = n + {i}\n"));
    }
    wide.push_str("  print(\"middle\")\n  var total = 0\n");
    for i in 0..700 {
        wide.push_str(&format!("  total += v{i}\n"));
    }
    wide.push_str("  total\n}\n\nfn main() {\n  print(wide(2))\n}\n");
    fs::write(d.join("wide.bx"), wide).unwrap();
    for llvm in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "wide.bx"])
            .current_dir(&d)
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        assert_eq!(out(&o), "middle\n246050\n", "BINX_LLVM={llvm}: {}", err(&o));
    }
    let _ = fs::remove_dir_all(&d);
}

/// `CC` names the C compiler, as for make and cargo: it compiles the runtime
/// and links, `binx report` shows it, and a missing one is named in the error.
#[cfg(unix)]
#[test]
fn cc_chooses_the_c_compiler() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp("cc");
    let home = dir.join("home");
    fs::write(
        dir.join("main.bx"),
        "fn main() {\n  print(\"Bonjour Laval\")\n}\n",
    )
    .unwrap();

    // A compiler that notes each call, then hands it to the real cc.
    let log = dir.join("calls.txt");
    let wrapper = dir.join("my-cc");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho called >> '{}'\nexec cc \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    // Linux refuses to run a file another process may still be writing:
    // other tests, starting programs at the same moment, briefly hold a copy
    // of it open ("text file busy"). Once it starts here, it always will.
    for _ in 0..200 {
        match Command::new(&wrapper).arg("--version").output() {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => break,
        }
    }
    let _ = fs::remove_file(&log);

    let run = |cc: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&dir)
            .env("NO_COLOR", "1")
            .env("BINX_HOME", &home)
            .env("CC", cc)
            .stdin(Stdio::null())
            .output()
            .expect("binx runs")
    };

    // It builds and runs the program through the wrapper.
    let o = run(&wrapper, &["run", "main.bx"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "Bonjour Laval\n");
    assert!(fs::read_to_string(&log)
        .unwrap_or_default()
        .contains("called"));

    // binx report names it.
    let o = run(&wrapper, &["report", "--info"]);
    assert!(
        out(&o).contains(&format!("C compiler ({})", wrapper.display())),
        "{}",
        out(&o)
    );

    // One that isn't there: the error names it. Where starting it fails, it
    // also says CC chose it; under an emulator (Linux x86-64 on an ARM Mac)
    // the missing program starts and exits with an error instead.
    let missing = dir.join("no-such-cc");
    let o = run(&missing, &["run", "main.bx"]);
    assert!(!o.status.success());
    let e = err(&o);
    let named = format!("`{}", missing.display());
    assert!(
        e.contains(&format!("cannot run the C compiler {named}` (set by CC)"))
            || e.contains(&format!("{named} -c` failed")),
        "{e}"
    );
}

/// A case of another file's enum, written without that file's name: the
/// help says how this file writes it.
#[test]
fn a_case_of_another_files_enum() {
    let dir = temp("other-files-case");
    fs::create_dir_all(dir.join("models")).unwrap();
    fs::write(
        dir.join("kit.bx"),
        "enum Quotes {\n  Double = \"double\"\n  Single = \"single\"\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("models/status.bx"),
        "enum Status {\n  Draft\n  Paid\n}\n",
    )
    .unwrap();
    for (import, written, help) in [
        ("kit.{Quotes}", "Double", "write `kit.Double`"),
        ("kit.{Quotes}", "Quotes.Double", "write `kit.Double`"),
        ("kit.{Quotes}", "\"doubel\"", "did you mean \"double\"?"),
        ("models.{Status}", "Paid", "write `status.Paid`"),
        ("models.{Status}", "Status.Paid", "write `status.Paid`"),
    ] {
        let kind = &import[import.find('{').unwrap() + 1..import.len() - 1];
        fs::write(
            dir.join("main.bx"),
            format!("import {import}\n\nfn main() {{\n  let a: {kind} = {written}\n  print(\"{{a == a}}\")\n}}\n"),
        )
        .unwrap();
        let o = binx(&dir, &["check", "main.bx"]);
        assert!(!o.status.success(), "{written}");
        assert!(err(&o).contains(help), "{written}: {}", err(&o));
    }
}

/// A failure kept in a variable passes up where the variable is read, and a number that
/// doesn't fit in a `Byte` stops the program: `--fix` took both away, and it went on as if
/// all was well.
#[test]
fn check_fix_keeps_a_failure_that_passes_up() {
    let d = temp("fixpasses");
    fs::write(
        d.join("app.bx"),
        "fn may(n: Int) -> Int! {
  if n > 100 {
    return Invalid(\"too large: {n}\")
  }
  n
}

fn save(n: Int) -> String! {
  let r: Int! = may(n)
  let checked: Int = r
  let bytes: List[Byte] = [n, 0]
  let copied = n
  \"saved\"
}

fn main() {
  print(save(500) catch e { \"refused: {e.message}\" })
}
",
    )
    .unwrap();
    let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
    let after = fs::read_to_string(d.join("app.bx")).unwrap();
    assert!(
        after.contains("  let _checked: Int = r\n  let _bytes: List[Byte] = [n, 0]\n  \"saved\""),
        "{}\n{after}",
        err(&o)
    );
    let o = binx(&d, &["run", "app.bx"]);
    assert_eq!(out(&o), "refused: too large: 500\n", "{}", err(&o));
    let _ = fs::remove_dir_all(&d);
}

/// A forgotten quote made the prompt wait for its end, and `:quit` was part of the text.
#[test]
fn a_command_gets_the_prompt_out_of_an_unfinished_line() {
    let d = temp("repl-out");
    let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("repl")
        .current_dir(&d)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let typed =
        "let n = 5\nprint(\"hello)\n:show\nn + 1\nprint((2\n  :reset\nprint('x\n:quit\nprint(9)\n";
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), typed.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(out(&o), "let n = 5\n6\nok: started over\n");
    fs::remove_dir_all(&d).unwrap();
}

/// Dead lines with a step of their own before them (`xs[n + 1] = 3`, `for i, x in xs`) stayed,
/// every other dead line beside them too, and the message still promised that `--fix` removes them.
#[test]
fn check_fix_removes_every_dead_line() {
    let d = temp("fix-dead");
    for dead in [
        "xs[n + 1] = 3",
        "xs[n * 2]++",
        "g[n - 1][n + 1] = 3",
        "for i, x in xs {\n    print(i + x)\n  }",
        "print(1)\n  xs[n + 1] = 3\n  for i, x in xs {\n    xs[i + x] = x\n  }\n  print(2)",
    ] {
        let top = "fn look(ys: List[Int], gs: List[List[Int]], n: Int) {\n  var xs = ys\n  xs[0] = n\n  var g = gs\n  g[0] = xs\n  print(g.len())\n  return\n";
        let end = "}\n\nfn main() {\n  look([1, 2, 3], [[1]], 0)\n}\n";
        fs::write(d.join("app.bx"), format!("{top}  {dead}\n{end}")).unwrap();
        let o = binx(&d, &["check", "app.bx"]);
        assert!(err(&o).contains("app.bx:8:3"), "{dead}: {}", err(&o));
        let o = binx(&d, &["check", "--fix", "--yes", "app.bx"]);
        assert!(o.status.success(), "{dead}: {}", err(&o));
        let new = fs::read_to_string(d.join("app.bx")).unwrap();
        assert_eq!(new, format!("{top}{end}"), "{dead}");
    }
}

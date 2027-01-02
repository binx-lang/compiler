//! fs.temp_dir (runtime/temp.c): one private folder, gone when the program
//! ends, however it ends, and in a sandbox the only place it opens.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// A folder for the test, with `t` in it as the program's TMPDIR.
fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-tempdir-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("t")).unwrap();
    d.canonicalize().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Builds `src`, with this "sandbox" ("" for none).
fn build(d: &Path, sandbox: &str, src: &str) -> Output {
    let sb = if sandbox.is_empty() {
        String::new()
    } else {
        format!(", \"sandbox\": {sandbox}")
    };
    fs::write(d.join("binx.json"), format!("{{\"name\": \"app\"{sb}}}\n")).unwrap();
    fs::write(d.join("main.bx"), src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "app"])
        .current_dir(d)
        .output()
        .unwrap()
}

fn app(d: &Path) -> Command {
    let mut c = Command::new(d.join("app"));
    c.current_dir(d).env("TMPDIR", d.join("t"));
    c
}

/// Nothing is left in TMPDIR, a moment after the program ended.
fn all_gone(d: &Path) {
    for _ in 0..500 {
        if fs::read_dir(d.join("t")).unwrap().next().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "still there: {:?}",
        fs::read_dir(d.join("t")).unwrap().next()
    );
}

const USE: &str = r#"import fs
import time

fn main() -> ! {
  let dir = fs.temp_dir()
  fs.make_dir("{dir}/a/b")
  fs.write("{dir}/a/b/city.txt", "Montreal")
  print(dir)
  print("{fs.temp_dir() == dir} {fs.read("{dir}/a/b/city.txt")}")
  time.sleep(TIME)
}
"#;

#[test]
fn it_goes_when_the_program_ends() {
    for sandbox in ["", "{\"temp\": true}"] {
        let d = temp(if sandbox.is_empty() {
            "ends"
        } else {
            "ends-sandbox"
        });
        let o = build(&d, sandbox, &USE.replace("TIME", "0"));
        assert!(o.status.success(), "{}", text(&o));
        let mut seen = Vec::new();
        for _ in 0..2 {
            let o = app(&d).output().unwrap();
            if text(&o).contains("can't be enforced on this system") {
                assert!(
                    cfg!(all(target_os = "linux", target_arch = "x86_64")),
                    "{}",
                    text(&o)
                );
                all_gone(&d);
                return;
            }
            let out = text(&o);
            let (dir, rest) = out.split_once('\n').unwrap();
            assert_eq!(rest, "true Montreal\n");
            assert!(Path::new(dir).starts_with(d.join("t")), "{dir}");
            seen.push(dir.to_string());
            all_gone(&d);
        }
        assert_ne!(seen[0], seen[1]);
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn it_goes_when_the_program_is_killed() {
    let d = temp("killed");
    let o = build(&d, "", &USE.replace("TIME", "60_000"));
    assert!(o.status.success(), "{}", text(&o));
    for signal in ["KILL", "TERM"] {
        let mut p = app(&d).stdout(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(p.stdout.take().unwrap()).lines();
        let dir = lines.next().unwrap().unwrap();
        assert_eq!(lines.next().unwrap().unwrap(), "true Montreal");
        // For its owner only.
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        Command::new("kill")
            .args([&format!("-{signal}"), &p.id().to_string()])
            .status()
            .unwrap();
        p.wait().unwrap();
        all_gone(&d);
    }
    let _ = fs::remove_dir_all(&d);
}

/// The helper removes a link, never what it points to; and a program
/// started with `command` doesn't keep the folder alive.
#[test]
fn links_and_other_programs() {
    let d = temp("links");
    fs::create_dir_all(d.join("mine")).unwrap();
    fs::write(d.join("mine/keep.txt"), "keep").unwrap();
    let src = r#"import command
import fs

fn main() -> ! {
  let dir = fs.temp_dir()
  command.new("ln").args(["-s", "MINE", "{dir}/link"]).run()?.check()
  print(fs.read("{dir}/link/keep.txt"))
  let p = command.new("sleep").args(["30"]).start()
  print(p.running())
}
"#
    .replace("MINE", d.join("mine").to_str().unwrap());
    let o = build(&d, "", &src);
    assert!(o.status.success(), "{}", text(&o));
    let o = app(&d).output().unwrap();
    assert_eq!(text(&o), "keep\ntrue\n");
    all_gone(&d);
    assert_eq!(fs::read_to_string(d.join("mine/keep.txt")).unwrap(), "keep");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_sandbox_opens_only_that_folder() {
    let d = temp("only");
    fs::write(d.join("t/other.txt"), "another program's").unwrap();
    let src = r#"import env
import fs

fn main() -> ! {
  let dir = fs.temp_dir()
  let up = env.get("TMPDIR") ?? ""
  fs.write("{dir}/mine.txt", "ok")
  print(fs.read("{dir}/mine.txt"))
  print(fs.read("{up}/other.txt") ?? "can't read the rest")
  fs.write("{up}/new.txt", "no") catch e {
    print("can't write there")
    return
  }
}
"#;
    let o = build(&d, "{\"temp\": true}", src);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("no network, a temporary folder of its own, never"),
        "{}",
        text(&o)
    );
    let o = app(&d).output().unwrap();
    if !text(&o).contains("can't be enforced on this system") {
        assert_eq!(text(&o), "ok\ncan't read the rest\ncan't write there\n");
    }
    fs::remove_file(d.join("t/other.txt")).unwrap();
    all_gone(&d);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn when_there_cant_be_one() {
    let d = temp("none");
    let src = "import fs\n\nfn main() -> ! {\n  print(fs.temp_dir())\n}\n";

    // The sandbox doesn't list it: with no files at all, the build says so.
    let o = build(&d, "true", src);
    assert!(
        text(&o).contains("or \"temp\": true for a temporary folder of its own"),
        "{}",
        text(&o)
    );
    let o = build(&d, "{\"read\": [\"t\"], \"unsupported\": \"warn\"}", src);
    assert!(o.status.success(), "{}", text(&o));
    let o = app(&d).output().unwrap();
    assert!(
        text(&o).contains(
            "no temporary folder: binx.json's \"sandbox\" doesn't allow one (add \"temp\": true)"
        ),
        "{}",
        text(&o)
    );
    let o = build(&d, "{\"temp\": 3}", src);
    assert!(
        text(&o).contains("\"sandbox\": \"temp\" is true or false"),
        "{}",
        text(&o)
    );

    // TMPDIR leads nowhere.
    for (sandbox, says) in [
        ("", "can't make a temporary folder: No such file or directory"),
        (
            "{\"temp\": true}",
            "can't make the program's temporary folder (binx.json's \"sandbox\": \"temp\"): No such file or directory",
        ),
    ] {
        let o = build(&d, sandbox, src);
        assert!(o.status.success(), "{}", text(&o));
        let o = app(&d).env("TMPDIR", d.join("nowhere")).output().unwrap();
        assert!(!o.status.success() && text(&o).contains(says), "{}", text(&o));
    }
    all_gone(&d);
    let _ = fs::remove_dir_all(&d);
}

/// The behaviour list leaves it out: its name changes with every run, and
/// it's as much inside the program as its memory.
#[test]
fn the_behaviour_list_leaves_it_out() {
    let d = temp("behaviour");
    let o = build(&d, "", "fn main() {\n}\n");
    assert!(o.status.success(), "{}", text(&o));
    fs::write(
        d.join("main_test.bx"),
        "import fs\n\nfn test_it() -> ! {\n  fs.write(\"{fs.temp_dir()}/a.txt\", \"a\")\n  fs.write(\"kept.txt\", \"b\")\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["test", "--record"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let list = fs::read_to_string(d.join("binx.behaviour")).unwrap();
    assert!(
        list.contains("kept.txt") && !list.contains("a.txt"),
        "{list}"
    );
    let _ = fs::remove_dir_all(&d);
}

/// The system's cleaners remove what nobody used for some days; a server runs for months.
#[test]
fn it_comes_back_after_the_systems_cleaner() {
    let d = temp("cleaner");
    let code = r#"import fs

fn main() -> ! {
  let first = fs.temp_dir()?
  fs.write("{first}/monday", "1")
  fs.remove_all(first)?
  let again = fs.temp_dir()?
  fs.write("{again}/tuesday", "1")
  print("{first == again} {fs.entries(again)?.len()} {fs.info(again)?.permissions()}")

  // Somebody else made one with its name, and everybody may write in it.
  fs.remove_all(first)?
  fs.make_dir(first)?
  fs.set_permissions(first, "777")?
  match fs.temp_dir() {
    ok(_) -> print("?")
    err(e) -> print(e.message)
  }
  fs.remove(first)?
  fs.write(first, "a file")
  match fs.temp_dir() {
    ok(_) -> print("?")
    err(e) -> print(e.message)
  }
  fs.remove(first)?
}
"#;
    let o = build(&d, "", code);
    assert!(o.status.success(), "{}", text(&o));
    let o = app(&d).output().unwrap();
    assert_eq!(
        text(&o),
        "true 1 700\ncan't make a temporary folder: File exists\ncan't make a temporary folder: File exists\n"
    );
    all_gone(&d);

    // In a sandbox that allows one.
    let o = build(
        &d,
        "{\"temp\": true}",
        r#"import fs

fn main() -> ! {
  let first = fs.temp_dir()?
  fs.write("{first}/monday", "1")
  fs.remove("{first}/monday")?
  print("{fs.temp_dir()? == first}")
}
"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = app(&d).output().unwrap();
    assert_eq!(text(&o), "true\n");
    all_gone(&d);
}

/// One folder in it that can't be written kept everything there, other people's secrets too; and
/// a tool that was still writing when the program was killed kept the rest.
#[test]
fn nothing_keeps_it() {
    let d = temp("stays");
    let o = build(
        &d,
        "",
        r#"import fs

fn main() -> ! {
  let d = fs.temp_dir()
  fs.make_dir("{d}/a-readonly")
  fs.write("{d}/a-readonly/x", "x")
  fs.set_permissions("{d}/a-readonly", "555")
  for i in 0..100 {
    fs.write("{d}/secret{i}", "secret")
  }
  print(fs.list(d).len())
}
"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(text(&app(&d).output().unwrap()), "101\n");
    all_gone(&d);

    let o = build(
        &d,
        "",
        r#"import command
import fs

fn main() -> ! {
  let d = fs.temp_dir()
  print("ready")
  let _ = command.new("sh").args(["-c", "i=0; while [ $i -lt 3000 ]; do echo secret > $0/piece$i; i=$((i+1)); done 2>/dev/null", d]).run()?
}
"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    for signal in ["-KILL", "-TERM"] {
        let mut c = app(&d)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0; 6];
        std::io::Read::read_exact(c.stdout.as_mut().unwrap(), &mut ready).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let pid = c.id().to_string();
        assert!(Command::new("kill")
            .args([signal, &pid])
            .status()
            .unwrap()
            .success());
        let _ = c.wait();
    }
    // (The tool writes for a second or so more.)
    std::thread::sleep(std::time::Duration::from_secs(4));
    all_gone(&d);
}

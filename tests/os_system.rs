//! os.hostname, os.pid, os.system, os.arch, os.executable, os.binx_version
//! and os.usage: what a program runs on and what it uses, for logs, metrics
//! and traces. Checked against what the test itself sees from outside the
//! program, and inside a sandbox (where some numbers can be hidden: -1).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-os-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn build(dir: &Path, main: &str, binx_json: Option<&str>) -> PathBuf {
    fs::write(dir.join("main.bx"), main).unwrap();
    if let Some(j) = binx_json {
        fs::write(dir.join("binx.json"), j).unwrap();
    }
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "app"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    dir.join("app")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

const REPORT: &str = r#"import os

fn main() {
  let u = os.usage()
  print(os.hostname())
  print(os.pid())
  print(os.system())
  print(os.arch())
  print(os.executable())
  print(os.binx_version())
  print("{u.cpu_user_ns} {u.cpu_system_ns} {u.resident} {u.virtual} {u.open_files} {u.max_files} {u.started_ms}")
}
"#;

fn numbers(line: &str) -> Vec<i64> {
    line.split(' ').map(|n| n.parse().unwrap()).collect()
}

#[test]
fn the_program_knows_what_it_runs_on() {
    let d = temp("facts");
    let exe = build(&d, REPORT, None);
    let before = now_ms();
    let child = Command::new(&exe).stdout(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let lines: Vec<&str> = out.lines().collect();

    let uname = Command::new("uname").arg("-n").output().unwrap();
    assert_eq!(lines[0], String::from_utf8_lossy(&uname.stdout).trim());
    assert_eq!(lines[1], pid.to_string());
    assert_eq!(
        lines[2],
        if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        }
    );
    assert_eq!(lines[3], std::env::consts::ARCH);
    assert_eq!(Path::new(lines[4]), fs::canonicalize(&exe).unwrap());
    assert_eq!(lines[5], env!("CARGO_PKG_VERSION"));

    let u = numbers(lines[6]);
    let (user, system, resident, virt, open, max, started) =
        (u[0], u[1], u[2], u[3], u[4], u[5], u[6]);
    assert!(
        user >= 0 && system >= 0 && user + system < 10_000_000_000,
        "{lines:?}"
    );
    assert!(resident > 100_000 && virt >= resident, "{lines:?}");
    // At least standard input, output and error.
    assert!(open >= 3 && open < max, "{lines:?}");
    // The start time is a real clock time: just before the program ran.
    assert!(
        started >= before - 2000 && started <= now_ms() + 1000,
        "{started} vs {before}"
    );
}

#[test]
fn open_files_are_counted_as_they_open() {
    let d = temp("files");
    let exe = build(
        &d,
        r#"import net
import os

fn main() {
  let l = net.listen(54401) ?? panic("port 54401 is taken")
  let before = os.usage().open_files
  let a = net.connect("127.0.0.1", 54401) ?? panic("connect")
  let b = net.connect("127.0.0.1", 54401) ?? panic("connect")
  let c = net.connect("127.0.0.1", 54401) ?? panic("connect")
  print(os.usage().open_files - before)
  a.close()
  b.close()
  c.close()
  print(os.usage().open_files - before)
  let _ = l
}
"#,
        None,
    );
    let o = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "3\n0\n", "{}", text(&o));
}

#[test]
fn cpu_time_grows_with_work() {
    let d = temp("cpu");
    let exe = build(
        &d,
        r#"import os

fn spin(n: Int) -> Int {
  var x = 0
  var i = 0
  while i < n {
    x = (x * 31 + i) % 1000003
    i += 1
  }
  x
}

fn main() {
  let a = os.usage()
  let x = spin(200_000_000)
  let b = os.usage()
  print(x > -1)
  print(b.cpu_user_ns - a.cpu_user_ns > 20_000_000)
}
"#,
        None,
    );
    let o = Command::new(&exe).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "true\ntrue\n",
        "{}",
        text(&o)
    );
}

// In a sandbox nothing breaks: each number is right, or -1 where the
// system hides it.
#[test]
fn a_sandbox_hides_numbers_but_never_breaks_the_program() {
    let d = temp("sandbox");
    let exe = build(
        &d,
        REPORT,
        Some("{\n  \"name\": \"app\",\n  \"version\": \"0.1.0\",\n  \"edition\": \"2027\",\n  \"sandbox\": true\n}\n"),
    );
    let o = Command::new(&exe).output().unwrap();
    let t = text(&o);
    if t.contains("the sandbox binx.json asks for can't be enforced on this system") {
        // Only where the system lacks Landlock or seccomp (emulated Intel Linux).
        assert!(
            cfg!(all(target_os = "linux", target_arch = "x86_64")),
            "{t}"
        );
        return;
    }
    assert!(o.status.success(), "{t}");
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 7, "{t}");
    assert!(!lines[0].is_empty());
    for n in numbers(lines[6]) {
        assert!(n >= -1, "{t}");
    }
}

#[test]
fn the_docs_describe_them() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "os.hostname()",
        "os.pid()",
        "os.system()",
        "os.arch()",
        "os.executable()",
        "os.binx_version()",
        "os.usage()",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

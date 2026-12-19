//! Reproducible builds: the same code, built twice, in different folders,
//! gives exactly the same program, byte for byte. An auditor can rebuild a
//! release and compare it with the one being run.

use std::fs;
use std::path::Path;
use std::process::Command;

fn build(dir: &Path, file: &str, out: &str) -> Vec<u8> {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", file, "-o", out])
        .current_dir(dir)
        .output()
        .expect("binx runs");
    assert!(
        o.status.success(),
        "binx build: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    fs::read(dir.join(out)).unwrap()
}

#[test]
fn same_code_gives_the_same_program() {
    let root = std::env::temp_dir().join(format!("binx-repro-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    // A program using processes, channels, maps, text and HTTPS code (so
    // mbedTLS is built in), in two different folders.
    let src = r#"import http
import json

type City {
  name: String
  people: Int
}

fn count(cities: List[City], out: Channel[Int]) {
  var total = 0
  for c in cities {
    total += c.people
  }
  out.send(total)
}

// A loop of arithmetic: compiled through LLVM where clang is installed.
fn checksum(n: Int) -> Int {
  var t = 0
  for i in 0..n {
    t += (i * i) % 7
  }
  t
}

fn main() {
  let cities = [City("Montreal", 1762949), City("Quebec", 549459)]
  let out: Channel[Int] = channel(1)
  spawn count(cities, out)
  print("{out.receive() ?? 0} {json.encode(cities)} {http.reason(200)} {checksum(1000)}")
}
"#;
    let mut programs = Vec::new();
    for name in ["first", "second folder"] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.bx"), src).unwrap();
        programs.push(build(&dir, "app.bx", "app"));
        // And again in the same folder.
        programs.push(build(&dir, "app.bx", "app"));
    }
    for p in &programs[1..] {
        assert!(*p == programs[0], "two builds of the same code differ");
    }
    // It runs.
    let o = Command::new(root.join("first").join("app"))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "2312408 [{\"name\":\"Montreal\",\"people\":1762949},{\"name\":\"Quebec\",\"people\":549459}] OK 2001\n"
    );
    let _ = fs::remove_dir_all(&root);
}

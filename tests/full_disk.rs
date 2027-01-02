//! A disk that gets full, as a limit on a file's size: what a program wrote is in the file
//! once, in order, or it's told that something is missing.

use std::fs;
use std::process::Command;

#[test]
fn what_is_missing_is_said() {
    let d = std::env::temp_dir().join(format!("binx-full-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("main.bx"),
        r#"import fs

// 512 KB fit, or 1 MB: the second or the third piece goes in by a part.
fn main() -> ! {
  let f = fs.create("out.txt")
  for letter in ["a", "b", "c"] {
    match f.write_text(letter.repeat(500_000)) {
      ok -> print("{letter} taken")
      err(_) -> print("{letter} refused")
    }
  }
  match f.close() {
    ok -> print("closed well")
    err(_) -> print("something is missing")
  }
}
"#,
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "main.bx", "-o", "main"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    // `ulimit -f` counts in 512 bytes (in 1,024 in bash, where more fits).
    let out = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1024 && exec ./main"])
        .current_dir(&d)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let file = fs::read(d.join("out.txt")).unwrap();
    assert!(file.len() < 1_500_000, "the limit counted: {}", file.len());
    assert!(said.ends_with("something is missing\n"), "{said}");
    // What's there is the beginning of what was taken, and nothing of a refused piece.
    let whole: String = ["a", "b", "c"]
        .iter()
        .filter(|l| said.contains(&format!("{l} taken")))
        .map(|l| l.repeat(500_000))
        .collect();
    assert!(whole.as_bytes().starts_with(&file), "{said}");
    fs::remove_dir_all(&d).ok();
}

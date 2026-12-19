//! math.random and math.random_int: in range, every value as likely, the
//! same numbers under the same seed (so `binx test --seed` replays a test
//! that uses them), different without one. Run compiled (LLVM and BinX's
//! own code generator) and in the interpreter (the playground).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-random-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(d: &Path, args: &[&str], llvm: bool) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(args).current_dir(d).env_remove("BINX_SEED");
    if !llvm {
        c.env("BINX_LLVM", "0");
    }
    c.output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const ROLLS: &str = r#"import math

fn main() {
  var seen: List[Int] = [0, 0, 0, 0, 0, 0, 0]
  var ok = true
  var i = 0
  while i < 6000 {
    let d = math.random_int(1, 6)
    if d < 1 or d > 6 {
      ok = false
    } else {
      seen[d] = seen[d] + 1
    }
    let f = math.random()
    if f < 0.0 or f >= 1.0 {
      ok = false
    }
    i += 1
  }
  var even = true
  for k in 1..7 {
    if seen[k] < 800 or seen[k] > 1200 {
      even = false
    }
  }
  print("in range {ok}, even {even}")
  print("one value {math.random_int(5, 5)}, negative {math.random_int(-3, -3)}")
  let wide = math.random_int(-5000000000000000000, 5000000000000000000)
  let every = math.random_int(-9223372036854775807 - 1, 9223372036854775807)
  print("wide {wide >= -5000000000000000000 and wide <= 5000000000000000000} {every == every}")
}
"#;

const OUT: &str = "in range true, even true\none value 5, negative -3\nwide true true\n";

#[test]
fn numbers_are_in_range_and_even_everywhere() {
    let d = dir("rolls");
    fs::write(d.join("r.bx"), ROLLS).unwrap();
    for llvm in [true, false] {
        let o = binx(&d, &["run", "r.bx"], llvm);
        assert_eq!(text(&o), OUT, "llvm {llvm}");
    }
    let o = binx(&d, &["interp", "r.bx"], true);
    assert_eq!(text(&o), OUT, "interpreter");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_seed_gives_the_same_numbers_and_no_seed_different_ones() {
    let d = dir("seed");
    fs::write(
        d.join("r.bx"),
        "import math\n\nfn main() {\n  print(\"{math.random_int(1, 1000000000)} {math.random()}\")\n}\n",
    )
    .unwrap();
    for llvm in [true, false] {
        let o = binx(&d, &["build", "r.bx", "-o", "r"], llvm);
        assert!(o.status.success(), "{}", text(&o));
        let run = |seed: Option<&str>| {
            let mut c = Command::new(d.join("r"));
            c.env_remove("BINX_SEED");
            if let Some(s) = seed {
                c.env("BINX_SEED", s);
            }
            text(&c.output().unwrap())
        };
        assert_eq!(run(Some("7")), run(Some("7")), "llvm {llvm}");
        assert_ne!(run(Some("7")), run(Some("8")), "llvm {llvm}");
        // Unseeded runs differ (two equal draws out of a billion: never).
        assert_ne!(run(None), run(None), "llvm {llvm}");
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn lo_above_hi_stops_the_program() {
    let d = dir("bad");
    fs::write(
        d.join("r.bx"),
        "import math\n\nfn main() {\n  print(math.random_int(6, 1))\n}\n",
    )
    .unwrap();
    for llvm in [true, false] {
        let o = binx(&d, &["run", "r.bx"], llvm);
        assert!(!o.status.success());
        assert!(
            text(&o).contains("math.random_int: lo (6) is greater than hi (1)"),
            "{}",
            text(&o)
        );
    }
    let o = binx(&d, &["interp", "r.bx"], true);
    assert!(
        text(&o).contains("math.random_int: lo (6) is greater than hi (1)"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn random_is_documented() {
    let doc = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for want in [
        "math.random()",
        "math.random_int(lo, hi)",
        "crypto.random_bytes",
    ] {
        assert!(doc.contains(want), "docs/stdlib.md doesn't mention {want}");
    }
}

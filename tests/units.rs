//! LLVM's part of a large program is compiled in pieces, one or more for each
//! package or folder, and a piece that didn't change isn't compiled again
//! (src/units.rs).

use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn binx(dir: &Path, llvm: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(dir)
        .env("BINX_HOME", dir.join("home"))
        .env("BINX_LLVM", llvm)
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// `n` functions with loops, lists, a table and helpers of another folder.
fn folder(other: &str, n: usize) -> String {
    let mut s =
        format!("import {other}.small\n\nlet ROUTES = [4, 14, 24, 55, 105, 161, 165, 747]\n");
    for i in 0..n {
        let _ = write!(
            s,
            "
fn work{i}(items: List[Int], n: Int) -> Int {{
  var total = {i}
  for k in 0..n {{
    total += small.pick(items, k % items.len()) * ROUTES[k % 8] % {}
    if total % 3 == 0 {{
      total -= items[(k + {i}) % items.len()]
    }}
  }}
  total
}}
",
            i + 7
        );
    }
    s
}

/// The pieces in the cache, and the program's answer.
fn build(dir: &Path) -> (BTreeSet<String>, String) {
    let o = binx(dir, "1", &["build", "main.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    let kept = fs::read_dir(dir.join("home/cache/compute")).map_or(BTreeSet::new(), |all| {
        all.map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    });
    (kept, text(&Command::new(dir.join("app")).output().unwrap()))
}

#[test]
fn a_large_program_is_compiled_in_pieces_and_each_only_once() {
    let d = Dir(std::env::temp_dir().join(format!("binx-pieces-{}", std::process::id())));
    let _ = fs::remove_dir_all(&d.0);
    const N: usize = 60;
    for (folder_name, other) in [("east", "west"), ("west", "east")] {
        fs::create_dir_all(d.0.join(folder_name)).unwrap();
        fs::write(d.0.join(folder_name).join("shop.bx"), folder(other, N)).unwrap();
        // Small, so it's inlined in the other folder's piece too.
        fs::write(
            d.0.join(folder_name).join("small.bx"),
            "fn pick(items: List[Int], i: Int) -> Int {\n  items[i]\n}\n",
        )
        .unwrap();
    }
    let main = |last: &str| {
        let mut s = String::from(
            "import east.shop\nimport west.shop as other\nimport west.small\n\nfn main() {\n  let items = [3, 1, 4, 1, 5, 9, 2, 6]\n  var sum = 0\n",
        );
        for i in 0..N {
            let _ = writeln!(
                s,
                "  sum += shop.work{i}(items, 50) - other.work{i}(items, {i})"
            );
        }
        let _ = writeln!(s, "  print(sum)\n  print(own(items))\n  {last}\n}}\n");
        s + "fn own(items: List[Int]) -> Int {\n  var t = 0\n  for i in 0..100 {\n    t += items[i % 8] * i\n  }\n  t\n}\n"
    };
    fs::write(d.0.join("main.bx"), main("print(small.pick(items, 7))")).unwrap();

    let slow = binx(&d.0, "0", &["run", "main.bx"]);
    assert!(slow.status.success(), "{}", text(&slow));
    let (first, answer) = build(&d.0);
    assert_eq!(answer, text(&slow));
    assert!(first.len() >= 3, "{first:?}");
    let program = fs::read(d.0.join("app")).unwrap();

    // The same again: nothing new, and the same program to the byte.
    let (again, _) = build(&d.0);
    assert_eq!(again, first);
    assert!(fs::read(d.0.join("app")).unwrap() == program);

    // Another function of your own: only the program's piece.
    fs::write(
        d.0.join("main.bx"),
        main("print(small.pick(items, 8))").replace("0..100", "0..101"),
    )
    .unwrap();
    let (more, answer) = build(&d.0);
    assert_eq!(more.difference(&first).count(), 1, "{more:?}");
    // A mistake in a function of another piece names its own place.
    assert!(answer.contains("small.bx:2"), "{answer}");
    assert!(answer.contains('8'), "{answer}");

    // Without a cache that can be written it still builds.
    let home = d.0.join("home/cache/compute");
    fs::remove_dir_all(&home).unwrap();
    fs::write(&home, "in the way").unwrap();
    let o = binx(&d.0, "1", &["build", "main.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        text(&Command::new(d.0.join("app")).output().unwrap()),
        answer
    );
}

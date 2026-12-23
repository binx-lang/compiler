//! Code far larger than what people write by hand, as generators do: types
//! with thousands of fields, functions with thousands of variables. Every
//! back end must compile it, and agree.

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-big-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn binx(dir: &PathBuf, llvm: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap()
}

/// Runs the program on the three back ends: the same output from each.
fn runs(dir: &PathBuf, name: &str, src: &str, expected: &str) {
    fs::write(dir.join("app.bx"), src).unwrap();
    for (command, llvm) in [("interp", "1"), ("run", "1"), ("run", "0")] {
        let o = binx(dir, llvm, &[command, "app.bx"]);
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        let err: String = err.chars().take(2000).collect();
        assert!(o.status.success(), "{name}, {command} {llvm}: {err}");
        assert_eq!(out, expected, "{name}, {command} {llvm}: {err}");
    }
}

/// A type with `n` fields of every kind, and what is done with fields: made,
/// read, changed, copied, written as JSON and read back, sent to another
/// process, copied into a closure, and as the fields of an enum's case.
fn wide(n: usize) -> String {
    let kinds = ["Int", "String", "Float", "Decimal", "Int?", "List[Int]"];
    let value = |i: usize| match i % 6 {
        0 => format!("{i}"),
        1 => format!("\"t{i} {{x}}\""),
        2 => format!("{i}.5"),
        3 => format!("{i}.25"),
        4 if i % 4 == 0 => "none".to_string(),
        4 => format!("{i}"),
        _ => format!("[{i}, x]"),
    };
    let list = |f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<Vec<_>>().join(", ");
    let kind = |i: usize| kinds[i % 6];
    // The last six fields, one of each kind.
    let l = n - 6;
    let [a, b, c, d, e, f] = [l, l + 1, l + 2, l + 3, l + 4, l + 5];
    let mut s = String::from("import json\n\ntype Wide {\n");
    for i in 0..n {
        let _ = writeln!(s, "  f{i}: {}", kind(i));
    }
    let _ = write!(
        s,
        "}}

enum Shape {{
  Empty
  Full({})
}}

fn make(x: Int) -> Wide {{
  Wide({})
}}

fn full(x: Int) -> Shape {{
  Full({})
}}

fn changed(w: Wide, by: Int) -> Wide {{
  var c = w
  c.f{a} += by
  c.f{b} = \"{{c.f{b}}}, {{by}}\"
  c.f{c} = c.f{c} * 2.0
  c.f{d} += 1.05
  c.f{e} = by
  c.f{f}.push(by)
  c.f{f}[0] += 1
  c
}}

fn show(w: Wide) {{
  print(w.f{a}, \" \", w.f{b}, \" \", w.f{c}, \" \", w.f{d}, \" \", w.f{e} ?? -1, \" \", w.f{f}.len(), \" \", w.f{f}[0])
}}

fn sender(ch: Channel[Wide], w: Wide) {{
  ch.send(changed(w, 1))
}}

fn main() {{
  let w = make(7)
  show(w)
  show(changed(w, 9))
  show(w)
  let text = json.encode(w)
  let back: Wide? = json.decode(text)
  match back {{
    some(b) -> print(json.encode(b) == text)
    none -> print(\"not read\")
  }}
  match full(3) {{
    Empty -> print(\"empty\")
    Full({}) -> print(a{a}, \" \", a{b}, \" \", a{c}, \" \", a{d}, \" \", a{e} ?? -1, \" \", a{f}.len())
  }}
  let ch: Channel[Wide] = channel()
  spawn sender(ch, w)
  match ch.receive() {{
    some(it) -> show(it)
    none -> print(\"nothing\")
  }}
}}
",
        list(&|i| format!("a{i}: {}", kind(i))),
        list(&value),
        list(&value),
        list(&|i| if i < l {
            "_".to_string()
        } else {
            format!("a{i}")
        }),
    );
    s
}

/// An instruction reaches 4095 or 32760 bytes: fields and variables further
/// away than that stopped the build with an error from the assembler.
#[test]
fn fields_and_variables_beyond_an_instructions_reach() {
    let d = temp("far");
    for n in [600, 4200] {
        let l = n - 6;
        let e = if (l + 4) % 4 == 0 {
            "-1".to_string()
        } else {
            (l + 4).to_string()
        };
        let line = |x: i64, text: &str, by: i64, float: String, dec: String, e: &str, len: i64| {
            format!(
                "{} {text} {float} {dec} {e} {len} {}\n",
                l as i64 + by,
                (l + 5) as i64 + (x != 0) as i64
            )
        };
        let same = line(
            0,
            &format!("t{} 7", l + 1),
            0,
            format!("{}.5", l + 2),
            format!("{}.25", l + 3),
            &e,
            2,
        );
        let changed = |by: i64| {
            line(
                1,
                &format!("t{} 7, {by}", l + 1),
                by,
                format!("{}.0", 2 * (l + 2) + 1),
                format!("{}.30", l + 4),
                &by.to_string(),
                3,
            )
        };
        let expected = format!(
            "{same}{}{same}true\n{l} t{} 3 {}.5 {}.25 {e} 2\n{}",
            changed(9),
            l + 1,
            l + 2,
            l + 3,
            changed(1)
        );
        runs(&d, &format!("{n} fields"), &wide(n), &expected);
    }

    // Variables: numbers, and values that are freed when the function ends.
    let n = 2100;
    let mut s = String::from("fn many(x: Int) -> Int {\n");
    for i in 0..n {
        let _ = writeln!(s, "  var n{i} = x + {i}\n  let s{i} = \"{{x}}-{i}\"");
    }
    let last = n - 1;
    let _ = writeln!(
        s,
        "  let far = fn(k: Int) => n{last} * k + s{last}.len()\n  var t = far(2)\n  for i in 0..10 {{\n    n{last} += i\n  }}\n  n0 = n{last}"
    );
    for i in 0..n {
        let _ = writeln!(s, "  t += n{i} + s{i}.len()");
    }
    s.push_str("  return t\n}\n\nfn main() {\n  print(many(1))\n}\n");
    let text = |i: i64| 2 + i.to_string().len() as i64;
    let n = n as i64;
    let far = 2 * n + text(n - 1);
    let numbers = (n + 45) + (1..n - 1).map(|i| 1 + i).sum::<i64>() + (n + 45);
    let sum = far + numbers + (0..n).map(text).sum::<i64>();
    runs(&d, "variables", &s, &format!("{sum}\n"));
    let _ = fs::remove_dir_all(&d);
}

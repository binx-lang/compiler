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

/// `n` steps of one kind of nesting or chain, as the statements of `main`,
/// where `x` is 3. Each prints one number.
fn steps(shape: &str, n: usize) -> String {
    let r = |s: &str| s.repeat(n);
    let each = |f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<String>();
    match shape {
        // Chains.
        "sum" => format!("print(x{})", r(" + 1")),
        "text" => format!("print((\"a\"{}).len())", r(" + \"b\"")),
        "and" => format!("print(x > 0{})", r(" and x > 0")),
        "coalesce" => format!("let o: Int? = none\nprint({}x)", r("o ?? ")),
        "short if" => format!("print({}x)", r("x > 5 ? 1 : ")),
        "catch" => format!("print({}x)", r("small(x) catch ")),
        "methods" => format!("print(\"abc\"{}.len())", r(".trim()")),
        "else if" => format!(
            "if x == 0 {{\nprint(0)\n}}{} else {{\nprint(x)\n}}",
            each(&|i| format!(" else if x == {} {{\nprint({i})\n}}", i + 9))
        ),
        // One inside another.
        "parentheses" => format!("print({}x{})", r("("), r(")")),
        "right sum" => format!("print({}x{})", r("(1 + "), r(")")),
        "minus" => format!("print({}x)", r("- ")),
        "not" => format!("print({}(x > 0))", r("not ")),
        "calls" => format!("print({}x{})", r("same("), r(")")),
        "lists" => format!("let l = {}x{}\nprint(l.len())", r("["), r("]")),
        "maps" => format!("let m = {}x{}\nprint(m.len())", r("{\"a\": "), r("}")),
        "types" => format!("let l: {}Int{} = []\nprint(l.len())", r("List["), r("]")),
        "if" => format!("{}print(x)\n{}", r("if x > 0 {\n"), r("}\n")),
        "for" => format!(
            "{}print(x)\n{}",
            each(&|i| format!("for _i{i} in 0..1 {{\n")),
            r("}\n")
        ),
        "match" => format!("print({}x\n{})", r("match x {\n9 -> 0\n_ -> "), r("}\n")),
        "closures" => format!(
            "{}print(x)\n{}",
            each(&|i| format!("let f{i} = fn() {{\n")),
            each(&|i| format!("}}\nf{}()\n", n - 1 - i))
        ),
        _ => unreachable!("{shape}"),
    }
}

const CHAINS: [&str; 8] = [
    "sum", "text", "and", "coalesce", "short if", "catch", "methods", "else if",
];
const NESTED: [&str; 12] = [
    "parentheses",
    "right sum",
    "minus",
    "not",
    "calls",
    "lists",
    "maps",
    "types",
    "if",
    "for",
    "match",
    "closures",
];

/// Each shape in a function of its own, called by `main`.
fn all_steps(shapes: &[&str], n: usize) -> (String, String) {
    let mut s = String::from(
        "fn same(n: Int) -> Int {\n  n\n}\n\nfn small(n: Int) -> Int! {\n  if n > 2 {\n    return Invalid(\"big\")\n  }\n  n\n}\n\n",
    );
    let (mut main, mut expected) = (String::new(), String::new());
    for (i, shape) in shapes.iter().enumerate() {
        let _ = writeln!(s, "fn f{i}(x: Int) {{\n{}\n}}\n", steps(shape, n));
        let _ = writeln!(main, "  f{i}(3)");
        let shows = match *shape {
            "sum" | "right sum" => (n + 3).to_string(),
            "text" => (n + 1).to_string(),
            "and" | "not" => "true".to_string(),
            "lists" | "maps" => "1".to_string(),
            "types" => "0".to_string(),
            _ => "3".to_string(),
        };
        let _ = writeln!(expected, "{shows}");
    }
    let _ = write!(s, "fn main() {{\n{main}}}\n");
    (s, expected)
}

/// The compiler follows the code's nesting, and ran out of stack: a crash
/// with no file or line, from 900 parentheses or 1,800 `else if`.
#[test]
fn long_chains_and_deep_nesting() {
    let d = temp("deep");
    let (src, expected) = all_steps(&CHAINS, 3000);
    runs(&d, "chains", &src, &expected);
    let (src, expected) = all_steps(&NESTED, 200);
    runs(&d, "nested", &src, &expected);

    // Up to the limits, without the slower back ends.
    let check = |src: &str| {
        fs::write(d.join("app.bx"), src).unwrap();
        let o = binx(&d, "1", &["interp", "app.bx"]);
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    for shape in CHAINS {
        let (src, expected) = all_steps(&[shape], 19_900);
        let (code, out, err) = check(&src);
        let err: String = err.chars().take(300).collect();
        assert_eq!((code, out), (Some(0), expected), "{shape}: {err}");
    }
    for shape in NESTED {
        let (src, expected) = all_steps(&[shape], 990);
        let (code, out, err) = check(&src);
        let err: String = err.chars().take(300).collect();
        assert_eq!((code, out), (Some(0), expected), "{shape}: {err}");
    }

    // Past them, however far: an error with its file and line.
    for (shapes, limit) in [
        (&CHAINS[..], "a chain of more than 20000 steps ends here"),
        (
            &NESTED[..],
            "the code is nested more than 1000 levels deep here",
        ),
    ] {
        for shape in shapes {
            let (src, _) = all_steps(&[shape], 150_000);
            fs::write(d.join("app.bx"), src).unwrap();
            for command in [&["check"][..], &["build"], &["fmt", "--check"]] {
                let o = binx(&d, "1", &[command, &["app.bx"]].concat());
                let text = [o.stdout, o.stderr].concat();
                let text: String = String::from_utf8_lossy(&text).chars().take(300).collect();
                assert_eq!(o.status.code(), Some(1), "{shape}, {command:?}: {text}");
                assert!(
                    text.contains(limit) && text.contains("app.bx:"),
                    "{shape}, {command:?}: {text}"
                );
            }
        }
    }

    // Strings inside the values of strings.
    let inside = |n: usize| {
        format!(
            "fn main() {{\n  let x = 3\n  print({}x{})\n}}\n",
            "\"{".repeat(n),
            "}\"".repeat(n)
        )
    };
    let (code, out, err) = check(&inside(100));
    assert_eq!((code, out.as_str()), (Some(0), "3\n"), "{err}");
    for n in [102, 20_000] {
        let (code, _, err) = check(&inside(n));
        let err: String = err.chars().take(300).collect();
        assert_eq!(code, Some(1), "{err}");
        assert!(
            err.contains("strings are inside one another more than 100 times here")
                && err.contains("app.bx:3"),
            "{err}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// A chain of small functions, each calling the one before it: every one used
/// to be compiled with a copy of all the others in it (over a minute for these).
#[test]
fn a_long_chain_of_small_functions() {
    let d = temp("chain");
    let mut s = String::from("fn f0(x: Int) -> Int {\n  x + 1\n}\n");
    for i in 1..1000 {
        let _ = write!(
            s,
            "\nfn f{i}(x: Int) -> Int {{\n  f{}(x) + {i}\n}}\n",
            i - 1
        );
    }
    s.push_str("\nfn main() {\n  print(f999(1))\n}\n");
    runs(&d, "chain", &s, "499502\n");

    // At most 8 levels are always inlined, then LLVM decides.
    let o = binx(&d, "1", &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success());
    let ir = fs::read_to_string(d.join("app.ll")).unwrap();
    let count = |end: &str| {
        ir.lines()
            .filter(|l| l.starts_with("define") && l.ends_with(end))
            .count()
    };
    assert!(count(" #1 {") > 800, "{}", count(" #1 {"));
    assert!(count(" #0 {") >= 1000 / 9, "{}", count(" #0 {"));
    let _ = fs::remove_dir_all(&d);
}

/// Loops inside one another: each outer one used to be two loops for LLVM (a
/// loop of chunks around the loop itself), and 300 levels took over 2 s.
#[test]
fn deeply_nested_loops() {
    let d = temp("loops");
    let n = 100;
    let mut s = String::from("fn main() {\n  var s = 0\n");
    for i in 0..n {
        let _ = writeln!(s, "for i{i} in 0..{} {{", if i % 40 == 0 { 2 } else { 1 });
    }
    // `continue` in an outer loop still goes through its check.
    s.push_str("s += 1\n");
    for i in (0..n).rev() {
        let _ = writeln!(s, "if i{i} == 5 {{\ncontinue\n}}\n}}");
    }
    s.push_str("  print(s)\n}\n");
    runs(&d, "loops", &s, "8\n");

    let o = binx(&d, "1", &["build", "app.bx", "-o", "app", "--emit-asm"]);
    assert!(o.status.success());
    let ir = fs::read_to_string(d.join("app.ll")).unwrap();
    // Only the innermost loops run in chunks (and have copies).
    let chunked = ir.lines().filter(|l| l.starts_with("fouter")).count();
    assert!((1..=20).contains(&chunked), "{chunked} loops in chunks");
    let _ = fs::remove_dir_all(&d);
}

/// The outer loops of a deep nest let other processes run: here every loop
/// inside is too short to check by itself, and the nest would take hours.
#[test]
fn deep_loops_share_the_processor() {
    let d = temp("fair");
    let src = "import time

fn busy() {
  var s = 0
  for a in 0..1000000000 {
    for b in 0..60 {
      for c in 0..60 {
        for d in 0..60 {
          s += (a ^ b) + (c & d)
        }
      }
    }
  }
  print(s)
}

fn main() {
  spawn busy()
  for i in 0..5 {
    time.sleep(1)
  }
  print(\"others ran\")
}
";
    fs::write(d.join("app.bx"), src).unwrap();
    let o = binx(&d, "1", &["build", "app.bx", "-o", "app"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let start = std::time::Instant::now();
    let mut p = Command::new(d.join("app"))
        .env("BINX_WORKERS", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    while p.try_wait().unwrap().is_none() {
        if start.elapsed().as_secs() > 60 {
            let _ = p.kill();
            panic!("the loops never let the other process run");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let out = p.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "others ran\n");
    let _ = fs::remove_dir_all(&d);
}

#[repr(C)]
struct Rusage {
    times: [i64; 4],
    maxrss: i64,
    rest: [i64; 14],
}

extern "C" {
    fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut Rusage) -> i32;
}

/// The compiler's memory follows the size of the code. A chain of 19,900
/// `catch` took 3 GB, and GitHub's computers died on it: finding a value's
/// last use, each step kept the variables of all the steps inside it.
#[test]
fn long_chains_in_little_memory() {
    let d = temp("memory");
    let ifs = {
        let step = |i: usize| {
            format!(
                " else if x == {} {{\n  let a = \"{{x}}\"\n  print(a + a)\n}}",
                i + 9
            )
        };
        let steps: String = (0..10_000).map(step).collect();
        format!("fn main() {{\n  let x = 3\n  if x == 0 {{\n  print(0)\n}}{steps} else {{\n  print(x)\n}}\n}}\n")
    };
    let (catches, _) = all_steps(&["catch"], 19_900);
    for (name, src) in [("catch", catches), ("else if", ifs)] {
        fs::write(d.join("app.bx"), src).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["interp", "app.bx"])
            .current_dir(&d)
            .stdout(fs::File::create(d.join("out")).unwrap())
            .spawn()
            .unwrap();
        let mut status = 0;
        let mut used = Rusage {
            times: [0; 4],
            maxrss: 0,
            rest: [0; 14],
        };
        let got = unsafe { wait4(child.id() as i32, &mut status, 0, &mut used) };
        assert_eq!((got, status), (child.id() as i32, 0), "{name}");
        assert_eq!(fs::read_to_string(d.join("out")).unwrap(), "3\n", "{name}");
        // macOS counts bytes, Linux kilobytes.
        let mb = used.maxrss >> if cfg!(target_os = "macos") { 20 } else { 10 };
        assert!(mb < 700, "{name}: {mb} MB");
    }
    let _ = fs::remove_dir_all(&d);
}

/// A few small functions with loops that call each other: each loop is written more than
/// once, so what is called in it was brought in again and again. Two minutes and a
/// gigabyte for these lines.
#[test]
fn small_functions_with_loops_build_in_seconds() {
    let d = temp("small_loops");
    let mut src = String::from(
        "fn near(b: Bytes, at: Int) -> Int {
  var t = at
  for i in 1..b.len() - 3 {
    t += i + 0 <= b.len() - 2 ? b.int16_le(i + 0) : 7
    t += i + 1 <= b.len() - 2 ? b.int16_le(i + 1) : 7
  }
  t
}
",
    );
    for (name, calls) in [("level1", "near"), ("level2", "level1")] {
        let _ = write!(
            src,
            "
fn {name}(b: Bytes, at: Int) -> Int {{
  var t = at
  for i in 1..4 {{
    t += {calls}(b, i)
  }}
  t
}}
"
        );
    }
    src.push_str(
        "
fn all(b: Bytes, size: Int) -> Int {
  var t = 0
  for rec in b.records(size) {
    for i in 1..rec.len() - 3 {
      t += level2(rec, i)
      t += level2(rec, i + 1)
      t += level2(rec, 3)
      t += i + 5 <= rec.len() - 2 ? rec.uint16_be(i + 5) : 7
    }
  }
  t
}

fn main() {
  print(all(\"abcdefghijklmnopqrstuvwxyz\".to_bytes(), 13))
}
",
    );
    let from = std::time::Instant::now();
    runs(&d, "loops", &src, "247644222\n");
    let took = from.elapsed();
    assert!(took < std::time::Duration::from_secs(40), "{took:?}");
}

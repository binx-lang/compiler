//! Random programs (tests/programs/head.bx is what they start with): a few
//! processes that share, change, send and throw away lists, texts, types and
//! Maps, in an order nobody chose. Each one runs in nine ways, with one core
//! or eight, big values freed a few at a time or all at once, by LLVM, by
//! BinX's own code generator and by the interpreter: the answer, a sum of
//! everything it holds, must always be the same.
//!
//! The first program ever written this way found a crash that every other
//! test had missed (two cores changing one value's count).
//!
//!   cargo test --release --test programs                       a few
//!   BINX_PROGRAMS=500 cargo test --release --test programs     many
//!   BINX_PROGRAMS_FROM=1234 BINX_PROGRAMS=1 cargo test ...     that one again

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HEAD: &str = include_str!("programs/head.bx");

// ------------------------------------------------------------ the generator

/// Random numbers that a seed gives again (splitmix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `lo` to `hi`, `hi` left out.
    fn within(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo)
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.within(0, all.len() as u64) as usize]
    }

    /// Two different ones.
    fn two<'a>(&mut self, all: &[&'a str]) -> (&'a str, &'a str) {
        let a = self.within(0, all.len() as u64) as usize;
        let b = (a + self.within(1, all.len() as u64) as usize) % all.len();
        (all[a], all[b])
    }
}

// Every process has these variables, and `h`, its sum so far.
const LISTS: [&str; 3] = ["l0", "l1", "l2"];
const ORDERS: [&str; 2] = ["o0", "o1"];
const TEXTS: [&str; 2] = ["t0", "t1"];

/// An expression that gives a text.
fn text(r: &mut Random) -> String {
    let (l, o, t) = (r.pick(&LISTS), r.pick(&ORDERS), r.pick(&TEXTS));
    let n = r.within(2, 60);
    match r.within(0, 11) {
        0 => "\"w{i}\"".into(),
        1 => format!(
            "\"{} {{h % 97}}\"",
            r.pick(&["Laval", "Montreal", "latte", "bagel"])
        ),
        2 => t.into(),
        3 => format!("at({l}, i + {n})"),
        4 => "p0.city".into(),
        5 => "at(p0.tags, i)".into(),
        6 => format!("city_of({o}, i)"),
        7 => format!("m0[i % {n}] ?? {t}"),
        8 => "p0.note ?? \"no note\"".into(),
        9 => format!("cut({t})"),
        _ => format!("at(few({l}), h % 7)"),
    }
}

/// One statement, as lines. `;` in a template starts a new line.
fn statement(r: &mut Random, depth: u32) -> Vec<String> {
    if depth < 2 && r.within(0, 100) < 18 {
        let mut out = vec![format!(
            "if (h + i) % {} == {} {{",
            r.within(2, 5),
            r.within(0, 2)
        )];
        out.extend(block(r, depth + 1, 4));
        if r.within(0, 10) < 6 {
            out.push("} else {".into());
            out.extend(block(r, depth + 1, 4));
        }
        out.push("}".into());
        return out;
    }
    let (a, b) = r.two(&LISTS);
    let (x, y) = r.two(&ORDERS);
    let (t, k, s) = (r.pick(&TEXTS), r.within(2, 50), text(r));
    let part = r.within(1, 5);
    let line = match r.within(0, 52) {
        0 => format!("for s in {a} {{;{b}.push(s);}}"),
        1 => format!("for s in {a} {{;{b}.push(s);{b}.push(s);}}"),
        2 => format!("{a} = {b}"),
        3 => format!("{a} = []"),
        4 => format!("{a}.push({s})"),
        5 => format!("{a} = {b}.slice(0, {b}.len() / {part})"),
        6 => format!("{a} = doubled({b})"),
        7 => format!("{a} = every({b}, {part})"),
        8 => format!("if {a}.len() > 0 {{;{a}[(h + i) % {a}.len()] = {s};}}"),
        9 => format!("{a}.reverse()"),
        10 => format!("{a}.sort()"),
        11 => format!("{a}.truncate({a}.len() / {part})"),
        12 => format!("match {a}.pop() {{;some(s) -> {{;{b}.push(s);}};none -> {{}};}}"),
        13 => format!("{a} = few({b}).join(\"-\").split(\"a\")"),
        14 => format!("{t} = cut(few({b}).join(\"+\"))"),
        15 => format!("{t} = {s}"),
        16 => format!("{x}.push(Order({s}, {a}, none))"),
        17 => format!("{x}.push(Order({s}, {a}, \"n{{i}}\"))"),
        18 => format!("{x} = renamed({y}, {s})"),
        19 => format!("{x} = {y}"),
        20 => format!("{x} = []"),
        21 => format!("for q in {x} {{;{a}.push(q.city);}}"),
        22 => format!("for q in {x} {{;{y}.push(q);}}"),
        23 => format!("if {x}.len() > 0 {{;p0 = {x}[i % {x}.len()];}}"),
        24 => format!("p0.city = {s}"),
        25 => format!("p0.tags = {a}"),
        26 => format!("{a} = p0.tags"),
        27 => format!("p0.note = {s}"),
        28 => format!(
            "if {x}.len() > 0 {{;var q = {x}[h % {x}.len()];q.city = {s};q.tags = {a};{x}[i % {x}.len()] = q;}}"
        ),
        29 => format!("m0[(h + i) % {k}] = {s}"),
        30 => format!("m0.remove(i % {k})"),
        31 => format!("{a} = m0.values()"),
        32 => "m0 = {}".into(),
        33 => format!("m1[{s}] = {x}"),
        34 => format!("{x} = m1[{s}] ?? {y}"),
        35 => format!("n0.push({a})"),
        36 => format!("if n0.len() > 0 {{;{a} = n0[i % n0.len()];}}"),
        37 => "n0 = []".into(),
        38 => format!("{a} = half({b}, h + i) catch e {{;[e.message];}}"),
        39 => format!("match half({b}, h + {k}) {{;ok(v) -> {{;{a} = v;}};err(_) -> {{}};}}"),
        40 => format!("calls.push(fn(k: Int) -> String => at({a}, k + {k}))"),
        41 => format!("if calls.len() > 0 {{;{a}.push(calls[i % calls.len()](h % 100));}}"),
        42 => format!("h = mix(h, {s})"),
        43 => format!("h = sum(h, {a})"),
        // An entry that's changed and put back, or not every time.
        44 => format!("if h >= 0 {{;var e = m1[{t}] ?? {y};e.push(Order({s}, {a}));m1[{t}] = e;{x} = e;}}"),
        45 => format!("if n0.len() > 0 {{;let at0 = i % n0.len();var e = n0[at0];e.push({s});n0[at0] = e;}}"),
        46 => format!("if {x}.len() > 0 {{;var o = {x}[0];o.tags.push({s});{a} = o.tags;{x}[0] = o;}}"),
        47 => format!("for j in 0..{x}.len() {{;var o = {x}[j];if j % {k} == 1 {{;break;}};o.tags = {a};{x}[j] = o;}}"),
        48 => format!("if h >= 0 {{;var e = m1[\"k\"] ?? [];e.push(Order(\"{{m1.len()}}\", {b}));m1[\"k\"] = e;}}"),
        // A variable whose value goes to another one, for the last time or not.
        49 => format!("{a} = grown({b}, {s})"),
        50 => format!("if h >= 0 {{;let z = {a};var out = z;out.push({s});{b} = out;}}"),
        _ => format!("h = sum_orders(h, {x})"),
    };
    line.split(';').map(String::from).collect()
}

/// One to `most` statements, `most` left out.
fn block(r: &mut Random, depth: u32, most: u64) -> Vec<String> {
    let n = r.within(1, most);
    (0..n).flat_map(|_| statement(r, depth)).collect()
}

fn program(seed: u64) -> String {
    let r = &mut Random(seed);
    let kinds = r.within(2, 4);
    let processes = [2, 4, 8][r.within(0, 3) as usize];
    let mut out = HEAD.to_string();
    for w in 0..kinds {
        let size = [20, 300, 1500, 4000][r.within(0, 4) as usize];
        let rounds = r.within(4, 14);
        out += &format!(
            r#"fn work{w}(id: Int, w: Wires) {{
  var h = id * 7 + 1
  var l0: List[String] = []
  var l1: List[String] = ["{{id}}"]
  var l2: List[String] = []
  var o0: List[Order] = []
  var o1: List[Order] = []
  var n0: List[List[String]] = []
  var m0: Map[Int, String] = {{}}
  var m1: Map[String, List[Order]] = {{}}
  var calls: List[fn(Int) -> String] = []
  var t0 = "text {{id}}"
  var t1 = "other"
  var p0 = Order("Laval", [t0], none)
  for i in 0..{size} {{
    l0.push("name {{id}} {{i}}")
    if i % 8 == 0 {{
      o0.push(Order("city {{i}}", ["tag {{i}}", t1], none))
    }}
  }}
  l2 = l0
  for i in 0..{rounds} {{
"#
        );
        let mut lines: Vec<String> = Vec::new();
        for _ in 0..r.within(5, 16) {
            lines.extend(statement(r, 0));
        }
        for l in LISTS {
            lines.push(format!("{l} = capped({l})"));
        }
        for o in ORDERS {
            lines.push(format!("{o} = capped_orders({o})"));
        }
        lines.push("if n0.len() > 12 or m1.len() > 12 or calls.len() > 12 {".into());
        lines.extend(["n0 = []", "m1 = {}", "calls = []", "}"].map(String::from));
        // Each sends once and receives once a round: nobody waits for ever.
        lines.push(format!("w.texts.send({})", r.pick(&LISTS)));
        lines.push(format!("{} = w.next_texts.receive() ?? []", r.pick(&LISTS)));
        lines.push(format!("w.orders.send({})", r.pick(&ORDERS)));
        lines.push(format!(
            "{} = w.next_orders.receive() ?? []",
            r.pick(&ORDERS)
        ));
        lines.push("h = mix(h, \"{l0.len()} {l1.len()} {o0.len()}\")".into());
        for l in lines {
            out += &format!("    {l}\n");
        }
        // After its rounds a process still receives what the longer ones
        // send, and sends what they wait for.
        out += &format!(
            r#"  }}
  for _ in {rounds}..14 {{
    w.texts.send(l0)
    l0 = w.next_texts.receive() ?? []
    w.orders.send(o0)
    o0 = w.next_orders.receive() ?? []
  }}
  h = sum(sum(sum(h, l0), l1), l2)
  h = sum_orders(sum_orders(h, o0), o1)
  for n in n0 {{
    h = sum(h, n)
  }}
  h = sum(h, m0.values())
  for os in m1.values() {{
    h = sum_orders(h, os)
  }}
  for c in calls {{
    h = mix(h, c(h % 50))
  }}
  h = sum_orders(mix(mix(h, t0), t1), [p0])
  w.done.send(h * (id + 1) % 1_000_000_007)
}}

"#
        );
    }
    out += &format!(
        r#"fn main() {{
  let done: Channel[Int] = channel()
  var texts: List[Channel[List[String]]] = []
  var orders: List[Channel[List[Order]]] = []
  for _ in 0..{processes} {{
    texts.push(channel())
    orders.push(channel())
  }}
"#
    );
    for p in 0..processes {
        let next = (p + 1) % processes;
        out += &format!(
            "  spawn work{}({p}, Wires(texts[{p}], texts[{next}], orders[{p}], orders[{next}], done))\n",
            p % kinds
        );
    }
    out += &format!(
        r#"  var total = 0
  for _ in 0..{processes} {{
    total += done.receive() ?? -1_000_000
  }}
  print("{{total}}")
}}
"#
    );
    out
}

// --------------------------------------------------------------- running it

fn dir(seed: u64) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-programs-{}-{seed}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// What it prints, or how it ended. Frozen is wrong too: 60 seconds at most.
fn said(d: &Path, c: &mut Command) -> String {
    let (o, e) = (d.join("out.txt"), d.join("err.txt"));
    let mut p = c
        .current_dir(d)
        .stdout(Stdio::from(fs::File::create(&o).unwrap()))
        .stderr(Stdio::from(fs::File::create(&e).unwrap()))
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(s) = p.try_wait().unwrap() {
            break s;
        }
        if start.elapsed().as_secs() >= 60 {
            let _ = p.kill();
            let _ = p.wait();
            return "still running after 60 seconds".into();
        }
        std::thread::sleep(Duration::from_millis(3));
    };
    let read = |p: &Path| String::from_utf8_lossy(&fs::read(p).unwrap()).into_owned();
    if status.success() {
        return read(&o).trim().to_string();
    }
    format!("{status}: {}{}", read(&o), read(&e))
}

/// Runs one program every way. What went wrong, if something did.
fn differs(seed: u64) -> Option<String> {
    let d = dir(seed);
    fs::write(d.join("p.bx"), program(seed)).unwrap();
    let mut first: Option<String> = None;
    let mut wrong = |how: String, got: String| {
        let want = first.get_or_insert_with(|| got.clone());
        let number = !got.is_empty() && got.bytes().all(|b| b.is_ascii_digit() || b == b'-');
        (!number || *want != got).then(|| {
            format!(
                "program {seed}, {how}: {got}\n(the first way gave {want}; the program is in {})",
                d.display()
            )
        })
    };
    // The last way stops at the first value touched by a process it doesn't
    // belong to (tests/owner.rs).
    for (at_once, llvm, checked) in [
        (1_000_000_000, "1", false),
        (100, "1", false),
        (7, "1", false),
        (100, "0", false),
        (100, "1", true),
    ] {
        fs::write(
            d.join("binx.json"),
            format!(
                "{{\"name\": \"random\", \"edition\": \"2027\", \"processes\": {{\"free_at_once\": {at_once}}}}}"
            ),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["build", "p.bx", "-o", "p"])
            .args(if checked {
                &["--sanitize", "owner"][..]
            } else {
                &[]
            })
            .env("BINX_LLVM", llvm)
            .current_dir(&d)
            .output()
            .unwrap();
        if !o.status.success() {
            return wrong(
                "built".into(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            );
        }
        for cores in ["1", "8"] {
            let got = said(&d, Command::new(d.join("p")).env("BINX_WORKERS", cores));
            let how = format!(
                "{cores} cores, {at_once} freed at once, LLVM {llvm}, owners checked: {checked}"
            );
            if let Some(w) = wrong(how, got) {
                return Some(w);
            }
        }
    }
    let got = said(
        &d,
        Command::new(env!("CARGO_BIN_EXE_binx")).args(["interp", "p.bx"]),
    );
    if let Some(w) = wrong("the interpreter".into(), got) {
        return Some(w);
    }
    let _ = fs::remove_dir_all(&d);
    None
}

fn setting(name: &str, other: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) => v
            .parse()
            .unwrap_or_else(|_| panic!("{name} must be a number, not {v}")),
        Err(_) => other,
    }
}

#[test]
fn random_programs_say_the_same_every_way() {
    let from = setting("BINX_PROGRAMS_FROM", 1);
    let end = from + setting("BINX_PROGRAMS", 24);
    let next = AtomicU64::new(from);
    let found: Mutex<Vec<String>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= end {
                    return;
                }
                if let Some(w) = differs(seed) {
                    found.lock().unwrap().push(w);
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    assert!(
        found.is_empty(),
        "{} programs:\n{}",
        found.len(),
        found.join("\n\n")
    );
}

#[test]
fn a_seed_gives_the_same_program() {
    assert_eq!(program(42), program(42));
    assert_ne!(program(42), program(43));
}

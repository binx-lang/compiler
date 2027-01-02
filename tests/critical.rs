//! `"critical": true` (src/critical.rs, docs/critical-mode.md): each rule
//! with what it refuses and what it lets through, how a package is judged,
//! and the limits that hold for `main` too.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Place(PathBuf);

/// A project whose binx.json has all a critical program needs.
const PROJECT: &str = r#"{"name": "pump", "edition": "2027", "critical": true, "processes": {"memory": {"each": "16 MB", "together": "64 MB"}}, "sandbox": true}"#;

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("binx-critical-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = Place(d.canonicalize().unwrap());
        p.write("binx.json", PROJECT);
        p
    }

    fn write(&self, file: &str, text: &str) {
        let f = self.0.join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    fn binx(&self, args: &[&str]) -> (Option<i32>, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("binx runs");
        let text = [o.stdout, o.stderr].map(|t| String::from_utf8_lossy(&t).into_owned());
        (o.status.code(), text.concat())
    }

    /// The errors `binx check` gives for `code`: (line, message, help).
    fn errors(&self, code: &str) -> Vec<(usize, String, String)> {
        self.write("main.bx", code);
        let (status, text) = self.binx(&["check", "main.bx"]);
        let mut all: Vec<(usize, String, String)> = Vec::new();
        for l in text.lines() {
            if let Some(m) = l.strip_prefix("error: ") {
                all.push((0, m.to_string(), String::new()));
            } else if let (Some(e), Some(at)) =
                (all.last_mut(), l.trim_start().strip_prefix("--> "))
            {
                e.0 = at.split(':').nth(1).unwrap().parse().unwrap();
            } else if let (Some(e), Some(h)) =
                (all.last_mut(), l.trim_start().strip_prefix("= help: "))
            {
                e.2 = h.to_string();
            }
        }
        assert_eq!(status == Some(0), all.is_empty(), "{text}");
        all
    }

    /// `code` has one mistake: on `line`, saying `msg`, with `help`.
    fn one(&self, code: &str, line: usize, msg: &str, help: &str) {
        let all = self.errors(code);
        assert_eq!(all.len(), 1, "{all:#?}\nin:\n{code}");
        let (l, m, h) = &all[0];
        assert_eq!(*l, line, "{all:#?}\nin:\n{code}");
        assert!(m.contains(msg), "no {msg:?} in {m:?}");
        assert!(h.contains(help), "no {help:?} in {h:?}");
    }

    fn fine(&self, code: &str) {
        let all = self.errors(code);
        assert!(all.is_empty(), "{all:#?}\nin:\n{code}");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "no {part:?} in:\n{text}");
}

#[test]
fn loops_need_a_maximum() {
    let p = Place::new("loops");
    p.one(
        "fn main() {\n  var n = 0\n  while n < 3 {\n    n += 1\n  }\n}\n",
        3,
        "this loop could run forever",
        "say how many times to try: `for turn in 0..100 { ... }`",
    );
    p.one(
        "fn main() {\n  while true {\n    break\n  }\n}\n",
        2,
        "this loop never ends by itself",
        "write `@endless` above `fn main`",
    );
    p.one(
        "fn show(jobs: Channel[Int]) {\n  for j in jobs {\n    print(\"{j}\")\n  }\n}\n\nfn main() {\n  show(channel(4))\n}\n",
        2,
        "this loop waits for messages",
        "receive_within",
    );
    // `@endless` allows its own `while true`, and nothing else.
    p.fine("@endless\nfn main() {\n  while true {\n    for i in 0..3 {\n      print(\"{i}\")\n    }\n  }\n}\n");
    p.one(
        "@endless\nfn main() {\n  var n = 0\n  while true {\n    while n < 3 {\n      n += 1\n    }\n  }\n}\n",
        5,
        "this loop could run forever",
        "for turn in",
    );
    p.one(
        "@endless\nfn main() {\n  let f = fn() {\n    while true {\n      print(\"x\")\n    }\n  }\n  while true {\n    f()\n  }\n}\n",
        4,
        "this loop never ends by itself",
        "for turn in",
    );
    // Lists and numbers end.
    p.fine("fn main() {\n  for x in [1, 2] {\n    for i in 0..x {\n      print(\"{i}\")\n    }\n  }\n}\n");
}

/// Where a loop can hide: every kind of block and expression is looked into.
#[test]
fn no_place_to_hide() {
    let p = Place::new("hide");
    let w = "while n < 1 {\n n += 1\n }";
    for code in [
        format!("if n == 0 {{\n {w}\n }} else {{\n {w}\n }}"),
        format!("match n {{\n 0 -> {{\n {w}\n }}\n _ -> {{\n {w}\n }}\n }}"),
        format!("let a = may() catch e {{\n {w}\n {w}\n 1\n }}\n print(\"{{a}}\")"),
        format!("let f = fn() -> Int {{\n var n = 0\n {w}\n n\n }}\n let g = [f()]\n {w}\n print(\"{{g.len()}}\")"),
        format!("for i in 0..2 {{\n {w}\n }}\n {w}"),
    ] {
        let all = p.errors(&format!(
            "fn may() -> Int! {{\n  1\n}}\n\nfn main() {{\n var n = 0\n {code}\n print(\"{{n}}\")\n}}\n"
        ));
        let loops = all.iter().filter(|e| e.1.starts_with("this loop could")).count();
        assert_eq!((loops, all.len()), (2, 2), "{all:#?}\nin:\n{code}");
    }
    // Waits and stops inside every kind of expression.
    let all = p.errors(
        "type Box {\n  n: Int\n}\n\nfn pick(n: Int) -> Int {\n  n\n}\n\nfn main() {\n  let c: Channel[Int] = channel(2)\n  let xs = [c.receive() ?? 1]\n  let m = {\"a\": c.receive() ?? 1}\n  let b = Box(c.receive() ?? 1)\n  var ys = [1, 2]\n  ys[c.receive() ?? 0] = -(c.receive() ?? 1)\n  print(\"{pick(c.receive() ?? 1)} {xs[0]} {m[\"a\"] ?? 0} {b.n} {ys[0]}\")\n  for i in (c.receive() ?? 0)..(c.receive() ?? 1) {\n    print(\"{i}\")\n  }\n  if (c.receive() ?? 1) == 1 and Box(c.receive() ?? 1).n == 1 {\n    print(\"\" ?: \"{c.receive() ?? 1}\")\n  }\n}\n",
    );
    assert_eq!(all.len(), 11, "{all:#?}");
    assert!(
        all.iter()
            .all(|e| e.1.starts_with("this waits for a message")),
        "{all:#?}"
    );
}

#[test]
fn functions_that_call_themselves() {
    let p = Place::new("recursion");
    p.one(
        "fn fib(n: Int) -> Int {\n  n < 2 ? n : fib(n - 1) + fib(n - 2)\n}\n\nfn main() {\n  print(\"{fib(9)}\")\n}\n",
        2,
        "`fib` calls itself: nothing says how deep it may go",
        "a loop with a maximum",
    );
    p.one(
        "fn a(n: Int) -> Int {\n  n == 0 ? 0 : b(n - 1)\n}\n\nfn b(n: Int) -> Int {\n  c(n)\n}\n\nfn c(n: Int) -> Int {\n  a(n)\n}\n\nfn main() {\n  print(\"{a(9)}\")\n}\n",
        2,
        "`a` calls itself through `b`, then `c`",
        "",
    );
    // A process that starts itself: no stack to fill, but no end either.
    p.one(
        "fn again(n: Int) {\n  if n < 3 {\n    spawn again(n + 1)\n  }\n}\n\nfn main() {\n  again(0)\n}\n",
        3,
        "`again` starts itself again: nothing says how many there may be",
        "process.supervise",
    );
    // Through a function given to another, and one kept in a field.
    p.one(
        "fn twice(f: fn(Int)) {\n  f(1)\n  f(2)\n}\n\nfn step(n: Int) {\n  if n < 9 {\n    twice(step)\n  }\n}\n\nfn main() {\n  step(0)\n}\n",
        8,
        "`step` calls itself",
        "",
    );
    p.one(
        "type Hooks {\n  on: List[fn(Int?)]\n\n  fn fire(self, n: Int) {\n    for h in self.on {\n      h(n)\n    }\n  }\n}\n\nfn step(n: Int?) {\n  Hooks([step]).fire(n ?? 0)\n}\n\nfn main() {\n  step(1)\n}\n",
        6,
        "`Hooks.fire` calls itself through `step`",
        "",
    );
    p.one(
        "fn step(n: Int) {\n  let next = fn() => step(n + 1)\n  next()\n}\n\nfn main() {\n  step(1)\n}\n",
        2,
        "`step` calls itself",
        "",
    );
    // The same when the function comes out of a field: given on, given to `map`, or under the
    // name of a parameter that means something else by then.
    let found = p.errors("type Job {\n  n: Int\n  run: fn(Job) -> Int\n}\n\nfn call(f: fn(Job) -> Int, job: Job) -> Int {\n  f(job)\n}\n\nfn again(job: Job) -> Int {\n  call(job.run, Job(job.n + 1, job.run))\n}\n\nfn main() {\n  print(again(Job(0, again)))\n}\n");
    assert!(
        found
            .iter()
            .any(|(_, m, _)| m.starts_with("`again` calls itself")),
        "{found:?}"
    );
    let found = p.errors("type Job {\n  n: Int\n  run: fn(Job) -> Int\n}\n\nfn again(job: Job) -> Int {\n  let l = [Job(job.n + 1, job.run)].map(job.run)\n  l.len()\n}\n\nfn main() {\n  print(again(Job(0, again)))\n}\n");
    assert!(
        found
            .iter()
            .any(|(_, m, _)| m.starts_with("`again` calls itself")),
        "{found:?}"
    );
    let found = p.errors("type Job {\n  n: Int\n  run: fn(Job) -> Int\n}\n\nfn again(job: Job) -> Int {\n  twice(fn(j) => 1, job)\n}\n\nfn twice(f: fn(Job) -> Int, job: Job) -> Int {\n  for f in [job.run] {\n    return f(Job(job.n + 1, job.run))\n  }\n  f(job)\n}\n\nfn main() {\n  print(again(Job(0, again)))\n}\n");
    assert!(
        found
            .iter()
            .any(|(_, m, _)| m.starts_with("`again` calls itself through `twice`")),
        "{found:?}"
    );
    // Another file's function is named with its file.
    p.write(
        "shapes.bx",
        "import main_part\n\nfn draw(n: Int) {\n  main_part.go(n)\n}\n",
    );
    p.write(
        "main_part.bx",
        "import shapes\n\nfn go(n: Int) {\n  shapes.draw(n)\n}\n",
    );
    let all = p.errors("import main_part\n\nfn main() {\n  main_part.go(1)\n}\n");
    assert_eq!(all.len(), 1, "{all:#?}");
    assert!(
        all[0].1.contains("`go` calls itself through `shapes.draw`")
            || all[0]
                .1
                .contains("`draw` calls itself through `main_part.go`"),
        "{all:#?}"
    );
}

/// A function kept in a list is matched by what it's given: missing values
/// and empty lists fit too, other types don't.
#[test]
fn functions_kept_in_a_list() {
    let p = Place::new("kept");
    let code = |ty: &str, given: &str| {
        format!("fn step(x: {ty}) {{\n  let all: List[fn({ty})] = [step]\n  for f in all {{\n    f({given})\n  }}\n}}\n\nfn main() {{\n  let start: {ty} = {given}\n  step(start)\n}}\n")
    };
    for (ty, given) in [
        ("Int?", "none"),
        ("Int?", "7"),
        ("List[Int]", "[]"),
        ("List[Int]", "[1]"),
        ("List[Int]?", "[1]"),
    ] {
        p.one(&code(ty, given), 2, "`step` calls itself", "");
    }
    // Closures that only call each other, with no function's name to give.
    p.one(
        "type Hooks {\n  on: List[fn(Hooks, Int)] = []\n}\n\nfn main() {\n  let h = Hooks([fn(x: Hooks, n: Int) {\n    for f in x.on {\n      f(x, n + 1)\n    }\n  }])\n  for f in h.on {\n    f(h, 1)\n  }\n}\n",
        8,
        "this function without a name calls itself: nothing says how deep it may go",
        "a loop with a maximum",
    );
    // `f` is kept, but what it's given is of another type.
    p.fine("fn show(n: Int) {\n  let all: List[fn(List[Int])] = [fn(xs: List[Int]) => print(\"{xs.len()} {n}\")]\n  for f in all {\n    f([n])\n  }\n}\n\nfn main() {\n  let f = show\n  f(1)\n}\n");
}

/// Found by a hunt: called where it's kept, `me.go(...)`, it wasn't seen.
#[test]
fn functions_called_where_they_are_kept() {
    let p = Place::new("held");
    let step = "type Step {\n  go: fn(Step, Int) -> Int\n}\n\n";
    p.one(
        &format!("{step}fn deeper(me: Step, n: Int) -> Int {{\n  me.go(me, n + 1) + 1\n}}\n\nfn main() {{\n  let s = Step(deeper)\n  print(s.go(s, 0))\n}}\n"),
        6,
        "`deeper` calls itself: nothing says how deep it may go",
        "a loop with a maximum",
    );
    p.one(
        "fn deeper(all: List[fn(Int) -> Int], n: Int) -> Int {\n  all[0](n)\n}\n\nfn first(n: Int) -> Int {\n  deeper([first], n)\n}\n\nfn main() {\n  print(first(1))\n}\n",
        2,
        "calls itself",
        "",
    );
    // Kept and called, without a way back.
    p.fine(&format!("{step}fn double(_me: Step, n: Int) -> Int {{\n  n * 2\n}}\n\nfn main() {{\n  let s = Step(double)\n  print(s.go(s, 4))\n}}\n"));
}

/// Code that looks like it calls itself, and doesn't.
#[test]
fn functions_that_dont_call_themselves() {
    let p = Place::new("no-recursion");
    // The same helper at two depths, each with another function.
    p.fine("fn twice(f: fn()) {\n  f()\n  f()\n}\n\nfn inner() {\n  print(\"in\")\n}\n\nfn outer() {\n  twice(inner)\n}\n\nfn main() {\n  twice(outer)\n}\n");
    // Functions of other shapes kept in a list.
    p.fine("fn show(n: Int) {\n  let all = [fn(s: String) => print(s)]\n  for f in all {\n    f(\"{n}\")\n  }\n}\n\nfn run(f: fn(Int)) {\n  f(1)\n}\n\nfn main() {\n  run(show)\n}\n");
    // A diamond, and two processes started from one place.
    p.fine("fn leaf(n: Int) {\n  print(\"{n}\")\n}\n\nfn left() {\n  leaf(1)\n}\n\nfn right() {\n  left()\n  leaf(2)\n}\n\nfn main() {\n  left()\n  spawn right()\n  spawn right()\n}\n");
}

#[test]
fn queues_and_waits() {
    let p = Place::new("queues");
    p.one(
        "fn main() {\n  let c: Channel[Int] = channel()\n  c.send(1)\n}\n",
        2,
        "this channel has no size",
        "channel(16)",
    );
    p.one(
        "fn main() {\n  let c: Channel[Int] = channel_named(\"x\")\n  c.send(1)\n}\n",
        2,
        "a named channel has no size",
        "channel(16)",
    );
    p.one(
        "import process\n\nfn work() {\n  print(\"x\")\n}\n\nfn main() {\n  let w = spawn work()\n  process.wait(w)\n}\n",
        9,
        "this waits for as long as it takes",
        "process.wait_within(p, 5_000)",
    );
    p.write(
        "binx.json",
        &PROJECT.replace("\"sandbox\": true", "\"sandbox\": {\"network\": true}"),
    );
    p.one(
        "import net\n\nfn main() {\n  let c = net.connect_within(\"localhost\", 21, 50) catch e {\n    print(e.message)\n    return\n  }\n  print(c.read() ?? \"\")\n}\n",
        8,
        "this waits for as long as it takes",
        "read_within(5_000)",
    );
    let selects = |after: &str| {
        format!("fn main() {{\n  let c: Channel[Int] = channel(2)\n  c.send(1)\n  select {{\n    n = c.receive() -> print(\"{{n ?? 0}}\")\n{after}  }}\n}}\n")
    };
    p.one(
        &selects(""),
        4,
        "this waits for a message for as long as it takes",
        "after 100 -> ...",
    );
    p.fine(&selects("    after 50 -> print(\"late\")\n"));
    p.fine("fn main() {\n  let c: Channel[Int] = channel(2)\n  c.send(1)\n  match c.receive_within(50) {\n    Message(n) -> print(\"{n}\")\n    TimedOut -> print(\"late\")\n    Closed -> print(\"closed\")\n  }\n}\n");
}

#[test]
fn what_stops_and_what_turns_checks_off() {
    let p = Place::new("stops");
    p.one(
        "fn main() {\n  panic(\"no\")\n}\n",
        2,
        "this stops the process on purpose",
        "return error(",
    );
    p.one(
        "fn main() {\n  assert(1 < 2)\n}\n",
        2,
        "this stops the process on purpose",
        "return error(",
    );
    p.one(
        "fn main() {\n  dd(1)\n}\n",
        2,
        "this stops the process on purpose",
        "return error(",
    );
    p.one(
        "import os\n\nfn deep() {\n  os.exit(3)\n}\n\nfn main() {\n  deep()\n  os.exit(1)\n}\n",
        4,
        "this ends the whole program",
        "leave the decision to stop to `main`",
    );
    p.one(
        "fn find() -> Int! {\n  NotFound(\"no\")\n}\n\nfn main() -> ! {\n  print(\"{find()}\")\n}\n",
        6,
        "a failure here (NotFound) would stop the program",
        "catch e",
    );
    // Given to other code, which may call it from anywhere.
    p.one(
        "import os\n\nfn run(f: fn(Int)) {\n  f(3)\n}\n\nfn main() {\n  run(os.exit)\n}\n",
        8,
        "this ends the whole program",
        "leave the decision to stop to `main`",
    );
    p.one(
        "import os\n\nfn run(f: fn()) {\n  f()\n}\n\nfn main() {\n  run(fn() { os.exit(1) })\n}\n",
        8,
        "this ends the whole program",
        "leave the decision to stop to `main`",
    );
    p.one(
        "import process\n\nfn work() {\n  print(\"x\")\n}\n\nfn hold(f: fn(Process) -> process.Exit) {\n  let _ = f(spawn work())\n}\n\nfn main() {\n  hold(process.wait)\n}\n",
        12,
        "this waits for as long as it takes",
        "process.wait_within(p, 5_000)",
    );
    // Two kinds from one line: said once.
    p.one(
        "fn find(n: Int) -> Int! {\n  if n == 1 {\n    return Invalid(\"no\")\n  }\n  NotFound(\"no\")\n}\n\nfn main() -> ! {\n  print(\"{find(1)}\")\n}\n",
        9,
        "a failure here would stop the program",
        "catch e",
    );
    p.fine("fn find() -> Int! {\n  NotFound(\"no\")\n}\n\nfn main() {\n  print(\"{find() catch 0}\")\n}\n");
    p.one(
        "@unchecked(overflow)\nfn add(a: Int, b: Int) -> Int {\n  a + b\n}\n\nfn main() {\n  print(\"{add(1, 2)}\")\n}\n",
        1,
        "`@unchecked` turns off checks",
        "take `@unchecked` out",
    );
    p.one(
        "@trusted(html)\nfn bold(s: String) -> String {\n  \"<b>{s}</b>\"\n}\n\nfn main() {\n  print(bold(\"x\"))\n}\n",
        1,
        "`@trusted` lets text go unchecked",
        "http.escape(name)",
    );
    p.write("main.bx", "fn main() {\n  print(\"on\")\n}\n");
    for (args, flag) in [
        (vec!["--unchecked"], "--unchecked"),
        (vec!["--no-preempt"], "--no-preempt"),
        (vec!["--like-c"], "--like-c"),
        (vec!["--profile", "rust"], "--profile"),
    ] {
        let mut all = vec!["build", "main.bx", "-o", "app"];
        all.extend(args);
        let (code, text) = p.binx(&all);
        assert_ne!(code, Some(0));
        has(
            &text,
            &format!("`{flag}` turns off checks, and this is a critical program"),
        );
    }
    let (code, text) = p.binx(&["run", "--profile", "safe", "main.bx"]);
    assert_eq!(code, Some(0), "{text}");
}

#[test]
fn binx_json_has_the_limits() {
    let p = Place::new("limits");
    let code = "fn main() {\n  print(\"on\")\n}\n";
    p.write("binx.json", "{\"name\": \"pump\", \"edition\": \"2027\",\n\"critical\": true,\n\"build\": {\"profile\": \"go\"}}");
    let all = p.errors(code);
    let said: Vec<(usize, &str)> = all.iter().map(|e| (e.0, e.1.as_str())).collect();
    assert_eq!(
        said,
        [
            (2, "a critical program needs a memory limit"),
            (2, "a critical program needs a sandbox"),
            (
                3,
                "the profile \"go\" turns off checks, and this is a critical program"
            ),
        ]
    );
    let (_, text) = p.binx(&["check", "main.bx"]);
    has(&text, " --> binx.json:2:1");
    has(&text, "3 things to change for a critical program");
    for (memory, said) in [
        ("\"16 MB\"", "for all its processes together"),
        ("{\"together\": \"16 MB\"}", "for each process"),
    ] {
        p.write(
            "binx.json",
            &PROJECT.replace("{\"each\": \"16 MB\", \"together\": \"64 MB\"}", memory),
        );
        p.one(code, 1, said, "\"processes\"");
    }
    p.write(
        "binx.json",
        &PROJECT.replace("true, \"processes\"", "\"yes\", \"processes\""),
    );
    let (status, text) = p.binx(&["check", "main.bx"]);
    assert_ne!(status, Some(0));
    has(&text, "\"critical\" is true");
    // Not asked for: nothing changes.
    p.write(
        "binx.json",
        &PROJECT.replace("\"critical\": true, ", "\"critical\": false, "),
    );
    p.fine("fn main() {\n  while true {\n    break\n  }\n}\n");
}

/// `binx check --critical`: judges what doesn't ask for it, and a file
/// that's only part of a program.
#[test]
fn asked_from_the_command_line() {
    let p = Place::new("asked");
    fs::remove_file(p.0.join("binx.json")).unwrap();
    p.write(
        "main.bx",
        "fn main() {\n  while true {\n    break\n  }\n}\n",
    );
    let (code, text) = p.binx(&["check", "--critical", "main.bx"]);
    assert_eq!(code, Some(1), "{text}");
    has(&text, "a critical program needs a binx.json");
    has(&text, "this loop never ends by itself");
    has(&text, "2 things to change");
    assert_eq!(p.binx(&["check", "main.bx"]).0, Some(0));
    // No `main`: its limits are its program's business.
    p.write(
        "part.bx",
        "fn turn() {\n  while true {\n    break\n  }\n}\n",
    );
    let (code, text) = p.binx(&["check", "--critical", "part.bx"]);
    assert_eq!(code, Some(1), "{text}");
    has(&text, "\n1 thing to change");
    p.write("part.bx", "fn turn() -> Int {\n  1\n}\n");
    let (code, text) = p.binx(&["check", "--critical", "part.bx"]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "ok: part.bx, by the rules for critical programs");
}

/// A package gets one error, with a count of what's in the program: what
/// the program never calls isn't there.
#[test]
fn packages_are_counted() {
    let p = Place::new("package");
    p.write(
        "tools/binx.json",
        "{\"name\": \"tools\", \"edition\": \"2027\"}",
    );
    p.write(
        "tools/tools.bx",
        "import part\n\nfn used() -> Int {\n  var n = 0\n  while n < 3 {\n    n += 1\n  }\n  while n < 5 {\n    n += part.one()\n  }\n  let c: Channel[Int] = channel()\n  c.send(n)\n  c.receive() ?? 0\n}\n\n@trusted\nfn text() -> String {\n  \"x\"\n}\n\nfn fine() -> Int {\n  1\n}\n\nfn never() {\n  panic(\"not in the program\")\n}\n",
    );
    p.write("tools/part.bx", "fn one() -> Int {\n  down(3)\n}\n\nfn down(n: Int) -> Int {\n  n == 0 ? 1 : down(n - 1)\n}\n");
    p.write(
        "binx.json",
        &PROJECT.replace(
            "\"critical\"",
            "\"dependencies\": {\"tools\": \"./tools\"}, \"critical\"",
        ),
    );
    p.one(
        "import tools\n\nfn main() {\n  print(\"{tools.used()}\")\n}\n",
        1,
        "the package tools isn't ready for a critical program: 2 loops without a maximum, 1 function that calls itself, 1 queue without a size, 1 wait without a time limit",
        "`binx check --critical tools.bx` in its folder lists each line",
    );
    p.one(
        "import tools\n\nfn main() {\n  print(tools.text())\n}\n",
        1,
        "program: 1 use of `@trusted`",
        "",
    );
    p.fine("import tools\n\nfn main() {\n  print(\"{tools.fine()}\")\n}\n");

    // Checks turned off count only when your binx.json lets them be.
    p.write(
        "tools/tools.bx",
        "@unchecked\nfn add(a: Int, b: Int) -> Int {\n  if b > 100 {\n    panic(\"too much\")\n  }\n  if a > 100 {\n    panic(\"too much\")\n  }\n  a + b\n}\n",
    );
    let main = "import tools\n\nfn main() {\n  print(\"{tools.add(1, 2)}\")\n}\n";
    p.one(main, 1, "program: 2 places that stop on purpose", "");
    let settings = fs::read_to_string(p.0.join("binx.json")).unwrap();
    p.write(
        "binx.json",
        &settings.replace(
            "\"critical\"",
            "\"build\": {\"allow_unchecked\": [\"tools\"]}, \"critical\"",
        ),
    );
    p.one(
        main,
        1,
        "program: 1 function with its checks off, 2 places",
        "",
    );
    p.write(
        "tools/tools.bx",
        "import part\n\nfn used() -> Int {\n  var n = 0\n  while n < 3 {\n    n += part.one()\n  }\n  n\n}\n",
    );

    // Reached only through another package: at your import of that one's
    // file there's nothing to point at but its own import.
    p.write(
        "outer/binx.json",
        "{\"name\": \"outer\", \"edition\": \"2027\", \"dependencies\": {\"tools\": \"../tools\"}}",
    );
    p.write(
        "outer/outer.bx",
        "import tools\n\nfn go() -> Int {\n  tools.used()\n}\n",
    );
    p.write(
        "binx.json",
        &PROJECT.replace(
            "\"critical\"",
            "\"dependencies\": {\"outer\": \"./outer\"}, \"critical\"",
        ),
    );
    p.one(
        "import outer\n\nfn main() {\n  print(\"{outer.go()}\")\n}\n",
        1,
        "the package tools isn't ready",
        "",
    );

    // C, from a package and your own.
    p.write(
        "tools/tools.bx",
        "extern fn three() -> Int\n\nfn go() -> Int {\n  three()\n}\n",
    );
    p.write(
        "tools/c/t.c",
        "#include \"binx.h\"\nint64_t three(void) { return 3; }\n",
    );
    p.write(
        "binx.json",
        &PROJECT.replace("\"critical\"", "\"dependencies\": {\"tools\": \"./tools\"}, \"permissions\": {\"tools\": [\"c\"]}, \"critical\""),
    );
    p.one(
        "import tools\n\nfn main() {\n  print(\"{tools.go()}\")\n}\n",
        1,
        "program: 1 C function",
        "use a package written only in BinX",
    );
    p.write(
        "c/t.c",
        "#include \"binx.h\"\nint64_t four(void) { return 4; }\n",
    );
    p.one(
        "extern fn four() -> Int\n\nfn main() {\n  print(\"{four()}\")\n}\n",
        1,
        "`four` is C code, which BinX can't check",
        "another program",
    );
}

/// Both memory limits hold for `main` too, and a good program runs.
#[test]
fn the_program_runs_within_its_limits() {
    let p = Place::new("runs");
    p.write("main.bx", include_str!("critical/pump.bx"));
    let (code, text) = p.binx(&["run", "main.bx"]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, include_str!("critical/pump.out"));
    has(&text, "  every process starts with a memory limit of 16 MB");
    has(&text, "  the processes share a memory limit of 64 MB");
    has(&text, "  critical: code that breaks a rule isn't built");
    has(&text, "  @endless on `watch`");

    let grow = "import time\n\nfn main() {\n  var xs: List[Int] = []\n  for i in 0..4_000 {\n    for j in 0..1_000 {\n      xs.push(i + j)\n    }\n    if i % 100 == 0 {\n      time.sleep(1)\n    }\n  }\n  print(\"held {xs.len()}\")\n}\n";
    p.write("main.bx", grow);
    let (code, text) = p.binx(&["run", "main.bx"]);
    assert_eq!(code, Some(101), "{text}");
    has(&text, "stopped: it used more than 16 MB, its memory limit");
    p.write(
        "binx.json",
        &PROJECT
            .replace("\"16 MB\"", "\"64 MB\"")
            .replace("\"together\": \"64 MB\"", "\"together\": \"12 MB\""),
    );
    let (code, text) = p.binx(&["run", "main.bx"]);
    assert_eq!(code, Some(101), "{text}");
    has(&text, "stopped: its group went over 12 MB");
    // The same without "critical": the limits are for what `main` starts.
    p.write("binx.json", &PROJECT.replace("\"critical\": true, ", ""));
    let (code, text) = p.binx(&["run", "main.bx"]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, "held 4000000");
}

/// The guide's program is the one these tests run, and its rules are ours.
#[test]
fn the_guide_is_right() {
    let page = include_str!("../docs/critical-mode.md");
    has(page, include_str!("critical/pump.bx"));
    let p = Place::new("guide");
    let from = page.find("{\n  \"name\": \"pump\"").unwrap();
    let to = from + page[from..].find("```").unwrap();
    p.write("binx.json", &page[from..to]);
    p.write("main.bx", include_str!("critical/pump.bx"));
    let (code, text) = p.binx(&["run", "main.bx"]);
    assert_eq!(code, Some(0), "{text}");
    has(&text, include_str!("critical/pump.out"));
    let shown = "  = help: use another package, or ask its authors";
    has(page, shown);
}

/// Tests may loop and wait as they like: they aren't in the program.
#[test]
fn tests_are_free() {
    let p = Place::new("tests");
    p.write("pump.bx", "fn beat() -> Int {\n  72\n}\n");
    p.write(
        "pump_test.bx",
        "import pump\n\nfn test_beats() {\n  let c: Channel[Int] = channel()\n  var n = 0\n  while n < 3 {\n    n += 1\n    c.send(pump.beat())\n  }\n  assert_eq(c.receive() ?? 0, 72)\n}\n",
    );
    let (code, text) = p.binx(&["test"]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = p.binx(&["check", "pump_test.bx"]);
    assert_eq!(code, Some(0), "{text}");
}

#[test]
fn endless_is_for_one_loop() {
    let p = Place::new("endless");
    p.one(
        "@endless\nfn main() {\n  print(\"x\")\n}\n",
        1,
        "`main` has none",
        "take `@endless` out",
    );
    p.one(
        "@endless\nfn main() {\n  if true {\n    while true {\n      break\n    }\n  } else {\n    for i in 0..1 {\n      while true {\n        break\n      }\n    }\n  }\n}\n",
        1,
        "`main` has 2",
        "keep the one loop",
    );
    p.one(
        "type Pump {\n  n: Int\n\n  @endless\n  fn go(self) {\n    print(\"{self.n}\")\n  }\n}\n\nfn main() {\n  Pump(1).go()\n}\n",
        4,
        "`Pump.go` has none",
        "",
    );
    // Found wherever it is.
    for body in [
        "  match 1 {\n    1 -> {\n      while true {\n        break\n      }\n    }\n    _ -> print(\"x\")\n  }\n",
        "  let n = may() catch e {\n    while true {\n      break\n    }\n    1\n  }\n  print(\"{n}\")\n",
        "  var n = 0\n  n = if n == 0 {\n    while true {\n      break\n    }\n    1\n  } else {\n    2\n  }\n  print(\"{n}\")\n",
    ] {
        p.fine(&format!("fn may() -> Int! {{\n  1\n}}\n\n@endless\nfn turn() {{\n{body}}}\n\nfn main() {{\n  turn()\n  print(\"{{may() catch 0}}\")\n}}\n"));
    }
}

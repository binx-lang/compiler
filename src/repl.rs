//! `binx repl`: type BinX and see the result at once, like `php artisan
//! tinker`, Python or Node. It runs on the interpreter the playground uses.
//!
//! How it works: the session is a program. Declarations (`fn`, `type`,
//! `enum`, `import`) go at the top level, everything else into `main`, in
//! order. Each line is checked as part of that program, so errors are the
//! compiler's own. The program then runs again from the start and only the
//! new output is shown (a session is replayed: something random or the
//! clock can give a different value the second time). An expression shows
//! its value; a line with an error is left out of the session.

use std::io::{BufRead, IsTerminal, Write};
use std::time::{Duration, Instant};

use crate::{edition, frontend, interp};

/// The longest one line may run (a replay included).
const LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Session {
    /// Top-level declarations, as typed.
    items: Vec<String>,
    /// The statements of `main`. (A value that was only looked at is `let _ = ...`, as
    /// a file needs it.)
    body: Vec<String>,
    /// What the session printed so far (stdout), to show only what's new.
    shown: String,
}

/// What came of checking and running a program.
enum Outcome {
    /// It checked and ran: stdout, stderr, exit code.
    Ran { out: String, err: String, code: i32 },
    /// It didn't check: the rendered error.
    Error(String),
}

impl Session {
    fn source(&self, extra_item: Option<&str>, extra_body: Option<&str>) -> String {
        let mut s = String::new();
        // Imports first: they must come before the rest.
        let items: Vec<&str> = self
            .items
            .iter()
            .map(String::as_str)
            .chain(extra_item)
            .collect();
        for i in items
            .iter()
            .filter(|i| i.trim_start().starts_with("import "))
        {
            s.push_str(i);
            s.push('\n');
        }
        for i in items
            .iter()
            .filter(|i| !i.trim_start().starts_with("import "))
        {
            s.push('\n');
            s.push_str(i);
            s.push('\n');
        }
        s.push_str("\nfn main() -> ! {\n");
        // As typed: a text that goes on over several lines keeps its spaces.
        let body = self.body.iter().map(String::as_str);
        for b in body.chain(extra_body) {
            s.push_str(b);
            s.push('\n');
        }
        s.push_str("}\n");
        s
    }
}

fn run_source(src: &str) -> Outcome {
    let l = match frontend::load_in("repl.bx", src, edition::LATEST) {
        Ok(l) => l,
        Err((sm, d)) => return Outcome::Error(sm.render(&d, std::io::stderr().is_terminal())),
    };
    // Unused variables are fine here: they're for later lines.
    let Some(prog) = interp::compile(&l.prog, &l.checked, l.sm) else {
        return Outcome::Error("error: the session has no `main` (this is a binx bug)\n".into());
    };
    let start = Instant::now();
    let wall = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0)
    };
    let mut vm = interp::Vm::new(
        prog,
        Box::new(move || start.elapsed().as_millis() as i64),
        Box::new(wall),
    );
    let (mut out, mut err) = (String::new(), String::new());
    loop {
        let st = vm.run(1_000_000);
        out.push_str(&std::mem::take(&mut vm.out));
        err.push_str(&std::mem::take(&mut vm.err));
        match st {
            interp::Status::Done(code) => return Outcome::Ran { out, err, code },
            _ if start.elapsed() > LIMIT => {
                err.push_str(&format!(
                    "error: stopped after {} seconds (a loop that doesn't end?)\n",
                    LIMIT.as_secs()
                ));
                return Outcome::Ran { out, err, code: 1 };
            }
            interp::Status::Running => {}
            interp::Status::Idle(ms) => {
                std::thread::sleep(Duration::from_millis(ms.clamp(0, 200) as u64))
            }
        }
    }
}

/// Alone on a line, these are commands, whatever was begun before.
const COMMANDS: &[&str] = &[":quit", ":q", ":exit", ":reset", ":show", ":help", ":h"];

/// Whether braces, brackets and parentheses are all closed (outside strings
/// and comments).
fn complete(text: &str) -> bool {
    // (Looked at in both ways: a text with a lone `{` is a mistake to say, not one to wait for.)
    // And what a mark belongs to stands on the next line.
    let last = text.trim_end().lines().last().unwrap_or("").trim_start();
    let marks_the_next = last.starts_with("#[") || last.starts_with('@');
    !marks_the_next && (all_closed(text) || after_code(text, false).is_some())
}

/// What comes after this code, which ends at the end or (`inside`) at the `}` that closes
/// a text's `{`. Here `"{xs.join("(")}"` is one text, with code in it.
fn after_code(mut rest: &str, inside: bool) -> Option<&str> {
    let mut depth = 0i32;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |n| &rest[n..]);
            continue;
        }
        if rest.starts_with("/*") {
            rest = past(&rest[2..], "*/")?;
            continue;
        }
        if c == '\'' {
            rest = past(&rest[1..], "'")?;
            continue;
        }
        if c == '"' {
            let ends = if rest.starts_with("\"\"\"") {
                "\"\"\""
            } else {
                "\""
            };
            rest = &rest[ends.len()..];
            loop {
                if let Some(after) = rest.strip_prefix(ends) {
                    rest = after;
                    break;
                }
                let c = rest.chars().next()?;
                rest = &rest[c.len_utf8()..];
                match c {
                    '\\' => rest = &rest[rest.chars().next()?.len_utf8()..],
                    '{' => rest = after_code(rest, true)?,
                    _ => {}
                }
            }
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '}' if inside && depth == 0 => return Some(rest),
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    (!inside && depth <= 0).then_some(rest)
}

fn all_closed(text: &str) -> bool {
    let mut depth = 0i32;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let ends = match c {
            '/' if rest.starts_with("//") => {
                rest = rest.find('\n').map_or("", |n| &rest[n..]);
                continue;
            }
            '/' if rest.starts_with("/*") => "*/",
            '"' if rest.starts_with("\"\"\"") => "\"\"\"",
            '"' => "\"",
            '\'' => "'",
            _ => {
                match c {
                    '{' | '(' | '[' => depth += 1,
                    '}' | ')' | ']' => depth -= 1,
                    _ => {}
                }
                rest = &rest[c.len_utf8()..];
                continue;
            }
        };
        let Some(after) = past(&rest[ends.len()..], ends) else {
            return false;
        };
        rest = after;
    }
    depth <= 0
}

/// What comes after the `ends` that closes a string or a comment.
fn past<'a>(mut rest: &'a str, ends: &str) -> Option<&'a str> {
    loop {
        if let Some(after) = rest.strip_prefix(ends) {
            return Some(after);
        }
        let c = rest.chars().next()?;
        rest = &rest[c.len_utf8()..];
        if c == '\\' && ends != "*/" {
            rest = &rest[rest.chars().next()?.len_utf8()..];
        }
    }
}

/// `fn` and `double`, of a declaration with whatever stands before it (`@inline`,
/// `#[Model(table: "orders")]`, `private`).
fn declared(item: &str) -> (&str, &str) {
    let mut words = item
        .split(|c: char| c == '(' || c == '{' || c.is_whitespace())
        .filter(|w| !w.is_empty());
    let kinds = [
        "fn",
        "type",
        "enum",
        "import",
        "interface",
        "extend",
        "extern",
    ];
    let kind = words.find(|w| kinds.contains(w)).unwrap_or("");
    (kind, words.next().unwrap_or(""))
}

fn is_item(text: &str) -> bool {
    let t = text.trim_start();
    let words = [
        "fn ",
        "type ",
        "enum ",
        "import ",
        "interface ",
        "extend ",
        "private ",
        "@",
        "#[",
    ];
    words.iter().any(|k| t.starts_with(k))
}

/// The value part of a `dump` line: `  x = 42` → `42` (later lines of a
/// value written over several lines keep their shape).
fn dumped_value(err: &str) -> Option<String> {
    let at = err.rfind("dump at repl.bx:")?;
    let rest = &err[at..];
    let mut lines = rest.lines().skip(1);
    let first = lines.next()?;
    let (_, v) = first.split_once(" = ")?;
    let mut out = v.to_string();
    for l in lines {
        out.push('\n');
        out.push_str(l.strip_prefix("  ").unwrap_or(l));
    }
    Some(out)
}

/// One input: returns what to show.
fn eval(s: &mut Session, input: &str) -> String {
    let input = input.trim_end();
    if is_item(input) {
        return match run_source(&s.source(Some(input), None)) {
            Outcome::Error(e) => e,
            Outcome::Ran { .. } => {
                s.items.push(input.to_string());
                let (kind, name) = declared(input);
                format!("ok: {kind} {name}\n")
            }
        };
    }
    // An expression: show its value.
    let mut value = None;
    if !input.contains('\n') {
        let probe = format!("dump({input})");
        if let Outcome::Ran { out, err, code } = run_source(&s.source(None, Some(&probe))) {
            if code != 0 {
                return new_part(&s.shown, &out) + &unwrap_probe(&err, &probe, input);
            }
            // `<value>`: a call with no result (`print(...)`), a statement.
            if let Some(v) = dumped_value(&err).filter(|v| v != "<value>") {
                value = Some(new_part(&s.shown, &out) + &v + "\n");
            }
        }
    }
    // One that can't stand inside a call: over several lines, with a comment
    // after it, or a `var fn`, which changes what it's called on.
    if value.is_none() {
        let kept = format!("let {KEPT} = {input}");
        let probe = format!("{kept}\ndump({KEPT})");
        if let Outcome::Ran { out, err, code } = run_source(&s.source(None, Some(&probe))) {
            if code != 0 {
                return new_part(&s.shown, &out) + &unwrap_probe(&err, &kept, input);
            }
            if let Some(v) = dumped_value(&err).filter(|v| v != "<value>") {
                value = Some(new_part(&s.shown, &out) + &v + "\n");
            }
        }
    }
    if let Some(shown) = value {
        // A call can change something (`xs.pop()`): it joins the session.
        if input.contains('(') {
            let code = format!("let _ = {input}");
            if let Outcome::Ran { out, code: 0, .. } = run_source(&s.source(None, Some(&code))) {
                s.body.push(code);
                s.shown = out;
            }
        }
        return shown;
    }
    // A statement: it joins the session.
    match run_source(&s.source(None, Some(input))) {
        Outcome::Error(e) => e,
        Outcome::Ran { out, err, code } => {
            let shown = new_part(&s.shown, &out);
            if code != 0 {
                // A run-time error: the line is left out.
                return shown + &err;
            }
            // `return`: nothing typed after it would ever run.
            if input.contains("return") || input.contains("exit") {
                let and_on = format!("{input}\ndump(\"{GOES_ON}\")");
                match run_source(&s.source(None, Some(&and_on))) {
                    Outcome::Ran { err, .. } if err.contains(GOES_ON) => {}
                    _ => return shown + &err + ENDS,
                }
            }
            s.body.push(input.to_string());
            s.shown = out;
            shown + &err
        }
    }
}

/// Shown after a line that may end everything, to see whether it did.
const GOES_ON: &str = "the session goes on";
const ENDS: &str =
    "error: this ends the session, and nothing after it would run: it was left out (`:quit` leaves)\n";

/// What the value of a line is called while it's shown.
const KEPT: &str = "value_of_this_line";

/// An error in a line that was written inside more code to see its value: shown
/// as you typed it, with the marks under it moved back.
fn unwrap_probe(err: &str, probe: &str, input: &str) -> String {
    let first = input.lines().next().unwrap_or(input);
    let probe = probe.lines().next().unwrap_or(probe);
    let moved = probe.find(first).unwrap_or(0);
    let mut out = String::new();
    let mut after = false;
    for line in err.lines() {
        if after && line.contains('|') && line.contains('^') {
            let (bar, marks) = line.split_at(line.find('|').unwrap() + 1);
            out.push_str(bar);
            out.push_str(&marks.replacen(&" ".repeat(moved), "", 1));
        } else if line.contains(probe) {
            out.push_str(&line.replacen(probe, first, 1));
        } else {
            out.push_str(line);
        }
        after = line.contains(probe);
        out.push('\n');
    }
    out
}

/// What the session is, ready for a file.
fn show(s: &Session) -> String {
    let mut out = String::new();
    for i in &s.items {
        out.push_str(i);
        out.push('\n');
    }
    for line in &s.body {
        out.push_str(line);
        out.push('\n');
    }
    if out.is_empty() {
        out.push_str("(nothing yet)\n");
    }
    out
}

/// What `now` printed after what was already shown.
fn new_part(before: &str, now: &str) -> String {
    now.strip_prefix(before).unwrap_or(now).to_string()
}

const HELP: &str = "\
Type BinX: an expression shows its value, a statement (`let`, `var`, a loop)
joins the session, `fn`, `type`, `enum` and `import` add a declaration.
An unfinished line (an open `{`, `(` or `[`) continues on the next one.

  :show    what you've typed so far (the lines that worked)
  :reset   start over
  :help    this
  :quit    leave (or Ctrl-D)
";

pub fn run(args: &[String]) {
    if let Some(a) = args.first() {
        crate::mistyped(format!("`binx repl` takes nothing, not `{a}`"));
    }
    let tty = std::io::stdin().is_terminal();
    if tty {
        println!(
            "BinX {} repl: type BinX and press Enter (:help for help, Ctrl-D to leave)",
            crate::VERSION
        );
    }
    let mut s = Session::default();
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        let mut input = String::new();
        loop {
            if tty {
                print!("{}", if input.is_empty() { "binx> " } else { "  ... " });
                std::io::stdout().flush().ok();
            }
            let Some(Ok(line)) = lines.next() else {
                if tty {
                    println!();
                }
                return;
            };
            // A command gets through a forgotten quote or parenthesis.
            if COMMANDS.contains(&line.trim()) {
                input = line;
                break;
            }
            if !input.is_empty() {
                input.push('\n');
            }
            input.push_str(&line);
            if complete(&input) {
                break;
            }
        }
        let cmd = input.trim();
        let reply = match cmd {
            "" => continue,
            ":quit" | ":q" | ":exit" | "exit" | "quit" => return,
            ":help" | ":h" | "help" => HELP.to_string(),
            ":reset" => {
                s = Session::default();
                "ok: started over\n".into()
            }
            ":show" => show(&s),
            _ if cmd.starts_with(':') => {
                format!("error: there's no `{cmd}`: :show, :reset, :help or :quit\n")
            }
            _ => eval(&mut s, &input),
        };
        print!("{reply}");
        std::io::stdout().flush().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session() {
        let mut s = Session::default();
        assert_eq!(eval(&mut s, "1 + 2"), "3\n");
        assert_eq!(eval(&mut s, "let city = \"Montreal\""), "");
        assert_eq!(eval(&mut s, "city.len()"), "8\n");
        assert_eq!(
            eval(&mut s, "print(\"Bonjour {city}\")"),
            "Bonjour Montreal\n"
        );
        // Replayed, but shown once.
        assert_eq!(eval(&mut s, "var n = 0"), "");
        assert_eq!(eval(&mut s, "n += 5"), "");
        assert_eq!(eval(&mut s, "n"), "5\n");
        assert!(eval(&mut s, "fn double(x: Int) -> Int {\n  x * 2\n}").starts_with("ok: fn double"));
        assert_eq!(eval(&mut s, "double(n)"), "10\n");
        // An error leaves the session as it was.
        assert!(eval(&mut s, "let y: Int = \"no\"").contains("error"));
        assert!(eval(&mut s, "y").contains("error"));
        assert_eq!(eval(&mut s, "[1, 2, 3]"), "[1, 2, 3]\n");
        // An error in an expression shows the line as typed.
        let e = eval(&mut s, "[1][5]");
        assert!(e.contains("| [1][5]") || e.contains("  [1][5]"), "{e}");
        assert!(!e.contains("dump("), "{e}");
        assert!(show(&s).starts_with("fn double") && show(&s).contains("n += 5\n"));
    }

    /// It was kept, and every line after it was refused.
    #[test]
    fn a_line_that_ends_everything() {
        let mut s = Session::default();
        assert_eq!(eval(&mut s, "let a = 5"), "");
        for line in ["return", "if a > 1 {\n  return\n}"] {
            assert!(
                eval(&mut s, line).contains("this ends the session"),
                "{line}"
            );
            assert_eq!(eval(&mut s, "a"), "5\n");
        }
        assert_eq!(eval(&mut s, "if a > 9 {\n  return\n}"), "");
        assert_eq!(
            eval(&mut s, "let f = fn(x: Int) -> Int { return x + 1 }"),
            ""
        );
        assert_eq!(eval(&mut s, "f(a)"), "6\n");
    }

    /// The first waited for more for ever; the others were taken for statements.
    #[test]
    fn brackets_in_a_text_and_every_declaration() {
        assert!(complete("print(\"{xs.join(\"(\")}\")"));
        assert!(complete("print(\"\"\"{xs.join(\"{\")} )\"\"\")"));
        assert!(complete("print(\"a { b\")"), "a mistake to say");
        assert!(complete("f(')', \"\\{\") // ("));
        assert!(!complete("fn f() { print(\"}\")"));
        assert!(!complete("print(\"{xs.join(\"(\")}\", ["));
        assert!(!complete("/* ("));
        assert!(!complete("#[Mark]") && !complete("@inline\n"));
        assert!(complete("#[Mark]\ntype T {\n  a: Int\n}"));
        let mut s = Session::default();
        for (code, said) in [
            ("interface Named {\n  fn name(self) -> String\n}", "ok: interface Named\n"),
            ("private fn two() -> Int { 2 }", "ok: fn two\n"),
            ("#[Mark]\ntype Table { name: String = \"\" }", "ok: type Table\n"),
            ("#[Table(name: \"orders\")]\ntype Order implements Named {\n  id: Int\n  fn name(self) -> String { \"order {self.id}\" }\n}", "ok: type Order\n"),
            ("extend String { fn twice(self) -> String { self + self } }", "ok: extend String\n"),
            ("@inline\nfn three() -> Int { two() + 1 }", "ok: fn three\n"),
        ] {
            assert_eq!(eval(&mut s, code), said, "{code}");
        }
        assert_eq!(
            eval(&mut s, "\"{Order(4).name()} {\"a\".twice()} {three()}\""),
            "\"order 4 aa 3\"\n"
        );
    }

    /// Each of these gave a wrong answer, or ended the repl.
    #[test]
    fn what_a_newcomer_typed() {
        let mut s = Session::default();
        assert_eq!(eval(&mut s, "var xs = [1, 2, 3]"), "");
        assert_eq!(eval(&mut s, "xs.pop()"), "3\n");
        assert_eq!(eval(&mut s, "xs"), "[1, 2]\n");
        assert_eq!(eval(&mut s, "xs.remove_at(0)"), "1\n");
        assert_eq!(eval(&mut s, "xs"), "[2]\n");
        // A `var fn` with an answer, and a failure as a value.
        let counter = "type Counter {\n  n: Int\n  var fn up(self) -> Int {\n    self.n += 1\n    self.n\n  }\n}";
        assert!(eval(&mut s, counter).starts_with("ok"));
        assert_eq!(eval(&mut s, "var c = Counter(4)"), "");
        assert_eq!(eval(&mut s, "c.up()"), "5\n");
        assert_eq!(eval(&mut s, "c.up()"), "6\n");
        assert_eq!(eval(&mut s, "c.n"), "6\n");
        let e = eval(&mut s, "NotFound(\"x\")");
        assert!(
            e.contains("message: \"x\"") && e.contains("NotFound"),
            "{e}"
        );
        // A comment after it, several lines, and a text that keeps its spaces.
        assert_eq!(eval(&mut s, "2 // c"), "2\n");
        assert_eq!(eval(&mut s, "(1 +\n  2)"), "3\n");
        assert_eq!(eval(&mut s, "let t = \"a\nb\""), "");
        assert_eq!(eval(&mut s, "t.len()"), "3\n");
        // `print` shows its line once, now and after other lines.
        assert_eq!(eval(&mut s, "print(\"Laval\")"), "Laval\n");
        assert_eq!(eval(&mut s, "1"), "1\n");
        // An error over two lines shows the line as typed.
        let e = eval(&mut s, "[1][\n5]");
        assert!(!e.contains(KEPT) && e.contains("out of bounds"), "{e}");
        assert!(show(&s).contains("\nlet _ = xs.pop()\n"), "{}", show(&s));
    }

    #[test]
    fn unfinished_lines() {
        assert!(complete("2 // it's (open"));
        assert!(complete("'{' /* \" */"));
        assert!(!complete("\"\"\"\n  \"a\""));
        assert!(!complete("fn f() {"));
        assert!(complete("fn f() {\n}"));
        assert!(complete("print(\"{\")"));
    }
}

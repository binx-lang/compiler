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
    /// The statements of `main`, as typed.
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
        for b in self.body.iter().map(String::as_str).chain(extra_body) {
            for line in b.lines() {
                s.push_str("  ");
                s.push_str(line);
                s.push('\n');
            }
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

/// Whether braces, brackets and parentheses are all closed (outside strings).
fn complete(text: &str) -> bool {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for c in text.chars() {
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth <= 0 && !in_str
}

fn is_item(text: &str) -> bool {
    let t = text.trim_start();
    ["fn ", "type ", "enum ", "import ", "@"]
        .iter()
        .any(|k| t.starts_with(k))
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
                let name = input
                    .split(|c: char| c == '(' || c == '{' || c.is_whitespace())
                    .filter(|w| !w.is_empty())
                    .nth(1)
                    .unwrap_or("");
                format!(
                    "ok: {} {name}\n",
                    input.split_whitespace().next().unwrap_or("")
                )
            }
        };
    }
    // An expression: show its value.
    let probe = format!("dump({input})");
    if !input.contains('\n') {
        if let Outcome::Ran { out, err, code } = run_source(&s.source(None, Some(&probe))) {
            let mut shown = new_part(&s.shown, &out);
            if code != 0 {
                return shown + &unwrap_probe(&err, input);
            }
            // `<value>`: a call with no result (`print(...)`), a statement.
            if let Some(v) = dumped_value(&err).filter(|v| v != "<value>") {
                shown.push_str(&v);
                shown.push('\n');
                return shown;
            }
        }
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
            s.body.push(input.to_string());
            s.shown = out;
            shown + &err
        }
    }
}

/// An error inside `dump(input)`: shown as the line you typed, with the
/// marks under it moved back.
fn unwrap_probe(err: &str, input: &str) -> String {
    let probe = format!("dump({input})");
    let mut out = String::new();
    let mut after = false;
    for line in err.lines() {
        if after && line.contains('|') && line.contains('^') {
            let (bar, marks) = line.split_at(line.find('|').unwrap() + 1);
            out.push_str(bar);
            out.push_str(&marks.replacen("     ", "", 1));
        } else if line.contains(&probe) {
            out.push_str(&line.replacen(&probe, input, 1));
        } else {
            out.push_str(line);
        }
        after = line.contains(&probe);
        out.push('\n');
    }
    out
}

/// What the session is, as you typed it.
fn show(s: &Session) -> String {
    let mut out = String::new();
    for i in &s.items {
        out.push_str(i);
        out.push('\n');
    }
    for b in &s.body {
        out.push_str(b);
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
        crate::fail(format!("`binx repl` takes nothing, not `{a}`"));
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

    #[test]
    fn unfinished_lines() {
        assert!(!complete("fn f() {"));
        assert!(complete("fn f() {\n}"));
        assert!(complete("print(\"{\")"));
    }
}

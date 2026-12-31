//! Enums as text: `enum Status { Pending = "pending"  Paid }`.
//!
//! Each case without fields has a text: the one written after its `=`, or
//! its own name. An enum made only of such cases is a *text enum*: it goes
//! inside strings, SQL, JSON and database rows as that text, and has three
//! functions, unless it (or an `extend`) has its own of that name:
//!
//!     status.text() -> String
//!     Status.from(text: String) -> Status!      (Invalid, with what it can be)
//!     Status.all() -> List[Status]
//!
//! How it works: before the first check, every text enum gets these as
//! hidden functions of its module, `Status$text$enum`, written here in BinX
//! and checked like any other; those nobody calls aren't in the program. The
//! checker finds them last (`Checker::enum_key`), after the enum's own and
//! those that `extend` adds. After that check, `lower` puts the call of
//! `text` around each value inside a string or in `print`. A fourth one,
//! `Status$find`, gives none for a text that isn't there: rows.rs reads
//! columns with it. JSON is runtime/json.c's (its kind 16).

use crate::ast::*;
use crate::check::{qualify, Checked, FAILURE_KINDS};
use crate::diag::{Diag, Span};
use crate::generics::ABSOLUTE;
use crate::lexer::{lex, Tok};

/// Before the name of a failure kind, for the built-in one: a file can have
/// a case or a function called `Invalid`.
pub const FAILURE: &str = "$failure$";

/// The functions of a text enum that code can call, with how completion and
/// hover show them (`E` is the enum), and whether they're called on it.
const SHOWN: &[(&str, &str, bool)] = &[
    ("text", "fn E.text(self) -> String", false),
    ("from", "fn E.from(text: String) -> E!", true),
    ("all", "fn E.all() -> List[E]", true),
];

/// The hidden function `what` of the enum `name`.
pub fn hidden(name: &str, what: &str) -> String {
    format!("{name}${what}$enum")
}

pub fn is_hidden(name: &str) -> bool {
    name.ends_with("$enum")
}

/// Is `sym` the `text` of an enum? codegen.rs reads it from the value.
pub fn is_text(sym: &str) -> bool {
    sym.ends_with("$text$enum")
}

/// `fn Status.from(text: String) -> Status!`, for the editor.
pub fn shown(f: &Func) -> Option<String> {
    let m = f.method.as_ref().filter(|_| is_hidden(&f.name))?;
    let (_, text, _) = SHOWN.iter().find(|(n, ..)| *n == m.name)?;
    let module = f.module.rsplit('$').next().unwrap_or(&f.module);
    let first = qualify(module, &m.owner);
    let text = text.replacen("E.", &format!("{first}."), 1);
    Some(
        text.replace("-> E", &format!("-> {}", m.owner))
            .replace("[E]", &format!("[{}]", m.owner)),
    )
}

/// "must be one of pending, paid, in_transit", 10 texts at most.
pub fn must_be(texts: &[String]) -> String {
    format!("must be one of {}", listed(texts))
}

/// `text` was written where the enum `name` is expected, and it's no text of
/// its own.
pub fn no_such_text(name: &str, texts: &[String], text: &str, span: Span) -> Diag {
    let a = match name.starts_with(['a', 'e', 'i', 'o', 'A', 'E', 'I', 'O']) {
        true => "an",
        false => "a",
    };
    let d = Diag::new(format!("\"{text}\" isn't {a} {name}"), span);
    let close = crate::check::did_you_mean(text, texts.iter().map(|t| t.as_str()));
    if let Some(close) = close {
        return d.help(format!("did you mean \"{close}\"?"));
    }
    const MOST: usize = 12;
    let first: Vec<String> = texts
        .iter()
        .take(MOST)
        .map(|t| format!("\"{t}\""))
        .collect();
    let rest = match texts.len() - first.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    d.help(format!("it can be {}{rest}", first.join(", ")))
}

/// "pending, paid, in_transit", 10 of them at most.
pub fn listed(texts: &[String]) -> String {
    const MOST: usize = 10;
    let first: Vec<&str> = texts
        .iter()
        .take(MOST)
        .map(|t| if t.is_empty() { "\"\"" } else { t })
        .collect();
    let rest = texts.len() - first.len();
    match rest {
        0 => first.join(", "),
        _ => format!("{}, and {rest} more", first.join(", ")),
    }
}

/// The type in the short form of `Checker::shape`: `e38["pending","paid","must
/// be one of pending, paid"]`: how many bytes the list has, its texts, and
/// what to say of any other.
pub fn shape(texts: &[String]) -> String {
    let wrong = must_be(texts);
    let all: Vec<String> = texts.iter().chain([&wrong]).map(|t| in_json(t)).collect();
    let list = format!("[{}]", all.join(","));
    format!("e{}{list}", list.len())
}

/// A text in JSON, as runtime/json.c writes it.
pub fn in_json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Adds the hidden functions of every text enum.
pub fn declare(prog: &mut Program, next_id: &mut usize) {
    let mut made = Vec::new();
    // A database's rows can fill types (rows.rs).
    let rows = prog.funcs.iter().any(|f| f.attr("fills").is_some());
    for t in &prog.types {
        let Some(texts) = t.texts() else { continue };
        let cases = t.cases.as_ref().expect("an enum");
        functions(t, cases, &texts, rows, next_id, &mut made);
    }
    prog.funcs.extend(made);
}

// Names in the code below, put right once it's read: a case may be called
// anything, `Invalid` and `text` included.
const OWNER: &str = "HiddenOwner";
const CASE: &str = "HiddenCase";
const MAKE: &str = "HiddenMake";
const TEXT: &str = "HiddenText";
const WRONG: &str = "HiddenWrong";
const REASON: &str = "HiddenReason";

fn functions(
    t: &TypeDecl,
    cases: &[CaseDecl],
    texts: &[String],
    rows: bool,
    next_id: &mut usize,
    out: &mut Vec<Func>,
) {
    let each = |line: &dyn Fn(usize) -> String| -> String { (0..cases.len()).map(line).collect() };
    let texts_of = each(&|i| format!("{CASE}{i} -> {TEXT}{i}\n"));
    let cases_of = each(&|i| format!("{TEXT}{i} -> {MAKE}{i}()\n"));
    let all = each(&|i| format!("{MAKE}{i}(),\n"));
    let mut code = format!(
        "fn text(value: {OWNER}) -> String {{ match value {{\n{texts_of}}} }}
         fn from(text: String) -> {OWNER}! {{ match text {{\n{cases_of}_ -> return {WRONG}({REASON})\n}} }}
         fn all() -> List[{OWNER}] {{ [\n{all}] }}\n"
    );
    if rows {
        code += &format!(
            "fn find(text: String) -> {OWNER}? {{ match text {{\n{cases_of}_ -> none\n}} }}\n"
        );
    }
    // Zero-width: no line of yours for coverage.
    let here = Span::new(t.name_span.start, t.name_span.start);
    let mut toks = lex(&code, 0).expect("the compiler's own code");
    crate::lists::hide_locals(&mut toks);
    for tok in &mut toks {
        tok.span = here;
        let Tok::Ident(n) = &mut tok.tok else {
            continue;
        };
        let nth = |of: &str| n.strip_prefix(of).and_then(|i| i.parse::<usize>().ok());
        if let Some(i) = nth(CASE) {
            *n = cases[i].name.clone();
        } else if let Some(i) = nth(MAKE) {
            *n = format!("{ABSOLUTE}{}", qualify(&t.module, &cases[i].name));
        } else if let Some(i) = nth(TEXT) {
            tok.tok = Tok::Str(texts[i].clone());
        } else if n == OWNER {
            *n = t.name.clone();
        } else if n == WRONG {
            *n = format!("{FAILURE}{}", FAILURE_KINDS[1]);
        } else if n == REASON {
            tok.tok = Tok::Str(format!("{} {}", t.name, must_be(texts)));
        }
    }
    let (module, next) =
        crate::parser::parse(toks, *next_id, &t.module, true).expect("the compiler's own code");
    *next_id = next;
    for mut f in module.funcs {
        let shown = SHOWN.iter().find(|(n, ..)| *n == f.name);
        f.method = shown.map(|(name, _, on_type)| Method {
            owner: t.name.clone(),
            name: name.to_string(),
            private: false,
            var: false,
            answers: false,
            extends: false,
            on_type: *on_type,
            mark: None,
        });
        f.name = hidden(&t.name, &f.name);
        f.name_span = t.name_span;
        out.push(f);
    }
}

/// `"{status}"` and `print(status)` become `"{Status$text$enum(status)}"`.
/// True if anything changed.
pub fn lower(prog: &mut Program, chk: &Checked, next_id: &mut usize) -> bool {
    if chk.enum_texts.is_empty() {
        return false;
    }
    // The value is met again right away, inside its call. (Only then is it left
    // alone: a function written into the loop of `map` is there twice, with
    // the same ids.)
    let mut inside = None;
    for f in &mut prog.funcs {
        each_expr_in_mut(&mut f.body, &mut |e| {
            let Some(eid) = chk.enum_texts.get(&e.id) else {
                return;
            };
            if inside.take() == Some(e.id) {
                return;
            }
            inside = Some(e.id);
            let (span, id) = (e.span, *next_id);
            *next_id += 1;
            let name = format!("{ABSOLUTE}{}", hidden(&chk.enums[*eid].name, "text"));
            let value = std::mem::replace(
                e,
                Expr {
                    id,
                    kind: ExprKind::None,
                    span,
                },
            );
            e.kind = ExprKind::Call {
                name,
                name_span: span,
                args: vec![Arg { name: None, value }],
            };
        });
    }
    true
}

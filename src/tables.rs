//! Constants in the code LLVM compiles.
//!
//! `let DAYS = [31, 28, 31]` is a call of a hidden function (consts.rs), and
//! a function that makes calls LLVM doesn't know isn't given to it: one read
//! of a table kept a whole loop out of the quick code. Here, in a copy of the
//! program that only LLVM's side sees, each constant list of numbers, and each
//! text written in the code, becomes a variable with a name no program can
//! write (`$list0`, `$text0`). src/llvm.rs begins a function that uses one
//! with the table itself, as read-only data: its length and its items are
//! known, so a check against them often folds away.
//!
//! BinX's own code for the rest of the program still reads the constant where
//! it's kept. They're two copies of numbers that never change; a long text is
//! kept once, by its `label`.

use std::collections::HashMap;

use crate::ast::*;
use crate::check::{symbol, Callee, Checked, Type};

/// The most items a table has here. (LLVM's text form of a longer one takes
/// longer to read than it saves.)
const MOST: usize = 1 << 16;

/// The longest text, in bytes: LLVM reads one quickly.
const MOST_TEXT: usize = 1 << 22;

/// From how many bytes a text is worth a name that both sides know.
const LONG: usize = 1024;

/// The name of a long text in the program's data, so that LLVM's code and
/// BinX's own read the same copy.
pub fn label(s: &str) -> Option<String> {
    // FNV-1a, in 128 bits: the name says what's in it.
    let sum = |h: u128, b: u8| (h ^ b as u128).wrapping_mul(0x0000000001000000000000000000013B);
    (s.len() >= LONG).then(|| {
        let h = s.bytes().fold(0x6c62272e07bb014262b821756295c58d, sum);
        format!("bx_text_{h:032x}")
    })
}

/// What a table holds, as the runtime keeps it.
#[derive(Clone, PartialEq, Debug)]
pub enum Table {
    Ints(Vec<i64>),
    /// Their bits.
    Floats(Vec<i64>),
    /// One byte each.
    Bools(Vec<u8>),
    Bytes(Vec<u8>),
    /// A String.
    Text(String),
}

/// The program as LLVM's side sees it, and its tables by name.
pub struct Tables {
    pub prog: Program,
    pub all: HashMap<String, Table>,
}

pub fn is_list(name: &str) -> bool {
    name.starts_with("$list")
}

pub fn is_text(name: &str) -> bool {
    name.starts_with("$text")
}

/// Is `name` a table's?
pub fn is_table(name: &str) -> bool {
    is_list(name) || is_text(name)
}

/// The tables a body uses, each once, in the order it first does.
pub fn used(body: &Block) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    each_expr(body, &mut |e| {
        if let ExprKind::Var(n) = &e.kind {
            if is_table(n) && !names.contains(n) {
                names.push(n.clone());
            }
        }
    });
    names
}

/// The program with its tables named; `None` when it has none.
pub fn name(prog: &Program, chk: &Checked) -> Option<Tables> {
    // The constants whose items are all known.
    let bodies: HashMap<String, &Expr> = prog
        .funcs
        .iter()
        .filter(|f| crate::consts::is_hidden(&f.name))
        .filter_map(|f| match f.body.last().map(|s| &s.kind) {
            Some(StmtKind::Expr(e)) => Some((symbol(&f.module, &f.name, false), e)),
            _ => None,
        })
        .collect();
    let lists: HashMap<&str, Table> = bodies
        .iter()
        .filter_map(|(sym, e)| Some((sym.as_str(), list(e, &bodies, chk, 0)?)))
        .collect();

    // Each place that reads one, by expression.
    let mut all: HashMap<String, Table> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    let mut places: HashMap<usize, String> = HashMap::new();
    for f in &prog.funcs {
        each_expr(&f.body, &mut |e| {
            // Changed on its way (boxed, a result...): left as it is.
            if chk.wrap[e.id] || chk.okwrap[e.id].is_some() || chk.json[e.id].is_some() {
                return;
            }
            let (key, kind, table) = match (&e.kind, &chk.callees[e.id]) {
                (ExprKind::Str(s), _) if chk.types[e.id] == Type::Str && s.len() <= MOST_TEXT => {
                    (format!("\"{s}"), "$text", Table::Text(s.clone()))
                }
                (_, Some(Callee::Func { sym, .. })) => match lists.get(sym.as_str()) {
                    Some(t) => (sym.clone(), "$list", t.clone()),
                    None => return,
                },
                _ => return,
            };
            let next = format!("{kind}{}", names.len());
            let name = names.entry(key).or_insert(next).clone();
            all.entry(name.clone()).or_insert(table);
            places.insert(e.id, name);
        });
    }
    if places.is_empty() {
        return None;
    }
    let mut prog = prog.clone();
    each_expr_mut(&mut prog, &mut |e| {
        if let Some(name) = places.get(&e.id) {
            e.kind = ExprKind::Var(name.clone());
        }
    });
    Some(Tables { prog, all })
}

/// The items of a constant list, when each is a number or true/false.
fn list(e: &Expr, bodies: &HashMap<String, &Expr>, chk: &Checked, depth: usize) -> Option<Table> {
    let Type::List(item) = &chk.types[e.id] else {
        return None;
    };
    // `let WORKDAYS = DAYS`: the other constant's.
    if let Some(Callee::Func { sym, .. }) = &chk.callees[e.id] {
        return list(
            bodies.get(sym).filter(|_| depth < 8)?,
            bodies,
            chk,
            depth + 1,
        );
    }
    let ExprKind::List(items) = &e.kind else {
        return None;
    };
    if items.len() > MOST {
        return None;
    }
    let values = items.iter().map(|x| crate::consts::value(x, bodies, chk));
    let words = |bits: &dyn Fn(ExprKind) -> Option<i64>| {
        let all: Option<Vec<i64>> = values.clone().map(|v| bits(v?)).collect();
        all
    };
    match **item {
        Type::Int => Some(Table::Ints(words(&|v| match v {
            ExprKind::Int(n) => Some(n),
            _ => None,
        })?)),
        Type::Float => Some(Table::Floats(words(&|v| match v {
            ExprKind::Float(bits) => Some(bits as i64),
            _ => None,
        })?)),
        Type::Bool => {
            let all = words(&|v| match v {
                ExprKind::Bool(b) => Some(b as i64),
                _ => None,
            })?;
            Some(Table::Bools(all.iter().map(|b| *b as u8).collect()))
        }
        Type::Byte => {
            let all = words(&|v| match v {
                ExprKind::Int(n) if (0..=255).contains(&n) => Some(n),
                _ => None,
            })?;
            Some(Table::Bytes(all.iter().map(|b| *b as u8).collect()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The functions and loops of `src` that LLVM takes, by symbol.
    fn quick(src: &str) -> Vec<String> {
        let l = crate::frontend::load("t.bx", src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        let t = name(&l.prog, &l.checked).expect("it has tables");
        let compute = crate::llvm::compute_functions(&t.prog, &l.checked, false, &[]);
        let loops = crate::llvm::outlines(&t.prog, &l.checked, &compute);
        let mut all: Vec<String> = compute
            .into_iter()
            .filter(|s| !s.ends_with("$0let"))
            .collect();
        all.extend(loops.funcs.iter().map(|f| f.name.clone()));
        all.sort();
        all
    }

    #[test]
    fn a_function_that_reads_a_constant_is_quick() {
        let src = "let DAYS = [31, 28]\nlet SAME = DAYS\nlet NAMES = [\"a\"]\n\
            fn before(n: Int) -> Int {\n  var x = 0\n  for i in 0..n {\n    x += SAME[i & 1]\n  }\n  x\n}\n\
            fn hex(n: Int) -> Int {\n  var x = 0\n  for i in 0..n {\n    x += \"0123\".byte(i & 3)\n  }\n  x\n}\n\
            fn named(n: Int) -> Int {\n  var x = 0\n  for i in 0..n {\n    x += NAMES[0].len()\n  }\n  x\n}\n\
            fn main() {\n  print(before(2), hex(2), named(1))\n  var x = 0\n  for i in 0..9 {\n    x += DAYS[i & 1]\n  }\n  print(x)\n}\n";
        assert_eq!(quick(src), ["_bx_0before", "_bx_0hex", "main$loop0"]);
    }

    /// A constant text made of others was a call, which kept its loop out.
    #[test]
    fn a_text_put_together_is_a_table_too() {
        let src = "let HEX = \"01\" + \"23\"\nlet ALL = \"{HEX}{4 + 1}\"\n\
            fn hex(n: Int) -> Int {\n  var x = 0\n  for i in 0..n {\n    x += ALL.byte(i & 3)\n  }\n  x\n}\n\
            fn main() {\n  print(hex(2))\n}\n";
        let mut l = crate::frontend::load("t.bx", src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        crate::consts::inline(&mut l.prog, &l.checked);
        let t = name(&l.prog, &l.checked).expect("it has tables");
        assert!(t.all.values().any(|t| *t == Table::Text("01235".into())));
        let compute = crate::llvm::compute_functions(&t.prog, &l.checked, false, &[]);
        assert!(compute.contains("_bx_0hex"), "{compute:?}");
    }

    /// A text of more than 65,536 bytes kept its function out of LLVM.
    #[test]
    fn a_long_text_is_a_table_and_has_one_name() {
        let text = "Montreal ".repeat(20_000);
        let src = format!(
            "let LONG = '{text}'\nfn sum() -> Int {{\n  var x = 0\n  for i in 0..LONG.len() {{\n    x += LONG.byte(i)\n  }}\n  x\n}}\n\
             fn main() {{\n  print(\"{{sum()}}\")\n}}\n"
        );
        let l = crate::frontend::load("t.bx", &src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        let t = name(&l.prog, &l.checked).expect("a table");
        assert!(t.all.values().any(|t| *t == Table::Text(text.clone())));
        assert_eq!(label(&text), label(&text.clone()));
        assert_ne!(label(&text), label(&text[1..]));
        assert_eq!(label("Laval"), None);
    }

    #[test]
    fn very_long_tables_stay_where_they_are() {
        let items = vec!["1"; MOST + 1].join(", ");
        let src = format!(
            "let LONG = [{items}]\nfn sum() -> Int {{\n  var x = 0\n  for n in LONG {{\n    x += n\n  }}\n  x\n}}\n\
             fn main() {{\n  print(\"{{sum()}}\")\n}}\n"
        );
        let l = crate::frontend::load("t.bx", &src).unwrap_or_else(|(_, d)| panic!("{}", d.msg));
        assert!(name(&l.prog, &l.checked).is_none());
    }
}

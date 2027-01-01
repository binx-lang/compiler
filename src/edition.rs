//! Editions: which rules of the language a module is written in.
//!
//! A project names its edition in binx.json (`"edition": "2027"`). A change
//! that would break existing code goes into a new edition only, so a project
//! keeps compiling unchanged with every newer compiler until it moves up,
//! and `binx upgrade` shows (and `--fix` makes) the changes moving up needs.
//! Modules of different editions work together in one program: each package
//! is read with its own binx.json's edition. A file outside any project, the
//! standard library and the playground use the newest edition.
//!
//! How a later edition's changes are made (the rule for every one of them):
//! - Each edition is described here, as data, in one place: the rest of the
//!   compiler never compares years.
//! - Code in an older edition is translated to the newest form as it is read
//!   (if 2030 changes `/`, a 2027 file's `a / b` becomes an explicit
//!   `divide_toward_zero(a, b)`), so the checker, the optimizer and the code
//!   generators know only the newest language. A program gets exactly the
//!   instructions its edition means, with no check left in it.
//! - Every difference is tested in both editions.
//!
//! BinX launches with one edition, 2027; a second comes only with the first
//! change that would break existing code. What each edition holds:
//! - 2027: the first. The words in `RESERVED` can't name what you declare (variables,
//!   parameters, functions, types, enum cases), so features to come can use
//!   them as keywords without breaking anyone. They stay allowed after a dot
//!   (`p.select`, `queue.select()`, `pkg.select()`) and as
//!   field names (`select: Int` in a type, `User(select: 1)`), as JavaScript
//!   allows `obj.class`: there they can't be confused with a keyword.

use crate::diag::Span;
use crate::lexer::{IPart, Tok, Token};

pub const EDITIONS: &[&str] = &["2027"];
pub const LATEST: &str = "2027";
/// What a binx.json without `"edition"` is read in.
pub const FIRST: &str = "2027";

/// No edition of its own: the first one's rules with no word reserved, for
/// `binx upgrade` to read code that still uses those words as names.
pub const UNRESERVED: &str = "";

/// Words edition 2027 keeps for features to come: (word, what it's for).
pub const RESERVED: &[(&str, &str)] = &[
    ("as", "type conversions"),
    ("const", "values fixed when the program compiles"),
    ("defer", "cleanup when a block ends"),
    ("impl", "implementing shared behavior for a type"),
    ("interface", "shared behavior across types"),
    ("is", "testing which case a value is"),
    ("macro", "code that writes code when compiling"),
    ("pub", "the public part of a package"),
    ("select", "waiting on several channels at once"),
    ("trait", "shared behavior across types"),
    ("unsafe", "direct memory access for hardware"),
    ("where", "conditions on shared behavior"),
    ("yield", "generators"),
];

/// Whether `edition` reserves the words in `RESERVED`.
pub fn reserves(edition: &str) -> bool {
    edition >= "2027"
}

/// A reserved word used as a name. `manual`: it can't be renamed in the
/// code alone (a module name: its file has to be renamed too).
pub struct Use {
    pub span: Span,
    pub word: &'static str,
    pub manual: bool,
}

pub fn reserved(word: &str) -> Option<(&'static str, &'static str)> {
    RESERVED.iter().find(|(w, _)| *w == word).copied()
}

#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    /// The parameters of `fn name(...)`: names declared there count.
    Params,
    /// The fields of `type Name { ... }`: field names are allowed.
    Fields,
    Other,
}

/// Every place in `toks` where a reserved word names something the module
/// declares or uses bare: what edition 2027 refuses.
pub fn reserved_uses(toks: &[Token]) -> Vec<Use> {
    let mut out = Vec::new();
    scan(toks, &mut out);
    out
}

fn scan(toks: &[Token], out: &mut Vec<Use>) {
    // Each bracket still open: what it holds, and where it is. A file can be
    // one long line, so nothing here looks back further than a few words.
    let mut stack: Vec<(Ctx, usize)> = Vec::new();
    // Where the bracket that closed last had opened.
    let mut opened = 0;
    // The line started with `type`, and its `{` hasn't come yet.
    let mut declares = false;
    let kind =
        |i: usize, back: usize| -> Option<&Tok> { i.checked_sub(back).map(|j| &toks[j].tok) };
    for (i, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::Interp(parts) => {
                for p in parts {
                    if let IPart::Code(inner) = p {
                        scan(inner, out);
                    }
                }
            }
            Tok::Attr(_, inner) => scan(inner, out),
            Tok::Type => declares = true,
            Tok::Newline => declares = false,
            Tok::LParen => {
                let at = i;
                // `fn first[T](`: the types come between the name and it.
                let i = match kind(i, 1) {
                    Some(Tok::RBracket) => opened,
                    _ => i,
                };
                // `fn name(`: a parameter list. (`fn Type.name(` isn't BinX, and
                // the parser says so; its names are still treated as parameters.)
                // `fn(yield: Int) => yield + 1`: a closure's.
                let params = matches!(kind(i, 1), Some(Tok::Fn))
                    || matches!(kind(i, 1), Some(Tok::Ident(_)))
                        && (matches!(kind(i, 2), Some(Tok::Fn))
                            || (matches!(kind(i, 2), Some(Tok::Dot))
                                && matches!(kind(i, 3), Some(Tok::Ident(_)))
                                && matches!(kind(i, 4), Some(Tok::Fn))));
                let holds = if params { Ctx::Params } else { Ctx::Other };
                stack.push((holds, at));
            }
            Tok::LBrace => {
                // `type Page[T] implements Shown {`
                let holds = match std::mem::take(&mut declares) {
                    true => Ctx::Fields,
                    false => Ctx::Other,
                };
                stack.push((holds, i));
            }
            Tok::LBracket => stack.push((Ctx::Other, i)),
            Tok::RParen | Tok::RBrace | Tok::RBracket => {
                opened = stack.pop().map_or(i, |(_, at)| at);
            }
            Tok::Ident(name) => {
                let Some((word, _)) = reserved(name) else {
                    continue;
                };
                // After a dot: a field, a method or another module's name.
                if matches!(kind(i, 1), Some(Tok::Dot)) {
                    continue;
                }
                // `interface Cache {`: the declaration itself.
                let named = matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_)));
                if word == "interface" && named && stack.is_empty() {
                    continue;
                }
                // `import math as m`: the word of the import line.
                // (In its braces `as` can also be a name: `{where, as}`.)
                if word == "as"
                    && !matches!(kind(i, 1), Some(Tok::LBrace | Tok::Comma))
                    && (0..i)
                        .rev()
                        .take_while(|&k| !matches!(toks[k].tok, Tok::Newline))
                        .any(|k| crate::imports::brings(toks, k))
                {
                    continue;
                }
                // `select {`: waiting for the first of several channels.
                let opens = matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::LBrace));
                // (`catch select {`: the failure's name.)
                let condition = matches!(kind(i, 1), Some(Tok::Ident(w)) if w == "catch")
                    || matches!(
                        kind(i, 1),
                        Some(
                            Tok::If
                                | Tok::While
                                | Tok::Match
                                | Tok::In
                                | Tok::And
                                | Tok::Or
                                | Tok::Not
                                | Tok::Fn
                                | Tok::Type
                                | Tok::Enum
                        )
                    );
                if word == "select" && opens && !condition {
                    continue;
                }
                let ctx = stack.last().map_or(Ctx::Other, |(holds, _)| *holds);
                let next_colon = matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Colon));
                // A field's name: declared in a type, or given when creating
                // a value (`User(select: 1)`). A parameter's isn't one.
                let label_spot = matches!(
                    kind(i, 1),
                    Some(Tok::LParen | Tok::Comma | Tok::LBrace | Tok::Newline)
                );
                // (`{where: 1}` is a Map whose key is in the variable `where`.)
                let named = ctx == Ctx::Fields
                    || ctx == Ctx::Other
                        && stack
                            .last()
                            .is_some_and(|&(_, at)| toks[at].tok == Tok::LParen);
                if next_colon && label_spot && named {
                    continue;
                }
                out.push(Use {
                    span: t.span,
                    word,
                    manual: matches!(kind(i, 1), Some(Tok::Import)),
                });
            }
            _ => {}
        }
    }
}

/// The help for a reserved word used as a name.
pub fn help(word: &str, to: &str) -> String {
    if word == "interface" {
        return format!(
            "`interface` declares what types can do: `interface Priced {{ fn price(self) -> Int }}`; rename this, for example to `{to}` (`binx upgrade --fix` renames it everywhere)"
        );
    }
    let instead = match word {
        "select" => Some("`select` waits for the first of several channels: `select { job = jobs.receive() -> ... }`"),
        "trait" => Some("`trait` is `interface` in BinX: `interface Priced { fn price(self) -> Int }`"),
        "impl" => Some("a BinX type says what it implements itself, `type Order implements Priced { ... }`, or `extend shop.Order implements Priced { ... }` for one of another file"),
        _ => None,
    };
    if let Some(instead) = instead {
        return format!("{instead}; as a name, call it for example `{to}` (`binx upgrade --fix` renames it everywhere)");
    }
    let (_, what) = reserved(word).expect("reserved");
    format!(
        "edition 2027 keeps `{word}` for a feature to come ({what}); rename it, for example to `{to}` (`binx upgrade --fix` renames it everywhere)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(src: &str) -> Vec<String> {
        let toks = crate::lexer::lex(src, 0).unwrap();
        reserved_uses(&toks)
            .iter()
            .map(|u| {
                format!(
                    "{}@{}",
                    u.word,
                    &src[..u.span.start].matches('\n').count() + 1
                )
            })
            .collect()
    }

    #[test]
    fn names_are_found_fields_and_members_are_not() {
        let src = "import helper\n\
            type Job {\n  select: Int\n  where: String\n}\n\
            fn run(unsafe: Int, n: Int) -> Int {\n  unsafe + n\n}\n\
            fn main() {\n\
              let where = \"here\"\n\
              let j = Job(select: 1, where: \"x\")\n\
              print(j.select, helper.yield(2), \"{where}\")\n\
              let k = n > 0 ? where : \"no\"\n\
              for is in 0..3 {\n    print(is)\n  }\n\
            }\n";
        assert_eq!(
            words(src),
            ["unsafe@6", "unsafe@7", "where@10", "where@12", "where@13", "is@14", "is@15"]
        );
    }

    #[test]
    fn generics_and_interfaces_dont_change_what_a_name_is() {
        let src = "interface Cache {\n  fn get(self) -> Int\n}\n\
            type Page[T] implements Cache {\n  select: Int\n}\n\
            fn first[A, B](where: Int) {\n  let interface = 1\n}\n";
        assert_eq!(words(src), ["where@7", "interface@8"]);
    }

    /// A Map's key that is a variable, and the failure's name, are uses: renaming the
    /// rest without them left a program that doesn't compile.
    #[test]
    fn keys_and_failures_are_uses() {
        let src = "fn main() {\n  let where = \"k\"\n  let m = {where: 1, \"z\": 2}\n\
            let v = risky() catch select {\n    0\n  }\n  let n = Job(where: 1)\n}\n";
        assert_eq!(words(src), ["where@2", "where@3", "select@4"]);
    }

    #[test]
    fn module_names_are_manual() {
        let toks = crate::lexer::lex("import select\n", 0).unwrap();
        let u = reserved_uses(&toks);
        assert_eq!(u.len(), 1);
        assert!(u[0].manual);
    }

    #[test]
    fn editions_reserve_from_2027() {
        assert!(reserves("2027"));
        assert_eq!(FIRST, "2027");
        assert_eq!(LATEST, *EDITIONS.last().unwrap());
    }
}

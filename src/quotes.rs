//! `'Hello {name}'`, with a variable `name` right there: in single quotes the
//! text keeps `{name}` as written, and nothing said that the value is missing.
//!
//! A route's path is written that way on purpose (`'/orders/{id}'`), and so
//! are `{{name}}`, `${name}` and `#{name}`, which belong to other languages,
//! and a text to look for or to fill in: `text.replace('{name}', name)`.

use std::collections::HashSet;

use crate::ast::*;
use crate::check::{Checked, Type};
use crate::diag::{Diag, SourceMap, Span};

/// The names that `text` has in braces: `name` for `{name}` and `{name.city}`.
pub fn names(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    // A route's path, wherever it's written.
    if text.starts_with('/') && !text.contains(char::is_whitespace) {
        return found;
    }
    for (at, _) in text.match_indices('{') {
        if text[..at].ends_with(['{', '$', '#']) {
            continue;
        }
        let Some((inside, _)) = text[at + 1..].split_once('}') else {
            break;
        };
        let word = |w: &str| {
            w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if inside.split('.').all(|w| word(w.trim_end_matches("()"))) {
            let first = inside.split('.').next().unwrap_or(inside);
            if !first.ends_with(')') {
                found.push(first);
            }
        }
    }
    found
}

pub fn check(prog: &Program, checked: &Checked, sm: &SourceMap) -> Result<(), Diag> {
    let single = |s: &Span| sm.text(*s).starts_with('\'');
    let wrong: Vec<_> = checked.braces.iter().filter(|(s, _)| single(s)).collect();
    // Most programs have none: only now is it looked for where they're meant.
    if wrong.is_empty() {
        return Ok(());
    }
    let mut meant: HashSet<usize> = HashSet::new();
    for f in &prog.funcs {
        each_expr(&f.body, &mut |e| {
            let ExprKind::Method {
                recv, name, args, ..
            } = &e.kind
            else {
                return;
            };
            let of = &checked.types[recv.id];
            let routes = matches!(of, Type::Struct(s) if checked.structs[*s].name == "http.Routes");
            // `address.replace('{region}', region)`, `text.contains('{name}')`:
            // it's the braces that are looked for.
            if routes || *of == Type::Str {
                meant.extend(args.iter().map(|a| a.value.span.start));
            }
            if *of == Type::Str && name == "replace" {
                meant.insert(recv.span.start);
            }
        });
    }
    let found = wrong
        .into_iter()
        .filter(|(s, _)| !meant.contains(&s.start))
        .min_by_key(|(s, _)| s.start);
    match found {
        None => Ok(()),
        Some((span, name)) => Err(Diag::new(
            format!("in single quotes, `{{{name}}}` isn't the value of `{name}`"),
            *span,
        )
        .help(format!(
            "write the text in double quotes to put the value in it; to keep `{{{name}}}` as it is, write it in double quotes as `\\{{{name}}}`"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn names_in_braces() {
        assert_eq!(names("Hello {name}, {order.city}"), ["name", "order"]);
        assert_eq!(names("{name.upper()} {_x1}"), ["name", "_x1"]);
        for none in [
            "",
            "{",
            "{}",
            "{1}",
            "{\"a\": 1}",
            "{a: 1}",
            "{a,b}",
            "{a b}",
            "{{name}}",
            "${name}",
            "#{name}",
            "/orders/{id}",
            "{name()}",
            "{a..b}",
            "{name",
        ] {
            assert!(names(none).is_empty(), "{none}");
        }
    }
}

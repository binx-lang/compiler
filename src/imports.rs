//! What an `import` line may say, beyond `import stats`:
//!
//! - `import math as m`: the module is called `m` in this file (and only
//!   `m`: `math.` isn't there). The loaders record it in
//!   `Program::aliases`, as they do for a package's own modules.
//! - `import stats.{average, median}`: those names also work without
//!   `stats.` in this file. `named` turns each use into `stats.average`
//!   before checking, so the rest of the compiler sees one spelling.
//!
//! - `import models.order`: the file `order.bx` in the folder `models/`,
//!   called `order`. `import controllers.{orders, clients}` brings several
//!   files of a folder, and `import models.{Order}` a type from the file
//!   named after it (`models/order.bx`). `find` looks for them, next to the
//!   file that imports them first, then in the project's folder.
//!
//! The rules keep one name, one meaning: a name listed in braces can't
//! also be a function, type, constant or variable of the file, two lines
//! can't bring the same name, and nothing changes what a call means
//! later. Without braces, a function from another file is always
//! `module.name`, so a new function in a package can never take over a
//! call of yours.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::{Expr, ExprKind, Import, Program, TypeExpr};
use crate::diag::{Diag, Span};
use crate::lexer::Tok;
use crate::stdlib::STD;

/// Checks one `import` line against the ones above it in the same file.
/// (`so_far`: what each is called here, and its path.)
pub fn once(import: &Import, so_far: &[(String, String)]) -> Result<(), Diag> {
    let m = &import.module;
    if let Some((a, span)) = &import.alias {
        if a == m {
            return Err(Diag::new(
                format!("`import {m} as {m}` gives `{m}` the name it already has"),
                *span,
            )
            .help(format!("write `import {m}`")));
        }
        if STD.iter().any(|(n, _)| n == a) {
            return Err(Diag::new(format!("`{a}` is the name of a standard module"), *span).help(
                format!("pick another name for `{m}`, so `{a}.` always means the standard `{a}` (docs/stdlib.md)"),
            ));
        }
    }
    if !import.folders.is_empty() && import.alias.is_none() && STD.iter().any(|(n, _)| n == m) {
        let last = import.folders.last().expect("it's in a folder");
        return Err(
            Diag::new(format!("`{m}` is the name of a standard module"), import.span).help(
                format!(
                    "give yours another name in this file, so `{m}.` always means the standard `{m}`: `import {} as {last}_{m}`",
                    import.path()
                ),
            ),
        );
    }
    let written = import.written();
    if let Some((_, other)) = so_far.iter().find(|(w, _)| w == written) {
        let span = import.alias.as_ref().map_or(import.span, |(_, s)| *s);
        if import.exported {
            return Err(Diag::new(format!("`{written}` is brought twice"), span).help(format!(
                "one line is enough: `export {}.{{...}}` with every name it offers. This file can use them, and the rest of `{written}` as `{written}.name`",
                import.path()
            )));
        }
        return Err(Diag::new(format!("`{written}` is imported twice"), span)
            .help(if import.folders.is_empty() {
                match other.rsplit_once('.') {
                    Some((folders, m)) if m == import.module => format!(
                        "they're two files, {}.bx and {m}.bx: give one of them another name, `import {other} as {}_{m}`",
                        other.replace('.', "/"),
                        folders.replace('.', "_")
                    ),
                    _ => "each module is imported once per file: remove one of the two lines".to_string(),
                }
            } else {
                format!(
                    "remove one of the two; if they're two files, give this one another name: `import {} as {}_{written}`",
                    import.path(),
                    import.folders.last().expect("it's in a folder")
                )
            }));
    }
    let mut seen = HashSet::new();
    for (n, span) in &import.names {
        if !seen.insert(n) {
            let word = if import.exported { "export" } else { "import" };
            return Err(
                Diag::new(format!("`{n}` is listed twice"), *span).help(format!(
                    "remove one of them: `{word} {}.{{{n}}}`",
                    import.path()
                )),
            );
        }
    }
    Ok(())
}

/// Two `export` lines of one file, `export parts.a.{Message}` under one
/// heading and `export parts.a.{Step}` under another, are one: the names of
/// the second join the first's.
pub fn joined<T>(lines: Vec<(Import, T)>) -> Vec<(Import, T)> {
    let mut out: Vec<(Import, T)> = Vec::new();
    for (line, place) in lines {
        let same = |o: &&mut (Import, T)| {
            let names = !o.0.names.is_empty() && !line.names.is_empty();
            o.0.exported && line.exported && names && o.0.path() == line.path()
        };
        match out.iter_mut().find(same) {
            Some(first) => first.0.names.extend(line.names),
            None => out.push((line, place)),
        }
    }
    out
}

/// `import x.settings.{one}` and `import y.settings.{two}`: only `one` and
/// `two` are wanted, so it doesn't matter that both files are called
/// `settings`, nor that `net.websocket.{frame}` has a standard module's name.
/// Such a file gets a name nobody has to know; `settings.` alone is refused
/// (check.rs), with the line that gives the file a name to write. Returns
/// those files: the name, and that line.
pub fn quiet(imports: &mut [Import]) -> Vec<(String, String)> {
    let hidden = |i: &Import| !i.folders.is_empty() && i.alias.is_none() && !i.names.is_empty();
    let clash = |i: &Import| {
        let m = &i.module;
        let other = |o: &Import| {
            // Another file of that name, or a name listed from one.
            o.path() != i.path() && (o.written() == m || o.names.iter().any(|(n, _)| n == m))
        };
        STD.iter().any(|(n, _)| n == m) || imports.iter().any(other)
    };
    // `import util.{BASE}` after `import app.util`: the file beside this one is the
    // one whose name isn't needed.
    let beside = |i: &Import| {
        let takes = |o: &Import| !o.folders.is_empty() && !hidden(o) && o.written() == i.module;
        i.folders.is_empty()
            && i.alias.is_none()
            && !i.names.is_empty()
            && imports.iter().any(takes)
    };
    let which: Vec<usize> = (0..imports.len())
        .filter(|&i| hidden(&imports[i]) && clash(&imports[i]) || beside(&imports[i]))
        .collect();
    let mut out = Vec::new();
    for i in which {
        let (module, path) = (imports[i].module.clone(), imports[i].path());
        let last = imports[i].folders.last().map_or("own", String::as_str);
        let mut name = format!("{last}_{module}");
        let taken = |n: &str| {
            let has = |o: &Import| o.written() == n || o.names.iter().any(|(x, _)| x == n);
            imports.iter().any(has)
        };
        while taken(&name) {
            name.push('_');
        }
        out.push((module, format!("import {path} as {name}")));
        let span = imports[i].span;
        imports[i].alias = Some((name, span));
    }
    out
}

/// Where an import of your own files leads.
pub enum Found {
    File(PathBuf),
    /// `import models.{Order, Client}`, `models` being a folder: one import
    /// for each name.
    Each(Vec<Import>),
    Nothing,
}

/// Between a folder and what's in it, in a module's program-wide name:
/// `models$$order` (a package's own module is `money$rates`).
pub const IN_FOLDER: &str = "$$";

/// One file, however each path reaches it (`stores/a.bx`, `./stores/a.bx`).
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Looks for the file an import means, in each of `places` in turn.
/// `is_file` also knows the files an editor has open. `own` is the file with
/// the import: in stores/stores.bx, `import stores.{wave}` is the folder.
pub fn find(
    import: &Import,
    own: &Path,
    places: &[&Path],
    is_file: &dyn Fn(&Path) -> bool,
) -> Result<Found, Diag> {
    let below = |place: &Path| {
        let mut p = place.to_path_buf();
        p.extend(&import.folders);
        p
    };
    let a_type = |m: &str| m.starts_with(|c: char| c.is_uppercase());
    let mut itself = None;
    for place in places {
        let folder = below(place);
        // (A Mac would open order.bx for `import models.Order`.)
        if a_type(&import.module) && !import.folders.is_empty() {
            break;
        }
        let file = folder.join(format!("{}.bx", import.module));
        if is_file(&file) {
            same_letters(import, &file)?;
            if !same_file(&file, own) {
                // Beside fruit/fruit.bx, `import fruit.{apple}` means the
                // folder when only that has an apple.
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                if !import.names.is_empty() && !import.names.iter().any(|(n, _)| has_name(&text, n))
                {
                    let folders = places.iter().map(|p| below(p).join(&import.module));
                    let mut folders = folders.filter(|d| d.is_dir() && has_code(d));
                    if let Some(each) = folders.find_map(|d| {
                        from_folder(import, &d, std::slice::from_ref(&d), is_file).ok()
                    }) {
                        return Ok(each);
                    }
                }
                return Ok(Found::File(file));
            }
            itself = Some(file);
        }
        let inside = folder.join(&import.module);
        if inside.is_dir() && has_code(&inside) {
            // Each name is an import of its own: beside this file, or else in
            // the project's folder.
            let all: Vec<PathBuf> = places
                .iter()
                .map(|p| below(p).join(&import.module))
                .collect();
            return from_folder(import, &inside, &all, is_file);
        }
    }
    if let Some(file) = itself {
        return Ok(Found::File(file));
    }
    if import.folders.is_empty() {
        return Ok(Found::Nothing);
    }

    let path = import.path();
    let (first, m) = (&import.folders[0], &import.module);
    let d = Diag::new(format!("module `{path}` not found"), import.span);
    if STD.iter().any(|(n, _)| n == first) {
        return Err(d.help(format!(
            "`{first}` is a standard module, which has no others inside: write `import {first}`"
        )));
    }
    if let Some(folder) = places
        .iter()
        .map(|p| below(p))
        .find(|f| f.is_dir() && has_code(f))
    {
        let names = files_in(&folder);
        if a_type(m) {
            return Err(d.help(format!(
                "a type goes in braces: `import {}.{{{m}}}`",
                import.folders.join(".")
            )));
        }
        return Err(
            match crate::check::did_you_mean(m, names.iter().map(String::as_str)) {
                Some(n) => d.help(format!("did you mean `{n}`?")),
                None => d.help(format!(
                    "there is no {m}.bx in {}/, which has {}",
                    import.folders.join("/"),
                    list(&names)
                )),
            },
        );
    }
    Err(d.help(format!(
        "there is no folder {}/ next to this file, nor next to the project's binx.json",
        import.folders.join("/")
    )))
}

/// Does an `import` or an `export` line start here?
pub fn brings(toks: &[crate::lexer::Token], i: usize) -> bool {
    let first = i == 0 || toks[i - 1].tok == Tok::Newline;
    match &toks[i].tok {
        Tok::Import => true,
        Tok::Ident(w) if w == "export" && first => {
            matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_)))
        }
        _ => false,
    }
}

/// The imports in a file that may be of another edition, or not valid yet.
pub fn written_in(toks: &[crate::lexer::Token]) -> Vec<Import> {
    let word = |i: usize| match toks.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(n)) => Some((n.clone(), toks[i].span)),
        _ => None,
    };
    let is = |i: usize, t: &Tok| toks.get(i).is_some_and(|x| x.tok == *t);
    let mut out = Vec::new();
    for i in (0..toks.len()).filter(|&i| brings(toks, i)) {
        let mut at = i + 1;
        let Some((mut module, span)) = word(at) else {
            continue;
        };
        let mut folders = Vec::new();
        while let (true, Some((next, _))) = (is(at + 1, &Tok::Dot), word(at + 2)) {
            folders.push(std::mem::replace(&mut module, next));
            at += 2;
        }
        let mut names = Vec::new();
        if is(at + 1, &Tok::Dot) && is(at + 2, &Tok::LBrace) {
            let rest = &toks[at + 3..];
            let inside = rest.iter().take_while(|t| t.tok != Tok::RBrace);
            names.extend(inside.filter_map(|t| match &t.tok {
                Tok::Ident(n) => Some((n.clone(), t.span)),
                _ => None,
            }));
        }
        out.push(Import {
            folders,
            module,
            span,
            alias: None,
            names,
            listed: false,
            exported: false,
        });
    }
    out
}

/// `import models...`, where `models` is a folder.
fn from_folder(
    import: &Import,
    folder: &Path,
    all: &[PathBuf],
    is_file: &dyn Fn(&Path) -> bool,
) -> Result<Found, Diag> {
    let path = import.path();
    let has = files_in(folder);
    if import.names.is_empty() {
        let one = has.first().map_or("name", String::as_str);
        return Err(
            Diag::new(format!("`{path}` is a folder"), import.span).help(format!(
                "say which of its files: `import {path}.{one}`, or several: `import {path}.{{{}}}`",
                has.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
            )),
        );
    }
    let mut folders = import.folders.clone();
    folders.push(import.module.clone());
    let mut out = Vec::new();
    for (name, span) in &import.names {
        let is_type = name.starts_with(|c: char| c.is_uppercase());
        let module = if is_type { snake(name) } else { name.clone() };
        let file = format!("{module}.bx");
        if !all.iter().any(|d| is_file(&d.join(&file))) {
            let d = Diag::new(format!("there is no {path}.{module}, for `{name}`"), *span);
            if let Some(there) = has.iter().find(|f| is_type && declares(folder, f, name)) {
                return Err(d.help(format!(
                    "`{name}` is in {there}.bx: write `import {path}.{there}.{{{name}}}`, or give the type its own file, {module}.bx"
                )));
            }
            return Err(
                match crate::check::did_you_mean(&module, has.iter().map(String::as_str)) {
                    Some(n) if is_type => d.help(format!("did you mean the one in {n}.bx?")),
                    Some(n) => d.help(format!("did you mean `{n}`?")),
                    None => d.help(format!(
                        "it would be in {module}.bx; the folder has {}",
                        list(&has)
                    )),
                },
            );
        }
        out.push(Import {
            folders: folders.clone(),
            module,
            span: *span,
            alias: None,
            names: if is_type {
                vec![(name.clone(), *span)]
            } else {
                Vec::new()
            },
            listed: true,
            exported: import.exported,
        });
    }
    Ok(Found::Each(out))
}

/// macOS opens `Models/order.bx` for `models/order.bx`, and Linux doesn't:
/// a program that builds here builds there.
fn same_letters(import: &Import, file: &Path) -> Result<(), Diag> {
    let Ok(real) = file.canonicalize() else {
        return Ok(()); // open in an editor, not saved yet
    };
    let mut names = import.folders.clone();
    names.push(format!("{}.bx", import.module));
    let real: Vec<String> = real
        .components()
        .rev()
        .take(names.len())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for (want, is) in names.iter().rev().zip(&real) {
        if want != is && want.to_lowercase() == is.to_lowercase() {
            return Err(
                Diag::new(format!("it's called `{is}`, not `{want}`"), import.span)
                    .help("write it with the same capitals: on Linux they are two different names"),
            );
        }
    }
    Ok(())
}

/// `OrderLine` is in order_line.bx, `HTTPClient` in http_client.bx.
pub fn snake(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for i in 0..c.len() {
        let starts = i > 0
            && c[i].is_uppercase()
            && (!c[i - 1].is_uppercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase()));
        if starts && c[i - 1] != '_' {
            out.push('_');
        }
        out.extend(c[i].to_lowercase());
    }
    out
}

/// The modules in a folder, by name.
fn files_in(folder: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".bx")?.to_string()))
        .filter(|n| !n.ends_with("_test") && !n.ends_with("_bench"))
        .collect();
    out.sort();
    out
}

/// Has it BinX code, itself or in a folder of its own?
fn has_code(folder: &Path) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            p.extension().is_some_and(|x| x == "bx") || p.is_dir() && has_code(&p)
        })
}

fn declares(folder: &Path, module: &str, name: &str) -> bool {
    let text = std::fs::read_to_string(folder.join(format!("{module}.bx"))).unwrap_or_default();
    text.lines().any(|l| {
        let mut w = l.split(|c: char| !c.is_alphanumeric() && c != '_');
        matches!(w.next(), Some("type" | "enum")) && w.next() == Some(name)
    })
}

/// Can a file with this text be asked for `name`? It declares or exports it.
fn has_name(text: &str, name: &str) -> bool {
    let word = |c: char| !c.is_alphanumeric() && c != '_';
    let mut at = 0;
    text.split_inclusive('\n').any(|l| {
        let rest = &text[at..];
        at += l.len();
        if l.starts_with("export ") {
            let end = if l.contains('{') {
                rest.find('}')
            } else {
                None
            };
            return rest[..end.unwrap_or(l.len())]
                .split(word)
                .any(|w| w == name);
        }
        if l.starts_with(char::is_whitespace) || l.starts_with("//") {
            return false;
        }
        let declares = |w: &&str| matches!(*w, "fn" | "type" | "enum" | "interface" | "let");
        l.split(word).skip_while(|w| !declares(w)).nth(1) == Some(name)
    })
}

fn list(names: &[String]) -> String {
    let some: Vec<&str> = names.iter().take(12).map(String::as_str).collect();
    let more = if names.len() > 12 { ", ..." } else { "" };
    format!("{}{more}", some.join(", "))
}

/// Another file imports the one with `main`.
pub fn the_start(module: &str, span: Span) -> Diag {
    Diag::new(
        format!("{module}.bx is the file the program starts in, so no file can import it"),
        span,
    )
    .help(format!(
        "move what both files use from {module}.bx to a file of its own, and import that one in both"
    ))
}

/// `module` is already in the file, as `other`.
pub fn twice(module: &str, other: &str, span: Span) -> Diag {
    if module == other {
        Diag::new(format!("`{module}` is imported twice"), span)
            .help("each module is imported once per file: remove one of the two lines")
    } else {
        Diag::new(format!("`{module}` is already imported as `{other}`"), span).help(format!(
            "one name per module in a file: remove this line and write `{other}.` there"
        ))
    }
}

/// The built-in functions and words a listed name can't hide.
const BUILT_IN: &[&str] = &[
    "print",
    "channel",
    "channel_named",
    "panic",
    "error",
    "NotFound",
    "Invalid",
    "Unauthorized",
    "Forbidden",
    "Conflict",
    "Unavailable",
    "Failed",
    "assert",
    "assert_eq",
    "dump",
    "dd",
    "some",
    "none",
    "ok",
    "err",
    "self",
    "main",
    "Error",
    "Failure",
    "Int",
    "Float",
    "Decimal",
    "Bool",
    "String",
    "Bytes",
    "List",
    "Map",
    "Channel",
    "Process",
    "Json",
];

/// Resolves `import stats.{average}`: checks each listed name and turns
/// its uses in the file into `stats.average`.
pub fn named(prog: &mut Program, next_id: &mut usize) -> Result<(), Diag> {
    if prog.named.is_empty() {
        return Ok(());
    }
    // Names listed in an `export` are for others: not using one is fine.
    let exports: HashSet<Span> = prog.exports.iter().map(|x| x.span).collect();
    let exported = |span: &Span| exports.contains(span);
    let mut modules: Vec<String> = prog.named.keys().cloned().collect();
    modules.sort();
    for module in modules {
        let listed = prog.named[&module].clone();
        let mut names: HashMap<String, String> = HashMap::new();
        for (name, written, span) in &listed {
            let global = prog
                .aliases
                .get(&module)
                .and_then(|a| a.get(written))
                .cloned()
                .unwrap_or_else(|| written.clone());
            if let Some(other) = names.get(name) {
                return Err(Diag::new(
                    format!("`{name}` is imported from both `{other}` and `{written}`"),
                    *span,
                )
                .help(format!(
                    "take it from one of them, and write the other as `{written}.{name}`"
                )));
            }
            if BUILT_IN.contains(&name.as_str()) {
                return Err(Diag::new(format!("`{name}` is built into BinX"), *span).help(format!(
                    "a listed name can't hide it: remove `{name}` from the braces and write `{written}.{name}`"
                )));
            }
            if let Some(what) = declared(prog, &module, name).filter(|_| exported(span)) {
                return Err(Diag::new(
                    format!("`{name}` is both exported from `{written}` and {what} of this file"),
                    *span,
                )
                .help("each name means one thing in a file: rename one of the two"));
            }
            if let Some(what) = declared(prog, &module, name) {
                return Err(Diag::new(format!("`{name}` is both imported from `{written}` and {what} of this file"), *span)
                    .help(format!("each name means one thing in a file: remove `{name}` from the braces and write `{written}.{name}`, or rename yours")));
            }
            if declared(prog, &global, name).is_none() {
                return Err(not_in(prog, &global, written, name, *span));
            }
            let case = |t: &&crate::ast::TypeDecl| {
                t.module == module && t.cases.iter().flatten().any(|c| c.name == *name)
            };
            if let Some(t) = prog.types.iter().find(case) {
                return Err(Diag::new(
                    format!("`{name}` is both imported from `{written}` and a case of `{}`", t.name),
                    *span,
                )
                .help(format!("each name means one thing in a file: remove `{name}` from the braces and write `{written}.{name}`, or rename yours")));
            }
            // `type Pair[T]`, after `import shapes.{T}`.
            let of_types = prog.types.iter().filter(|t| t.module == module);
            let of_types = of_types.flat_map(|t| &t.generics);
            let of_fns = prog.funcs.iter().filter(|f| f.module == module);
            let of_fns = of_fns.flat_map(|f| &f.generics);
            if let Some(p) = of_types.chain(of_fns).find(|p| p.name == *name) {
                return Err(Diag::new(
                    format!("`{name}` is imported from `{written}` in this file"),
                    p.span,
                )
                .help(format!("each name means one thing in a file: give this type another letter, or remove `{name}` from the braces and write `{written}.{name}`")));
            }
            // Once it's known to be in the module, so the advice holds. A
            // function may have its own file's name: `mailgun(...)` is the
            // function, and `mailgun.` the file.
            let own = name == written && declared(prog, &global, name) == Some("a function");
            if !own && prog.imports.get(&module).is_some_and(|i| i.contains(name)) {
                return Err(Diag::new(
                    format!("`{name}` is the name of a module imported here"),
                    *span,
                )
                .help(format!("write `{written}.{name}`")));
            }
            let tests_it = module.is_empty() && prog.open_privates.contains(&global);
            if !tests_it
                && prog.funcs.iter().any(|f| {
                    f.module == global && f.method.is_none() && f.name == *name && f.private
                })
            {
                return Err(
                    Diag::new(format!("`{name}` is private to the `{written}` module"), *span)
                        .help(format!("it's a step inside `{written}`, which may change without notice: use the functions `{written}` offers (its docs list them)")),
                );
            }
            names.insert(name.clone(), written.clone());
        }
        let used = rewrite(prog, &module, &names, next_id);
        for (name, _, span) in &listed {
            if !used.contains(name) && !exported(span) {
                prog.named_unused
                    .push((module.clone(), name.clone(), *span));
            }
        }
    }
    Ok(())
}

/// What `name` is in `module`, if it's declared there: "a function", ...
pub fn declared(prog: &Program, module: &str, name: &str) -> Option<&'static str> {
    if prog
        .funcs
        .iter()
        .any(|f| f.module == module && f.method.is_none() && f.name == name)
    {
        return Some("a function");
    }
    if prog
        .types
        .iter()
        .any(|t| t.module == module && t.name == name)
    {
        return Some("a type");
    }
    if prog
        .consts
        .iter()
        .any(|c| c.module == module && c.name == name)
    {
        return Some("a constant");
    }
    None
}

/// What each module offers other files, but for BinX's own (docs/stdlib.md
/// lists those): its functions first, then its types and constants, with
/// what it passes on from another (exports.rs).
pub fn offers(prog: &Program) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut add = |module: &String, name: &String| {
        let own = crate::stdlib::STD.iter().any(|(m, _)| m == module);
        if !own && !name.contains('$') {
            out.entry(module.clone()).or_default().push(name.clone());
        }
    };
    let generic = prog.templates.funcs.values();
    for f in prog.funcs.iter().chain(generic) {
        if f.method.is_none() && !f.is_extern && !f.private {
            add(&f.module, &f.name);
        }
    }
    let generic = prog.templates.types.values();
    for t in prog.types.iter().chain(generic) {
        if !t.private && t.of.is_none() {
            add(&t.module, &t.name);
        }
    }
    for c in &prog.consts {
        add(&c.module, &c.name);
    }
    for x in &prog.exports {
        add(&x.module, &x.name);
    }
    for names in out.values_mut() {
        names.sort_by_key(|n| (n.starts_with(char::is_uppercase), n.clone()));
        names.dedup();
    }
    out
}

/// `name` isn't something `written` offers.
pub fn not_in(prog: &Program, global: &str, written: &str, name: &str, span: Span) -> Diag {
    let offered = prog
        .funcs
        .iter()
        .filter(|f| f.module == global && f.method.is_none() && !f.is_extern && !f.private)
        .map(|f| f.name.as_str())
        .chain(
            prog.types
                .iter()
                .filter(|t| t.module == global)
                .map(|t| t.name.as_str()),
        )
        .chain(
            prog.consts
                .iter()
                .filter(|c| c.module == global)
                .map(|c| c.name.as_str()),
        )
        .filter(|n| !n.contains('$'));
    let case = prog.types.iter().find(|t| {
        t.module == global
            && t.cases
                .as_ref()
                .is_some_and(|cs| cs.iter().any(|c| c.name == name))
    });
    let d = Diag::new(format!("`{written}` has no `{name}`"), span);
    if let Some(t) = case {
        return d.help(format!(
            "`{name}` is a case of `{}`: import the type (`import {written}.{{{}}}`); its cases are written `{written}.{name}`",
            t.name, t.name
        ));
    }
    let mut best: Option<(usize, &str)> = None;
    for n in offered {
        let d = distance(name, n);
        // At most 2 edits, and a third of the name: `json` isn't `sin`.
        if d <= 2 && d * 3 <= name.chars().count() && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, n));
        }
    }
    match best {
        Some((_, n)) => d.help(format!("did you mean `{n}`?")),
        None => d.help(format!(
            "functions, types and constants of `{written}` can be listed; methods are called on a value"
        )),
    }
}

/// Levenshtein distance.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + (ca != *cb) as usize).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Every use of a listed name in `module`'s code becomes `module.name`.
/// Returns the names it found used.
fn rewrite(
    prog: &mut Program,
    module: &str,
    names: &HashMap<String, String>,
    next_id: &mut usize,
) -> HashSet<String> {
    let used = std::cell::RefCell::new(HashSet::new());
    // `kit.Double` uses the `Quotes` of `import kit.{Quotes}`: its cases are
    // written so. By the file as written, and the case.
    let mut cases: HashMap<(String, String), String> = HashMap::new();
    for (name, written) in names {
        let global = prog.aliases.get(module).and_then(|a| a.get(written));
        let global = global.unwrap_or(written);
        let listed = |t: &&crate::ast::TypeDecl| t.module == *global && t.name == *name;
        for c in prog
            .types
            .iter()
            .filter(listed)
            .flat_map(|t| &t.cases)
            .flatten()
        {
            cases.insert((written.clone(), c.name.clone()), name.clone());
        }
    }
    let case_used = |before: &Expr, case: &str| {
        let ExprKind::Var(file) = &before.kind else {
            return;
        };
        if let Some(name) = cases.get(&(file.clone(), case.to_string())) {
            used.borrow_mut().insert(name.clone());
        }
    };
    // The names before a dot that are a file's, though a function is called
    // the same. Outer expressions come first, so they're known in time.
    let mut files: HashSet<usize> = HashSet::new();
    let is_file = |e: &Expr| matches!(&e.kind, ExprKind::Var(n) if names.get(n) == Some(n));
    let mut fresh = |kind: ExprKind, span: Span| {
        let id = *next_id;
        *next_id += 1;
        Expr { id, kind, span }
    };
    let mut fix = |e: &mut Expr| match &mut e.kind {
        ExprKind::Call {
            name,
            name_span,
            args,
        } if names.contains_key(name.as_str()) => {
            used.borrow_mut().insert(name.clone());
            // Zero-width: written by the compiler, not in the source, so
            // the editor finds the name under the cursor, not this.
            let at = Span::new(name_span.start, name_span.start);
            let recv = fresh(ExprKind::Var(names[name.as_str()].clone()), at);
            files.insert(recv.id);
            e.kind = ExprKind::Method {
                recv: Box::new(recv),
                name: std::mem::take(name),
                name_span: *name_span,
                args: std::mem::take(args),
            };
        }
        ExprKind::Method {
            recv: before, name, ..
        }
        | ExprKind::Field {
            base: before, name, ..
        } => {
            case_used(before, name);
            if is_file(before) {
                files.insert(before.id);
            }
        }
        ExprKind::Var(name) if names.contains_key(name.as_str()) && !files.contains(&e.id) => {
            used.borrow_mut().insert(name.clone());
            let at = Span::new(e.span.start, e.span.start);
            let base = fresh(ExprKind::Var(names[name.as_str()].clone()), at);
            files.insert(base.id);
            e.kind = ExprKind::Field {
                base: Box::new(base),
                name: std::mem::take(name),
                name_span: e.span,
            };
        }
        ExprKind::Closure { params, ret, .. } => {
            for p in params.iter_mut().filter_map(|p| p.ty.as_mut()) {
                ty(p, names, &used);
            }
            if let Some(r) = ret {
                ty(r, names, &used);
            }
        }
        _ => {}
    };
    // `#[Model]`, a mark listed from another file.
    let mark = |name: &mut String| {
        if let Some(home) = names.get(name.as_str()) {
            used.borrow_mut().insert(name.clone());
            *name = format!("{home}.{name}");
        }
    };
    for t in prog.types.iter_mut().filter(|t| t.module == module) {
        let on_fields = t.fields.iter_mut().flat_map(|f| f.marks.iter_mut());
        t.marks
            .iter_mut()
            .chain(on_fields)
            .for_each(|m| mark(&mut m.name));
    }
    let added = prog.mark_fns.iter_mut().filter(|x| x.module == module);
    let added = added.flat_map(|x| {
        mark(&mut x.mark);
        x.funcs.iter_mut()
    });
    let own = prog.funcs.iter_mut().filter(|f| f.module == module);
    for f in own.chain(added) {
        // `extend Order { fn latest() ... }`: no `self` says the type.
        if let Some(m) = f.method.as_mut().filter(|m| m.extends && m.on_type) {
            if let Some(home) = names.get(&m.owner) {
                used.borrow_mut().insert(m.owner.clone());
                m.owner = format!("{home}.{}", m.owner);
            }
        }
        for needs in f.generics.iter_mut().filter_map(|p| p.needs.as_mut()) {
            ty(needs, names, &used);
        }
        for p in &mut f.params {
            ty(&mut p.ty, names, &used);
        }
        if let Some(r) = &mut f.ret {
            ty(r, names, &used);
        }
        crate::ast::each_expr_in_mut(&mut f.body, &mut fix);
        crate::ast::each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter_mut() {
                if let crate::ast::StmtKind::Let { ty: Some(t), .. } = &mut s.kind {
                    ty(t, names, &used);
                }
            }
        });
    }
    for c in prog.consts.iter_mut().filter(|c| c.module == module) {
        if let Some(t) = &mut c.ty {
            ty(t, names, &used);
        }
        fix_expr(&mut c.value, &mut fix);
    }
    let extended = prog.implements.iter_mut().filter(|x| x.module == module);
    for x in extended {
        ty(&mut x.ty, names, &used);
        ty(&mut x.interface, names, &used);
    }
    for t in prog.types.iter_mut().filter(|t| t.module == module) {
        let needs = t.generics.iter_mut().filter_map(|p| p.needs.as_mut());
        for i in t.implements.iter_mut().chain(needs) {
            ty(i, names, &used);
        }
        for fd in &mut t.fields {
            ty(&mut fd.ty, names, &used);
            if let Some(value) = &mut fd.default {
                fix_expr(value, &mut fix);
            }
        }
        for c in t.cases.iter_mut().flatten() {
            for fd in &mut c.fields {
                ty(&mut fd.ty, names, &used);
            }
        }
    }
    used.into_inner()
}

/// Runs `fix` on `e` and everything inside it.
fn fix_expr(e: &mut Expr, fix: &mut impl FnMut(&mut Expr)) {
    let mut b = vec![crate::ast::Stmt {
        kind: crate::ast::StmtKind::Expr(std::mem::replace(
            e,
            Expr {
                id: e.id,
                kind: ExprKind::None,
                span: e.span,
            },
        )),
        span: e.span,
    }];
    crate::ast::each_expr_in_mut(&mut b, fix);
    if let Some(crate::ast::Stmt {
        kind: crate::ast::StmtKind::Expr(x),
        ..
    }) = b.pop()
    {
        *e = x;
    }
}

/// A type written as a listed name becomes `module.Type`.
fn ty(
    t: &mut TypeExpr,
    names: &HashMap<String, String>,
    used: &std::cell::RefCell<HashSet<String>>,
) {
    match t {
        TypeExpr::Named(n, _) => {
            if let Some(m) = names.get(n.as_str()) {
                used.borrow_mut().insert(n.clone());
                *n = format!("{m}.{n}");
            }
        }
        TypeExpr::App(n, given, _) => {
            if let Some(m) = names.get(n.as_str()) {
                used.borrow_mut().insert(n.clone());
                *n = format!("{m}.{n}");
            }
            given.iter_mut().for_each(|t| ty(t, names, used));
        }
        TypeExpr::List(x, _)
        | TypeExpr::Chan(x, _)
        | TypeExpr::Received(x, _)
        | TypeExpr::Opt(x, _) => ty(x, names, used),
        TypeExpr::Map(k, v, _) => {
            ty(k, names, used);
            ty(v, names, used);
        }
        TypeExpr::Res(x, _) => {
            if let Some(x) = x {
                ty(x, names, used);
            }
        }
        TypeExpr::Fn(ps, r, _) => {
            for p in ps {
                ty(p, names, used);
            }
            if let Some(r) = r {
                ty(r, names, used);
            }
        }
        TypeExpr::Known(..) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_offers_what_it_declares_or_exports() {
        let text = "import stores.tide.{high}\n\n\
                    export parts.message.{\n  Message,\n  send,\n}\n\
                    export parts.price\n\n\
                    // fn gone() -> Int\n\
                    let LIMIT = 3\n\n\
                    private fn hidden() {\n  let inner = 2\n}\n\n\
                    enum Kind {\n  Small\n}\n";
        for name in ["Message", "send", "price", "LIMIT", "hidden", "Kind"] {
            assert!(super::has_name(text, name), "{name}");
        }
        for name in ["high", "tide", "gone", "inner", "Small"] {
            assert!(!super::has_name(text, name), "{name}");
        }
    }

    #[test]
    fn a_type_has_a_file_named_after_it() {
        for (name, file) in [
            ("Order", "order"),
            ("OrderLine", "order_line"),
            ("HTTPClient", "http_client"),
            ("ClientV2", "client_v2"),
            ("Order_Line", "order_line"),
            ("X", "x"),
        ] {
            assert_eq!(snake(name), file);
        }
    }

    #[test]
    fn imports_are_read_from_a_file_that_isnt_valid() {
        let text = "import a\nimport b.c.d as e\nimport f.{G, h}\nexport k.{L}\nimport\nfn (";
        let found = written_in(&crate::lexer::lex(text, 0).unwrap_or_default());
        let paths: Vec<String> = found.iter().map(Import::path).collect();
        assert_eq!(paths, ["a", "b.c.d", "f", "k"]);
        assert_eq!(found[2].names.len(), 2);
    }
}

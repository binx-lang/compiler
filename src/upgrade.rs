//! `binx upgrade`: what moving a project to the newest edition changes in
//! its code, and `--fix` to make those changes (shown as a diff first).
//!
//! It reads every .bx file of the project (the folder with binx.json and
//! the folders below it), finds what the newest edition's rules refuse,
//! and explains each place. `--fix` renames, sets binx.json's "edition",
//! checks that the program still compiles under the new rules, and only
//! then writes, if you agree. A file outside any project is always read in
//! the newest edition: `--fix` renames what it refuses.
//!
//! Each edition's changes are listed in src/edition.rs. Today that's one:
//! 2027 reserves words for features to come (a name using one gets `_`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::exit;

use crate::diag::{self, Span};
use crate::lexer::{self, IPart, Tok, Token};
use crate::{edition, fail, load, pkg, reserved_diag, textdiff, usage, OWN_EDITION};

/// What a file needs to move up: its renames, and what can't be renamed.
struct FileChanges {
    text: String,
    edits: Vec<(Span, String)>,
    /// (use, what it would be renamed to), for the report.
    uses: Vec<(edition::Use, String)>,
}

pub fn upgrade_cmd(args: &[String]) {
    let (mut fix, mut yes, mut file) = (false, false, None);
    for a in args {
        match a.as_str() {
            "--fix" => fix = true,
            "--yes" | "-y" => yes = true,
            _ if file.is_none() && !a.starts_with('-') => file = Some(PathBuf::from(a)),
            _ => usage(),
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|e| fail(e.to_string()));
    let start = file.clone().unwrap_or_else(|| cwd.clone());
    let root = start
        .canonicalize()
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", start.display())))
        .ancestors()
        .find(|d| d.join("binx.json").is_file())
        .map(Path::to_path_buf);
    let (files, from) = match &root {
        Some(r) => {
            // Its edition, through the usual reader (which also checks it).
            let probe = file.clone().unwrap_or_else(|| r.join("binx.json"));
            let ed = pkg::project_for(&probe)
                .unwrap_or_else(|e| fail(e))
                .map_or(edition::FIRST, |p| p.edition);
            (bx_files(r), Some(ed))
        }
        None => {
            let Some(f) = &file else {
                fail("no binx.json here or in a folder above: give the file to upgrade, like `binx upgrade app.bx`")
            };
            (with_imports(f), None)
        }
    };
    let to = edition::LATEST;
    // The project's name, from its binx.json.
    let name = root
        .as_ref()
        .and_then(|r| fs::read_to_string(r.join("binx.json")).ok())
        .and_then(|t| crate::jsonv::parse(&t).ok())
        .and_then(|j| {
            j.get("name")
                .and_then(|n| n.str())
                .map(|n| format!("`{n}`"))
        })
        .unwrap_or_else(|| "this project".to_string());
    // Moving to a newer edition, or only renaming what the newest one
    // reserves (code pasted in, or written before the word was reserved).
    let moving = matches!(from, Some(ed) if ed != to);
    match from {
        Some(_) if !moving => eprintln!("{name} is on edition {to}, the newest."),
        Some(ed) => eprintln!("{name} is on edition {ed}; the newest is {to}."),
        None => eprintln!(
            "{} isn't in a project (no binx.json), so it's read in the newest edition, {to}.",
            file.as_ref()
                .map_or(String::new(), |f| f.display().to_string())
        ),
    }

    let mut changes = changes(&files);
    // What to compile again with the changes made: every program, library
    // and test that compiles now.
    let mut entries = Vec::new();
    if changes.values().any(|c| !c.uses.is_empty()) {
        entries = value_calls(&files, &mut changes);
    } else if moving {
        entries = programs(&files);
    }
    let n: usize = changes.values().map(|c| c.uses.len()).sum();
    // Calls to what's renamed (`helper.where(...)`, `query.where(...)`).
    let calls: usize = changes
        .values()
        .map(|c| c.edits.len() - c.uses.iter().filter(|(u, _)| !u.manual).count())
        .sum();
    let manual: usize = changes
        .values()
        .map(|c| c.uses.iter().filter(|(u, _)| u.manual).count())
        .sum();
    let color = crate::in_color(&std::io::stderr());
    if n > 0 {
        let nf = changes.values().filter(|c| !c.uses.is_empty()).count();
        eprintln!(
            "\n{} {} place{} in {nf} file{}{}",
            if moving {
                format!("Moving to {to} changes")
            } else {
                "Renaming reserved words changes".to_string()
            },
            n + calls,
            if n + calls == 1 { "" } else { "s" },
            if nf == 1 { "" } else { "s" },
            if fix { "." } else { ":\n" }
        );
        // With --fix, the diff below shows every change instead.
        for (path, c) in changes.iter().filter(|_| !fix) {
            let mut sm = diag::SourceMap::default();
            sm.add(show(path, &cwd), c.text.clone());
            for (u, new) in &c.uses {
                eprint!("{}", sm.render(&reserved_diag(u, to, new), color));
            }
        }
        if calls > 0 && !fix {
            eprintln!(
                "\nand {calls} call{} to what's renamed (like `helper.where(...)` or `query.where(...)`), renamed with it",
                if calls == 1 { "" } else { "s" }
            );
        }
    } else if moving {
        eprintln!("\nNothing in your code changes: only binx.json's \"edition\".");
    } else {
        eprintln!("ok: nothing in it needs to change");
        return;
    }
    if !fix {
        eprintln!(
            "\nRun `binx upgrade --fix` to see these changes as a diff and apply them{}.",
            if moving {
                format!(", with \"edition\": \"{to}\" in binx.json")
            } else {
                String::new()
            }
        );
        return;
    }
    if manual > 0 {
        fail(format!(
            "{manual} module file{} named with a reserved word: rename {} first (see above); nothing was changed",
            if manual == 1 { " is" } else { "s are" },
            if manual == 1 { "it" } else { "them" }
        ));
    }

    // The new texts, binx.json's included.
    let mut edited: HashMap<PathBuf, String> = HashMap::new();
    for (path, c) in &changes {
        if !c.edits.is_empty() {
            edited.insert(path.clone(), apply(&c.text, &c.edits));
        }
    }
    if let Some(r) = root.as_ref().filter(|_| moving) {
        let mpath = r.join("binx.json");
        let old = fs::read_to_string(&mpath).unwrap_or_else(|e| fail(e.to_string()));
        edited.insert(mpath, set_edition(&old, to));
    }

    // A program with an error of its own: that one, not what the changes
    // make of it.
    if let Some(e) = entries.iter().find(|e| e.broken) {
        OWN_EDITION.with(|c| c.set(Some(edition::UNRESERVED)));
        let _ = load(&e.path, &e.base);
    }
    // Check before writing: everything that compiled still does, under the
    // new rules. (A failure reports the error and stops here.)
    OWN_EDITION.with(|e| e.set(Some(to)));
    for entry in &entries {
        let _ = load(&entry.path, &entry.with(&edited));
    }
    OWN_EDITION.with(|e| e.set(None));

    let color = crate::in_color(&std::io::stdout());
    let mut shown: Vec<(&PathBuf, &String)> = edited.iter().collect();
    shown.sort();
    println!();
    for (path, new) in &shown {
        let old = fs::read_to_string(path).unwrap_or_default();
        print!("{}", textdiff::render(&show(path, &cwd), &old, new, color));
    }
    let k = shown.len();
    let apply = yes || {
        if !std::io::stdin().is_terminal() {
            eprintln!("not applied: run with --yes to apply without asking");
            exit(1);
        }
        eprint!(
            "\nApply these changes to {k} file{}? [y/N] ",
            if k == 1 { "" } else { "s" }
        );
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        matches!(answer.trim(), "y" | "Y" | "yes")
    };
    if !apply {
        eprintln!("nothing changed");
        exit(1);
    }
    for (path, new) in &shown {
        crate::replace_file(path, new)
            .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", path.display())));
    }
    if moving {
        eprintln!(
            "upgraded {name} to edition {to}: {} change{} in your code, and binx.json",
            n + calls,
            if n + calls == 1 { "" } else { "s" }
        );
    } else {
        eprintln!(
            "renamed {} name{}",
            n + calls,
            if n + calls == 1 { "" } else { "s" }
        );
    }
}

/// The renames each file needs, by path.
fn changes(files: &[PathBuf]) -> BTreeMap<PathBuf, FileChanges> {
    let mut lexed = Vec::new();
    for f in files {
        let text = fs::read_to_string(f)
            .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", f.display())));
        let toks = lexer::lex(&text, 0).unwrap_or_else(|d| {
            let mut sm = diag::SourceMap::default();
            sm.add(f.display().to_string(), text.clone());
            eprint!("{}", sm.render(&d, crate::in_color(&std::io::stderr())));
            fail(format!("{}: fix this error first", f.display()))
        });
        lexed.push((f.clone(), text, toks));
    }
    // Every name in the project: a new name must not take one.
    let mut taken = HashSet::new();
    for (_, _, toks) in &lexed {
        idents(toks, &mut |_, n| {
            taken.insert(n.to_string());
        });
    }
    let mut new_name: HashMap<&str, String> = HashMap::new();
    let mut rename = |w: &'static str| -> String {
        new_name
            .entry(w)
            .or_insert_with(|| {
                let mut c = format!("{w}_");
                let mut k = 2;
                while taken.contains(&c) {
                    c = format!("{w}_{k}");
                    k += 1;
                }
                c
            })
            .clone()
    };
    // The reserved words each module (by file name) names things with: its
    // functions and types are reached from other files as `module.name`.
    let mut by_module: HashMap<String, HashSet<&'static str>> = HashMap::new();
    let mut found = Vec::new();
    for (f, _, toks) in &lexed {
        let uses = edition::reserved_uses(toks);
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        by_module
            .entry(stem)
            .or_default()
            .extend(uses.iter().filter(|u| !u.manual).map(|u| u.word));
        found.push(uses);
    }
    let mut out = BTreeMap::new();
    for ((f, text, toks), uses) in lexed.into_iter().zip(found) {
        let mut edits = Vec::new();
        let mut listed = Vec::new();
        for u in uses {
            let new = rename(u.word);
            if !u.manual {
                edits.push((u.span, new.clone()));
            }
            listed.push((u, new));
        }
        // `helper.where(...)` where helper is one of the project's modules
        // that declares `where`: it's renamed there, so here too.
        // (`import helper as h`: `h` is what the file calls it.)
        // Folders too: `import parts.helper`, `import parts.{helper, other as o}`.
        let mut imported: HashMap<String, String> = HashMap::new();
        for i in (0..toks.len()).filter(|&i| crate::imports::brings(&toks, i)) {
            let word = |k: usize| match toks.get(k).map(|t| &t.tok) {
                Some(Tok::Ident(w)) => Some(w.clone()),
                _ => None,
            };
            let is = |k: usize, t: &Tok| toks.get(k).is_some_and(|x| x.tok == *t);
            let mut at = i + 1;
            while word(at).is_some() && is(at + 1, &Tok::Dot) && word(at + 2).is_some() {
                at += 2;
            }
            let mut ends = at + 1;
            if is(at + 1, &Tok::Dot) && is(at + 2, &Tok::LBrace) {
                // `import util.{where}`: `util.where` can be written too.
                if let Some(m) = word(at) {
                    imported.insert(m.clone(), m);
                }
                at += 3;
                let close = (at..toks.len()).find(|&k| is(k, &Tok::RBrace));
                ends = close.unwrap_or(at);
            }
            while at < ends {
                let Some(module) = word(at) else {
                    at += 1;
                    continue;
                };
                let alias = word(at + 2).filter(|_| word(at + 1).as_deref() == Some("as"));
                at += if alias.is_some() { 3 } else { 1 };
                imported.insert(alias.unwrap_or_else(|| module.clone()), module);
            }
        }
        member_uses(&toks, &mut |module, word, span| {
            let module = imported.get(module);
            if module
                .and_then(|m| by_module.get(m))
                .is_some_and(|ws| ws.contains(word))
            {
                if let Some((w, _)) = edition::reserved(word) {
                    edits.push((span, rename(w)));
                }
            }
        });
        out.insert(
            f,
            FileChanges {
                text,
                edits,
                uses: listed,
            },
        );
    }
    out
}

/// Every identifier, inside strings' `{...}` too.
fn idents(toks: &[Token], f: &mut dyn FnMut(Span, &str)) {
    for t in toks {
        match &t.tok {
            Tok::Ident(n) => f(t.span, n),
            Tok::Interp(parts) => {
                for p in parts {
                    if let IPart::Code(inner) = p {
                        idents(inner, f);
                    }
                }
            }
            Tok::Attr(_, inner) => idents(inner, f),
            _ => {}
        }
    }
}

/// Every `a.b`: (a, b, b's span), inside strings' `{...}` too.
fn member_uses(toks: &[Token], f: &mut dyn FnMut(&str, &str, Span)) {
    for (i, t) in toks.iter().enumerate() {
        if let Tok::Interp(parts) = &t.tok {
            for p in parts {
                if let IPart::Code(inner) = p {
                    member_uses(inner, f);
                }
            }
        }
        if let Tok::Attr(_, inner) = &t.tok {
            member_uses(inner, f);
        }
        if let (Some(Tok::Ident(a)), Tok::Dot, Some(Tok::Ident(b))) = (
            i.checked_sub(1).map(|j| &toks[j].tok),
            &t.tok,
            toks.get(i + 1).map(|t| &t.tok),
        ) {
            // `x.y.where` is a field of a field, not a module's name.
            if !matches!(i.checked_sub(2).map(|j| &toks[j].tok), Some(Tok::Dot)) {
                f(a, b, toks[i + 1].span);
            }
        }
    }
}

fn apply(text: &str, edits: &[(Span, String)]) -> String {
    let mut e: Vec<&(Span, String)> = edits.iter().collect();
    e.sort_by_key(|(s, _)| std::cmp::Reverse(s.start));
    e.dedup_by_key(|(s, _)| s.start);
    let mut s = text.to_string();
    for (span, new) in e {
        s.replace_range(span.start..span.end, new);
    }
    s
}

/// binx.json with `"edition": "<to>"`: the value replaced, or the line
/// added after `"name"`.
fn set_edition(json: &str, to: &str) -> String {
    if let Some(k) = json.find("\"edition\"") {
        // Its value, whatever it is: from after the `:` to the end of it.
        if let Some(colon) = json[k + 9..].find(':').map(|p| k + 9 + p) {
            let start =
                colon + 1 + (json[colon + 1..].len() - json[colon + 1..].trim_start().len());
            let end = if json[start..].starts_with('"') {
                json[start + 1..].find('"').map(|p| start + 1 + p + 1)
            } else {
                json[start..].find([',', '}', '\n']).map(|p| start + p)
            };
            if let Some(end) = end {
                return format!("{}\"{to}\"{}", &json[..start], &json[end..]);
            }
        }
    }
    let line_end = json
        .find("\"name\"")
        .and_then(|k| json[k..].find('\n').map(|p| k + p + 1));
    match line_end {
        Some(e) => {
            let indent: String = json[..e]
                .lines()
                .last()
                .unwrap_or("")
                .chars()
                .take_while(|c| c.is_whitespace())
                .collect();
            format!(
                "{}{indent}\"edition\": \"{to}\",\n{}",
                &json[..e],
                &json[e..]
            )
        }
        // A one-line binx.json: after the opening brace.
        None => json.replacen('{', &format!("{{\"edition\": \"{to}\", "), 1),
    }
}

/// The .bx files of a project: its folder and those below, except hidden
/// ones and vendored packages (they upgrade on their own).
fn bx_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let n = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !n.starts_with('.') && n != "vendor" && n != "target" && n != "node_modules" {
                    dirs.push(p);
                }
            } else if n.ends_with(".bx") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// A file outside a project, and the files next to it that it imports.
fn with_imports(f: &Path) -> Vec<PathBuf> {
    let dir = f.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut out = vec![f.to_path_buf()];
    let mut i = 0;
    while i < out.len() {
        let text = fs::read_to_string(&out[i]).unwrap_or_default();
        if let Ok(toks) = lexer::lex(&text, 0) {
            let here = out[i].parent().map(Path::to_path_buf).unwrap_or_default();
            let mut waiting = crate::imports::written_in(&toks);
            while let Some(import) = waiting.pop() {
                match crate::imports::find(&import, &out[i], &[&here, &dir], &|f| f.is_file()) {
                    Ok(crate::imports::Found::File(p)) if !out.contains(&p) => out.push(p),
                    Ok(crate::imports::Found::Each(each)) => waiting.extend(each),
                    _ => {}
                }
            }
        }
        i += 1;
    }
    out
}

/// Something to compile: a program, or a library or a test file through the
/// `main` that `binx check` gives it (in `base`, never written).
struct Entry {
    path: PathBuf,
    base: HashMap<PathBuf, String>,
    /// It has an error already, before any change.
    broken: bool,
}

impl Entry {
    /// `edited`, with this entry's own `main` added to what it needs.
    fn with(&self, edited: &HashMap<PathBuf, String>) -> HashMap<PathBuf, String> {
        let mut all = edited.clone();
        for (path, text) in &self.base {
            let added = fs::read_to_string(path)
                .ok()
                .and_then(|own| text.strip_prefix(own.as_str()).map(str::to_string));
            let new = match (edited.get(path), added) {
                (Some(new), Some(added)) => format!("{new}{added}"),
                _ => text.clone(),
            };
            all.insert(path.clone(), new);
        }
        all
    }
}

/// The files with a `fn main()`.
fn programs(files: &[PathBuf]) -> Vec<Entry> {
    let main = |f: &&PathBuf| {
        let text = fs::read_to_string(f).unwrap_or_default();
        lexer::lex(&text, 0).is_ok_and(|t| {
            t.windows(2)
                .any(|w| w[0].tok == Tok::Fn && w[1].tok == Tok::Ident("main".into()))
        })
    };
    files
        .iter()
        .filter(main)
        .map(|f| Entry {
            path: f.clone(),
            base: HashMap::new(),
            broken: false,
        })
        .collect()
}

/// Adds to `changes` the calls on a value (`query.where("a")`) of what is
/// renamed. Only the type of `query` tells whose `where` that is (a package's
/// type can have one too), so the code is compiled as it is, with no word
/// reserved. Returns what compiled, to compile again once changed: each
/// program (even one with errors, reported then), and each library or test
/// file that no program uses.
fn value_calls(files: &[PathBuf], changes: &mut BTreeMap<PathBuf, FileChanges>) -> Vec<Entry> {
    // The declarations being renamed: (file, position) -> the new name.
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let own: HashMap<PathBuf, PathBuf> = files.iter().map(|f| (real(f), f.clone())).collect();
    let mut renamed: HashMap<(PathBuf, usize), String> = HashMap::new();
    for (path, c) in changes.iter() {
        for (span, new) in &c.edits {
            renamed.insert((real(path), span.start), new.clone());
        }
    }
    let mut covered: HashSet<PathBuf> = HashSet::new();
    let mut found: HashSet<(PathBuf, usize)> = HashSet::new();
    let mut entries = programs(files);
    let with_main: HashSet<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
    let mut rest: Vec<&PathBuf> = files.iter().filter(|f| !with_main.contains(*f)).collect();
    // Tests first: they use the library next to them.
    rest.sort_by_key(|f| !f.to_string_lossy().ends_with("_test.bx"));
    let mut read = |entry: &Entry, covered: &mut HashSet<PathBuf>| -> bool {
        OWN_EDITION.with(|e| e.set(Some(edition::UNRESERVED)));
        let loaded = crate::try_load(&entry.path, &entry.base);
        OWN_EDITION.with(|e| e.set(None));
        let Ok(l) = loaded else { return false };
        // Where a position is: one of the project's files, and where in it.
        let place = |s: Span| {
            let f = l.sm.file_at(s.start);
            (real(Path::new(&f.path)), s.start - f.base)
        };
        covered.extend(l.sm.files.iter().map(|f| real(Path::new(&f.path))));
        let decls: HashMap<String, Span> = l
            .prog
            .funcs
            .iter()
            .map(|f| (crate::check::qualify(&f.module, &f.name), f.name_span))
            .collect();
        for (call, key) in &l.checked.reserved_calls {
            let Some(new) = decls.get(key).and_then(|d| renamed.get(&place(*d))) else {
                continue;
            };
            let (file, start) = place(*call);
            let Some(c) = own.get(&file).and_then(|f| changes.get_mut(f)) else {
                continue;
            };
            if found.insert((file, start)) {
                let span = Span::new(start, start + call.end - call.start);
                c.edits.push((span, new.clone()));
            }
        }
        true
    };
    for e in &mut entries {
        e.broken = !read(e, &mut covered);
    }
    for f in rest {
        let text = fs::read_to_string(f).unwrap_or_default();
        let parses =
            lexer::lex(&text, 0).is_ok_and(|t| crate::parser::parse(t, 0, "", false).is_ok());
        if !parses || covered.contains(&real(f)) {
            continue;
        }
        let (path, base) = crate::check_entry(f);
        let entry = Entry {
            path,
            base,
            broken: false,
        };
        if read(&entry, &mut covered) {
            entries.push(entry);
        } else {
            eprintln!(
                "note: {} doesn't compile, so calls in it may be missed (`binx check` it after)",
                f.display()
            );
        }
    }
    entries
}

/// A path as the user would write it: relative to where they are.
fn show(p: &Path, cwd: &Path) -> String {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    p.strip_prefix(&cwd).unwrap_or(p).display().to_string()
}

#[cfg(test)]
mod tests {
    use super::set_edition;

    #[test]
    fn sets_the_edition_in_binx_json() {
        // Replaced where it is.
        assert_eq!(
            set_edition(
                "{\n  \"name\": \"shop\",\n  \"edition\": \"2027\"\n}\n",
                "2028"
            ),
            "{\n  \"name\": \"shop\",\n  \"edition\": \"2028\"\n}\n"
        );
        // Added after the name, at its indentation.
        assert_eq!(
            set_edition(
                "{\n    \"name\": \"shop\",\n    \"dependencies\": {}\n}\n",
                "2028"
            ),
            "{\n    \"name\": \"shop\",\n    \"edition\": \"2028\",\n    \"dependencies\": {}\n}\n"
        );
        // No name: first in the object.
        assert_eq!(set_edition("{}", "2028"), "{\"edition\": \"2028\", }");
        // A value that isn't text is replaced too: never a second key.
        assert_eq!(
            set_edition("{\"edition\": 7}", "2028"),
            "{\"edition\": \"2028\"}"
        );
        assert_eq!(
            set_edition("{\"edition\":2027, \"name\": \"a\"}", "2028"),
            "{\"edition\":\"2028\", \"name\": \"a\"}"
        );
    }
}

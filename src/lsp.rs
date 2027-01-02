//! `binx lsp`: a language server, for VS Code and every editor that speaks
//! the Language Server Protocol (Neovim, Zed, Helix, Sublime, JetBrains).
//!
//! It answers over stdin and stdout, and uses the compiler itself: errors
//! as you type (the same ones `binx check` gives, unused names included),
//! the type under the cursor, go to definition, completion, and formatting
//! (`binx fmt`). Unsaved text in open files is what gets checked, so an
//! error shows up before you save. Each answer comes from the last version
//! of the program that compiled, so they keep working while you type.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::diag::{self, SourceMap, Span};
use crate::jsonv::{self, J};
use crate::{fmt, ide, pkg, stdlib::STD, try_load, LoadError, Loaded, VERSION};

fn obj(kv: Vec<(&str, J)>) -> J {
    J::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn s(x: impl Into<String>) -> J {
    J::Str(x.into())
}

fn n(x: usize) -> J {
    J::Num(x as f64)
}

/// `file:///Users/me/app%20x/main.bx` → its path.
pub fn uri_to_path(uri: &str) -> PathBuf {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    let b = p.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&p[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

pub fn path_to_uri(p: &Path) -> String {
    let mut out = String::from("file://");
    for c in p.display().to_string().bytes() {
        if c.is_ascii_alphanumeric() || b"/-_.~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// An LSP position (line, UTF-16 character) → a byte offset in `text`.
fn offset_of(text: &str, line: usize, ch: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(p) => start += p + 1,
            None => return text.len(),
        }
    }
    let end = text[start..].find('\n').map_or(text.len(), |p| start + p);
    let mut units = 0;
    for (i, c) in text[start..end].char_indices() {
        if units >= ch {
            return start + i;
        }
        units += c.len_utf16();
    }
    end
}

/// The word that the byte `at` is in, or beside.
fn word_at(text: &str, at: usize) -> &str {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let from = text[..at].trim_end_matches(part).len();
    let to = text.len() - text[at..].trim_start_matches(part).len();
    &text[from..to]
}

/// A byte offset in `text` → an LSP position. One in the middle of a letter
/// is where the letter starts.
fn position(text: &str, offset: usize) -> J {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |p| p + 1);
    let ch: usize = text[start..offset].chars().map(char::len_utf16).sum();
    obj(vec![("line", n(line)), ("character", n(ch))])
}

/// The file a source-map path is, on disk: standard modules are written
/// to ~/.binx/std/<version>/ so an editor can open them.
fn real_path(shown: &str) -> Option<PathBuf> {
    if let Some(m) = shown.strip_prefix("<std>/") {
        let name = m.strip_suffix(".bx")?;
        let src = STD.iter().find(|(n, _)| *n == name)?.1;
        let dir = pkg::home().join("std").join(VERSION);
        let file = dir.join(m);
        if std::fs::read_to_string(&file).ok().as_deref() != Some(src) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&file, src).ok()?;
        }
        return Some(file);
    }
    Some(PathBuf::from(shown))
}

/// A span → an LSP location.
///
/// The span is in the text that compiled. An open file may have changed since: `docs` has
/// what the editor shows, and the answer is a place in that.
fn location(sm: &SourceMap, span: Span, docs: &HashMap<String, String>) -> Option<J> {
    let f = sm.file_at(span.start);
    let path = real_path(&f.path)?;
    let uri = path_to_uri(&path);
    let (from, to) = (span.start - f.base, span.end.max(span.start) - f.base);
    let (now, from, to) = match docs.get(&uri).filter(|now| **now != f.text) {
        Some(now) => {
            let from = moved(&f.text, now, from)?;
            (now, from, moved(&f.text, now, to).unwrap_or(from).max(from))
        }
        None => (&f.text, from, to),
    };
    let range = obj(vec![
        ("start", position(now, from)),
        ("end", position(now, to)),
    ]);
    Some(obj(vec![("uri", s(uri)), ("range", range)]))
}

/// Where the byte `at` of `old` is in `new`, when what's between them is one change. None
/// for what the change took away.
fn moved(old: &str, new: &str, at: usize) -> Option<usize> {
    let same = |a: &mut dyn Iterator<Item = u8>, b: &mut dyn Iterator<Item = u8>| {
        a.zip(b).take_while(|(x, y)| x == y).count()
    };
    let before = same(&mut old.bytes(), &mut new.bytes());
    if at < before {
        return Some(at);
    }
    let most = old.len().min(new.len()) - before;
    let after = same(&mut old.bytes().rev(), &mut new.bytes().rev()).min(most);
    if at + after >= old.len() {
        return Some(at + new.len() - old.len());
    }
    (at == before).then_some(at)
}

struct Server {
    /// Open files: uri → their text as typed (saved or not).
    docs: HashMap<String, String>,
    /// The last version of each open file that compiled (as part of its
    /// program), with the file's text then.
    good: HashMap<String, (Rc<Loaded>, String)>,
    /// What each program's last check (by its entry file) says of each file.
    /// Two programs may have a file in common: an editor gets one list for it.
    published: HashMap<String, HashMap<String, Vec<J>>>,
    /// The programs of this round of checks: what others said before is old.
    fresh: HashSet<String>,
    /// How the editor writes the address of a file that it opened, when it
    /// isn't how we do: some leave `+` and `@` as they are.
    spelled: HashMap<String, String>,
    out: Box<dyn Write>,
}

fn has_main(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("fn main("))
}

/// The tests of a file being written, for the `main` that runs them: none
/// while it can't be read. One that takes something, or gives something, is
/// said when it runs.
fn tests_in(text: &str) -> Vec<(String, Option<String>, bool)> {
    let module = crate::lexer::lex(text, 0).and_then(|t| crate::parser::parse(t, 0, "", false));
    let Ok((module, _)) = module else {
        return Vec::new();
    };
    let tests = module.funcs.iter().filter_map(|f| {
        let can_fail = matches!(f.ret, Some(crate::ast::TypeExpr::Res(None, _)));
        let runs = f.name.starts_with("test_") && f.params.is_empty();
        (runs && (f.ret.is_none() || can_fail)).then(|| (f.name.clone(), None, can_fail))
    });
    tests.collect()
}

impl Server {
    /// The file's address as we write it, so that one file has one address.
    fn known_as(&mut self, params: &mut J) {
        let J::Obj(kv) = params else { return };
        for (k, v) in kv {
            match v {
                J::Str(uri) if k == "uri" => {
                    let ours = path_to_uri(&uri_to_path(uri));
                    if ours != *uri {
                        self.spelled.insert(ours.clone(), uri.clone());
                        *uri = ours;
                    }
                }
                J::Obj(_) if k == "textDocument" => self.known_as(v),
                _ => {}
            }
        }
    }

    /// ...and back, in an answer.
    fn as_spelled(&self, j: &mut J) {
        match j {
            J::Arr(all) => all.iter_mut().for_each(|x| self.as_spelled(x)),
            J::Obj(kv) => {
                for (k, v) in kv {
                    match v {
                        J::Str(uri) if k == "uri" => {
                            if let Some(theirs) = self.spelled.get(uri) {
                                *uri = theirs.clone();
                            }
                        }
                        _ => self.as_spelled(v),
                    }
                }
            }
            _ => {}
        }
    }

    /// Checks every open file, each in its program.
    fn check_all(&mut self) {
        self.fresh.clear();
        let mut all: Vec<String> = self.docs.keys().cloned().collect();
        all.sort();
        let mut told = HashSet::new();
        for u in all {
            told.extend(self.check(&u));
        }
        // A program that no open file is in any more.
        let old: Vec<String> = self.published.keys().cloned().collect();
        for entry in old {
            if !self.fresh.contains(&entry) {
                let files = self.published.remove(&entry).unwrap_or_default();
                told.extend(files.into_keys());
            }
        }
        self.show_all(told);
    }

    /// Each file once, when everything is known.
    fn show_all(&mut self, files: HashSet<String>) {
        let mut files: Vec<String> = files.into_iter().collect();
        files.sort();
        files.iter().for_each(|f| self.show(f));
    }

    /// Sends the editor all that its programs say of a file.
    fn show(&mut self, file: &str) {
        let mut programs: Vec<&String> = self.published.keys().collect();
        programs.sort();
        let mut all: Vec<J> = Vec::new();
        for p in programs {
            for d in self.published[p].get(file).into_iter().flatten() {
                if !all.contains(d) {
                    all.push(d.clone());
                }
            }
        }
        self.notify(
            "textDocument/publishDiagnostics",
            obj(vec![("uri", s(file)), ("diagnostics", J::Arr(all))]),
        );
    }

    fn send(&mut self, mut msg: J) {
        if !self.spelled.is_empty() {
            self.as_spelled(&mut msg);
        }
        let body = msg.pretty();
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{body}", body.len());
        let _ = self.out.flush();
    }

    fn reply(&mut self, id: &J, result: J) {
        self.send(obj(vec![
            ("jsonrpc", s("2.0")),
            ("id", id.clone()),
            ("result", result),
        ]));
    }

    fn notify(&mut self, method: &str, params: J) {
        self.send(obj(vec![
            ("jsonrpc", s("2.0")),
            ("method", s(method)),
            ("params", params),
        ]));
    }

    /// The unsaved text of every open file, for the compiler to read
    /// instead of the files on disk.
    fn edits(&self) -> HashMap<PathBuf, String> {
        self.docs
            .iter()
            .map(|(u, t)| (uri_to_path(u), t.clone()))
            .collect()
    }

    /// The program a file is part of: itself if it has a `main`, else an
    /// open file that does, else main.bx at the top of its project.
    fn entry_for(&self, path: &Path) -> PathBuf {
        let text = self
            .docs
            .get(&path_to_uri(path))
            .cloned()
            .or_else(|| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        if has_main(&text) {
            return path.to_path_buf();
        }
        let root = path
            .ancestors()
            .skip(1)
            .find(|d| d.join("binx.json").is_file())
            .or(path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut open: Vec<(&String, &String)> = self.docs.iter().collect();
        open.sort();
        for (u, t) in open {
            let p = uri_to_path(u);
            if p != path && p.starts_with(&root) && has_main(t) {
                return p;
            }
        }
        let main = root.join("main.bx");
        if main.is_file() {
            return main;
        }
        path.to_path_buf()
    }

    /// How `file` is checked when no program has it: a test file with the
    /// `main` that `binx test` gives it, a package's file through a small
    /// program that imports it (as `binx check` does).
    fn alone(&self, file: &Path) -> (PathBuf, HashMap<PathBuf, String>) {
        let mut edits = self.edits();
        let text = edits.get(file).cloned().unwrap_or_default();
        let (entry, own) = crate::entry_of(file, &text, || tests_in(&text));
        edits.extend(own);
        // No test yet, or a name that nothing can import.
        // (One that can't be read yet says why by itself, where that is.)
        let whole = || {
            let toks = crate::lexer::lex(&text, 0);
            toks.and_then(|t| crate::parser::parse(t, 0, "", false))
                .is_ok()
        };
        if entry == file && edits.get(file) == Some(&text) && !has_main(&text) && whole() {
            edits.insert(file.to_path_buf(), format!("{text}\n\nfn main() {{\n}}\n"));
        }
        (entry, edits)
    }

    /// Checks the program `uri` is part of. Gives the files it says something new about.
    #[allow(clippy::result_large_err)]
    fn check(&mut self, uri: &str) -> HashSet<String> {
        let file = uri_to_path(uri);
        let is_test = file.to_string_lossy().ends_with("_test.bx");
        let mut path = self.entry_for(&file);
        let mut edits = self.edits();
        let by_itself = is_test || path == file;
        if by_itself {
            (path, edits) = self.alone(&file);
        }
        let load = |path: &Path, edits: &HashMap<PathBuf, String>| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| try_load(path, edits)))
        };
        // A file checked by itself counts under its own name: its program may be one that several
        // files of the folder have alike.
        let mut entry = path_to_uri(if by_itself { &file } else { &path });
        let mut result = load(&path, &edits);
        // The project's program doesn't use this file (yet).
        let has_it = |l: &Loaded| l.sm.files.iter().any(|f| Path::new(&f.path) == file);
        if path != file && matches!(&result, Ok(Ok(l)) if !has_it(l)) {
            (path, edits) = self.alone(&file);
            result = load(&path, &edits);
            entry = path_to_uri(&file);
        }
        // Neither does a program with an error of its own, as far as it was read.
        let without = match &result {
            Ok(Err(LoadError::Diag(sm, _) | LoadError::Reserved(sm, ..))) => {
                !sm.files.iter().any(|f| Path::new(&f.path) == file)
            }
            _ => false,
        };
        let mut touched = HashSet::new();
        if without && !by_itself {
            let (own, edits) = self.alone(&file);
            let result = load(&own, &edits);
            touched = self.publish(uri, &own, path_to_uri(&file), result);
        }
        touched.extend(self.publish(uri, &path, entry, result));
        touched
    }

    /// Keeps what the program `path` says of its files, as `entry`'s. Gives the files it says
    /// something new about.
    fn publish(
        &mut self,
        uri: &str,
        path: &Path,
        entry: String,
        result: std::thread::Result<Result<Loaded, LoadError>>,
    ) -> HashSet<String> {
        let text = self.docs.get(&path_to_uri(path)).cloned();
        let text = text.unwrap_or_default();
        // (file uri → diagnostics)
        let mut by_file: HashMap<String, Vec<J>> = HashMap::new();
        // kind: 0 an error, 1 an unused name, 2 a warning.
        let mut add = |sm: &SourceMap, d: &diag::Diag, kind: u8| {
            let f = sm.file_at(d.span.start);
            if f.path.starts_with("<std>/") || f.path.ends_with(crate::CHECK_WRAPPER) {
                return;
            }
            let file_uri = path_to_uri(Path::new(&f.path));
            let mut msg = d.msg.clone();
            if let Some(h) = &d.help {
                msg = format!("{msg}\n{h}");
            }
            let mut kv = vec![
                (
                    "range",
                    obj(vec![
                        ("start", position(&f.text, d.span.start - f.base)),
                        (
                            "end",
                            position(&f.text, d.span.end.max(d.span.start) - f.base),
                        ),
                    ]),
                ),
                ("severity", n(if kind == 2 { 2 } else { 1 })),
                ("source", s("binx")),
                ("message", s(msg)),
            ];
            if kind == 1 {
                kv.push(("tags", J::Arr(vec![n(1)])));
            }
            by_file.entry(file_uri).or_default().push(obj(kv));
        };
        match result {
            Ok(Ok(l)) => {
                for u in &l.unused {
                    let split = matches!(u.fix, crate::check::Fix::Wrap(_));
                    add(&l.sm, &u.diag, if split { 0 } else { 1 });
                }
                for d in &l.sql_mistakes {
                    let stops = l.sql_mode == crate::dbcheck::Mode::Error;
                    add(&l.sm, d, if stops { 0 } else { 2 });
                }
                for d in l.critical.iter().flatten() {
                    add(&l.sm, d, 0);
                }
                for d in ide::zone_warnings(&view(&l)) {
                    add(&l.sm, &d, 2);
                }
                // Every open file of the program can now answer questions.
                let l = Rc::new(l);
                for f in &l.sm.files {
                    let u = path_to_uri(Path::new(&f.path));
                    if let Some(t) = self.docs.get(&u) {
                        self.good.insert(u, (l.clone(), t.clone()));
                    }
                }
            }
            Ok(Err(LoadError::Diag(sm, d))) => {
                add(&sm, &d, 0);
                d.more.iter().for_each(|d| add(&sm, d, 0));
            }
            Ok(Err(LoadError::Reserved(sm, uses, ed))) => {
                for u in &uses {
                    let d = crate::reserved_diag(u, ed, &format!("{}_", u.word));
                    add(&sm, &d, 0);
                }
            }
            Ok(Err(LoadError::Message(m))) => {
                let mut sm = SourceMap::default();
                sm.add(path.display().to_string(), text.clone());
                add(&sm, &diag::Diag::new(m, Span::new(0, 0)), 0);
            }
            Err(_) => {
                let mut sm = SourceMap::default();
                sm.add(path.display().to_string(), text.clone());
                let d = diag::Diag::new("the compiler stopped unexpectedly on this file (a bug in BinX: please report it)", Span::new(0, 0));
                add(&sm, &d, 0);
            }
        }
        let mut touched: HashSet<String> = by_file.keys().cloned().collect();
        touched.insert(uri.to_string());
        self.fresh.insert(entry.clone());
        if let Some(before) = self.published.insert(entry, by_file) {
            touched.extend(before.into_keys());
        }
        touched
    }

    /// The last analysis of `uri` that compiled, and the source-map offset
    /// of an LSP position in it.
    fn at(&self, params: &J) -> Option<(&Loaded, usize, String)> {
        let uri = params.get("textDocument")?.get("uri")?.str()?.to_string();
        let pos = params.get("position")?;
        let line = num(pos.get("line")?)?;
        let ch = num(pos.get("character")?)?;
        let (l, text) = self.good.get(&uri)?;
        let path = uri_to_path(&uri).display().to_string();
        let file = l.sm.files.iter().find(|f| f.path == path)?;
        let local = match self.docs.get(&uri).filter(|now| *now != text) {
            // Typed since then, and not finished: what's under the pointer is further
            // down in the text that compiled, or not in it yet.
            Some(now) => {
                let there = offset_of(now, line, ch);
                let here = moved(now, text, there)?;
                if word_at(now, there) != word_at(text, here) {
                    return None;
                }
                here
            }
            None => offset_of(text, line, ch),
        };
        Some((l.as_ref(), file.base + local, uri))
    }

    fn handle(&mut self, msg: J) -> bool {
        let method = msg.get("method").and_then(J::str).unwrap_or("").to_string();
        let id = msg.get("id").cloned();
        let mut params = msg.get("params").cloned().unwrap_or(J::Null);
        self.known_as(&mut params);
        match method.as_str() {
            "initialize" => {
                let caps = obj(vec![
                    (
                        "textDocumentSync",
                        obj(vec![
                            ("openClose", J::Bool(true)),
                            ("change", n(1)),
                            ("save", J::Bool(true)),
                        ]),
                    ),
                    ("hoverProvider", J::Bool(true)),
                    ("definitionProvider", J::Bool(true)),
                    ("documentFormattingProvider", J::Bool(true)),
                    (
                        "completionProvider",
                        obj(vec![(
                            "triggerCharacters",
                            J::Arr([".", "(", "[", ",", " ", "\""].map(s).into()),
                        )]),
                    ),
                    (
                        "signatureHelpProvider",
                        obj(vec![(
                            "triggerCharacters",
                            J::Arr(["(", ","].map(s).into()),
                        )]),
                    ),
                ]);
                let info = obj(vec![("name", s("binx")), ("version", s(VERSION))]);
                if let Some(id) = id {
                    self.reply(&id, obj(vec![("capabilities", caps), ("serverInfo", info)]));
                }
            }
            "textDocument/didOpen" => {
                let Some(d) = params.get("textDocument") else {
                    return true;
                };
                if let (Some(uri), Some(text)) = (
                    d.get("uri").and_then(J::str),
                    d.get("text").and_then(J::str),
                ) {
                    self.docs.insert(uri.to_string(), text.to_string());
                    // (Others import it: what the editor has may not be what's saved.)
                    self.check_all();
                }
            }
            "textDocument/didChange" => {
                let uri = params
                    .get("textDocument")
                    .and_then(|d| d.get("uri"))
                    .and_then(J::str)
                    .map(str::to_string);
                let text = match params.get("contentChanges") {
                    Some(J::Arr(cs)) => cs
                        .last()
                        .and_then(|c| c.get("text"))
                        .and_then(J::str)
                        .map(str::to_string),
                    _ => None,
                };
                if let (Some(uri), Some(text)) = (uri, text) {
                    self.docs.insert(uri.clone(), text);
                    // A module that others import: check them too.
                    self.check_all();
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = params
                    .get("textDocument")
                    .and_then(|d| d.get("uri"))
                    .and_then(J::str)
                {
                    let told = self.check(uri);
                    self.show_all(told);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .get("textDocument")
                    .and_then(|d| d.get("uri"))
                    .and_then(J::str)
                {
                    // Its unsaved text is gone: what's on disk counts again.
                    let uri = uri.to_string();
                    self.docs.remove(&uri);
                    self.good.remove(&uri);
                    self.check_all();
                    self.show(&uri);
                }
            }
            "textDocument/hover" => {
                let r = self.at(&params).and_then(|(l, at, _)| {
                    let (span, md) = ide::hover(&view(l), at)?;
                    let range = location(&l.sm, span, &self.docs)?.get("range")?.clone();
                    Some(obj(vec![
                        (
                            "contents",
                            obj(vec![("kind", s("markdown")), ("value", s(md))]),
                        ),
                        ("range", range),
                    ]))
                });
                if let Some(id) = id {
                    self.reply(&id, r.unwrap_or(J::Null));
                }
            }
            "textDocument/definition" => {
                let r = self.at(&params).and_then(|(l, at, _)| {
                    location(&l.sm, ide::definition(&view(l), at)?, &self.docs)
                });
                if let Some(id) = id {
                    self.reply(&id, r.unwrap_or(J::Null));
                }
            }
            "textDocument/completion" => {
                // Asked for by itself after a `(` or a space: only what fits
                // there, and the rest once something is typed.
                let typed = params
                    .get("context")
                    .and_then(|c| c.get("triggerCharacter"));
                let only_first = typed.and_then(J::str).is_some_and(|c| c != ".");
                let items = self.complete(&params, only_first);
                let items = match only_first {
                    true => obj(vec![
                        ("isIncomplete", J::Bool(true)),
                        ("items", J::Arr(items)),
                    ]),
                    false => J::Arr(items),
                };
                if let Some(id) = id {
                    self.reply(&id, items);
                }
            }
            "textDocument/signatureHelp" => {
                let r = self.call(&params);
                if let Some(id) = id {
                    self.reply(&id, r.unwrap_or(J::Null));
                }
            }
            "textDocument/formatting" => {
                let uri = params
                    .get("textDocument")
                    .and_then(|d| d.get("uri"))
                    .and_then(J::str)
                    .unwrap_or("");
                let r = self.docs.get(uri).and_then(|text| {
                    let new = fmt::format(text).ok()?;
                    let end = position(text, text.len());
                    Some(J::Arr(vec![obj(vec![
                        (
                            "range",
                            obj(vec![
                                ("start", obj(vec![("line", n(0)), ("character", n(0))])),
                                ("end", end),
                            ]),
                        ),
                        ("newText", s(new)),
                    ])]))
                });
                if let Some(id) = id {
                    self.reply(&id, r.unwrap_or(J::Null));
                }
            }
            "shutdown" => {
                if let Some(id) = id {
                    self.reply(&id, J::Null);
                }
            }
            "exit" => return false,
            _ => {
                // A request we don't answer: say so, as the protocol asks.
                if let Some(id) = id {
                    self.send(obj(vec![
                        ("jsonrpc", s("2.0")),
                        ("id", id),
                        (
                            "error",
                            obj(vec![
                                ("code", J::Num(-32601.0)),
                                ("message", s(format!("binx doesn't handle {method}"))),
                            ]),
                        ),
                    ]));
                }
            }
        }
        true
    }

    /// The document a request is about: its address, its text, and where the
    /// cursor is in it.
    fn cursor<'a>(&'a self, params: &'a J) -> Option<(&'a str, &'a str, usize)> {
        let uri = params.get("textDocument")?.get("uri")?.str()?;
        let (pos, text) = (params.get("position")?, self.docs.get(uri)?);
        let (line, ch) = (num(pos.get("line")?)?, num(pos.get("character")?)?);
        Some((uri, text, offset_of(text, line, ch)))
    }

    /// The last version of a document that compiled, its text, and where the
    /// file starts in its source map.
    fn good(&self, uri: &str) -> Option<(ide::Loaded<'_>, &str, usize)> {
        let path = uri_to_path(uri).display().to_string();
        let (l, old) = self.good.get(uri)?;
        let file = l.sm.files.iter().find(|f| f.path == path)?;
        Some((view(l), old.as_str(), file.base))
    }

    /// What the call around the cursor takes.
    fn call(&self, params: &J) -> Option<J> {
        let (uri, text, here) = self.cursor(params)?;
        let (v, old, base) = self.good(uri)?;
        let c = ide::call_at(Some((&v, old, base)), text, here)?;
        let params = c.params.into_iter().map(|p| obj(vec![("label", s(p))]));
        let mut shown = vec![
            ("label", s(c.text)),
            ("parameters", J::Arr(params.collect())),
        ];
        if !c.doc.is_empty() {
            let doc = obj(vec![("kind", s("markdown")), ("value", s(c.doc))]);
            shown.push(("documentation", doc));
        }
        Some(obj(vec![
            ("signatures", J::Arr(vec![obj(shown)])),
            ("activeSignature", n(0)),
            ("activeParameter", n(c.at)),
        ]))
    }

    fn complete(&self, params: &J, only_first: bool) -> Vec<J> {
        let Some((uri, text, here)) = self.cursor(params) else {
            return Vec::new();
        };
        let good = self.good(uri);
        let done = match &good {
            Some((v, old, base)) => ide::complete_text(Some((v, *old, *base)), text, here),
            None if self.good.contains_key(uri) => return Vec::new(),
            None => ide::complete_text(None, text, here),
        };
        // Text inside quotes ("America/Mon") isn't one word to an editor:
        // each suggestion says exactly what it replaces.
        let word_start = ide::word_start(&text[..here]);
        let range = obj(vec![
            ("start", position(text, done.from)),
            ("end", position(text, here)),
        ]);
        // What fits there comes before the rest, in its own order.
        let first = done.first.into_iter().enumerate().map(|(k, f)| {
            let range = obj(vec![
                ("start", position(text, f.from)),
                ("end", position(text, here)),
            ]);
            obj(vec![
                ("label", s(f.item.label)),
                ("kind", n(f.item.kind as usize)),
                ("detail", s(f.item.detail)),
                ("sortText", s(format!("0{k:04}"))),
                ("filterText", s(f.find)),
                (
                    "textEdit",
                    obj(vec![("range", range), ("newText", s(f.text))]),
                ),
            ])
        });
        if only_first {
            return first.collect();
        }
        let rest = done.items.into_iter().map(|i| {
            let mut f = vec![("label", s(i.label.clone())), ("kind", n(i.kind as usize))];
            if !i.detail.is_empty() {
                f.push(("detail", s(i.detail)));
            }
            if done.from != word_start {
                f.push(("filterText", s(i.label.clone())));
                f.push((
                    "textEdit",
                    obj(vec![("range", range.clone()), ("newText", s(i.label))]),
                ));
            }
            obj(f)
        });
        first.chain(rest).collect()
    }
}

/// The program as the editor tools read it.
fn view(l: &crate::Loaded) -> ide::Loaded<'_> {
    ide::Loaded {
        sm: &l.sm,
        prog: &l.prog,
        checked: &l.checked,
        failures: &l.failures,
    }
}

fn num(j: &J) -> Option<usize> {
    match j {
        J::Num(x) if *x >= 0.0 => Some(*x as usize),
        _ => None,
    }
}

/// Reads one message: `Content-Length: n`, a blank line, then n bytes. None at the end of
/// the input; why, for one that can't be read: the editor has more to say after it.
fn read_message(r: &mut impl BufRead) -> Option<Result<J, String>> {
    let mut len = None;
    loop {
        let mut line = Vec::new();
        if r.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, v)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse::<u64>().ok();
            }
        }
    }
    let Some(len) = len else {
        return Some(Err("no Content-Length before it".into()));
    };
    let mut body = Vec::new();
    if r.take(len).read_to_end(&mut body).ok()? as u64 != len {
        return None;
    }
    Some(jsonv::parse_any(&String::from_utf8_lossy(&body)))
}

pub fn serve(args: &[String]) {
    if args.iter().any(|a| a != "--stdio") {
        crate::usage();
    }
    let mut server = Server {
        docs: HashMap::new(),
        good: HashMap::new(),
        published: HashMap::new(),
        fresh: HashSet::new(),
        spelled: HashMap::new(),
        out: Box::new(std::io::stdout()),
    };
    let stdin = std::io::stdin();
    let mut r = BufReader::new(stdin.lock());
    while let Some(msg) = read_message(&mut r) {
        match msg {
            Ok(msg) => {
                if !server.handle(msg) {
                    break;
                }
            }
            Err(e) => server.send(obj(vec![
                ("jsonrpc", J::Str("2.0".into())),
                ("id", J::Null),
                (
                    "error",
                    obj(vec![
                        ("code", J::Num(-32700.0)),
                        ("message", J::Str(format!("not JSON: {e}"))),
                    ]),
                ),
            ])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16_units() {
        let t = "let a = 1\nlet é = \"😀x\"\n";
        assert_eq!(offset_of(t, 1, 4), t.find('é').unwrap());
        // 😀 is two UTF-16 units.
        let x = t.find('x').unwrap();
        assert_eq!(offset_of(t, 1, 11), x);
        assert_eq!(
            position(t, x).pretty(),
            obj(vec![("line", n(1)), ("character", n(11))]).pretty()
        );
        assert_eq!(offset_of(t, 9, 0), t.len());
        // In the middle of a letter: where it starts.
        assert_eq!(position(t, x - 2).pretty(), position(t, x - 4).pretty());
    }

    #[test]
    fn uris_round_trip() {
        let p = Path::new("/Users/me/my app/é.bx");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///Users/me/my%20app/%C3%A9.bx");
        assert_eq!(uri_to_path(&u), p);
    }
}

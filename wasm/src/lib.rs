//! BinX in the browser: the playground's checker, formatter and interpreter.
//!
//! These are the compiler's own source files (the `#[path]` modules below),
//! compiled to WebAssembly, so the playground reports exactly the errors
//! `binx check` reports and runs programs as `binx run` does. The page talks
//! to it through a few plain exported functions that exchange UTF-8 JSON
//! (no generated bindings): see site/public/playground/worker.js.

// Parts of the compiler that only native code generation uses are unused here.
#![allow(dead_code)]

#[path = "../../src/ast.rs"]
mod ast;
#[path = "../../src/calc.rs"]
mod calc;
#[path = "../../src/check.rs"]
mod check;
#[path = "../../src/closures.rs"]
mod closures;
#[path = "../../src/consts.rs"]
mod consts;
#[path = "../../src/decimal.rs"]
mod decimal;
#[path = "../../src/diag.rs"]
mod diag;
#[path = "../../src/edition.rs"]
mod edition;
#[path = "../../src/failures.rs"]
mod failures;
#[path = "../../src/fmt.rs"]
mod fmt;
#[path = "../../src/frontend.rs"]
mod frontend;
#[path = "../../src/generics.rs"]
mod generics;
#[path = "../../src/exports.rs"]
mod exports;
#[path = "../../src/held.rs"]
mod held;
#[path = "../../src/interfaces.rs"]
mod interfaces;
#[path = "../../src/ide.rs"]
mod ide;
#[path = "../../src/imports.rs"]
mod imports;
#[path = "../../src/marks.rs"]
mod marks;
#[path = "../../src/interp.rs"]
mod interp;
#[path = "../../src/interp_http.rs"]
mod interp_http;
#[path = "../../src/interp_table.rs"]
mod interp_table;
#[path = "../../src/lexer.rs"]
mod lexer;
#[path = "../../src/lists.rs"]
mod lists;
#[path = "../../src/moves.rs"]
mod moves;
#[path = "../../src/owntext.rs"]
mod owntext;
#[path = "../../src/routes.rs"]
mod routes;
#[path = "../../src/quotes.rs"]
mod quotes;
#[path = "../../src/parser.rs"]
mod parser;
#[path = "../../src/reach.rs"]
mod reach;
#[path = "../../src/records.rs"]
mod records;
#[path = "../../src/rows.rs"]
mod rows;
#[path = "../../src/sql.rs"]
mod sql;
#[path = "../../src/jsonv.rs"]
mod jsonv;
#[path = "../../src/native.rs"]
mod native;
#[path = "../../src/takes.rs"]
mod takes;
#[path = "../../src/target.rs"]
mod target;
#[path = "../../src/settings.rs"]
mod settings;
#[path = "../../src/enums.rs"]
mod enums;
#[path = "../../src/defaults.rs"]
mod defaults;
#[path = "../../src/stdlib.rs"]
mod stdlib;
#[path = "../../src/official.rs"]
mod official;
#[path = "../../src/tags.rs"]
mod tags;

use std::cell::RefCell;

use diag::{Diag, SourceMap};

const FILE: &str = "main.bx";

#[link(wasm_import_module = "env")]
extern "C" {
    /// The page's clock in ms (`performance.now()`).
    fn binx_now() -> f64;
    /// The date and time in ms since 1970 (`Date.now()`).
    fn binx_wall() -> f64;
}

thread_local! {
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static VM: RefCell<Option<interp::Vm>> = const { RefCell::new(None) };
    /// The last program that compiled, and its text: completion reads the
    /// names from it while the current text is half-typed.
    static GOOD: RefCell<Option<(frontend::Loaded, String)>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn binx_alloc(n: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(n.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `p` and `n` come from `binx_alloc`.
#[no_mangle]
pub unsafe extern "C" fn binx_free(p: *mut u8, n: usize) {
    drop(Vec::from_raw_parts(p, 0, n.max(1)));
}

/// The length of the last result (its address is what the call returned).
#[no_mangle]
pub extern "C" fn binx_result_len() -> usize {
    RESULT.with(|r| r.borrow().len())
}

fn result(json: String) -> *const u8 {
    RESULT.with(|r| {
        *r.borrow_mut() = json.into_bytes();
        r.borrow().as_ptr()
    })
}

unsafe fn input(p: *const u8, n: usize) -> String {
    String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A byte offset in `src` as a UTF-16 position (what the editor counts).
fn utf16(src: &str, byte: usize) -> usize {
    let mut b = byte.min(src.len());
    while !src.is_char_boundary(b) {
        b -= 1;
    }
    src[..b].encode_utf16().count()
}

/// One diagnostic as JSON. Positions outside the user's file (in the
/// standard library) are shown at the start of it.
/// Unused code is shown greyed; a calculation without its parentheses isn't.
fn kind(u: &check::Unused) -> &'static str {
    match u.fix {
        check::Fix::Wrap(_) => "error",
        _ => "unused",
    }
}

fn diag_json(sm: &SourceMap, src: &str, d: &Diag, kind: &str) -> String {
    let in_root = sm
        .files
        .first()
        .is_some_and(|f| d.span.start < f.text.len() + 1 && f.path == FILE);
    let (a, b) = if in_root {
        (d.span.start, d.span.end.max(d.span.start))
    } else {
        (0, 0)
    };
    let (line, col) = diag::line_col(src, a.min(src.len()));
    format!(
        "{{\"kind\":{},\"from\":{},\"to\":{},\"line\":{line},\"col\":{col},\"message\":{},\"help\":{},\"rendered\":{}}}",
        esc(kind),
        utf16(src, a),
        utf16(src, b),
        esc(&d.msg),
        d.help.as_deref().map(esc).unwrap_or_else(|| "null".into()),
        esc(&sm.render(d, false)),
    )
}

/// Loads and checks `src`: the program, or its diagnostics as JSON.
fn load(src: &str) -> Result<frontend::Loaded, String> {
    match frontend::load(FILE, src) {
        Err((sm, mut d)) => {
            let more = std::mem::take(&mut d.more);
            let all: Vec<String> = std::iter::once(&d)
                .chain(&more)
                .map(|d| diag_json(&sm, src, d, "error"))
                .collect();
            Err(format!("[{}]", all.join(",")))
        }
        Ok(l) if !l.unused.is_empty() => {
            let ds: Vec<String> = l
                .unused
                .iter()
                .map(|u| diag_json(&l.sm, src, &u.diag, kind(u)))
                .collect();
            Err(format!("[{}]", ds.join(",")))
        }
        Ok(l) => Ok(l),
    }
}

/// `{"diagnostics": [...]}`: empty when the program is fine.
#[no_mangle]
pub unsafe extern "C" fn binx_check(p: *const u8, n: usize) -> *const u8 {
    let src = input(p, n);
    let ds = match frontend::load(FILE, &src) {
        Ok(l) if l.unused.is_empty() => {
            GOOD.with(|g| *g.borrow_mut() = Some((l, src.clone())));
            "[]".to_string()
        }
        Ok(l) => {
            // Unused names are reported, but the program compiled.
            let ds: Vec<String> = l
                .unused
                .iter()
                .map(|u| diag_json(&l.sm, &src, &u.diag, kind(u)))
                .collect();
            GOOD.with(|g| *g.borrow_mut() = Some((l, src.clone())));
            format!("[{}]", ds.join(","))
        }
        Err(_) => load(&src).err().unwrap_or_else(|| "[]".to_string()),
    };
    result(format!("{{\"diagnostics\":{ds}}}"))
}

/// `{"ok": true, "text": ...}`, or `{"ok": false, "diagnostics": [...]}`.
#[no_mangle]
pub unsafe extern "C" fn binx_format(p: *const u8, n: usize) -> *const u8 {
    let src = input(p, n);
    result(match fmt::format(&src) {
        Ok(text) => format!("{{\"ok\":true,\"text\":{}}}", esc(&text)),
        Err(d) => {
            let mut sm = SourceMap::default();
            sm.add(FILE.into(), src.clone());
            format!(
                "{{\"ok\":false,\"diagnostics\":[{}]}}",
                diag_json(&sm, &src, &d, "error")
            )
        }
    })
}

/// Checks and starts a program: `{"ok": true}` or `{"ok": false, "diagnostics": [...]}`.
#[no_mangle]
pub unsafe extern "C" fn binx_run_start(p: *const u8, n: usize) -> *const u8 {
    let src = input(p, n);
    VM.with(|v| *v.borrow_mut() = None);
    let l = match load(&src) {
        Ok(l) => l,
        Err(ds) => return result(format!("{{\"ok\":false,\"diagnostics\":{ds}}}")),
    };
    let Some(prog) = interp::compile(&l.prog, &l.checked, l.sm) else {
        let mut sm = SourceMap::default();
        sm.add(FILE.into(), src.clone());
        let d = Diag::new("the program has no `fn main()`", diag::Span::new(0, 0))
            .help("a program starts in `fn main()` ... `end`");
        return result(format!(
            "{{\"ok\":false,\"diagnostics\":[{}]}}",
            diag_json(&sm, &src, &d, "error")
        ));
    };
    let vm = interp::Vm::new(
        prog,
        Box::new(|| unsafe { binx_now() } as i64),
        Box::new(|| (unsafe { binx_wall() } * 1_000_000.0) as i64),
    );
    VM.with(|v| *v.borrow_mut() = Some(vm));
    result("{\"ok\":true}".into())
}

/// Runs about `budget` instructions: `{"state": "running" | "idle" | "done",
/// "wait": ms, "code": exit code, "out": stdout, "err": stderr}`.
#[no_mangle]
pub extern "C" fn binx_run_step(budget: u32) -> *const u8 {
    let json = VM.with(|v| {
        let mut v = v.borrow_mut();
        let Some(vm) = v.as_mut() else {
            return "{\"state\":\"done\",\"wait\":0,\"code\":0,\"out\":\"\",\"err\":\"\"}"
                .to_string();
        };
        let st = vm.run(budget as u64);
        let out = std::mem::take(&mut vm.out);
        let err = std::mem::take(&mut vm.err);
        let (state, wait, code) = match st {
            interp::Status::Running => ("running", 0, 0),
            interp::Status::Idle(ms) => ("idle", ms, 0),
            interp::Status::Done(c) => ("done", 0, c),
        };
        format!(
            "{{\"state\":\"{state}\",\"wait\":{wait},\"code\":{code},\"out\":{},\"err\":{}}}",
            esc(&out),
            esc(&err)
        )
    });
    result(json)
}

/// What can be written at `at` (a UTF-16 position, as the editor counts) in
/// `src`: `{"from": ..., "items": [{"label", "kind", "detail"}]}`, where
/// `from` is where the text being replaced starts: the word being typed,
/// or the text inside quotes (`time.zone("Amer`). The same suggestions as the
/// language server (`binx lsp`) gives editors: the same code makes them.
#[no_mangle]
pub unsafe extern "C" fn binx_complete(p: *const u8, n: usize, at: usize) -> *const u8 {
    let src = input(p, n);
    let mut here = 0;
    let mut units = 0;
    for (i, c) in src.char_indices() {
        if units >= at {
            break;
        }
        units += c.len_utf16();
        here = i + c.len_utf8();
    }
    let done = GOOD.with(|g| {
        let g = g.borrow();
        match g.as_ref() {
            Some((l, old)) => {
                let base =
                    l.sm.files
                        .iter()
                        .find(|f| f.path == FILE)
                        .map_or(0, |f| f.base);
                let v = ide::Loaded {
                    sm: &l.sm,
                    prog: &l.prog,
                    checked: &l.checked,
                    failures: &l.failures,
                };
                ide::complete_text(Some((&v, old.as_str(), base)), &src, here)
            }
            None => ide::complete_text(None, &src, here),
        }
    });
    // What fits there comes first, and says what it writes and where.
    let mut json: Vec<String> = done
        .first
        .iter()
        .map(|f| {
            format!(
                "{{\"label\":{},\"kind\":{},\"detail\":{},\"text\":{},\"at\":{},\"find\":{}}}",
                esc(&f.item.label),
                f.item.kind,
                esc(&f.item.detail),
                esc(&f.text),
                utf16(&src, f.from),
                esc(&f.find)
            )
        })
        .collect();
    json.extend(done.items.iter().map(|i| {
        format!(
            "{{\"label\":{},\"kind\":{},\"detail\":{}}}",
            esc(&i.label),
            i.kind,
            esc(&i.detail)
        )
    }));
    result(format!(
        "{{\"from\":{},\"items\":[{}]}}",
        utf16(&src, done.from),
        json.join(",")
    ))
}

// What the files above use of main.rs. The playground has no folders and no commands, so
// nobody calls them here.
fn is_folder(e: &std::fs::DirEntry) -> bool {
    e.file_type().is_ok_and(|t| t.is_dir())
}

fn mistyped(msg: impl AsRef<str>) -> ! {
    panic!("binx: {}", msg.as_ref())
}

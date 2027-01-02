//! Loading and checking a single-file program from memory (no file system):
//! used by the playground (WebAssembly) and by `binx interp`.

use std::collections::{HashMap, HashSet};

use crate::ast::Program;
use crate::check::{self, Checked, Unused};
use crate::diag::{Diag, SourceMap};
use crate::stdlib::STD;
use crate::{calc, edition, failures, lexer, parser};

pub struct Loaded {
    pub sm: SourceMap,
    pub prog: Program,
    pub checked: Checked,
    /// Unused variables and imports in the root file, in source order.
    pub unused: Vec<Unused>,
    /// What each function can fail with (as `binx check --failures`).
    #[allow(dead_code)]
    pub failures: Vec<failures::FnReport>,
}

/// Loads `src` (shown as `name`) and the standard modules it imports, and
/// type-checks the program. Other imports are an error: a playground program
/// is one file.
// The playground (wasm/src/lib.rs) and the compiler's own tests call it.
#[allow(dead_code)]
pub fn load(name: &str, src: &str) -> Result<Loaded, (SourceMap, Diag)> {
    load_in(name, src, edition::LATEST)
}

/// `load` with the root file read in `ed`ition's rules (`binx interp` on a
/// file of a project in an older edition). Standard modules use the newest.
#[allow(clippy::result_large_err)] // as `load`: one error, once per compile
pub fn load_in(name: &str, src: &str, ed: &str) -> Result<Loaded, (SourceMap, Diag)> {
    let mut sm = SourceMap::default();
    let mut prog = Program {
        types: Vec::new(),
        funcs: Vec::new(),
        consts: Vec::new(),
        imports: HashMap::new(),
        import_spans: HashMap::new(),
        listed_spans: Default::default(),
        quiet: Default::default(),
        aliases: HashMap::new(),
        twins: HashMap::new(),
        templates: Default::default(),
        only_generic: false,
        named: HashMap::new(),
        named_unused: Vec::new(),
        left_out: Vec::new(),
        open_privates: std::collections::HashSet::new(),
        mark_fns: Vec::new(),
        implements: Vec::new(),
        marked: Vec::new(),
        used_by_marks: Default::default(),
        exports: Vec::new(),
    };
    let mut seen: HashSet<String> = HashSet::from([String::new()]);
    let mut queue = vec![(String::new(), name.to_string(), src.to_string(), false)];
    let mut next_id = 0;
    let mut split = Vec::new();
    while let Some((module, shown, text, is_std)) = queue.pop() {
        let base = sm.add(shown, text.clone());
        let toks = match lexer::lex(&text, base) {
            Ok(t) => t,
            Err(d) => return Err((sm, d)),
        };
        let rules = if is_std { edition::LATEST } else { ed };
        let reserved = if edition::reserves(rules) {
            edition::reserved_uses(&toks)
        } else {
            Vec::new()
        };
        if let Some(u) = reserved.first() {
            if let Some(d) = parser::instead(toks, next_id, &module, is_std) {
                return Err((sm, d));
            }
            let d = Diag::new(
                format!("`{}` is a reserved word in edition {rules}", u.word),
                u.span,
            )
            .help(edition::help(u.word, &format!("{}_", u.word)));
            return Err((sm, d));
        }
        let (m, n) = match parser::parse(toks, next_id, &module, is_std) {
            Ok(r) => r,
            Err(d) => return Err((sm, d)),
        };
        next_id = n;
        if let Some(f) = m.funcs.iter().find(|f| f.is_extern && !is_std) {
            if let Err(d) = crate::native::check(f) {
                return Err((sm, d));
            }
            let d = Diag::new(
                format!("there is no C code for `{}`", f.name),
                f.name_span,
            )
            .help("the interpreter and the playground run no C: use `binx run` or `binx build`, with the C in the folder `c` of the project");
            return Err((sm, d));
        }
        split.extend(calc::split(&m, &module));
        let mut imports = Vec::new();
        let mut spans = Vec::new();
        let mut globals: HashMap<String, String> = HashMap::new();
        let mut so_far: Vec<(String, String)> = Vec::new();
        for import in m.imports {
            if let Err(d) = crate::imports::once(&import, &so_far) {
                return Err((sm, d));
            }
            let written = import.written().to_string();
            so_far.push((written.clone(), import.path()));
            let span = import.span;
            if !import.folders.is_empty() {
                let d = Diag::new(format!("module `{}` not found", import.path()), span)
                    .help("a playground program is a single file: it has no folders");
                return Err((sm, d));
            }
            let imp = import.module.clone();
            if import.exported {
                return Err((sm, crate::exports::not_own(&import, &imp)));
            }
            if let Some(other) = globals.get(&imp) {
                return Err((sm, crate::imports::twice(&imp, other, span)));
            }
            globals.insert(imp.clone(), written.clone());
            if imp != written {
                prog.aliases
                    .entry(module.clone())
                    .or_default()
                    .insert(written.clone(), imp.clone());
            }
            if !import.names.is_empty() {
                prog.named.entry(module.clone()).or_default().extend(
                    import
                        .names
                        .iter()
                        .map(|(n, s)| (n.clone(), written.clone(), *s)),
                );
            }
            spans.push((written.clone(), span));
            if seen.insert(imp.clone()) {
                match STD.iter().find(|(n, _)| *n == imp) {
                    Some((_, s)) => {
                        queue.push((imp.clone(), format!("<std>/{imp}.bx"), s.to_string(), true))
                    }
                    None => {
                        let d = Diag::new(format!("module `{imp}` not found"), span).help(format!(
                            "standard modules: {}; a playground program is a single file",
                            STD.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                        ));
                        return Err((sm, d));
                    }
                }
            }
            imports.push(written);
        }
        prog.imports.insert(module.clone(), imports);
        prog.import_spans.insert(module, spans);
        prog.types.extend(m.types);
        prog.funcs.extend(m.funcs);
        prog.consts.extend(m.consts);
        prog.twins.extend(m.twins);
        prog.mark_fns.extend(m.mark_fns);
        prog.implements.extend(m.implements);
        sm.add_spans(&m.spans);
    }
    // As in the compiler: named imports (imports.rs), then constants (consts.rs).
    if let Err(d) = crate::exports::lower(&mut prog) {
        return Err((sm, d));
    }
    if let Err(d) = crate::imports::named(&mut prog, &mut next_id) {
        return Err((sm, d));
    }
    if let Err(d) = crate::marks::lower(&mut prog, &mut next_id) {
        return Err((sm, d));
    }
    crate::enums::declare(&mut prog, &mut next_id);
    if let Err(d) = crate::settings::lower(&mut prog, &mut next_id) {
        return Err((sm, d));
    }
    if let Err(d) = crate::defaults::lower(&mut prog, &mut next_id) {
        return Err((sm, d));
    }
    if let Err(d) = crate::consts::prepare(&mut prog) {
        return Err((sm, d));
    }
    let mut checked = match crate::generics::prepare(&mut prog)
        .and_then(|_| crate::generics::check(&mut prog, &mut next_id))
    {
        Ok(c) => c,
        Err(d) => return Err((sm, d)),
    };
    if let Err(d) = check::literals(&mut prog, &checked, &sm) {
        return Err((sm, d));
    }
    // As in the compiler: `catch` and failures passed up by themselves.
    if let Err(d) = calc::check(&prog, &checked) {
        return Err((sm, d));
    }
    if let Err(d) = crate::owntext::check(&prog, &checked) {
        return Err((sm, d));
    }
    if let Err(d) = crate::routes::check(&prog, &checked) {
        return Err((sm, d));
    }
    if let Err(d) = crate::quotes::check(&prog, &checked, &sm) {
        return Err((sm, d));
    }
    let failure_report = failures::analyze(&prog, &checked, &sm);
    // Closures become functions; failures are rewritten too.
    let rows = crate::rows::lower(&mut prog, &checked, &mut next_id);
    let closures = crate::closures::lower(&mut prog, &checked, &mut next_id);
    let lists = crate::lists::lower(&mut prog, &checked, &mut next_id);
    let texts = crate::enums::lower(&mut prog, &checked, &mut next_id);
    if check::lower_failures(&mut prog, &checked, &mut next_id) | closures | lists | rows | texts {
        let unused = std::mem::take(&mut checked.unused);
        checked = match check::check(&prog, next_id) {
            Ok(c) => c,
            Err(d) => return Err((sm, d)),
        };
        if let Err(d) = check::literals(&mut prog, &checked, &sm) {
            return Err((sm, d));
        }
        checked.unused = unused;
    }
    // As in the compiler: `for rec in b.records(n)` read in place.
    if crate::records::lower(&mut prog, &checked, &mut next_id).is_some() {
        let unused = std::mem::take(&mut checked.unused);
        checked = match check::check(&prog, next_id) {
            Ok(c) => c,
            Err(d) => return Err((sm, d)),
        };
        if let Err(d) = check::literals(&mut prog, &checked, &sm) {
            return Err((sm, d));
        }
        checked.unused = unused;
    }
    let mut unused: Vec<Unused> = std::mem::take(&mut checked.unused)
        .into_iter()
        .chain(split)
        .filter(|u| !STD.iter().any(|(n, _)| *n == u.module))
        .collect();
    unused.sort_by_key(|u| u.diag.span.start);
    Ok(Loaded {
        sm,
        prog,
        checked,
        unused,
        failures: failure_report,
    })
}

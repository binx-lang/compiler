//! `binx`: the BinX compiler.
//!
//!   binx build <file.bx> [-o <output>] [--emit-asm] [--unchecked] [--no-preempt]
//!   binx run   [--unchecked] [--no-preempt] <file.bx> [args...]
//!   binx check <file.bx>

mod ast;
mod check;
mod codegen;
mod diag;
mod lexer;
mod llvm;
mod parser;

use std::collections::{HashMap, HashSet};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

/// The runtime, built into the compiler and linked into every program.
const RUNTIME: &[(&str, &str)] = &[
    ("bx.h", include_str!("../runtime/bx.h")),
    ("runtime.c", include_str!("../runtime/runtime.c")),
    ("sched.c", include_str!("../runtime/sched.c")),
    ("json.c", include_str!("../runtime/json.c")),
    ("http.c", include_str!("../runtime/http.c")),
    ("switch.s", include_str!("../runtime/switch.s")),
];
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() -> ! {
    eprintln!(
        "BinX {VERSION}

usage:
  binx build <file.bx> [-o <output>] [--emit-asm] [options]   compile to a native executable
  binx run   [options] <file.bx> [args...]                    compile and run
  binx check <file.bx>                                        type-check only

options for build and run:
  --unchecked    leave out integer-overflow and list-bounds checks in your
                 code, for C speed. Overflow wraps around and a bad index
                 reads or writes outside the list (memory corruption), so
                 use it only for code you trust. The standard library
                 (http, json, net, time) keeps every check.
  --no-preempt   no time slices: a process runs until it waits (I/O,
                 channel, sleep) or finishes, so loops need no checks.
                 Slightly faster number crunching; a long computation then
                 holds its thread until it's done."
    );
    exit(2);
}

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("binx: {}", msg.as_ref());
    exit(1);
}

/// Standard-library modules, built into the compiler.
const STD: &[(&str, &str)] = &[
    ("net", include_str!("../std/net.bx")),
    ("time", include_str!("../std/time.bx")),
    ("json", include_str!("../std/json.bx")),
    ("http", include_str!("../std/http.bx")),
];

fn report(sm: &diag::SourceMap, d: diag::Diag) -> ! {
    eprint!("{}", sm.render(&d, std::io::stderr().is_terminal()));
    exit(1);
}

/// Source -> assembly: loads the file and everything it imports, checks the
/// whole program and generates code. Prints a diagnostic and exits on error.
/// What `build` and `run` were asked for.
#[derive(Default, Clone, Copy)]
struct Opts {
    unchecked: bool,
    no_preempt: bool,
}

impl Opts {
    /// Takes `--unchecked` / `--no-preempt`; false for anything else.
    fn take(&mut self, a: &str) -> bool {
        match a {
            "--unchecked" => self.unchecked = true,
            "--no-preempt" => self.no_preempt = true,
            _ => return false,
        }
        true
    }
}

/// A compiled program: assembly for BinX's own back end, and LLVM IR for
/// the compute-only functions (src/llvm.rs), if there are any.
struct Compiled {
    asm: String,
    ir: Option<String>,
}

fn compile(path: &Path, opts: Opts) -> Compiled {
    let root = fs::read_to_string(path)
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", path.display())));
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut sm = diag::SourceMap::default();
    let mut prog = ast::Program {
        types: Vec::new(),
        funcs: Vec::new(),
        imports: HashMap::new(),
        import_spans: HashMap::new(),
    };
    let mut seen: HashSet<String> = HashSet::from([String::new()]);
    // (module name, path to show, source, is standard library)
    let mut queue = vec![(String::new(), path.display().to_string(), root, false)];
    let mut next_id = 0;

    while let Some((name, shown, text, is_std)) = queue.pop() {
        let base = sm.add(shown, text.clone());
        let toks = lexer::lex(&text, base).unwrap_or_else(|d| report(&sm, d));
        let (module, n) =
            parser::parse(toks, next_id, &name, is_std).unwrap_or_else(|d| report(&sm, d));
        next_id = n;
        let mut imports = Vec::new();
        let mut spans = Vec::new();
        for (imp, span) in module.imports {
            spans.push((imp.clone(), span));
            if seen.insert(imp.clone()) {
                if let Some((_, src)) = STD.iter().find(|(n, _)| *n == imp) {
                    queue.push((
                        imp.clone(),
                        format!("<std>/{imp}.bx"),
                        src.to_string(),
                        true,
                    ));
                } else {
                    let file = dir.join(format!("{imp}.bx"));
                    match fs::read_to_string(&file) {
                        Ok(src) => {
                            queue.push((imp.clone(), file.display().to_string(), src, false))
                        }
                        Err(_) => report(
                            &sm,
                            diag::Diag::new(format!("module `{imp}` not found"), span).help(
                                format!(
                                    "standard modules: {}; or create `{imp}.bx` next to this file",
                                    STD.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                                ),
                            ),
                        ),
                    }
                }
            }
            imports.push(imp);
        }
        prog.imports.insert(name.clone(), imports);
        prog.import_spans.insert(name, spans);
        prog.types.extend(module.types);
        prog.funcs.extend(module.funcs);
    }

    let checked = check::check(&prog, next_id).unwrap_or_else(|d| report(&sm, d));
    let std_names: Vec<&str> = STD.iter().map(|(n, _)| *n).collect();
    // Warnings about your code (the standard library has none to show).
    let mut warnings: Vec<&diag::Diag> =
        checked.warnings.iter().filter(|(m, _)| !std_names.contains(&m.as_str())).map(|(_, d)| d).collect();
    warnings.sort_by_key(|d| d.span.start);
    for w in warnings {
        eprint!("{}", sm.render(w, std::io::stderr().is_terminal()));
    }
    // BINX_LLVM=0 keeps everything on BinX's own back end (for comparing).
    let use_llvm = env::var("BINX_LLVM").map_or(true, |v| v != "0");
    let compute = if use_llvm { llvm::compute_functions(&prog, &checked, opts.unchecked, &std_names) } else { HashSet::new() };
    let asm = codegen::generate(&prog, &checked, &sm, opts.unchecked, &std_names, &compute, opts.no_preempt);
    let ir = (!compute.is_empty()).then(|| {
        let o = llvm::Options { unchecked: opts.unchecked, preempt: !opts.no_preempt, std_modules: &std_names };
        llvm::generate(&prog, &checked, &sm, &compute, &o)
    });
    Compiled { asm, ir }
}

fn temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = env::temp_dir().join(format!("binx-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap_or_else(|e| fail(format!("cannot create temp dir: {e}")));
    dir
}

/// Assemble and link `asm` with the runtime into the executable `out`.
fn link(prog: &Compiled, out: &Path) {
    let dir = temp_dir();
    let asm_path = dir.join("program.s");
    fs::write(&asm_path, &prog.asm).unwrap_or_else(|e| fail(format!("cannot write assembly: {e}")));
    let mut cmd = Command::new("cc");
    cmd.args(["-O2", "-Wno-override-module", "-Wl,-dead_strip", "-o"])
        .arg(out)
        .arg(&asm_path);
    if let Some(ir) = &prog.ir {
        let p = dir.join("compute.ll");
        fs::write(&p, ir).unwrap_or_else(|e| fail(format!("cannot write LLVM IR: {e}")));
        cmd.arg(&p);
    }
    for (name, text) in RUNTIME {
        let p = dir.join(name);
        fs::write(&p, text).unwrap_or_else(|e| fail(format!("cannot write runtime: {e}")));
        if !name.ends_with(".h") {
            cmd.arg(&p);
        }
    }
    let status = cmd
        .status()
        .unwrap_or_else(|e| fail(format!("cannot run the system linker `cc`: {e}")));
    let _ = fs::remove_dir_all(&dir);
    if !status.success() {
        fail(
            "assembling/linking failed (this is a compiler bug; please report it with the program)",
        );
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    match cmd.as_str() {
        "--version" | "-V" => println!("binx {VERSION}"),
        "check" => {
            let file = args.get(1).unwrap_or_else(|| usage());
            compile(Path::new(file), Opts::default());
            eprintln!("ok: {file}");
        }
        "build" => {
            let mut file = None;
            let mut out = None;
            let mut emit_asm = false;
            let mut opts = Opts::default();
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-o" => out = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
                    "--emit-asm" => emit_asm = true,
                    _ if opts.take(a) => {}
                    _ if file.is_none() => file = Some(PathBuf::from(a)),
                    _ => usage(),
                }
            }
            let file = file.unwrap_or_else(|| usage());
            let out = out.unwrap_or_else(|| PathBuf::from(file.file_stem().unwrap_or_default()));
            let prog = compile(&file, opts);
            if emit_asm {
                let p = out.with_extension("s");
                fs::write(&p, &prog.asm)
                    .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
                if let Some(ir) = &prog.ir {
                    let p = out.with_extension("ll");
                    fs::write(&p, ir).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
                }
            }
            link(&prog, &out);
        }
        "run" => {
            // `binx run [options] <file.bx> [program args...]`: options go
            // before the file; everything after it belongs to the program.
            let mut opts = Opts::default();
            let mut rest = &args[1..];
            while rest.first().is_some_and(|a| opts.take(a)) {
                rest = &rest[1..];
            }
            let file = PathBuf::from(rest.first().unwrap_or_else(|| usage()));
            let prog_args = &rest[1..];
            let prog = compile(&file, opts);
            let dir = temp_dir();
            let exe = dir.join("program");
            link(&prog, &exe);
            let status = Command::new(&exe)
                .args(prog_args)
                .status()
                .unwrap_or_else(|e| fail(format!("cannot run program: {e}")));
            let _ = fs::remove_dir_all(&dir);
            exit(status.code().unwrap_or(1));
        }
        _ => usage(),
    }
}

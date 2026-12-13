//! `binx`: the BinX compiler.
//!
//!   binx build <file.bx> [-o <output>] [--emit-asm]
//!   binx run   <file.bx>
//!   binx check <file.bx>

mod ast;
mod check;
mod codegen;
mod diag;
mod lexer;
mod parser;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

const RUNTIME_C: &str = include_str!("../runtime/runtime.c");
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() -> ! {
    eprintln!(
        "BinX {VERSION}

usage:
  binx build <file.bx> [-o <output>] [--emit-asm]   compile to a native executable
  binx run   <file.bx>                              compile and run
  binx check <file.bx>                              type-check only"
    );
    exit(2);
}

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("binx: {}", msg.as_ref());
    exit(1);
}

/// Source -> assembly. Prints a diagnostic and exits on any error.
fn compile(path: &Path) -> String {
    let src = fs::read_to_string(path).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", path.display())));
    let shown = path.display().to_string();
    let report = |d: diag::Diag| -> ! {
        eprint!("{}", diag::render(&d, &shown, &src, std::io::stderr().is_terminal()));
        exit(1);
    };
    let toks = lexer::lex(&src).unwrap_or_else(|d| report(d));
    let (prog, nexprs) = parser::parse(toks).unwrap_or_else(|d| report(d));
    let checked = check::check(&prog, nexprs).unwrap_or_else(|d| report(d));
    codegen::generate(&prog, &checked, &src)
}

fn temp_dir() -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = env::temp_dir().join(format!("binx-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap_or_else(|e| fail(format!("cannot create temp dir: {e}")));
    dir
}

/// Assemble and link `asm` with the runtime into the executable `out`.
fn link(asm: &str, out: &Path) {
    let dir = temp_dir();
    let asm_path = dir.join("program.s");
    let rt_path = dir.join("runtime.c");
    fs::write(&asm_path, asm).unwrap_or_else(|e| fail(format!("cannot write assembly: {e}")));
    fs::write(&rt_path, RUNTIME_C).unwrap_or_else(|e| fail(format!("cannot write runtime: {e}")));
    let status = Command::new("cc")
        .args(["-O2", "-Wl,-dead_strip", "-o"])
        .arg(out)
        .arg(&asm_path)
        .arg(&rt_path)
        .status()
        .unwrap_or_else(|e| fail(format!("cannot run the system linker `cc`: {e}")));
    let _ = fs::remove_dir_all(&dir);
    if !status.success() {
        fail("assembling/linking failed (this is a compiler bug; please report it with the program)");
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    match cmd.as_str() {
        "--version" | "-V" => println!("binx {VERSION}"),
        "check" => {
            let file = args.get(1).unwrap_or_else(|| usage());
            compile(Path::new(file));
            eprintln!("ok: {file}");
        }
        "build" => {
            let mut file = None;
            let mut out = None;
            let mut emit_asm = false;
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-o" => out = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
                    "--emit-asm" => emit_asm = true,
                    _ if file.is_none() => file = Some(PathBuf::from(a)),
                    _ => usage(),
                }
            }
            let file = file.unwrap_or_else(|| usage());
            let out = out.unwrap_or_else(|| PathBuf::from(file.file_stem().unwrap_or_default()));
            let asm = compile(&file);
            if emit_asm {
                let p = out.with_extension("s");
                fs::write(&p, &asm).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
            }
            link(&asm, &out);
        }
        "run" => {
            let file = PathBuf::from(args.get(1).unwrap_or_else(|| usage()));
            let asm = compile(&file);
            let dir = temp_dir();
            let exe = dir.join("program");
            link(&asm, &exe);
            let status = Command::new(&exe)
                .args(&args[2..])
                .status()
                .unwrap_or_else(|e| fail(format!("cannot run program: {e}")));
            let _ = fs::remove_dir_all(&dir);
            exit(status.code().unwrap_or(1));
        }
        _ => usage(),
    }
}

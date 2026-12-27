//! C code that comes with a package (docs/c-libraries.md).
//!
//! A package declares a C function in its `.bx` file and keeps the C itself
//! in its folder `c/`:
//!
//! ```binx
//! extern fn shrink_jpeg(photo: Bytes, width: Int) -> Bytes?
//! ```
//!
//! Only plain values cross over: `Int`, `Float`, `Bool`, `String`, `Bytes`
//! and their optionals. Between the two sides stands a C function BinX
//! writes for each `extern fn` (`glue`), which checks and copies them, so the
//! package's C never sees a BinX value.
//!
//! BinX also writes `binx.h`, with the exact shape each function must have:
//! C that disagrees with its `extern fn` doesn't compile.

use std::path::{Path, PathBuf};

use crate::ast::{Func, TypeExpr};
use crate::diag::Diag;

/// The folder a package's C is in.
pub const FOLDER: &str = "c";

/// One package's C (or your own project's).
pub struct Library {
    /// The package's name; None for your own code.
    pub owner: Option<String>,
    /// The folder its `c/` is in.
    pub dir: PathBuf,
    pub settings: Settings,
    pub funcs: Vec<Func>,
}

/// binx.json's `"c"`: how the C in `c/` is built and called.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Settings {
    /// `"defines": ["WIDTH=8"]`: names the C code is compiled with.
    pub defines: Vec<String>,
    /// `"libraries": ["z"]`: libraries of the system it uses.
    pub libraries: Vec<String>,
    /// `"parallel": true`: its functions may run on several cores at once.
    /// Otherwise one at a time: much C keeps things in shared variables.
    pub parallel: bool,
    /// `"packages": "forbidden"`: no package may bring C.
    pub forbidden: bool,
}

impl Library {
    /// Whose it is, for messages.
    pub fn shown(&self) -> String {
        match &self.owner {
            Some(p) => format!("the package {p}"),
            None => "your project".to_string(),
        }
    }
}

/// What a value is on both sides.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int,
    Float,
    Bool,
    String,
    Bytes,
}

fn kind(t: &TypeExpr) -> Option<(Kind, bool)> {
    match t {
        TypeExpr::Opt(inner, _) => match kind(inner)? {
            (k, false) => Some((k, true)),
            _ => None,
        },
        TypeExpr::Named(n, _) => Some((
            match n.as_str() {
                "Int" => Kind::Int,
                "Float" => Kind::Float,
                "Bool" => Kind::Bool,
                "String" => Kind::String,
                "Bytes" => Kind::Bytes,
                _ => return None,
            },
            false,
        )),
        _ => None,
    }
}

/// Words C keeps for itself, so no C function can have them as its name.
const C_WORDS: &[&str] = &[
    "auto", "case", "char", "const", "default", "do", "double", "extern", "float", "goto",
    "inline", "int", "long", "main", "register", "restrict", "short", "signed", "sizeof",
    "static", "struct", "switch", "typedef", "union", "unsigned", "void", "volatile", "bool",
    "asm", "typeof", "true", "false",
];

/// Can this `extern fn` be a C function?
pub fn check(f: &Func) -> Result<(), Diag> {
    const PLAIN: &str = "only plain values cross over to C: Int, Float, Bool, String, Bytes, and each of them with a `?`";
    for p in &f.params {
        if kind(&p.ty).is_none() {
            return Err(Diag::new(
                format!("C code can't take a `{}`", p.ty.written()),
                p.span,
            )
            .help(PLAIN));
        }
    }
    if let Some(t) = &f.ret {
        if kind(t).is_none() {
            return Err(
                Diag::new(format!("C code can't give a `{}`", t.written()), f.name_span)
                    .help(PLAIN),
            );
        }
    }
    if C_WORDS.contains(&f.name.as_str()) || f.name.starts_with("binx_") {
        return Err(Diag::new(
            format!("a C function can't be called `{}`", f.name),
            f.name_span,
        )
        .help("C, or BinX's own header, uses that name: choose another, in both places"));
    }
    Ok(())
}

/// The name of the glue function of `extern fn name` in `module`, as the
/// assembly has it. (`_bxc_` starts no other name.)
pub fn symbol(module: &str, name: &str) -> String {
    format!(
        "_bxc_{}",
        crate::check::qualify(module, name).replace('.', "__")
    )
}

/// `_name` in macOS's object files is `name` in Linux's.
fn label(symbol: &str) -> &str {
    if crate::target::linux() {
        symbol.trim_start_matches('_')
    } else {
        symbol
    }
}

/// The C shape of `f`: `int64_t add(int64_t, int64_t)`.
fn prototype(f: &Func) -> String {
    let mut params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let (k, opt) = kind(&p.ty).expect("checked");
            let t = match k {
                Kind::Int => "int64_t",
                Kind::Float => "double",
                Kind::Bool => "bool",
                Kind::String => "binx_text",
                Kind::Bytes => "binx_bytes",
            };
            match k {
                Kind::Int | Kind::Float | Kind::Bool if opt => format!("const {t} *"),
                _ => t.to_string(),
            }
        })
        .collect();
    let ret = match f.ret.as_ref().map(|t| kind(t).expect("checked")) {
        None => "void",
        Some((Kind::String | Kind::Bytes, _)) => "binx_result",
        // The value goes through a pointer, and the answer is whether
        // there is one.
        Some((k, true)) => {
            params.push(format!("{} *", number(k)));
            "bool"
        }
        Some((k, false)) => number(k),
    };
    if params.is_empty() {
        params.push("void".into());
    }
    format!("{ret} {}({})", f.name, params.join(", "))
}

fn number(k: Kind) -> &'static str {
    match k {
        Kind::Float => "double",
        Kind::Bool => "bool",
        _ => "int64_t",
    }
}

/// `binx.h`, which the package's C includes: the values that cross over,
/// and the shape of each function the package declares.
pub fn header(lib: &Library) -> String {
    let mut out = String::from(include_str!("../runtime/binx.h"));
    out.push_str("\n// The functions this package declares with `extern fn`.\n");
    for f in &lib.funcs {
        // A name of its own in the program, so two packages can both have
        // a function called `open`.
        let own = symbol(&f.module, &f.name).replace("_bxc_", "_bxu_");
        out.push_str(&format!(
            "{} __asm__(\"{}\");\n",
            prototype(f),
            label(&own)
        ));
    }
    out
}

/// The C between the two sides: for each `extern fn`, the function BinX code
/// really calls.
pub fn glue(lib: &Library) -> String {
    let mut out = String::from("#include \"bx.h\"\n#include \"binx.h\"\n#include \"native_glue.h\"\n\n");
    if !lib.settings.parallel {
        out.push_str("static bx_lock_t one_at_a_time = BX_LOCK_INIT;\n\n");
    }
    for (i, f) in lib.funcs.iter().enumerate() {
        one(&mut out, lib, i, f);
    }
    out
}

fn one(out: &mut String, lib: &Library, i: usize, f: &Func) {
    let ret = f.ret.as_ref().map(|t| kind(t).expect("checked"));
    let boxed = |(k, opt): (Kind, bool)| opt || matches!(k, Kind::String | Kind::Bytes);
    let gives = match ret {
        None => "void",
        Some(r) if boxed(r) => "void *",
        Some(_) => "int64_t",
    };
    let params: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(n, p)| {
            if boxed(kind(&p.ty).expect("checked")) {
                format!("void *a{n}")
            } else {
                format!("int64_t a{n}")
            }
        })
        .collect();
    let params = if params.is_empty() {
        "void".to_string()
    } else {
        params.join(", ")
    };
    let sym = symbol(&f.module, &f.name);
    out.push_str(&format!(
        "{gives} glue_{i}({params}) __asm__(\"{}\");\n{gives} glue_{i}({params}) {{\n",
        label(&sym)
    ));

    // The arguments, as C has them.
    let mut args = Vec::new();
    let mut after = String::new();
    for (n, p) in f.params.iter().enumerate() {
        let (k, opt) = kind(&p.ty).expect("checked");
        match (k, opt) {
            (Kind::Int, false) => args.push(format!("a{n}")),
            (Kind::Bool, false) => args.push(format!("a{n} != 0")),
            (Kind::Float, false) => args.push(format!("bx_as_double(a{n})")),
            (Kind::String, _) => {
                out.push_str(&format!(
                    "    char s{n}[BX_SMALL_TEXT];\n    binx_text t{n} = bx_text_in(a{n}, s{n});\n"
                ));
                args.push(format!("t{n}"));
                after.push_str(&format!("    bx_text_done(t{n}, s{n});\n"));
            }
            (Kind::Bytes, _) => {
                out.push_str(&format!("    binx_bytes t{n} = bx_bytes_in(a{n});\n"));
                args.push(format!("t{n}"));
                after.push_str(&format!("    bx_bytes_done(t{n});\n"));
            }
            (_, true) => {
                let read = match k {
                    Kind::Float => format!("bx_as_double(((BxBox *)a{n})->v)"),
                    Kind::Bool => format!("((BxBox *)a{n})->v != 0"),
                    _ => format!("((BxBox *)a{n})->v"),
                };
                let c = number(k);
                out.push_str(&format!("    {c} v{n} = a{n} ? {read} : 0;\n"));
                args.push(format!("a{n} ? &v{n} : NULL"));
            }
        }
    }

    // The call. A crash inside it says whose it was (runtime/sched.c).
    let who = match &lib.owner {
        Some(p) => format!("the package {p} ({})", f.name),
        None => format!("this program's own C ({})", f.name),
    };
    if !lib.settings.parallel {
        out.push_str("    bx_lock(&one_at_a_time);\n");
    }
    out.push_str(&format!("    bx_in_c = \"{who}\";\n"));
    if let Some((k, true)) = ret.filter(|r| !matches!(r.0, Kind::String | Kind::Bytes)) {
        out.push_str(&format!("    {} there = 0;\n", number(k)));
        args.push("&there".into());
    }
    let call = format!("{}({})", f.name, args.join(", "));
    match ret {
        None => out.push_str(&format!("    {call};\n")),
        Some((Kind::String | Kind::Bytes, _)) => {
            out.push_str(&format!("    binx_result r = {call};\n"))
        }
        Some((_, true)) => out.push_str(&format!("    bool r = {call};\n")),
        Some((k, false)) => out.push_str(&format!("    {} r = {call};\n", number(k))),
    }
    out.push_str("    bx_in_c = NULL;\n");
    if !lib.settings.parallel {
        out.push_str("    bx_unlock(&one_at_a_time);\n");
    }
    out.push_str(&after);

    // What it gave, as BinX has it.
    let shown = crate::check::qualify(&f.module, &f.name).replace('$', ".");
    match ret {
        None => {}
        Some((Kind::String, opt)) => out.push_str(&format!(
            "    return bx_text_out(r, {}, \"{shown}\");\n",
            i32::from(opt)
        )),
        Some((Kind::Bytes, opt)) => out.push_str(&format!(
            "    return bx_bytes_out(r, {}, \"{shown}\");\n",
            i32::from(opt)
        )),
        Some((k, opt)) => {
            let from = if opt { "there" } else { "r" };
            let v = match k {
                Kind::Float => format!("bx_from_double({from})"),
                Kind::Bool => format!("{from} ? 1 : 0"),
                _ => from.to_string(),
            };
            out.push_str(&if opt {
                format!("    return r ? bx_box({v}) : NULL;\n")
            } else {
                format!("    return {v};\n")
            });
        }
    }
    out.push_str("}\n\n");
}

/// Every file in the package's `c/`, by its path in the package (`c/a/b.h`),
/// in order: what is compiled, and what binx.lock's checksum covers.
pub fn files(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut found = Vec::new();
    let mut todo = vec![(FOLDER.to_string(), dir.join(FOLDER))];
    while let Some((name, at)) = todo.pop() {
        if at.is_symlink() {
            return Err(format!(
                "{} is a symbolic link: C code must be in the package itself",
                at.display()
            ));
        }
        if at.is_dir() {
            let inside = std::fs::read_dir(&at)
                .map_err(|e| format!("cannot read {}: {e}", at.display()))?;
            for e in inside {
                let e = e.map_err(|e| format!("cannot read {}: {e}", at.display()))?;
                let file = e.file_name().to_string_lossy().into_owned();
                if !file.starts_with('.') {
                    todo.push((format!("{name}/{file}"), e.path()));
                }
            }
        } else if at.is_file() {
            found.push((name, at));
        }
    }
    found.sort();
    Ok(found)
}

/// Reads binx.json's `"c"`.
pub fn settings(v: &crate::jsonv::J, file: &Path) -> Result<Settings, String> {
    use crate::jsonv::J;
    let bad = |why: &str| format!("{}: \"c\" {why}", file.display());
    let mut s = Settings::default();
    let kv = match v {
        J::Str(w) if w == "forbidden" => {
            s.forbidden = true;
            return Ok(s);
        }
        J::Obj(kv) => kv,
        _ => return Err(bad("is \"forbidden\" (no package may bring C code), or an object like {\"libraries\": [\"z\"]}")),
    };
    // Names only: anything else could be a compiler option, and some of
    // those run programs.
    let names = |k: &str, v: &J, also: &str| -> Result<Vec<String>, String> {
        let want = || {
            bad(&format!(
                "needs a list of names in \"{k}\", made of letters, digits and _{}",
                if k == "defines" { ", each with a value if it has one, like \"WIDTH=8\"" } else { "" }
            ))
        };
        let J::Arr(xs) = v else { return Err(want()) };
        xs.iter()
            .map(|x| {
                x.str()
                    .filter(|s| {
                        s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                            && s.chars().all(|c| {
                                c.is_ascii_alphanumeric() || c == '_' || also.contains(c)
                            })
                    })
                    .map(str::to_string)
                    .ok_or_else(want)
            })
            .collect()
    };
    for (k, v) in kv {
        match (k.as_str(), v) {
            ("defines", v) => s.defines = names(k, v, "=.-")?,
            ("libraries", v) => s.libraries = names(k, v, ".-+")?,
            ("parallel", J::Bool(b)) => s.parallel = *b,
            ("parallel", _) => return Err(bad("\"parallel\" is true (its functions may run on several cores at once) or false")),
            ("packages", J::Str(w)) if w == "forbidden" => s.forbidden = true,
            ("packages", J::Str(w)) if w == "allowed" => s.forbidden = false,
            ("packages", _) => return Err(bad("\"packages\" is \"allowed\" (those \"permissions\" lists) or \"forbidden\"")),
            _ => return Err(bad(&format!("doesn't know \"{k}\" (it has \"defines\", \"libraries\", \"parallel\" and \"packages\")"))),
        }
    }
    Ok(s)
}

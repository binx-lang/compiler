//! Every `extern fn` of the standard library (std/*.bx) and its C
//! definition (runtime/*.c) agree on numbers, in and out: `Bool`, `Int` and `Float`
//! come back as `int64_t` (a Float as its 64 bits, the way BinX passes it),
//! and nothing comes back from a function without a result. A C `bool` sets only the lowest byte of the
//! result register on x86-64, so a `Bool` declared that way could read as
//! true when it's false: this happened to crypto.ed25519_verify.

use std::fs;
use std::path::Path;

#[test]
fn results_match_the_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut c = String::new();
    for e in fs::read_dir(root.join("runtime")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|x| x.to_str()) == Some("c") {
            c.push_str(&fs::read_to_string(&p).unwrap());
            c.push('\n');
        }
    }

    let mut checked = 0;
    let mut wrong = Vec::new();
    for e in fs::read_dir(root.join("std")).unwrap() {
        let p = e.unwrap().path();
        let src = fs::read_to_string(&p).unwrap();
        for line in src.lines() {
            let Some(rest) = line.trim().strip_prefix("extern fn ") else {
                continue;
            };
            let name = &rest[..rest.find('(').unwrap()];
            let ret = rest
                .rsplit_once(") -> ")
                .map(|(_, r)| r.trim())
                .unwrap_or("");
            let want: &[&str] = match ret {
                "Bool" | "Int" | "Float" => &["int64_t"],
                "" => &["void"],
                _ => continue, // references: any pointer
            };
            // The definition: a line starting with its type, then the name.
            let def = c.lines().find(|l| {
                !l.starts_with(' ')
                    && !l.starts_with("//")
                    && l.contains(&format!(" {name}("))
                    && !l.trim_end().ends_with(';')
            });
            let Some(def) = def else {
                continue; // defined in assembly or another way
            };
            checked += 1;

            // Parameters: a Float or Int goes as int64_t (a Bool as any
            // integer); `double` would read another register.
            let bx_params: Vec<&str> = rest[rest.find('(').unwrap() + 1..rest.find(')').unwrap()]
                .split(',')
                .map(|x| x.rsplit(':').next().unwrap().trim())
                .filter(|x| !x.is_empty())
                .collect();
            let c_params: Vec<&str> = def
                [def.find('(').unwrap() + 1..def.find(')').unwrap_or(def.len())]
                .split(',')
                .map(|x| x.trim())
                .collect();
            for (i, t) in bx_params.iter().enumerate() {
                let Some(cp) = c_params.get(i) else { continue };
                if (*t == "Float" || *t == "Int") && !cp.starts_with("int64_t") {
                    wrong.push(format!(
                        "{}: {name}'s parameter {} is {t}, but C takes `{cp}`",
                        p.file_name().unwrap().to_string_lossy(),
                        i + 1
                    ));
                }
            }
            let ty = def.split_whitespace().next().unwrap_or("");
            if !want.contains(&ty) {
                wrong.push(format!(
                    "{}: {name} returns {ret}, but its C definition is `{}`",
                    p.file_name().unwrap().to_string_lossy(),
                    def.trim()
                ));
            }
        }
    }
    assert!(checked > 50, "only {checked} externs found");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// No `extern fn` of the standard library takes more than six parameters. On
/// x86-64 a C function gets six arguments in registers, and BinX's calls into
/// C pass no others (src/x86.rs keeps ARM's x6 and x7 in the worker, where C
/// never looks): a seventh crashed crypto.argon2id on Linux x86-64.
#[test]
fn externs_take_at_most_six_parameters() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut wrong = Vec::new();
    for e in fs::read_dir(root.join("std")).unwrap() {
        let p = e.unwrap().path();
        for line in fs::read_to_string(&p).unwrap().lines() {
            let Some(rest) = line.trim().strip_prefix("extern fn ") else {
                continue;
            };
            let params = &rest[rest.find('(').unwrap() + 1..rest.rfind(')').unwrap()];
            let n = params.split(',').filter(|x| !x.trim().is_empty()).count();
            if n > 6 {
                wrong.push(format!(
                    "{}: {} has {n} parameters",
                    p.display(),
                    &rest[..rest.find('(').unwrap()]
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "pack values so each extern takes at most 6:\n{}",
        wrong.join("\n")
    );
}

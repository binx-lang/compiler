//! `binx new [template] <name>`: a new project, ready to run and test, like
//! `cargo new`, `laravel new` or `npm create`. Without a template, it asks
//! which kind (in a terminal).

use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use crate::pkg;

struct Template {
    name: &'static str,
    what: &'static str,
    /// (path in the project, contents); `{{name}}` becomes the project's name,
    /// and `lib` in a path becomes it too.
    files: &'static [(&'static str, &'static str)],
    /// What to type first, shown after creating it.
    next: &'static [&'static str],
    /// binx.json's starting tasks (`binx task dev`); `{{name}}` as above.
    tasks: &'static [(&'static str, &'static str)],
    /// binx.json's "sandbox": the project starts with only what the template
    /// needs. None for a package: its users' projects decide.
    network: Option<bool>,
}

const TEMPLATES: &[Template] = &[
    Template {
        name: "none",
        what: "just a program that prints a line: start from nothing",
        files: &[
            ("main.bx", include_str!("../templates/none/main.bx")),
            ("README.md", include_str!("../templates/none/README.md")),
        ],
        next: &["binx run main.bx"],
        tasks: &[("dev", "binx run --watch main.bx")],
        network: Some(false),
    },
    Template {
        name: "web",
        what: "a web server with routes, JSON and tests",
        files: &[
            ("main.bx", include_str!("../templates/web/main.bx")),
            ("routes.bx", include_str!("../templates/web/routes.bx")),
            (
                "routes_test.bx",
                include_str!("../templates/web/routes_test.bx"),
            ),
            ("README.md", include_str!("../templates/web/README.md")),
        ],
        next: &["binx run --watch main.bx", "binx test"],
        tasks: &[
            ("dev", "binx run --watch main.bx"),
            ("test", "binx test"),
            ("build", "binx build main.bx -o build/{{name}}"),
        ],
        network: Some(true),
    },
    Template {
        name: "cli",
        what: "a command-line tool that reads its arguments, with tests",
        files: &[
            ("main.bx", include_str!("../templates/cli/main.bx")),
            ("greet.bx", include_str!("../templates/cli/greet.bx")),
            (
                "greet_test.bx",
                include_str!("../templates/cli/greet_test.bx"),
            ),
            ("README.md", include_str!("../templates/cli/README.md")),
        ],
        next: &["binx run main.bx Montreal", "binx test"],
        tasks: &[
            ("test", "binx test"),
            ("build", "binx build main.bx -o build/{{name}}"),
        ],
        network: Some(false),
    },
    Template {
        name: "lib",
        what: "a package for other projects to `binx add`, with tests",
        files: &[
            ("lib.bx", include_str!("../templates/lib/lib.bx")),
            ("lib_test.bx", include_str!("../templates/lib/lib_test.bx")),
            ("README.md", include_str!("../templates/lib/README.md")),
        ],
        next: &["binx test"],
        tasks: &[("test", "binx test")],
        network: None,
    },
];

fn list() -> String {
    let mut s = String::from("templates:\n");
    for t in TEMPLATES {
        s.push_str(&format!("  {:<5} {}\n", t.name, t.what));
    }
    s.push_str("like: binx new web shop, or binx new shop to choose");
    s
}

fn is_template(t: &str) -> bool {
    TEMPLATES.iter().any(|x| x.name == t)
}

/// Asks a question on the terminal; `None` when there's no terminal or the
/// input ended.
fn ask(question: &str) -> Option<String> {
    if !std::io::stdin().is_terminal() {
        return None;
    }
    print!("{question}");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

/// An answer to "which kind": a number, a name, or nothing (the first).
fn pick(answer: &str) -> Option<&'static str> {
    let a = answer.trim().to_lowercase();
    if a.is_empty() {
        return Some(TEMPLATES[0].name);
    }
    a.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| TEMPLATES.get(i))
        .or_else(|| TEMPLATES.iter().find(|t| t.name == a))
        .map(|t| t.name)
}

/// Which kind of project, chosen by number or name (Enter: the first).
fn choose() -> Result<&'static str, String> {
    println!("Which kind of project?");
    for (i, t) in TEMPLATES.iter().enumerate() {
        println!("  {}) {:<5} {}", i + 1, t.name, t.what);
    }
    loop {
        let Some(a) = ask(&format!("Choose 1-{} [1]: ", TEMPLATES.len())) else {
            return Err("no template chosen".into());
        };
        if let Some(t) = pick(&a) {
            return Ok(t);
        }
        println!(
            "  type a number from 1 to {}, or a name like web",
            TEMPLATES.len()
        );
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let tty = std::io::stdin().is_terminal();
    if let Some(a) = args.iter().find(|a| a.starts_with('-') && *a != "--list") {
        crate::mistyped(format!(
            "`binx new` has no option `{a}`: binx new web shop\n{}",
            list()
        ));
    }
    match args {
        [a] if a == "--list" || a == "list" => {
            println!("{}", list());
            Ok(())
        }
        [t, name] if is_template(t) => create(t, name, Path::new(name)),
        [t, _] => crate::mistyped(format!("there's no template `{t}`\n{}", list())),
        // `binx new web`: the template, without a name.
        [t] if is_template(t) => {
            let Some(name) = ask("Project name: ").filter(|n| !n.is_empty()) else {
                return Err(format!(
                    "`binx new {t}` needs a name for the project: binx new {t} shop"
                ));
            };
            create(t, &name, Path::new(&name))
        }
        // `binx new shop`: ask which kind.
        [name] if tty => {
            let t = choose()?;
            create(t, name, Path::new(name))
        }
        [name] => Err(format!(
            "`binx new {name}` asks which kind of project in a terminal; here, name it: binx new web {name}\n{}",
            list()
        )),
        [] if tty => {
            let Some(name) = ask("Project name: ").filter(|n| !n.is_empty()) else {
                return Err("no name given".into());
            };
            let t = choose()?;
            create(t, &name, Path::new(&name))
        }
        [] => crate::mistyped(format!(
            "`binx new` needs a template and a name\n{}",
            list()
        )),
        _ => crate::mistyped(format!(
            "`binx new` takes a template and a name, like: binx new web shop\n{}",
            list()
        )),
    }
}

fn create(template: &str, name: &str, dir: &Path) -> Result<(), String> {
    let Some(t) = TEMPLATES.iter().find(|x| x.name == template) else {
        return Err(format!("there's no template `{template}`\n{}", list()));
    };
    // The folder can have any name; the package's must be a BinX name.
    let pkg_name = name.to_lowercase().replace('-', "_");
    if !pkg::is_ident(&pkg_name) {
        return Err(format!(
            "`{name}` can't be a project name: use lowercase letters, digits, _ or -, starting with a letter (like `shop` or `tax-report`)"
        ));
    }
    // A library is a module that others import by its name.
    let taken = crate::stdlib::STD.iter().any(|(n, _)| *n == pkg_name);
    let word = crate::edition::reserved(&pkg_name).is_some()
        || matches!(crate::lexer::lex(&pkg_name, 0), Ok(t) if !matches!(t[0].tok, crate::lexer::Tok::Ident(_)));
    if template == "lib" && (taken || word) {
        return Err(format!(
            "a library can't be called `{pkg_name}`: {}. Pick another name, like `my_{pkg_name}`",
            if taken {
                "the standard library has a module with that name"
            } else {
                "it's a word of the language"
            }
        ));
    }
    if dir.exists() {
        return Err(format!(
            "`{name}` already exists here: pick another name, or run `binx init` inside it"
        ));
    }
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {name}: {e}"))?;
    let write = |rel: &str, text: &str| -> Result<(), String> {
        fs::write(dir.join(rel), text).map_err(|e| format!("cannot write {name}/{rel}: {e}"))
    };
    let mut manifest = crate::jsonv::parse(&pkg::new_manifest(&pkg_name))
        .map_err(|e| format!("binx.json: {e}"))?;
    let tasks = t
        .tasks
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                crate::jsonv::J::Str(v.replace("{{name}}", &pkg_name)),
            )
        })
        .collect();
    manifest.set("tasks", crate::jsonv::J::Obj(tasks));
    if let Some(network) = t.network {
        use crate::jsonv::J;
        // "warn": on a system that can't enforce it, a first program still
        // runs, and says so.
        let sandbox = vec![
            ("network".to_string(), J::Bool(network)),
            ("read".to_string(), J::Arr(Vec::new())),
            ("write".to_string(), J::Arr(Vec::new())),
            ("unsupported".to_string(), J::Str("warn".into())),
        ];
        manifest.set("sandbox", J::Obj(sandbox));
    }
    write(pkg::MANIFEST, &manifest.pretty())?;
    for (path, text) in t.files {
        let path = match path.strip_prefix("lib") {
            Some(rest) if template == "lib" => format!("{pkg_name}{rest}"),
            _ => path.to_string(),
        };
        write(&path, &text.replace("{{name}}", &pkg_name))?;
    }
    // The built program isn't for Git (a library builds none).
    if template != "lib" {
        write(".gitignore", &format!("/{pkg_name}\n"))?;
    }
    println!("created {name}/: {}", t.what);
    println!("next:\n  cd {name}");
    for n in t.next {
        println!("  {n}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_to_which_kind() {
        assert_eq!(pick(""), Some("none"));
        assert_eq!(pick("2"), Some("web"));
        assert_eq!(pick(" CLI "), Some("cli"));
        assert_eq!(pick("lib"), Some("lib"));
        assert_eq!(pick("0"), None);
        assert_eq!(pick("9"), None);
        assert_eq!(pick("rust"), None);
    }

    #[test]
    fn every_template_names_its_files_once() {
        for t in TEMPLATES {
            let mut seen = std::collections::HashSet::new();
            for (p, text) in t.files {
                assert!(seen.insert(p), "{} lists {p} twice", t.name);
                assert!(!text.is_empty(), "{}/{p} is empty", t.name);
            }
        }
    }
}

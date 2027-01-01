//! `binx skills install`: the BinX skills for AI coding assistants, so
//! they write BinX the way the compiler accepts it. A skill is a folder with
//! a SKILL.md (the Agent Skills format that Claude Code and other assistants
//! read); the `binx` skill also gets the docs, in `references/`.

use std::path::PathBuf;

use crate::{fail, mcp};

/// (name, SKILL.md), as written in skills/ of the compiler's repository.
pub const SKILLS: &[(&str, &str)] = &[
    ("binx", include_str!("../skills/binx/SKILL.md")),
    (
        "binx-tuning",
        include_str!("../skills/binx-tuning/SKILL.md"),
    ),
    (
        "binx-from-php",
        include_str!("../skills/binx-from-php/SKILL.md"),
    ),
];

pub fn command(args: &[String]) {
    let mut it = args.iter();
    match it.next().map(String::as_str) {
        Some("install") => {}
        Some("list") => {
            for (name, text) in SKILLS {
                println!("{name}: {}", description(text));
            }
            return;
        }
        _ => crate::mistyped(
            "use `binx skills install` (for your user: ~/.claude/skills), `binx skills install --project` (this folder's .claude/skills), `binx skills install --dir <folder>`, or `binx skills list`",
        ),
    }
    let mut dir: Option<PathBuf> = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--project" => dir = Some(PathBuf::from(".claude").join("skills")),
            "--dir" => match it.next() {
                Some(d) => dir = Some(PathBuf::from(d)),
                None => fail(
                    "`--dir` needs a folder: `binx skills install --dir ~/.config/agent/skills`",
                ),
            },
            other => fail(format!(
                "`binx skills install` doesn't know `{other}`: use --project or --dir <folder>"
            )),
        }
    }
    let dir = dir.unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .unwrap_or_else(|| fail("HOME isn't set: give a folder with --dir"));
        PathBuf::from(home).join(".claude").join("skills")
    });
    for (name, text) in SKILLS {
        let d = dir.join(name);
        write(&d.join("SKILL.md"), text);
        if *name == "binx" {
            for (topic, _, doc) in mcp::DOCS {
                write(&d.join("references").join(format!("{topic}.md")), doc);
            }
        }
        println!("installed {}", d.display());
    }
    println!();
    println!("To let the assistant also check, run and test the code it writes, add the BinX MCP server.");
    println!("In Claude Code: claude mcp add binx -- binx mcp");
}

fn write(path: &std::path::Path, text: &str) {
    if let Some(p) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(p) {
            fail(format!("can't create {}: {e}", p.display()));
        }
    }
    if let Err(e) = std::fs::write(path, text) {
        fail(format!("can't write {}: {e}", path.display()));
    }
}

/// The `description:` line of a SKILL.md.
fn description(text: &str) -> &str {
    text.lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap_or("")
}

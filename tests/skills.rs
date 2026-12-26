//! The skills for AI assistants (skills/*/SKILL.md): every BinX example in
//! them runs, so they can't teach what the compiler doesn't accept, and
//! `binx skills install` writes them with the docs they point to.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-skills-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const SKILLS: &[&str] = &["binx", "binx-tuning", "binx-from-php"];

/// The ```binx blocks of a markdown text.
fn examples(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        match (&mut cur, line) {
            (None, "```binx") => cur = Some(String::new()),
            (Some(_), "```") => out.push(cur.take().unwrap()),
            (Some(c), l) => {
                c.push_str(l);
                c.push('\n');
            }
            _ => {}
        }
    }
    out
}

#[test]
fn every_example_in_the_skills_runs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills");
    let mut count = 0;
    for skill in SKILLS {
        let text = fs::read_to_string(root.join(skill).join("SKILL.md")).unwrap();
        assert!(
            text.starts_with(&format!("---\nname: {skill}\ndescription: ")),
            "{skill}: front matter"
        );
        for (i, code) in examples(&text).iter().enumerate() {
            count += 1;
            let dir = temp(&format!("{skill}-{i}"));
            let (ok, out) = if code.contains("fn test_") {
                fs::write(dir.join("example_test.bx"), code).unwrap();
                binx(&dir, &["test", "example_test.bx"])
            } else if code.contains("http.serve") || code.contains(".serve(") {
                // A server never ends: it must compile.
                fs::write(dir.join("main.bx"), code).unwrap();
                binx(&dir, &["check", "main.bx"])
            } else {
                fs::write(dir.join("main.bx"), code).unwrap();
                binx(&dir, &["run", "main.bx"])
            };
            assert!(ok, "{skill}, example {}:\n{code}\n{out}", i + 1);
        }
    }
    assert!(count >= 8, "only {count} examples");
}

#[test]
fn install_writes_the_skills_and_their_references() {
    let dir = temp("install");
    let (ok, out) = binx(&dir, &["skills", "install", "--dir", "agent-skills"]);
    assert!(ok, "{out}");
    assert!(out.contains("claude mcp add binx -- binx mcp"), "{out}");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills");
    for skill in SKILLS {
        let installed =
            fs::read_to_string(dir.join("agent-skills").join(skill).join("SKILL.md")).unwrap();
        assert_eq!(
            installed,
            fs::read_to_string(root.join(skill).join("SKILL.md")).unwrap()
        );
    }
    // Every `references/x.md` the main skill names is there.
    let main = fs::read_to_string(root.join("binx").join("SKILL.md")).unwrap();
    let mut named = 0;
    for part in main.split("references/").skip(1) {
        let file = part
            .split(|c: char| c == '`' || c.is_whitespace())
            .next()
            .unwrap();
        if file.ends_with(".md") {
            named += 1;
            let path = dir.join("agent-skills/binx/references").join(file);
            assert!(
                path.is_file(),
                "{} is named in SKILL.md but not installed",
                path.display()
            );
        }
    }
    assert!(named >= 8, "{named}");
    let lang = fs::read_to_string(dir.join("agent-skills/binx/references/language.md")).unwrap();
    assert!(lang.starts_with("# "));

    // --project goes to .claude/skills here; a bad option says what to use.
    let (ok, _) = binx(&dir, &["skills", "install", "--project"]);
    assert!(ok && dir.join(".claude/skills/binx-tuning/SKILL.md").is_file());
    let (ok, out) = binx(&dir, &["skills", "install", "--everywhere"]);
    assert!(!ok && out.contains("doesn't know `--everywhere`"), "{out}");
    let (ok, out) = binx(&dir, &["skills", "list"]);
    assert!(ok && out.contains("binx-from-php: Translate PHP"), "{out}");
}

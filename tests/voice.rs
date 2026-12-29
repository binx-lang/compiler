//! BinX's texts stand on their own: a page says what a thing does, and never
//! begins with the language or framework it resembles. Other languages are
//! named where they are a fact (a benchmark, a format, a program the tests
//! compare with), and in the guide for people who come from PHP.

use std::fs;
use std::path::Path;

/// The guide whose subject is another language.
const APART: &[&str] = &["from-php.md"];

const NAMES: &[&str] = &[
    "PHP",
    "Laravel",
    "Symfony",
    "Python",
    "Django",
    "Ruby",
    "Rails",
    "JavaScript",
    "TypeScript",
    "Java",
    "Kotlin",
    "Swift",
    "Erlang",
    "Elixir",
    "Rust",
    "Go",
    "Zig",
];

/// The page's title and its first paragraph.
fn opening(page: &str) -> String {
    let mut out = String::new();
    let mut paragraphs = 0;

    for block in page.split("\n\n").map(str::trim) {
        if block.is_empty() {
            continue;
        }
        out.push_str(block);
        out.push('\n');
        if !block.starts_with('#') {
            paragraphs += 1;
        }
        if paragraphs == 1 {
            break;
        }
    }
    out
}

/// The names of other languages in a text, as whole words.
fn named(text: &str) -> Vec<&'static str> {
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    NAMES
        .iter()
        .copied()
        .filter(|n| words.contains(n))
        .collect()
}

#[test]
fn no_page_begins_with_another_language() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pages = vec![root.join("README.md")];
    for f in fs::read_dir(root.join("docs")).unwrap() {
        let p = f.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".md") && !APART.contains(&name.as_str()) {
            pages.push(p);
        }
    }
    assert!(pages.len() > 20, "the pages weren't found");

    let mut wrong = Vec::new();
    for p in pages {
        let found = named(&opening(&fs::read_to_string(&p).unwrap()));
        if !found.is_empty() {
            wrong.push(format!("{}: {}", p.display(), found.join(", ")));
        }
    }
    assert!(
        wrong.is_empty(),
        "a title or a first paragraph names another language; say what BinX does instead:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_check_sees_a_name() {
    assert_eq!(
        named(&opening("# Queues\n\nLike Laravel's queues.\n\nIn Go too.")),
        ["Laravel"]
    );
    // A longer word that holds a name isn't that name.
    assert_eq!(named("Going to Javanese cafés"), Vec::<&str>::new());
}

/// The site takes the roadmap apart by these lines, and a reader finds nothing
/// in a page that mixes what's planned with what's done.
#[test]
fn the_roadmap_is_one_plain_list_per_stage() {
    let page = fs::read_to_string("docs/roadmap.md").unwrap();
    for stage in ["Being built now", "Next", "Later"] {
        let start = page.find(&format!("\n## {stage}\n")).expect(stage);
        let part = &page[start + 4..];
        let part = &part[..part.find("\n## ").unwrap_or(part.len())];
        let entries: Vec<&str> = part.lines().filter(|l| l.starts_with("- ")).collect();
        assert!(!entries.is_empty(), "{stage} has nothing");
        for entry in entries {
            let shape = entry
                .strip_prefix("- **")
                .and_then(|e| e.split_once("** ("))
                .and_then(|(_, e)| e.split_once("): "));
            assert!(
                shape.is_some_and(|(area, text)| !area.contains(' ') && text.len() > 10),
                "{stage}: write it as `- **Title** (Area): text`:\n{entry}"
            );
            assert!(
                !entry.contains('✅') && !entry.contains("~~"),
                "{stage}: finished work moves to \"Already here\":\n{entry}"
            );
        }
    }
}

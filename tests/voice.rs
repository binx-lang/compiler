//! BinX's texts stand on their own: a page says what a thing does, and never
//! begins with the language or framework it resembles. Other languages are
//! named where they are a fact (a benchmark, a format, a program the tests
//! compare with), and in the guide for people who come from PHP.

use std::fs;
use std::path::Path;

/// The guide whose subject is another language, and the diary of what was done.
const APART: &[&str] = &["from-php.md", "roadmap.md"];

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

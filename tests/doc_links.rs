//! Every link from one page of the docs to a part of another one arrives:
//! a heading that got a new name used to leave its links behind.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// The page without its code blocks, where `#` and `](` mean other things.
fn prose(page: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in page.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if !code {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// A heading as GitHub and the site write it in an address.
fn slug(heading: &str) -> String {
    let mut text = String::new();
    let mut rest = heading;
    // A heading that is a link counts by its words.
    while let Some((before, after)) = rest.split_once("](") {
        text.push_str(&before.replacen('[', "", 1));
        rest = after.split_once(')').map_or("", |(_, r)| r);
    }
    text.push_str(rest);

    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The parts of a page that a link can go to.
fn parts(page: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in page.lines() {
        if line.starts_with('#') {
            let name = slug(line.trim_start_matches('#'));
            // The second heading with the same words ends in -1.
            let mut unique = name.clone();
            let mut n = 0;
            while out.contains(&unique) {
                n += 1;
                unique = format!("{name}-{n}");
            }
            out.insert(unique);
        }
        for id in line.split("<a id=\"").skip(1) {
            out.extend(id.split('"').next().map(str::to_string));
        }
    }
    out
}

/// The links of a page that go nowhere, given every page's parts.
fn lost(name: &str, page: &str, all: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for link in page.split("](").skip(1) {
        let link = link.split([')', ' ']).next().unwrap_or("");
        let Some((file, part)) = link.split_once('#') else {
            continue;
        };
        let file = if file.is_empty() { name } else { file };
        if let Some(parts) = all.get(file) {
            if !parts.contains(part) {
                out.push(format!("{name}: {link}"));
            }
        }
    }
    out
}

#[test]
fn links_between_pages_arrive() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
    let mut pages = BTreeMap::new();
    for f in fs::read_dir(docs).unwrap() {
        let p = f.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".md") {
            pages.insert(name, prose(&fs::read_to_string(&p).unwrap()));
        }
    }
    assert!(pages.len() > 20, "the pages weren't found");

    let all = pages.iter().map(|(n, p)| (n.clone(), parts(p))).collect();
    let wrong: Vec<String> = pages.iter().flat_map(|(n, p)| lost(n, p, &all)).collect();
    assert!(
        wrong.is_empty(),
        "links to a part that isn't there:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_check_sees_a_lost_link() {
    let page = "# `env`: the settings\n\n## Same\n\n## Same\n\n<a id=\"old\"></a>\n";
    let all = BTreeMap::from([("a.md".to_string(), parts(page))]);
    let links = "[1](a.md#env-the-settings) [2](#same-1) [3](a.md#old) [4](#gone) [5](b.md#x)";
    assert_eq!(lost("a.md", links, &all), ["a.md: #gone"]);
}

//! The playground (wasm/) builds some of the compiler's files, without the
//! native back ends. This finds a file that uses one of those, here and at
//! once, instead of in the WebAssembly build.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// The modules the playground includes: (file, name) for each `#[path]`.
fn modules(lib: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = lib.lines().collect();
    lines
        .windows(2)
        .filter_map(|w| {
            let file = w[0]
                .strip_prefix("#[path = \"../../")?
                .strip_suffix("\"]")?;
            let name = w[1].split("mod ").nth(1)?.trim_end_matches(';');
            Some((file.to_string(), name.to_string()))
        })
        .collect()
}

/// The modules `src` names as `crate::name`, outside its tests and outside the statements
/// that a web page's build leaves out.
fn uses(src: &str) -> HashSet<String> {
    const NOT_THERE: &str = "#[cfg(not(target_family = \"wasm\"))]";
    let src = src.split("#[cfg(test)]").next().unwrap();
    let mut parts = src.split(NOT_THERE);
    let mut kept = parts.next().unwrap().to_string();
    for part in parts {
        kept += part.split_once(';').map_or("", |(_, rest)| rest);
    }
    kept.split("crate::")
        .skip(1)
        .filter_map(|rest| {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            rest[name.len()..].starts_with("::").then_some(name)
        })
        .collect()
}

#[test]
fn the_playground_has_every_module_its_files_use() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = fs::read_to_string(root.join("wasm/src/lib.rs")).unwrap();
    let all = modules(&lib);
    assert!(all.len() > 15, "wasm/src/lib.rs reads differently now");
    let names: HashSet<&String> = all.iter().map(|(_, n)| n).collect();
    for (file, _) in &all {
        let src = fs::read_to_string(root.join(file)).unwrap();
        for used in uses(&src) {
            assert!(
                names.contains(&used),
                "{file} uses crate::{used}, which the playground (wasm/) doesn't have"
            );
        }
    }
}

#[test]
fn a_missing_module_is_found() {
    assert_eq!(
        uses("let a = crate::codegen::f(); crate::MAX; crate::check::g()"),
        HashSet::from(["codegen".to_string(), "check".to_string()])
    );
    assert_eq!(
        uses("#[cfg(not(target_family = \"wasm\"))]\nlet has = crate::memory::f();\ncrate::check::g()"),
        HashSet::from(["check".to_string()])
    );
}

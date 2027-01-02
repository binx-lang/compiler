//! docs/settings.md lists every setting: each flag the compiler takes, each
//! binx.json key, each setting on a function, and each environment variable
//! the compiler or a program reads. A new one fails this test until it's
//! on the page.

use std::fs;
use std::path::Path;

fn read(p: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(p)).unwrap()
}

/// Every `"--flag"` written in a source file.
fn flags(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in src.split("\"--").skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect();
        let rest = &part[name.len()..];
        // A flag the compiler matches on (`"--strict" =>`, `"--yes" | "-y"`),
        // or takes with a value (`--profile=`); not arguments it gives git.
        let arm = rest
            .strip_prefix('"')
            .is_some_and(|r| r.trim_start().starts_with("=>") || r.trim_start().starts_with('|'));
        if !name.is_empty() && (arm || rest.starts_with("=\"")) {
            out.push(format!("--{name}"));
        }
    }
    out
}

#[test]
fn every_flag_is_on_the_settings_page() {
    let page = read("docs/settings.md");
    let mut missing = Vec::new();
    for file in ["src/main.rs", "src/testrun.rs"] {
        for f in flags(&read(file)) {
            // --version is a command, not a setting; --yes and --fix are listed
            // with their commands; --emit-asm, -o and the rest must be there.
            if ["--version", "--help"].contains(&f.as_str()) {
                continue;
            }
            if !page.contains(&format!("`{f}")) && !page.contains(&format!(" {f}")) {
                missing.push(format!("{f} ({file})"));
            }
        }
    }
    assert!(missing.is_empty(), "not on docs/settings.md: {missing:?}");
}

#[test]
fn every_setting_and_key_is_on_the_settings_page() {
    let page = read("docs/settings.md");
    for attr in [
        "@inline",
        "@noinline",
        "@cold",
        "@ignorable",
        "@endless",
        "@unchecked(overflow)",
        "@unchecked(bounds)",
        "@checked",
    ] {
        assert!(page.contains(&format!("`{attr}`")), "{attr}");
    }
    // The settings the parser accepts: a new one must be added above too.
    let parser = read("src/parser.rs");
    assert!(
        parser.contains(
            r#""inline" | "noinline" | "cold" | "checked" | "ignorable" | "endless" => &[],"#
        ),
        "a new setting on a function: add it to docs/settings.md and to this test"
    );
    for key in [
        "`name`",
        "`edition`",
        "`dependencies`",
        "`replace`",
        "`packages.wait_days`",
        "`build.profile`",
        "`build.allow_unchecked`",
        "`processes.memory`",
        "`processes.memory.together`",
        "`critical`",
    ] {
        assert!(page.contains(key), "{key}");
    }
    // Each profile the compiler knows.
    let pkg = read("src/pkg.rs");
    for p in ["safe", "go", "rust", "c"] {
        assert!(pkg.contains(&format!("\"{p}\",")), "{p}");
        assert!(page.contains(&format!("| `{p}`")), "profile {p}");
    }
}

#[test]
fn every_environment_variable_is_on_the_settings_page() {
    let page = read("docs/settings.md");
    // Set by binx itself for the programs it runs, or only for BinX's tests.
    let internal = [
        "HOME",
        "BINX_TEST",
        "BINX_COVERAGE",
        "BINX_RECORD",
        "BINX_SELF_UPDATE_ANY",
        "BINX_OWNER_PROVE",
        "BINX_PARENT",
        "BINX_UPDATE_PATIENCE_MS",
        "CI",
        // Set by sudo.
        "SUDO_UID",
    ];
    let mut missing = Vec::new();
    for dir in ["src", "runtime"] {
        for e in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(dir)).unwrap() {
            let path = e.unwrap().path();
            let Ok(src) = fs::read_to_string(&path) else {
                continue;
            };
            for open in ["var(\"", "var_os(\"", "getenv(\""] {
                for part in src.split(open).skip(1) {
                    let name: String = part
                        .chars()
                        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                        .collect();
                    if name.len() > 1
                        && part[name.len()..].starts_with('"')
                        && !internal.contains(&name.as_str())
                        && !page.contains(&name)
                    {
                        missing.push(format!("{name} ({})", path.display()));
                    }
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "not on docs/settings.md: {missing:?}");
}

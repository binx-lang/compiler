//! `binx sbom`: the software bill of materials of a project, in the
//! CycloneDX 1.5 JSON format that supply-chain tools read (Dependency-Track,
//! Grype, GitHub's dependency graph...).
//!
//! It lists everything that ends up inside a program built from the
//! project: its packages (version, commit, the SHA-256 of their files from
//! binx.lock, license, where they come from), BinX's standard library and
//! runtime, and the C libraries BinX builds in (mbedTLS, Monocypher, SQLite and the ones below). It has no date or
//! random serial number, so the same project gives the same file, which is
//! what an auditor compares.

use crate::jsonv::J;
use crate::pkg;
use std::fs;
use std::path::Path;

/// The C library inside every BinX program that uses TLS.
const MBEDTLS: &str = "3.6.8";
/// Monocypher in runtime/monocypher (Ed25519): see its README.md.
const MONOCYPHER: &str = "4.0.3";
/// mlkem-native in runtime/mlkem and mldsa-native in runtime/mldsa: see their
/// README.md.
const MLKEM_NATIVE: &str = "2.1.0";
const MLDSA_NATIVE: &str = "2.1.0";
/// What runtime/p256 (P-256 signatures) takes from other projects, by commit:
/// see its README.md.
const FIAT_CRYPTO: &str = "88d4884b1206953d47654a6d91b0fab7849a4866";
const SECP256K1: &str = "813a75ea98aa5fde3956951114bdab0000e7d66d";
const BORINGSSL: &str = "9ad24e37bd811266de61a78e96e79b115c74ce1a";
/// The assembler in runtime/aead and in runtime/x25519, by commit: see their README.md.
const BORINGSSL_AEAD: &str = "f24cd3cd5e22fcfda0080cfe2da127db5b26e8d3";
const S2N_BIGNUM: &str = "8426974d94b1d64539658dffcba70ae8eca135f0";
/// SQLite in runtime/sqlite (the `sqlite` module): see its README.md.
const SQLITE: &str = "3.55.0";

pub fn command(args: &[String]) {
    let mut out: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => match it.next() {
                Some(f) => out = Some(f.clone()),
                None => crate::mistyped("`-o` needs a file: `binx sbom -o sbom.json`"),
            },
            _ => crate::mistyped(format!(
                "binx sbom: unknown option `{a}` (it takes `-o file`; run it in a project folder)"
            )),
        }
    }
    let root = pkg::project_root().unwrap_or_else(|e| crate::fail(e));
    let text = build(&root).unwrap_or_else(|e| crate::fail(e));
    match out {
        Some(f) => {
            fs::write(&f, &text).unwrap_or_else(|e| crate::fail(format!("cannot write {f}: {e}")));
            eprintln!("wrote {f}");
        }
        None => print!("{text}"),
    }
}

/// A package URL (purl) for a package from GitHub; none for other hosts.
fn purl(key: &str, version: &str) -> Option<String> {
    let rest = key.strip_prefix("github.com/")?;
    Some(format!("pkg:github/{rest}@{version}"))
}

/// The license a package states, or the one its LICENSE file is.
fn license_of(p: &pkg::SbomPkg) -> Option<String> {
    if let Some(l) = &p.license {
        return Some(l.clone());
    }
    for name in ["LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING"] {
        let Ok(text) = fs::read_to_string(p.dir.join(name)) else {
            continue;
        };
        let head: String = text.chars().take(600).collect();
        let found = if head.contains("Apache License") && head.contains("Version 2.0") {
            "Apache-2.0"
        } else if head.contains("MIT License")
            || head.contains("Permission is hereby granted, free of charge")
        {
            "MIT"
        } else if head.contains("BSD 3-Clause") {
            "BSD-3-Clause"
        } else if head.contains("Mozilla Public License") && head.contains("2.0") {
            "MPL-2.0"
        } else {
            continue;
        };
        return Some(found.to_string());
    }
    None
}

fn s(v: &str) -> J {
    J::Str(v.to_string())
}

/// One of SPDX's names, several of them (`MIT OR Apache-2.0`), or the words of a license
/// that isn't in its list: CycloneDX has a place for each, and readers refuse a file that
/// mixes them up.
fn license(text: &str) -> J {
    let id = |w: &str| SPDX.iter().find(|i| i.eq_ignore_ascii_case(w)).copied();
    // (`GPL-2.0+`, and a name of the project's own, are for an expression only.)
    let plain = |w: &str| {
        id(w.trim_end_matches('+')).is_some()
            || w.starts_with("LicenseRef-")
            || EXCEPTIONS.contains(&w)
    };
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|w| !w.is_empty())
        .collect();
    let joins = |w: &str| matches!(w, "OR" | "AND" | "WITH");
    let several = words.len() % 2 == 1
        && words.len() > 1
        && words.iter().enumerate().all(|(i, w)| {
            if i % 2 == 1 {
                joins(w)
            } else {
                plain(w) && !joins(w)
            }
        });
    if several {
        return J::Arr(vec![J::Obj(vec![("expression".into(), s(text))])]);
    }
    let (what, text) = match id(text.trim()) {
        Some(known) => ("id", known),
        None => ("name", text),
    };
    J::Arr(vec![J::Obj(vec![(
        "license".into(),
        J::Obj(vec![(what.into(), s(text))]),
    )])])
}

/// Names from SPDX's list of licenses, in its capitals. One that's missing here is written as
/// words, which every reader takes too.
const SPDX: &[&str] = &[
    "0BSD",
    "AFL-3.0",
    "AGPL-3.0",
    "AGPL-3.0-only",
    "AGPL-3.0-or-later",
    "Apache-1.1",
    "Apache-2.0",
    "APSL-2.0",
    "Artistic-1.0",
    "Artistic-2.0",
    "blessing",
    "BlueOak-1.0.0",
    "BSD-1-Clause",
    "BSD-2-Clause",
    "BSD-2-Clause-Patent",
    "BSD-3-Clause",
    "BSD-3-Clause-Clear",
    "BSD-4-Clause",
    "BSL-1.0",
    "BUSL-1.1",
    "CC-BY-3.0",
    "CC-BY-4.0",
    "CC-BY-NC-4.0",
    "CC-BY-SA-3.0",
    "CC-BY-SA-4.0",
    "CC0-1.0",
    "CDDL-1.0",
    "CDDL-1.1",
    "CECILL-2.1",
    "CPL-1.0",
    "curl",
    "ECL-2.0",
    "EPL-1.0",
    "EPL-2.0",
    "EUPL-1.1",
    "EUPL-1.2",
    "FTL",
    "GFDL-1.3-only",
    "GFDL-1.3-or-later",
    "GPL-2.0",
    "GPL-2.0-only",
    "GPL-2.0-or-later",
    "GPL-3.0",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "HPND",
    "ICU",
    "IJG",
    "ISC",
    "LGPL-2.0-only",
    "LGPL-2.0-or-later",
    "LGPL-2.1",
    "LGPL-2.1-only",
    "LGPL-2.1-or-later",
    "LGPL-3.0",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
    "Libpng",
    "libpng-2.0",
    "LPPL-1.3c",
    "MIT",
    "MIT-0",
    "MPL-1.1",
    "MPL-2.0",
    "MS-PL",
    "MS-RL",
    "MulanPSL-2.0",
    "NCSA",
    "ODbL-1.0",
    "OFL-1.1",
    "OpenSSL",
    "OSL-3.0",
    "PHP-3.01",
    "PostgreSQL",
    "PSF-2.0",
    "Python-2.0",
    "Ruby",
    "SSPL-1.0",
    "TCL",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "UPL-1.0",
    "Vim",
    "W3C",
    "WTFPL",
    "X11",
    "Zlib",
    "zlib-acknowledgement",
    "ZPL-2.1",
];

/// What may follow `WITH`.
const EXCEPTIONS: &[&str] = &[
    "Classpath-exception-2.0",
    "GCC-exception-3.1",
    "LLVM-exception",
    "OpenSSL-exception",
    "Autoconf-exception-3.0",
    "Bison-exception-2.2",
    "Font-exception-2.0",
    "Linux-syscall-note",
    "openvpn-openssl-exception",
    "Swift-exception",
];

pub fn build(root: &Path) -> Result<String, String> {
    let (name, pkgs, direct) = pkg::sbom_pkgs(root)?;
    let version = env!("CARGO_PKG_VERSION");
    let app_ref = format!("app:{name}");
    let std_ref = format!("binx-std@{version}");
    let tls_ref = format!("mbedtls@{MBEDTLS}");
    let mono_ref = format!("monocypher@{MONOCYPHER}");
    let sqlite_ref = format!("sqlite@{SQLITE}");
    let others = [
        (
            "mlkem-native",
            MLKEM_NATIVE,
            "Apache-2.0 OR ISC OR MIT",
            format!("pkg:github/pq-code-package/mlkem-native@v{MLKEM_NATIVE}"),
            "ML-KEM, built into BinX programs that use std/tls or std/crypto",
        ),
        (
            "mldsa-native",
            MLDSA_NATIVE,
            "Apache-2.0 OR ISC OR MIT",
            format!("pkg:github/pq-code-package/mldsa-native@v{MLDSA_NATIVE}"),
            "ML-DSA, built into BinX programs that use std/crypto",
        ),
        (
            "fiat-crypto",
            FIAT_CRYPTO,
            "Apache-2.0",
            format!("pkg:github/mit-plv/fiat-crypto@{FIAT_CRYPTO}"),
            "Arithmetic of P-256 signatures, built into BinX programs that use std/tls or std/crypto",
        ),
        (
            "secp256k1",
            SECP256K1,
            "MIT",
            format!("pkg:github/bitcoin-core/secp256k1@{SECP256K1}"),
            "Modular inversion for P-256 signatures, built into BinX programs that use std/tls or std/crypto",
        ),
        (
            "BoringSSL",
            BORINGSSL,
            "Apache-2.0",
            format!("pkg:github/google/boringssl@{BORINGSSL}"),
            "The method BinX's P-256 signatures follow (runtime/p256/p256.c), in BinX programs that use std/tls or std/crypto",
        ),
        (
            "BoringSSL",
            BORINGSSL_AEAD,
            "Apache-2.0",
            format!("pkg:github/google/boringssl@{BORINGSSL_AEAD}"),
            "AES-GCM and ChaCha20-Poly1305 in assembler, built into BinX programs that use std/tls or std/crypto",
        ),
        (
            "s2n-bignum",
            S2N_BIGNUM,
            "Apache-2.0 OR ISC OR MIT-0",
            format!("pkg:github/awslabs/s2n-bignum@{S2N_BIGNUM}"),
            "X25519 in assembler, built into BinX programs that use std/tls or std/crypto",
        ),
    ];

    let mut components = vec![
        J::Obj(vec![
            ("bom-ref".into(), s(&std_ref)),
            ("type".into(), s("library")),
            ("name".into(), s("binx standard library and runtime")),
            ("version".into(), s(version)),
            ("licenses".into(), license("Apache-2.0")),
            (
                "purl".into(),
                s(&format!("pkg:github/binx-lang/compiler@{version}")),
            ),
        ]),
        J::Obj(vec![
            ("bom-ref".into(), s(&tls_ref)),
            ("type".into(), s("library")),
            ("name".into(), s("Mbed TLS")),
            ("version".into(), s(MBEDTLS)),
            (
                "description".into(),
                s("TLS and cryptography, built into BinX programs (std/tls, std/http)"),
            ),
            ("licenses".into(), license("Apache-2.0")),
            (
                "purl".into(),
                s(&format!("pkg:github/Mbed-TLS/mbedtls@v{MBEDTLS}")),
            ),
        ]),
        J::Obj(vec![
            ("bom-ref".into(), s(&mono_ref)),
            ("type".into(), s("library")),
            ("name".into(), s("Monocypher")),
            ("version".into(), s(MONOCYPHER)),
            (
                "description".into(),
                s("Ed25519 signatures, built into BinX programs that use std/crypto"),
            ),
            (
                "licenses".into(),
                J::Arr(vec![J::Obj(vec![(
                    "expression".into(),
                    s("BSD-2-Clause OR CC0-1.0"),
                )])]),
            ),
            (
                "purl".into(),
                s(&format!("pkg:github/LoupVaillant/Monocypher@{MONOCYPHER}")),
            ),
        ]),
        J::Obj(vec![
            ("bom-ref".into(), s(&sqlite_ref)),
            ("type".into(), s("library")),
            ("name".into(), s("SQLite")),
            ("version".into(), s(SQLITE)),
            (
                "description".into(),
                s("The SQLite database, built into BinX programs that use std/sqlite"),
            ),
            (
                "licenses".into(),
                J::Arr(vec![J::Obj(vec![(
                    "license".into(),
                    J::Obj(vec![("name".into(), s("Public Domain"))]),
                )])]),
            ),
            ("purl".into(), s(&format!("pkg:generic/sqlite@{SQLITE}"))),
        ]),
    ];
    let mut inside = vec![s(&tls_ref), s(&mono_ref), s(&sqlite_ref)];
    for (name, version, terms, purl, what) in others {
        let r = format!("{name}@{version}");
        inside.push(s(&r));
        components.push(J::Obj(vec![
            ("bom-ref".into(), s(&r)),
            ("type".into(), s("library")),
            ("name".into(), s(name)),
            ("version".into(), s(version)),
            ("description".into(), s(what)),
            (
                "licenses".into(),
                J::Arr(vec![J::Obj(vec![("expression".into(), s(terms))])]),
            ),
            ("purl".into(), s(&purl)),
        ]));
    }
    let mut deps = vec![
        J::Obj(vec![
            ("ref".into(), s(&app_ref)),
            (
                "dependsOn".into(),
                J::Arr(
                    std::iter::once(s(&std_ref))
                        .chain(direct.iter().map(|k| s(&pkg_ref(&pkgs, k))))
                        .collect(),
                ),
            ),
        ]),
        J::Obj(vec![
            ("ref".into(), s(&std_ref)),
            ("dependsOn".into(), J::Arr(inside)),
        ]),
    ];
    for p in &pkgs {
        let r = pkg_ref(&pkgs, &p.id);
        let mut c = vec![
            ("bom-ref".into(), s(&r)),
            ("type".into(), s("library")),
            ("name".into(), s(&p.name)),
        ];
        if let Some(v) = &p.version {
            // `v1.4.0` (the git tag) is version 1.4.0; a branch stays as is.
            let plain = match v.strip_prefix('v') {
                Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest,
                _ => v.as_str(),
            };
            c.push(("version".into(), s(plain)));
        }
        if let Some(h) = &p.sha256 {
            c.push((
                "hashes".into(),
                J::Arr(vec![J::Obj(vec![
                    ("alg".into(), s("SHA-256")),
                    ("content".into(), s(h)),
                ])]),
            ));
        }
        if let Some(l) = license_of(p) {
            c.push(("licenses".into(), license(&l)));
        }
        if let (Some(v), Some(_)) = (&p.version, &p.url) {
            if let Some(u) = purl(&p.key, v) {
                c.push(("purl".into(), s(&u)));
            }
        }
        match &p.url {
            Some(u) => c.push((
                "externalReferences".into(),
                J::Arr(vec![J::Obj(vec![
                    ("type".into(), s("vcs")),
                    ("url".into(), s(u)),
                ])]),
            )),
            None => c.push((
                "description".into(),
                s("a local folder (no version: its files as they are now)"),
            )),
        }
        let mut props = Vec::new();
        if let Some(commit) = &p.commit {
            props.push(J::Obj(vec![
                ("name".into(), s("binx:commit")),
                ("value".into(), s(commit)),
            ]));
        }
        if let Some(fp) = &p.signer {
            props.push(J::Obj(vec![
                ("name".into(), s("binx:signer")),
                ("value".into(), s(fp)),
            ]));
        }
        // C code of its own (src/native.rs): outside BinX's checks.
        if crate::native::files(&p.dir).is_ok_and(|fs| fs.iter().any(|(n, _)| n.ends_with(".c"))) {
            props.push(J::Obj(vec![
                ("name".into(), s("binx:c-code")),
                ("value".into(), s("true")),
            ]));
        }
        if !props.is_empty() {
            c.push(("properties".into(), J::Arr(props)));
        }
        components.push(J::Obj(c));
        deps.push(J::Obj(vec![
            ("ref".into(), s(&r)),
            (
                "dependsOn".into(),
                J::Arr(
                    std::iter::once(s(&std_ref))
                        .chain(p.uses.iter().map(|k| s(&pkg_ref(&pkgs, k))))
                        .collect(),
                ),
            ),
        ]));
    }

    let bom = J::Obj(vec![
        ("bomFormat".into(), s("CycloneDX")),
        ("specVersion".into(), s("1.5")),
        ("version".into(), J::Num(1.0)),
        (
            "metadata".into(),
            J::Obj(vec![
                (
                    "tools".into(),
                    J::Obj(vec![(
                        "components".into(),
                        J::Arr(vec![J::Obj(vec![
                            ("type".into(), s("application")),
                            ("name".into(), s("binx")),
                            ("version".into(), s(version)),
                        ])]),
                    )]),
                ),
                (
                    "component".into(),
                    J::Obj(vec![
                        ("bom-ref".into(), s(&app_ref)),
                        ("type".into(), s("application")),
                        ("name".into(), s(&name)),
                    ]),
                ),
            ]),
        ),
        ("components".into(), J::Arr(components)),
        ("dependencies".into(), J::Arr(deps)),
    ]);
    Ok(bom.pretty() + "\n")
}

/// A package's id inside the file: its source and version.
fn pkg_ref(pkgs: &[pkg::SbomPkg], key: &str) -> String {
    let p = pkgs.iter().find(|p| p.id == key);
    match p {
        Some(p) => format!("{}@{}", p.key, p.version.as_deref().unwrap_or("local")),
        None => key.to_string(),
    }
}

#[cfg(test)]
mod tests {
    /// The version listed is the one built in.
    #[test]
    fn mbedtls_version_matches_the_copy_built_in() {
        let h = include_str!("../runtime/mbedtls/include/mbedtls/build_info.h");
        assert!(
            h.contains(&format!(
                "#define MBEDTLS_VERSION_STRING         \"{}\"",
                super::MBEDTLS
            )),
            "update MBEDTLS in src/sbom.rs"
        );
    }

    /// Two licenses in one text were written as the identifier of one, which strict readers
    /// of the format refuse.
    #[test]
    fn a_license_goes_where_cyclonedx_has_it() {
        for (text, json) in [
            ("Apache-2.0", r#"[{"license":{"id":"Apache-2.0"}}]"#),
            (
                "MIT OR Apache-2.0",
                r#"[{"expression":"MIT OR Apache-2.0"}]"#,
            ),
            (
                "(MIT AND BSD-3-Clause) OR GPL-2.0-only WITH Classpath-exception-2.0",
                r#"[{"expression":"(MIT AND BSD-3-Clause) OR GPL-2.0-only WITH Classpath-exception-2.0"}]"#,
            ),
            ("Acme internal", r#"[{"license":{"name":"Acme internal"}}]"#),
            ("MIT OR", r#"[{"license":{"name":"MIT OR"}}]"#),
            // One word that isn't in SPDX's list was called an id, and readers that check the
            // file refuse all of it.
            ("Proprietary", r#"[{"license":{"name":"Proprietary"}}]"#),
            ("MIT OR Ours", r#"[{"license":{"name":"MIT OR Ours"}}]"#),
            ("apache-2.0", r#"[{"license":{"id":"Apache-2.0"}}]"#),
            (
                "LicenseRef-acme",
                r#"[{"license":{"name":"LicenseRef-acme"}}]"#,
            ),
        ] {
            assert_eq!(super::license(text).compact(), json);
        }
    }

    /// The same for ML-KEM and ML-DSA: the version their README.md says.
    #[test]
    fn quantum_versions_match_their_readmes() {
        for (readme, version) in [
            (
                include_str!("../runtime/mlkem/README.md"),
                super::MLKEM_NATIVE,
            ),
            (
                include_str!("../runtime/mldsa/README.md"),
                super::MLDSA_NATIVE,
            ),
        ] {
            assert!(readme.contains(&format!(" **{version}** ")), "{version}");
        }
    }
}

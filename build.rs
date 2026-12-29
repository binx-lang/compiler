// Lists the vendored mbedTLS and Monocypher files (runtime/mbedtls,
// runtime/monocypher), P-256 (runtime/p256) and SHA-256 for Intel
// (runtime/sha2), RSA (runtime/rsa), AES-GCM and ChaCha20-Poly1305
// (runtime/aead), X25519 (runtime/x25519), ML-KEM and ML-DSA (runtime/mlkem, runtime/mldsa) for the compiler to embed: main.rs includes the
// generated list, and writes the files out to compile them the first time a
// program uses TLS. SQLite (runtime/sqlite) is embedded by main.rs itself.

use std::fs;
use std::path::Path;

fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, base, out);
        } else if matches!(
            p.extension().and_then(|e| e.to_str()),
            Some("c" | "h" | "S" | "inc")
        ) {
            out.push(
                p.strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

fn main() {
    // Asked when it runs, not when it was compiled: a build kept from another
    // copy of the repository would look for that one.
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let root = Path::new(&here).join("runtime");
    let mut files = Vec::new();
    walk(&root.join("mbedtls"), &root, &mut files);
    walk(&root.join("monocypher"), &root, &mut files);
    walk(&root.join("p256"), &root, &mut files);
    walk(&root.join("rsa"), &root, &mut files);
    walk(&root.join("aead"), &root, &mut files);
    walk(&root.join("x25519"), &root, &mut files);
    walk(&root.join("sha2"), &root, &mut files);
    walk(&root.join("mlkem"), &root, &mut files);
    walk(&root.join("mldsa"), &root, &mut files);
    let mut code = String::from("&[\n");
    for f in &files {
        code.push_str(&format!(
            "    ({f:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/runtime/\", {f:?}))),\n"
        ));
    }
    code.push_str("]\n");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("mbedtls_files.rs");
    fs::write(out, code).unwrap();

    // The commit this compiler is built from, and its date, for `binx
    // report` and the note in every program it builds. "+changes" when the
    // files differ from that commit. Empty outside a git checkout.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&here)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    let mut commit = git(&["rev-parse", "--short=9", "HEAD"]);
    if !commit.is_empty() && !git(&["status", "--porcelain", "--untracked-files=no"]).is_empty() {
        commit.push_str("+changes");
    }
    println!("cargo:rustc-env=BINX_COMMIT={commit}");
    println!(
        "cargo:rustc-env=BINX_COMMIT_DATE={}",
        git(&["log", "-1", "--format=%cs"])
    );
    // Also on edits, for "+changes" (git status is quick).
    for f in [".git/HEAD", ".git/index", "src", "runtime", "std"] {
        if Path::new(&here).join(f).exists() {
            println!("cargo:rerun-if-changed={f}");
        }
    }
    println!("cargo:rerun-if-changed=runtime/mbedtls");
    println!("cargo:rerun-if-changed=runtime/mlkem");
    println!("cargo:rerun-if-changed=runtime/mldsa");
    println!("cargo:rerun-if-changed=runtime/sqlite");
}

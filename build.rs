// Lists the vendored mbedTLS files (runtime/mbedtls) for the compiler to
// embed: main.rs includes the generated list, and writes the files out to
// compile them the first time a program uses TLS.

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
        } else if matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "h")) {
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let mut files = Vec::new();
    walk(&root.join("mbedtls"), &root, &mut files);
    let mut code = String::from("&[\n");
    for f in &files {
        code.push_str(&format!(
            "    ({f:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/runtime/\", {f:?}))),\n"
        ));
    }
    code.push_str("]\n");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("mbedtls_files.rs");
    fs::write(out, code).unwrap();
    println!("cargo:rerun-if-changed=runtime/mbedtls");
}

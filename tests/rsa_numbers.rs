//! runtime/rsa: RSA's two operations against Mbed TLS's plain powers
//! (tests/rsa_numbers/compare.c), with new keys each time, and once more with clang's
//! checks for memory and arithmetic. What `crypto` does with them is in tests/rsa_sign.rs
//! and tests/signatures.rs, beside OpenSSL.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A C compiler, in runtime/, with what every file here needs.
fn build(cc: &str, args: &[&str], files: &[String], out: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let o = Command::new(cc)
        .current_dir(root.join("runtime"))
        .args(["-O2", "-w", "-I.", "-Imbedtls/include", "-Imbedtls/library"])
        .arg("-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"")
        .arg("-DMLK_CONFIG_FILE=\"mlkem_config.h\"")
        .args(["-Iaead/include", "-DBORINGSSL_PREFIX=bx"])
        .args(args)
        .args(files)
        .arg("-o")
        .arg(out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

/// `flags` are for BinX's part and the test. Mbed TLS makes the keys, which would take
/// minutes with clang's checks in it.
fn compare(name: &str, cc: &str, flags: &[&str], rounds: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir: PathBuf =
        std::env::temp_dir().join(format!("binx-rsa-numbers-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut library: Vec<String> = [
        "runtime/mbedtls/library",
        "runtime/aead/boringssl",
        "runtime/x25519",
    ]
    .iter()
    .flat_map(|folder| fs::read_dir(root.join(folder)).unwrap())
    .map(|f| f.unwrap().path())
    .filter(|f| f.extension().is_some_and(|e| e == "c" || e == "S"))
    .map(|f| f.to_string_lossy().to_string())
    .collect();
    let more = ["sha2/sha256_x86.c", "sha2/sha1.c", "tls_hybrid.c"]
        .into_iter()
        .chain(["p256/p256.c", "p256/ecdsa_any.c", "p256/p256_ecdsa.c"])
        .chain(["mlkem/mlkem.c", "mlkem/mlkem_asm.S", "aead/aead.c"]);
    library.extend(more.map(String::from));
    build(cc, &["-r"], &library, &dir.join("library.o"));

    let ours = [
        "rsa/rsa_two.c".to_string(),
        "rsa/rsa_public.c".to_string(),
        "../tests/rsa_numbers/compare.c".to_string(),
        dir.join("library.o").to_string_lossy().to_string(),
    ];
    build(cc, flags, &ours, &dir.join("compare"));

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let o = Command::new(dir.join("compare"))
        .args([rounds, &seed.to_string()])
        .output()
        .unwrap();
    assert_eq!(text(&o), "ok\n", "seed {seed}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_same_as_mbedtls() {
    compare("fast", "clang", &[], "200");
}

/// What Intel's processors do, on any processor.
#[test]
fn the_same_in_plain_c() {
    compare("plain", "clang", &["-DBX_RSA_PLAIN"], "200");
}

/// With the first compiler here that can check: not every system has clang's library for
/// it, and Apple's clang can hang before `main` with the memory checks (a `hello` too).
#[test]
fn nothing_wrong_with_memory_or_arithmetic() {
    let ways: &[(&str, &str)] = if cfg!(target_os = "macos") {
        &[("clang", "-fsanitize=undefined")]
    } else {
        &[
            ("clang", "-fsanitize=address,undefined"),
            ("gcc", "-fsanitize=address,undefined"),
        ]
    };
    let dir = std::env::temp_dir().join(format!("binx-rsa-numbers-probe-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("p.c"), "int main(void) { return 0; }\n").unwrap();
    let (cc, checks) = ways
        .iter()
        .find(|(cc, checks)| {
            Command::new(cc)
                .args([checks, "p.c", "-o", "p"])
                .current_dir(&dir)
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .expect("a C compiler with its checks");
    let _ = fs::remove_dir_all(&dir);

    let stop = "-fno-sanitize-recover=all";
    compare("checked", cc, &[checks, stop], "4");
    compare("checked-plain", cc, &[checks, stop, "-DBX_RSA_PLAIN"], "4");
}

/// Its code is plain C: it has to compile without a warning.
#[test]
fn no_warnings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let o = Command::new("clang")
        .current_dir(root.join("runtime"))
        .args(["-O2", "-Wall", "-Wextra", "-Werror", "-fsyntax-only"])
        .args(["-I.", "-Imbedtls/include"])
        .arg("-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"")
        .args(["rsa/rsa_two.c", "rsa/rsa_public.c"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

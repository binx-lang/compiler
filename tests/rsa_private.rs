//! runtime/rsa: signing with both primes of an RSA key at once, against Mbed TLS's own way
//! (tests/rsa_private/compare.c), with new keys each time, and once more with the memory
//! and arithmetic checks of clang. What `crypto` does with it is in tests/rsa_sign.rs and
//! tests/signatures.rs, beside OpenSSL.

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

/// clang, in runtime/, with what every file here needs.
fn clang(args: &[&str], files: &[String], out: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let o = Command::new("clang")
        .current_dir(root.join("runtime"))
        .args(["-O2", "-w", "-I.", "-Imbedtls/include", "-Imbedtls/library"])
        .arg("-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"")
        .arg("-DMLK_CONFIG_FILE=\"mlkem_config.h\"")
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
fn compare(name: &str, flags: &[&str], rounds: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir: PathBuf =
        std::env::temp_dir().join(format!("binx-rsa-private-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut library: Vec<String> = fs::read_dir(root.join("runtime/mbedtls/library"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == "c"))
        .map(|f| f.to_string_lossy().to_string())
        .collect();
    let more = ["sha2/sha256_x86.c", "sha2/sha1.c", "tls_hybrid.c"]
        .into_iter()
        .chain(["p256/p256.c", "p256/ecdsa_any.c", "p256/p256_ecdsa.c"])
        .chain(["mlkem/mlkem.c", "mlkem/mlkem_asm.S"]);
    library.extend(more.map(String::from));
    clang(&["-r"], &library, &dir.join("library.o"));

    let ours = [
        "rsa/rsa_two.c".to_string(),
        "../tests/rsa_private/compare.c".to_string(),
        dir.join("library.o").to_string_lossy().to_string(),
    ];
    clang(flags, &ours, &dir.join("compare"));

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

#[cfg(target_arch = "aarch64")]
#[test]
fn the_same_as_mbedtls() {
    compare("plain", &[], "400");
}

/// Apple's clang can hang before `main` with the memory checks (a `hello` does too), so
/// those are for Linux.
#[cfg(target_arch = "aarch64")]
#[test]
fn nothing_wrong_with_memory_or_arithmetic() {
    let checks = if cfg!(target_os = "macos") {
        "-fsanitize=undefined"
    } else {
        "-fsanitize=address,undefined"
    };
    compare("checked", &[checks, "-fno-sanitize-recover=all"], "8");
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
        .arg("rsa/rsa_two.c")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

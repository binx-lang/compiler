//! AES-GCM, ChaCha20-Poly1305, XChaCha20-Poly1305, HKDF and X25519: runtime/aead against
//! Mbed TLS (tests/aead/compare.c) and runtime/x25519 against Monocypher
//! (tests/x25519/compare.c), every way that the processor has; Google's attack vectors
//! through `crypto`, and the mistakes that `crypto` names. AES-256's older tests are in
//! tests/aes_gcm.rs.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-aead-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Runs `program` in both back ends: the same output, which it returns.
fn run(dir: &Path, program: &str) -> String {
    fs::write(dir.join("main.bx"), program).unwrap();
    let mut outs = Vec::new();
    for llvm in ["1", "0"] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(dir);
        if llvm == "0" {
            c.env("BINX_LLVM", llvm);
        }
        outs.push(text(&c.output().unwrap()));
    }
    assert_eq!(outs[0], outs[1], "the two back ends differ");
    outs.remove(0)
}

// ================================================================ the C beside Mbed TLS

/// The C compiler `cc` in runtime/, on `files`.
fn build(cc: &str, args: &[&str], files: &[String], out: &Path) {
    let o = Command::new(cc)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime"))
        .args(["-O2", "-w", "-I.", "-Imbedtls/include", "-Imbedtls/library"])
        .args(["-Iaead/include", "-DBORINGSSL_PREFIX=bx"])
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

fn sources(folder: &str, kind: &str) -> Vec<String> {
    fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(folder))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == kind))
        .map(|f| f.to_string_lossy().to_string())
        .collect()
}

/// Mbed TLS and what it needs, as one object: compiled without the checks, which would
/// take minutes.
fn mbedtls(cc: &str, dir: &Path) -> String {
    let mut library = sources("runtime/mbedtls/library", "c");
    for folder in [
        "runtime/rsa",
        "runtime/p256",
        "runtime/sha2",
        "runtime/x25519",
    ] {
        library.extend(sources(folder, "c"));
    }
    library.extend(sources("runtime/x25519", "S"));
    library.extend(["tls_hybrid.c", "mlkem/mlkem.c", "mlkem/mlkem_asm.S"].map(String::from));
    build(cc, &["-r"], &library, &dir.join("library.o"));
    dir.join("library.o").to_string_lossy().to_string()
}

/// tests/aead/compare.c or tests/x25519/compare.c, with `flags` for it and for BinX's part.
fn compare(what: &str, name: &str, cc: &str, flags: &[&str]) {
    let dir = temp(&format!("{what}-{name}"));
    let mut ours = vec![format!("../tests/{what}/compare.c")];
    let args: &[&str] = if what == "aead" {
        ours.push("aead/aead.c".to_string());
        ours.extend(sources("runtime/aead/boringssl", "S"));
        ours.push(mbedtls(cc, &dir));
        &[]
    } else {
        ours.push("x25519/x25519.c".to_string());
        ours.push("monocypher/monocypher.c".to_string());
        ours.extend(sources("runtime/x25519", "S"));
        &["2000"]
    };
    build(cc, flags, &ours, &dir.join("compare"));

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let o = Command::new(dir.join("compare"))
        .args(args)
        .arg(seed.to_string())
        .output()
        .unwrap();
    let said = text(&o);
    // In the log, also when it passes: which ways were tried depends on the machine.
    let _ = writeln!(
        std::io::stderr(),
        "{what}, {name}: {}",
        said.replace('\n', " ")
    );
    assert!(
        said.starts_with("ways ") && said.ends_with("\nok\n"),
        "seed {seed}: {said}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_same_as_mbedtls() {
    compare("aead", "fast", "clang", &[]);
}

#[test]
fn x25519_is_the_same_as_monocypher() {
    compare("x25519", "fast", "clang", &[]);
}

/// With the first compiler here that has the checks, as in tests/rsa_numbers.rs.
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
    let dir = temp("probe");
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
    for what in ["aead", "x25519"] {
        compare(what, "checked", cc, &[checks, "-fno-sanitize-recover=all"]);
    }
}

#[test]
fn no_warnings() {
    let o = Command::new("clang")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime"))
        .args(["-O2", "-Wall", "-Wextra", "-Werror", "-fsyntax-only"])
        .args(["-I.", "-Imbedtls/include", "aead/aead.c", "x25519/x25519.c"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

/// The names of the assembler all begin with `bx_`: a package's C may bring a BoringSSL.
#[test]
fn every_name_is_our_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/aead");
    let names =
        fs::read_to_string(root.join("include/openssl/prefix_symbols_internal_S.h")).unwrap();
    let mut seen = 0;
    for f in sources("runtime/aead/boringssl", "S") {
        for l in fs::read_to_string(&f).unwrap().lines() {
            if let Some(name) = l.trim().strip_prefix(".globl") {
                let name = name.trim();
                let own = match name.strip_prefix('_') {
                    Some(n) if f.contains("apple") => format!("#define _{n} _bx_{n}\n"),
                    _ => format!("#define {name} bx_{name}\n"),
                };
                assert!(names.contains(&own), "{f}: {name}");
                seen += 1;
            }
        }
    }
    assert!(seen > 40, "{seen}");
}

// ================================================================ `crypto`

#[test]
fn wycheproof_vectors() {
    let dir = temp("vectors");
    fs::write(
        dir.join("vectors.txt"),
        include_str!("crypto/aead_wycheproof.txt"),
    )
    .unwrap();
    let out = run(&dir, include_str!("crypto/aead_vectors.bx"));
    assert_eq!(out, "1516 right, 0 wrong\n");
    let _ = fs::remove_dir_all(&dir);
}

/// Sizes around everything that is done in blocks, and nothing at all.
#[test]
fn every_kind_gives_back_what_was_sealed() {
    let dir = temp("sizes");
    let out = run(
        &dir,
        r#"import crypto

fn main() {
  let key = crypto.random_bytes(32)
  let short = key.slice(0, 16)
  let nonce = crypto.random_bytes(12)
  let long = crypto.random_bytes(24)
  let extra = "order-42".to_bytes()
  var wrong = 0
  for size in [0, 1, 15, 16, 17, 255, 256, 257, 4_096, 100_001] {
    let plain = crypto.random_bytes(size)
    let a = crypto.aes128_gcm_seal(short, nonce, plain, extra)
    let b = crypto.chacha20_poly1305_seal(key, nonce, plain, extra)
    let c = crypto.xchacha20_poly1305_seal(key, long, plain, extra)
    let all = [
      crypto.aes128_gcm_open(short, nonce, a, extra) ?? extra,
      crypto.chacha20_poly1305_open(key, nonce, b, extra) ?? extra,
      crypto.xchacha20_poly1305_open(key, long, c, extra) ?? extra,
    ]
    for one in all {
      if one != plain {
        wrong += 1
      }
    }
    let none_of = [
      crypto.aes128_gcm_open(short, nonce, b, extra) ?? extra,
      crypto.chacha20_poly1305_open(key, nonce, b, plain) ?? extra,
      crypto.xchacha20_poly1305_open(key, long, c.slice(0, c.len() - 1), extra) ?? extra,
      crypto.chacha20_poly1305_open(key, nonce, "short".to_bytes(), extra) ?? extra,
    ]
    for one in none_of {
      if one != extra {
        wrong += 1
      }
    }
  }
  print("wrong: {wrong}")
  print(crypto.hkdf_expand(crypto.Sha256, key, extra, 0).len())
  print(crypto.hkdf_expand(crypto.Sha384, key, extra, 255 * 48).len())
}
"#,
    );
    assert_eq!(out, "wrong: 0\n0\n12240\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn wrong_sizes_are_named() {
    let dir = temp("mistakes");
    for (call, message) in [
        (
            "aes128_gcm_seal(b(32), b(12), b(1), b(0))",
            "crypto.aes128_gcm_seal: an AES-128 key is 16 bytes, got 32",
        ),
        (
            "aes128_gcm_open(b(16), b(16), b(20), b(0))",
            "crypto.aes128_gcm_open: a GCM nonce is 12 bytes, got 16",
        ),
        (
            "chacha20_poly1305_seal(b(16), b(12), b(1), b(0))",
            "crypto.chacha20_poly1305_seal: the key is 32 bytes, got 16",
        ),
        (
            "chacha20_poly1305_open(b(32), b(24), b(20), b(0))",
            "crypto.chacha20_poly1305_open: the nonce is 12 bytes, got 24",
        ),
        (
            "xchacha20_poly1305_seal(b(32), b(12), b(1), b(0))",
            "crypto.xchacha20_poly1305_seal: the nonce is 24 bytes, got 12",
        ),
        (
            "xchacha20_poly1305_open(b(31), b(24), b(20), b(0))",
            "crypto.xchacha20_poly1305_open: the key is 32 bytes, got 31",
        ),
        (
            "x25519_public_key(b(31))",
            "crypto.x25519_public_key: a private key is 32 bytes, got 31",
        ),
        (
            "hkdf(crypto.Sha256, b(32), b(0), b(0), 8161)",
            "crypto.hkdf_expand: from 0 to 8160 bytes, got 8161",
        ),
        (
            "hkdf_expand(crypto.Sha512, b(64), b(0), -1)",
            "crypto.hkdf_expand: from 0 to 16320 bytes, got -1",
        ),
    ] {
        let out = run(
            &dir,
            &format!(
                "import crypto\n\nfn b(n: Int) -> Bytes {{\n  crypto.random_bytes(n)\n}}\n\nfn main() {{\n  let _ = crypto.{call}\n}}\n"
            ),
        );
        assert!(out.contains(message), "{call}: {out}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Two sides agree, a wrong public key is a failure.
#[test]
fn two_sides_agree_on_a_secret() {
    let dir = temp("agree");
    let out = run(
        &dir,
        r#"import crypto

fn shared(mine: Bytes, theirs: Bytes) -> String {
  match crypto.x25519_shared(mine, theirs) {
    ok(b) -> "{b.len()} bytes"
    err(Invalid) -> "invalid"
    err(e) -> e.message
  }
}

fn main() -> ! {
  let a = crypto.random_bytes(32)
  let b = crypto.random_bytes(32)
  let one = crypto.x25519_shared(a, crypto.x25519_public_key(b))
  let two = crypto.x25519_shared(b, crypto.x25519_public_key(a))
  print(one == two)
  print(shared(a, crypto.x25519_public_key(b)))
  print(shared(a, crypto.random_bytes(31)))
  let zeros: List[Byte] = List.filled(32, 0)
  let _ = crypto.x25519_shared(a, zeros.to_bytes()) catch e {
    print(e.message)
    a
  }
}
"#,
    );
    assert_eq!(
        out,
        "true\n32 bytes\ninvalid\ncrypto.x25519_shared: this public key gives the same secret to everyone\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

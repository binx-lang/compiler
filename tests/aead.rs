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
            "aes_ctr(b(20), b(16), b(1))",
            "crypto.aes_ctr: an AES key is 16, 24 or 32 bytes, got 20",
        ),
        (
            "aes_ctr(b(16), b(12), b(1))",
            "crypto.aes_ctr: the counter is 16 bytes, got 12",
        ),
        (
            "chacha20(b(32), b(8), 0, b(1))",
            "crypto.chacha20: the nonce is 12 bytes, got 8",
        ),
        (
            "chacha20(b(32), b(12), 4_294_967_295, b(65))",
            "crypto.chacha20: blocks are numbered from 0 to 4294967295, got 65 bytes from block 4294967295",
        ),
        (
            "chacha20(b(32), b(12), -1, b(1))",
            "crypto.chacha20: blocks are numbered from 0 to 4294967295, got 1 bytes from block -1",
        ),
        (
            "poly1305(b(16), b(1))",
            "crypto.poly1305: the key is 32 bytes, got 16",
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

/// AES's counter mode, ChaCha20 and Poly1305 alone, with the numbers their
/// standards print, and how QUIC and SSH use them.
#[test]
fn the_parts_of_a_seal_give_the_standards_numbers() {
    let dir = temp("parts");
    let out = run(
        &dir,
        r#"import crypto

fn hex(text: String) -> Bytes {
  let digits = "0123456789abcdef"
  var out: List[Int] = []
  for i in 0..text.len() / 2 {
    let high = digits.find(text.slice(2 * i, 2 * i + 1)) ?? 0
    let low = digits.find(text.slice(2 * i + 1, 2 * i + 2)) ?? 0
    out.push(high * 16 + low)
  }
  Bytes.from_list(out) ?? "".to_bytes()
}

fn main() {
  // NIST SP 800-38A, F.5: the three sizes of key.
  let counter = hex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff")
  let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51")
  let keys = [
    "2b7e151628aed2a6abf7158809cf4f3c",
    "8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b",
    "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
  ]
  for key in keys {
    let hidden = crypto.aes_ctr(hex(key), counter, plain)
    print(hidden.hex(), crypto.aes_ctr(hex(key), counter, hidden) == plain)
  }

  // RFC 8439, 2.3.2 and 2.5.2.
  let key = hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
  let zeros = hex("00000000000000000000000000000000")
  print(crypto.chacha20(key, hex("000000090000004a00000000"), 1, zeros).hex())
  let once = hex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b")
  print(crypto.poly1305(once, "Cryptographic Forum Research Group".to_bytes()).hex())

  // RFC 9001, A.2 and A.5: how QUIC hides a packet's number.
  let sample = hex("d1b1c98dd7689fb8ec11d242b123dc9b")
  print(crypto.aes_ctr(hex("9f50449e04a0e810283a1e9933adedd2"), sample, zeros).slice(0, 5).hex())
  let hp = hex("25a282b9e82f06f21f488917a4fc8f1b73573685608597d0efcb076b0ab7a7a4")
  let other = hex("5e5cd55c41f69080575d7999c25a5bfb")
  print(crypto.chacha20(hp, other.slice(4, 16), other.uint32_le(0), zeros).slice(0, 5).hex())

  // Sealing is these three together: the first block makes Poly1305's key,
  // the data starts at the second.
  let nonce = crypto.random_bytes(12)
  let secret = crypto.random_bytes(32)
  for size in [0, 1, 63, 64, 65, 4_096, 100_001] {
    let data = crypto.random_bytes(size)
    let sealed = crypto.chacha20_poly1305_seal(secret, nonce, data, "".to_bytes())
    if crypto.chacha20(secret, nonce, 1, data) != sealed.slice(0, size) {
      print("ChaCha20 differs at {size} bytes")
    }
    // From the middle on, as from the beginning.
    let half = size / 128 * 64
    let whole = crypto.chacha20(secret, nonce, 7, data)
    if crypto.chacha20(secret, nonce, 7 + half / 64, data.slice(half, size)) != whole.slice(half, size) {
      print("ChaCha20 differs from the middle on at {size} bytes")
    }
  }

  // The last block there is.
  print(crypto.chacha20(secret, nonce, 4_294_967_295, zeros).len())
}
"#,
    );
    assert_eq!(
        out,
        "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdfftrue
1abc932417521ca24f2b0459fe7e6e0b090339ec0aa6faefd5ccc2c6f4ce8e94true
601ec313775789a5b7a7f504bbf3d228f443e3ca4d62b59aca84e990cacaf5c5true
10f1e7e4d13b5915500fdd1fa32071c4
a8061dc1305136c6c22b8baf0c0127a9
437b9aec36
aefefe7d03
16
"
    );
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

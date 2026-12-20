//! crypto.aes256_gcm_seal and crypto.aes256_gcm_open: the published test
//! vectors (NIST's GCM test cases 13 to 16, AES-256), opening what was
//! sealed, and what a changed byte, wrong extra data, a wrong key or a
//! short input give. Compiled with LLVM and with BinX's own code generator.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-aes-{name}-{}", std::process::id()));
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

const HEX: &str = r#"
fn hex(text: String) -> Bytes {
  let digits = "0123456789abcdef"
  var out: List[Int] = []
  var i = 0
  while i < text.len() {
    let hi = digits.find(text.slice(i, i + 1)) ?? 0
    let lo = digits.find(text.slice(i + 1, i + 2)) ?? 0
    out.push(hi * 16 + lo)
    i += 2
  }
  Bytes.from_list(out) ?? panic("bad hex")
}

fn opened(b: Bytes?) -> String {
  match b {
    some(x) -> x.hex()
    none -> "refused"
  }
}
"#;

/// Runs `body` in both back ends: the same output, which it returns.
fn run(dir: &Path, body: &str) -> Output {
    fs::write(dir.join("main.bx"), format!("import crypto\n{HEX}\n{body}")).unwrap();
    let mut outs = Vec::new();
    for llvm in [true, false] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        outs.push(c.output().unwrap());
    }
    assert_eq!(text(&outs[0]), text(&outs[1]), "the two back ends differ");
    outs.remove(0)
}

#[test]
fn published_vectors() {
    let dir = temp("vectors");
    let o = run(
        &dir,
        r#"fn main() {
  let zero = hex("0000000000000000000000000000000000000000000000000000000000000000")
  let iv0 = hex("000000000000000000000000")
  // Test case 13: nothing to encrypt, only a tag.
  print(crypto.aes256_gcm_seal(zero, iv0, "".to_bytes(), "".to_bytes()).hex())
  // Test case 14: 16 zero bytes.
  print(crypto.aes256_gcm_seal(zero, iv0, hex("00000000000000000000000000000000"), "".to_bytes()).hex())

  let key = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308")
  let iv = hex("cafebabefacedbaddecaf888")
  // Test case 15: 64 bytes, no extra data.
  let p15 = hex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255")
  print(crypto.aes256_gcm_seal(key, iv, p15, "".to_bytes()).hex())
  // Test case 16: 60 bytes, with extra data.
  let p16 = hex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39")
  let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2")
  let s16 = crypto.aes256_gcm_seal(key, iv, p16, aad)
  print(s16.hex())
  print(opened(crypto.aes256_gcm_open(key, iv, s16, aad)) == p16.hex())
}"#,
    );
    assert_eq!(
        text(&o),
        "530f8afbc74536b9a963b4f1c4cb738b\n\
         cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919\n\
         522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015adb094dac5d93471bdec1a502270e3cc6c\n\
         522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f66276fc6ece0f4e1768cddf8853bb2d551b\n\
         true\n"
    );
}

#[test]
fn anything_changed_is_refused() {
    let dir = temp("refused");
    let o = run(
        &dir,
        r#"fn main() {
  let key = crypto.random_bytes(32)
  let nonce = crypto.random_bytes(12)
  let sealed = crypto.aes256_gcm_seal(key, nonce, "Montréal, 42 rue Sainte-Catherine".to_bytes(), "order-42".to_bytes())
  print(opened(crypto.aes256_gcm_open(key, nonce, sealed, "order-42".to_bytes())) == "Montréal, 42 rue Sainte-Catherine".to_bytes().hex())

  // One bit of the data, of the tag, the extra data, the nonce or the key.
  var flipped: List[Int] = []
  for i in 0..sealed.len() {
    flipped.push(if i == 3 { sealed.byte(i) ^ 1 } else { sealed.byte(i) })
  }
  print(opened(crypto.aes256_gcm_open(key, nonce, Bytes.from_list(flipped) ?? sealed, "order-42".to_bytes())))
  // The tag's last byte, one bit flipped (replacing it with a fixed byte
  // would change nothing when the random tag already ends with that byte).
  var tag_changed: List[Int] = []
  for i in 0..sealed.len() {
    tag_changed.push(if i == sealed.len() - 1 { sealed.byte(i) ^ 1 } else { sealed.byte(i) })
  }
  print(opened(crypto.aes256_gcm_open(key, nonce, Bytes.from_list(tag_changed) ?? sealed, "order-42".to_bytes())))
  print(opened(crypto.aes256_gcm_open(key, nonce, sealed, "order-43".to_bytes())))
  print(opened(crypto.aes256_gcm_open(key, crypto.random_bytes(12), sealed, "order-42".to_bytes())))
  print(opened(crypto.aes256_gcm_open(crypto.random_bytes(32), nonce, sealed, "order-42".to_bytes())))
  // Shorter than a tag.
  print(opened(crypto.aes256_gcm_open(key, nonce, "short".to_bytes(), "".to_bytes())))
  // Two seals of the same text with different nonces differ.
  print(crypto.aes256_gcm_seal(key, crypto.random_bytes(12), "a".to_bytes(), "".to_bytes()) != crypto.aes256_gcm_seal(key, crypto.random_bytes(12), "a".to_bytes(), "".to_bytes()))
}"#,
    );
    assert_eq!(
        text(&o),
        "true\nrefused\nrefused\nrefused\nrefused\nrefused\nrefused\ntrue\n"
    );
}

#[test]
fn wrong_sizes_stop_the_program() {
    let dir = temp("sizes");
    for (body, want) in [
        (
            r#"fn main() { let _ = crypto.aes256_gcm_seal(crypto.random_bytes(16), crypto.random_bytes(12), "".to_bytes(), "".to_bytes()) }"#,
            "crypto.aes256_gcm_seal: an AES-256 key is 32 bytes, got 16",
        ),
        (
            r#"fn main() { let _ = crypto.aes256_gcm_open(crypto.random_bytes(32), crypto.random_bytes(8), "".to_bytes(), "".to_bytes()) }"#,
            "crypto.aes256_gcm_open: a GCM nonce is 12 bytes, got 8",
        ),
    ] {
        let o = run(&dir, body);
        assert!(!o.status.success());
        assert!(text(&o).contains(want), "{}", text(&o));
    }
}

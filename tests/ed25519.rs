//! crypto.sha512, crypto.hmac_sha512 and Ed25519 (crypto.ed25519_*): the
//! published test vectors (NIST, RFC 4231, RFC 8032), signatures OpenSSL
//! checks and OpenSSL signatures BinX checks, and what a wrong key,
//! message or signature gives. Compiled with LLVM and with BinX's own code
//! generator.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-ed25519-{name}-{}", std::process::id()));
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
"#;

/// Runs `body` (a main function using `hex`) in both back ends: the same
/// output, which it returns.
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

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// An OpenSSL that signs with Ed25519 (`pkeyutl -rawin`, OpenSSL 3 and
/// later). macOS's own `openssl` is LibreSSL, without it: Homebrew's is
/// used when it's there (as on GitHub's macOS runners).
fn openssl_bin() -> Option<String> {
    for bin in [
        "openssl",
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/opt/homebrew/opt/openssl/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl",
    ] {
        let ok = Command::new(bin)
            .args(["pkeyutl", "-help"])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stderr).contains("-rawin")
                    || String::from_utf8_lossy(&o.stdout).contains("-rawin")
            });
        if ok {
            return Some(bin.to_string());
        }
    }
    None
}

fn openssl(args: &[&str], dir: &Path) -> Vec<u8> {
    let bin = openssl_bin().expect("checked by the caller");
    let o = Command::new(bin)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "openssl {args:?}: {}", text(&o));
    o.stdout
}

#[test]
fn published_vectors() {
    let dir = temp("vectors");
    let o = run(
        &dir,
        r#"fn main() {
  // RFC 8032, section 7.1, tests 1 to 3.
  let s1 = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
  print(crypto.ed25519_public_key(s1).hex())
  print(crypto.ed25519_sign(s1, "".to_bytes()).hex())
  let s2 = hex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb")
  print(crypto.ed25519_public_key(s2).hex())
  print(crypto.ed25519_sign(s2, hex("72")).hex())
  let s3 = hex("c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7")
  print(crypto.ed25519_sign(s3, hex("af82")).hex())

  // NIST: SHA-512 of "abc" and of nothing.
  print(crypto.sha512("abc".to_bytes()).hex())
  print(crypto.sha512("".to_bytes()).hex())

  // RFC 4231, tests 1 and 2.
  print(crypto.hmac_sha512(hex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b"), "Hi There".to_bytes()).hex())
  print(crypto.hmac_sha512("Jefe".to_bytes(), "what do ya want for nothing?".to_bytes()).hex())
}
"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    let want = [
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
        "87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854",
        "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737",
    ];
    let got: Vec<&str> = std::str::from_utf8(&o.stdout).unwrap().lines().collect();
    assert_eq!(got, want);
}

/// A key made by OpenSSL: BinX's signature passes `openssl pkeyutl
/// -verify`, and OpenSSL's signature passes `crypto.ed25519_verify`; both
/// derive the same public key.
#[test]
fn agrees_with_openssl() {
    if openssl_bin().is_none() {
        skip(
            "openssl-3",
            "no OpenSSL 3 here (macOS's openssl is LibreSSL, which can't sign with Ed25519)",
        );
        return;
    }
    let dir = temp("openssl");
    openssl(
        &[
            "genpkey",
            "-algorithm",
            "ed25519",
            "-outform",
            "DER",
            "-out",
            "key.der",
        ],
        &dir,
    );
    let der = fs::read(dir.join("key.der")).unwrap();
    let seed = hexs(&der[der.len() - 32..]);
    let public_der = openssl(
        &[
            "pkey", "-inform", "DER", "-in", "key.der", "-pubout", "-outform", "DER",
        ],
        &dir,
    );
    let public = hexs(&public_der[public_der.len() - 32..]);
    let msg = "Montreal, 42 orders, $1 295.00 + QST";
    fs::write(dir.join("msg.txt"), msg).unwrap();
    let theirs = hexs(&openssl(
        &[
            "pkeyutl", "-sign", "-inkey", "key.der", "-keyform", "DER", "-rawin", "-in", "msg.txt",
        ],
        &dir,
    ));

    let o = run(
        &dir,
        &format!(
            r#"fn main() {{
  let seed = hex("{seed}")
  print(crypto.ed25519_public_key(seed).hex())
  print(crypto.ed25519_sign(seed, "{msg}".to_bytes()).hex())
  print(crypto.ed25519_verify(hex("{public}"), "{msg}".to_bytes(), hex("{theirs}")))
}}
"#
        ),
    );
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], public);
    assert_eq!(lines[2], "true");

    let sig: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&lines[1][i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    fs::write(dir.join("sig.bin"), sig).unwrap();
    let v = Command::new(openssl_bin().expect("checked above"))
        .args([
            "pkeyutl", "-verify", "-inkey", "key.der", "-keyform", "DER", "-rawin", "-in",
            "msg.txt", "-sigfile", "sig.bin",
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        v.status.success(),
        "OpenSSL rejects BinX's signature: {}",
        text(&v)
    );
}

/// Changed messages, keys and signatures, and wrong lengths, are all
/// `false`; a seed that isn't 32 bytes is a clear panic.
#[test]
fn wrong_inputs() {
    let dir = temp("wrong");
    let o = run(
        &dir,
        r#"fn main() {
  let seed = crypto.random_bytes(32)
  let other = crypto.random_bytes(32)
  let public_key = crypto.ed25519_public_key(seed)
  let msg = "pay 10".to_bytes()
  let sig = crypto.ed25519_sign(seed, msg)
  print(crypto.ed25519_verify(public_key, msg, sig))
  print(crypto.ed25519_verify(public_key, "pay 99".to_bytes(), sig))
  print(crypto.ed25519_verify(crypto.ed25519_public_key(other), msg, sig))
  print(crypto.ed25519_verify(public_key, msg, crypto.ed25519_sign(other, msg)))
  print(crypto.ed25519_verify(public_key.slice(0, 31), msg, sig))
  print(crypto.ed25519_verify(public_key, msg, sig.slice(0, 63)))
  print(crypto.ed25519_verify(public_key, msg, "".to_bytes()))
  print(crypto.ed25519_sign(seed, msg) == sig)
  print(crypto.ed25519_sign(seed.slice(0, 16), msg).len())
}
"#,
    );
    assert!(!o.status.success());
    let out = text(&o);
    assert!(
        out.starts_with("true\nfalse\nfalse\nfalse\nfalse\nfalse\nfalse\ntrue\n"),
        "{out}"
    );
    assert!(
        out.contains("crypto.ed25519_sign: an Ed25519 seed is 32 bytes, got 16"),
        "{out}"
    );

    let o = run(
        &dir,
        r#"fn main() {
  print(crypto.ed25519_public_key("short".to_bytes()).len())
}
"#,
    );
    assert!(!o.status.success());
    assert!(text(&o).contains("crypto.ed25519_public_key: an Ed25519 seed is 32 bytes, got 5"));
}

/// Points written in a way RFC 8032 (5.1.3) forbids, and keys of small
/// order: refused, as Wycheproof's cases 151 to 159 want or allow.
#[test]
fn odd_points_are_refused() {
    let dir = temp("points");
    let o = run(
        &dir,
        r#"
fn holds(key: String, signature: String) -> Bool {
  crypto.ed25519_verify(hex(key), "123400".to_bytes(), hex(signature))
}

fn main() {
  let key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
  let s = "c803ee1f2342aa96ff698a393d1ab5e66f3eda101d6d120b394c3fd32c117d0a"
  let ff = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
  let zero = "000000000000000000000000000000000000000000000000000000000000"

  // R is y = 1 with a sign, y = -1 with a sign, and y = 2^255 - 18.
  print(holds(key, "01{zero}80{s}"))
  print(holds(key, "ec{ff}ff{s}"))
  print(holds(key, "ee{ff}7f{s}"))

  // Keys for which one signature holds for every message: R = B * 0, s = 0.
  let nothing = "01{zero}00{zero}0000"
  for weak in ["01{zero}00", "ec{ff}7f", "00{zero}00", "00{zero}80",
    "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
    "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85",
    "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
    "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa"] {
    var any = false
    for i in 0..64 {
      any = any or crypto.ed25519_verify(hex(weak), "order {i}".to_bytes(), hex(nothing))
    }
    print(any)
  }

  // An ordinary key goes on working.
  let seed = crypto.random_bytes(32)
  let msg = "order 42".to_bytes()
  print(crypto.ed25519_verify(crypto.ed25519_public_key(seed), msg, crypto.ed25519_sign(seed, msg)))
}
"#,
    );
    assert_eq!(text(&o), format!("{}true\n", "false\n".repeat(11)));
    let _ = fs::remove_dir_all(&dir);
}

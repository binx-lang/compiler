//! ECDSA on P-256 (crypto.p256_*) and base64url (base64.url_encode,
//! base64.url_decode): every Project Wycheproof vector (DER and raw r||s
//! signatures), RFC 6979's deterministic signature, OpenSSL signing what
//! BinX checks and checking what BinX signs (PKCS#8 and SEC1 keys), JSON
//! Web Keys both ways, compressed points, and what wrong keys, points and
//! signatures give; and runtime/p256 against fiat-crypto and mbedTLS
//! (tests/p256/compare.c). Compiled with LLVM and with BinX's own code generator.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-p256-{name}-{}", std::process::id()));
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
/// output, which it returns. It must succeed.
fn run(dir: &Path, body: &str) -> String {
    let mut imports = String::new();
    for m in ["base64", "crypto", "fs"] {
        if body.contains(&format!("{m}.")) {
            imports.push_str(&format!("import {m}\n"));
        }
    }
    fs::write(dir.join("main.bx"), format!("{imports}{HEX}\n{body}")).unwrap();
    let mut outs = Vec::new();
    for llvm in [true, false] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        outs.push(text(&o));
    }
    assert_eq!(outs[0], outs[1], "the two back ends differ");
    outs.remove(0)
}

fn openssl_here() -> bool {
    Command::new("openssl")
        .args(["version"])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn openssl(args: &[&str], dir: &Path) -> Vec<u8> {
    let o = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "openssl {args:?}: {}", text(&o));
    o.stdout
}

const MSG: &str = "Montreal, 42 orders, $1 295.00 + QST";

/// A P-384 public key and an RSA one: keys, but not P-256 ones.
const P384_PUBLIC: &str = "-----BEGIN PUBLIC KEY-----
MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAEdp7uGmXOupAfp8r8Or8OxHXDIbSszsPu
hoqpGLUsX7S7TiJWVhbtmJpmytC4Bwh3ShdNU3VARMHlXqGGrmtTBEYbgQT5hCmI
S/fupqieN8cIlrA0KoMar9S810kn5BYX
-----END PUBLIC KEY-----
";

const RSA_PUBLIC: &str = "-----BEGIN PUBLIC KEY-----
MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDPPcu7GOrJAs7jNzqMIC1clDAt
UjY/EA3b1uis7+N9i0Nsy8cknPFxZOjpkEBC2b807zLalg/5JU2+WwZ5eiazkdm4
lkfyI8j7LxWRcYfsC+Jb3NYdtzkYTEl/oxp8kp9Wu+nLB2CxvhaMWLdwZ/QMGHOC
9DOIOWzP1PAeQ7wNEQIDAQAB
-----END PUBLIC KEY-----
";

/// Project Wycheproof's 746 P-256/SHA-256 vectors (tests/crypto): each
/// signature valid or not exactly as the vectors say.
#[test]
fn wycheproof_vectors() {
    let dir = temp("wycheproof");
    let vectors = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/crypto/p256_wycheproof.txt"
    ))
    .unwrap();
    fs::write(dir.join("vectors.txt"), &vectors).unwrap();
    let out = run(
        &dir,
        r##"fn bytes_of(field: String) -> Bytes {
  if field == "-" {
    return "".to_bytes()
  }
  hex(field)
}

fn main() -> ! {
  for line in fs.lines("vectors.txt") {
    if line.starts_with("#") or line.len() == 0 {
      continue
    }
    let f = line.split(" ")
    match crypto.p256_from_point(hex(f[3])) {
      ok(key) -> {
        let msg = bytes_of(f[4])
        let sig = bytes_of(f[5])
        let good = if f[0] == "der" { crypto.p256_verify_der(key, msg, sig) } else { crypto.p256_verify(key, msg, sig) }
        print("{f[0]} {f[1]} {good}")
      }
      err(e) -> print("{f[0]} {f[1]} {e.message}")
    }
  }
}
"##,
    );
    let mut want = Vec::new();
    for line in vectors
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split(' ').collect();
        want.push(format!("{} {} {}", f[0], f[1], f[2] == "valid"));
    }
    let got: Vec<&str> = out.lines().collect();
    assert_eq!(got.len(), 746);
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w, "Wycheproof vector");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// RFC 6979, A.2.5: P-256 with SHA-256, message "sample". The key comes in
/// as a JSON Web Key; the signature is the RFC's, every time.
#[test]
fn rfc6979_deterministic_signature() {
    let dir = temp("rfc6979");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let d = base64.url_encode(hex("c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721"))
  let x = base64.url_encode(hex("60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6"))
  let y = base64.url_encode(hex("7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"))
  let key = crypto.p256_from_jwk("\{\"kty\":\"EC\",\"crv\":\"P-256\",\"x\":\"{x}\",\"y\":\"{y}\",\"d\":\"{d}\"\}")
  print(key.starts_with("-----BEGIN PRIVATE KEY-----\n"))
  let sig = crypto.p256_sign(key, "sample".to_bytes())
  print(sig.hex())
  print(crypto.p256_sign(key, "sample".to_bytes()) == sig)
  let der = crypto.p256_sign_der(key, "sample".to_bytes())
  print(der.hex())
  let public_key = crypto.p256_public_key(key)
  print(crypto.p256_verify(public_key, "sample".to_bytes(), sig))
  print(crypto.p256_verify_der(public_key, "sample".to_bytes(), der))
  print(crypto.p256_verify(public_key, "test".to_bytes(), sig))
  print(crypto.p256_point(public_key).hex())
  print(crypto.p256_to_jwk(key))
  print(crypto.p256_to_jwk(public_key))
}
"#,
    );
    let r = "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716";
    let s = "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "true");
    assert_eq!(lines[1], format!("{r}{s}"));
    assert_eq!(lines[2], "true");
    // DER: SEQUENCE { INTEGER r, INTEGER s }, each with a leading zero
    // (their first byte is above 0x7f).
    assert_eq!(lines[3], format!("3046022100{r}022100{s}"));
    assert_eq!(&lines[4..7], ["true", "true", "false"]);
    assert_eq!(
        lines[7],
        "0460fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb67903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"
    );
    let x = "YP7UuiVanTHJYet0xjVtaMBJuJI7Yfps5mliLmDyn7Y";
    let y = "eQP-EAi4vJmkGunpVii8ZPLxsgwtfp9Rd6PClNRGIpk";
    let d = "ya-p2EW6dRZrXCFXZ7HWk05Qw9s26JsSe4piKxIPZyE";
    assert_eq!(
        lines[8],
        format!(r#"{{"kty":"EC","crv":"P-256","x":"{x}","y":"{y}","d":"{d}"}}"#)
    );
    assert_eq!(
        lines[9],
        format!(r#"{{"kty":"EC","crv":"P-256","x":"{x}","y":"{y}"}}"#)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// New keys: each signs and verifies, JWKs and points go both ways and
/// back to the same PEM, a compressed point gives the same key, and
/// randomized signatures (from other libraries) aren't needed to verify.
#[test]
fn keys_round_trip() {
    let dir = temp("round");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let key = crypto.p256_generate()
  let other = crypto.p256_generate()
  print(key != other)
  let public_key = crypto.p256_public_key(key)
  print(public_key.starts_with("-----BEGIN PUBLIC KEY-----\n") and public_key.ends_with("-----END PUBLIC KEY-----\n"))
  let msg = "{MSG}".to_bytes()
  let sig = crypto.p256_sign(key, msg)
  print(sig.len())
  print(crypto.p256_verify(public_key, msg, sig))
  print(crypto.p256_verify(crypto.p256_public_key(other), msg, sig))
  print(crypto.p256_verify_der(public_key, msg, crypto.p256_sign_der(key, msg)))

  // JWK, both ways.
  print(crypto.p256_from_jwk(crypto.p256_to_jwk(key)) == key)
  print(crypto.p256_from_jwk(crypto.p256_to_jwk(public_key)) == public_key)

  // Points, uncompressed and compressed (0x02 or 0x03 by y's parity, then x).
  let point = crypto.p256_point(public_key)
  print(point.len())
  print(crypto.p256_from_point(point) == public_key)
  let parity = Bytes.from_list([2 + point.byte(64) % 2]) ?? panic("bytes")
  print(crypto.p256_from_point(parity + point.slice(1, 33)) == public_key)
  let flipped = Bytes.from_list([3 - point.byte(64) % 2]) ?? panic("bytes")
  print(crypto.p256_from_point(flipped + point.slice(1, 33)) == public_key)

  // The public key of a public key is itself.
  print(crypto.p256_point(crypto.p256_from_point(point)) == point)
}
"#
        .replace("{MSG}", MSG)
        .as_str(),
    );
    assert_eq!(
        out,
        "true\ntrue\n64\ntrue\nfalse\ntrue\ntrue\ntrue\n65\ntrue\ntrue\nfalse\ntrue\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Wrong keys (RSA, P-384, Ed25519, a public key where a private one goes,
/// garbage) are Invalid with a clear message; malformed signatures and
/// points are false or Invalid, never a crash.
#[test]
fn wrong_inputs() {
    let dir = temp("wrong");
    let body = r#"fn show(label: String, r: String!) {
  match r {
    ok(v) -> print("{label}: ok {v.len()}")
    err(e) -> print("{label}: {e.message}")
  }
}

fn show_bytes(label: String, r: Bytes!) {
  match r {
    ok(v) -> print("{label}: ok {v.len()}")
    err(e) -> print("{label}: {e.message}")
  }
}

fn main() -> ! {
  let rsa = "RSA_PUBLIC"
  let p384 = "P384_PUBLIC"
  let key = crypto.p256_generate()
  let public_key = crypto.p256_public_key(key)
  let msg = "{MSG}".to_bytes()
  let sig = crypto.p256_sign(key, msg)
  let der = crypto.p256_sign_der(key, msg)

  show("public of garbage", crypto.p256_public_key("garbage"))
  show("public of a public key", crypto.p256_public_key(public_key))
  show_bytes("sign with garbage", crypto.p256_sign("garbage", msg))
  show_bytes("sign with a public key", crypto.p256_sign(public_key, msg))
  show_bytes("sign_der with garbage", crypto.p256_sign_der("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n", msg))
  show_bytes("point of RSA", crypto.p256_point(rsa))
  show_bytes("point of P-384", crypto.p256_point(p384))
  show_bytes("point of a private key", crypto.p256_point(key))
  show("from 64 bytes", crypto.p256_from_point(crypto.random_bytes(64)))
  show("from nothing", crypto.p256_from_point("".to_bytes()))
  let zero = Bytes.from_list([4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) ?? panic("bytes")
  show("from off the curve", crypto.p256_from_point(zero))
  show("jwk of garbage", crypto.p256_to_jwk("garbage"))
  show("jwk of a bad private key", crypto.p256_to_jwk("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n"))
  show("jwk of RSA", crypto.p256_to_jwk(rsa))

  print(crypto.p256_verify(rsa, msg, sig))
  print(crypto.p256_verify(p384, msg, sig))
  print(crypto.p256_verify("garbage", msg, sig))
  print(crypto.p256_verify(public_key, msg, sig.slice(0, 63)))
  print(crypto.p256_verify(public_key, msg, sig + sig.slice(0, 1)))
  print(crypto.p256_verify(public_key, msg, "".to_bytes()))
  print(crypto.p256_verify(public_key, msg, der))
  print(crypto.p256_verify_der(public_key, msg, sig))
  print(crypto.p256_verify_der(public_key, msg, der.slice(0, der.len() - 1)))
  print(crypto.p256_verify_der(public_key, msg, der + der.slice(0, 1)))
  print(crypto.p256_verify_der(public_key, msg, "".to_bytes()))
  print(crypto.p256_verify(key, msg, sig))
  print(crypto.p256_verify(public_key, msg, sig))
}
"#
    .replace("RSA_PUBLIC", &RSA_PUBLIC.replace('\n', "\\n"))
    .replace("P384_PUBLIC", &P384_PUBLIC.replace('\n', "\\n"))
    .replace("{MSG}", MSG);
    let out = run(&dir, &body);
    let pem_err = "not a P-256 private key in PEM (an unencrypted PKCS#8 or SEC1 one)";
    let want = format!(
        "public of garbage: crypto.p256_public_key: {pem_err}
public of a public key: crypto.p256_public_key: {pem_err}
sign with garbage: crypto.p256_sign: {pem_err}
sign with a public key: crypto.p256_sign: {pem_err}
sign_der with garbage: crypto.p256_sign_der: {pem_err}
point of RSA: crypto.p256_point: not a P-256 public key in PEM
point of P-384: crypto.p256_point: not a P-256 public key in PEM
point of a private key: crypto.p256_point: not a P-256 public key in PEM
from 64 bytes: crypto.p256_from_point: not a point on P-256 (64 bytes)
from nothing: crypto.p256_from_point: not a point on P-256 (0 bytes)
from off the curve: crypto.p256_from_point: not a point on P-256 (65 bytes)
jwk of garbage: crypto.p256_to_jwk: not a P-256 public key in PEM
jwk of a bad private key: crypto.p256_to_jwk: {pem_err}
jwk of RSA: crypto.p256_to_jwk: not a P-256 public key in PEM
false
false
false
false
false
false
false
false
false
false
false
false
true
"
    );
    assert_eq!(out, want);
    let _ = fs::remove_dir_all(&dir);
}

/// p256_from_jwk refuses what isn't a P-256 JSON Web Key, a point off the
/// curve, a "d" that isn't a key or doesn't match "x" and "y".
#[test]
fn jwk_errors() {
    let dir = temp("jwk");
    let out = run(
        &dir,
        r#"fn jwk(kty: String, crv: String, x: String, y: String, d: String) -> String {
  let tail = if d.len() > 0 { ",\"d\":\"{d}\"" } else { "" }
  "\{\"kty\":\"{kty}\",\"crv\":\"{crv}\",\"x\":\"{x}\",\"y\":\"{y}\"{tail}\}"
}

fn show(label: String, text: String) {
  match crypto.p256_from_jwk(text) {
    ok(v) -> print("{label}: ok {v.slice(0, 16)}")
    err(e) -> print("{label}: {e.message}")
  }
}

fn main() -> ! {
  let key = crypto.p256_generate()
  let other = crypto.p256_generate()
  let point = crypto.p256_point(crypto.p256_public_key(key))
  let x = base64.url_encode(point.slice(1, 33))
  let y = base64.url_encode(point.slice(33, 65))
  let d_of_other = crypto.p256_to_jwk(other).split("\"d\":\"")[1].replace("\"\}", "")
  let zeros = base64.url_encode(hex("0000000000000000000000000000000000000000000000000000000000000000"))
  let order = base64.url_encode(hex("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551"))

  show("good public", jwk("EC", "P-256", x, y, ""))
  show("not JSON", "garbage")
  show("RSA", jwk("RSA", "P-256", x, y, ""))
  show("P-384", jwk("EC", "P-384", x, y, ""))
  show("x in standard base64", jwk("EC", "P-256", "+/" + x.slice(2, x.len()), y, ""))
  show("short y", jwk("EC", "P-256", x, y.slice(0, 20), ""))
  show("y not base64url", jwk("EC", "P-256", x, "!!" + y.slice(2, y.len()), ""))
  show("off the curve", jwk("EC", "P-256", x, zeros, ""))
  show("d not base64url", jwk("EC", "P-256", x, y, "@@@@"))
  show("d short", jwk("EC", "P-256", x, y, "AAAA"))
  show("d zero", jwk("EC", "P-256", x, y, zeros))
  show("d the order", jwk("EC", "P-256", x, y, order))
  show("d of another key", jwk("EC", "P-256", x, y, d_of_other))
}
"#,
    );
    let not_jwk = "crypto.p256_from_jwk: not a P-256 JSON Web Key (\"kty\" must be \"EC\" and \"crv\" \"P-256\")";
    let xy = "crypto.p256_from_jwk: \"x\" and \"y\" must be 32 bytes each, in base64url";
    let d32 = "crypto.p256_from_jwk: \"d\" must be 32 bytes, in base64url";
    let not_d = "crypto.p256_from_jwk: \"d\" isn't a P-256 private key";
    let want = format!(
        "good public: ok -----BEGIN PUBLI
not JSON: {not_jwk}
RSA: {not_jwk}
P-384: {not_jwk}
x in standard base64: {xy}
short y: {xy}
y not base64url: {xy}
off the curve: crypto.p256_from_jwk: not a point on P-256 (65 bytes)
d not base64url: {d32}
d short: {d32}
d zero: {not_d}
d the order: {not_d}
d of another key: crypto.p256_from_jwk: \"d\" doesn't match \"x\" and \"y\"
"
    );
    assert_eq!(out, want);
    let _ = fs::remove_dir_all(&dir);
}

/// OpenSSL both ways: it checks BinX's signatures with BinX's public key,
/// reads BinX's private key, and BinX signs with OpenSSL's keys (PKCS#8
/// and SEC1 "EC PRIVATE KEY"), derives the same public key, and checks
/// OpenSSL's signatures.
#[test]
fn agrees_with_openssl() {
    if !openssl_here() {
        skip("openssl", "no openssl here");
        return;
    }
    let dir = temp("openssl");
    fs::write(dir.join("msg.txt"), MSG).unwrap();

    // OpenSSL's keys: PKCS#8, and SEC1; their public keys; its signatures.
    openssl(
        &[
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-out",
            "pkcs8.pem",
        ],
        &dir,
    );
    openssl(
        &[
            "ecparam",
            "-name",
            "prime256v1",
            "-genkey",
            "-noout",
            "-out",
            "sec1.pem",
        ],
        &dir,
    );
    assert!(fs::read_to_string(dir.join("sec1.pem"))
        .unwrap()
        .contains("BEGIN EC PRIVATE KEY"));
    for k in ["pkcs8", "sec1"] {
        openssl(
            &[
                "pkey",
                "-in",
                &format!("{k}.pem"),
                "-pubout",
                "-out",
                &format!("{k}_pub.pem"),
            ],
            &dir,
        );
        openssl(
            &[
                "dgst",
                "-sha256",
                "-sign",
                &format!("{k}.pem"),
                "-out",
                &format!("{k}_theirs.der"),
                "msg.txt",
            ],
            &dir,
        );
    }

    let out = run(
        &dir,
        r#"fn main() -> ! {
  let msg = fs.read_bytes("msg.txt")
  for k in ["pkcs8", "sec1"] {
    let key = fs.read("{k}.pem")
    let theirs = fs.read("{k}_pub.pem")
    print(crypto.p256_public_key(key) == theirs)
    print(crypto.p256_verify_der(theirs, msg, fs.read_bytes("{k}_theirs.der")))
    fs.write_bytes("{k}_ours.der", crypto.p256_sign_der(key, msg))
  }
  let mine = crypto.p256_generate()
  fs.write("mine.pem", mine)
  fs.write("mine_pub.pem", crypto.p256_public_key(mine))
  fs.write_bytes("mine.der", crypto.p256_sign_der(mine, msg))
}
"#,
    );
    assert_eq!(out, "true\ntrue\ntrue\ntrue\n");

    for (public, sig) in [
        ("pkcs8_pub.pem", "pkcs8_ours.der"),
        ("sec1_pub.pem", "sec1_ours.der"),
        ("mine_pub.pem", "mine.der"),
    ] {
        let v = Command::new("openssl")
            .args([
                "dgst",
                "-sha256",
                "-verify",
                public,
                "-signature",
                sig,
                "msg.txt",
            ])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            v.status.success(),
            "OpenSSL rejects BinX's signature {sig}: {}",
            text(&v)
        );
    }
    // BinX's private key is PKCS#8 that OpenSSL reads, with the same public key.
    let theirs = openssl(&["pkey", "-in", "mine.pem", "-pubout"], &dir);
    assert_eq!(theirs, fs::read(dir.join("mine_pub.pem")).unwrap());
    let parsed = String::from_utf8(openssl(&["asn1parse", "-in", "mine.pem"], &dir)).unwrap();
    assert!(parsed.contains("prime256v1"), "{parsed}");
    let _ = fs::remove_dir_all(&dir);
}

/// base64url: no padding, `-` and `_`; padded or not on the way in; `+`,
/// `/` and other characters refused.
#[test]
fn base64url() {
    let dir = temp("base64url");
    let out = run(
        &dir,
        r#"fn show(text: String) {
  match base64.url_decode(text) {
    some(b) -> print("{text}: {b.hex()}")
    none -> print("{text}: none")
  }
}

fn main() {
  print(base64.url_encode(hex("fbff")))
  print(base64.url_encode(hex("fbffbf")))
  print(base64.url_encode("".to_bytes()))
  print(base64.url_encode("Montreal".to_bytes()))
  print(base64.encode(hex("fbff")))
  show("-_8")
  show("-_8=")
  show("-_-_")
  show("")
  show("TW9udHJlYWw")
  show("+_8")
  show("-/8")
  show("a")
  show("!!!!")
}
"#,
    );
    assert_eq!(
        out,
        "-_8\n-_-_\n\nTW9udHJlYWw\n+/8=\n-_8: fbff\n-_8=: fbff\n-_-_: fbffbf\n: \nTW9udHJlYWw: 4d6f6e747265616c\n+_8: none\n-/8: none\na: none\n!!!!: none\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "crypto.p256_generate()",
        "crypto.p256_public_key(",
        "crypto.p256_sign(",
        "crypto.p256_sign_der(",
        "crypto.p256_verify(",
        "crypto.p256_verify_der(",
        "crypto.p256_point(",
        "crypto.p256_from_point(",
        "crypto.p256_to_jwk(",
        "crypto.p256_from_jwk(",
        "base64.url_encode(",
        "base64.url_decode(",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

/// The `.S` files of a folder.
fn assembler(folder: &str) -> Vec<PathBuf> {
    fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(folder))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == "S"))
        .collect()
}

/// runtime/p256's arithmetic and signatures against fiat-crypto's proven
/// arithmetic and mbedTLS (tests/p256/compare.c), with a new seed each time.
#[test]
fn the_same_as_proven_arithmetic_and_as_mbedtls() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = temp("compare");
    let library = fs::read_dir(root.join("runtime/mbedtls/library"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == "c"));
    let o = Command::new("clang")
        .current_dir(root.join("runtime"))
        .args(["-O2", "-w", "-pthread", "-I.", "-I../tests/p256"])
        .args(["-Imbedtls/include", "-Imbedtls/library"])
        .arg("-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"")
        .arg("-DMLK_CONFIG_FILE=\"mlkem_config.h\"")
        .args(["../tests/p256/compare.c", "p256/ecdsa_any.c"])
        .arg("p256/p256_ecdsa.c")
        .arg("sha2/sha256_x86.c")
        .arg("sha2/sha1.c")
        .args(["tls_hybrid.c", "rsa/rsa_two.c", "rsa/rsa_public.c"])
        .args(["-Iaead/include", "-DBORINGSSL_PREFIX=bx", "aead/aead.c"])
        .args(assembler("runtime/aead/boringssl"))
        .arg("x25519/x25519.c")
        .args(assembler("runtime/x25519"))
        .args(["mlkem/mlkem.c", "mlkem/mlkem_asm.S"])
        .args(library)
        .arg("-o")
        .arg(dir.join("compare"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let o = Command::new(dir.join("compare"))
        .args(["1000000", "1000", &seed.to_string()])
        .output()
        .unwrap();
    assert_eq!(text(&o), "ok\n", "seed {seed}");
    let _ = fs::remove_dir_all(&dir);
}

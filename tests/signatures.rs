//! crypto's SHA-384, P-384 and RSA with a chosen hash and padding: Project
//! Wycheproof's vectors, RFC 6979's P-384 signatures, OpenSSL signing what
//! BinX checks and checking what BinX signs, JSON Web Keys, and what wrong
//! keys give. Compiled with LLVM and with BinX's own code generator.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-signatures-{name}-{}", std::process::id()));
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

/// Project Wycheproof's vectors (tests/crypto): each signature and HMAC
/// valid or not exactly as they say.
#[test]
fn wycheproof_vectors() {
    let dir = temp("wycheproof");
    let vectors = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/crypto/signatures_wycheproof.txt"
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

fn hash_named(bits: String) -> crypto.Hash {
  if bits == "256" {
    return crypto.Sha256
  }
  if bits == "384" {
    return crypto.Sha384
  }
  crypto.Sha512
}

fn main() -> ! {
  var keys: Map[String, String] = {}
  for line in fs.lines("vectors.txt") {
    if line.starts_with("#") or line.len() == 0 {
      continue
    }
    let f = line.split(" ")
    if f[0] == "key" {
      keys[f[1]] = f[2].replace("|", "\n").replace("_", " ") + "\n"
      continue
    }
    let hash = hash_named(f[1])
    let key = keys[f[4]] ?? ""
    let msg = bytes_of(f[5])
    let sig = bytes_of(f[6])
    let good = match f[0] {
      "der256" -> crypto.p256_verify_der_with(key, msg, sig, hash)
      "der384" -> crypto.p384_verify_der_with(key, msg, sig, hash)
      "raw384" -> crypto.p384_verify(key, msg, sig)
      "der521" -> crypto.p521_verify_der_with(key, msg, sig, hash)
      "raw521" -> crypto.p521_verify(key, msg, sig)
      "pkcs1" -> crypto.rsa_verify_with(key, msg, sig, hash)
      "pss" -> crypto.rsa_pss_verify(key, msg, sig, hash)
      "hmac" -> crypto.equal(crypto.hmac_sha384(bytes_of(f[4]), msg), sig)
      _ -> panic("unknown kind {f[0]}")
    }
    print("{f[0]} {f[1]} {f[2]} {good}")
  }
}
"##,
    );
    let want: Vec<String> = vectors
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("key "))
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            format!("{} {} {} {}", f[0], f[1], f[2], f[3] == "valid")
        })
        .collect();
    assert_eq!(want.len(), 4347);
    let got: Vec<&str> = out.lines().collect();
    assert_eq!(got, want);
    let _ = fs::remove_dir_all(&dir);
}

/// SHA-384 of FIPS 180's "abc", and RFC 6979 A.2.6's P-384 key: its public
/// point, and its signatures of "sample" and "test" with SHA-384.
#[test]
fn published_values() {
    let dir = temp("published");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  print(crypto.sha384("abc".to_bytes()).hex())
  let d = base64.url_encode(hex("6b9d3dad2e1b8c1c05b19875b6659f4de23c3b667bf297ba9aa47740787137d896d5724e4c70a825f872c9ea60d2edf5"))
  let x = base64.url_encode(hex("ec3a4e415b4e19a4568618029f427fa5da9a8bc4ae92e02e06aae5286b300c64def8f0ea9055866064a254515480bc13"))
  let y = base64.url_encode(hex("8015d9b72d7d57244ea8ef9ac0c621896708a59367f9dfb9f54ca84b3f1c9db1288b231c3ae0d4fe7344fd2533264720"))
  let key = crypto.p384_from_jwk("\{\"kty\":\"EC\",\"crv\":\"P-384\",\"x\":\"{x}\",\"y\":\"{y}\",\"d\":\"{d}\"\}")
  print(crypto.p384_sign(key, "sample".to_bytes()).hex())
  print(crypto.p384_sign(key, "test".to_bytes()).hex())
}
"#,
    );
    assert_eq!(
        out,
        "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7
94edbb92a5ecb8aad4736e56c691916b3f88140666ce9fa73d64c4ea95ad133c81a648152e44acf96e36dd1e80fabe4699ef4aeb15f178cea1fe40db2603138f130e740a19624526203b6351d0a3a94fa329c145786e679e7b82c71a38628ac8
8203b63d3c853e8d77227fb377bcf7b7b772e97892a80f36ab775d509d7a5feb0542a7f0812998da8f1dd3ca3cf023dbddd0760448d42d8a43af45af836fce4de8be06b485e9b61b827c2f13173923e06a739f040649a667bf3b828246baa5a5
"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// OpenSSL checks what BinX signs, and BinX what OpenSSL signs: P-384, and
/// RSA with each hash and both paddings.
#[test]
fn agrees_with_openssl() {
    if !openssl_here() {
        skip("openssl", "no openssl");
        return;
    }
    let dir = temp("openssl");
    fs::write(dir.join("data"), "Montreal, 42 orders").unwrap();
    openssl(&["genrsa", "-out", "rsa.pem", "2048"], &dir);
    openssl(
        &["rsa", "-in", "rsa.pem", "-pubout", "-out", "rsa_public.pem"],
        &dir,
    );
    let curve = "ec_paramgen_curve:P-384";
    openssl(
        &[
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            curve,
            "-out",
            "theirs.pem",
        ],
        &dir,
    );
    openssl(
        &[
            "pkey",
            "-in",
            "theirs.pem",
            "-pubout",
            "-out",
            "theirs_public.pem",
        ],
        &dir,
    );
    openssl(
        &[
            "dgst",
            "-sha384",
            "-sign",
            "theirs.pem",
            "-out",
            "theirs.sig",
            "data",
        ],
        &dir,
    );
    let pss = [
        "-sigopt",
        "rsa_padding_mode:pss",
        "-sigopt",
        "rsa_pss_saltlen:digest",
    ];
    for bits in ["256", "384", "512"] {
        let hash = format!("-sha{bits}");
        let out = format!("theirs{bits}");
        openssl(
            &["dgst", &hash, "-sign", "rsa.pem", "-out", &out, "data"],
            &dir,
        );
        let mut args = vec!["dgst", &hash, "-sign", "rsa.pem"];
        args.extend(pss);
        let out = format!("theirs_pss{bits}");
        args.extend(["-out", &out, "data"]);
        openssl(&args, &dir);
    }
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let data = fs.read_bytes("data")
  let theirs = fs.read("theirs_public.pem")
  print("{crypto.p384_verify_der(theirs, data, fs.read_bytes("theirs.sig"))}")
  print("{crypto.p384_public_key(fs.read("theirs.pem")) == theirs}")
  let key = crypto.p384_generate()
  fs.write("ours.pem", key)
  fs.write("ours_public.pem", crypto.p384_public_key(key))
  fs.write_bytes("ours.sig", crypto.p384_sign_der(key, data))
  let rsa = fs.read("rsa.pem")
  let shared = fs.read("rsa_public.pem")
  let names = ["256", "384", "512"]
  let hashes = [crypto.Sha256, crypto.Sha384, crypto.Sha512]
  for i in 0..3 {
    let n = names[i]
    let h = hashes[i]
    print("{crypto.rsa_verify_with(shared, data, fs.read_bytes("theirs{n}"), h)} {crypto.rsa_pss_verify(shared, data, fs.read_bytes("theirs_pss{n}"), h)}")
    fs.write_bytes("ours{n}", crypto.rsa_sign_with(rsa, data, h))
    fs.write_bytes("ours_pss{n}", crypto.rsa_pss_sign(rsa, data, h))
  }
  print("{crypto.rsa_sign_with(rsa, data, crypto.Sha256) == crypto.rsa_sign(rsa, data)}")
}
"#,
    );
    assert_eq!(out, "true\ntrue\ntrue true\ntrue true\ntrue true\ntrue\n");
    openssl(&["pkey", "-in", "ours.pem", "-check", "-noout"], &dir);
    openssl(
        &[
            "dgst",
            "-sha384",
            "-verify",
            "ours_public.pem",
            "-signature",
            "ours.sig",
            "data",
        ],
        &dir,
    );
    for bits in ["256", "384", "512"] {
        let hash = format!("-sha{bits}");
        let sig = format!("ours{bits}");
        openssl(
            &[
                "dgst",
                &hash,
                "-verify",
                "rsa_public.pem",
                "-signature",
                &sig,
                "data",
            ],
            &dir,
        );
        let mut args = vec!["dgst", &hash, "-verify", "rsa_public.pem"];
        args.extend(pss);
        let sig = format!("ours_pss{bits}");
        args.extend(["-signature", &sig, "data"]);
        openssl(&args, &dir);
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A 512-bit RSA key, made for these tests only.
const SHORT_RSA: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIBOQIBAAJBAJbDFUqH41vtxea22ZuHPb1wm/9VBFYkHDPYgqJbZmn8Qu3dLr0k
nnsqyq58h5h6KMydK4gnwTXXaZmMAq7HULsCAwEAAQJAfR6Obvpz8HlXAvDBjFgj
HzNz4+Y04SC63zRSxlfAmTfiZKXXqw8a82GvWxVJjD8/Q17qz7QIzZQN1Aq/Bt2U
UQIhAMVFQBlTsE0zjvnIsiQogWTajcOR+3z2NL7HlKyAkGqFAiEAw6U+El38LrOg
IiHpWxlmyIIYYFVxYzO0WT4MmMEs0j8CIFAp/ApOv+4fbZKDxCB9dVeOmN1IjXIS
ewyr/fa7p/QhAiAnAKUsMjJY+RQ+WbZUo+66oDzNz5rIJQGaHOWT+ka+LwIgamgK
nUNcXLrMadMvgHSulPvbrsvPm+Hp7f+zPVzTeqg=
-----END RSA PRIVATE KEY-----
";

/// P-384 keys through every form, and wrong keys and signatures: an error
/// that names the function, or false. A 512-bit RSA key is too short for
/// SHA-512.
#[test]
fn keys_and_wrong_inputs() {
    let dir = temp("wrong");
    let out = run(
        &dir,
        r##"fn why(result: String!) -> String {
  result catch e {
    e.message
  }
}

fn failed(result: Bytes!) -> String {
  let sig = result catch e {
    return e.message
  }
  "{sig.len()} bytes"
}

fn main() -> ! {
  let data = "Laval, 7 orders".to_bytes()
  let key = crypto.p384_generate()
  let shared = crypto.p384_public_key(key)
  let point = crypto.p384_point(shared)
  let odd = point.byte(96) % 2
  let short = (Bytes.from_list([2 + odd]) ?? "".to_bytes()) + point.slice(1, 49)
  print("{point.len()} {crypto.p384_from_point(point) == shared} {crypto.p384_from_point(short) == shared}")
  print("{crypto.p384_from_jwk(crypto.p384_to_jwk(key)) == key} {crypto.p384_from_jwk(crypto.p384_to_jwk(shared)) == shared}")
  let sig = crypto.p384_sign(key, data)
  let der = crypto.p384_sign_der(key, data)
  print("{sig.len()} {crypto.p384_verify(shared, data, sig)} {crypto.p384_verify_der(shared, data, der)}")
  print("{crypto.p384_verify(shared, data, der)} {crypto.p384_verify_der(shared, data, sig)} {crypto.p384_verify(key, data, sig)} {crypto.p384_verify(shared, "x".to_bytes(), sig)}")

  // The other curve's keys, and none at all.
  let other = crypto.p256_generate()
  print(why(crypto.p384_public_key(other)))
  print(failed(crypto.p384_sign(other, data)))
  print(failed(crypto.p384_sign_der("garbage", data)))
  print(failed(crypto.p384_point(crypto.p256_public_key(other))))
  print(why(crypto.p384_from_point(data)))
  print(why(crypto.p384_to_jwk("garbage")))
  print(why(crypto.p384_from_jwk(crypto.p256_to_jwk(other))))
  print(why(crypto.p384_from_jwk("\{\"kty\":\"EC\",\"crv\":\"P-384\",\"x\":\"AAAA\",\"y\":\"AAAA\"\}")))
  print(why(crypto.p256_public_key(key)))

  // RSA.
  print(failed(crypto.rsa_sign_with(key, data, crypto.Sha384)))
  print(failed(crypto.rsa_pss_sign("garbage", data, crypto.Sha256)))
  print(failed(crypto.rsa_sign_with(SHORT, data, crypto.Sha256)))
  print(failed(crypto.rsa_sign_with(SHORT, data, crypto.Sha512)))
  print(failed(crypto.rsa_pss_sign(SHORT, data, crypto.Sha512)))
  print("{crypto.rsa_verify_with(shared, data, sig, crypto.Sha384)} {crypto.rsa_pss_verify("garbage", data, sig, crypto.Sha384)}")
}

let SHORT = "@SHORT@"
"##
        .replace("@SHORT@", &SHORT_RSA.replace('\n', "\\n"))
        .as_str(),
    );
    assert_eq!(
        out,
        "97 true true
true true
96 true true
false false false false
crypto.p384_public_key: not a P-384 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p384_sign: not a P-384 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p384_sign_der: not a P-384 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p384_point: not a P-384 public key in PEM
crypto.p384_from_point: not a point on P-384 (15 bytes)
crypto.p384_to_jwk: not a P-384 public key in PEM
crypto.p384_from_jwk: not a P-384 JSON Web Key (\"kty\" must be \"EC\" and \"crv\" \"P-384\")
crypto.p384_from_jwk: \"x\" and \"y\" must be 48 bytes each, in base64url
crypto.p256_public_key: not a P-256 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.rsa_sign_with: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one), or too short for the hash
crypto.rsa_pss_sign: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one), or too short for the hash
64 bytes
crypto.rsa_sign_with: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one), or too short for the hash
crypto.rsa_pss_sign: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one), or too short for the hash
false false
"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// P-521, whose numbers take 66 bytes: RFC 6979 A.2.7's key and signatures,
/// keys through every form, OpenSSL both ways, and wrong keys.
#[test]
fn p521_in_every_form() {
    let dir = temp("p521");
    fs::write(dir.join("data"), "Montreal, 42 orders").unwrap();
    let theirs = openssl_here();
    if theirs {
        let curve = "ec_paramgen_curve:P-521";
        openssl(
            &[
                "genpkey",
                "-algorithm",
                "EC",
                "-pkeyopt",
                curve,
                "-out",
                "theirs.pem",
            ],
            &dir,
        );
        openssl(
            &[
                "pkey",
                "-in",
                "theirs.pem",
                "-pubout",
                "-out",
                "theirs_public.pem",
            ],
            &dir,
        );
        openssl(
            &[
                "dgst",
                "-sha512",
                "-sign",
                "theirs.pem",
                "-out",
                "theirs.sig",
                "data",
            ],
            &dir,
        );
    }
    let out = run(
        &dir,
        r#"fn why(result: String!) -> String {
  result catch e {
    e.message
  }
}

fn failed(result: Bytes!) -> String {
  let sig = result catch e {
    return e.message
  }
  "{sig.len()} bytes"
}

fn main() -> ! {
  let d = base64.url_encode(hex("@D"))
  let x = base64.url_encode(hex("@X"))
  let y = base64.url_encode(hex("@Y"))
  let known = crypto.p521_from_jwk("\{\"kty\":\"EC\",\"crv\":\"P-521\",\"x\":\"{x}\",\"y\":\"{y}\",\"d\":\"{d}\"\}")
  print(crypto.p521_sign(known, "sample".to_bytes()).hex())
  print(crypto.p521_sign(known, "test".to_bytes()).hex())

  let data = fs.read_bytes("data")
  let key = crypto.p521_generate()
  let shared = crypto.p521_public_key(key)
  let point = crypto.p521_point(shared)
  let odd = point.byte(132) % 2
  let short = (Bytes.from_list([2 + odd]) ?? "".to_bytes()) + point.slice(1, 67)
  print("{point.len()} {crypto.p521_from_point(point) == shared} {crypto.p521_from_point(short) == shared}")
  print("{crypto.p521_from_jwk(crypto.p521_to_jwk(key)) == key} {crypto.p521_from_jwk(crypto.p521_to_jwk(shared)) == shared}")
  let sig = crypto.p521_sign(key, data)
  let der = crypto.p521_sign_der(key, data)
  print("{sig.len()} {crypto.p521_verify(shared, data, sig)} {crypto.p521_verify_der(shared, data, der)}")
  print("{crypto.p521_verify(shared, data, der)} {crypto.p521_verify_der(shared, data, sig)} {crypto.p521_verify(shared, "x".to_bytes(), sig)}")
  fs.write("ours.pem", key)
  fs.write("ours_public.pem", shared)
  fs.write_bytes("ours.sig", der)

  let other = crypto.p384_generate()
  print(why(crypto.p521_public_key(other)))
  print(failed(crypto.p521_sign(other, data)))
  print(failed(crypto.p521_sign_der("garbage", data)))
  print(failed(crypto.p521_point(crypto.p384_public_key(other))))
  print(why(crypto.p521_from_point(data)))
  print(why(crypto.p521_from_jwk("\{\"kty\":\"EC\",\"crv\":\"P-521\",\"x\":\"AAAA\",\"y\":\"AAAA\"\}")))
  if fs.exists("theirs.pem") {
    let public_key = fs.read("theirs_public.pem")
    assert(crypto.p521_verify_der(public_key, data, fs.read_bytes("theirs.sig")), "OpenSSL's signature")
    assert(crypto.p521_public_key(fs.read("theirs.pem")) == public_key, "OpenSSL's key")
  }
}
"#
        .replace("@D", D521)
        .replace("@X", X521)
        .replace("@Y", Y521)
        .as_str(),
    );
    assert_eq!(
        out,
        format!(
            "{SAMPLE521}\n{TEST521}
133 true true
true true
132 true true
false false false
crypto.p521_public_key: not a P-521 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p521_sign: not a P-521 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p521_sign_der: not a P-521 private key in PEM (an unencrypted PKCS#8 or SEC1 one)
crypto.p521_point: not a P-521 public key in PEM
crypto.p521_from_point: not a point on P-521 (19 bytes)
crypto.p521_from_jwk: \"x\" and \"y\" must be 66 bytes each, in base64url
"
        )
    );
    if theirs {
        openssl(&["pkey", "-in", "ours.pem", "-check", "-noout"], &dir);
        openssl(
            &[
                "dgst",
                "-sha512",
                "-verify",
                "ours_public.pem",
                "-signature",
                "ours.sig",
                "data",
            ],
            &dir,
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

// RFC 6979, A.2.7: the key, and its signatures with SHA-512.
const D521: &str = "00fad06daa62ba3b25d2fb40133da757205de67f5bb0018fee8c86e1b68c7e75caa896eb32f1f47c70855836a6d16fcc1466f6d8fbec67db89ec0c08b0e996b83538";
const X521: &str = "01894550d0785932e00eaa23b694f213f8c3121f86dc97a04e5a7167db4e5bcd371123d46e45db6b5d5370a7f20fb633155d38ffa16d2bd761dcac474b9a2f5023a4";
const Y521: &str = "00493101c962cd4d2fddf782285e64584139c2f91b47f87ff82354d6630f746a28a0db25741b5b34a828008b22acc23f924faafbd4d33f81ea66956dfeaa2bfdfcf5";
const SAMPLE521: &str = "00c328fafcbd79dd77850370c46325d987cb525569fb63c5d3bc53950e6d4c5f174e25a1ee9017b5d450606add152b534931d7d4e8455cc91f9b15bf05ec36e377fa00617cce7cf5064806c467f678d3b4080d6f1cc50af26ca209417308281b68af282623eaa63e5b5c0723d8b8c37ff0777b1a20f8ccb1dccc43997f1ee0e44da4a67a";
const TEST521: &str = "013e99020abf5cee7525d16b69b229652ab6bdf2affcaef38773b4b7d08725f10cdb93482fdcc54edcee91eca4166b2a7c6265ef0ce2bd7051b7cef945babd47ee6d01fbd0013c674aa79cb39849527916ce301c66ea7ce8b80682786ad60f98f7e78a19ca69eff5c57400e3b3a0ad66ce0978214d13baf4e9ac60752f7b155e2de4dce3";

/// New RSA keys: of the size asked for, different each time, right for
/// OpenSSL, and their public half read by both.
#[test]
fn new_rsa_keys() {
    let dir = temp("rsa-keys");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let data = "Laval, 7 orders".to_bytes()
  fs.write_bytes("data", data)
  for bits in [2048, 2056, 3072] {
    let key = crypto.rsa_generate(bits)
    let shared = crypto.rsa_public_pem(key)
    let sig = crypto.rsa_sign(key, data)
    print("{bits} {sig.len() * 8} {crypto.rsa_verify(shared, data, sig)} {crypto.rsa_encrypt(shared, data).len() * 8}")
    fs.write("key{bits}.pem", key)
    fs.write("public{bits}.pem", shared)
    fs.write_bytes("sig{bits}", sig)
  }
  print("{crypto.rsa_generate(2048) == crypto.rsa_generate(2048)}")
  crypto.rsa_public_pem("garbage") catch e {
    print(e.message)
    return
  }
}
"#,
    );
    assert_eq!(
        out,
        "2048 2048 true 2048
2056 2056 true 2056
3072 3072 true 3072
false
crypto.rsa_public_pem: not an RSA private key in PEM, or its numbers don't belong together
"
    );
    if openssl_here() {
        for bits in ["2048", "2056", "3072"] {
            let (key, public) = (format!("key{bits}.pem"), format!("public{bits}.pem"));
            let sig = format!("sig{bits}");
            openssl(&["pkey", "-in", &key, "-check", "-noout"], &dir);
            openssl(
                &[
                    "dgst",
                    "-sha256",
                    "-verify",
                    &public,
                    "-signature",
                    &sig,
                    "data",
                ],
                &dir,
            );
            let text = openssl(&["pkey", "-in", &key, "-noout", "-text"], &dir);
            let text = String::from_utf8_lossy(&text).into_owned();
            assert!(text.contains(&format!("({bits} bit")), "{text}");
            assert!(text.contains("65537"), "{text}");
        }
    }

    // Sizes that are too small, too large, or odd.
    for bits in ["1024", "8200", "2050", "0", "-2048"] {
        let main =
            format!("import crypto\n\nfn main() {{\n  print(crypto.rsa_generate({bits}))\n}}\n");
        fs::write(dir.join("bad.bx"), main).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "bad.bx"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(!o.status.success());
        let want = format!("an RSA key has 2048 to 8192 bits, a multiple of 8, got {bits}");
        assert!(text(&o).contains(&want), "{}", text(&o));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Each function is in the standard library's docs.
#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    let library =
        fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/std/crypto.bx")).unwrap();
    let mut seen = 0;
    for line in library.lines().filter(|l| l.starts_with("fn ")) {
        let name = line[3..].split('(').next().unwrap();
        if ["sha384", "p384_", "p521_", "rsa_", "mlkem", "mldsa"]
            .iter()
            .any(|n| name.contains(n))
            || name.ends_with("_with")
        {
            assert!(
                docs.contains(&format!("crypto.{name}(")),
                "docs/stdlib.md doesn't mention crypto.{name}"
            );
            seen += 1;
        }
    }
    assert!(seen > 30, "{seen}");
}

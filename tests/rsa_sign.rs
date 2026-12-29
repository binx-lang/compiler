//! crypto.rsa_sign, crypto.rsa_verify, crypto.rsa_public_key and
//! crypto.hmac_md5: signatures equal to OpenSSL's byte for byte (PKCS#1
//! v1.5 is deterministic), with PKCS#8 and PKCS#1 keys, OpenSSL's
//! signatures checked, the public key as OpenSSL writes it, RFC 2202's
//! HMAC-MD5 vectors, and what wrong keys, data and signatures give.
//! Compiled with LLVM and with BinX's own code generator.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-rsa-sign-{name}-{}", std::process::id()));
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

/// Runs `body` in both back ends: the same output, which it returns.
fn run(dir: &Path, body: &str) -> String {
    // `fs` only where the program reads files: an unused import is an error.
    let fs_import = if body.contains("fs.") {
        "import fs\n"
    } else {
        ""
    };
    fs::write(
        dir.join("main.bx"),
        format!("import crypto\n{fs_import}\n{body}"),
    )
    .unwrap();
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

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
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

#[test]
fn agrees_with_openssl() {
    let dir = temp("openssl");
    // A PKCS#8 key ("PRIVATE KEY"), the same key as PKCS#1 ("RSA PRIVATE
    // KEY"), and its public key.
    openssl(
        &[
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
            "key.pem",
        ],
        &dir,
    );
    openssl(
        &["rsa", "-in", "key.pem", "-traditional", "-out", "key1.pem"],
        &dir,
    );
    openssl(
        &["pkey", "-in", "key.pem", "-pubout", "-out", "pub.pem"],
        &dir,
    );
    let pub_der = openssl(
        &["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"],
        &dir,
    );
    fs::write(dir.join("msg.txt"), MSG).unwrap();
    let theirs = openssl(
        &[
            "dgst", "-sha256", "-sign", "key.pem", "-out", "-", "msg.txt",
        ],
        &dir,
    );
    fs::write(dir.join("theirs.bin"), &theirs).unwrap();

    let out = run(
        &dir,
        &format!(
            r#"fn main() -> ! {{
  let key = fs.read("key.pem")?
  let key1 = fs.read("key1.pem")?
  let public = fs.read("pub.pem")?
  let msg = "{MSG}".to_bytes()
  let mine = crypto.rsa_sign(key, msg)?
  print(mine.hex())
  print(crypto.rsa_sign(key1, msg)?.hex())
  print(crypto.rsa_public_key(key)?.hex())
  print(crypto.rsa_public_key(key1)?.hex())
  print(crypto.rsa_verify(public, msg, fs.read_bytes("theirs.bin")?))
  print(crypto.rsa_verify(public, msg, mine))
  fs.write_bytes("mine.bin", mine)?
}}
"#
        ),
    );
    let lines: Vec<&str> = out.lines().collect();
    // PKCS#1 v1.5 is deterministic: the same bytes as OpenSSL's.
    assert_eq!(lines[0], hexs(&theirs), "{out}");
    assert_eq!(lines[1], hexs(&theirs), "{out}");
    assert_eq!(lines[2], hexs(&pub_der), "{out}");
    assert_eq!(lines[3], hexs(&pub_der), "{out}");
    assert_eq!(lines[4], "true", "{out}");
    assert_eq!(lines[5], "true", "{out}");

    let v = Command::new("openssl")
        .args([
            "dgst",
            "-sha256",
            "-verify",
            "pub.pem",
            "-signature",
            "mine.bin",
            "msg.txt",
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        v.status.success(),
        "OpenSSL rejects BinX's signature: {}",
        text(&v)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A changed message or signature, another key, or a key that isn't an
/// RSA one: false, or Invalid saying what it wants.
#[test]
fn wrong_inputs() {
    let dir = temp("wrong");
    for (name, alg) in [
        ("key.pem", "RSA"),
        ("other.pem", "RSA"),
        ("ed.pem", "ed25519"),
    ] {
        openssl(&["genpkey", "-algorithm", alg, "-out", name], &dir);
    }
    openssl(
        &["pkey", "-in", "key.pem", "-pubout", "-out", "pub.pem"],
        &dir,
    );
    openssl(
        &["pkey", "-in", "ed.pem", "-pubout", "-out", "edpub.pem"],
        &dir,
    );

    let out = run(
        &dir,
        r#"fn said(r: Bytes!) -> String {
  match r {
    ok(b) -> "{b.len()} bytes"
    err(e) -> e.message
  }
}

fn main() -> ! {
  let key = fs.read("key.pem")?
  let public = fs.read("pub.pem")?
  let msg = "order 42".to_bytes()
  let sig = crypto.rsa_sign(key, msg)?
  print(crypto.rsa_verify(public, "order 43".to_bytes(), sig))
  let other = crypto.rsa_sign(fs.read("other.pem")?, msg)?
  print(crypto.rsa_verify(public, msg, other))
  print(crypto.rsa_verify(public, msg, "short".to_bytes()))
  print(crypto.rsa_verify("not a key", msg, sig))
  print(crypto.rsa_verify(fs.read("edpub.pem")?, msg, sig))
  print(said(crypto.rsa_sign("not a key", msg)))
  print(said(crypto.rsa_sign(fs.read("ed.pem")?, msg)))
  print(said(crypto.rsa_sign(public, msg)))
  print(said(crypto.rsa_public_key(public)))
  print(said(crypto.rsa_sign(key, "".to_bytes())))
}
"#,
    );
    let want = "false\nfalse\nfalse\nfalse\nfalse\n\
crypto.rsa_sign: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one)\n\
crypto.rsa_sign: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one)\n\
crypto.rsa_sign: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one)\n\
crypto.rsa_public_key: not an RSA private key in PEM (an unencrypted PKCS#1 or PKCS#8 one), or its numbers don't belong together\n\
256 bytes\n";
    assert_eq!(out, want);
    let _ = fs::remove_dir_all(&dir);
}

/// A key with one bit of one of its numbers changed: asking for its public half refuses
/// it, whichever number it was, and the key as it was made is fine.
#[test]
fn a_key_whose_numbers_dont_belong_together() {
    let dir = temp("damaged");
    let made = [
        ["genrsa", "-out", "key.pem", "2048"].as_slice(),
        &[
            "rsa",
            "-in",
            "key.pem",
            "-traditional",
            "-outform",
            "DER",
            "-out",
            "key.der",
        ],
    ];
    for args in made {
        let o = Command::new("openssl")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
    }
    let out = run(
        &dir,
        r#"import base64

// Where each number of a PKCS#1 key begins, and its length: 0x02, the length, the bytes.
type Place {
  at: Int
  len: Int
}

fn places(der: Bytes) -> List[Place] {
  var found: List[Place] = []
  var at = 4 // the sequence around them
  while at < der.len() {
    var size = der.byte(at + 1)
    var head = 2
    if size > 128 {
      head += size - 128
      size = size == 129 ? der.byte(at + 2) : der.byte(at + 2) * 256 + der.byte(at + 3)
    }
    found.push(Place(at + head, size))
    at += head + size
  }
  found
}

fn pem(der: Bytes) -> String {
  "-----BEGIN RSA PRIVATE KEY-----\n{base64.encode(der)}\n-----END RSA PRIVATE KEY-----\n"
}

fn main() -> ! {
  let der = fs.read_bytes("key.der")?
  print(crypto.rsa_public_key(pem(der))?.len())
  let names = ["version", "n", "e", "d", "p", "q", "dp", "dq", "qinv"]
  let all = places(der)
  assert_eq(all.len(), 9)
  for i in 1..9 {
    let middle = all[i].at + all[i].len / 2
    let changed = der.slice(0, middle) + (Bytes.from_list([der.byte(middle) ^ 4]) ?? panic("a byte")) + der.slice(middle + 1, der.len())
    match crypto.rsa_public_key(pem(changed)) {
      ok(_) -> print("{names[i]}: taken")
      err(_) -> print("{names[i]}: refused")
    }
  }
}
"#,
    );
    let refused = ["n", "e", "d", "p", "q", "dp", "dq", "qinv"].map(|n| format!("{n}: refused\n"));
    assert_eq!(out, format!("294\n{}", refused.concat()));
    let _ = fs::remove_dir_all(&dir);
}

/// RFC 2202's HMAC-MD5 test cases 1, 2, 3 and 6 (a key longer than a block).
#[test]
fn hmac_md5_vectors() {
    let dir = temp("hmac");
    let out = run(
        &dir,
        r#"fn bytes_of(n: Int, b: Int) -> Bytes {
  var xs: List[Int] = []
  for i in 0..n {
    xs.push(b)
  }
  Bytes.from_list(xs) ?? panic("bad bytes")
}

fn main() {
  print(crypto.hmac_md5(bytes_of(16, 11), "Hi There".to_bytes()).hex())
  print(crypto.hmac_md5("Jefe".to_bytes(), "what do ya want for nothing?".to_bytes()).hex())
  print(crypto.hmac_md5(bytes_of(16, 170), bytes_of(50, 221)).hex())
  print(crypto.hmac_md5(bytes_of(80, 170), "Test Using Larger Than Block-Size Key - Hash Key First".to_bytes()).hex())
}
"#,
    );
    assert_eq!(
        out,
        "9294727a3638bb1c13f48ef8158bfc9d\n\
750c783e6ab0b503eaa86e310a5db738\n\
56be34521d144c88dbb8c733f0e8b3f6\n\
6b1ab7fe4bd7bf8f0b62e6ce61b9d0cd\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

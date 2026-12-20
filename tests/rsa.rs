//! crypto.rsa_encrypt: what BinX encrypts, OpenSSL decrypts with the private
//! key (OAEP with SHA-1, as MySQL expects), for both PEM forms of a public
//! key and the longest data the key allows; and clear failures for a key
//! that isn't one and data that's too long. Compiled with LLVM and with
//! BinX's own code generator.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-rsa-{name}-{}", std::process::id()));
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

fn tls(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/tls")
        .join(file)
}

fn run(dir: &Path, llvm: bool) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(["run", "main.bx"]).current_dir(dir);
    if !llvm {
        c.env("BINX_LLVM", "0");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// OpenSSL's decryption of `cipher` with the test server's private key.
fn openssl_decrypt(dir: &Path, cipher: &[u8]) -> Vec<u8> {
    let input = dir.join("cipher.bin");
    fs::write(&input, cipher).unwrap();
    let o = Command::new("openssl")
        .args(["pkeyutl", "-decrypt", "-inkey"])
        .arg(tls("server-rsa.key"))
        .args([
            "-pkeyopt",
            "rsa_padding_mode:oaep",
            "-pkeyopt",
            "rsa_oaep_md:sha1",
            "-in",
        ])
        .arg(&input)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    o.stdout
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

const PROGRAM: &str = r#"import crypto
import fs

fn main() -> ! {
  let spki = fs.read("key.pub")?
  let pkcs1 = fs.read("key-rsa.pub")?

  // A password, as MySQL sends it: XORed with the server's 20-byte nonce.
  let nul = Bytes.from_list([0]) ?? "".to_bytes()
  print(crypto.rsa_encrypt(spki, "p@ss:w/rd é".to_bytes() + nul)?.hex())
  print(crypto.rsa_encrypt(pkcs1, "Montréal".to_bytes())?.hex())

  // The longest a 2048-bit key takes: 256 - 42 bytes.
  let longest = Bytes.from_list(make(214)) ?? "".to_bytes()
  print(crypto.rsa_encrypt(spki, longest)?.hex())

  // Random padding: never the same twice.
  print(crypto.rsa_encrypt(spki, "x".to_bytes())? != crypto.rsa_encrypt(spki, "x".to_bytes())?)

  for bad in [spki.replace("A", "B"), "", fs.read("cert.pem")?] {
    match crypto.rsa_encrypt(bad, "x".to_bytes()) {
      ok(_) -> print("encrypted?!")
      err(e) -> print(e.message)
    }
  }
  let too_long = Bytes.from_list(make(215)) ?? "".to_bytes()
  match crypto.rsa_encrypt(spki, too_long) {
    ok(_) -> print("encrypted?!")
    err(e) -> print(e.message)
  }
}

fn make(n: Int) -> List[Int] {
  var out: List[Int] = []
  for i in 0..n {
    out.push(i % 256)
  }
  out
}
"#;

#[test]
fn openssl_reads_what_binx_encrypts() {
    for llvm in [true, false] {
        let dir = temp(if llvm { "llvm" } else { "own" });
        fs::write(dir.join("main.bx"), PROGRAM).unwrap();
        fs::copy(tls("server-rsa.pub"), dir.join("key.pub")).unwrap();
        fs::copy(tls("server-rsa.pem"), dir.join("cert.pem")).unwrap();

        // The same key in PKCS#1's form.
        let o = Command::new("openssl")
            .args(["rsa", "-pubin", "-RSAPublicKey_out", "-in"])
            .arg(tls("server-rsa.pub"))
            .arg("-out")
            .arg(dir.join("key-rsa.pub"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));

        let out = run(&dir, llvm);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 8, "{out}");

        assert_eq!(
            openssl_decrypt(&dir, &unhex(lines[0])),
            "p@ss:w/rd é\0".as_bytes()
        );
        assert_eq!(
            openssl_decrypt(&dir, &unhex(lines[1])),
            "Montréal".as_bytes()
        );
        let longest: Vec<u8> = (0..214).map(|i| i as u8).collect();
        assert_eq!(openssl_decrypt(&dir, &unhex(lines[2])), longest);
        assert_eq!(lines[3], "true");

        let refused =
            "crypto.rsa_encrypt: not an RSA public key in PEM, or the data is too long for it";
        assert_eq!(lines[4], format!("{refused} (1 bytes)"));
        assert_eq!(lines[5], format!("{refused} (1 bytes)"));
        assert_eq!(lines[6], format!("{refused} (1 bytes)"));
        assert_eq!(lines[7], format!("{refused} (215 bytes)"));
        let _ = fs::remove_dir_all(&dir);
    }
}

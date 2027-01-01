//! Cryptography that holds against quantum computers: ML-KEM and ML-DSA in
//! `crypto`, and the key exchange X25519MLKEM768 in TLS. Project Wycheproof's
//! vectors, every key exchange between two BinX programs, OpenSSL on the other
//! side, and a proxy that changes the handshake on its way.

mod skip;

use skip::skip;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-quantum-{name}-{}", std::process::id()));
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

/// Runs `src` in `dir` with LLVM and with BinX's own code generator, which
/// must say the same.
fn run(dir: &Path, src: &str) -> String {
    fs::write(dir.join("main.bx"), src).unwrap();
    let said = ["1", "0"].map(|llvm| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(dir);
        if llvm == "0" {
            c.env("BINX_LLVM", llvm);
        }
        text(&c.output().unwrap())
    });
    assert_eq!(said[0], said[1], "the two back ends differ");
    said[0].clone()
}

#[test]
fn wycheproof_vectors() {
    let dir = temp("vectors");
    fs::write(
        dir.join("vectors.txt"),
        include_str!("crypto/quantum_wycheproof.txt"),
    )
    .unwrap();
    let out = run(&dir, include_str!("crypto/quantum_vectors.bx"));
    assert_eq!(out, "191 right, 0 wrong\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn keys_secrets_and_signatures() {
    let dir = temp("api");
    let out = run(
        &dir,
        r#"import crypto

fn say(what: String, r: Bytes!) {
  match r {
    ok(b) -> print("{what}: {b.len()} bytes")
    err(e) -> print("{what}: {e.message}")
  }
}

fn kem() -> ! {
  let seed = crypto.random_bytes(64)
  let small = crypto.mlkem768_encapsulate(crypto.mlkem768_public_key(seed))
  let large = crypto.mlkem1024_encapsulate(crypto.mlkem1024_public_key(seed))
  print("{crypto.mlkem768_decapsulate(seed, small.ciphertext) == small.secret}")
  print("{crypto.mlkem768_decapsulate(crypto.mlkem768_private_key(seed), small.ciphertext) == small.secret}")
  print("{crypto.mlkem1024_decapsulate(seed, large.ciphertext) == large.secret}")
  print("{crypto.mlkem1024_decapsulate(crypto.mlkem1024_private_key(seed), large.ciphertext) == large.secret}")
  let again = crypto.mlkem768_encapsulate(crypto.mlkem768_public_key(seed))
  print("a new secret each time: {again.secret != small.secret}")
  let other = crypto.mlkem768_decapsulate(crypto.random_bytes(64), small.ciphertext)
  print("another key: {other.len()} bytes, the same secret: {other == small.secret}")

  let short = crypto.random_bytes(10)
  say("seed", crypto.mlkem768_public_key(short))
  say("seed", crypto.mlkem1024_private_key(short))
  say("private key", crypto.mlkem768_decapsulate(short, small.ciphertext))
  say("private key", crypto.mlkem768_decapsulate(crypto.random_bytes(2400), small.ciphertext))
  say("ciphertext", crypto.mlkem1024_decapsulate(seed, small.ciphertext))
  let _ = crypto.mlkem768_encapsulate(short) catch e {
    print(e.message)
    small
  }
}

fn dsa() -> ! {
  let seed = crypto.random_bytes(32)
  let msg = "order 42, Montreal".to_bytes()
  let invoice = "invoice".to_bytes()
  let zeros = Bytes.from_list([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) ?? msg

  let k44 = crypto.mldsa44_public_key(seed)
  let k65 = crypto.mldsa65_public_key(seed)
  let k87 = crypto.mldsa87_public_key(seed)
  let s44 = crypto.mldsa44_sign(crypto.mldsa44_private_key(seed), msg)
  let s65 = crypto.mldsa65_sign(crypto.mldsa65_private_key(seed), msg)
  let s87 = crypto.mldsa87_sign(crypto.mldsa87_private_key(seed), msg)
  print("{s44.len()} {s65.len()} {s87.len()}")
  print("{crypto.mldsa44_verify(k44, msg, s44)} {crypto.mldsa65_verify(k65, msg, s65)} {crypto.mldsa87_verify(k87, msg, s87)}")
  print("another message: {crypto.mldsa65_verify(k65, invoice, s65)}")
  print("another level: {crypto.mldsa65_verify(k65, msg, s44)} {crypto.mldsa65_verify(k44, msg, s65)}")
  print("random: {crypto.mldsa65_sign(seed, msg) != crypto.mldsa65_sign(seed, msg)}")

  let named = crypto.mldsa65_sign_with(seed, msg, invoice, zeros)
  print("the same with zeros: {named == crypto.mldsa65_sign_with(seed, msg, invoice, zeros)}")
  print("its context: {crypto.mldsa65_verify_with(k65, msg, named, invoice)}, none: {crypto.mldsa65_verify(k65, msg, named)}")

  let long = crypto.random_bytes(256)
  print("a long context: {crypto.mldsa44_verify_with(k44, msg, s44, long)}")
  say("context", crypto.mldsa44_sign_with(seed, msg, long, zeros))
  say("random part", crypto.mldsa87_sign_with(seed, msg, invoice, msg))
  say("private key", crypto.mldsa65_sign(msg, msg))
  say("seed", crypto.mldsa87_public_key(msg))
  say("seed", crypto.mldsa44_private_key(msg))
}

fn main() -> ! {
  kem()?
  dsa()?
}
"#,
    );
    assert_eq!(
        out,
        "\
true
true
true
true
a new secret each time: true
another key: 32 bytes, the same secret: false
seed: an ML-KEM seed is 64 bytes, got 10
seed: an ML-KEM seed is 64 bytes, got 10
private key: an ML-KEM-768 private key is its 64-byte seed or all its 2400 bytes, got 10
private key: these bytes aren't an ML-KEM-768 private key
ciphertext: an ML-KEM-1024 ciphertext is 1568 bytes, got 1088
an ML-KEM-768 public key is 1184 bytes, got 10
2420 3309 4627
true true true
another message: false
another level: false false
random: true
the same with zeros: true
its context: true, none: false
a long context: false
context: an ML-DSA context is at most 255 bytes, got 256
random part: the random part of an ML-DSA signature is 32 bytes, got 18
private key: an ML-DSA-65 private key is its 32-byte seed or all its 4032 bytes, got 18
seed: an ML-DSA seed is 32 bytes, got 18
seed: an ML-DSA seed is 32 bytes, got 18
"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ================================================================ TLS

/// `tls serve PORT` answers with the key exchange it saw; `tls ask PORT`
/// prints what the server answered and what it saw itself.
const PROGRAM: &str = r#"import os
import tls

fn main() -> ! {
  let args = os.args()
  let port = args[1].to_int() ?? 0
  if args[0] == "serve" {
    serve(port)?
  } else {
    ask(port)?
  }
}

fn serve(port: Int) -> ! {
  let l = tls.listen(port, "server.pem", "server.key")
  print("ready")
  while true {
    match l.accept() {
      some(c) -> {
        spawn answer(c)
      }
      none -> {}
    }
  }
}

fn answer(c: tls.Conn) {
  match c.read() {
    some(_) -> {
      let _ = c.write("server: {c.key_exchange()}\n")
    }
    none -> {}
  }
  c.close()
}

fn ask(port: Int) -> ! {
  let c = tls.connect_with("localhost", port, "ca.pem") catch e {
    print("failed: {e.message}")
    return
  }
  let _ = c.write("GET / HTTP/1.0\r\n\r\n")
  let answer = c.read() ?? "nothing"
  print("{answer.split("\n")[0]}, client: {c.key_exchange()}")
  c.close()
}
"#;

fn program(dir: &Path) -> PathBuf {
    for f in ["ca.pem", "server.pem", "server.key"] {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/tls")
            .join(f);
        fs::copy(from, dir.join(f)).unwrap();
    }
    fs::write(dir.join("tls.bx"), PROGRAM).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["build", "tls.bx", "-o", "tls"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    dir.join("tls")
}

/// A program that is stopped when the test ends, whatever happens.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(dir: &Path, port: u16, groups: &str) -> Running {
    let mut c = Command::new(dir.join("tls"))
        .args(["serve", &port.to_string()])
        .env("BINX_TLS_GROUPS", groups)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0; 6];
    let out = c.stdout.as_mut().unwrap();
    out.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready\n");
    Running(c)
}

fn ask(dir: &Path, port: u16, groups: &str) -> String {
    let o = Command::new(dir.join("tls"))
        .args(["ask", &port.to_string()])
        .env("BINX_TLS_GROUPS", groups)
        .current_dir(dir)
        .output()
        .unwrap();
    text(&o).trim().to_string()
}

/// What each side offers, and what they agree on. The middle ones ask again
/// (a HelloRetryRequest): the client's first guess isn't one the server has.
#[test]
fn both_sides_agree_on_the_key_exchange() {
    let dir = temp("agree");
    program(&dir);
    let cases = [
        ("", "", "X25519MLKEM768"),
        ("", "X25519", "X25519"),
        ("X25519", "", "X25519"),
        ("", "P-256", "P-256"),
        ("p-384", "x25519,P-384", "P-384"),
        ("P-256", "", "P-256"),
        ("X25519MLKEM768", "P-256,X25519MLKEM768", "X25519MLKEM768"),
        ("X25519", "X25519MLKEM768,P-256,X25519,X25519", "X25519"),
        ("P-256", "X25519MLKEM768,P-256", "P-256"),
    ];
    for (n, (server, client, agreed)) in cases.iter().enumerate() {
        let port = 24_420 + n as u16;
        let _server = serve(&dir, port, server);
        assert_eq!(
            ask(&dir, port, client),
            format!("server: {agreed}, client: {agreed}"),
            "server {server:?}, client {client:?}"
        );
    }

    let _server = serve(&dir, 24_440, "P-256");
    let said = ask(&dir, 24_440, "X25519MLKEM768");
    assert!(said.starts_with("failed: "), "{said}");

    let said = ask(&dir, 24_440, "X25519,P-999");
    assert!(
        said.contains("BINX_TLS_GROUPS has \"P-999\": the key exchanges are X25519MLKEM768, X25519, P-256 and P-384"),
        "{said}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// OpenSSL 3.5 and later has X25519MLKEM768 too: both ways, and TLS 1.2,
/// which never uses it.
#[test]
fn openssl_agrees() {
    let has = Command::new("openssl")
        .args(["list", "-kem-algorithms"])
        .output()
        .is_ok_and(|o| text(&o).contains("X25519MLKEM768"));
    if !has {
        skip(
            "openssl-mlkem",
            "this computer's OpenSSL doesn't have X25519MLKEM768",
        );
        return;
    }
    let dir = temp("openssl");
    program(&dir);

    let _server = serve(&dir, 24_441, "");
    for (args, agreed) in [
        (["-groups", "X25519MLKEM768"], "X25519MLKEM768"),
        (["-groups", "*X25519:*X25519MLKEM768"], "X25519MLKEM768"),
        (["-groups", "X25519"], "X25519"),
        (["-tls1_2", "-no_ticket"], "X25519"),
    ] {
        let mut c = Command::new("openssl")
            .args(["s_client", "-connect", "localhost:24441", "-CAfile"])
            .args(["ca.pem", "-quiet"])
            .args(args)
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        c.stdin.as_mut().unwrap().write_all(b"hello\n").unwrap();
        let said = text(&c.wait_with_output().unwrap());
        assert_eq!(said, format!("server: {agreed}\n"), "{args:?}");
    }

    for (n, (args, agreed)) in [
        (["-groups", "X25519MLKEM768"], "X25519MLKEM768"),
        (["-groups", "X25519"], "X25519"),
        (["-groups", "P-384"], "P-384"),
        (["-tls1_2", "-no_ticket"], "X25519"),
    ]
    .iter()
    .enumerate()
    {
        let port = 24_442 + n as u16;
        let _openssl = Running(
            Command::new("openssl")
                .args(["s_server", "-accept", &port.to_string(), "-www"])
                .args(["-cert", "server.pem", "-key", "server.key"])
                .args(args)
                .current_dir(&dir)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let started = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(started.elapsed() < Duration::from_secs(20), "no s_server");
            thread::sleep(Duration::from_millis(20));
        }
        let said = ask(&dir, port, "");
        assert!(
            said.ends_with(&format!("client: {agreed}")),
            "{args:?}: {said}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// One TLS record: its five bytes of head, then what they announce.
fn record(s: &mut TcpStream) -> Vec<u8> {
    let mut r = vec![0; 5];
    if s.read_exact(&mut r).is_err() {
        return Vec::new();
    }
    let mut body = vec![0; usize::from(r[3]) << 8 | usize::from(r[4])];
    s.read_exact(&mut body).unwrap();
    r.extend(body);
    r
}

fn find(all: &[u8], part: &[u8]) -> usize {
    let at = all.windows(part.len()).position(|w| w == part);
    at.expect("the key share is in the message")
}

type Change = fn(&mut Vec<u8>);

/// Passes one connection on to `to`, with the first message of each side changed.
fn proxy(from: u16, to: u16, hello: Change, answer: Change) {
    let l = TcpListener::bind(("127.0.0.1", from)).unwrap();
    thread::spawn(move || {
        let (mut client, _) = l.accept().unwrap();
        let mut server = TcpStream::connect(("127.0.0.1", to)).unwrap();
        let mut first = record(&mut client);
        hello(&mut first);
        server.write_all(&first).unwrap();
        let mut first = record(&mut server);
        if !first.is_empty() && first[0] == 22 {
            answer(&mut first);
        }
        let _ = client.write_all(&first);
        let (mut c, mut s) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        let up = thread::spawn(move || {
            let _ = std::io::copy(&mut c, &mut s);
            let _ = s.shutdown(std::net::Shutdown::Write);
        });
        let _ = std::io::copy(&mut server, &mut client);
        let _ = client.shutdown(std::net::Shutdown::Write);
        up.join().unwrap();
    });
}

/// runtime/mbedtls/binx.patch is what BinX adds to Mbed TLS, to put back
/// after an update: every line it adds is in the files.
#[test]
fn the_patch_is_what_was_changed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let patch = fs::read_to_string(root.join("runtime/mbedtls/binx.patch")).unwrap();
    let mut file = String::new();
    let mut lines = 0;
    for l in patch.lines() {
        if let Some(name) = l.strip_prefix("+++ b/") {
            file = fs::read_to_string(root.join(name)).unwrap();
        } else if let Some(added) = l.strip_prefix('+') {
            assert!(file.lines().any(|x| x == added), "{added}");
            lines += 1;
        }
    }
    let marked = Command::new("grep")
        .args(["-rlE", "BinX|bx_", "runtime/mbedtls/library"])
        .args(["runtime/mbedtls/include"])
        .current_dir(root)
        .output()
        .unwrap();
    let files = patch.lines().filter(|l| l.starts_with("+++ ")).count();
    assert_eq!(text(&marked).lines().count(), files);
    assert!(lines > 50, "{lines}");
}

/// Key shares changed on their way: the connection fails, on both sides,
/// and the server goes on with the next one.
#[test]
fn a_changed_key_share_fails() {
    const NOTHING: Change = |_| {};
    // The group's number, and the length of its share.
    const CLIENT: [u8; 4] = [0x11, 0xec, 0x04, 0xc0];
    const SERVER: [u8; 4] = [0x11, 0xec, 0x04, 0x60];
    const X25519: [u8; 4] = [0x00, 0x1d, 0x00, 0x20];

    let dir = temp("changed");
    program(&dir);
    let _server = serve(&dir, 24_450, "");
    let _curves = serve(&dir, 24_451, "X25519");

    let cases: [(&str, u16, Change, Change); 6] = [
        (
            "numbers too big for an ML-KEM key",
            24_450,
            |m| {
                let at = find(m, &CLIENT) + 4;
                m[at..at + 3].fill(0xff);
            },
            NOTHING,
        ),
        (
            "another ML-KEM key",
            24_450,
            |m| {
                let at = find(m, &CLIENT) + 4;
                m[at + 1180] ^= 1;
            },
            NOTHING,
        ),
        (
            "a client's share that is too short",
            24_450,
            |m| {
                // X25519's share, said to be X25519MLKEM768's.
                let both = find(m, &CLIENT);
                m[both..both + 2].fill(0x0a);
                let at = find(m, &X25519);
                m[at..at + 2].copy_from_slice(&CLIENT[..2]);
            },
            NOTHING,
        ),
        ("a changed ciphertext", 24_450, NOTHING, |m| {
            let at = find(m, &SERVER) + 4;
            m[at + 500] ^= 1;
        }),
        ("a changed X25519 half", 24_450, NOTHING, |m| {
            let at = find(m, &SERVER) + 4;
            m[at + 1088 + 5] ^= 1;
        }),
        ("a server's share that is too short", 24_451, NOTHING, |m| {
            let at = find(m, &X25519);
            m[at..at + 2].copy_from_slice(&SERVER[..2]);
        }),
    ];
    for (n, (what, to, hello, answer)) in cases.into_iter().enumerate() {
        let port = 24_452 + n as u16;
        proxy(port, to, hello, answer);
        let said = ask(&dir, port, "");
        assert!(said.starts_with("failed: "), "{what}: {said}");
    }

    proxy(24_460, 24_450, NOTHING, NOTHING);
    let good = "server: X25519MLKEM768, client: X25519MLKEM768";
    assert_eq!(ask(&dir, 24_460, ""), good, "through the proxy, unchanged");
    assert_eq!(ask(&dir, 24_450, ""), good);
    let _ = fs::remove_dir_all(&dir);
}

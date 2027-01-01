//! Password hashing and the older keyed hashes: crypto.argon2id (RFC 9106's
//! test vector), crypto.password_hash / password_verify /
//! password_needs_rehash (PHC strings that PHP's password_verify accepts,
//! and PHP's hashes BinX accepts), crypto.hmac_sha1 (RFC 2202) and
//! crypto.pbkdf2_sha512; malformed hashes, and a clear panic for every
//! wrong cost. Compiled with LLVM and with BinX's own code generator.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-argon2-{name}-{}", std::process::id()));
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

// `n` times the byte `b`.
fn times(b: Int, n: Int) -> Bytes {
  var out: List[Int] = []
  for _i in 0..n {
    out.push(b)
  }
  Bytes.from_list(out) ?? panic("bad byte")
}
"#;

fn source(body: &str) -> String {
    let mut imports = String::from("import crypto\n");
    for m in ["env", "fs"] {
        if body.contains(&format!("{m}.")) {
            imports.push_str(&format!("import {m}\n"));
        }
    }
    format!("{imports}{HEX}\n{body}")
}

/// Builds `body` with both back ends: the two programs.
fn build(dir: &Path, body: &str) -> [PathBuf; 2] {
    fs::write(dir.join("main.bx"), source(body)).unwrap();
    let mut exes = Vec::new();
    for (llvm, name) in [(true, "llvm"), (false, "own")] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["build", "main.bx", "-o", name]).current_dir(dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        exes.push(dir.join(name));
    }
    [exes[0].clone(), exes[1].clone()]
}

/// Runs `body` in both back ends: the same output, which it returns. It
/// must succeed.
fn run(dir: &Path, body: &str) -> String {
    let exes = build(dir, body);
    let outs: Vec<String> = exes
        .iter()
        .map(|exe| {
            let o = Command::new(exe).current_dir(dir).output().unwrap();
            assert!(o.status.success(), "{}", text(&o));
            text(&o)
        })
        .collect();
    assert_eq!(outs[0], outs[1], "the two back ends differ");
    outs[0].clone()
}

/// A PHP with Argon2id password hashes, if there is one.
fn php() -> bool {
    Command::new("php")
        .args(["-r", "echo defined('PASSWORD_ARGON2ID') ? 'yes' : 'no';"])
        .output()
        .is_ok_and(|o| o.stdout == b"yes")
}

#[test]
fn published_vectors() {
    let dir = temp("vectors");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  // RFC 9106, section 5.3: Argon2id.
  let costs = crypto.Argon2(memory_kib: 32, passes: 3, lanes: 4, len: 32, secret: times(3, 8), data: times(4, 12))
  print(crypto.argon2id(times(1, 32), times(2, 16), costs).hex())

  // RFC 2202, section 3: HMAC-SHA-1, tests 1 to 7.
  print(crypto.hmac_sha1(times(11, 20), "Hi There".to_bytes()).hex())
  print(crypto.hmac_sha1("Jefe".to_bytes(), "what do ya want for nothing?".to_bytes()).hex())
  print(crypto.hmac_sha1(times(170, 20), times(221, 50)).hex())
  print(crypto.hmac_sha1(hex("0102030405060708090a0b0c0d0e0f10111213141516171819"), times(205, 50)).hex())
  print(crypto.hmac_sha1(times(12, 20), "Test With Truncation".to_bytes()).hex())
  print(crypto.hmac_sha1(times(170, 80), "Test Using Larger Than Block-Size Key - Hash Key First".to_bytes()).hex())
  print(crypto.hmac_sha1(times(170, 80), "Test Using Larger Than Block-Size Key and Larger Than One Block-Size Data".to_bytes()).hex())

  // PBKDF2-HMAC-SHA-512, as Python's hashlib.pbkdf2_hmac computes it.
  print(crypto.pbkdf2_sha512("password".to_bytes(), "salt".to_bytes(), 1, 64).hex())
  print(crypto.pbkdf2_sha512("password".to_bytes(), "salt".to_bytes(), 4096, 64).hex())
  print(crypto.pbkdf2_sha512("Montreal QC".to_bytes(), "Laval-salt-1234".to_bytes(), 1000, 1).hex())
  print(crypto.pbkdf2_sha512("Montreal QC".to_bytes(), "Laval-salt-1234".to_bytes(), 1000, 100).hex())
}
"#,
    );
    let want = [
        "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659",
        "b617318655057264e28bc0b6fb378c8ef146be00",
        "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
        "125d7342b9ac11cd91a39af48aa17b4f63f175d3",
        "4c9007f4026250c6bc8414f9bf50c86c2d7235da",
        "4c1a03424b55e07fe7f27be1d58bb9324a9a5a04",
        "aa4ae5e15272d00e95705637ce8a3b55ed402112",
        "e8e99d0f45237d786d6bbaa7965c7808bbff1a91",
        "867f70cf1ade02cff3752599a3a53dc4af34c7a669815ae5d513554e1c8cf252c02d470a285a0501bad999bfe943c08f050235d7d68b1da55e63f73b60a57fce",
        "d197b1b33db0143e018b12f3d1d1479e6cdebdcc97c5c0f87f6902e072f457b5143f30602641b3d55cd335988cb36b84376060ecd532e039b742a239434af2d5",
        "f1",
        "f156b5fcb0d8298c15707d14c07c0440b298edaac6c423b5b51eb0ae93ac5feecadb979a3a5f03234cfdc6e5e61ff58d6f945dada71c754f341e435ea7b898fc85428e5ab83bd02001c18cb7fc52b2d3316ffe83c5310ca0bb77ba88f71afe2eadc9d011",
    ];
    assert_eq!(out.lines().collect::<Vec<_>>(), want);
    let _ = fs::remove_dir_all(&dir);
}

/// password_hash's text, password_verify with the right and wrong
/// passwords and secrets, password_needs_rehash, and false for every
/// malformed or foreign hash.
#[test]
fn password_hashes() {
    let dir = temp("passwords");
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let plain = crypto.Argon2()
  let h = crypto.password_hash("poutine-2026")
  print(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"))
  let parts = h.split("$")
  print("{parts.len()} {parts[4].len()} {parts[5].len()} {(parts[4] + parts[5]).contains("=")}")
  print(crypto.password_verify("poutine-2026", h, plain))
  print(crypto.password_verify("poutine-2027", h, plain))
  print(crypto.password_hash("poutine-2026") != h)
  print(crypto.password_needs_rehash(h, plain))
  print(crypto.password_needs_rehash(h, crypto.Argon2(memory_kib: 65536)))
  print(crypto.password_needs_rehash(h, crypto.Argon2(passes: 3)))
  print(crypto.password_needs_rehash(h, crypto.Argon2(lanes: 2)))
  print(crypto.password_needs_rehash(h, crypto.Argon2(len: 16)))
  print(crypto.password_needs_rehash("garbage", plain))

  // Other costs, and a secret (a "pepper") kept outside the database.
  let pepper = crypto.Argon2(memory_kib: 64, passes: 1, lanes: 2, len: 16, secret: "kept in the vault".to_bytes())
  let hp = crypto.password_hash_with("tourtiere", pepper)
  print(hp.starts_with("$argon2id$v=19$m=64,t=1,p=2$"))
  print(crypto.password_verify("tourtiere", hp, pepper))
  print(crypto.password_verify("tourtiere", hp, plain))
  print(crypto.password_needs_rehash(hp, pepper))

  // Malformed or foreign: false, never a crash.
  let salt = parts[4]
  let hash = parts[5]
  let bad = [
    "",
    "garbage",
    "$2y$10$abcdefghijklmnopqrstuuABCDEFGHIJKLMNOPQRSTUVWXYZ01234",
    "$argon2i$v=19$m=19456,t=2,p=1${salt}${hash}",
    "$argon2id$v=16$m=19456,t=2,p=1${salt}${hash}",
    "x$argon2id$v=19$m=19456,t=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1${salt}${hash}$",
    "$argon2id$v=19$m=19456,t=2${salt}${hash}",
    "$argon2id$v=19$x=19456,t=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,x=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,x=1${salt}${hash}",
    "$argon2id$v=19$m=lots,t=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=-2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=one${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1${salt}=${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1$!!!!${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1$${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1${salt}$",
    "$argon2id$v=19$m=19456,t=0,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=0${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=16777216${salt}${hash}",
    "$argon2id$v=19$m=7,t=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=4194305,t=2,p=1${salt}${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHk${hash}",
    "$argon2id$v=19$m=19456,t=2,p=1${salt}$YWJj",
  ]
  for b in bad {
    print(crypto.password_verify("poutine-2026", b, plain))
  }
}
"#,
    );
    let mut want = String::from(
        "true\n6 22 43 false\ntrue\nfalse\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\nfalse\nfalse\n",
    );
    for _ in 0..25 {
        want.push_str("false\n");
    }
    assert_eq!(out, want);
    let _ = fs::remove_dir_all(&dir);
}

/// PHP's password_verify accepts BinX's hashes, and BinX's password_verify
/// accepts PHP's (its default costs, and OWASP's that BinX uses).
#[test]
fn agrees_with_php() {
    if !php() {
        skip("php-argon2", "no PHP with PASSWORD_ARGON2ID here");
        return;
    }
    let dir = temp("php");
    let php_hash = |options: &str| -> String {
        let o = Command::new("php")
            .args([
                "-r",
                &format!("echo password_hash('poutine-2026', PASSWORD_ARGON2ID, {options});"),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        String::from_utf8(o.stdout).unwrap()
    };
    let theirs_default = php_hash("[]");
    let theirs_owasp = php_hash("['memory_cost' => 19456, 'time_cost' => 2, 'threads' => 1]");
    fs::write(
        dir.join("theirs.txt"),
        format!("{theirs_default}\n{theirs_owasp}\n"),
    )
    .unwrap();
    let out = run(
        &dir,
        r#"fn main() -> ! {
  let costs = crypto.Argon2()
  for h in fs.lines("theirs.txt") {
    print("{crypto.password_verify("poutine-2026", h, costs)} {crypto.password_verify("poutine-2027", h, costs)} {crypto.password_needs_rehash(h, costs)}")
  }
  fs.write("ours.txt", crypto.password_hash("poutine-2026") + "\n" + crypto.password_hash_with("poutine-2026", crypto.Argon2(memory_kib: 65536, passes: 4)))
}
"#,
    );
    assert_eq!(out, "true false true\ntrue false false\n");
    let ours = fs::read_to_string(dir.join("ours.txt")).unwrap();
    for h in ours.lines() {
        for (password, want) in [("poutine-2026", "yes"), ("poutine-2027", "no")] {
            let o = Command::new("php")
                .args([
                    "-r",
                    "echo password_verify($argv[1], $argv[2]) ? 'yes' : 'no';",
                    password,
                    h,
                ])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&o.stdout),
                want,
                "PHP on {h}: {}",
                text(&o)
            );
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Each wrong cost stops the program with a message that says what's
/// allowed and what was given.
#[test]
fn wrong_costs_panic() {
    let dir = temp("panics");
    let exes = build(
        &dir,
        r#"fn main() -> ! {
  let pw = "x".to_bytes()
  let salt = times(2, 16)
  let c = env.get("CASE") ?? ""
  if c == "lanes0" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(lanes: 0)).len())
  } else if c == "lanes_many" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(lanes: 16_777_216)).len())
  } else if c == "memory_low" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(memory_kib: 15, lanes: 2)).len())
  } else if c == "memory_high" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(memory_kib: 4_194_305)).len())
  } else if c == "passes" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(passes: 0)).len())
  } else if c == "len_low" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(len: 3)).len())
  } else if c == "len_high" {
    print(crypto.argon2id(pw, salt, crypto.Argon2(len: 1025)).len())
  } else if c == "salt" {
    print(crypto.argon2id(pw, times(2, 7), crypto.Argon2()).len())
  } else if c == "hash_costs" {
    print(crypto.password_hash_with("x", crypto.Argon2(passes: 0)))
  } else if c == "pbkdf2_iterations" {
    print(crypto.pbkdf2_sha512(pw, salt, 0, 32).len())
  } else if c == "pbkdf2_iterations_high" {
    print(crypto.pbkdf2_sha512(pw, salt, 4_294_967_297, 32).len())
  } else if c == "pbkdf2_len_low" {
    print(crypto.pbkdf2_sha512(pw, salt, 1, 0).len())
  } else if c == "pbkdf2_len_high" {
    print(crypto.pbkdf2_sha512(pw, salt, 1, 1025).len())
  } else {
    // The limits themselves are fine.
    print(crypto.argon2id(pw, times(2, 8), crypto.Argon2(memory_kib: 16, passes: 1, lanes: 2, len: 4)).len())
    print(crypto.argon2id(pw, salt, crypto.Argon2(memory_kib: 8, passes: 1, lanes: 1, len: 1024)).len())
    print(crypto.pbkdf2_sha512(pw, salt, 1, 1024).len())
  }
}
"#,
    );
    let cases = [
        ("lanes0", "crypto.argon2id: lanes must be from 1 to 16777215, got 0"),
        ("lanes_many", "crypto.argon2id: lanes must be from 1 to 16777215, got 16777216"),
        ("memory_low", "crypto.argon2id: memory must be from 8 KiB per lane to 4 GiB (4194304 KiB), got 15 KiB"),
        ("memory_high", "crypto.argon2id: memory must be from 8 KiB per lane to 4 GiB (4194304 KiB), got 4194305 KiB"),
        ("passes", "crypto.argon2id: passes must be from 1 to 4294967295, got 0"),
        ("len_low", "crypto.argon2id: the length must be from 4 to 1024 bytes, got 3"),
        ("len_high", "crypto.argon2id: the length must be from 4 to 1024 bytes, got 1025"),
        ("salt", "crypto.argon2id: the salt must be at least 8 bytes, got 7"),
        ("hash_costs", "crypto.argon2id: passes must be from 1 to 4294967295, got 0"),
        ("pbkdf2_iterations", "crypto.pbkdf2_sha512: iterations must be from 1 to 4294967295, got 0"),
        ("pbkdf2_iterations_high", "crypto.pbkdf2_sha512: iterations must be from 1 to 4294967295, got 4294967297"),
        ("pbkdf2_len_low", "crypto.pbkdf2_sha512: the length must be from 1 to 1024 bytes, got 0"),
        ("pbkdf2_len_high", "crypto.pbkdf2_sha512: the length must be from 1 to 1024 bytes, got 1025"),
    ];
    for exe in &exes {
        for (case, message) in cases {
            let o = Command::new(exe).env("CASE", case).output().unwrap();
            assert!(!o.status.success(), "{case}: {}", text(&o));
            assert!(text(&o).contains(message), "{case}: {}", text(&o));
        }
        let o = Command::new(exe).output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(text(&o), "4\n1024\n1024\n");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// When the memory Argon2id asks for can't be had, argon2id is
/// Unavailable and password_verify false. Only where a limit can be set
/// on a program's memory (`ulimit -v`: Linux; macOS doesn't enforce it).
#[test]
fn unavailable_without_memory() {
    if !cfg!(target_os = "linux") {
        skip("ulimit-v", "needs `ulimit -v`, which only Linux enforces");
        return;
    }
    let dir = temp("memory");
    let exes = build(
        &dir,
        r#"fn main() {
  let costs = crypto.Argon2(memory_kib: 4_194_304, passes: 1)
  match crypto.argon2id("x".to_bytes(), times(2, 16), costs) {
    ok(b) -> print("got {b.len()} bytes")
    err(e) -> print(e.message)
  }
  let h = "$argon2id$v=19$m=4194304,t=1,p=1$c2FsdHNhbHRzYWx0$YWJjZGVmZ2hpamtsbW5vcA"
  print(crypto.password_verify("x", h, crypto.Argon2()))
}
"#,
    );
    for exe in &exes {
        let o = Command::new("sh")
            .args(["-c", "ulimit -v 1048576 && exec \"$0\""])
            .arg(exe)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(
            text(&o),
            "crypto.argon2id: couldn't get 4194304 KiB of memory\nfalse\n"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "crypto.argon2id(",
        "crypto.Argon2(",
        "crypto.password_hash(",
        "crypto.password_hash_with(",
        "crypto.password_verify(",
        "crypto.password_needs_rehash(",
        "crypto.hmac_sha1(",
        "crypto.pbkdf2_sha512(",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

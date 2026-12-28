//! SHA-256, SHA-384 and SHA-512: whole and piece by piece against the
//! system's own tools' answers, and the processor's instructions against
//! plain code (runtime/sha2, for Intel and AMD).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-sha2-{name}-{}", std::process::id()));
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

fn run(dir: &Path, src: &str) -> Output {
    fs::write(dir.join("main.bx"), src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(dir)
        .output()
        .unwrap()
}

/// Every length around the blocks' edges, cut in pieces of every kind.
#[test]
fn pieces_give_the_hash_of_the_whole() {
    let dir = temp("pieces");
    let src = r#"import crypto
import fs

fn whole(kind: crypto.Hash, data: Bytes) -> Bytes {
  match kind {
    Sha256 -> crypto.sha256(data)
    Sha384 -> crypto.sha384(data)
    Sha512 -> crypto.sha512(data)
  }
}

fn main() -> ! {
  var list: List[Int] = []
  for i in 0..1000 {
    list.push((i * 7 + i / 256) % 256)
  }
  let data = Bytes.from_list(list) ?? "".to_bytes()
  var checked = 0
  for kind in [crypto.Sha256, crypto.Sha384, crypto.Sha512] {
    for size in [0, 1, 55, 56, 63, 64, 65, 111, 112, 127, 128, 129, 1000] {
      let part = data.slice(0, size)
      for step in [1, 13, 64, 128, 1000] {
        var h = crypto.hasher(kind)
        var at = 0
        while at < size {
          let to = if at + step < size { at + step } else { size }
          h.add(part.slice(at, to))
          at = to
        }
        assert(h.done() == whole(kind, part), "{size} by {step}")
        checked += 1
      }
    }
  }
  print(checked)

  // `done` can be asked on the way, and a copy goes its own way.
  var h = crypto.hasher(crypto.Sha256)
  h.add("Mont".to_bytes())
  let middle = h.done()
  var other = h
  h.add("real".to_bytes())
  other.add("agne".to_bytes())
  print("{middle == crypto.sha256("Mont".to_bytes())} {h.done() == crypto.sha256("Montreal".to_bytes())} {other.done() == crypto.sha256("Montagne".to_bytes())}")

  // A file, and what `shasum` says of it.
  fs.write_bytes("data.bin", data)
  for name in ["256", "384", "512"] {
    let kind = if name == "256" { crypto.Sha256 } else if name == "384" { crypto.Sha384 } else { crypto.Sha512 }
    print(whole(kind, data).hex())
  }
}
"#;
    let o = run(&dir, src);
    let out = text(&o);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[..2], ["195", "true true true"], "{out}");
    for (i, bits) in ["256", "384", "512"].iter().enumerate() {
        let o = Command::new("openssl")
            .args(["dgst", &format!("-sha{bits}"), "-r", "data.bin"])
            .current_dir(&dir)
            .output()
            .expect("openssl");
        let theirs = text(&o);
        assert_eq!(
            Some(lines[2 + i]),
            theirs.split_whitespace().next(),
            "{bits}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// One put together by hand, with a state of another length, stops.
#[test]
fn a_made_up_state_is_refused() {
    let dir = temp("made-up");
    for (hash, last) in [
        ("Sha256", "h.add(\"x\".to_bytes())"),
        ("Sha256", "print(h.done().hex())"),
        ("Sha512", "h.add(\"x\".to_bytes())"),
        ("Sha512", "print(h.done().hex())"),
    ] {
        let o = run(
            &dir,
            &format!("import crypto\n\nfn main() {{\n  var h = crypto.Hasher(crypto.{hash}, \"short\".to_bytes())\n  {last}\n  print(h.state.len())\n}}\n"),
        );
        let out = text(&o);
        assert!(
            !o.status.success() && out.contains("a crypto.Hasher is made with crypto.hasher(...)"),
            "{out}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// runtime/sha2: a million random blocks both ways. A processor without the
/// instructions only has one way.
#[test]
fn the_processors_instructions_agree_with_plain_code() {
    let intel = cfg!(target_arch = "x86_64");
    let both = &["both the same\n", "plain only\n"][..];
    let sha256 = if intel {
        both
    } else {
        &["not for this processor\n"]
    };
    // (Every Apple Silicon has them.)
    let sha1 = if cfg!(target_os = "macos") {
        &both[..1]
    } else {
        both
    };
    for (file, fine) in [("compare.c", sha256), ("compare_sha1.c", sha1)] {
        compare(file, fine);
    }
}

fn compare(file: &str, fine: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = temp(file);
    let o = Command::new("clang")
        .current_dir(root.join("runtime"))
        .args(["-O2", "-Wall", "-Werror", "-I."])
        .args(["-Imbedtls/include", "-Imbedtls/library"])
        .arg("-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"")
        .arg(format!("../tests/sha2/{file}"))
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
        .arg(seed.to_string())
        .output()
        .unwrap();
    let said = text(&o);
    println!("{file}: {said}");
    assert!(
        o.status.success() && fine.contains(&said.as_str()),
        "{file}, seed {seed}: {said}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// SHA-1 of every length around the blocks' edges, as `openssl` says it, and
/// HMAC with the vectors of RFC 2202.
#[test]
fn sha1_is_what_others_say() {
    let dir = temp("sha1");
    let src = r#"import crypto
import fs

fn main() -> ! {
  var list: List[Int] = []
  for i in 0..1000 {
    list.push((i * 7 + i / 256) % 256)
  }
  let data = Bytes.from_list(list) ?? "".to_bytes()
  for size in [0, 1, 55, 56, 63, 64, 65, 119, 120, 128, 1000] {
    fs.write_bytes("{size}.bin", data.slice(0, size))
    print("{crypto.sha1(data.slice(0, size)).hex()} *{size}.bin")
  }
  print(crypto.hmac_sha1("Jefe".to_bytes(), "what do ya want for nothing?".to_bytes()).hex())
  let long = Bytes.from_list([0xaa]) ?? "".to_bytes()
  var key: List[Byte] = []
  for _i in 0..80 {
    key.append(long)
  }
  print(crypto.hmac_sha1(key.to_bytes(), "Test Using Larger Than Block-Size Key - Hash Key First".to_bytes()).hex())
}
"#;
    let out = text(&run(&dir, src));
    let (ours, macs) = out.split_at(out.len().saturating_sub(82));
    assert_eq!(
        macs,
        "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79\naa4ae5e15272d00e95705637ce8a3b55ed402112\n",
        "{out}"
    );
    let files = [0, 1, 55, 56, 63, 64, 65, 119, 120, 128, 1000].map(|n| format!("{n}.bin"));
    let o = Command::new("openssl")
        .args(["dgst", "-sha1", "-r"])
        .args(&files)
        .current_dir(&dir)
        .output()
        .expect("openssl");
    assert_eq!(ours, text(&o));
    let _ = fs::remove_dir_all(&dir);
}

//! What a server knows of an HTTPS visitor: `req.tls()`, and the JA4
//! fingerprint (runtime/ja4.c) against the example its authors publish
//! (github.com/FoxIO-LLC/ja4, technical_details/JA4.md).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CIPHERS: &[u16] = &[
    0x1301, 0x1302, 0x1303, 0xc02b, 0xc02f, 0xc02c, 0xc030, 0xcca9, 0xcca8, 0xc013, 0xc014, 0x009c,
    0x009d, 0x002f, 0x0035,
];
const EXTENSIONS: &[u16] = &[
    0x001b, 0x0000, 0x0033, 0x0010, 0x4469, 0x0017, 0x002d, 0x000d, 0x0005, 0x0023, 0x0012, 0x002b,
    0xff01, 0x000b, 0x000a, 0x0015,
];
const SIGNATURES: &[u16] = &[
    0x0403, 0x0804, 0x0401, 0x0503, 0x0805, 0x0501, 0x0806, 0x0601,
];

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-ja4-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn two(n: usize) -> [u8; 2] {
    (n as u16).to_be_bytes()
}

fn listed(codes: &[u16]) -> Vec<u8> {
    codes.iter().flat_map(|c| c.to_be_bytes()).collect()
}

/// What an extension holds, as a browser sends it.
fn extension(kind: u16, protocol: &[u8]) -> Vec<u8> {
    match kind {
        0x0000 => {
            let site = b"example.com";
            [&two(site.len() + 3), &[0u8][..], &two(site.len()), site].concat()
        }
        0x0010 => {
            let names = [&[protocol.len() as u8], protocol, b"\x08http/1.1"].concat();
            [&two(names.len())[..], &names].concat()
        }
        0x000d => [&two(2 * SIGNATURES.len())[..], &listed(SIGNATURES)].concat(),
        // GREASE, then TLS 1.3 and 1.2.
        0x002b => vec![6, 0x3a, 0x3a, 3, 4, 3, 3],
        _ => vec![0; 3],
    }
}

/// A ClientHello, in records of `piece` bytes.
fn hello(ciphers: &[u16], extensions: &[(u16, Vec<u8>)], piece: usize) -> Vec<u8> {
    let all: Vec<u8> = extensions
        .iter()
        .flat_map(|(k, v)| [&k.to_be_bytes()[..], &two(v.len()), v].concat())
        .collect();
    let body = [
        &[3, 3][..],
        &[0; 32],
        &[32],
        &[0; 32],
        &two(2 * ciphers.len()),
        &listed(ciphers),
        &[1, 0],
        &two(all.len()),
        &all,
    ]
    .concat();
    let message = [&[1, 0][..], &two(body.len()), &body].concat();
    message
        .chunks(piece)
        .flat_map(|p| [&[22, 3, 1][..], &two(p.len()), p].concat())
        .collect()
}

fn usual(protocol: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let kinds = EXTENSIONS.iter();
    kinds.map(|&k| (k, extension(k, protocol))).collect()
}

fn build(d: &Path) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = root.join("runtime/mbedtls");
    let exe = d.join("ja4");
    let o = Command::new("cc")
        .args([
            "-g",
            "-Wall",
            "-fsanitize=undefined",
            "-DMBEDTLS_CONFIG_FILE=\"config.h\"",
        ])
        .arg("-I")
        .arg(root.join("tests/ja4"))
        .arg("-I")
        .arg(root.join("runtime"))
        .arg("-I")
        .arg(lib.join("include"))
        .arg(root.join("tests/ja4/main.c"))
        .arg(root.join("runtime/ja4.c"))
        .arg(lib.join("library/sha256.c"))
        .arg(lib.join("library/platform_util.c"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

fn read(exe: &Path, bytes: &[u8], step: usize) -> String {
    let mut p = Command::new(exe)
        .arg(step.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(bytes).unwrap();
    let o = p.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stderr), "", "step {step}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn the_published_example() {
    let d = dir("example");
    let exe = build(&d);
    let want = "t13d1516h2_8daaf6152771_e5627efa2ab1|example.com|1";
    let plain = hello(CIPHERS, &usual(b"h2"), 16384);
    // GREASE counts for nothing, wherever it is.
    let ciphers = [&[0x2a2a][..], CIPHERS, &[0xfafa]].concat();
    let mut extensions = usual(b"h2");
    extensions.insert(0, (0x1a1a, vec![]));
    extensions.push((0xdada, vec![0]));
    let greased = hello(&ciphers, &extensions, 16384);
    let pieces = hello(&ciphers, &extensions, 37);
    for (bytes, steps) in [(&plain, [0, 5]), (&greased, [0, 1]), (&pieces, [0, 1])] {
        for step in steps {
            assert_eq!(read(&exe, bytes, step), want, "step {step}");
        }
    }

    // No signatures: the extensions by themselves.
    let mut without = usual(b"h2");
    without.retain(|(k, _)| *k != 0x000d);
    without.push((0x000d, vec![0, 0]));
    assert_eq!(
        read(&exe, &hello(CIPHERS, &without, 16384), 0),
        "t13d1516h2_8daaf6152771_6d807ffa2a79|example.com|1"
    );

    // The protocol's first and last characters, or those of its bytes.
    for (name, ends) in [
        (&b"http/1.1"[..], "h1"),
        (b"h", "hh"),
        (b"\xab", "ab"),
        (b"\x20", "20"),
        (b"\xab\xcd", "ad"),
        (b"\x20\x61", "21"),
        (b"\x30\xab", "3b"),
        (b"\x61\x20", "60"),
        (b"\x30\x31\xab\xcd", "3d"),
        (b"\x30\xab\xcd\x31", "01"),
        (b"", "00"),
    ] {
        let got = read(&exe, &hello(CIPHERS, &usual(name), 16384), 0);
        assert_eq!(&got[..10], format!("t13d1516{ends}"), "for {name:?}");
    }

    // Older, and nearly empty.
    assert_eq!(
        read(&exe, &hello(&[], &[], 16384), 0),
        "t12i000000_000000000000_000000000000||1"
    );
    for (version, shown) in [
        (0x0302u16, "11"),
        (0x0301, "10"),
        (0x0300, "s3"),
        (0x7f1c, "00"),
    ] {
        let [a, b] = version.to_be_bytes();
        let got = read(&exe, &hello(&[], &[(0x002b, vec![2, a, b])], 16384), 0);
        assert_eq!(&got[..3], format!("t{shown}"));
    }
    let many: Vec<u16> = (0..120).map(|n| 0xc000 + n).collect();
    let got = read(&exe, &hello(&many, &[], 16384), 0);
    assert!(got.starts_with("t12i990000_"), "{got}");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn messages_that_make_no_sense_give_nothing() {
    let d = dir("broken");
    let exe = build(&d);
    let good = hello(CIPHERS, &usual(b"h2"), 16384);
    // Cut anywhere: not whole yet.
    for n in [0, 1, 4, 5, 9, 60, 200, good.len() - 1] {
        assert_eq!(read(&exe, &good[..n], 0), "||0", "{n} bytes");
    }
    // Not TLS; another message; more than any client sends.
    assert_eq!(read(&exe, b"GET / HTTP/1.1\r\n\r\n", 0), "||1");
    let mut other = good.clone();
    other[5] = 2;
    assert_eq!(read(&exe, &other, 0), "||1");
    let mut endless = vec![22, 3, 1, 0x40, 0, 1, 0xff, 0xff, 0xff];
    endless.resize(60000, 0);
    assert_eq!(read(&exe, &endless, 0), "||1");
    // Every length in it made too long, one after another: never read past
    // its end (-fsanitize=undefined, and the text stays whole).
    for i in 9..good.len() {
        let mut bad = good.clone();
        bad[i] = 0xff;
        let got = read(&exe, &bad, 0);
        assert!(got.ends_with("|1") && got.len() < 330, "byte {i}: {got}");
    }
    fs::remove_dir_all(&d).unwrap();
}

const SERVER: &str = r#"import http
import time

fn about(req: http.Request) -> http.Response {
  match req.tls() {
    some(t) -> {
      let who = match t.certificate {
        some(c) -> "{c.subject}, from {c.issuer}, {c.serial.len() > 0}, {c.fingerprint.len()}, {c.valid_from.before(c.valid_until)}"
        none -> "nobody"
      }
      let known = t.fingerprint.len() == 36 and t.fingerprint.starts_with("t13d")
      http.text("{t.version} {t.cipher.starts_with("TLS1-3-")} {t.key_exchange} {t.server_name} {known} {t.protocol}; {who}; {req.secure} {req.url().scheme} {req.ip()}")
    }
    none -> http.text("plain {req.secure} {req.ip()}")
  }
}

fn secure(port: Int) {
  http.serve_tls_clients(port, "server.pem", "server.key", "client-ca.pem", about, http.Graceful(1)) catch e {
    print(e.message)
  }
}

fn plain(port: Int) {
  http.serve(port, about) catch e {
    print(e.message)
  }
}

fn main() -> ! {
  spawn secure(24310)
  spawn plain(24311)
  time.sleep(300)
  let c = http.with_ca("ca.pem").with_cert("client.pem", "client.key")
  print(c.get("https://localhost:24310/")?.body)
  print(http.get("http://127.0.0.1:24311/")?.body)
}
"#;

#[test]
fn a_server_sees_its_visitors_connection() {
    let d = dir("live");
    for name in [
        "server.pem",
        "server.key",
        "client-ca.pem",
        "ca.pem",
        "client.pem",
        "client.key",
    ] {
        fs::copy(Path::new("tests/tls").join(name), d.join(name)).unwrap();
    }
    fs::write(d.join("main.bx"), SERVER).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&d)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    println!("{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success());
    assert!(
        out.contains("TLS 1.3 true X25519MLKEM768 localhost true"),
        "{out}"
    );
    assert!(out.contains(", true, 64, true; true https "), "{out}");
    assert!(out.contains("plain false 127.0.0.1"), "{out}");
    fs::remove_dir_all(&d).unwrap();
}

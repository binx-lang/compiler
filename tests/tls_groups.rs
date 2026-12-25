//! The key exchanges an HTTPS client offers: X25519MLKEM768 (tests/quantum.rs),
//! X25519, P-256 and P-384, in this order. P-521 is in the library for `crypto.p521_*`, and is too slow to
//! offer: it would help someone overload a server.

use std::io::Read;
use std::net::TcpListener;
use std::process::Command;

fn number(b: &[u8]) -> usize {
    b.iter().fold(0, |n, x| n << 8 | *x as usize)
}

/// The groups in a ClientHello's supported_groups extension (number 10).
fn groups(hello: &[u8]) -> Vec<usize> {
    // The record's head (5), the message's (4), the version and random (34).
    let mut at = 43;
    at += 1 + number(&hello[at..at + 1]); // the session's id
    at += 2 + number(&hello[at..at + 2]); // the ciphers
    at += 1 + number(&hello[at..at + 1]); // the compressions
    at += 2; // the extensions' length
    loop {
        let kind = number(&hello[at..at + 2]);
        let len = number(&hello[at + 2..at + 4]);
        let body = &hello[at + 4..at + 4 + len];
        if kind == 10 {
            return body[2..].chunks(2).map(number).collect();
        }
        at += 4 + len;
    }
}

#[test]
fn https_offers_four_key_exchanges() {
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("binx-groups-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main = format!(
        "import http\n\nfn main() {{\n  let _ = http.timeout(20_000).get(\"https://localhost:{port}/\") catch _ {{\n    http.text(\"\")\n  }}\n}}\n"
    );
    std::fs::write(dir.join("main.bx"), main).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", "main.bx"])
        .current_dir(&dir)
        .env_remove("HTTPS_PROXY")
        .env_remove("https_proxy")
        .spawn()
        .unwrap();
    let (mut s, _) = l.accept().unwrap();
    let mut head = [0; 5];
    s.read_exact(&mut head).unwrap();
    let mut rest = vec![0; number(&head[3..5])];
    s.read_exact(&mut rest).unwrap();
    drop(s);
    let hello = [&head[..], &rest].concat();
    assert_eq!(groups(&hello), [0x11ec, 0x1d, 0x17, 0x18]);
    assert!(c.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}

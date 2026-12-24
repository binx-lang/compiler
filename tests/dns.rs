//! BinX's own name lookup on Linux (runtime/dns.c), against a name server
//! written here: an answer too long for a packet, which must be asked for
//! again over TCP; answers from someone else, which must be ignored; and
//! where the numbers of its queries come from. (macOS uses the system's.)
#![cfg(target_os = "linux")]

mod ports;
use ports::free_port;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

/// An answer to `query`, with `flags` (0x02: cut short) and these IPv4
/// addresses: 10.0.`net`.0, 10.0.`net`.1...
fn answer(query: &[u8], flags: u8, code: u8, net: u8, addresses: u16) -> Vec<u8> {
    let mut m = query.to_vec();
    m[2] = 0x81 | flags;
    m[3] = 0x80 | code;
    m[6..8].copy_from_slice(&addresses.to_be_bytes());
    for i in 0..addresses {
        // The question's name, type A, class IN, 60 seconds, 4 bytes.
        m.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        m.extend_from_slice(&[10, 0, net, i as u8]);
    }
    m
}

/// The first part of the name asked for, and whether it's for IPv4.
fn question(query: &[u8]) -> (String, bool) {
    let len = query[12] as usize;
    (
        String::from_utf8_lossy(&query[13..13 + len]).into_owned(),
        query[query.len() - 3] == 1,
    )
}

/// The name server. What it was asked: "udp name" or "tcp name", with the
/// query's number.
fn name_server(port: u16) -> Arc<Mutex<Vec<(String, u16)>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let udp = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    let tcp = TcpListener::bind(("127.0.0.1", port)).unwrap();

    let log = asked.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 1500];
        loop {
            let (n, from) = udp.recv_from(&mut buf).unwrap();
            let q = &buf[..n];
            let (name, v4) = question(q);
            let id = u16::from_be_bytes([q[0], q[1]]);
            log.lock().unwrap().push((format!("udp {name}"), id));
            let send = |m: Vec<u8>| udp.send_to(&m, from).unwrap();
            match name.as_str() {
                _ if !v4 => send(answer(q, 0, 0, 0, 0)),
                "short" => send(answer(q, 0, 0, 1, 2)),
                // Nothing fits, or only a part does.
                "long" | "tcp-says-no" | "slow-tcp" => send(answer(q, 0x02, 0, 0, 0)),
                "part" | "no-tcp" => send(answer(q, 0x02, 0, 2, 3)),
                "nothing-anywhere" => send(answer(q, 0x02, 0, 0, 0)),
                // Someone else's first: another number, another question.
                "forged" => {
                    let mut other = answer(q, 0, 0, 66, 1);
                    other[1] ^= 1;
                    send(other);
                    let mut other = answer(q, 0, 0, 66, 1);
                    other[13] = b'F' ^ 1;
                    send(other);
                    // Capitals don't count in names.
                    let mut own = answer(q, 0, 0, 3, 1);
                    own[13] = b'F';
                    send(own)
                }
                // A failure that leaves the question out.
                "refused" => send(vec![q[0], q[1], 0x81, 0x85, 0, 0, 0, 0, 0, 0, 0, 0]),
                _ => send(answer(q, 0, 3, 0, 0)),
            };
        }
    });

    let log = asked.clone();
    thread::spawn(move || {
        for s in tcp.incoming() {
            let mut s = s.unwrap();
            let mut len = [0u8; 2];
            s.read_exact(&mut len).unwrap();
            let mut q = vec![0; u16::from_be_bytes(len) as usize];
            s.read_exact(&mut q).unwrap();
            let (name, _) = question(&q);
            let id = u16::from_be_bytes([q[0], q[1]]);
            log.lock().unwrap().push((format!("tcp {name}"), id));
            let m = match name.as_str() {
                "long" | "part" => answer(&q, 0, 0, 4, 60),
                "slow-tcp" => answer(&q, 0, 0, 5, 1),
                "tcp-says-no" => answer(&q, 0, 3, 0, 0),
                _ => continue, // closes without an answer
            };
            let whole = [&(m.len() as u16).to_be_bytes()[..], &m].concat();
            if name == "slow-tcp" {
                for b in whole {
                    s.write_all(&[b]).unwrap();
                    thread::sleep(std::time::Duration::from_millis(5));
                }
            } else {
                s.write_all(&whole).unwrap();
            }
        }
    });
    asked
}

fn build(dir: &Path, port: u16) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let conf = dir.join("resolv.conf");
    fs::write(
        &conf,
        "nameserver 127.0.0.1\noptions timeout:2 attempts:1\n",
    )
    .unwrap();
    let exe = dir.join("lookup");
    let o = Command::new("cc")
        .args(["-O1", "-Wall", "-Wextra", "-Werror"])
        .arg(format!("-DBX_RESOLV_CONF=\"{}\"", conf.display()))
        .arg(format!("-DBX_DNS_PORT={port}"))
        .arg("-I")
        .arg(root.join("runtime"))
        .arg(root.join("tests/dns/lookup.c"))
        .arg(root.join("runtime/dns.c"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

#[test]
fn answers_are_whole_and_from_the_name_server() {
    let dir = std::env::temp_dir().join(format!("binx-dns-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    let asked = name_server(port);
    let exe = build(&dir, port);
    let lookup = |name: &str| {
        let o = Command::new(&exe).arg(name).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let many = |net: u8, n: u8| -> String { (0..n).map(|i| format!("10.0.{net}.{i}\n")).collect() };

    assert_eq!(lookup("short.test"), many(1, 2));
    // Cut short: all 60 come over TCP, not the 0 or 3 that fitted.
    assert_eq!(lookup("long.test"), many(4, 60));
    assert_eq!(lookup("part.test"), many(4, 60));
    assert_eq!(lookup("slow-tcp.test"), many(5, 1));
    assert_eq!(lookup("tcp-says-no.test"), "none: no such host\n");
    // No TCP there: what fitted is better than nothing.
    assert_eq!(lookup("no-tcp.test"), many(2, 3));
    let silent = "none: the name servers in /etc/resolv.conf didn't answer\n";
    assert_eq!(lookup("nothing-anywhere.test"), silent);

    assert_eq!(lookup("forged.test"), many(3, 1));
    assert_eq!(lookup("unknown.test"), "none: no such host\n");
    assert_eq!(lookup("refused.test"), silent);

    // Every query's number comes from the system's secure generator (which
    // lookup.c replaces by one that always gives these bytes).
    let asked = asked.lock().unwrap();
    assert!(asked.iter().any(|(q, _)| q == "tcp long"), "{asked:?}");
    assert!(!asked.iter().any(|(q, _)| q == "tcp short"), "{asked:?}");
    for (q, id) in asked.iter() {
        assert_eq!(*id, u16::from_ne_bytes([0xAB, 0xCD]), "{q}");
    }
    let _ = fs::remove_dir_all(&dir);
}

//! Ports for test servers, from 12000 up. Not port 0's: the system takes
//! those from the range it also gives outgoing connections (32768 up on
//! Linux, 49152 up on macOS), so another program could take one between
//! choosing it and listening on it.
//!
//! Whether one is free is found by connecting to it, not by listening on
//! it: on macOS, a program that another test starts at that very moment
//! inherits the listening socket, and holds the port until it ends.

use std::net::TcpStream;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A port nothing listens on, with the one after it free too. Never the
/// same one twice in a test program.
pub fn free_port() -> u16 {
    for _ in 0..3000 {
        let n = std::process::id()
            .wrapping_mul(37)
            .wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        let p = 12000 + (n % 3000) as u16 * 2;
        if [p, p + 1].iter().all(|p| {
            TcpStream::connect(("127.0.0.1", *p)).is_err()
                && TcpStream::connect(("::1", *p)).is_err()
        }) {
            return p;
        }
    }
    panic!("no free port from 12000 to 18000");
}

#[allow(dead_code)] // for the tests that need several
pub fn free_ports(n: usize) -> Vec<u16> {
    (0..n).map(|_| free_port()).collect()
}

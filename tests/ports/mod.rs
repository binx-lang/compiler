//! Ports for test servers, from 12000 up. Not port 0's: the system takes
//! those from the range it also gives outgoing connections (32768 up on
//! Linux, 49152 up on macOS), so another program could take one between
//! choosing it and listening on it.

use std::net::TcpListener;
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
            TcpListener::bind(("127.0.0.1", *p)).is_ok()
                && TcpListener::bind(("0.0.0.0", *p)).is_ok()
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

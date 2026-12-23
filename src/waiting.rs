//! Long waits say what they're for: after 10 seconds, then 30, 60, and every
//! minute from there, on the standard error output.
//!
//!     let _w = waiting::on("downloading shop");
//!     ...                 // the wait; the notes stop when `_w` goes

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

pub struct Wait {
    /// Dropping it ends the thread below. None: no notes were asked for.
    _end: Option<Sender<()>>,
}

/// Seconds before the first note: BINX_STILL_AFTER, or 10. 0 turns them off.
fn first() -> u64 {
    let set = std::env::var("BINX_STILL_AFTER").ok();
    set.and_then(|v| v.parse().ok()).unwrap_or(10)
}

/// How long to wait for the note after the one at `s` seconds.
fn next(s: u64) -> u64 {
    match s {
        0..=29 => 30.max(s + 1),
        30..=59 => 60,
        _ => s + 60,
    }
}

pub fn on(what: impl Into<String>) -> Wait {
    let first = first();
    if first == 0 {
        return Wait { _end: None };
    }
    let what = what.into();
    let (tx, rx) = channel::<()>();
    let start = Instant::now();
    thread::spawn(move || {
        let mut at = first;
        loop {
            let left = Duration::from_secs(at).saturating_sub(start.elapsed());
            if rx.recv_timeout(left) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            eprintln!("binx: still {what} ({at} s)");
            at = next(at);
        }
    });
    Wait { _end: Some(tx) }
}

/// An address without what comes before its `@`, which may be a password.
pub fn address(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split('/').next().unwrap_or("");
            let shown = host.rfind('@').map_or(rest, |i| &rest[i + 1..]);
            format!("{scheme}://{shown}")
        }
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_come_less_and_less_often() {
        let mut at = 10;
        let mut all = vec![at];
        while at < 180 {
            at = next(at);
            all.push(at);
        }
        assert_eq!(all, [10, 30, 60, 120, 180]);
        assert_eq!(next(29), 30);
    }

    #[test]
    fn an_address_never_shows_a_password() {
        for (url, shown) in [
            (
                "https://me:pw@example.com/shop@2",
                "https://example.com/shop@2",
            ),
            ("https://example.com/a@b", "https://example.com/a@b"),
            ("git@example.com:shop", "git@example.com:shop"),
        ] {
            assert_eq!(address(url), shown);
        }
    }
}

//! The `http` module's C helpers (runtime/http.c), for the interpreter: the
//! same rules, so `http.respond_to` gives the same answers in the browser
//! playground as in a native build (tests/examples.rs checks it).

use std::rc::Rc;

use crate::interp::{shared, V};

fn bytes(v: &V) -> &[u8] {
    match v {
        V::Str(s) => s.as_bytes(),
        V::Bytes(b) => b,
        _ => b"",
    }
}

fn int(v: &V) -> i64 {
    match v {
        V::Int(n) => *n,
        _ => 0,
    }
}

fn string(b: &[u8]) -> V {
    V::Str(Rc::from(String::from_utf8_lossy(b).as_ref()))
}

fn find_crlf(b: &[u8], from: usize, to: usize) -> Option<usize> {
    (from..to.saturating_sub(1)).find(|&i| b[i] == b'\r' && b[i + 1] == b'\n')
}

fn is_token(c: u8) -> bool {
    c > 0x20 && c < 0x7f && !b"()<>@,;:\\\"/[]?={}".contains(&c)
}

/// The header lines of `b[..end]` (the request line skipped) as (name,
/// trimmed value); None if a line is malformed. Stops at the blank line.
fn headers(b: &[u8], end: usize) -> Option<Vec<(&[u8], &[u8])>> {
    let mut out = Vec::new();
    let Some(first) = find_crlf(b, 0, end) else {
        return Some(out);
    };
    let mut h = first + 2;
    while h < end {
        let le = find_crlf(b, h, end).unwrap_or(end);
        if le == h {
            break;
        }
        let line = &b[h..le];
        let colon = line.iter().position(|&c| c == b':')?;
        if colon == 0 || !line[..colon].iter().all(|&c| is_token(c)) {
            return None;
        }
        let mut v = &line[colon + 1..];
        while let [b' ' | b'\t', rest @ ..] = v {
            v = rest;
        }
        while let [rest @ .., b' ' | b'\t'] = v {
            v = rest;
        }
        // Another server could read these as the end of the line.
        if v.iter().any(|c| b"\n\r\0".contains(c)) {
            return None;
        }
        out.push((&line[..colon], v));
        h = le + 2;
    }
    Some(out)
}

fn head_end_of(b: &[u8]) -> usize {
    (0..b.len().saturating_sub(3))
        .find(|&i| &b[i..i + 4] == b"\r\n\r\n")
        .map_or(b.len(), |i| i + 2)
}

fn eq_nocase(a: &[u8], b: &str) -> bool {
    a.eq_ignore_ascii_case(b.as_bytes())
}

/// Calls helper `name` (an `extern fn` of std/http.bx); None if unknown.
pub fn call(name: &str, args: &[V]) -> Option<V> {
    Some(match name {
        "bx_http_log_err" => {
            eprintln!("{}", String::from_utf8_lossy(bytes(&args[0])));
            V::Unit
        }
        "bx_http_head_end" => {
            let b = bytes(&args[0]);
            V::Int(
                (0..b.len().saturating_sub(3))
                    .find(|&i| &b[i..i + 4] == b"\r\n\r\n")
                    .map_or(-1, |i| i as i64 + 4),
            )
        }
        "bx_http_parse_head" => {
            let b = bytes(&args[0]);
            let end = (int(&args[1]).max(0) as usize).min(b.len());
            let parsed = (|| {
                let le = find_crlf(b, 0, end)?;
                let line = &b[..le];
                let sp1 = line.iter().position(|&c| c == b' ').filter(|&i| i > 0)?;
                let t = sp1 + 1;
                let sp2 = t + line[t..]
                    .iter()
                    .position(|&c| c == b' ')
                    .filter(|&i| i > 0)?;
                let ver = &line[sp2 + 1..];
                if ver.len() != 8
                    || &ver[..7] != b"HTTP/1."
                    || !line[..sp1].iter().all(|&c| is_token(c))
                {
                    return None;
                }
                let target = &line[t..sp2];
                let (path, query) = match target.iter().position(|&c| c == b'?') {
                    Some(q) => (&target[..q], &target[q + 1..]),
                    None => (target, &b""[..]),
                };
                Some(V::List(shared(vec![
                    string(&line[..sp1]),
                    string(path),
                    string(query),
                    string(ver),
                ])))
            })();
            parsed.unwrap_or(V::None)
        }
        "bx_http_meta" => {
            let b = bytes(&args[0]);
            let end = (int(&args[1]).max(0) as usize).min(b.len());
            let Some(hs) = headers(b, end) else {
                return Some(V::Int(-1));
            };
            let all = |name: &str| -> Vec<&[u8]> {
                hs.iter()
                    .filter(|(n, _)| eq_nocase(n, name))
                    .map(|(_, v)| *v)
                    .collect()
            };
            let lens = all("content-length");
            let encodings = all("transfer-encoding");
            let old = bytes(&args[2]) == b"HTTP/1.0";
            // Two answers to how long the body is: see bx_http_meta in
            // runtime/http.c.
            if lens.iter().any(|v| *v != lens[0])
                || encodings.len() > 1
                || (encodings.len() == 1
                    && (old || !lens.is_empty() || !eq_nocase(encodings[0], "chunked")))
            {
                return Some(V::Int(-1));
            }
            let len = lens.first().copied();
            let conn = hs
                .iter()
                .find(|(n, _)| eq_nocase(n, "connection"))
                .map(|(_, v)| *v);
            let mut n: i64 = 0;
            if let Some(v) = len {
                if v.is_empty() || v.len() > 15 || !v.iter().all(u8::is_ascii_digit) {
                    return Some(V::Int(-1));
                }
                n = v.iter().fold(0, |a, &c| a * 10 + i64::from(c - b'0'));
            }
            let keep = if old {
                conn.is_some_and(|c| eq_nocase(c, "keep-alive"))
            } else {
                !conn.is_some_and(|c| eq_nocase(c, "close"))
            };
            V::Int(if encodings.is_empty() {
                n * 2 + i64::from(keep)
            } else {
                -2 - i64::from(keep)
            })
        }
        "bx_http_chunk" => {
            let b = bytes(&args[0]);
            let b = &b[(int(&args[1]).max(0) as usize).min(b.len())..];
            let line_end = find_crlf(b, 0, b.len());
            if line_end.unwrap_or(b.len()) > 1022 {
                return Some(V::Int(-2));
            }
            let digits = b.iter().take_while(|c| c.is_ascii_hexdigit()).count();
            let after = b.get(digits);
            if digits > 10
                || (after.is_some() && digits == 0)
                || after.is_some_and(|c| !b";\r \t".contains(c))
            {
                return Some(V::Int(-2));
            }
            let Some(le) = line_end else {
                return Some(V::Int(-1));
            };
            if b[digits..le].iter().any(|c| b"\n\r\0".contains(c)) {
                return Some(V::Int(-2));
            }
            let size = b[..digits].iter().fold(0, |n, c| {
                n * 16 + (*c as char).to_digit(16).unwrap_or(0) as i64
            });
            V::Int(size * 2048 + le as i64 + 2)
        }
        "bx_http_bytes" => {
            let b = bytes(&args[0]);
            let from = int(&args[1]).max(0) as usize;
            let to = (int(&args[2]).max(0) as usize)
                .min(b.len())
                .max(from.min(b.len()));
            string(&b[from.min(b.len())..to])
        }
        "bx_http_header" => {
            let b = bytes(&args[0]);
            let want = bytes(&args[1]);
            let found = headers(b, head_end_of(b))
                .unwrap_or_default()
                .into_iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(want));
            found.map_or(V::None, |(_, v)| string(v))
        }
        "bx_http_header_pairs" => {
            let b = bytes(&args[0]);
            let mut out = Vec::new();
            for (n, v) in headers(b, head_end_of(b)).unwrap_or_default() {
                out.push(string(&n.to_ascii_lowercase()));
                out.push(string(v));
            }
            V::List(shared(out))
        }
        "bx_http_response" => {
            let body = bytes(&args[3]);
            let keep = matches!(args[5], V::Bool(true));
            let mut s = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n",
                int(&args[0]),
                String::from_utf8_lossy(bytes(&args[1])),
                String::from_utf8_lossy(bytes(&args[2])),
                body.len()
            )
            .into_bytes();
            s.extend_from_slice(bytes(&args[4]));
            if !keep {
                s.extend_from_slice(b"Connection: close\r\n");
            }
            s.extend_from_slice(b"\r\n");
            s.extend_from_slice(body);
            string(&s)
        }
        // No slow clients where there's no network.
        "bx_http_limit" => V::Int(0),
        "bx_http_most" => V::Int(if int(&args[0]) == 0 { 16 << 20 } else { 1000 }),
        "bx_http_find" => {
            let (b, what) = (bytes(&args[0]), bytes(&args[1]));
            let from = int(&args[2]);
            let found = usize::try_from(from)
                .ok()
                .and_then(|i| b.get(i..))
                .and_then(|rest| rest.windows(what.len().max(1)).position(|w| w == what));
            V::Int(found.map_or(-1, |i| i as i64 + from))
        }
        "bx_http_wait" => V::Unit,
        "bx_http_waited" => V::Bool(false),
        _ => return None,
    })
}

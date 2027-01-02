//! The `http` module's C helpers (runtime/http.c), for the interpreter: the
//! same rules, so `http.respond_to` gives the same answers in the browser
//! playground as in a native build (tests/examples.rs checks it).

use std::rc::Rc;

use crate::interp::{self, shared, V};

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

/// A letter that isn't UTF-8 becomes U+FFFD, as in runtime/url.c.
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
        // The lines after the last chunk: -1, they aren't all here; -2, they're none.
        "bx_http_trailer" => {
            let b = bytes(&args[0]);
            let mut at = (int(&args[1]).max(0) as usize).min(b.len());
            V::Int(loop {
                let line = &b[at..];
                if line.is_empty() || line == b"\r" {
                    break -1;
                }
                if line.starts_with(b"\r\n") {
                    break at as i64 + 2;
                }
                let name = line.iter().take_while(|&&c| is_token(c)).count();
                let Some(after) = line.get(name) else {
                    break -1;
                };
                if name == 0 || *after != b':' {
                    break -2;
                }
                let ends = |c: &u8| b"\r\n\0".contains(c);
                let Some(end) = line.iter().position(ends) else {
                    break -1;
                };
                match (line[end], line.get(end + 1)) {
                    (b'\r', None) => break -1,
                    (b'\r', Some(b'\n')) => at += end + 2,
                    _ => break -2,
                }
            })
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
                    || !ver[7].is_ascii_digit()
                    || !line[..sp1].iter().all(|&c| is_token(c))
                {
                    return None;
                }
                let mut target = &line[t..sp2];
                // They'd reach the program's logs and terminals as they are.
                if target.iter().any(u8::is_ascii_control) {
                    return None;
                }
                // See bx_http_parse_head in runtime/http.c: an address in full.
                let low = target.to_ascii_lowercase();
                let scheme = [(&b"http://"[..], ":80"), (&b"https://"[..], ":443")]
                    .into_iter()
                    .find(|(s, _)| low.starts_with(s));
                let mut rooted = true;
                if let Some((s, port)) = scheme {
                    let rest = &target[s.len()..];
                    let n = rest
                        .iter()
                        .position(|c| b"/?".contains(c))
                        .unwrap_or(rest.len());
                    let plain = |h: &[u8]| {
                        let h = h.to_ascii_lowercase();
                        h.strip_suffix(port.as_bytes())
                            .map_or(h.clone(), <[u8]>::to_vec)
                    };
                    let host = headers(b, end)
                        .unwrap_or_default()
                        .into_iter()
                        .find(|(n, _)| eq_nocase(n, "host"));
                    if n == 0
                        || rest[..n].contains(&b'@')
                        || host.is_some_and(|(_, h)| plain(h) != plain(&rest[..n]))
                    {
                        return None;
                    }
                    target = &rest[n..];
                    rooted = target.first() == Some(&b'/');
                }
                let (path, query) = match target.iter().position(|&c| c == b'?') {
                    Some(q) => (&target[..q], &target[q + 1..]),
                    None => (target, &b""[..]),
                };
                Some(V::List(shared(vec![
                    string(&line[..sp1]),
                    string(if rooted { path } else { b"/" }),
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
            let hosts = all("host").len();
            if hosts > 1 || (hosts == 0 && !old) {
                return Some(V::Int(-1));
            }
            let len = lens.first().copied();
            // A list, "TE, close", and there may be several.
            let says = |word: &str| {
                all("connection")
                    .iter()
                    .flat_map(|v| v.split(|&c| c == b','))
                    .any(|w| eq_nocase(w.trim_ascii(), word))
            };
            let mut n: i64 = 0;
            if let Some(v) = len {
                if v.is_empty() || v.len() > 15 || !v.iter().all(u8::is_ascii_digit) {
                    return Some(V::Int(-1));
                }
                n = v.iter().fold(0, |a, &c| a * 10 + i64::from(c - b'0'));
            }
            let keep = !says("close") && (!old || says("keep-alive"));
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
        "bx_http_bytes" | "bx_http_text" => {
            let b = bytes(&args[0]);
            let from = int(&args[1]).max(0) as usize;
            let to = (int(&args[2]).max(0) as usize)
                .min(b.len())
                .max(from.min(b.len()));
            let part = &b[from.min(b.len())..to];
            if name == "bx_http_text" {
                string(part)
            } else {
                string(part)
            }
        }
        "bx_http_header" | "bx_http_request_header" => {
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
        "bx_http_response" | "bx_http_response_head" => {
            let body = bytes(&args[3]);
            // See the flags in runtime/http.c. (There is no network here, so
            // no Date and no old client.)
            let keep = int(&args[5]) & 1 != 0;
            let code = int(&args[0]);
            // These end with their head (bx_http_no_body).
            let bare = code < 200 || code == 204 || code == 304;
            let reason = String::from_utf8_lossy(bytes(&args[1]));
            let mut s = format!("HTTP/1.1 {code} {reason}\r\n").into_bytes();
            if !bare {
                let kind = String::from_utf8_lossy(bytes(&args[2]));
                s.extend_from_slice(format!("Content-Type: {kind}\r\n").as_bytes());
            }
            if !bare && int(&args[5]) & 8 == 0 {
                s.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
            }
            s.extend_from_slice(bytes(&args[4]));
            if !keep {
                s.extend_from_slice(b"Connection: close\r\n");
            }
            s.extend_from_slice(b"\r\n");
            if name == "bx_http_response" && !bare {
                s.extend_from_slice(body);
            }
            string(&s)
        }
        // No slow clients where there's no network.
        "bx_http_limit" => V::Int(0),
        "bx_http_most" => V::Int(if int(&args[0]) == 0 { 16 << 20 } else { 1000 }),
        "bx_json_broken_at" => V::Int(interp::json_broken_at(bytes(&args[0]))),
        "bx_json_unquote" => V::Str(interp::json_unquote(bytes(&args[0])).into()),
        "bx_json_too_deep" => V::Bool(interp::json_too_deep(bytes(&args[0]))),
        "bx_json_is_time" => V::Bool(interp::json_is_time(bytes(&args[0]))),
        "bx_url_text" => V::Str(url::readable(bytes(&args[0])).into()),
        "bx_url_decode" => V::Str(url::decoded(bytes(&args[0]), false).into()),
        "bx_url_pair" => {
            let want = bytes(&args[1]);
            let found = url::pairs(bytes(&args[0]))
                .rfind(|(n, _)| url::decoded(n, true).as_bytes() == want);
            found.map_or(V::None, |(_, v)| V::Str(url::decoded(v, true).into()))
        }
        "bx_url_pairs" => {
            let read = |b: &[u8]| V::Str(url::decoded(b, true).into());
            let all = url::pairs(bytes(&args[0])).flat_map(|(n, v)| [read(n), read(v)]);
            V::List(shared(all.collect()))
        }
        // Only a quicker way: the slow one gives the same.
        "bx_url_flat" => V::None,
        "bx_url_cookie" => url::cookie(bytes(&args[0]), bytes(&args[1]))
            .map_or(V::None, |v| V::Str(url::decoded(v, false).into())),
        "bx_url_part" => url::part(bytes(&args[0]), bytes(&args[1]), bytes(&args[2]))
            .map_or(V::None, |v| V::Str(v.into())),
        "bx_http_find" => {
            let (b, what) = (bytes(&args[0]), bytes(&args[1]));
            let from = int(&args[2]);
            let found = usize::try_from(from)
                .ok()
                .and_then(|i| b.get(i..))
                .and_then(|rest| rest.windows(what.len().max(1)).position(|w| w == what));
            V::Int(found.map_or(-1, |i| i as i64 + from))
        }
        "bx_http_wait" | "bx_http_answered" => V::Unit,
        "bx_http_began" => V::Int(0),
        "bx_http_waited" | "bx_http_gives" => V::Bool(false),
        _ => return None,
    })
}

/// The values in an address, a form or a Cookie header: runtime/url.c.
mod url {
    /// Bytes as text; a letter that isn't UTF-8 becomes `\u{fffd}`.
    pub fn readable(b: &[u8]) -> String {
        String::from_utf8_lossy(b).into_owned()
    }

    pub fn decoded(b: &[u8], plus: bool) -> String {
        let digit = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
        let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
        while i < b.len() {
            match (b[i], digit(i + 1), digit(i + 2)) {
                (b'%', Some(high), Some(low)) => {
                    out.push((high * 16 + low) as u8);
                    i += 2;
                }
                (b'+', ..) if plus => out.push(b' '),
                (c, ..) => out.push(c),
            }
            i += 1;
        }
        readable(&out)
    }

    fn cut(b: &[u8], at: u8) -> (&[u8], Option<&[u8]>) {
        match b.iter().position(|c| *c == at) {
            Some(i) => (&b[..i], Some(&b[i + 1..])),
            None => (b, None),
        }
    }

    /// Each name and value of "page=2&city=Laval", as they're written.
    pub fn pairs(b: &[u8]) -> impl DoubleEndedIterator<Item = (&[u8], &[u8])> {
        b.split(|c| *c == b'&').filter(|p| !p.is_empty()).map(|p| {
            let (name, value) = cut(p, b'=');
            (name, value.unwrap_or_default())
        })
    }

    /// A name with a `%` code for a letter, a digit or one of `-_.~`, which needs none:
    /// it's only what it says (runtime/url.c, `disguised`).
    fn disguised(name: &[u8]) -> bool {
        name.windows(3).any(|w| {
            let code = std::str::from_utf8(&w[1..])
                .ok()
                .filter(|_| w[0] == b'%' && w[1] != b'+')
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            code.is_some_and(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
        })
    }

    pub fn cookie<'a>(b: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
        b.split(|c| *c == b';').find_map(|p| {
            let spaces = p.iter().take_while(|c| **c == b' ').count();
            let (n, v) = cut(&p[spaces..], b'=');
            let v =
                v.filter(|_| n == name || (!disguised(n) && decoded(n, false).as_bytes() == name))?;
            let quoted = v.strip_prefix(b"\"").and_then(|v| v.strip_suffix(b"\""));
            Some(quoted.unwrap_or(v))
        })
    }

    pub fn part(route: &[u8], path: &[u8], name: &[u8]) -> Option<String> {
        fn parts(b: &[u8]) -> Vec<&[u8]> {
            b.split(|c| *c == b'/').filter(|p| !p.is_empty()).collect()
        }
        let got = parts(path);
        for (i, want) in parts(route).into_iter().enumerate() {
            let inside = want.strip_prefix(b"{").and_then(|w| w.strip_suffix(b"}"));
            let Some(inside) = inside else { continue };
            if inside == name && i < got.len() {
                return Some(decoded(got[i], false));
            }
            if inside.strip_suffix(b"...") == Some(name) {
                let rest = got.get(i..).unwrap_or_default();
                return Some(decoded(&rest.join(&b'/'), false));
            }
        }
        None
    }
}

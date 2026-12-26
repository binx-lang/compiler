//! The standard library's source, built into the compiler (and the playground).

pub const STD: &[(&str, &str)] = &[
    ("net", include_str!("../std/net.bx")),
    ("time", include_str!("../std/time.bx")),
    ("json", include_str!("../std/json.bx")),
    ("http", include_str!("../std/http.bx")),
    ("tls", include_str!("../std/tls.bx")),
    ("crypto", include_str!("../std/crypto.bx")),
    ("base64", include_str!("../std/base64.bx")),
    ("gzip", include_str!("../std/gzip.bx")),
    ("math", include_str!("../std/math.bx")),
    ("testing", include_str!("../std/testing.bx")),
    ("fs", include_str!("../std/fs.bx")),
    ("env", include_str!("../std/env.bx")),
    ("os", include_str!("../std/os.bx")),
    ("process", include_str!("../std/process.bx")),
    ("sqlite", include_str!("../std/sqlite.bx")),
    ("command", include_str!("../std/command.bx")),
    ("sim", include_str!("../std/sim.bx")),
    ("traps", include_str!("../std/traps.bx")),
    ("websocket", include_str!("../std/websocket.bx")),
    ("url", include_str!("../std/url.bx")),
];

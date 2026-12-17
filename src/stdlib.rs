//! The standard library's source, built into the compiler (and the playground).

pub const STD: &[(&str, &str)] = &[
    ("net", include_str!("../std/net.bx")),
    ("time", include_str!("../std/time.bx")),
    ("json", include_str!("../std/json.bx")),
    ("http", include_str!("../std/http.bx")),
    ("tls", include_str!("../std/tls.bx")),
    ("math", include_str!("../std/math.bx")),
    ("testing", include_str!("../std/testing.bx")),
    ("fs", include_str!("../std/fs.bx")),
    ("env", include_str!("../std/env.bx")),
    ("os", include_str!("../std/os.bx")),
];

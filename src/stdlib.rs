//! The standard library's source, built into the compiler (and the playground).

pub const STD: &[(&str, &str)] = &[
    ("net", include_str!("../std/net.bx")),
    ("time", include_str!("../std/time.bx")),
    ("json", include_str!("../std/json.bx")),
    ("http", include_str!("../std/http.bx")),
    ("math", include_str!("../std/math.bx")),
    ("testing", include_str!("../std/testing.bx")),
];

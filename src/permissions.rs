//! What a package can reach outside the program: the network, files, the
//! environment, other programs, and (when packages may ship it, roadmap
//! item 57) C code.
//!
//! BinX code reaches the world only through the standard library, so the
//! compiler knows exactly what each package uses from its imports: a
//! package that never imports `net`, `tls` or `http` can't open a
//! connection. `binx check --permissions` lists it, and a `"permissions"`
//! section in binx.json turns anything beyond it into a build error:
//!
//! ```json
//! "permissions": {"postgres": ["network"], "bio": []}
//! ```

use crate::diag::Span;

/// The permissions, as (name in binx.json, what it means).
pub const KINDS: &[(&str, &str)] = &[
    ("network", "the network"),
    ("files", "files"),
    ("environment", "environment variables and .env files"),
    ("programs", "other programs"),
    ("c", "C code"),
];

/// The permission an import of a standard module needs, if any.
pub fn of_import(module: &str) -> Option<&'static str> {
    match module {
        "net" | "tls" | "http" | "websocket" => Some("network"),
        // A SQLite database is a file.
        "fs" | "sqlite" => Some("files"),
        "env" => Some("environment"),
        "command" => Some("programs"),
        _ => None,
    }
}

/// What a permission means, for messages.
pub fn meaning(kind: &str) -> &'static str {
    KINDS
        .iter()
        .find(|k| k.0 == kind)
        .map_or("something", |k| k.1)
}

/// One use: who uses what, through which import, where.
pub struct Use {
    /// The package, or None for your own code.
    pub owner: Option<String>,
    pub kind: &'static str,
    pub import: String,
    pub span: Span,
}

/// The names binx.json may list, for messages.
pub fn names() -> String {
    KINDS
        .iter()
        .map(|k| format!("\"{}\"", k.0))
        .collect::<Vec<_>>()
        .join(", ")
}

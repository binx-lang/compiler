//! Nothing public is left out of the docs: every function, method, type and
//! constant of the standard library (tests/std_api.txt) is named on a page of
//! docs/. A new one fails here until its page says what it does and how to use
//! it. (tests/docs_examples.rs runs the examples those pages give.)

use std::collections::HashSet;
use std::fs;

/// Public only because another module of the standard library, or a package of
/// BinX's own, calls them. Not for programs, so no page explains them.
const INSIDE: &[&str] = &[
    "crypto.Phc",
    "sqlite.OPENING",
    "crypto.Jwk",
    "env.settings_json",
    "fs.create_like",
    "command.NO_TIME",
    "time.LONGEST",
    "time.end_of",
    "time.ms_of",
    "http.BODY",
    "http.IDLE",
    "http.CLOSING",
    "http.REQUESTS",
    "http.ANSWERS",
    "http.BIG",
    "http.SEND",
    "http.Response.encode_response",
    "http.Response.encode_for",
    "http.Cookie.encode_cookie",
    "http.Target",
    "http.Target.deliver",
    "http.Call.pool_one",
    "http.Numbered",
    "http.Url.pool_key",
    "http.Url.proxy_for",
    "http.Url.target_for",
    "http.resolve",
    "http.origin_of",
    "http.Link.link_write",
    "http.Link.link_read",
    "http.Link.link_gone",
    "http.Link.link_close",
    "http.Link.read_answer",
    "http.Link.answer_after",
    "http.Link.send_request",
    "http.WentOut",
    "http.STAYS",
    "http.DATED",
    "http.OLD",
    "http.LENGTH",
    "net.Conn.write_some",
    "tls.Conn.write_some",
    "http.Got",
    "http.Tried",
    "io.LETTERED",
    "io.NUMBERED",
    "io.PRETEND",
    "process.Ended",
    "sqlite.ROW",
    "sqlite.DONE",
    "sqlite.Conn.blocks_with",
    "sqlite.Conn.one_block",
    "sqlite.Conn.one_block_with",
    "sqlite.WAIT",
    "sqlite.Statement.blocks_with",
    "sqlite.Block.cell",
    "sqlite.Waiter",
    "testing.selected",
    "testing.no_test",
    "time.Zone.offset_at",
    "time.Zone.abbr_at",
    "time.Zone.dst_at",
    "time.Rule.rule_dst",
    "sqlite.OTHERS",
    "sqlite.GONE",
    "sqlite.LATE",
    "sqlite.UNDONE",
    "sqlite.AFTER_YOU",
    "sqlite.HALF_READ",
    "time.RuleDay",
    "time.RuleDay.rule_local",
    "time.utc_moment",
    "time.civil_secs",
    "time.utc_zone",
    "tls.Listener.free_config",
    "tls.Client.configure",
    "url.cookie_in",
    "websocket.WRITING",
    "websocket.READING",
    "websocket.SAID_CLOSE",
    "websocket.MINE",
    "websocket.BEHIND",
    "websocket.BINARY",
    "websocket.CLOSE",
    "websocket.PONG",
];

/// What a line of the list declares: `var fn http.Routes.get(…)` is
/// `http.Routes.get`. Fields and cases, indented, belong to their type's page.
fn declared(line: &str) -> Option<&str> {
    if line.starts_with(' ') || line.trim().is_empty() {
        return None;
    }
    let line = line.strip_prefix("@ignorable ").unwrap_or(line);
    let line = line.strip_prefix("var ").unwrap_or(line);
    let (_, rest) = line.split_once(' ')?;
    rest.split(['(', '[', ' ', ':']).next()
}

fn words(text: &str) -> HashSet<&str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .collect()
}

/// The public names that no page has.
fn missing<'a>(list: &'a str, pages: &str) -> Vec<&'a str> {
    let known = words(pages);
    list.lines()
        .filter_map(declared)
        .filter(|name| !INSIDE.contains(name))
        .filter(|name| !known.contains(name.rsplit('.').next().unwrap()))
        .collect()
}

#[test]
fn everything_public_is_in_the_docs() {
    let list = fs::read_to_string("tests/std_api.txt").unwrap();
    let mut pages = String::new();
    for page in fs::read_dir("docs").unwrap() {
        let page = page.unwrap().path();
        let name = page.file_name().unwrap().to_string_lossy().into_owned();
        // What a program prints and what's planned explain no function.
        if name.ends_with(".md") && name != "errors.md" && name != "roadmap.md" {
            pages.push_str(&fs::read_to_string(&page).unwrap());
        }
    }

    let missing = missing(&list, &pages);
    assert!(
        missing.is_empty(),
        "no page of docs/ names these: say there what they do and how to use them:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn a_name_nobody_explains_is_found() {
    let list = "fn time.now() -> Time\nvar fn http.Routes.brand_new(path: String)\n  http.Cookie.name: String\n";
    assert_eq!(
        missing(list, "`time.now()` is now."),
        ["http.Routes.brand_new"]
    );
}

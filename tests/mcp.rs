//! `binx mcp`: the MCP server an AI assistant talks to. Each test sends
//! JSON-RPC messages, one per line, as a client does, and checks the answers.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next_id: u64,
}

impl Server {
    fn start(dir: &Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("mcp")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut s = Server {
            child,
            input: Some(input),
            output,
            next_id: 0,
        };
        let init = s.request(
            "initialize",
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}"#,
        );
        assert!(init.contains(r#""protocolVersion":"2025-06-18""#), "{init}");
        assert!(init.contains(r#""tools":{"listChanged":false}"#), "{init}");
        assert!(init.contains(r#""serverInfo":{"name":"binx""#), "{init}");
        s.send_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn send_line(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{line}").unwrap();
        input.flush().unwrap();
    }

    fn read_line(&mut self) -> String {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(
            line.ends_with('\n') && !line[..line.len() - 1].contains('\n'),
            "one message per line: {line:?}"
        );
        line
    }

    fn request(&mut self, method: &str, params: &str) -> String {
        self.next_id += 1;
        let id = self.next_id;
        self.send_line(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        ));
        let reply = self.read_line();
        assert!(
            reply.starts_with(&format!(r#"{{"jsonrpc":"2.0","id":{id},"#)),
            "{reply}"
        );
        reply
    }

    /// A tool call: (the text it gave back, whether it's marked as an error).
    fn call(&mut self, tool: &str, args: &str) -> (String, bool) {
        let reply = self.request(
            "tools/call",
            &format!(r#"{{"name":"{tool}","arguments":{args}}}"#),
        );
        let is_error = reply.contains(r#""isError":true"#);
        assert!(is_error || reply.contains(r#""isError":false"#), "{reply}");
        let start = reply.find(r#""text":""#).expect("a text result") + 8;
        let end = reply
            .rfind(r#""}],"isError""#)
            .expect("the end of the text");
        (unescape(&reply[start..end]), is_error)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing its input is how a client ends `binx mcp`: it exits on its
        // own (and writes its coverage data); killed only if it doesn't.
        drop(self.input.take());
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(10) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A JSON string's text (enough for what binx writes).
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('u') => {
                let hex: String = it.by_ref().take(4).collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// A JSON string literal for `text`.
fn js(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("binx-mcp-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn lists_its_tools_and_checks_code() {
    let dir = project("check");
    let mut s = Server::start(&dir);
    let tools = s.request("tools/list", "{}");
    for t in ["check", "run", "format", "test", "failures", "docs"] {
        assert!(tools.contains(&format!(r#""name":"{t}""#)), "{t}: {tools}");
    }
    assert!(
        tools.contains(r#""inputSchema":{"type":"object""#),
        "{tools}"
    );
    assert_eq!(
        s.request("ping", "{}"),
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{}}\n"
    );

    // Code sent as text: the messages name it main.bx.
    let (text, err) = s.call(
        "check",
        &format!(
            r#"{{"code":{}}}"#,
            js("fn main() {\n  let x = 1\n  print(\"hi\" + x)\n}\n")
        ),
    );
    assert!(!err);
    assert!(text.starts_with("the compiler found errors:"), "{text}");
    assert!(
        text.contains("error: `+` cannot be used with String and Int"),
        "{text}"
    );
    assert!(text.contains(" --> main.bx:3:9"), "{text}");
    assert!(
        text.contains("help: to combine text with other values, use interpolation"),
        "{text}"
    );

    let (text, _) = s.call(
        "check",
        &format!(
            r#"{{"code":{}}}"#,
            js("fn main() {\n  print(\"Montreal\")\n}\n")
        ),
    );
    assert_eq!(text, "no errors");

    // A file of the project, with its imports.
    fs::write(
        dir.join("cities.bx"),
        "fn biggest() -> String {\n  \"Montreal\"\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("app.bx"),
        "import cities\n\nfn main() {\n  print(cities.biggest())\n}\n",
    )
    .unwrap();
    let (text, _) = s.call("check", r#"{"path":"app.bx"}"#);
    assert_eq!(text, "no errors");
    let (text, err) = s.call("check", r#"{"path":"nope.bx"}"#);
    assert!(
        err && text.starts_with("there is no file nope.bx"),
        "{text}"
    );
    let (text, err) = s.call("check", "{}");
    assert!(err && text.contains("give `path`"), "{text}");
}

#[test]
fn runs_programs_with_a_time_limit() {
    let dir = project("run");
    let mut s = Server::start(&dir);
    let prog =
        "import os\n\nfn main() {\n  print(\"args: {os.args().len()}\")\n  print(\"Quebec\")\n}\n";
    let (text, err) = s.call(
        "run",
        &format!(r#"{{"code":{},"args":["a","b"]}}"#, js(prog)),
    );
    assert!(!err);
    assert!(text.starts_with("exit code 0, "), "{text}");
    assert!(text.contains("MB of memory"), "{text}");
    assert!(
        text.ends_with("standard output:\nargs: 2\nQuebec\n"),
        "{text}"
    );

    // Numbers among them are their texts; what isn't a list, or a time below 0, is said:
    // it was left out without a word, and the program ran without it.
    let (text, _) = s.call(
        "run",
        &format!(r#"{{"code":{},"args":["--port",8080]}}"#, js(prog)),
    );
    assert!(text.contains("args: 2\n"), "{text}");
    for (wrong, why) in [
        (r#""args":"a b""#, "`args` must be a list of texts"),
        (r#""args":[["a"]]"#, "`args` must be a list of texts"),
        (r#""timeout_seconds":-1"#, "must be a number above 0"),
    ] {
        let (text, err) = s.call("run", &format!(r#"{{"code":{},{wrong}}}"#, js(prog)));
        assert!(err && text.contains(why), "{text}");
    }

    // A panic: its exit code and message.
    let (text, _) = s.call(
        "run",
        &format!(
            r#"{{"code":{}}}"#,
            js("fn main() {\n  let xs = [1, 2]\n  print(xs[5])\n}\n")
        ),
    );
    assert!(text.starts_with("exit code 101"), "{text}");
    assert!(text.contains("list index out of bounds"), "{text}");

    // One that never ends is stopped, and the server keeps answering.
    let forever = "fn main() {\n  var i = 0\n  while true {\n    i += 1\n    if i > 1000000 {\n      i = 0\n    }\n  }\n}\n";
    let (text, _) = s.call(
        "run",
        &format!(r#"{{"code":{},"timeout_seconds":1}}"#, js(forever)),
    );
    assert!(
        text.starts_with("stopped after 1 seconds: it was still running"),
        "{text}"
    );
    let (text, _) = s.call(
        "check",
        &format!(r#"{{"code":{}}}"#, js("fn main() {\n  print(1)\n}\n")),
    );
    assert_eq!(text, "no errors");

    // Code that doesn't compile says so.
    let (text, _) = s.call(
        "run",
        &format!(r#"{{"code":{}}}"#, js("fn main() {\n  print(nope)\n}\n")),
    );
    assert!(text.starts_with("it doesn't compile:"), "{text}");

    // Build flags and standard input.
    let echo = "fn main() {\n  print(\"done\")\n}\n";
    let (text, _) = s.call(
        "run",
        &format!(
            r#"{{"code":{},"flags":["--no-preempt"],"stdin":"x"}}"#,
            js(echo)
        ),
    );
    assert!(text.contains("standard output:\ndone\n"), "{text}");
}

#[test]
fn formats_tests_and_lists_failures() {
    let dir = project("fmt");
    let mut s = Server::start(&dir);
    let (text, err) = s.call(
        "format",
        &format!(
            r#"{{"code":{}}}"#,
            js("fn main() {\n      print( 1+2 ) // three\n}\n")
        ),
    );
    assert!(!err);
    assert_eq!(text, "fn main() {\n  print(1 + 2) // three\n}\n");
    let (text, err) = s.call(
        "format",
        &format!(r#"{{"code":{}}}"#, js("fn main( {\n}\n")),
    );
    assert!(
        err && text.contains("it can't be formatted until it parses"),
        "{text}"
    );
    assert!(text.contains("main.bx:1:"), "{text}");

    fs::write(dir.join("messy.bx"), "fn main() {\nprint(\"x\")\n}\n").unwrap();
    let (text, _) = s.call("format", r#"{"path":"messy.bx"}"#);
    assert!(text.contains("  print(\"x\")"), "{text}");
    assert_eq!(
        fs::read_to_string(dir.join("messy.bx")).unwrap(),
        "fn main() {\n  print(\"x\")\n}\n"
    );

    fs::write(
        dir.join("tax.bx"),
        "fn with_taxes(c: Int) -> Int {\n  c + c * 14975 / 100000\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("tax_test.bx"),
        "import tax\n\nfn test_taxes() {\n  assert_eq(tax.with_taxes(1000), 1149)\n}\n\nfn test_wrong() {\n  assert_eq(tax.with_taxes(1000), 1000)\n}\n",
    )
    .unwrap();
    let (text, _) = s.call("test", "{}");
    assert!(text.contains("✓ taxes"), "{text}");
    assert!(
        text.contains("assert_eq failed: got 1149, expected 1000"),
        "{text}"
    );
    assert!(
        text.contains("1 passed") && text.contains("1 failed"),
        "{text}"
    );

    let failing = "fn find(id: Int) -> Int! {\n  if id < 0 {\n    return NotFound(\"no {id}\")\n  }\n  id\n}\n\nfn main() {\n  print(find(1) ?? 0)\n}\n";
    let (text, _) = s.call("failures", &format!(r#"{{"code":{}}}"#, js(failing)));
    assert!(
        text.contains("find") && text.contains("NotFound  (line 3)"),
        "{text}"
    );
}

#[test]
fn reads_the_docs() {
    let dir = project("docs");
    let mut s = Server::start(&dir);
    let (text, _) = s.call("docs", "{}");
    for t in [
        "language",
        "stdlib",
        "concurrency",
        "errors",
        "cli",
        "testing",
        "packages",
        "settings",
        "from-php",
        "security",
    ] {
        assert!(text.contains(&format!("- {t}: ")), "{t}: {text}");
    }
    let (text, _) = s.call("docs", r#"{"topic":"testing"}"#);
    assert!(text.starts_with("# Testing"), "{}", &text[..80]);
    let (text, err) = s.call("docs", r#"{"topic":"nope"}"#);
    assert!(
        err && text.starts_with("there is no topic `nope`"),
        "{text}"
    );
    let (text, _) = s.call("docs", r#"{"search":"receive_within"}"#);
    assert!(
        text.contains("sections mention it") && text.contains("--- concurrency"),
        "{}",
        &text[..200]
    );
    let (text, _) = s.call("docs", r#"{"search":"zzzz-not-there"}"#);
    assert!(
        text.starts_with("nothing in the docs mentions all of"),
        "{text}"
    );
}

#[test]
fn says_what_it_doesnt_know() {
    let dir = project("unknown");
    let mut s = Server::start(&dir);
    let (text, err) = s.call("deploy", "{}");
    assert!(
        err && text.starts_with("there is no tool `deploy`"),
        "{text}"
    );
    let reply = s.request("resources/list", "{}");
    assert!(reply.contains(r#""error":{"code":-32601"#), "{reply}");
    s.send_line("this is not json");
    let reply = s.read_line();
    assert!(
        reply.starts_with(r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700"#),
        "{reply}"
    );
    // And it goes on answering.
    let (text, _) = s.call("docs", r#"{"topic":"testing"}"#);
    assert!(text.starts_with("# Testing"));
}

/// Whoever asks waits for an answer: a list of requests, a line that is none, and a number
/// that doesn't fit got none, or one that belongs to no question.
#[test]
fn every_request_gets_its_own_answer() {
    let dir = std::env::temp_dir().join(format!("binx-mcp-answers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::start(&dir);
    let mut ask = |line: &str| {
        s.send_line(line);
        s.read_line().trim_end().to_string()
    };
    let ping = |id: &str| format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
    let pong = |id: &str| format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{}}}}"#);
    for id in [
        "9007199254740993",
        "-123456789012345678901234567890",
        "\"a\"",
        "7",
    ] {
        assert_eq!(ask(&ping(id)), pong(id));
    }
    let told = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(
        ask(&format!("[{},{told},{}]", ping("1"), ping("2"))),
        format!("[{},{}]", pong("1"), pong("2"))
    );
    for odd in ["5", "[]", "\"ping\"", "{}", "[5]", r#"{"id":null}"#] {
        let r = ask(odd);
        assert!(
            r.contains("-32600") && r.contains(r#""id":null"#),
            "{odd}: {r}"
        );
    }
    // Neither of these asks anything: the answer that comes is the next question's.
    assert_eq!(
        ask(&format!(
            "[{told}]\n{{\"id\":3,\"result\":{{}}}}\n{}",
            ping("4")
        )),
        pong("4")
    );
    // A version of the protocol that isn't known isn't promised.
    for (asked, given) in [("2025-03-26", "2025-03-26"), ("2099-01-01", "2025-06-18")] {
        let r = ask(&format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"initialize","params":{{"protocolVersion":"{asked}"}}}}"#
        ));
        assert!(
            r.contains(&format!(r#""protocolVersion":"{given}""#)),
            "{r}"
        );
    }
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

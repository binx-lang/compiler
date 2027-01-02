//! `binx mcp`: a Model Context Protocol server, so an AI assistant can
//! check, run, format and test the BinX code it writes, and read the docs,
//! instead of guessing.
//!
//! It speaks JSON-RPC over stdin and stdout, one message per line (MCP's
//! stdio transport). Each tool runs this same `binx` as a child process, so
//! the assistant sees exactly the messages a person would, a program that
//! loops forever or crashes can't take the server down, and every run has a
//! time limit.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::jsonv::{self, J};
use crate::VERSION;

/// The docs, built into the compiler: (topic, what it covers, text).
pub const DOCS: &[(&str, &str, &str)] = &[
    (
        "language",
        "The whole language: values, types, enums, optionals, errors, control flow, modules",
        include_str!("../docs/language.md"),
    ),
    (
        "stdlib",
        "Every standard module: fs, http, json, net, tls, time, os, env, math, crypto, process",
        include_str!("../docs/stdlib.md"),
    ),
    (
        "concurrency",
        "Processes, channels, supervisors, time limits, memory limits",
        include_str!("../docs/concurrency.md"),
    ),
    (
        "errors",
        "Every compiler error, with the code that causes it and the fix",
        include_str!("../docs/errors.md"),
    ),
    (
        "cli",
        "Every binx command and flag, build modes and fine-tuning",
        include_str!("../docs/cli.md"),
    ),
    (
        "deploying",
        "Shipping a program: what the server needs, the C library, building on a Mac for Linux (--target), containers",
        include_str!("../docs/deploying.md"),
    ),
    (
        "speed",
        "Measuring speed: binx bench, binx profile (time and memory per function) and when to use the speed settings",
        include_str!("../docs/speed.md"),
    ),
    (
        "testing",
        "binx test: test files, assertions, coverage",
        include_str!("../docs/testing.md"),
    ),
    (
        "packages",
        "binx.json, packages, what each may use (permissions, binx allow) and project settings",
        include_str!("../docs/packages.md"),
    ),
    (
        "settings",
        "Every setting in one place: binx.json, flags, profiles, @ settings, environment variables",
        include_str!("../docs/settings.md"),
    ),
    (
        "from-php",
        "PHP and BinX side by side",
        include_str!("../docs/from-php.md"),
    ),
    (
        "security",
        "What BinX checks, and what the unchecked modes give up",
        include_str!("../docs/security.md"),
    ),
    (
        "stability",
        "The promise: code that compiles keeps compiling, what may change and when, editions, and what isn't covered",
        include_str!("../docs/stability.md"),
    ),
    (
        "critical-systems",
        "For systems that can't fail: memory, real-time, priorities, the boundary with C, package permissions, SBOM, reproducible builds, compatibility, and the gaps",
        include_str!("../docs/critical-systems.md"),
    ),
    (
        "critical-mode",
        "`\"critical\": true`: the rules for programs that can't fail (loops, waits, queues and memory with a limit, no recursion, no C), what to write instead, and `@endless`",
        include_str!("../docs/critical-mode.md"),
    ),
    (
        "spec",
        "The specification: what defines BinX exactly, how its parts fit together, and the words with a fixed meaning (must, unspecified, implementation-defined)",
        include_str!("../docs/spec.md"),
    ),
    (
        "spec-grammar",
        "The specification's grammar: source text, comments, line breaks and when a line continues, tokens, the syntax in EBNF, precedence, and every ambiguity and how it's resolved",
        include_str!("../docs/spec-grammar.md"),
    ),
    (
        "spec-semantics",
        "The specification's semantics: name resolution, every type's exact rules (overflow, rounding, indexing), static rules, evaluation order, processes and channels, memory, and what's guaranteed or unspecified",
        include_str!("../docs/spec-semantics.md"),
    ),
    (
        "c-libraries",
        "Using C libraries: extern fn, the C in a package's folder c/, what crosses over (numbers, text, bytes and their optionals), binx.h, building and calling it safely, and binx.json's \"c\"",
        include_str!("../docs/c-libraries.md"),
    ),
    (
        "sandbox",
        "The sandbox: binx.json's \"sandbox\" limits a program, through the operating system, to the network or not, the folders it lists, and never starting other programs; \"strict_network\" lists the only servers it may connect to",
        include_str!("../docs/sandbox.md"),
    ),
    (
        "network-faults",
        "Network failures you can replay: binx test --seeds --faults, a simulated network that delays, splits, drops and refuses by a seed",
        include_str!("../docs/network-faults.md"),
    ),
    (
        "memory",
        "How memory works without a garbage collector: reference counting, copy-on-write, costs, comparison with other languages",
        include_str!("../docs/memory.md"),
    ),
    (
        "web",
        "Answering web requests: routes, reading the address, forms, uploads and cookies, filling a type, redirects, who is asking, and testing it",
        include_str!("../docs/web.md"),
    ),
    (
        "http-client",
        "Calling other servers: settings, retries, redirects, downloads, and faking answers in tests",
        include_str!("../docs/http-client.md"),
    ),
    (
        "databases",
        "Rows that fill your types, values inside the SQL, SQL checked against migrations when it compiles, binx.json's \"database\", writing a driver",
        include_str!("../docs/databases.md"),
    ),
    (
        "sqlite",
        "The built-in database: queries, transactions, prepared statements, backups, time limits and pools",
        include_str!("../docs/sqlite.md"),
    ),
    (
        "protobuf",
        "Protocol Buffers: what binx protoc makes from .proto files, and how to use it",
        include_str!("../docs/protobuf.md"),
    ),
    (
        "attributes",
        "Settings on functions (@inline, @unchecked, @sql, @html, @trusted, @ignorable) and attributes (#[Sensitive], #[Tag])",
        include_str!("../docs/attributes.md"),
    ),
    (
        "security-guide",
        "Making a program safe, step by step: sandbox, servers it may call, secrets, traps, recorded behaviour",
        include_str!("../docs/security-guide.md"),
    ),
    (
        "server-limits",
        "Servers that strangers can't fill: net.serve, tls.serve, net.Limits, http.Limits, why there are limits and how to raise them",
        include_str!("../docs/server-limits.md"),
    ),
];

/// Longest tool output sent back, so a program printing in a loop can't
/// flood the assistant.
const MAX_OUTPUT: usize = 60_000;

const TOOLS: &str = r#"[
  {
    "name": "check",
    "title": "Check BinX code",
    "description": "Type-check BinX code without building it, and give the compiler's errors and warnings exactly as it prints them, each with its line and a help line saying what to write instead. Give either `path` (a .bx file; its imports and binx.json are used) or `code` (a whole program). Run it after every change.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "A .bx file, relative to the project folder or absolute"},
        "code": {"type": "string", "description": "A whole BinX program, instead of a path"}
      }
    }
  },
  {
    "name": "run",
    "title": "Run a BinX program",
    "description": "Compile and run a BinX program, and give its exit code, standard output, standard error, the time it took and the most memory it used. Give `path` or `code`. Programs that don't finish are stopped after `timeout_seconds` (default 10). Don't use it for servers that never end: check them instead.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "A .bx file with fn main()"},
        "code": {"type": "string", "description": "A whole BinX program, instead of a path"},
        "args": {"type": "array", "items": {"type": "string"}, "description": "Arguments for the program (os.args())"},
        "stdin": {"type": "string", "description": "Text given to the program on standard input"},
        "flags": {"type": "array", "items": {"type": "string"}, "description": "Build flags, like --no-preempt or --unchecked"},
        "timeout_seconds": {"type": "number", "description": "Stop the program after this long (default 10, at most 300)"}
      }
    }
  },
  {
    "name": "format",
    "title": "Format BinX code",
    "description": "Format BinX code the one standard way (binx fmt): indentation, spacing, braces. Comments are kept. Give `code` to get it back formatted, or `path` to format a file in place.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "A .bx file to format in place"},
        "code": {"type": "string", "description": "BinX code to format and give back"}
      }
    }
  },
  {
    "name": "test",
    "title": "Run BinX tests",
    "description": "Run tests with binx test: the test_... functions in files ending in _test.bx. Give a file or folder in `path`, or nothing for the whole project. Gives each test's result and the failures with their file and line.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "A _test.bx file or a folder (default: the project)"},
        "timeout_seconds": {"type": "number", "description": "Stop after this long (default 120, at most 600)"}
      }
    }
  },
  {
    "name": "failures",
    "title": "Where failures go",
    "description": "binx check --failures: for each function, the kinds of failure it can give its caller (NotFound, Invalid, ...) and where each comes from, every place a failure is handled, and what can stop the program. Give `path` or `code`.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "A .bx file"},
        "code": {"type": "string", "description": "A whole BinX program, instead of a path"}
      }
    }
  },
  {
    "name": "docs",
    "title": "Read the BinX docs",
    "description": "The BinX documentation, built into this compiler so it matches it exactly. With no arguments: the list of topics. With `topic`: that whole document. With `search`: every section, in any topic, that mentions the words (for example \"catch\", \"Map\", \"channel(\", \"read_line\", an error message).",
    "inputSchema": {
      "type": "object",
      "properties": {
        "topic": {"type": "string", "description": "language, stdlib, concurrency, errors, cli, testing, packages, settings, sqlite, http-client, from-php or security"},
        "search": {"type": "string", "description": "Words to look for"}
      }
    }
  }
]"#;

const INSTRUCTIONS: &str = "BinX is a compiled language with PHP-like syntax, no null, results instead of exceptions, and Erlang-style processes. Before writing BinX, read the `language` topic with the docs tool if you don't know the language well. After writing or changing code, call `check` and fix every error using its help line, then `format`, then `run` or `test`. Never guess a standard-library function: search the docs.";

pub fn serve(args: &[String]) {
    if let Some(a) = args.first() {
        crate::mistyped(format!("unexpected `{a}`: `binx mcp` takes no arguments"));
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut tmp = Scratch::new();
    for line in stdin.lock().split(b'\n') {
        let Ok(line) = line else { break };
        if line.trim_ascii().is_empty() {
            continue;
        }
        // A line that isn't UTF-8 is answered like any other that can't be read.
        let msg = match std::str::from_utf8(&line) {
            Ok(text) => jsonv::parse(text).map_err(|e| e.to_string()),
            Err(_) => Err("the line isn't UTF-8".to_string()),
        };
        let reply = match msg {
            Ok(msg) => answer(&msg, &mut tmp),
            Err(e) => Some(error_reply(&J::Null, -32700, &format!("not JSON: {e}"))),
        };
        if let Some(r) = reply {
            let _ = writeln!(out, "{}", r.compact());
            let _ = out.flush();
        }
    }
}

/// The versions of the protocol that this server speaks. The tools need nothing newer than
/// the first one.
const VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// What a line gets: several messages in a list, which one version has, get a list.
fn answer(msg: &J, tmp: &mut Scratch) -> Option<J> {
    match msg {
        J::Arr(all) if !all.is_empty() => {
            let replies: Vec<J> = all.iter().filter_map(|m| handle(m, tmp)).collect();
            (!replies.is_empty()).then_some(J::Arr(replies))
        }
        one => handle(one, tmp),
    }
}

/// One message: a reply for a request, none for a notification.
fn handle(msg: &J, tmp: &mut Scratch) -> Option<J> {
    let Some(method) = msg.get("method").and_then(J::str) else {
        // An answer to something: nothing was asked, so there's nothing to do with it.
        if msg.get("result").is_some() || msg.get("error").is_some() {
            return None;
        }
        // Without an answer, who asked would wait for ever.
        let id = msg.get("id").cloned().unwrap_or(J::Null);
        return Some(error_reply(
            &id,
            -32600,
            "not a request: it has no `method`",
        ));
    };
    let id = msg.get("id")?.clone(); // no id: a notification, never answered
    let params = msg.get("params").cloned().unwrap_or(J::Obj(Vec::new()));
    let result = match method {
        "initialize" => {
            // The version the client asks for, when it's one of ours.
            let asked = params.get("protocolVersion").and_then(J::str);
            let known = asked.filter(|v| VERSIONS.contains(v));
            let version = known.unwrap_or("2025-06-18");
            obj(vec![
                ("protocolVersion", s(version)),
                (
                    "capabilities",
                    obj(vec![("tools", obj(vec![("listChanged", J::Bool(false))]))]),
                ),
                (
                    "serverInfo",
                    obj(vec![
                        ("name", s("binx")),
                        ("title", s("BinX")),
                        ("version", s(VERSION)),
                    ]),
                ),
                ("instructions", s(INSTRUCTIONS)),
            ])
        }
        "ping" => obj(vec![]),
        "tools/list" => obj(vec![(
            "tools",
            jsonv::parse(TOOLS).expect("the tool list is JSON"),
        )]),
        "tools/call" => {
            let name = params.get("name").and_then(J::str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or(J::Obj(Vec::new()));
            let (text, is_error) = match call(name, &args, tmp) {
                Ok(t) => (t, false),
                Err(t) => (t, true),
            };
            obj(vec![
                (
                    "content",
                    J::Arr(vec![obj(vec![("type", s("text")), ("text", s(&text))])]),
                ),
                ("isError", J::Bool(is_error)),
            ])
        }
        _ => {
            return Some(error_reply(
                &id,
                -32601,
                &format!("binx mcp doesn't know the method `{method}`"),
            ))
        }
    };
    Some(obj(vec![
        ("jsonrpc", s("2.0")),
        ("id", id),
        ("result", result),
    ]))
}

/// A tool call: Ok(text) for the assistant, or Err(text) when the call
/// itself was wrong (a missing argument, an unknown tool).
fn call(name: &str, args: &J, tmp: &mut Scratch) -> Result<String, String> {
    let arg = |k: &str| args.get(k).and_then(J::str).map(str::to_string);
    // A number or a Bool among them is its text. What isn't a list would be left out without
    // a word, and the answer be another program's.
    let list = |k: &str| -> Result<Vec<String>, String> {
        let wrong = || format!("`{k}` must be a list of texts, like [\"--port\", \"8080\"]");
        match args.get(k) {
            Some(J::Arr(xs)) => xs
                .iter()
                .map(|x| match x {
                    J::Str(s) => Ok(s.clone()),
                    J::Num(_) | J::Bool(_) => Ok(x.compact()),
                    _ => Err(wrong()),
                })
                .collect(),
            None | Some(J::Null) => Ok(Vec::new()),
            _ => Err(wrong()),
        }
    };
    let timeout = match args.get("timeout_seconds") {
        None | Some(J::Null) => None,
        Some(J::Num(n)) if *n > 0.0 => Some(*n),
        _ => return Err("`timeout_seconds` must be a number above 0".into()),
    };
    let seconds = |default: f64, max: f64| timeout.map_or(default, |n| n.min(max));
    match name {
        "check" => {
            let src = source(&arg("path"), &arg("code"), tmp)?;
            let r = binx_in(src.cwd.as_deref(), &["check".into(), src.arg.clone()], 60.0);
            // On success, binx prints `ok: file`; keep only other notes
            // (settings, warnings).
            let all = r.both();
            let notes = all
                .lines()
                .filter(|l| !l.starts_with("ok: "))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(if r.ok() && notes.trim().is_empty() {
                "no errors".into()
            } else if r.ok() {
                format!("no errors\n\n{}", notes.trim_end())
            } else {
                format!("the compiler found errors:\n\n{}", r.both())
            })
        }
        "failures" => {
            let src = source(&arg("path"), &arg("code"), tmp)?;
            let r = binx_in(
                src.cwd.as_deref(),
                &["check".into(), "--failures".into(), src.arg.clone()],
                60.0,
            );
            Ok(r.both())
        }
        "run" => {
            let src = source(&arg("path"), &arg("code"), tmp)?;
            let n = tmp.next();
            let exe = tmp.dir().join(format!("program-{n}"));
            let mut build = vec!["build".to_string()];
            build.extend(list("flags")?);
            build.extend([src.arg.clone(), "-o".into(), exe.display().to_string()]);
            let b = binx_in(src.cwd.as_deref(), &build, 120.0);
            if !b.ok() {
                return Ok(format!("it doesn't compile:\n\n{}", b.both()));
            }
            let limit = seconds(10.0, 300.0);
            let r = run(
                Command::new(&exe).args(list("args")?),
                arg("stdin").as_deref(),
                limit,
            );
            let _ = std::fs::remove_file(&exe);
            let mut text = String::new();
            if !b.stderr.trim().is_empty() {
                text.push_str(&format!("build notes:\n{}\n\n", b.stderr.trim_end()));
            }
            text.push_str(&match r.code {
                _ if r.timed_out => format!("stopped after {limit} seconds: it was still running"),
                Some(c) => format!("exit code {c}"),
                None => "ended by a signal".into(),
            });
            text.push_str(&format!(", {:.3} s", r.seconds));
            if let Some(mb) = r.max_mb {
                text.push_str(&format!(", at most {mb:.1} MB of memory"));
            }
            text.push_str(&format!("\n\nstandard output:\n{}", clip(&r.stdout)));
            if !r.stderr.is_empty() {
                text.push_str(&format!("\n\nstandard error:\n{}", clip(&r.stderr)));
            }
            Ok(text)
        }
        "format" => match (arg("path"), arg("code")) {
            (_, Some(code)) => crate::fmt::format(&code).map_err(|d| {
                format!(
                    "it can't be formatted until it parses:\n\n{}",
                    render(&code, &d)
                )
            }),
            (Some(p), None) => {
                let r = binx(&["fmt".into(), p.clone()], None, 60.0);
                if r.ok() {
                    Ok(format!(
                        "{}\n{}",
                        r.both().trim_end(),
                        std::fs::read_to_string(&p).unwrap_or_default()
                    ))
                } else {
                    Ok(r.both())
                }
            }
            _ => Err("give `code` or `path`".into()),
        },
        "test" => {
            let mut a = vec!["test".to_string()];
            if let Some(p) = arg("path") {
                a.push(p);
            }
            let r = binx(&a, None, seconds(120.0, 600.0));
            Ok(r.both())
        }
        "docs" => docs(arg("topic").as_deref(), arg("search").as_deref()),
        _ => Err(format!(
            "there is no tool `{name}`: the tools are check, run, format, test, failures and docs"
        )),
    }
}

fn docs(topic: Option<&str>, search: Option<&str>) -> Result<String, String> {
    if let Some(t) = topic {
        let t = t.trim().trim_end_matches(".md");
        return DOCS
            .iter()
            .find(|(name, _, _)| *name == t)
            .map(|(_, _, text)| text.to_string())
            .ok_or_else(|| format!("there is no topic `{t}`: {}", topic_names()));
    }
    if let Some(q) = search {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Err("give words to search for".into());
        }
        let mut out = String::new();
        let mut found = 0;
        for (name, _, text) in DOCS {
            for section in sections(text) {
                let low = section.to_lowercase();
                if words.iter().all(|w| low.contains(w.as_str())) {
                    found += 1;
                    if out.len() < MAX_OUTPUT {
                        out.push_str(&format!("--- {name}\n{}\n\n", section.trim_end()));
                    }
                }
            }
        }
        return Ok(if found == 0 {
            format!(
                "nothing in the docs mentions all of: {q}. Topics: {}",
                topic_names()
            )
        } else {
            format!("{found} sections mention it:\n\n{}", clip(&out))
        });
    }
    let mut out = String::from(
        "BinX documentation topics (call docs with `topic`, or `search` for words):\n\n",
    );
    for (name, what, _) in DOCS {
        out.push_str(&format!("- {name}: {what}\n"));
    }
    Ok(out)
}

fn topic_names() -> String {
    DOCS.iter()
        .map(|(n, _, _)| *n)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A document cut at its `##` and `###` headings, each piece with its heading.
fn sections(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
        }
        if !in_code
            && (line.starts_with("## ") || line.starts_with("### "))
            && !cur.trim().is_empty()
        {
            out.push(std::mem::take(&mut cur));
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// The file to work on: `path` as given, or `code` written to a scratch file.
/// What to give `binx`: the file, and the folder to run it from (code sent
/// as text is `main.bx` in a scratch folder, so messages say `main.bx:3`).
struct Src {
    cwd: Option<PathBuf>,
    arg: String,
}

fn source(path: &Option<String>, code: &Option<String>, tmp: &mut Scratch) -> Result<Src, String> {
    match (path, code) {
        (_, Some(code)) => {
            let n = tmp.next();
            let dir = tmp.dir().join(format!("code-{n}"));
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("can't write a scratch file: {e}"))?;
            std::fs::write(dir.join("main.bx"), code)
                .map_err(|e| format!("can't write a scratch file: {e}"))?;
            Ok(Src {
                cwd: Some(dir),
                arg: "main.bx".into(),
            })
        }
        (Some(p), None) => {
            if PathBuf::from(p).is_file() {
                Ok(Src {
                    cwd: None,
                    arg: p.clone(),
                })
            } else {
                Err(format!(
                    "there is no file {p} (from {})",
                    std::env::current_dir()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                ))
            }
        }
        (None, None) => Err("give `path` (a .bx file) or `code` (a whole program)".into()),
    }
}

fn render(code: &str, d: &crate::diag::Diag) -> String {
    crate::diag::render(d, "main.bx", code, false)
}

fn clip(s: &str) -> String {
    if s.len() <= MAX_OUTPUT {
        return s.to_string();
    }
    let mut end = MAX_OUTPUT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n... ({} more bytes not shown)",
        &s[..end],
        s.len() - end
    )
}

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
    seconds: f64,
    max_mb: Option<f64>,
}

impl Ran {
    fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
    fn both(&self) -> String {
        let mut t = format!("{}{}", self.stdout, self.stderr);
        if self.timed_out {
            t.push_str("\n(stopped: it took too long)");
        }
        clip(t.trim_end())
    }
}

/// Runs this binx with `args`.
fn binx(args: &[String], stdin: Option<&str>, seconds: f64) -> Ran {
    let me = crate::update::me().unwrap_or_else(|_| PathBuf::from("binx"));
    run(Command::new(me).args(args), stdin, seconds)
}

/// The same, from folder `cwd` when given.
fn binx_in(cwd: Option<&Path>, args: &[String], seconds: f64) -> Ran {
    let me = crate::update::me().unwrap_or_else(|_| PathBuf::from("binx"));
    let mut cmd = Command::new(me);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    run(cmd.args(args), None, seconds)
}

/// Runs a command with a time limit, collecting its output.
fn run(cmd: &mut Command, stdin: Option<&str>, seconds: f64) -> Ran {
    let start = Instant::now();
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let (mut child, group) = match crate::child::Group::spawn(cmd) {
        Ok(c) => c,
        Err(e) => {
            return Ran {
                code: Some(127),
                stdout: String::new(),
                stderr: format!("can't start it: {e}"),
                timed_out: false,
                seconds: 0.0,
                max_mb: None,
            }
        }
    };
    if let (Some(text), Some(mut w)) = (stdin, child.stdin.take()) {
        let text = text.to_string();
        std::thread::spawn(move || {
            let _ = w.write_all(text.as_bytes());
        });
    }
    // Read both pipes on threads, so a program filling one can't block.
    let o = child.stdout.take().expect("piped");
    let e = child.stderr.take().expect("piped");
    let to = std::thread::spawn(move || crate::child::keep(o, MOST_SAID));
    let te = std::thread::spawn(move || crate::child::keep(e, MOST_SAID));
    let limit = Duration::from_secs_f64(seconds);
    let pid = child.id() as i32;
    let mut timed_out = false;
    // wait4 rather than Child::wait: it also gives the child's own peak
    // memory (getrusage would give the largest of every child so far,
    // compiler runs included).
    let mut st = 0i32;
    let mut ru = [0i64; 18];
    while !group.program_ended() {
        if start.elapsed() > limit {
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    group.end(); // with all that it started
    let reaped = unsafe { wait4(pid, &mut st, 0, &mut ru) } == pid;
    let secs = start.elapsed().as_secs_f64();
    let out = String::from_utf8_lossy(&to.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&te.join().unwrap_or_default()).into_owned();
    // The exit code when it exited (not killed by a signal).
    let code = (reaped && st & 0x7f == 0).then_some((st >> 8) & 0xff);
    // ru_maxrss follows two timevals (4 longs): bytes on macOS, KB on Linux.
    let rss = ru[4] as f64;
    let max_mb = reaped.then(|| {
        if cfg!(target_os = "macos") {
            rss / 1048576.0
        } else {
            rss / 1024.0
        }
    });
    Ran {
        code,
        stdout: out,
        stderr: err,
        timed_out,
        seconds: secs,
        max_mb,
    }
}

/// Of what a program prints, the first bytes and the last that are kept.
const MOST_SAID: usize = 16 << 20;

extern "C" {
    fn wait4(pid: i32, status: *mut i32, options: i32, rusage: *mut [i64; 18]) -> i32;
}

/// A scratch folder for code sent as text, removed when the server ends.
struct Scratch {
    dir: Option<PathBuf>,
    n: u64,
}

impl Scratch {
    fn new() -> Self {
        Scratch { dir: None, n: 0 }
    }
    fn dir(&mut self) -> &Path {
        self.dir
            .get_or_insert_with(|| crate::private_dir("mcp").unwrap_or_else(|e| crate::fail(e)))
    }
    fn next(&mut self) -> u64 {
        self.n += 1;
        self.n
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn error_reply(id: &J, code: i64, message: &str) -> J {
    obj(vec![
        ("jsonrpc", s("2.0")),
        ("id", id.clone()),
        (
            "error",
            obj(vec![("code", J::Num(code as f64)), ("message", s(message))]),
        ),
    ])
}

fn obj(kv: Vec<(&str, J)>) -> J {
    J::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

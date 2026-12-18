//! `binx lsp`, driven as an editor drives it: messages over stdin and
//! stdout, on a small project of two files.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const MAIN: &str = r#"import shapes
import http

type User {
  name: String
  age: Int
}

fn greet(u: User) -> String {
  "Hello, {u.name}"
}

fn main() {
  let ana = User(name: "Ana", age: 31)
  print(greet(ana))
  print(shapes.area(2.0))
  for i in 0..3 {
    print(i * ana.age)
  }
}
"#;

const SHAPES: &str =
    "# The area of a circle, roughly.\nfn area(r: Float) -> Float {\n  3.14 * r * r\n}\n";

struct Lsp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Lsp {
    fn start(home: &Path) -> Lsp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_binx"))
            .arg("lsp")
            .env("BINX_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Lsp {
            child,
            input,
            output,
            next: 1,
        }
    }

    fn send(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    /// The next message, as text (its JSON pretty-printed: one key per line).
    fn recv(&mut self) -> String {
        let mut len = 0;
        loop {
            let mut line = String::new();
            self.output.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                len = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        self.output.read_exact(&mut body).unwrap();
        String::from_utf8(body).unwrap()
    }

    fn request(&mut self, method: &str, params: &str) -> String {
        let id = self.next;
        self.next += 1;
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        ));
        loop {
            let m = self.recv();
            if m.contains(&format!("\"id\": {id},")) {
                return m;
            }
        }
    }

    fn notify(&mut self, method: &str, params: &str) {
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","method":"{method}","params":{params}}}"#
        ));
    }

    /// The next diagnostics published for `uri`.
    fn diagnostics(&mut self, uri: &str) -> String {
        loop {
            let m = self.recv();
            if m.contains("publishDiagnostics") && m.contains(&format!("\"uri\": \"{uri}\"")) {
                return m;
            }
        }
    }
}

fn json(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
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

/// The position of `word` on the first line holding `line_has`.
fn pos(text: &str, line_has: &str, word: &str) -> String {
    let (i, l) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains(line_has))
        .unwrap();
    format!(
        r#"{{"line":{i},"character":{}}}"#,
        l.find(word).unwrap() + 1
    )
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-lsp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("app")).unwrap();
    d.canonicalize().unwrap()
}

#[test]
fn an_editor_session() {
    let d = temp("session");
    let app = d.join("app");
    fs::write(
        app.join("binx.json"),
        "{\"name\": \"shop\", \"edition\": \"2027\"}\n",
    )
    .unwrap();
    fs::write(app.join("main.bx"), MAIN).unwrap();
    fs::write(app.join("shapes.bx"), SHAPES).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let doc = |text: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(text)
        )
    };
    let at = |line_has: &str, word: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(MAIN, line_has, word)
        )
    };
    let mut lsp = Lsp::start(&d.join("home"));

    let init = lsp.request("initialize", "{}");
    for cap in [
        "hoverProvider",
        "definitionProvider",
        "completionProvider",
        "documentFormattingProvider",
    ] {
        assert!(init.contains(cap), "{init}");
    }

    // An error as it's typed, before saving: one argument too many.
    lsp.notify(
        "textDocument/didOpen",
        &doc(&MAIN.replace("greet(ana)", "greet(ana, 2)")),
    );
    let m = lsp.diagnostics(&uri);
    assert!(
        m.contains("`greet` takes 1 argument(s), but 2 were given"),
        "{m}"
    );
    assert!(m.contains("\"line\": 14,"), "{m}");

    // Fixed: what's left is the unused import, marked unnecessary (tag 1).
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(MAIN)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(
        m.contains("module `http` is imported but never used"),
        "{m}"
    );
    assert!(m.contains("\"tags\": [\n"), "{m}");
    assert!(!m.contains("argument"), "{m}");

    // Hover: types, and a function's signature with its comment.
    let h = lsp.request("textDocument/hover", &at("print(greet", "ana"));
    assert!(h.contains("ana: User"), "{h}");
    let h = lsp.request("textDocument/hover", &at("shapes.area", "area"));
    assert!(h.contains("fn shapes.area(r: Float) -> Float"), "{h}");
    assert!(h.contains("The area of a circle, roughly."), "{h}");
    let h = lsp.request("textDocument/hover", &at("i * ana", "age"));
    assert!(h.contains("age: Int"), "{h}");
    let h = lsp.request("textDocument/hover", &at("let ana", "ana"));
    assert!(h.contains("let ana: User"), "{h}");
    let h = lsp.request("textDocument/hover", &at("type User", "User"));
    assert!(h.contains("type User {"), "{h}");
    assert!(h.contains("age: Int"), "{h}");

    // Go to definition: a function, another file's, a variable, a type, a field.
    let def = |lsp: &mut Lsp, line_has: &str, word: &str| {
        lsp.request("textDocument/definition", &at(line_has, word))
    };
    let r = def(&mut lsp, "print(greet", "greet");
    assert!(r.contains("main.bx") && r.contains("\"line\": 8,"), "{r}");
    let r = def(&mut lsp, "shapes.area", "area");
    assert!(r.contains("shapes.bx") && r.contains("\"line\": 1,"), "{r}");
    let r = def(&mut lsp, "i * ana", "ana");
    assert!(
        r.contains("\"line\": 13,") && r.contains("\"character\": 6"),
        "{r}"
    );
    let r = def(&mut lsp, "fn greet", "User");
    assert!(r.contains("\"line\": 3,"), "{r}");
    let r = def(&mut lsp, "i * ana", "age");
    assert!(r.contains("\"line\": 5,"), "{r}");
    let r = def(&mut lsp, "for i in", "i");
    assert!(r.contains("\"line\": 16,"), "{r}");

    // Completion while typing: the last version that compiled answers.
    let typed = MAIN.replace("    print(i * ana.age)", "    print(i * ana.)\n    http.");
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&typed)
        ),
    );
    lsp.diagnostics(&uri);
    let (li, line) = typed
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("ana.)"))
        .unwrap();
    let col = line.find("ana.").unwrap() + 4;
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":{col}}}}}"#
        ),
    );
    for f in ["\"name\"", "\"age\""] {
        assert!(c.contains(f), "{c}");
    }
    assert!(!c.contains("\"while\""), "fields only after a dot: {c}");
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{},"character":9}}}}"#,
            li + 1
        ),
    );
    assert!(c.contains("\"serve\"") && c.contains("\"json\""), "{c}");
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":6}}}}"#
        ),
    );
    for name in [
        "\"i\"",
        "\"ana\"",
        "\"greet\"",
        "\"User\"",
        "\"shapes\"",
        "\"while\"",
        "\"print\"",
    ] {
        assert!(c.contains(name), "{name} in {c}");
    }

    // Into the standard library: written to ~/.binx/std so it can be opened.
    let src = MAIN.replace("import http\n", "import http\n\nfn up() {\n  http.serve(8080, fn_handler)\n}\n\nfn fn_handler(r: http.Request) -> http.Response {\n  http.text(\"ok\")\n}\n");
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&src)
        ),
    );
    lsp.diagnostics(&uri);
    let p = pos(&src, "http.serve", "serve");
    let r = lsp.request(
        "textDocument/definition",
        &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{p}}}"#),
    );
    assert!(r.contains("/std/") && r.contains("http.bx"), "{r}");
    let std_file = d
        .join("home/std")
        .join(env!("CARGO_PKG_VERSION"))
        .join("http.bx");
    assert!(fs::read_to_string(std_file).unwrap().contains("fn serve("));

    // Formatting gives the formatter's text.
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&MAIN.replace("  let ana", "      let ana"))
        ),
    );
    lsp.diagnostics(&uri);
    let f = lsp.request(
        "textDocument/formatting",
        &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"options":{{}}}}"#),
    );
    assert!(f.contains(&json(MAIN)), "{f}");

    // Errors in another file of the program show on that file, and are
    // cleared when they're gone.
    let shapes_uri = format!("file://{}", app.join("shapes.bx").display());
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{shapes_uri}","text":{}}}}}"#,
            json(&SHAPES.replace("3.14 * r * r", "3.14 * r * q"))
        ),
    );
    let m = lsp.diagnostics(&shapes_uri);
    assert!(m.contains("`q`"), "{m}");
    assert!(
        !m.contains("main"),
        "checked through main.bx, which imports it: {m}"
    );
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{shapes_uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(SHAPES)
        ),
    );
    let m = lsp.diagnostics(&shapes_uri);
    assert!(m.contains("\"diagnostics\": []"), "{m}");
    let h = lsp.request(
        "textDocument/hover",
        &format!(
            r#"{{"textDocument":{{"uri":"{shapes_uri}"}},"position":{}}}"#,
            pos(SHAPES, "3.14", "r")
        ),
    );
    assert!(h.contains("r: Float"), "{h}");
    lsp.notify(
        "textDocument/didClose",
        &format!(r#"{{"textDocument":{{"uri":"{shapes_uri}"}}}}"#),
    );
    let m = lsp.diagnostics(&shapes_uri);
    assert!(m.contains("\"diagnostics\": []"), "{m}");

    // Hover says what a function can fail with, and from where.
    let failing = "type Order {\n  id: Int\n}\n\nfn find(id: Int) -> Order! {\n  if id < 0 {\n    return Invalid(\"ids are positive\")\n  }\n  if id > 99 {\n    return NotFound(\"order {id}\")\n  }\n  Order(id)\n}\n\nfn total(id: Int) -> Int! {\n  let o = find(id) catch NotFound {\n    return 0\n  }\n  o.id\n}\n\nfn main() {\n  print(total(5) ?? 0)\n}\n";
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(failing)
        ),
    );
    let _ = lsp.diagnostics(&uri);
    let hover_in = |lsp: &mut Lsp, line_has: &str, word: &str| {
        lsp.request(
            "textDocument/hover",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
                pos(failing, line_has, word)
            ),
        )
    };
    let h = hover_in(&mut lsp, "fn find", "find");
    assert!(
        h.contains("Can fail with `Invalid` (line 7), `NotFound` (line 10)."),
        "{h}"
    );
    let h = hover_in(&mut lsp, "print(total", "total");
    assert!(
        h.contains("Can fail with `Invalid` (from `find`, line 16)."),
        "{h}"
    );
    assert!(!h.contains("`NotFound`"), "{h}");

    // Something it doesn't do is an error, not silence.
    let r = lsp.request("textDocument/rename", "{}");
    assert!(
        r.contains("-32601") && r.contains("binx doesn't handle textDocument/rename"),
        "{r}"
    );
    let r = lsp.request("shutdown", "null");
    assert!(r.contains("\"result\": null"), "{r}");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn files_that_dont_compile_yet() {
    let d = temp("scratch");
    let path = d.join("app/scratch.bx");
    let uri = format!("file://{}", path.display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    // A syntax error, in a file outside any project, not saved anywhere.
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json("fn main() {\n  if age => 18 {\n  }\n}\n")
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(m.contains("BinX uses `=>` only in closures"), "{m}");
    assert!(m.contains("\"line\": 1,"), "{m}");
    // Nothing compiled yet: completion offers keywords, hover nothing.
    let c = lsp.request(
        "textDocument/completion",
        &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":1,"character":2}}}}"#),
    );
    assert!(c.contains("\"match\""), "{c}");
    let h = lsp.request(
        "textDocument/hover",
        &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":1,"character":5}}}}"#),
    );
    assert!(h.contains("\"result\": null"), "{h}");
    // A reserved word (the newest edition, outside a project).
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json("fn main() {\n  let select = 1\n  print(select)\n}\n")
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(
        m.contains("`select` is a reserved word in edition 2027"),
        "{m}"
    );
    assert_eq!(m.matches("reserved word").count(), 2, "{m}");
    let _ = lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

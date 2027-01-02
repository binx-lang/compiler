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

  fn greet(self) -> String {
    "Hello, {self.name}"
  }
}

fn main() {
  let ana = User(name: "Ana", age: 31)
  print(ana.greet())
  print(shapes.area(2.0))
  for i in 0..3 {
    print(i * ana.age)
  }
}
"#;

// Its documentation is a `/* */` block, then a `#` line.
const SHAPES: &str = "/*\n * The area of a circle,\n * roughly.\n */\n# In square units.\nfn area(r: Float) -> Float {\n  3.14 * r * r\n}\n";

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
            let read = self.output.read_line(&mut line).unwrap();
            assert!(read > 0, "the server ended");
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
        &doc(&MAIN.replace("ana.greet()", "ana.greet(2)")),
    );
    let m = lsp.diagnostics(&uri);
    assert!(
        m.contains("`User.greet` takes 0 argument(s), but 1 were given"),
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
    let h = lsp.request("textDocument/hover", &at("print(ana.greet", "ana"));
    assert!(h.contains("ana: User"), "{h}");
    let h = lsp.request("textDocument/hover", &at("shapes.area", "area"));
    assert!(h.contains("fn shapes.area(r: Float) -> Float"), "{h}");
    assert!(
        h.contains("The area of a circle,\\nroughly.\\nIn square units."),
        "{h}"
    );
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
    let r = def(&mut lsp, "print(ana.greet", "greet");
    assert!(
        r.contains("main.bx") && r.contains("\"line\": 7,"),
        "the method inside `type User`: {r}"
    );
    let r = def(&mut lsp, "shapes.area", "area");
    assert!(r.contains("shapes.bx") && r.contains("\"line\": 5,"), "{r}");
    let r = def(&mut lsp, "i * ana", "ana");
    assert!(
        r.contains("\"line\": 13,") && r.contains("\"character\": 6"),
        "{r}"
    );
    let r = def(&mut lsp, "let ana = User", "User");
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
    // After a dot: the value's fields and its methods, nothing else.
    for f in [
        "\"name\"",
        "\"age\"",
        "\"greet\"",
        "fn User.greet(self) -> String",
    ] {
        assert!(c.contains(f), "{f} in {c}");
    }
    assert!(
        !c.contains("\"while\""),
        "fields and methods only after a dot: {c}"
    );
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{},"character":9}}}}"#,
            li + 1
        ),
    );
    assert!(c.contains("\"serve\"") && c.contains("\"json\""), "{c}");

    // A String's own methods, with what `find` can take; never the inner names.
    let text = typed.replace("ana.)", "ana.name.)");
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&text)
        ),
    );
    lsp.diagnostics(&uri);
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":{}}}}}"#,
            col + 5
        ),
    );
    for f in [
        "find(String, from: Int = 0) -> Int?",
        "\"find_last\"",
        "find_any(List[String], from: Int = 0) -> Int?",
    ] {
        assert!(c.contains(f), "{f} in {c}");
    }
    assert!(!c.contains("$find"), "{c}");
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&typed)
        ),
    );
    lsp.diagnostics(&uri);
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":6}}}}"#
        ),
    );
    for name in [
        "\"i\"",
        "\"ana\"",
        "\"User\"",
        "\"shapes\"",
        "\"while\"",
        "\"print\"",
    ] {
        assert!(c.contains(name), "{name} in {c}");
    }
    // A method is offered after a dot only, and BinX's inner names never.
    assert!(!c.contains("\"greet\""), "{c}");
    assert!(!c.contains('$'), "{c}");

    // Into the standard library: written to ~/.binx/std so it can be opened.
    let src = MAIN.replace("import http\n", "import http\n\nfn up() -> ! {\n  http.serve(8080, fn_handler)?\n}\n\nfn fn_handler(r: http.Request) -> http.Response {\n  http.text(\"ok\")\n}\n");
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

/// The first mistake of each function, not only of the program.
#[test]
fn every_wrong_function_in_the_editor() {
    let d = temp("many");
    fs::create_dir_all(&d).unwrap();
    let path = d.join("main.bx");
    let text = "fn one() -> Int {\n  \"a\"\n}\n\nfn main() {\n  print(one() + two)\n}\n";
    fs::write(&path, text).unwrap();
    let uri = format!("file://{}", path.display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify("initialized", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","languageId":"binx","version":1,"text":{}}}}}"#,
            json(text)
        ),
    );
    let said = lsp.diagnostics(&uri);
    assert_eq!(said.matches("\"severity\": 1").count(), 2, "{said}");
    assert!(said.contains("`two` is not declared"), "{said}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    let _ = lsp.child.wait();
    let _ = fs::remove_dir_all(&d);
}

/// A critical program's rules (src/critical.rs), where you write.
#[test]
fn a_critical_program_in_the_editor() {
    let d = temp("critical");
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("binx.json"),
        r#"{"name": "pump", "edition": "2027", "critical": true, "processes": {"memory": {"each": "16 MB", "together": "64 MB"}}, "sandbox": true}"#,
    )
    .unwrap();
    let path = d.join("main.bx");
    let text = "fn main() {\n  while true {\n    break\n  }\n}\n";
    fs::write(&path, text).unwrap();
    let uri = format!("file://{}", path.display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify("initialized", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","languageId":"binx","version":1,"text":{}}}}}"#,
            json(text)
        ),
    );
    let said = lsp.diagnostics(&uri);
    assert!(said.contains("this loop never ends by itself"), "{said}");
    assert!(said.contains("\"line\": 1"), "{said}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    let _ = lsp.child.wait();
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
    // A mistake that ends in the middle of a letter.
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json("fn main() {\n  print(\"\\été\")\n}\n")
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(m.contains("unknown escape sequence"), "{m}");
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
    // A calculation's errors, as errors: unused code is greyed (tag 1).
    for (code, error) in [
        ("let b = a +\n    1", "without parentheses"),
        ("let b = a\n    - 1", "goes nowhere"),
    ] {
        lsp.notify(
            "textDocument/didChange",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
                json(&format!(
                    "fn main() {{\n  let a = 1\n  {code}\n  print(b)\n}}\n"
                ))
            ),
        );
        let m = lsp.diagnostics(&uri);
        assert!(m.contains(error) && !m.contains("\"tags\""), "{m}");
    }
    let _ = lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

/// While a line isn't finished, the editor answers for the text on the screen: what was
/// under the pointer used to be looked up where it stood before the change.
#[test]
fn places_move_with_what_is_typed() {
    let d = temp("moved");
    let uri = format!("file://{}", d.join("app/a.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    let good = "// tiny\nfn price(city: String) -> Int {\n  city.len()\n}\n\nfn weight(boxes: Int) -> Int {\n  boxes * 2\n}\n\nfn main() {\n  let a = price(\"x\")\n  let b = weight(3)\n  print(\"{a} {b}\")\n}\n";
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(good)
        ),
    );
    lsp.diagnostics(&uri);
    let mut ask = |text: &str, line: usize, character: usize| {
        lsp.notify(
            "textDocument/didChange",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
                json(text)
            ),
        );
        assert!(lsp.diagnostics(&uri).contains("\"severity\": 1"));
        ["hover", "definition"].map(|what| {
            lsp.request(
                &format!("textDocument/{what}"),
                &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{character}}}}}"#),
            )
        })
    };
    // A line above it that isn't finished.
    let typed = good.replace("  let b", "  let z = \n  let b");
    let [hover, place] = ask(&typed, 12, 12);
    assert!(hover.contains("fn weight(boxes: Int) -> Int"), "{hover}");
    assert!(hover.contains("\"line\": 12,"), "{hover}");
    assert!(place.contains("\"line\": 5,"), "{place}");
    // At the top of the file: every declaration moved too.
    let typed = good.replace("// tiny\n", "// tiny\nfn new(\n");
    let [hover, place] = ask(&typed, 12, 12);
    assert!(hover.contains("fn weight(boxes: Int) -> Int"), "{hover}");
    assert!(place.contains("\"line\": 6,"), "{place}");
    // A word that wasn't there when it compiled.
    let typed = good.replace("weight(3)", "weight(3) + price(");
    let [hover, place] = ask(&typed, 11, 24);
    assert!(hover.contains("\"result\": null"), "{hover}");
    assert!(place.contains("\"result\": null"), "{place}");
    let _ = fs::remove_dir_all(&d);
}

/// A list's `map`, `filter` and `sort_by` become functions of the compiler's, and so does a
/// closure: their names stay inside.
#[test]
fn the_editor_shows_only_names_that_were_written() {
    let d = temp("made");
    let uri = format!("file://{}", d.join("app/a.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    let text = "type City {\n  name: String\n  pop: Int\n}\n\nfn main() -> ! {\n  var cities = [City(\"Laval\", 4), City(\"Montreal\", 5)]\n  cities.sort_by(fn(c) => c.name)\n  cities.sort_with(fn(a: City, b: City) -> Bool { a.pop < b.pop })\n  let names = cities.map(fn(c) => c.name)\n  let keep = fn(c: City) => c.pop > 1\n  let big = cities.filter(keep)\n  print(\"{names.join(\" \")} {big.len()}\")\n}\n";
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(text)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "{m}");
    let mut ask = |what: &str, line: usize, character: usize| {
        lsp.request(
            &format!("textDocument/{what}"),
            &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{character}}}}}"#),
        )
    };
    for (line, l) in text.lines().enumerate() {
        for character in 0..=l.len() {
            let h = ask("hover", line, character);
            let inner = h.contains("$list") || h.contains("$closure") || h.contains("main$");
            assert!(!inner, "{}:{}: {h}", line + 1, character + 1);
        }
    }
    for (line, word, shown, decl) in [
        (7, "cities.sort_by", "cities: List[City]", 6),
        (9, "cities.map", "cities: List[City]", 6),
        (8, "City, b", "type City", 0),
        (10, "City)", "type City", 0),
        (11, "cities.filter", "cities: List[City]", 6),
    ] {
        let at = text.lines().nth(line).unwrap().find(word).unwrap() + 1;
        let h = ask("hover", line, at);
        assert!(h.contains(shown), "{word}: {h}");
        let place = ask("definition", line, at);
        assert!(
            place.contains(&format!("\"line\": {decl},")),
            "{word}: {place}"
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// Every kind of code, and every position in it: hover, definition and
/// completion answer everywhere (or say nothing), never crash, and get the
/// constructs right that a simple program doesn't have.
#[test]
fn every_position_of_every_construct() {
    const SRC: &str = r#"import time

type Point {
  x: Int
  y: Int

  fn shift(self, by: Int) -> Point {
    Point(x: self.x + by, y: self.y + by)
  }
}

enum Shape {
  Circle(r: Float)
  Rect(w: Int, h: Int)
  Dot

  fn area(self) -> Float {
    match self {
      Circle(r) -> 3.14 * r * r
      Rect(w, h) -> (w * h).to_float()
      Dot -> 0.0
    }
  }
}

fn parse(text: String) -> Int! {
  let n = text.to_int() ?? -1
  if n < 0 {
    return Invalid("not a number: {text}")
  }
  n
}

fn worker(jobs: Channel[Int], done: Channel[Int]) {
  var sum = 0
  while true {
    let job = jobs.receive() ?? -1
    if job < 0 {
      break
    }
    sum += job
  }
  done.send(sum)
}

fn main() {
  let shapes = [Circle(1.5), Rect(2, 3), Dot]
  var total = 0.0
  for s in shapes {
    total = total + s.area()
  }
  var ages: Map[String, Int] = {"Ana": 31, "Rui": 25}
  ages["Zoe"] = 40
  let rate = 2
  let double = fn(n: Int) => n * rate
  let n = parse("42") catch e {
    0
  }
  let p = Point(x: 1, y: 2).shift(double(n))
  let label = if p.x > 10 { "far" } else { "near" }
  let jobs: Channel[Int] = channel()
  let done: Channel[Int] = channel()
  spawn worker(jobs, done)
  jobs.send(3)
  jobs.close()
  let t = time.now()
  print("{total} {ages.len()} {p.y} {label} {done.receive() ?? 0} {t.year()}")
}
"#;
    let d = temp("positions");
    let app = d.join("app");
    fs::write(
        app.join("binx.json"),
        "{\"name\": \"shop\", \"edition\": \"2027\"}\n",
    )
    .unwrap();
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let at = |line: usize, col: usize| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{col}}}}}"#
        )
    };
    // Every word's first and middle character, on every line.
    let mut asked = 0;
    for (li, line) in SRC.lines().enumerate() {
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                for col in [start, (start + i) / 2] {
                    for method in [
                        "textDocument/hover",
                        "textDocument/definition",
                        "textDocument/completion",
                    ] {
                        let r = lsp.request(method, &at(li, col));
                        assert!(r.contains("\"result\""), "{method} at {li}:{col}: {r}");
                        asked += 1;
                    }
                }
            } else {
                i += 1;
            }
        }
    }
    assert!(asked > 600, "{asked}");
    let find = |has: &str, word: &str| -> (usize, usize) {
        let (li, l) = SRC
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(has))
            .unwrap();
        (li, l.find(word).unwrap() + 1)
    };
    // A case's field, bound by `match`.
    let (l, c) = find("Circle(r) ->", "r * r");
    let h = lsp.request("textDocument/hover", &at(l, c));
    assert!(h.contains("Float"), "{h}");
    // An enum, a case, a struct's field, a closure.
    let (l, c) = find("enum Shape", "Shape");
    let h = lsp.request("textDocument/hover", &at(l, c));
    assert!(h.contains("Shape"), "{h}");
    let (l, c) = find("Circle(1.5)", "Rect");
    let r = lsp.request("textDocument/definition", &at(l, c));
    assert!(
        r.contains("\"line\": 13"),
        "Rect is declared on line 14: {r}"
    );
    let (l, c) = find("Point(x: 1, y: 2).shift", "double");
    let h = lsp.request("textDocument/hover", &at(l, c));
    assert!(h.contains("fn(Int) -> Int"), "{h}");
    let (l, c) = find("Point(x: self.x + by", "x + by");
    let r = lsp.request("textDocument/definition", &at(l, c));
    assert!(r.contains("\"line\": 3"), "x is declared on line 4: {r}");
    // After a dot: an enum value's methods, a Map's, a channel's, a module's.
    for (has, word, want) in [
        ("{ages.len()}", "len()}", "\"keys\""),
        ("jobs.send(3)", "send", "\"close\""),
        ("let t = time.now()", "now", "\"now\""),
        ("let job = jobs.receive()", "receive", "\"receive\""),
    ] {
        let (l, c) = find(has, word);
        let r = lsp.request("textDocument/completion", &at(l, c - 1));
        assert!(r.contains(want), "{has}: {r}");
    }
    // Inside a match arm and a catch block: their names are offered.
    let (l, _) = find("Rect(w, h) ->", "Rect");
    let r = lsp.request("textDocument/completion", &at(l, 18));
    assert!(r.contains("\"w\"") && r.contains("\"h\""), "{r}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

/// After `req.`: what a request has, the two calls that fill a type, and
/// what this file adds with `extend`. After `http.`: no private type.
#[test]
fn a_request_in_the_editor() {
    const SRC: &str = r#"import http

type NewOrder {
  city: String
}

extend http.Request {
  fn wants_json(self) -> Bool {
    (self.header("Accept") ?? "").contains("json")
  }
}

fn store(req: http.Request) -> http.Response! {
  let order: NewOrder = req.validated()
  http.text("{order.city} {req.wants_json()}")
}

fn main() -> ! {
  http.routes().post("/orders", store).serve(8080)
}
"#;
    let d = temp("request");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let mut after = |line_has: &str, dot: &str| {
        let (li, l) = SRC
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(line_has))
            .unwrap();
        let col = l.find(dot).unwrap() + dot.len();
        lsp.request(
            "textDocument/completion",
            &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":{col}}}}}"#),
        )
    };
    let c = after("req.validated()", "req.");
    for want in [
        "\"validated\"",
        "\"query_values\"",
        "\"query\"",
        "\"wants_json\"",
    ] {
        assert!(c.contains(want), "{want} in {c}");
    }
    let c = after("http.text(", "http.");
    assert!(c.contains("\"Upload\""), "{c}");
    assert!(!c.contains("\"Filler\""), "a private type: {c}");
    assert!(!c.contains('$'), "{c}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

/// After `letter.`: what the file offers from its other files too, and after
/// a value, the methods in every file of its type. No name of the compiler's.
#[test]
fn exported_names_in_the_editor() {
    let d = temp("exports");
    let app = d.join("app");
    fs::create_dir_all(app.join("parts")).unwrap();
    let write = |name: &str, text: &str| fs::write(app.join(name), text).unwrap();
    write(
        "letter.bx",
        "export parts.message.{Message, LIMIT, send}\n\nfn own() -> Int {\n  1\n}\n",
    );
    write(
        "parts/message.bx",
        "import message_text\n\nlet LIMIT = 5\n\ntype Message {\n  to: String\n}\n\nfn send() -> Int {\n  2\n}\n\nfn inside() -> Int {\n  3\n}\n",
    );
    write(
        "parts/message_text.bx",
        "import message.{Message}\n\nextend Message {\n  fn whole(self) -> String {\n    self.to\n  }\n}\n",
    );
    const SRC: &str = "import letter\n\nfn main() {\n  let m = letter.Message(\"Ana\")\n  print(m.whole())\n  print(\"{letter.LIMIT} {letter.send()} {letter.own()}\")\n}\n";
    write("main.bx", SRC);
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let mut ask = |method: &str, line: usize, col: usize| {
        let at = format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{col}}}}}"#
        );
        lsp.request(method, &at)
    };
    let c = ask("textDocument/completion", 3, 17);
    for want in ["\"Message\"", "\"LIMIT\"", "\"send\"", "\"own\""] {
        assert!(c.contains(want), "{want} in {c}");
    }
    assert!(!c.contains("\"inside\""), "it isn't exported: {c}");
    let c = ask("textDocument/completion", 4, 10);
    assert!(c.contains("\"whole\""), "{c}");
    let c = ask("textDocument/completion", 4, 3);
    assert!(c.contains("\"letter\"") && !c.contains("u0002"), "{c}");
    let r = ask("textDocument/definition", 3, 19);
    assert!(r.contains("message.bx") && r.contains("\"line\": 4"), "{r}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

/// Methods and constants as an editor shows them: a dot lists a value's
/// methods (private ones only inside its type), constants complete and
/// hover under their own names, and BinX's inner names never show.
#[test]
fn methods_and_constants_in_the_editor() {
    const SRC: &str = r#"let MAX_LINES = 3
let CITIES = ["Montreal", "Laval"]

type Order {
  city: String
  lines: List[Int]

  fn total(self) -> Int {
    var sum = 0
    for l in self.lines {
      sum += l
    }
    sum
  }

  var fn add(self, cents: Int) {
    if self.is_full() {
      return
    }
    self.lines.push(cents)
  }

  private fn is_full(self) -> Bool {
    self.lines.len() >= MAX_LINES
  }
}

fn main() {
  var o = Order(CITIES[0], [])
  o.add(250)
  print(o.total())
}
"#;
    let d = temp("methods");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let at = |line_has: &str, word: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(SRC, line_has, word)
        )
    };

    // A dot after a value: its fields and public methods, never `$` names.
    let after = |lsp: &mut Lsp, line_has: &str, dot_after: &str| {
        let (li, l) = SRC
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(line_has))
            .unwrap();
        let col = l.find(dot_after).unwrap() + dot_after.len() + 1;
        lsp.request(
            "textDocument/completion",
            &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":{col}}}}}"#),
        )
    };
    let c = after(&mut lsp, "print(o.total", "o");
    for want in [
        "\"city\"",
        "\"lines\"",
        "\"total\"",
        "\"add\"",
        "fn Order.total(self) -> Int",
        "var fn Order.add(self, cents: Int)",
    ] {
        assert!(c.contains(want), "{want} in {c}");
    }
    assert!(
        !c.contains("is_full"),
        "a private method stays inside its type: {c}"
    );
    assert!(!c.contains('$'), "{c}");
    // Inside the type, `self.` offers the private one too.
    let c = after(&mut lsp, "if self.is_full", "self");
    assert!(c.contains("private fn Order.is_full(self) -> Bool"), "{c}");

    // A dot after a list: every method lists have, but not those of a
    // `List[Byte]` only.
    let c = after(&mut lsp, "self.lines.push", "self.lines");
    for want in [
        "len() -> Int",
        "contains(Int) -> Bool",
        "find(Int) -> Int?",
        "slice(Int, Int) -> List[Int]",
        "pop() -> Int?",
        "remove_at(Int) -> Int",
        "\"sort()\"",
        "sort_by(key: fn(Int) -> key)",
        "sort_with(before: fn(Int, Int) -> Bool)",
        "map(change: fn(Int) -> T) -> List[T]",
        "filter(keep: fn(Int) -> Bool) -> List[Int]",
    ] {
        assert!(c.contains(want), "{want} in {c}");
    }
    assert!(!c.contains("to_bytes") && !c.contains('$'), "{c}");

    // A plain name: constants under their names, methods not at all.
    let c = lsp.request("textDocument/completion", &at("print(o.total", "print"));
    for want in [
        "\"MAX_LINES\"",
        "let MAX_LINES: Int",
        "\"CITIES\"",
        "let CITIES: List[String]",
        "\"main\"",
    ] {
        assert!(c.contains(want), "{want} in {c}");
    }
    assert!(!c.contains("\"total\"") && !c.contains('$'), "{c}");

    // Hover and go to definition, on a constant and on a method.
    let h = lsp.request("textDocument/hover", &at(">= MAX_LINES", "MAX_LINES"));
    assert!(h.contains("MAX_LINES") && !h.contains('$'), "{h}");
    let r = lsp.request("textDocument/definition", &at(">= MAX_LINES", "MAX_LINES"));
    assert!(r.contains("\"line\": 0,"), "the `let` line: {r}");
    let h = lsp.request("textDocument/hover", &at("print(o.total", "total"));
    assert!(
        h.contains("fn Order.total(self) -> Int") && !h.contains('$'),
        "{h}"
    );
    let r = lsp.request("textDocument/definition", &at("print(o.total", "total"));
    assert!(
        r.contains("\"line\": 7,"),
        "the method inside `type Order`: {r}"
    );
    let h = lsp.request("textDocument/hover", &at("o.add(250", "add"));
    assert!(h.contains("var fn Order.add(self, cents: Int)"), "{h}");
}

/// `import math.{pi}` and `import base64 as b64`: the editor offers the
/// listed names bare, shows what they are, and completes after the alias.
#[test]
fn named_imports_and_aliases_in_the_editor() {
    const SRC: &str = r#"import math.{pi, tau}
import base64 as b64

fn main() {
  print(pi() + tau())
  print(b64.encode("Laval".to_bytes()))
}
"#;
    let d = temp("named");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let at = |line_has: &str, word: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(SRC, line_has, word)
        )
    };

    // A plain name: the listed names, with their signatures; the alias.
    let c = lsp.request("textDocument/completion", &at("print(pi()", "print"));
    for want in [
        "\"pi\"",
        "\"tau\"",
        "fn math.pi() -> Float",
        "\"b64\"",
        "import base64 as b64",
    ] {
        assert!(c.contains(want), "{want} in {c}");
    }

    // Hover on a listed name shows the function it is.
    let h = lsp.request("textDocument/hover", &at("print(pi()", "pi"));
    assert!(h.contains("pi() -> Float"), "{h}");

    // After the alias: the module's functions.
    let (li, l) = SRC
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("b64.encode"))
        .unwrap();
    let col = l.find("b64").unwrap() + 4;
    let c = lsp.request(
        "textDocument/completion",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{li},"character":{col}}}}}"#
        ),
    );
    assert!(c.contains("\"encode\"") && c.contains("\"decode\""), "{c}");
}

/// `Order.` offers the type's own functions, and `order.` its methods.
#[test]
fn functions_of_a_type_in_the_editor() {
    const SRC: &str = r#"type Order {
  id: Int

  fn find(id: Int) -> Order {
    Order(id)
  }

  private fn made() -> Int {
    1
  }

  fn title(self) -> String {
    "{self.id + Order.made()}"
  }
}

fn main() {
  let order = Order.find(7)
  print(order.title())
}
"#;
    let d = temp("typefns");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let at = |line_has: &str, word: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(SRC, line_has, word)
        )
    };
    let c = lsp.request("textDocument/completion", &at("= Order.find", "find"));
    assert!(
        c.contains("\"find\"") && c.contains("fn Order.find(id: Int) -> Order"),
        "{c}"
    );
    assert!(
        !c.contains("\"title\""),
        "a method isn't called on the type: {c}"
    );
    assert!(!c.contains("\"made\""), "private to Order: {c}");
    let c = lsp.request("textDocument/completion", &at("Order.made()}", "made"));
    assert!(c.contains("\"made\""), "its own methods can: {c}");
    let c = lsp.request("textDocument/completion", &at("print(order.title", "title"));
    assert!(c.contains("\"title\"") && !c.contains("\"find\""), "{c}");
    let h = lsp.request("textDocument/hover", &at("= Order.find", "find"));
    assert!(h.contains("find(id: Int) -> Order"), "{h}");
}

/// The text of an enum's cases, and `text`, `from` and `all`.
#[test]
fn enums_as_text_in_the_editor() {
    const SRC: &str = r#"enum Status {
  Pending = "pending"
  Paid
}

enum Level {
  Low
  High

  fn text(self) -> String {
    "a level"
  }

  fn from(n: Int) -> Level {
    n > 1 ? High : Low
  }
}

fn nothing_yet(state: Status) {
}

fn main() -> ! {
  let status = Status.from("Paid")
  print(status.text())
  let level = Level.from(2)
  print(level.text())
  print("{Pending}")
}
"#;
    let d = temp("enumtext");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let mut ask = |method: &str, line_has: &str, word: &str| {
        let at = pos(SRC, line_has, word);
        let params = format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{at}}}"#);
        lsp.request(&format!("textDocument/{method}"), &params)
    };

    let c = ask("completion", "= Status.from", "from");
    assert!(c.contains("fn Status.from(text: String) -> Status!"), "{c}");
    assert!(c.contains("fn Status.all() -> List[Status]"), "{c}");
    assert!(!c.contains("$enum") && !c.contains("\"text\""), "{c}");
    let c = ask("completion", "print(status.text", "text");
    assert!(c.contains("fn Status.text(self) -> String"), "{c}");
    assert!(!c.contains("\"from\"") && !c.contains("$enum"), "{c}");

    // Its own come once.
    let c = ask("completion", "= Level.from", "from");
    assert!(c.contains("fn Level.from(n: Int) -> Level"), "{c}");
    assert!(!c.contains("Level.from(text"), "{c}");
    let c = ask("completion", "print(level.text", "text");
    assert_eq!(c.matches("Level.text(self)").count(), 1, "{c}");

    let h = ask("hover", "enum Status", "Status");
    assert!(h.contains("Pending = \\\"pending\\\""), "{h}");
    let h = ask("hover", "= Status.from", "from");
    assert!(h.contains("fn Status.from(text: String) -> Status!"), "{h}");
    let h = ask("hover", "print(\"{Pending}", "Pending");
    assert!(h.contains("Status.Pending = \\\"pending\\\""), "{h}");
    let g = ask("definition", "print(status.text", "text");
    assert!(g.contains("\"line\": 0"), "{g}");

    // As it's typed, on a value nothing has used yet.
    let typed = SRC.replace("(state: Status) {\n", "(state: Status) {\n  state.\n");
    lsp.notify(
        "textDocument/didChange",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
            json(&typed)
        ),
    );
    let at = pos(&typed, "  state.", "state");
    let after = at.replace("\"character\":3", "\"character\":8");
    assert_ne!(at, after);
    let c = lsp.request(
        "textDocument/completion",
        &format!(r#"{{"textDocument":{{"uri":"{uri}"}},"position":{after}}}"#),
    );
    assert!(c.contains("fn Status.text(self) -> String"), "{c}");
}

/// What a mark adds is offered on the type and on its values, with the
/// type's own name in it.
#[test]
fn functions_of_a_mark_in_the_editor() {
    const SRC: &str = r#"#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  // The first one.
  fn first() -> Self? {
    none
  }

  fn title(self) -> String {
    Self.table
  }

  private fn step(self) -> Int {
    1
  }
}

#[Model(table: "orders")]
type Order {
  id: Int
}

fn main() {
  let order = Order.first() ?? Order(1)
  print(order.title())
}
"#;
    let d = temp("markfns");
    let app = d.join("app");
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
    let at = |line_has: &str, word: &str| {
        format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(SRC, line_has, word)
        )
    };
    let c = lsp.request("textDocument/completion", &at("= Order.first", "first"));
    assert!(c.contains("fn Order.first() -> Order?"), "{c}");
    assert!(!c.contains("\"title\""), "{c}");
    let c = lsp.request("textDocument/completion", &at("print(order.title", "title"));
    assert!(c.contains("fn Order.title(self) -> String"), "{c}");
    let h = lsp.request("textDocument/hover", &at("= Order.first", "first"));
    assert!(
        h.contains("Order.first() -> Order?") && h.contains("The first one."),
        "{h}"
    );
}

/// Generic code shows its `T` where it's declared, and the real type where
/// it's used; an interface shows what it asks for.
#[test]
fn generics_and_interfaces_in_the_editor() {
    let src = "interface Priced {\n  fn price(self) -> Int\n}\n\ntype Coffee implements Priced {\n  cents: Int\n\n  fn price(self) -> Int {\n    self.cents\n  }\n}\n\ntype Page[T] {\n  items: List[T]\n}\n\nfn double[T: Number](x: T) -> T {\n  x + x\n}\n\nfn show(p: Priced) -> Int {\n  p.price()\n}\n\nfn main() {\n  let page: Page[Int] = Page([double(2)])\n  print(\"{page.items.len()} {show(Coffee(5))}\")\n}\n";
    let d = std::env::temp_dir().join(format!("binx-lsp-gen-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("main.bx"), src).unwrap();
    let uri = format!("file://{}", d.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{\"capabilities\": {}}");
    lsp.notify("initialized", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            "{{\"textDocument\": {{\"uri\": \"{uri}\", \"languageId\": \"binx\", \"version\": 1, \"text\": {}}}}}",
            json(src)
        ),
    );
    let at = |has: &str, word: &str| {
        let mut lines = src.lines().enumerate();
        let (l, text) = lines.find(|(_, t)| t.contains(has)).unwrap();
        let c = text.find(word).unwrap() + 1;
        format!("{{\"textDocument\": {{\"uri\": \"{uri}\"}}, \"position\": {{\"line\": {l}, \"character\": {c}}}}}")
    };
    for (has, word, want) in [
        ("fn double", "double", "fn double[T: Number](x: T) -> T"),
        ("let page", "double", "fn double[Int](x: Int) -> Int"),
        ("let page", "page", "page: Page[Int]"),
        ("type Page", "Page", "type Page[T] {"),
        ("interface", "Priced", "fn price(self) -> Int"),
        ("type Coffee", "Priced", "interface Priced {"),
        ("fn show", "Priced", "interface Priced {"),
    ] {
        let h = lsp.request("textDocument/hover", &at(has, word));
        assert!(h.contains(want), "{has}, {word}: {h}");
    }
    for (has, word, line) in [("type Coffee", "Priced", 0), ("let page", "Page", 12)] {
        let r = lsp.request("textDocument/definition", &at(has, word));
        assert!(r.contains(&format!("\"line\": {line}")), "{has}: {r}");
    }
    let r = lsp.request("textDocument/completion", &at("let page", "let"));
    assert!(
        r.contains("\"double\"") && r.contains("type Page[T]"),
        "{r}"
    );
    assert!(!r.contains("\"double[Int]\""), "{r}");
    lsp.request("shutdown", "null");
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

/// Somebody typing in a program that uses another file: `|` is the cursor.
/// Gives what the server answers to `method` there.
struct Typing {
    lsp: Lsp,
    dir: PathBuf,
    uri: String,
    good: String,
    version: usize,
}

impl Typing {
    fn start(name: &str, files: &[(&str, &str)], good: &str) -> Typing {
        let dir = temp(name);
        let app = dir.join("app");
        for (path, text) in files {
            let path = app.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::write(app.join("main.bx"), good).unwrap();
        let uri = format!("file://{}", app.join("main.bx").display());
        let mut lsp = Lsp::start(&dir.join("home"));
        lsp.request("initialize", "{}");
        lsp.notify(
            "textDocument/didOpen",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
                json(good)
            ),
        );
        let m = lsp.diagnostics(&uri);
        assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");
        Typing {
            lsp,
            dir,
            uri,
            good: good.to_string(),
            version: 1,
        }
    }

    /// `typed` in place of the line `// here`.
    fn ask(&mut self, method: &str, typed: &str, context: &str) -> String {
        let text = self.good.replace("// here", typed);
        self.ask_in(method, &text, context)
    }

    /// The whole text, with `|` where the cursor is.
    fn ask_in(&mut self, method: &str, text: &str, context: &str) -> String {
        let at = text.find('|').expect("a cursor");
        let (line, col) = (
            text[..at].matches('\n').count(),
            at - text[..at].rfind('\n').map_or(0, |p| p + 1),
        );
        let text = text.replacen('|', "", 1);
        self.version += 1;
        self.lsp.notify(
            "textDocument/didChange",
            &format!(
                r#"{{"textDocument":{{"uri":"{}","version":{}}},"contentChanges":[{{"text":{}}}]}}"#,
                self.uri,
                self.version,
                json(&text)
            ),
        );
        self.lsp.request(
            &format!("textDocument/{method}"),
            &format!(
                r#"{{"textDocument":{{"uri":"{}"}},"position":{{"line":{line},"character":{col}}}{context}}}"#,
                self.uri
            ),
        )
    }

    /// The labels that come first, as they fit there.
    fn first(&mut self, typed: &str) -> Vec<String> {
        let r = self.ask("completion", typed, "");
        labels(&r, true)
    }

    fn first_in(&mut self, text: &str) -> Vec<String> {
        let r = self.ask_in("completion", text, "");
        labels(&r, true)
    }

    /// All of them.
    fn all(&mut self, typed: &str) -> Vec<String> {
        let r = self.ask("completion", typed, "");
        labels(&r, false)
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        let _ = self.lsp.child.kill();
        let _ = self.lsp.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The labels of an answer; `first`: only those that are sorted first.
fn labels(answer: &str, first: bool) -> Vec<String> {
    let mut out = Vec::new();
    for item in answer.split("\"label\": \"").skip(1) {
        if !first || item.contains("\"sortText\": \"0") {
            let item = item.replace("\\\"", "\u{1}");
            let label = &item[..item.find('"').unwrap()];
            out.push(label.replace('\u{1}', "\""));
        }
    }
    out
}

const INFLECT: &str = r#"export languages.locale.{Locale}

type Inflector {
  code: Locale

  // The plural of a word.
  fn plural(self, word: String) -> String {
    "{word}s {self.code}"
  }

  fn also(self, code: Locale?, other: List[Locale]) -> Inflector {
    let _ = code
    let _ = other
    self
  }
}

enum Size {
  Small
  Boxed(width: Int, tall: Int)
}

private enum Hidden {
  Secret
}

// The words of a language: `language(PtBR)`.
fn language(code: Locale) -> Inflector {
  let _ = Secret
  Inflector(code)
}

fn locale(code: String) -> Inflector! {
  Inflector(Locale.from(code))
}

fn fit(size: Size, times: Int) -> Int {
  match size {
    Small -> times
    Boxed(w, h) -> w * h * times
  }
}
"#;

const LOCALE: &str = r#"enum Locale {
  En = "en"
  Pt = "pt"
  PtBR = "pt-BR"
}
"#;

const USES_INFLECT: &str = r#"import json
import http
import inflect

enum Status {
  Draft
  Paid
}

type Order {
  id: Int
  status: Status = Draft
  code: inflect.Locale = inflect.En
  lines: List[String] = []

  fn total(self) -> Int {
    self.id
  }
}

fn find(id: Int) -> Order! {
  Order(id)
}

fn pick(state: Status, order: Order) -> Status {
  var o = order
  o.status = state
  let ages = {"Ana": 3}
  let _ = json.encode(ages)
  // here
  o.status
}

fn main() -> ! {
  print(inflect.language(inflect.PtBR).plural("a"))
  print("{inflect.fit(inflect.Small, 2)} {pick(Draft, find(1))}")
  http.routes().get("/", fn(_req: http.Request) -> http.Response { http.text("") }).serve(8080)
}
"#;

fn uses_inflect(name: &str) -> Typing {
    let files = [("inflect.bx", INFLECT), ("languages/locale.bx", LOCALE)];
    Typing::start(name, &files, USES_INFLECT)
}

/// Where an enum is expected its cases come first, written as the file has
/// to write them.
#[test]
fn an_enums_cases_where_one_is_expected() {
    let mut t = uses_inflect("expected");
    let locales = [r#""en""#, r#""pt""#, r#""pt-BR""#];
    for typed in [
        "inflect.language(|",
        "inflect.language(Pt|",
        "let w = inflect.language(in|)",
        "print(inflect.locale(\"en\")?.also(|",
        "print(inflect.language(inflect.En).also(none, [inflect.En, |])",
        "inflect\n    .language(inflect.En)\n    .also(\n      inflect.En, [\n        |",
        "if o.code == |",
        "if (o.id == 1 and o.code != |",
        "let l: inflect.Locale = |",
        "let l: List[inflect.Locale] = [|",
        "let l = Order(1, code: |",
        "o.code = |",
        "o.code = o.id == 1 ? |",
        "o.code = o.id == 1 ? inflect.En : |",
        "let l = inflect.language(o.id == 1 ? inflect.En : |",
        "let l = inflect.language((|",
        // (Names in a comment or a text aren't code.)
        "inflect.language( /* pick( */ |",
        "print(\"é ( {inflect.language(|",
    ] {
        assert_eq!(t.first(typed), locales, "{typed}");
    }

    // The file's own, and one's fields.
    assert_eq!(t.first("let s = pick(|"), ["Draft", "Paid"]);
    assert_eq!(t.first("return |"), ["Draft", "Paid"]);
    assert_eq!(t.first("return o.id > 1 ? |"), ["Draft", "Paid"]);
    assert_eq!(
        t.first("let n = inflect.fit(|"),
        ["inflect.Small", "inflect.Boxed"]
    );

    // After the module's name, the case alone.
    assert_eq!(t.first("inflect.language(inflect.|"), ["En", "Pt", "PtBR"]);
    let all = t.all("inflect.language(inflect.P|");
    assert_eq!(all.iter().filter(|l| *l == "PtBR").count(), 1, "{all:?}");

    // In a `match`, the cases that aren't there yet, by their own names.
    assert_eq!(t.first("match o.code {\n    |"), ["En", "Pt", "PtBR"]);
    assert_eq!(
        t.first("match o.code {\n    En -> 1\n    Pt, |\n  }"),
        ["PtBR"]
    );
    assert_eq!(
        t.first("match pick(Draft, o) {\n    Dr|"),
        ["Draft", "Paid"]
    );

    // Nothing is made up elsewhere.
    for typed in [
        "|",
        "let x = |",
        "print(|",
        "inflect.nothing(|",
        "inflect.locale(|",
        "let x = [|",
        "let x = ages[|",
        "o.code + |",
        "inflect.language(1 + |",
        "match o.code {\n    En -> |",
        "nobody.knows(|",
        "o.total(|",
        "inflect.language(inflect.En, |",
    ] {
        assert_eq!(t.first(typed), Vec::<String>::new(), "{typed}");
    }

    // What an editor needs to put it in place of what's typed.
    let r = t.ask("completion", "inflect.language(Pt|", "");
    let find = r#""filterText": "PtBR inflect.PtBR \"pt-BR\"""#;
    assert!(r.contains(find), "{r}");
    assert!(r.contains(r#""newText": "\"pt-BR\"""#), "{r}");
    assert!(r.contains("Locale.PtBR = \\\"pt-BR\\\""), "{r}");

    // By itself after a parenthesis or a space: only when something fits.
    let by_itself = r#","context":{"triggerKind":2,"triggerCharacter":"("}"#;
    let r = t.ask("completion", "inflect.language(|", by_itself);
    assert_eq!(labels(&r, false), locales, "{r}");
    assert!(r.contains("\"isIncomplete\": true"), "{r}");
    let r = t.ask("completion", "print(|", by_itself);
    assert_eq!(labels(&r, false), Vec::<String>::new(), "{r}");
}

/// `inflect.language("`: the texts of the enum that's expected.
#[test]
fn the_texts_inside_quotes() {
    let mut t = uses_inflect("in-quotes");
    for typed in [
        "inflect.language(\"|",
        "inflect.language(\"|\")",
        "let l: inflect.Locale = \"|\"",
        "let l: List[inflect.Locale] = [\"en\", \"|",
        "if o.code == \"|",
        "print(\"é {inflect.language(\"|",
        "let l = Order(1, code: \"|",
    ] {
        assert_eq!(t.first(typed), ["en", "pt", "pt-BR"], "{typed}");
    }

    // What's typed narrows it, capitals or not; a wrong one offers nothing.
    assert_eq!(t.first("inflect.language(\"PT|\")"), ["pt", "pt-BR"]);
    assert_eq!(t.first("inflect.language(\"pt-|\")"), ["pt-BR"]);
    assert_eq!(t.first("inflect.language(\"xx|\")"), [""; 0]);

    // An enum with no texts of its own: its cases' names.
    assert_eq!(t.first("let s = pick(\"|"), ["Draft", "Paid"]);

    // In a `match`, those that aren't there yet.
    let rest = t.first("match o.code {\n    \"en\" -> 1\n    \"pt\", \"|");
    assert_eq!(rest, ["pt-BR"]);

    // Text that isn't an enum's, and an enum with values in its cases.
    for typed in ["print(\"|", "let x = \"|", "inflect.fit(\"|", "\"|"] {
        assert_eq!(t.first(typed), [""; 0], "{typed}");
    }

    // The quotes stay: only what's between them is replaced.
    let quote = r#","context":{"triggerKind":2,"triggerCharacter":"\""}"#;
    let r = t.ask("completion", "inflect.language(\"pt-|\")", quote);
    assert!(r.contains(r#""newText": "pt-BR""#), "{r}");
    assert!(r.contains("\"isIncomplete\": true"), "{r}");
}

/// `#[cli.Option(kind: "`: a mark's values, above a type and above a field.
#[test]
fn the_values_of_a_mark_in_the_editor() {
    let files = [(
        "cli.bx",
        "enum Kind {\n  Size = \"size\"\n  Plain = \"plain\"\n}\n\n#[Mark]\ntype Option {\n  kind: Kind = \"plain\"\n}\n\n#[Mark]\ntype Command {\n  main: Kind = \"size\"\n}\n\nextend #[Command] {\n  fn what() {\n    for f in Self.fields {\n      if f.has(Option) {\n        print(f.get(Option).kind)\n      }\n    }\n  }\n}\n",
    )];
    let good = r#"import cli

#[cli.Command(main: "plain")]
type Serve {
  #[cli.Option(kind: "size")]
  width: Int
}

fn main() {
  // here
  Serve.what()
}
"#;
    let mut t = Typing::start("marks", &files, good);
    for (there, typed) in [
        ("main: \"plain\"", "main: \"|\""),
        ("kind: \"size\"", "kind: \"|\""),
    ] {
        let text = good.replace(there, typed);
        assert_eq!(t.first_in(&text), ["size", "plain"], "{typed}");
    }
}

/// An enum imported by its name: its cases keep the file's name.
#[test]
fn an_enum_imported_by_its_name() {
    let files = [
        ("kit.bx", "enum Quotes {\n  Double\n  Single\n}\n"),
        ("models/status.bx", "enum Status {\n  Draft\n  Paid\n}\n"),
    ];
    let good = r#"import kit.{Quotes}
import models.{Status}

fn shown(q: Quotes, s: Status) -> Bool {
  q == kit.Double and s == status.Paid
}

fn main() {
  // here
  print("{shown(kit.Single, status.Draft)}")
}
"#;
    let mut t = Typing::start("by-name", &files, good);
    assert_eq!(t.first("shown(|"), ["kit.Double", "kit.Single"]);
    assert_eq!(
        t.first("shown(kit.Double, |"),
        ["status.Draft", "status.Paid"]
    );
    assert_eq!(t.first("shown(kit.|"), ["Double", "Single"]);
    assert_eq!(t.first("let q: Quotes = |"), ["kit.Double", "kit.Single"]);
}

/// After `inflect.`: the cases of its enums too, those it offers from
/// another file included. After a call: what it gives.
#[test]
fn after_a_dot_in_the_editor() {
    let mut t = uses_inflect("dots");
    let all = t.all("inflect.|");
    for name in ["Locale", "PtBR", "Small", "Boxed", "language"] {
        assert!(all.iter().any(|l| l == name), "{name} in {all:?}");
    }
    assert!(
        !all.iter().any(|l| l == "Secret" || l == "Hidden"),
        "{all:?}"
    );

    for (typed, has) in [
        ("inflect.language(inflect.En).|", "plural"),
        ("inflect.locale(\"en\")?.|", "also"),
        ("inflect.language(inflect.En).plural(\"(\").|", "upper"),
        (
            "inflect\n    .language(inflect.En) // the (first\n    .|",
            "plural",
        ),
        ("http.routes().get(\"/\", home).|", "serve"),
        ("find(1)?.|", "total"),
        ("find(1)?.lines.|", "push"),
        ("find(1)?.lines[0].|", "trim"),
        ("(ages[\"Ana\"] ?? 0).|", ""),
        ("(find(1)).|", "total"),
        ("Order(1).|", "status"),
        ("\"a\".|", "trim"),
        ("json.|", "decode"),
        ("json.|", "decode_strict"),
        ("o.lines.last().|", ""),
    ] {
        let all = t.all(typed);
        if has.is_empty() {
            assert_eq!(all, Vec::<String>::new(), "{typed}");
        } else {
            assert!(all.iter().any(|l| l == has), "{typed}: {has} in {all:?}");
        }
    }
}

/// A type being made: the fields that aren't given yet.
#[test]
fn the_fields_of_a_type_being_made() {
    let mut t = uses_inflect("fields");
    assert_eq!(
        t.first("let x = Order(|"),
        ["id:", "status:", "code:", "lines:"]
    );
    assert_eq!(
        t.first("let x = Order(id: 1, code: inflect.En, |"),
        ["status:", "lines:"]
    );
    assert_eq!(
        t.first("let x = Order(1, |"),
        ["Draft", "Paid", "status:", "code:", "lines:"]
    );
    assert_eq!(t.first("let x = inflect.Boxed(|"), ["width:", "tall:"]);
    let r = t.ask("completion", "let x = Order(st|", "");
    assert!(r.contains("status: Status = Draft"), "{r}");
    assert!(r.contains("\"newText\": \"status: \""), "{r}");
}

/// The call the cursor is inside: what it takes, and which one is next.
#[test]
fn the_call_being_written() {
    let mut t = uses_inflect("calls");
    for (typed, label, at) in [
        (
            "inflect.fit(|",
            "fn inflect.fit(size: Size, times: Int) -> Int",
            0,
        ),
        (
            "inflect.fit(inflect.Small, |",
            "fn inflect.fit(size: Size, times: Int) -> Int",
            1,
        ),
        (
            "inflect.fit(inflect.Boxed(1, 2), 3|",
            "fn inflect.fit(size: Size, times: Int) -> Int",
            1,
        ),
        (
            "inflect.fit(inflect.Boxed(1, |",
            "Boxed(width: Int, tall: Int)",
            1,
        ),
        ("let x = Order(1, lines: [|", "lines: List[String] = []", 3),
        (
            "inflect.locale(\"pt|",
            "fn inflect.locale(code: String) -> Inflector!",
            0,
        ),
        ("o.lines.push(|", "(String)", 0),
    ] {
        let r = t.ask("signatureHelp", typed, "");
        assert!(r.contains(label), "{typed}: {r}");
        assert!(
            r.contains(&format!("\"activeParameter\": {at}")),
            "{typed}: {r}"
        );
    }
    let r = t.ask("signatureHelp", "inflect.language(|", "");
    assert!(r.contains("The words of a language"), "{r}");
    let r = t.ask("signatureHelp", "let x = |", "");
    assert!(r.contains("\"result\": null"), "{r}");
}

/// A private field isn't offered to another file: neither after a dot, nor
/// for a new value, nor in what the call takes.
#[test]
fn private_fields_in_the_editor() {
    let bank = "type Account {\n  owner: String = \"Ana\"\n  private cents: Int = 0\n  city: String = \"Laval\"\n\n  fn balance(self) -> Int {\n    self.cents\n  }\n}\n";
    let good = "import bank\n\ntype Own {\n  name: String = \"\"\n  private hidden: Int = 0\n}\n\nfn main() {\n  let a = bank.Account()\n  let o = Own()\n  // here\n  print(\"{a.owner} {o.name}\")\n}\n";
    let mut t = Typing::start("private-fields", &[("bank.bx", bank)], good);
    let r = t.ask("completion", "print(a.|", "");
    assert!(
        r.contains("\"owner\"") && r.contains("\"balance\"") && !r.contains("cents"),
        "{r}"
    );
    // The file's own is there.
    let r = t.ask("completion", "print(o.|", "");
    assert!(r.contains("\"hidden\""), "{r}");
    let names = t.first("let b = bank.Account(|");
    assert_eq!(names, ["owner:", "city:"]);
    let r = t.ask("signatureHelp", "let b = bank.Account(|", "");
    assert!(
        r.contains("owner: String") && !r.contains("cents: Int"),
        "{r}"
    );
}

// A package: its door, a test of it, and no `main.bx`.
const SHELF: &str = r#"type Item {
  name: String
  cents: Int = 0

  fn label(self) -> String {
    "{self.name} {self.cents}"
  }
}

type Shelf {
  items: List[Item] = []

  // The first item for which `fits` is true, or what `other` makes.
  fn pick[T](self, make: fn(Item) -> T, other: T) -> T {
    match self.items.first() {
      some(i) -> make(i)
      none -> other
    }
  }
}

fn with_item(rule: fn(Item, Int) -> Bool) -> Bool {
  rule(Item("latte"), 3)
}

private fn hidden(n: Int) -> Int {
  n
}
"#;

const SHELF_TEST: &str = r#"import shelf

fn test_labels() {
  let one = shelf.Item("latte", 525)
  assert_eq(one.label(), "latte 525")
}

fn test_rules() -> ! {
  assert(shelf.with_item(fn(item, n) {
    let long = item.label()
    long.len() > n
  }))
  // here
}
"#;

impl Typing {
    /// Typing in one of the files of a package.
    fn in_file(name: &str, files: &[(&str, &str)], file: &str) -> Typing {
        let dir = temp(name);
        let app = dir.join("app");
        for (path, text) in files {
            let path = app.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let good = files.iter().find(|(f, _)| *f == file).unwrap().1;
        let uri = format!("file://{}", app.join(file).display());
        let mut lsp = Lsp::start(&dir.join("home"));
        lsp.request("initialize", "{}");
        let doc = format!(r#"{{"uri":"{uri}","text":{}}}"#, json(good));
        lsp.notify(
            "textDocument/didOpen",
            &format!(r#"{{"textDocument":{doc}}}"#),
        );
        let m = lsp.diagnostics(&uri);
        assert!(
            m.contains("\"diagnostics\": []"),
            "{file} has no mistake: {m}"
        );
        Typing {
            lsp,
            dir,
            uri,
            good: good.to_string(),
            version: 1,
        }
    }

    fn has(&mut self, typed: &str, wanted: &[&str]) {
        let all = self.all(typed);
        for w in wanted {
            assert!(all.iter().any(|l| l == w), "{typed}: {w} in {all:?}");
        }
        // Each once, and none of the compiler's own.
        for l in &all {
            assert!(!l.contains(['$', '[']), "{typed}: {l}");
            assert_eq!(all.iter().filter(|x| *x == l).count(), 1, "{typed}: {l}");
        }
    }
}

/// A test file said that it has no `main`, and offered only keywords: also in
/// a project with a `main.bx`, which doesn't use its tests.
#[test]
fn a_test_file_in_the_editor() {
    let app = ("main.bx", "fn main() {\n  print(\"hello\")\n}\n");
    let files = [
        ("binx.json", "{\"name\": \"shelf\"}"),
        ("shelf.bx", SHELF),
        ("tests/shelf_test.bx", SHELF_TEST),
        (
            "tests/empty_test.bx",
            "import shelf\n\nfn made() -> shelf.Item {\n  shelf.Item(\"tea\")\n}\n",
        ),
        app,
    ];
    for (name, files) in [("test_file", &files[..4]), ("test_beside_main", &files[..])] {
        let mut t = Typing::in_file(name, files, "tests/shelf_test.bx");
        t.has("shelf.|", &["Item", "Shelf", "with_item"]);
        t.has(
            "let a = shelf.Item(\"tea\")\n  a.|",
            &["name", "cents", "label"],
        );
        t.has("|", &["test_labels", "shelf", "assert_eq"]);

        // Its mistakes are shown, at their place.
        let wrong = t.good.replace("// here", "nothing()");
        t.version += 1;
        let (uri, version) = (t.uri.clone(), t.version);
        let doc = format!(r#"{{"uri":"{uri}","version":{version}}}"#);
        t.lsp.notify(
            "textDocument/didChange",
            &format!(
                r#"{{"textDocument":{doc},"contentChanges":[{{"text":{}}}]}}"#,
                json(&wrong)
            ),
        );
        let m = t.lsp.diagnostics(&uri);
        assert!(m.contains("nothing") && m.contains("\"line\": 12"), "{m}");
    }
    // One without tests yet.
    let t = Typing::in_file("test_file_empty", &files[..4], "tests/empty_test.bx");
    drop(t);
}

/// So did every file of a package, which has no `main` either; and a new file
/// of a program that nothing imports yet had no names at all.
#[test]
fn a_file_of_a_package_in_the_editor() {
    let shelf = SHELF.replace(
        "private fn hidden(n: Int) -> Int {\n  n\n}",
        "fn hidden(n: Int) -> Int {\n  // here\n  n\n}",
    );
    let main = "fn main() {\n  print(\"hello\")\n}\n";
    for (name, file) in [
        ("package_file", "shelf.bx"),
        ("package_inner", "inner/shelf.bx"),
    ] {
        for with_main in [false, true] {
            let mut files = vec![("binx.json", "{\"name\": \"shop\"}"), (file, &*shelf)];
            if with_main {
                files.push(("main.bx", main));
            }
            let mut t = Typing::in_file(&format!("{name}_{with_main}"), &files, file);
            t.has("Item(\"a\").|", &["name", "label"]);
            t.has("|", &["Shelf", "with_item", "n"]);
        }
    }
}

/// Inside a closure: what it takes, by its written type or by what the call
/// wants, and what it has found so far. While the closure is being written
/// no version of the file that compiled has it.
#[test]
fn inside_a_closure_in_the_editor() {
    let files = [
        ("binx.json", "{\"name\": \"shelf\"}"),
        ("shelf.bx", SHELF),
        ("shelf_test.bx", SHELF_TEST),
    ];
    let mut t = Typing::in_file("closures", &files, "shelf_test.bx");
    let item = ["name", "cents", "label"];

    t.has("shelf.with_item(fn(item, n) => item.|", &item);
    t.has("shelf.with_item(fn(item, n) {\n    item.|", &item);
    t.has(
        "shelf.with_item(fn(item, n) {\n    |",
        &["item", "n", "shelf"],
    );
    t.has("let f = fn(i: shelf.Item) => i.|", &item);
    t.has(
        "let f = fn(n: Int, i: shelf.Item?) -> Int {\n    n.|",
        &["to_float"],
    );
    t.has("let _ = shelf.Shelf().pick(fn(i) => i.|", &item);

    // The language's own.
    let list = "let all = [shelf.Item(\"a\")]\n  ";
    t.has(&format!("{list}let n = all.map(fn(i) => i.|"), &item);
    t.has(
        &format!("{list}let n = all.filter(fn(i) {{\n    i.|"),
        &item,
    );
    t.has(
        &format!("{list}all.sort_with(fn(a, b) => a.cents < b.|"),
        &item,
    );
    t.has(
        &format!("{list}let n = all.filter(fn(i) => true).|"),
        &["len", "push"],
    );

    // One in another, and names found on the way, over several lines too.
    t.has(
        "shelf.with_item(fn(item, n) {\n    let bag = shelf.Shelf([item])\n    bag.items.map(fn(one) => one.|",
        &item,
    );
    t.has(
        "shelf.with_item(fn(item, n) {\n    let word = item\n      .label()\n    let m = [\n      1\n    ]\n    word.|",
        &["len", "upper"],
    );
    // A name of a block that ended isn't there.
    let all =
        t.all("shelf.with_item(fn(item, n) {\n    if n > 1 {\n      let gone = item\n    }\n    |");
    assert!(!all.contains(&"gone".to_string()), "{all:?}");
    // Nothing is guessed: `T` can be anything, and a type isn't a closure.
    assert_eq!(t.all("nobody(fn(x) => x.|"), Vec::<String>::new());

    // In a closure that compiled: a place in the middle of it.
    let inside = SHELF_TEST.replace("    long.len() > n", "    item.|\n    long.len() > n");
    let all = labels(&t.ask_in("completion", &inside, ""), false);
    assert!(all.iter().any(|l| l == "label"), "{all:?}");
    let inside = SHELF_TEST.replace("    long.len() > n", "    long.|\n    long.len() > n");
    let all = labels(&t.ask_in("completion", &inside, ""), false);
    assert!(all.iter().any(|l| l == "upper"), "{all:?}");
}

/// Hovering inside a closure showed the function that the compiler makes of
/// it, and going to a definition led to the closure itself.
#[test]
fn hover_and_definition_in_a_closure() {
    let files = [
        ("binx.json", "{\"name\": \"shelf\"}"),
        ("shelf.bx", SHELF),
        ("shelf_test.bx", SHELF_TEST),
    ];
    let mut t = Typing::in_file("closure_hover", &files, "shelf_test.bx");
    for (at, said, line) in [
        ("fn(it|em, n)", "item: shelf.Item", 8),
        ("let long = it|em.label()", "shelf.Item", 8),
        ("item.la|bel()", "fn shelf.Item.label(self) -> String", 4),
        ("lo|ng.len()", "String", 9),
    ] {
        let text = SHELF_TEST.replacen(&at.replace('|', ""), at, 1);
        assert_ne!(text, SHELF_TEST, "{at}");
        let r = t.ask_in("hover", &text, "");
        assert!(r.contains(said) && !r.contains('$'), "{at}: {r}");
        let r = t.ask_in("definition", &text, "").replace(['\n', ' '], "");
        assert!(
            r.contains(&format!("\"start\":{{\"line\":{line},")),
            "{at}: {r}"
        );
    }
}

/// A generic method was offered only once it was used, as `pick[Int]`.
#[test]
fn generic_methods_in_the_editor() {
    let files = [
        ("binx.json", "{\"name\": \"shelf\"}"),
        ("shelf.bx", SHELF),
        ("shelf_test.bx", SHELF_TEST),
    ];
    let mut t = Typing::in_file("generic_methods", &files, "shelf_test.bx");
    t.has("shelf.Shelf().|", &["items", "pick"]);
    let used = SHELF_TEST.replace(
        "// here",
        "let s = shelf.Shelf()\n  assert_eq(s.pick(fn(i) => i.cents, 0), 0)\n  // here",
    );
    let mut t = Typing::in_file(
        "generic_used",
        &[files[0], files[1], ("shelf_test.bx", &used)],
        "shelf_test.bx",
    );
    t.has("s.|", &["items", "pick"]);
    let r = t.ask("completion", "s.pi|", "");
    assert!(
        r.contains("fn shelf.Shelf.pick[T](self, make: fn(Item) -> T, other: T) -> T"),
        "{r}"
    );
}

/// A server with files of its own open: what an editor shows of each.
struct Open {
    lsp: Lsp,
    dir: PathBuf,
}

impl Open {
    fn start(name: &str) -> Open {
        let dir = temp(name);
        let mut lsp = Lsp::start(&dir.join("home"));
        lsp.request("initialize", "{}");
        Open { lsp, dir }
    }

    /// Writes a file and opens it, by the address given for its name.
    fn file(&mut self, name: &str, text: &str, address: impl Fn(&str) -> String) -> String {
        let path = self.dir.join("app").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        let uri = format!("file://{}", address(&path.display().to_string()));
        self.lsp.notify(
            "textDocument/didOpen",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
                json(text)
            ),
        );
        uri
    }

    fn change(&mut self, uri: &str, text: &str) {
        self.lsp.notify(
            "textDocument/didChange",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"contentChanges":[{{"text":{}}}]}}"#,
                json(text)
            ),
        );
    }

    fn ask(&mut self, what: &str, uri: &str, line: usize, character: usize) -> String {
        self.lsp.request(
            &format!("textDocument/{what}"),
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{character}}}}}"#
            ),
        )
    }

    /// The last diagnostics for `uri` before the answer to one more question.
    fn errors(&mut self, uri: &str) -> String {
        let id = self.lsp.next;
        self.lsp.next += 1;
        self.lsp.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"nothing/here","params":{{}}}}"#
        ));
        let mut last = String::new();
        loop {
            let m = self.lsp.recv();
            if m.contains(&format!("\"id\": {id},")) {
                return last;
            }
            if m.contains("publishDiagnostics") && m.contains(&format!("\"uri\": \"{uri}\"")) {
                last = m;
            }
        }
    }

    fn end(mut self) {
        self.lsp.request("shutdown", "null");
        self.lsp.notify("exit", "null");
        assert!(self.lsp.child.wait().unwrap().success());
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Two modules of a folder that no program uses: looking at the second took away what was
/// said of the first, as if it had been repaired.
#[test]
fn each_module_of_a_folder_keeps_its_errors() {
    let mut o = Open::start("two-modules");
    let wrong = o.file("a.bx", "fn one() -> Int {\n  \"a\"\n}\n", str::to_string);
    assert!(o.errors(&wrong).contains("must return Int"));
    let text = "fn two() -> Int {\n  2\n}\n";
    let right = o.file("b.bx", text, str::to_string);
    let e = o.errors(&wrong);
    assert!(e.is_empty() || e.contains("must return Int"), "{e}");
    o.change(&right, &text.replace('2', "3"));
    let e = o.errors(&wrong);
    assert!(e.is_empty() || e.contains("must return Int"), "{e}");
    // And what's repaired is gone.
    o.change(&wrong, "fn one() -> Int {\n  1\n}\n");
    let e = o.errors(&wrong);
    assert!(!e.is_empty() && !e.contains("must return"), "{e}");
    o.end();
}

/// A module that main.bx doesn't use yet: nothing was said of it while main.bx had an error of
/// its own.
#[test]
fn a_module_beside_a_program_with_an_error() {
    let mut o = Open::start("beside");
    let main = o.file("main.bx", "fn main() {\n  print(nope)\n}\n", str::to_string);
    assert!(o.errors(&main).contains("nope"));
    let lib = o.file("lib.bx", "fn one() -> Int {\n  \"a\"\n}\n", str::to_string);
    let e = o.errors(&lib);
    assert!(e.contains("must return Int"), "{e}");
    let e = o.errors(&main);
    assert!(e.is_empty() || e.contains("nope"), "{e}");
    o.end();
}

/// Suggestions right after `€`, a quote mark or an emoji ended the server.
#[test]
fn suggestions_after_a_sign_of_several_bytes() {
    let mut o = Open::start("signs");
    for (i, sign) in ["// 5 €", "// « oui »", "// 😀", "// 5 €a", "  €."]
        .iter()
        .enumerate()
    {
        let text = format!("fn main() {{\n  print(1)\n}}\n{sign}");
        let uri = o.file(&format!("s{i}.bx"), &text, str::to_string);
        let units = sign.encode_utf16().count();
        let r = o.ask("completion", &uri, 3, units);
        assert!(r.contains("\"result\""), "{sign}: {r}");
        // And once more with a version of it that compiles.
        o.change(&uri, &text.replace("  €.", "// €."));
        let r = o.ask("completion", &uri, 3, units);
        assert!(r.contains("\"result\""), "{sign}: {r}");
    }
    o.end();
}

/// Editors write one address in several ways: `+` and `@` as they are, `%c3`
/// for `%C3`. Nothing was shown for a file whose address wasn't as VS Code's.
#[test]
fn an_address_written_in_another_way() {
    let mut o = Open::start("address");
    let text = "fn main() {\n  let price = 5\n  print(price + nothing)\n}\n";
    let good = "fn main() {\n  let price = 5\n  print(price)\n}\n";
    let plain = |p: &str| p.replace('é', "%c3%a9");
    let uri = o.file("c++/a@b/é.bx", good, plain);
    assert!(uri.contains("c++/a@b/%c3%a9.bx"), "{uri}");
    let h = o.ask("hover", &uri, 2, 10);
    assert!(h.contains("price: Int"), "{h}");
    let d = o.ask("definition", &uri, 2, 10);
    assert!(
        d.contains(&format!("\"uri\": \"{uri}\"")) && d.contains("\"line\": 1"),
        "{d}"
    );
    o.change(&uri, text);
    let e = o.errors(&uri);
    assert!(e.contains("nothing"), "{e}");
    o.change(&uri, good);
    let e = o.errors(&uri);
    assert!(!e.is_empty() && !e.contains("nothing"), "{e}");
    o.end();
}

/// Names that only the compiler knows were shown: the functions of a type's
/// defaults, and what keeps the answer of a `var fn`.
#[test]
fn nothing_of_the_compilers_own_is_shown() {
    let mut o = Open::start("hidden");
    let text = "type Till {\n  cents: Int\n  city: String = \"Laval\"\n  note: String = \"\"\n\n  var fn rise(self, by: Int) -> Int {\n    self.cents += by\n    self.cents\n  }\n}\n\nfn main() {\n  var t = Till(1)\n  let c = t.rise(2)\n  print(\"{c} {t.city} {t.note}\")\n}\n";
    let uri = o.file("main.bx", text, str::to_string);
    for (line, character, shown, declared) in [
        (12, 11, "Till(", 0),
        (1, 3, "Till.cents: Int", 1),
        (2, 3, "Till.city: String", 2),
        (13, 13, "var fn Till.rise(self, by: Int) -> Int", 5),
        (13, 10, "t: Till", 12),
    ] {
        let h = o.ask("hover", &uri, line, character);
        assert!(h.contains(shown) && !h.contains('$'), "{line}: {h}");
        let d = o.ask("definition", &uri, line, character);
        assert!(d.contains(&format!("\"line\": {declared}")), "{line}: {d}");
    }
    let r = o.ask("completion", &uri, 14, 2);
    assert!(r.contains("\"label\": \"c\"") && !r.contains('$'), "{r}");
    o.end();
}

/// A test file being written got an error about a `fn main` that nobody wrote,
/// below its end.
#[test]
fn an_unfinished_test_file_says_what_is_wrong() {
    let mut o = Open::start("unfinished");
    let uri = o.file(
        "a_test.bx",
        "fn test_a() {\n  assert(true)\n",
        str::to_string,
    );
    let e = o.errors(&uri);
    assert!(
        e.contains("this `{` is never closed") && e.contains("\"line\": 0"),
        "{e}"
    );
    assert!(!e.contains("fn main"), "{e}");
    o.end();
}

/// A program and a package's file, both open, each checked in its own program:
/// the one that found nothing took away the error that the other found, or not,
/// by chance.
#[test]
fn an_error_stays_until_it_is_repaired() {
    let good = "#[Mark]\ntype Model {\n  table: String = \"\"\n}\n\nextend #[Model] {\n  fn hi(self) -> String {\n    Self.type_name\n  }\n}\n";
    let wrong = good.replace("Self.type_name", "Self.type_nam");
    let main =
        "import marky.{Model}\n\n#[Model]\ntype Order {\n  id: Int\n}\n\nfn main() {\n  print(Order(1).hi())\n}\n";
    // By chance: several servers, each with its own order.
    for round in 0..8 {
        let mut o = Open::start(&format!("stays-{round}"));
        let marky = o.dir.join("marky");
        fs::create_dir_all(&marky).unwrap();
        fs::write(marky.join("binx.json"), "{\"name\": \"marky\"}\n").unwrap();
        fs::write(
            o.dir.join("app/binx.json"),
            "{\"name\": \"app\", \"dependencies\": {\"marky\": \"../marky\"}}\n",
        )
        .unwrap();
        fs::write(marky.join("marky.bx"), good).unwrap();
        let own = o.file("main.bx", main, str::to_string);
        let kit = o.file("../marky/marky.bx", good, |p| p.replace("/app/../", "/"));
        for step in 0..3 {
            o.change(&kit, &wrong);
            let e = o.errors(&kit);
            assert!(e.contains("type_nam"), "round {round}, {step}: {e}");
            o.change(&own, &format!("{main}{}", "\n".repeat(step + 1)));
            let e = o.errors(&kit);
            assert!(
                e.is_empty() || e.contains("type_nam"),
                "round {round}, {step}, again: {e}"
            );
            o.change(&kit, good);
            let e = o.errors(&kit);
            assert!(!e.is_empty() && !e.contains("type_nam"), "repaired: {e}");
        }
        o.end();
    }
}

/// Every name of a file can be asked about: what it is, and where it's declared.
/// (Found with 100 generated projects: about 530 of 4,837 had no answer, or a wrong
/// one.)
#[test]
fn every_name_has_an_answer() {
    const SHOP: &str = "type Room {
  id: Int

  fn of(n: Int) -> Room {
    Room(n)
  }
}

enum Light {
  Red
  Blue(n: Int)
}

let MOST = 9

fn run(n: Int) -> Int {
  n
}

interface Sized {
  fn area(self) -> Int
}
";
    const SRC: &str = r#"import shop.{Room, Light, MOST, run}
import models.{Order, kinds}

let CITIES = ["Montréal", "Laval"]

extend Room {
  fn twice(self) -> Int {
    run(self.id) * 2
  }
}

interface Scored {
  fn score(self) -> Int

  fn more(self) -> Int {
    let held = self.score() * 2
    held + run(1)
  }
}

type Part implements Scored {
  id: Int

  fn score(self) -> Int {
    self.id
  }
}

fn lit(l: Light) -> Int {
  match l {
    Red -> 1
    Blue(n) -> n
  }
}

fn first(outer: Int) -> Int {
  [1, 2].map(fn(each) => run(outer) + each)[0]
}

fn main() {
  let r = Room.of(3)
  print("{r.twice() + Room(id: 4).id + Part(1).more()} {Room.of(5).id}")
  print("{lit(shop.Red)} {first(2)} {CITIES.len()} {MOST} {Order(7).id} {kinds.one()} {boxes()}")
  print("as a text: {Paid}")
}

enum State {
  Paid = "paid"
}

type Box implements shop.Sized {
  size: Int

  fn area(self) -> Int {
    self.size
  }
}

fn boxes() -> Int {
  [Box(size: 1), Box(lit(shop.Red))].map(fn(b) => b.area())[0]
}
"#;
    let d = temp("names");
    let app = d.join("app");
    fs::create_dir_all(app.join("models")).unwrap();
    fs::write(app.join("shop.bx"), SHOP).unwrap();
    fs::write(app.join("models/order.bx"), "type Order {\n  id: Int\n}\n").unwrap();
    fs::write(app.join("models/kinds.bx"), "fn one() -> Int {\n  1\n}\n").unwrap();
    fs::write(app.join("main.bx"), SRC).unwrap();
    let uri = format!("file://{}", app.join("main.bx").display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","text":{}}}}}"#,
            json(SRC)
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(!m.contains("\"severity\": 1"), "the program compiles: {m}");

    // The line with this text, the word in it; the file and the line (from 1) where
    // it's declared; what hovering it shows.
    for (line, word, file, declared, shown) in [
        ("import shop", "Room", "shop.bx", 1, "type Room {"),
        ("import shop", "Light", "shop.bx", 9, "enum Light {"),
        ("import shop", "MOST", "shop.bx", 14, "MOST: Int"),
        (
            "import shop",
            "run",
            "shop.bx",
            16,
            "fn shop.run(n: Int) -> Int",
        ),
        ("import models", "Order", "order.bx", 1, "type Order {"),
        ("import models", "kinds", "kinds.bx", 1, ""),
        ("extend Room", "Room", "shop.bx", 1, "type Room {"),
        // A body in an interface.
        ("let held", "held", "main.bx", 16, "let held: Int"),
        ("let held", "score", "main.bx", 13, "Scored.score"),
        ("held + run", "held", "main.bx", 16, "Int"),
        (
            "held + run",
            "run",
            "shop.bx",
            16,
            "fn shop.run(n: Int) -> Int",
        ),
        // The cases of a match.
        ("Red -> 1", "Red", "shop.bx", 10, "Light.Red"),
        ("Blue(n) -> n", "Blue", "shop.bx", 11, "Light.Blue(n: Int)"),
        ("as a text", "Paid", "main.bx", 48, "State.Paid = "),
        // An interface of another file, and what stands in a list's `map`.
        ("type Box", "Sized", "shop.bx", 20, "interface Sized {"),
        ("Box(size: 1)", "Box(", "main.bx", 51, "Box"),
        (
            "Box(size: 1)",
            "lit",
            "main.bx",
            29,
            "fn lit(l: Light) -> Int",
        ),
        // A closure, and the names it takes from around it.
        ("[1, 2].map", "each", "main.bx", 37, "each: Int"),
        (
            "[1, 2].map",
            "run",
            "shop.bx",
            16,
            "fn shop.run(n: Int) -> Int",
        ),
        ("[1, 2].map", "outer", "main.bx", 36, "outer: Int"),
        ("+ each", "each)[", "main.bx", 37, "each: Int"),
        // A type before a dot, a field's name, and both inside a text.
        ("let r = Room.of", "Room", "shop.bx", 1, "type Room {"),
        ("Room(id: 4)", "id: 4", "shop.bx", 2, "Room.id: Int"),
        ("Room(id: 4)", "Room.of(5)", "shop.bx", 1, "type Room {"),
    ] {
        let at = format!(
            r#"{{"textDocument":{{"uri":"{uri}"}},"position":{}}}"#,
            pos(SRC, line, word)
        );
        let found = lsp.request("textDocument/definition", &at);
        let start = format!("\"line\": {}", declared - 1);
        assert!(
            found.contains(&format!("/{file}\"")) && found.contains(&start),
            "{word} in `{line}` is in {file}, line {declared}: {found}"
        );
        let hover = lsp.request("textDocument/hover", &at);
        assert!(
            hover.contains(shown) && !hover.contains("$env"),
            "{word} in `{line}`, {shown}: {hover}"
        );
    }

    // After a letter of two bytes: the whole program ended here.
    let accents = SRC.lines().position(|l| l.contains("Montréal")).unwrap();
    for column in 0..34 {
        let _ = lsp.request(
            "textDocument/hover",
            &format!(
                r#"{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{accents},"character":{column}}}}}"#
            ),
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// A message that can't be read ended the server, and the editor was left without it. It
/// has an answer now, and the next message too.
#[test]
fn a_message_it_cannot_read_is_not_the_end() {
    let d = temp("unreadable");
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");

    lsp.send(r#"{"a":"#);
    let m = lsp.recv();
    assert!(m.contains("-32700") && m.contains("not JSON"), "{m}");

    // Half an emoji, as JavaScript writes the text while it's typed.
    let uri = format!("file://{}/half.bx", d.display());
    lsp.notify(
        "textDocument/didOpen",
        &format!(
            r#"{{"textDocument":{{"uri":"{uri}","languageId":"binx","version":1,"text":"// \ud83d\nfn main() {{\n  print(1)\n}}\n"}}}}"#
        ),
    );
    let m = lsp.diagnostics(&uri);
    assert!(m.contains("\"diagnostics\": []"), "{m}");

    // The header's name in small letters.
    let body = r#"{"jsonrpc":"2.0","id":77,"method":"shutdown"}"#;
    write!(lsp.input, "content-length: {}\r\n\r\n{body}", body.len()).unwrap();
    lsp.input.flush().unwrap();
    let m = lsp.recv();
    assert!(m.contains("\"id\": 77"), "{m}");
    let _ = lsp.child.kill();
    let _ = lsp.child.wait();
}

/// Two open programs use the same file: when it's opened with a mistake that isn't saved, both
/// say so at once, not at the next letter typed.
#[test]
fn opening_a_file_checks_every_open_program() {
    let d = temp("opened");
    let shop = "fn price() -> Int {\n  5\n}\n";
    fs::write(d.join("shop.bx"), shop).unwrap();
    let uri = |name: &str| format!("file://{}", d.join(name).display());
    let mut lsp = Lsp::start(&d.join("home"));
    lsp.request("initialize", "{}");
    let open = |lsp: &mut Lsp, name: &str, text: &str| {
        let (uri, text) = (uri(name), json(text));
        let doc = format!(r#"{{"textDocument":{{"uri":"{uri}","text":{text}}}}}"#);
        lsp.notify("textDocument/didOpen", &doc);
    };
    for name in ["main.bx", "other.bx"] {
        let text = "import shop\n\nfn main() {\n  print(shop.price())\n}\n";
        fs::write(d.join(name), text).unwrap();
        open(&mut lsp, name, text);
    }
    open(&mut lsp, "shop.bx", "fn cost() -> Int {\n  5\n}\n");
    // What was said before the answer to a question is all there is.
    let id = lsp.next;
    lsp.next += 1;
    lsp.send(&format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"shutdown","params":null}}"#
    ));
    let mut wrong = Vec::new();
    loop {
        let m = lsp.recv();
        if m.contains(&format!("\"id\": {id},")) {
            break;
        }
        let of = ["main.bx", "other.bx"]
            .into_iter()
            .find(|n| m.contains(&uri(n)));
        wrong.extend(of.filter(|_| m.contains("\"severity\": 1")));
    }
    assert!(
        wrong.contains(&"main.bx") && wrong.contains(&"other.bx"),
        "{wrong:?}"
    );
    lsp.notify("exit", "null");
    assert!(lsp.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(&d);
}

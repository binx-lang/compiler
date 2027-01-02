//! The corners of the standard library that no other test reaches: tests/std
//! holds one `_test.bx` per module, and here are the calls that stop a program.
//! ci/std-coverage.sh says which lines are left.

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn binx(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

#[test]
fn every_module_has_its_tests() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/std");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.ends_with("_test.bx"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    for f in files {
        let o = binx(&["test", &f, "--timeout", "60s"], &dir);
        assert!(o.status.success(), "{f}\n{}", said(&o));
    }
}

/// What takes days: with a seed the clock is simulated.
#[test]
fn a_day_passes_at_once() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/std/simulated");
    let o = binx(&["test", "--seed", "1", "silence_test.bx"], &dir);
    assert!(o.status.success(), "{}", said(&o));
}

/// What a program says that has to stop by itself, with a failure. One that
/// doesn't is stopped after a minute: a test that waits for ever says nothing.
fn stops_by_itself(file: &Path, dir: &Path, workers: &str) -> String {
    let exe = file.with_extension("");
    let o = binx(
        &["build", file.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        dir,
    );
    assert!(o.status.success(), "{}", said(&o));
    let out = file.with_extension("txt");
    let to = std::fs::File::create(&out).unwrap();
    let mut program = Command::new(&exe);
    program
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdout(to.try_clone().unwrap())
        .stderr(to);
    if !workers.is_empty() {
        program.env("BINX_WORKERS", workers);
    }
    let mut running = program.spawn().unwrap();
    let start = Instant::now();
    let ended = loop {
        if let Some(status) = running.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = running.kill();
            let _ = running.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let all = String::from_utf8_lossy(&std::fs::read(&out).unwrap()).into_owned();
    let name = file.display();
    let Some(status) = ended else {
        panic!("{name} still ran after a minute (workers: {workers:?})\n{all}");
    };
    assert!(!status.success(), "{name}\n{all}");
    all
}

/// A mistake in the program itself stops it, and says what is wrong.
#[test]
fn a_wrong_call_stops_the_program() {
    let d = std::env::temp_dir().join(format!("binx-std-stops-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let cases = [
        (
            "gzip",
            "let _ = gzip.decompress_up_to(\"x\".to_bytes(), -1)",
            "gzip.decompress_up_to: the limit can't be negative, got -1",
        ),
        (
            "shared",
            "let t: shared.Table[Int, Int] = shared.table()\n  t.limit(-1, 0)",
            "shared: there can't be -1 entries",
        ),
        (
            "crypto",
            "let _ = crypto.pbkdf2_sha256(\"a\".to_bytes(), \"b\".to_bytes(), 1, 1025)",
            "crypto.pbkdf2_sha256: the length must be from 1 to 1024 bytes, got 1025",
        ),
        (
            "crypto",
            "let _ = crypto.random_bytes(-1)",
            "crypto.random_bytes: from 0 to 1048576 bytes, got -1",
        ),
        (
            "os",
            "for _ in 0..33 {\n    let _ = os.signals()\n  }",
            "os.signals(): too many listeners (at most 32)",
        ),
        (
            "time",
            "let far = time.from_unix(9_223_372_036)\n  print(far.add_days(1).iso())",
            "is outside the times BinX can hold (1677-09-21 to 2262-04-11)",
        ),
        (
            "http",
            "let _ = http.redirect(\"https://example.com\")",
            "http.redirect goes to a page of this site",
        ),
        (
            "http",
            "let ok = fn(_r: http.Request) -> http.Response! => http.text(\"\")\n  let _ = http.routes().get('a', ok)",
            "a route's path starts with /, and this one doesn't: a",
        ),
        (
            "http",
            "let ok = fn(_r: http.Request) -> http.Response! => http.text(\"\")\n  let _ = http.routes().get('/{a...}/b', ok)",
            "only the last part of a route's path can have ...: /{a...}/b",
        ),
        (
            "http",
            "let ok = fn(_r: http.Request) -> http.Response! => http.text(\"\")\n  let _ = http.routes().get('/a{b}', ok)",
            "{name} takes a whole part of a route's path, between two /: /a{b}",
        ),
        (
            "http",
            "let ok = fn(_r: http.Request) -> http.Response! => http.text(\"\")\n  let _ = http.routes().get('/{a}/{a}', ok)",
            "two parts of a route's path have the same name, a: /{a}/{a}",
        ),
        (
            "http",
            "let ok = fn(_r: http.Request) -> http.Response! => http.text(\"\")\n  let _ = http.routes().get('/{a}', ok).get('/{b}', ok)",
            "two routes answer GET /{b}: the other one is /{a}",
        ),
        (
            "http",
            "http.fake({})\n  let _ = http.get(\"http://example.com/\") catch _ { http.text(\"\") }\n  http.assert_sent(fn(_s) => false)",
            "no request like that was sent; sent: GET http://example.com/",
        ),
        (
            "http",
            "http.fake({})\n  http.assert_sent(fn(_s) => false)",
            "no request like that was sent; sent: nothing",
        ),
        (
            "http",
            "http.fake({})\n  let _ = http.get(\"http://example.com/\") catch _ { http.text(\"\") }\n  http.assert_not_sent(fn(_s) => true)",
            "a request like that was sent: GET http://example.com/",
        ),
        // Each of the 32 servers has answered before the next one starts:
        // otherwise the last one could get a place before they do, and serve
        // for ever.
        (
            "http\nimport net",
            "let ok = fn(_r: http.Request) -> http.Response => http.text(\"\")\n  for _ in 0..32 {\n    let l = net.listen(0) ?? panic(\"no port\")\n    spawn http.serve_on(l, 0, ok, http.Immediate, http.start_plain)\n    let _ = http.get(\"http://127.0.0.1:{l.port}/\")\n  }\n  http.serve_on(net.listen(0) ?? panic(\"no port\"), 0, ok, http.Immediate, http.start_plain)",
            "http: too many servers and listeners for signals in one program (at most 32)",
        ),
        (
            "http\nimport net\nimport websocket",
            "let l = net.listen(0) ?? panic(\"no port\")\n  let talk = fn(req: http.Request) -> http.Response => websocket.accept(req, fn(ws: websocket.Socket) -> ! { let _ = ws.receive() })\n  spawn http.serve_on(l, 0, talk, http.Immediate, http.start_plain)\n  let ws = websocket.connect(\"ws://127.0.0.1:{l.port}/\")\n  ws.close_with(1005, \"\")",
            "websocket: 1005 isn't a code a program may close with (1000 to 4999, but not 1005, 1006 or 1015)",
        ),
    ];
    for (i, (module, code, want)) in cases.iter().enumerate() {
        let file = d.join(format!("stops{i}.bx"));
        std::fs::write(
            &file,
            format!("import {module}\n\nfn main() -> ! {{\n  {code}\n}}\n"),
        )
        .unwrap();
        // Also with one worker, where the processes take turns in another order.
        for workers in ["", "1"] {
            let all = stops_by_itself(&file, &d, workers);
            assert!(all.contains(want), "{code}\n{all}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

//! `binx test`: finds the tests and runs them.
//!
//! A test file is any `*_test.bx`; its tests are the functions named `test_...`
//! that take nothing and return nothing. Each file is compiled once, with a
//! `fn main()` added at its end that runs the test named by the `BINX_TEST`
//! environment variable (std/testing.bx). Each test then runs as its own
//! program, several at a time, with a time limit: a test that crashes, panics
//! or never ends fails on its own and can't affect the others.

use std::collections::HashMap;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{fs, thread};

use super::{compile_with, diag, fail, lexer, link, parser, report, temp_dir, Opts};

/// One test: which file, which function and where it was compiled to.
struct Case {
    file: usize,
    index: usize,
    name: String,
}

enum Outcome {
    Pass,
    /// The program's output (stdout, then stderr), for a failed test.
    Fail(String),
    Timeout,
}

struct Ran {
    outcome: Outcome,
    time: Duration,
}

pub fn test_cmd(args: &[String]) {
    let mut opts = Opts::default();
    let mut filter: Option<String> = None;
    let mut timeout = Duration::from_secs(10);
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--filter" => {
                filter = Some(
                    it.next()
                        .cloned()
                        .unwrap_or_else(|| fail("--filter needs some text")),
                )
            }
            "--timeout" => {
                let s = it
                    .next()
                    .unwrap_or_else(|| fail("--timeout needs a number of seconds"));
                let secs: u64 = s.parse().unwrap_or_else(|_| {
                    fail(format!("--timeout {s}: expected a whole number of seconds"))
                });
                timeout = Duration::from_secs(secs.max(1));
            }
            _ if opts.take(a) => {}
            _ if a.starts_with('-') => fail(format!("unknown option {a}; see `binx` for usage")),
            _ => roots.push(PathBuf::from(a)),
        }
    }
    if roots.is_empty() {
        roots.push(PathBuf::from("."));
    }
    let mut files = Vec::new();
    for r in &roots {
        if r.is_file() {
            files.push(r.clone());
        } else if r.is_dir() {
            find_tests(r, &mut files);
        } else {
            fail(format!("{} not found", r.display()));
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        println!(
            "no test files: tests go in files ending in _test.bx, in functions named test_...()"
        );
        return;
    }

    let color = std::io::stdout().is_terminal();
    let started = Instant::now();
    let dir = temp_dir();
    let mut cases = Vec::new();
    let mut exes = Vec::new();
    for (fi, file) in files.iter().enumerate() {
        let names = test_names(file);
        let exe = dir.join(format!("test{fi}"));
        if !names.is_empty() {
            let src = fs::read_to_string(file)
                .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
            let mut edits = HashMap::new();
            edits.insert(file.clone(), with_main(&src, &names));
            let prog = compile_with(file, opts, &edits);
            link(&prog, &exe);
        }
        for (index, name) in names.into_iter().enumerate() {
            let shown = shown(file);
            if filter
                .as_ref()
                .is_some_and(|f| !name.contains(f.as_str()) && !shown.contains(f.as_str()))
            {
                continue;
            }
            cases.push(Case {
                file: fi,
                index,
                name,
            });
        }
        exes.push(exe);
    }

    // Start each program once with no test chosen: macOS checks a new
    // executable the first time it runs (about 75 ms), and the tests
    // shouldn't each wait for that, or have it counted in their time.
    thread::scope(|s| {
        for exe in exes.iter().filter(|e| e.is_file()) {
            s.spawn(move || {
                let _ = Command::new(exe)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            });
        }
    });

    // Run every test, a few at a time.
    let results: Vec<Mutex<Option<Ran>>> = cases.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(cases.len().max(1));
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(c) = cases.get(i) else { break };
                let ran = run_one(&exes[c.file], c.index, timeout);
                *results[i].lock().unwrap() = Some(ran);
            });
        }
    });
    let _ = fs::remove_dir_all(&dir);

    // Report, file by file, in order.
    let (green, red, dim, reset) = if color {
        ("\x1b[32m", "\x1b[31m", "\x1b[2m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let (mut passed, mut failed) = (0, 0);
    let mut last_file = usize::MAX;
    for (c, r) in cases.iter().zip(&results) {
        let r = r.lock().unwrap().take().expect("every test ran");
        if c.file != last_file {
            last_file = c.file;
            println!("{}", shown(&files[c.file]));
        }
        let label = c.name.trim_start_matches("test_").replace('_', " ");
        let ms = r.time.as_secs_f64() * 1000.0;
        match r.outcome {
            Outcome::Pass => {
                passed += 1;
                println!("  {green}✓{reset} {label}  {dim}{ms:.1} ms{reset}");
            }
            Outcome::Fail(out) => {
                failed += 1;
                println!("  {red}✗ {label}{reset}");
                for line in out.trim_end().lines() {
                    println!("      {line}");
                }
            }
            Outcome::Timeout => {
                failed += 1;
                println!("  {red}✗ {label}{reset}");
                println!("      still running after {} s, so it was stopped (--timeout to change the limit)", timeout.as_secs());
            }
        }
    }
    let total = started.elapsed().as_secs_f64() * 1000.0;
    if cases.is_empty() {
        println!("no tests matched");
    } else if failed == 0 {
        println!("{green}{passed} passed{reset} {dim}({total:.0} ms){reset}");
    } else {
        println!("{passed} passed, {red}{failed} failed{reset} {dim}({total:.0} ms){reset}");
        std::process::exit(1);
    }
}

/// A path as the user would write it: `money_test.bx`, not `./money_test.bx`.
fn shown(p: &Path) -> String {
    p.strip_prefix(".").unwrap_or(p).display().to_string()
}

/// Every *_test.bx under `dir`, skipping hidden folders and build output.
fn find_tests(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !name.starts_with('.') && !matches!(name.as_str(), "target" | "node_modules") {
                find_tests(&p, out);
            }
        } else if name.ends_with("_test.bx") {
            out.push(p);
        }
    }
}

/// The test functions of `file`, in source order. Exits with a diagnostic if
/// one takes arguments or returns something, or if the file has its own main.
fn test_names(file: &Path) -> Vec<String> {
    let src = fs::read_to_string(file)
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
    let mut sm = diag::SourceMap::default();
    let base = sm.add(file.display().to_string(), src.clone());
    let toks = lexer::lex(&src, base).unwrap_or_else(|d| report(&sm, d));
    let (module, _) = parser::parse(toks, 0, "", false).unwrap_or_else(|d| report(&sm, d));
    let mut names = Vec::new();
    for f in &module.funcs {
        if f.name == "main" {
            report(
                &sm,
                diag::Diag::new("a test file can't have its own `fn main()`", f.name_span)
                    .help("`binx test` adds one that runs the tests; move the program's main to another file"),
            );
        }
        if !f.name.starts_with("test_") {
            continue;
        }
        if !f.params.is_empty() || f.ret.is_some() {
            report(
                &sm,
                diag::Diag::new(
                    format!("test `{}` must take nothing and return nothing", f.name),
                    f.name_span,
                )
                .help(format!(
                    "fn {}() ... end; rename it if it's a helper, not a test",
                    f.name
                )),
            );
        }
        names.push(f.name.clone());
    }
    names
}

/// The file's source with a `fn main()` at its end (so line numbers in
/// messages stay the same) that runs the test chosen by BINX_TEST.
fn with_main(src: &str, names: &[String]) -> String {
    let mut s = src.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("\nimport testing\n\nfn main()\n  match testing.selected()\n");
    for (i, n) in names.iter().enumerate() {
        s.push_str(&format!("    {i} -> {n}()\n"));
    }
    s.push_str("    _ -> testing.no_test()\n  end\nend\n");
    s
}

/// Runs test `index` of a compiled test file, with a time limit.
fn run_one(exe: &Path, index: usize, timeout: Duration) -> Ran {
    let start = Instant::now();
    let child = Command::new(exe)
        .env("BINX_TEST", index.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            return Ran {
                outcome: Outcome::Fail(format!("cannot run the test: {e}")),
                time: start.elapsed(),
            }
        }
    };
    // Read the output on other threads, so a chatty test can't fill a pipe and stall.
    let mut out_pipe = child.stdout.take().expect("piped");
    let mut err_pipe = child.stderr.take().expect("piped");
    let out_t = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out_pipe.read_to_end(&mut b);
        b
    });
    let err_t = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err_pipe.read_to_end(&mut b);
        b
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(1)),
            Err(_) => break None,
        }
    };
    let time = start.elapsed();
    let out = out_t.join().unwrap_or_default();
    let err = err_t.join().unwrap_or_default();
    let outcome = match status {
        None => Outcome::Timeout,
        Some(st) if st.success() => Outcome::Pass,
        Some(st) => {
            let mut text = String::from_utf8_lossy(&out).to_string();
            text.push_str(&String::from_utf8_lossy(&err));
            if text.trim().is_empty() {
                text = match st.code() {
                    Some(c) => format!("the test stopped with exit status {c}"),
                    None => "the test was stopped by a signal".to_string(),
                };
            }
            Outcome::Fail(text)
        }
    };
    Ran { outcome, time }
}

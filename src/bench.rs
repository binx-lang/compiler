//! `binx bench`: how fast is this function? Like `go test -bench` and
//! `cargo bench`.
//!
//! Benchmarks are functions named `bench_...` in `*_test.bx` or `*_bench.bx`
//! files, taking nothing and returning nothing or an `Int` (returning the
//! result keeps the compiler from skipping work whose result is unused).
//! Each file is built like `binx build` (with any speed flag given), with a
//! `fn main()` added that times the benchmark chosen by `BINX_TEST`
//! (std/testing.bx): it finds how many calls take about 25 ms, then times
//! 10 batches of that many. One benchmark runs at a time, so they don't
//! slow each other down. Each result is kept in ~/.binx/cache/bench, and
//! the next run says how it changed.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};

use super::{
    ast::TypeExpr, compile_with, diag, fail, lexer, link, parser, pkg, report, sha256, temp_dir,
    Opts,
};

/// The longest one benchmark may take.
const TIMEOUT: Duration = Duration::from_secs(120);

/// A benchmark function: its name and whether it returns an `Int`.
struct Bench {
    name: String,
    gives_int: bool,
}

/// The `bench_...` functions of a file, checked.
fn bench_names(file: &Path) -> Vec<Bench> {
    let src = fs::read_to_string(file)
        .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
    let mut sm = diag::SourceMap::default();
    let base = sm.add(file.display().to_string(), src.clone());
    let toks = lexer::lex(&src, base).unwrap_or_else(|d| report(&sm, d));
    let (module, _) = parser::parse(toks, 0, "", false).unwrap_or_else(|d| report(&sm, d));
    let mut out = Vec::new();
    for f in &module.funcs {
        if f.name == "main" {
            report(
                &sm,
                diag::Diag::new("a benchmark file can't have its own `fn main()`", f.name_span)
                    .help("`binx bench` adds one that runs the benchmarks; move the program's main to another file"),
            );
        }
        if !f.name.starts_with("bench_") {
            continue;
        }
        let gives_int = match &f.ret {
            None => false,
            Some(TypeExpr::Named(n, _)) if n == "Int" => true,
            Some(_) => report(
                &sm,
                diag::Diag::new(
                    format!("benchmark `{}` must return nothing or an Int", f.name),
                    f.name_span,
                )
                .help("return a count or a sum of the work (`-> Int`): it keeps the work from being skipped"),
            ),
        };
        if !f.params.is_empty() {
            report(
                &sm,
                diag::Diag::new(
                    format!("benchmark `{}` must take nothing", f.name),
                    f.name_span,
                )
                .help(format!(
                    "fn {}() {{ ... }}: build its input inside, or in a helper it calls",
                    f.name
                )),
            );
        }
        out.push(Bench {
            name: f.name.clone(),
            gives_int,
        });
    }
    out
}

/// The file with a `fn main()` at its end that times the chosen benchmark.
fn with_main(src: &str, benches: &[Bench]) -> String {
    let mut s = src.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("\nimport testing\n");
    for (i, b) in benches.iter().enumerate() {
        if b.gives_int {
            s.push_str(&format!(
                "\nfn binx_bench_run{i}() -> Int {{\n  {}()\n}}\n",
                b.name
            ));
        } else {
            s.push_str(&format!(
                "\nfn binx_bench_run{i}() -> Int {{\n  {}()\n  0\n}}\n",
                b.name
            ));
        }
    }
    s.push_str("\nfn main() {\n  match testing.selected() {\n");
    for i in 0..benches.len() {
        s.push_str(&format!("    {i} -> testing.bench(binx_bench_run{i})\n"));
    }
    s.push_str("    _ -> testing.no_test()\n  }\n}\n");
    s
}

fn find(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !name.starts_with('.') && name != "target" && name != "node_modules" {
                find(&p, out);
            }
        } else if name.ends_with("_test.bx") || name.ends_with("_bench.bx") {
            out.push(p);
        }
    }
}

/// `bench_parse_csv` → "parse csv".
fn label(name: &str) -> String {
    name.trim_start_matches("bench_").replace('_', " ")
}

/// 1234.5 ns → "1.23 µs".
fn show_ns(ns: f64) -> String {
    if ns < 1_000.0 {
        format!("{ns:.1} ns")
    } else if ns < 1_000_000.0 {
        format!("{:.2} µs", ns / 1e3)
    } else if ns < 1_000_000_000.0 {
        format!("{:.2} ms", ns / 1e6)
    } else {
        format!("{:.2} s", ns / 1e9)
    }
}

/// 24576000 → "24,576,000".
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What one benchmark measured.
struct Measured {
    /// The middle batch's time per call.
    median: f64,
    /// How far the batches were from each other, as a fraction of `median`.
    spread: f64,
    calls: u64,
}

/// Reads the `binx-bench <calls> <ns>` lines the program prints.
fn measure(text: &str) -> Option<Measured> {
    let mut per_call = Vec::new();
    let mut calls = 0u64;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("binx-bench ") else {
            continue;
        };
        let mut it = rest.split_whitespace();
        let n: u64 = it.next()?.parse().ok()?;
        let ns: f64 = it.next()?.parse().ok()?;
        calls += n;
        per_call.push(ns / n.max(1) as f64);
    }
    if per_call.is_empty() {
        return None;
    }
    per_call.sort_by(|a, b| a.total_cmp(b));
    let median = per_call[per_call.len() / 2];
    let spread = if median > 0.0 {
        (per_call[per_call.len() - 1] - per_call[0]) / 2.0 / median
    } else {
        0.0
    };
    Some(Measured {
        median,
        spread,
        calls,
    })
}

/// "8% faster than last time", or nothing when the change is within the
/// noise.
fn compared(now: &Measured, was: f64) -> String {
    if was <= 0.0 {
        return String::new();
    }
    let change = (now.median - was) / was;
    let noise = now.spread.max(0.03);
    if change.abs() <= noise {
        format!("  (last time {}: no real change)", show_ns(was))
    } else if change < 0.0 {
        format!(
            "  (last time {}: {:.0}% faster)",
            show_ns(was),
            -change * 100.0
        )
    } else {
        format!(
            "  (last time {}: {:.0}% slower)",
            show_ns(was),
            change * 100.0
        )
    }
}

/// Where a file's last results are kept.
fn saved(file: &Path, flags: &str) -> PathBuf {
    let abs = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let mut h = sha256::Sha256::new();
    h.update(abs.display().to_string().as_bytes());
    h.update(flags.as_bytes());
    let hex = h.hex();
    pkg::home().join("cache").join("bench").join(&hex[..16])
}

fn load(path: &Path) -> HashMap<String, f64> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (name, ns) = l.split_once(' ')?;
            Some((name.to_string(), ns.parse().ok()?))
        })
        .collect()
}

/// Runs benchmark `index` of a compiled file: its output, or why it failed.
fn run_one(exe: &Path, index: usize) -> Result<String, String> {
    let mut cmd = Command::new(exe);
    crate::child::ends_with_binx(&mut cmd, crate::child::End::AtOnce);
    let mut child = cmd
        .env("BINX_TEST", index.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run the benchmark: {e}"))?;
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
    let start = Instant::now();
    let status = loop {
        if let Ok(Some(s)) = child.try_wait() {
            break Some(s);
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let out = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).into_owned();
    match status {
        None => Err(format!(
            "stopped after {} seconds: one call takes too long to measure this way",
            TIMEOUT.as_secs()
        )),
        Some(s) if s.success() => Ok(out),
        Some(_) => Err(format!("{out}{err}").trim_end().to_string()),
    }
}

pub fn bench_cmd(args: &[String]) {
    let mut opts = Opts {
        release: true,
        ..Opts::default()
    };
    let mut typed: Vec<&str> = Vec::new();
    let mut filter: Option<String> = None;
    let mut save = true;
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
            "--no-save" => save = false,
            _ if opts.take(a) => typed.push(a),
            _ if a.starts_with('-') => {
                crate::mistyped(format!("unknown option {a}; see `binx` for usage"))
            }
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
            find(r, &mut files);
        } else {
            fail(format!("{} not found", r.display()));
        }
    }
    files.sort();
    files.dedup();
    let flags = typed.join(" ");
    let color = crate::in_color(&std::io::stdout());
    let (dim, reset) = if color {
        ("\x1b[2m", "\x1b[0m")
    } else {
        ("", "")
    };
    let dir = temp_dir();
    let mut found = 0;
    let mut failed = 0;
    for (fi, file) in files.iter().enumerate() {
        let benches: Vec<Bench> = bench_names(file)
            .into_iter()
            .filter(|b| {
                filter.as_ref().is_none_or(|f| {
                    b.name.contains(f.as_str()) || file.display().to_string().contains(f.as_str())
                })
            })
            .collect();
        if benches.is_empty() {
            continue;
        }
        let src = fs::read_to_string(file)
            .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
        let mut edits = HashMap::new();
        edits.insert(file.clone(), with_main(&src, &benches));
        let exe = dir.join(format!("bench{fi}"));
        let prog = compile_with(
            file,
            Opts {
                quiet: found > 0,
                ..opts
            },
            &edits,
        );
        link(&prog, &exe);
        let shown = file
            .strip_prefix("./")
            .unwrap_or(file)
            .display()
            .to_string();
        println!(
            "{shown}{}",
            if flags.is_empty() {
                String::new()
            } else {
                format!("  {dim}({flags}){reset}")
            }
        );
        let store = saved(file, &flags);
        let last = load(&store);
        let mut keep: Vec<String> = Vec::new();
        let width = benches
            .iter()
            .map(|b| label(&b.name).len())
            .max()
            .unwrap_or(0);
        for (i, b) in benches.iter().enumerate() {
            found += 1;
            match run_one(&exe, i).map(|o| measure(&o)) {
                Ok(Some(m)) => {
                    println!(
                        "  {:<width$}  {:>10}/call  ±{:<4}  {dim}{} calls{reset}{}",
                        label(&b.name),
                        show_ns(m.median),
                        format!("{:.0}%", m.spread * 100.0),
                        thousands(m.calls),
                        last.get(&b.name)
                            .map_or(String::new(), |&was| compared(&m, was)),
                    );
                    keep.push(format!("{} {}", b.name, m.median));
                }
                Ok(None) => {
                    failed += 1;
                    println!(
                        "  {:<width$}  failed: it printed no timings (this is a binx bug)",
                        label(&b.name)
                    );
                }
                Err(e) => {
                    failed += 1;
                    println!("  {:<width$}  failed:", label(&b.name));
                    for line in e.lines() {
                        println!("    {line}");
                    }
                }
            }
        }
        if save && !keep.is_empty() {
            // Results of benchmarks not run this time (a filter) are kept.
            let mut all = last;
            for k in &keep {
                if let Some((n, v)) = k.split_once(' ') {
                    all.insert(n.to_string(), v.parse().unwrap_or(0.0));
                }
            }
            let mut lines: Vec<String> = all.iter().map(|(n, v)| format!("{n} {v}")).collect();
            lines.sort();
            if let Some(p) = store.parent() {
                let _ = fs::create_dir_all(p);
            }
            let _ = fs::write(&store, lines.join("\n") + "\n");
        }
    }
    let _ = fs::remove_dir_all(&dir);
    if found == 0 {
        println!("no benchmarks: they go in files ending in _test.bx or _bench.bx, in functions named bench_...()");
        return;
    }
    if failed > 0 {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_timings() {
        let m =
            measure("hello\nbinx-bench 1000 2000\nbinx-bench 1000 2200\nbinx-bench 1000 1800\n")
                .unwrap();
        assert_eq!(m.median, 2.0);
        assert_eq!(m.calls, 3000);
        assert!((m.spread - 0.1).abs() < 1e-9);
        assert!(measure("nothing").is_none());
    }

    #[test]
    fn shows_numbers() {
        assert_eq!(show_ns(41.25), "41.2 ns");
        assert_eq!(show_ns(1234.5), "1.23 µs");
        assert_eq!(show_ns(2_500_000.0), "2.50 ms");
        assert_eq!(thousands(24_576_000), "24,576,000");
        assert_eq!(thousands(999), "999");
        assert_eq!(label("bench_parse_csv"), "parse csv");
    }

    #[test]
    fn compares_with_last_time() {
        let m = Measured {
            median: 90.0,
            spread: 0.01,
            calls: 1,
        };
        assert!(compared(&m, 100.0).contains("10% faster"));
        assert!(compared(&m, 75.0).contains("20% slower"));
        assert!(compared(&m, 91.0).contains("no real change"));
    }
}

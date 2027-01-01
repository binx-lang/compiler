//! `binx test`: finds the tests and runs them.
//!
//! A test file is any `*_test.bx`; its tests are the functions named `test_...`
//! that take nothing and return nothing. Each file is compiled once, with a
//! `fn main()` added at its end that runs the test named by the `BINX_TEST`
//! environment variable (std/testing.bx). Each test then runs as its own
//! program, several at a time, with a time limit: a test that crashes, panics
//! or never ends fails on its own and can't affect the others.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{fs, thread};

use super::{
    behaviour, compile_with, diag, fail, lexer, link, memory, parser, report, temp_dir, Opts,
};
use memory::Budget;

/// One test: which file, which function and where it was compiled to.
struct Case {
    file: usize,
    index: usize,
    name: String,
    /// `# test-panic: text` above the test: it passes only if it stops
    /// with a panic whose message contains `text`.
    panics: Option<String>,
}

enum Outcome {
    /// What the test printed (compared between builds under a speed flag).
    Pass(Vec<u8>),
    /// The program's output (stdout, then stderr), for a failed test.
    Fail(String),
    Timeout,
}

struct Ran {
    outcome: Outcome,
    time: Duration,
    /// What it said on its error output: a panic's message is there.
    stderr: String,
}

/// The flags given, as typed, for messages: `--unchecked --no-preempt`.
fn flag_names(o: &Opts) -> String {
    if o.like_c {
        return "--like-c".into();
    }
    let mut v = Vec::new();
    if o.unchecked {
        v.push("--unchecked");
    }
    if o.no_preempt {
        v.push("--no-preempt");
    }
    v.join(" ")
}

/// The simulated network of seeded runs: `--faults` (BINX_FAULTS) and
/// `--net` (BINX_NET), as given, for every seeded test run.
static SIM_NET: std::sync::OnceLock<(Option<String>, Option<String>)> = std::sync::OnceLock::new();

/// `--faults reset,split --net real`, as typed, for replay messages.
fn sim_flags() -> String {
    let mut v = String::new();
    if let Some((faults, net)) = SIM_NET.get() {
        if let Some(f) = faults {
            v.push_str(&format!(" --faults {f}"));
        }
        if let Some(n) = net {
            v.push_str(&format!(" --net {n}"));
        }
    }
    v
}

/// `--timeout`: `30s`, `2m`, or a number of seconds. A plain number of an hour
/// or more was meant in milliseconds: `60000`, for a minute, gave a test that
/// ate the memory 16 hours to do it in.
fn time_limit(text: &str) -> Result<Duration, String> {
    let (number, each) = match (text.strip_suffix('s'), text.strip_suffix('m')) {
        (Some(n), _) => (n, 1),
        (_, Some(n)) => (n, 60),
        _ => (text, 1),
    };
    let secs = number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(each))
        .ok_or("expected a time, like 30s or 2m (a plain number is seconds)")?;
    if number == text && secs >= 3600 {
        return Err(format!(
            "a plain number is seconds, so that's {} minutes. Write {}s if you meant milliseconds, or {}m if you do want that long",
            secs / 60,
            (secs / 1000).max(1),
            secs / 60
        ));
    }
    Ok(Duration::from_secs(secs.max(1)))
}

pub fn test_cmd(args: &[String]) {
    let mut opts = Opts::default();
    let mut filter: Option<String> = None;
    let mut timeout = Duration::from_secs(10);
    let mut memory = Budget::of_machine(memory::machine());
    let mut min_cov: Option<f64> = None;
    let mut no_compare = false;
    // Seeded runs (BINX_SEED): one seed, or seeds 1 to n, each test tried
    // with every one until it fails.
    let mut seeds: Option<(u64, u64)> = None;
    let mut faults: Option<String> = None;
    let mut net: Option<String> = None;
    let mut record = false;
    opts.testing = true;
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--filter" => {
                filter = Some(
                    it.next()
                        .cloned()
                        .unwrap_or_else(|| crate::mistyped("--filter needs some text")),
                )
            }
            "--timeout" => {
                let s = it.next().unwrap_or_else(|| {
                    crate::mistyped("--timeout needs a time, like --timeout 30s or 2m")
                });
                timeout = time_limit(s)
                    .unwrap_or_else(|why| crate::mistyped(format!("--timeout {s}: {why}")));
            }
            "--memory" => {
                let s = it.next().unwrap_or_else(|| {
                    crate::mistyped("--memory needs a size, like --memory \"4 GB\", or none")
                });
                memory = match crate::pkg::memory_size(s) {
                    _ if s == "none" => Budget::none(),
                    Some(each) => Budget::of_each(each as u64, memory::machine()),
                    None => crate::mistyped(format!(
                        "--memory {s}: expected a size, like \"4 GB\" or 500MB, or none"
                    )),
                };
            }
            "--coverage" => opts.coverage = true,
            "--no-compare" => no_compare = true,
            "--record" => record = true,
            "--seed" | "--seeds" => {
                let many = a == "--seeds";
                let s = it.next().unwrap_or_else(|| {
                    crate::mistyped(if many {
                        "--seeds needs how many seeds to try, like --seeds 1000"
                    } else {
                        "--seed needs a whole number, like --seed 42"
                    })
                });
                let n: u64 = s.parse().unwrap_or_else(|_| {
                    crate::mistyped(format!("{a} {s}: expected a whole number"))
                });
                if seeds.is_some() {
                    crate::mistyped("give --seed or --seeds once");
                }
                if many && n == 0 {
                    crate::mistyped("--seeds 0 tries nothing: give how many seeds to try");
                }
                seeds = Some(if many { (1, n) } else { (n, 1) });
            }
            "--faults" => {
                let f = it.next().unwrap_or_else(|| {
                    crate::mistyped(
                        "--faults needs which faults, like --faults all or --faults reset,split",
                    )
                });
                check_faults(f);
                faults = Some(f.clone());
            }
            "--net" => {
                let n = it
                    .next()
                    .unwrap_or_else(|| crate::mistyped("--net needs sim or real, like --net real"));
                if n != "sim" && n != "real" {
                    crate::mistyped(format!("--net {n}: expected sim or real"));
                }
                net = Some(n.clone());
            }
            "--min" => {
                let s = it
                    .next()
                    .unwrap_or_else(|| crate::mistyped("--min needs a percentage, like --min 80"));
                let v: f64 = s.trim_end_matches('%').parse().unwrap_or_else(|_| {
                    crate::mistyped(format!("--min {s}: expected a percentage"))
                });
                if !(0.0..=100.0).contains(&v) {
                    crate::mistyped(format!("--min {s}: a percentage goes from 0 to 100"));
                }
                min_cov = Some(v);
                opts.coverage = true;
            }
            _ if opts.take(a) => {}
            _ if a.starts_with('-') => {
                crate::mistyped(format!("unknown option {a}; see `binx` for usage"))
            }
            _ => roots.push(PathBuf::from(a)),
        }
    }
    if seeds.is_none() && (faults.is_some() || net.is_some()) {
        let which = if faults.is_some() {
            "--faults"
        } else {
            "--net"
        };
        crate::mistyped(format!(
            "{which} works in seeded runs: add --seeds, like `binx test --seeds 1000 {which} {}`",
            if faults.is_some() { "all" } else { "real" }
        ));
    }
    if faults.is_some() && net.as_deref() == Some("real") {
        crate::mistyped("--faults needs the simulated network: leave out --net real");
    }
    let _ = SIM_NET.set((faults, net));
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

    // With a speed flag, every test also runs in a default build, and the
    // two are compared: a test that only passes because a check is off (an
    // overflow that wraps around instead of stopping) shows up here.
    // The same for `@unchecked` settings in the code: the default build is
    // then `--strict`, every check on.
    let flagged = opts.unchecked || opts.no_preempt;
    let plain = Opts {
        unchecked: false,
        no_preempt: false,
        like_c: false,
        strict: true,
        quiet: true,
        ..opts
    };
    let fast = Opts {
        coverage: false,
        ..opts
    };
    // Per test file: does it run twice?
    let mut compare_file: Vec<bool> = Vec::new();
    // Some program has `@unchecked`, and `--no-compare` skipped the check.
    let mut skipped_attrs = false;
    // The profile the second run used, to name it.
    let mut profile = None;
    let color = crate::in_color(&std::io::stdout());
    if no_compare && flagged {
        let (r, z) = if color {
            ("\x1b[1;31m", "\x1b[0m")
        } else {
            ("", "")
        };
        risk_box(&flag_names(&opts), r, z);
    }
    let started = Instant::now();
    let dir = temp_dir();
    // What the tests do outside the program, against binx.behaviour.
    let root = crate::pkg::project_root();
    if let (true, Err(e)) = (record, &root) {
        fail(format!(
            "--record writes {}, next to binx.json: {e}",
            behaviour::FILE
        ));
    }
    let known = root
        .as_ref()
        .ok()
        .and_then(|r| behaviour::read(r).unwrap_or_else(|e| fail(e)));
    let acts = dir.join("acts");
    if record || known.is_some() {
        let _ = RECORD.set(acts.clone());
    }
    let mut cases = Vec::new();
    let mut exes = Vec::new();
    let mut fast_exes = Vec::new();
    // Per test program: the file and line of each counted statement.
    let mut cov_maps: Vec<Vec<(String, usize)>> = Vec::new();
    for (fi, file) in files.iter().enumerate() {
        let names = test_names(file);
        let exe = dir.join(format!("test{fi}"));
        if !names.is_empty() {
            let src = fs::read_to_string(file)
                .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", file.display())));
            let mut edits = HashMap::new();
            edits.insert(file.clone(), with_main(&src, &names));
            // The build as asked (settings printed once), then, if it
            // turns off any check, a `--strict` build to compare with.
            let asked = compile_with(file, opts, &edits);
            profile = profile.or(asked.profile);
            let twice = (flagged || asked.has_unchecked) && !no_compare;
            skipped_attrs |= asked.has_unchecked && no_compare;
            let fexe = dir.join(format!("fast{fi}"));
            if twice {
                let prog = compile_with(file, plain, &edits);
                link(&prog, &exe);
                cov_maps.push(prog.cov_lines.clone());
                if opts.coverage {
                    link(
                        &compile_with(
                            file,
                            Opts {
                                quiet: true,
                                ..fast
                            },
                            &edits,
                        ),
                        &fexe,
                    );
                } else {
                    link(&asked, &fexe);
                }
            } else {
                link(&asked, &exe);
                cov_maps.push(asked.cov_lines.clone());
            }
            fast_exes.push(fexe);
            compare_file.push(twice);
        } else {
            cov_maps.push(Vec::new());
            fast_exes.push(dir.join(format!("fast{fi}")));
            compare_file.push(false);
        }
        for (index, (name, panics, _)) in names.into_iter().enumerate() {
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
                panics,
            });
        }
        exes.push(exe);
    }
    // `--no-compare` with nothing to compare is a mistake worth saying:
    // the tests would run once either way.
    if no_compare && !flagged && !skipped_attrs {
        fail("--no-compare only makes sense with --unchecked, --no-preempt or --like-c, or with code that has an @unchecked setting");
    }

    // Start each program once with no test chosen: macOS checks a new
    // executable the first time it runs (about 75 ms), and the tests
    // shouldn't each wait for that, or have it counted in their time.
    thread::scope(|s| {
        for exe in exes.iter().chain(&fast_exes).filter(|e| e.is_file()) {
            s.spawn(move || {
                let mut cmd = Command::new(exe);
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = crate::child::within(&mut cmd, timeout);
            });
        }
    });

    // Run every test, a few at a time.
    let results: Vec<Mutex<Option<Ran>>> = cases.iter().map(|_| Mutex::new(None)).collect();
    let fast_results: Vec<Mutex<Option<Ran>>> = cases.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(cases.len().max(1));
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(c) = cases.get(i) else { break };
                let cov_file = opts.coverage.then(|| dir.join(format!("cov{i}")));
                let _w = crate::waiting::on(format!("running the test \"{}\"", c.name));
                let ran = run_seeded(
                    &exes[c.file],
                    c.index,
                    (timeout, &memory),
                    cov_file.as_deref(),
                    seeds,
                );
                *results[i].lock().unwrap() = Some(ran);
                if compare_file[c.file] {
                    let ran = run_one(
                        &fast_exes[c.file],
                        c.index,
                        (timeout, &memory),
                        None,
                        seeds.map(|s| s.0),
                    );
                    *fast_results[i].lock().unwrap() = Some(ran);
                }
            });
        }
    });
    // Coverage: which counted statements ran in any test.
    let coverage = opts.coverage.then(|| {
        let mut lines: BTreeMap<String, (BTreeSet<usize>, BTreeSet<usize>)> = BTreeMap::new();
        for (i, c) in cases.iter().enumerate() {
            let hits = fs::read(dir.join(format!("cov{i}"))).unwrap_or_default();
            for (k, (path, line)) in cov_maps[c.file].iter().enumerate() {
                if !counts(path) {
                    continue;
                }
                let e = lines.entry(shown(Path::new(path))).or_default();
                e.0.insert(*line);
                if hits.get(k).is_some_and(|&b| b != 0) {
                    e.1.insert(*line);
                }
            }
        }
        lines
    });
    // Files that no test imports: none of their lines ran. Only when everything ran.
    let mut programs = Vec::new();
    let coverage = coverage.map(|mut lines| {
        if filter.is_none() {
            let loaded: BTreeSet<&str> =
                cov_maps.iter().flatten().map(|(p, _)| p.as_str()).collect();
            let loaded: BTreeSet<String> = loaded.iter().map(|p| shown(Path::new(p))).collect();
            for file in roots
                .iter()
                .filter(|r| r.is_dir())
                .flat_map(|r| own_files(r))
            {
                let name = shown(&file);
                if loaded.contains(&name) || lines.contains_key(&name) {
                    continue;
                }
                match never_imported(&file) {
                    Left::Lines(all) if !all.is_empty() => {
                        lines.insert(name, (all, BTreeSet::new()));
                    }
                    Left::Lines(_) => {}
                    Left::Program => programs.push(name),
                }
            }
        }
        lines
    });
    let acts = behaviour::recorded(&String::from_utf8_lossy(
        &fs::read(&acts).unwrap_or_default(),
    ));
    let _ = fs::remove_dir_all(&dir);

    // Report, file by file, in order.
    let (green, red, dim, reset) = if color {
        ("\x1b[32m", "\x1b[31m", "\x1b[2m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let (mut passed, mut failed) = (0, 0);
    let mut last_file = usize::MAX;
    // What the second run turned off: the flags, and/or your `@unchecked`.
    let attrs = compare_file.iter().any(|&c| c) && !flagged || skipped_attrs;
    let what = match profile {
        Some(p) => format!("the {p} profile"),
        None => "your @unchecked settings".to_string(),
    };
    let flags = match (flag_names(&opts), attrs) {
        (f, false) => f,
        (f, true) if f.is_empty() => what,
        (f, true) => format!("{f} and {what}"),
    };
    for (i, (c, r)) in cases.iter().zip(&results).enumerate() {
        let r = expect_panic(r.lock().unwrap().take().expect("every test ran"), &c.panics);
        let f = fast_results[i]
            .lock()
            .unwrap()
            .take()
            .map(|f| expect_panic(f, &c.panics));
        // Under a speed flag: the default build's result, unless the two differ.
        let r = match (r, f) {
            (r, None) => r,
            (r, Some(f)) => match (&r.outcome, f.outcome) {
                (Outcome::Pass(a), Outcome::Pass(b)) if *a == b => r,
                (Outcome::Pass(a), Outcome::Pass(b)) => Ran {
                    outcome: Outcome::Fail(format!(
                        "prints something different with {flags} than with every check on\n\
                         with every check on:\n{}\nwith {flags}:\n{}\n\
                         help: something in it probably depends on a check that this removes (an integer overflow wraps around instead of stopping)",
                        indent(&a),
                        indent(&b)
                    )),
                    time: r.time,
                    stderr: String::new(),
                },
                (Outcome::Pass(_), Outcome::Fail(out)) => Ran {
                    outcome: Outcome::Fail(format!(
                        "passes with every check on, but fails with {flags}:\n{out}"
                    )),
                    time: r.time,
                    stderr: String::new(),
                },
                (Outcome::Pass(_), Outcome::Timeout) => Ran {
                    outcome: Outcome::Fail(format!(
                        "passes with every check on, but was still running with {flags} after {} s",
                        timeout.as_secs()
                    )),
                    time: r.time,
                    stderr: String::new(),
                },
                (Outcome::Fail(out), Outcome::Pass(_)) => Ran {
                    outcome: Outcome::Fail(format!(
                        "{}\nIt passes with {flags} only because that turns off the check that caught this, so the result there is wrong.",
                        out.trim_end()
                    )),
                    time: r.time,
                    stderr: String::new(),
                },
                _ => r,
            },
        };
        if c.file != last_file {
            last_file = c.file;
            println!("{}", shown(&files[c.file]));
        }
        let label = c.name.trim_start_matches("test_").replace('_', " ");
        let ms = r.time.as_secs_f64() * 1000.0;
        match r.outcome {
            Outcome::Pass(_) => {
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
    let mut below_min = false;
    if let Some(cov) = &coverage {
        println!();
        if cov.is_empty() {
            println!("Coverage: no code outside the test files ran");
        } else {
            println!("Coverage");
            let width = cov.keys().map(|k| k.len()).max().unwrap_or(0);
            let (mut all, mut hit) = (0, 0);
            for (file, (lines, ran)) in cov {
                all += lines.len();
                hit += ran.len();
                let pct = percent(ran.len(), lines.len());
                let missed: Vec<usize> = lines.difference(ran).copied().collect();
                let col = if pct >= 100.0 {
                    green
                } else if pct >= 80.0 {
                    ""
                } else {
                    red
                };
                let gaps = ranges(&missed);
                println!(
                    "  {file:<width$}  {col}{pct:>5.1}%{reset}{}",
                    if gaps.is_empty() {
                        String::new()
                    } else {
                        format!("  {dim}not run: {gaps}{reset}")
                    }
                );
            }
            let pct = percent(hit, all);
            println!("  {:<width$}  {pct:>5.1}%", "Total");
            if !programs.is_empty() {
                println!(
                    "  {dim}not counted, programs that no test can import: {}{reset}",
                    programs.join(", ")
                );
            }
            if let Some(min) = min_cov {
                let exact = 100.0 * hit as f64 / all.max(1) as f64;
                if exact + 1e-9 < min {
                    below_min = true;
                    println!("{red}Coverage {pct:.1}% is below the minimum of {min}%{reset}");
                }
            }
        }
        println!();
    }
    if cases.iter().any(|c| compare_file[c.file]) {
        println!(
            "{dim}each test ran twice: with every check on (--strict) and with {flags}{reset}"
        );
    }
    if no_compare && (flagged || skipped_attrs) && !cases.is_empty() {
        risk_box(&flags, red, reset);
    }
    if cases.is_empty() {
        // A filter with a typing mistake isn't a success: in a script nobody would see it.
        println!("no tests matched");
        if filter.is_some() {
            std::process::exit(1);
        }
    } else if failed == 0 {
        println!("{green}{passed} passed{reset} {dim}({total:.0} ms){reset}");
        if record || known.is_some() {
            say_new(
                &acts,
                known.unwrap_or_default(),
                record,
                root.as_ref().expect("checked"),
            );
        }
        if below_min {
            std::process::exit(1);
        }
    } else {
        println!("{passed} passed, {red}{failed} failed{reset} {dim}({total:.0} ms){reset}");
        std::process::exit(1);
    }
}

/// The `--no-compare` warning, shown before and after the tests so it
/// can't scroll out of sight.
fn risk_box(flags: &str, red: &str, reset: &str) {
    let lines = [
        "WARNING: --no-compare: these results can be wrong".to_string(),
        String::new(),
        format!("The tests run only with {flags},"),
        "not with every check on.".to_string(),
        "That turns off safety checks, so a test can pass".to_string(),
        "even though the code is wrong (an integer overflow wraps".to_string(),
        "around to a wrong number instead of stopping the program).".to_string(),
        "Nothing here will catch that.".to_string(),
        String::new(),
        "Run the tests without --no-compare before you release.".to_string(),
    ];
    let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    println!("{red}┌{}┐", "─".repeat(w + 2));
    for l in &lines {
        println!("│ {l:<w$} │");
    }
    println!("└{}┘{reset}", "─".repeat(w + 2));
}

/// Output shown under a message, indented, or `(nothing)`.
fn indent(b: &[u8]) -> String {
    let t = String::from_utf8_lossy(b);
    if t.trim().is_empty() {
        return "  (nothing)".into();
    }
    t.trim_end()
        .lines()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a file that no test imports holds.
enum Left {
    /// The lines of its statements.
    Lines(BTreeSet<usize>),
    /// A `main`: nothing can import it.
    Program,
}

/// The project's files for coverage, without tests, benchmarks, and the folders of programs
/// that show or measure the code (docs/testing.md, Coverage).
fn own_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if crate::is_folder(&e) {
            let beside = matches!(
                name.as_str(),
                "tests" | "examples" | "bench" | "tools" | "interop"
            );
            // With a binx.json of its own, it's another project.
            let other = e.path().join("binx.json").exists();
            if crate::is_yours(&name) && !beside && !other {
                out.extend(own_files(&e.path()));
            }
        } else if name.ends_with(".bx")
            && !name.ends_with("_test.bx")
            && !name.ends_with("_bench.bx")
        {
            out.push(e.path());
        }
    }
    out.sort();
    out
}

fn never_imported(file: &Path) -> Left {
    let src = fs::read_to_string(file).unwrap_or_default();
    let parsed = lexer::lex(&src, 0).and_then(|toks| parser::parse(toks, 0, "", false));
    let mut lines = BTreeSet::new();
    // One that can't be read has no lines to show; `binx check` says why.
    let Ok((mut module, _)) = parsed else {
        return Left::Lines(lines);
    };
    if module.funcs.iter().any(|f| f.name == "main") {
        return Left::Program;
    }
    for f in &mut module.funcs {
        crate::ast::each_block_mut(&mut f.body, true, &mut |b| {
            for s in b.iter().filter(|s| s.span.start != s.span.end) {
                lines.insert(src[..s.span.start].matches('\n').count() + 1);
            }
        });
    }
    Left::Lines(lines)
}

/// Counted for coverage: your own code, not the tests, the standard library
/// or packages downloaded into the cache (anything outside this folder).
fn counts(path: &str) -> bool {
    if path.starts_with("<std>") || path.ends_with("_test.bx") {
        return false;
    }
    let p = Path::new(path);
    if p.is_relative() {
        return true;
    }
    std::env::current_dir().is_ok_and(|d| p.starts_with(d))
}

/// How much of `all` ran, as it's shown: 100.0 only when every line did.
fn percent(hit: usize, all: usize) -> f64 {
    let pct = 100.0 * hit as f64 / all.max(1) as f64;
    if hit < all {
        pct.min(99.9)
    } else {
        pct
    }
}

/// `3, 7..9, 12`: line numbers as ranges.
fn ranges(lines: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j + 1 < lines.len() && lines[j + 1] == lines[j] + 1 {
            j += 1;
        }
        out.push(if i == j {
            lines[i].to_string()
        } else {
            format!("{}..{}", lines[i], lines[j])
        });
        i = j + 1;
    }
    out.join(", ")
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
        if crate::is_folder(&e) {
            if crate::is_yours(&name) {
                find_tests(&p, out);
            }
        } else if name.ends_with("_test.bx") {
            out.push(p);
        }
    }
}

/// The test functions of `file`, in source order. Exits with a diagnostic if
/// one takes arguments or returns something, or if the file has its own main.
/// For a test marked `# test-panic: text`: a panic with `text` is a pass,
/// finishing (or another failure) is a failure that says what was expected.
fn expect_panic(r: Ran, want: &Option<String>) -> Ran {
    let Some(m) = want else { return r };
    let outcome = match r.outcome {
        Outcome::Fail(_) if stopped_with(&r.stderr, m) => Outcome::Pass(Vec::new()),
        Outcome::Fail(out) => Outcome::Fail(format!(
            "{}\nThe test is marked `// test-panic: {m}`, but it stopped with another message.",
            out.trim_end()
        )),
        Outcome::Pass(_) => Outcome::Fail(format!(
            "the test is marked `// test-panic: {m}`, but it finished without a panic"
        )),
        Outcome::Timeout => Outcome::Timeout,
    };
    Ran {
        outcome,
        time: r.time,
        stderr: r.stderr,
    }
}

/// Whether the message of a panic has `want` in it: not what was printed before.
fn stopped_with(stderr: &str, want: &str) -> bool {
    let mut message: Option<String> = None;
    for line in stderr.lines() {
        if line.starts_with("panic: ") {
            if message.is_some_and(|m| m.contains(want)) {
                return true;
            }
            message = Some(line.to_string());
        } else if line.trim_start().starts_with("--> ") {
            if message.take().is_some_and(|m| m.contains(want)) {
                return true;
            }
        } else if let Some(m) = &mut message {
            m.push('\n');
            m.push_str(line);
        }
    }
    message.is_some_and(|m| m.contains(want))
}

/// The tests of a file, with the panic each one expects (`# test-panic:
/// text` on the line above the `fn`), if any, and whether it can fail
/// (`-> !`: a failure it returns fails the test).
pub(crate) fn test_names(file: &Path) -> Vec<(String, Option<String>, bool)> {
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
        let can_fail = matches!(f.ret, Some(crate::ast::TypeExpr::Res(None, _)));
        if !f.params.is_empty() || (f.ret.is_some() && !can_fail) {
            report(
                &sm,
                diag::Diag::new(
                    format!("test `{}` must take nothing and return nothing (or `!`)", f.name),
                    f.name_span,
                )
                .help(format!(
                    "fn {}() {{ ... }}, or `-> !` when it can fail; rename it if it's a helper, not a test",
                    f.name
                )),
            );
        }
        // The comment line just above the `fn` line.
        let start = f.name_span.start - base;
        let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
        let above = src[..line_start.saturating_sub(1)]
            .rsplit('\n')
            .next()
            .unwrap_or("");
        let above = above.trim();
        let panics = above
            .strip_prefix("// test-panic:")
            .or_else(|| above.strip_prefix("# test-panic:"))
            .map(|m| m.trim().to_string())
            .filter(|_| line_start > 0);
        names.push((f.name.clone(), panics, can_fail));
    }
    names
}

/// The file's source with a `fn main()` at its end (so line numbers in
/// messages stay the same) that runs the test chosen by BINX_TEST.
pub(crate) fn with_main(src: &str, names: &[(String, Option<String>, bool)]) -> String {
    let mut s = src.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("\nimport testing\n\nfn main() {\n  match testing.selected() {\n");
    for (i, (n, _, can_fail)) in names.iter().enumerate() {
        if *can_fail {
            // A failure it returns fails the test, with its message.
            s.push_str(&format!(
                "    {i} -> {n}() catch e {{ testing.failed(e) }}\n"
            ));
        } else {
            s.push_str(&format!("    {i} -> {n}()\n"));
        }
    }
    s.push_str("    _ -> testing.no_test()\n  }\n}\n");
    s
}

/// The faults `--faults` accepts (the runtime checks them too, in simnet.c):
/// delay, split, reset, refuse, stall, crash, partition, skew, disk, lose, twice or all, each
/// with an optional
/// `:percent`.
fn check_faults(list: &str) {
    const NAMES: [&str; 12] = [
        "delay",
        "split",
        "reset",
        "refuse",
        "stall",
        "crash",
        "partition",
        "skew",
        "disk",
        "lose",
        "twice",
        "all",
    ];
    if list == "none" {
        return;
    }
    for part in list.split(',') {
        let (name, pct) = match part.split_once(':') {
            Some((n, p)) => (n, Some(p)),
            None => (part, None),
        };
        if !NAMES.contains(&name) {
            crate::mistyped(format!(
                "--faults: unknown fault \"{name}\": the faults are delay, split, reset, refuse, stall, crash, partition, skew, disk, lose and twice (or all)"
            ));
        }
        if let Some(p) = pct {
            if !matches!(p.parse::<u32>(), Ok(0..=100)) {
                crate::mistyped(format!(
                    "--faults {part}: a fault's percentage is a whole number from 0 to 100, like reset:10"
                ));
            }
        }
    }
}

/// `--seed`/`--seeds`: runs the test with each seed until one fails, and
/// says which, so it can be replayed. All passing gives the first seed's run.
fn run_seeded(
    exe: &Path,
    index: usize,
    limits: (Duration, &Budget),
    cov_file: Option<&Path>,
    seeds: Option<(u64, u64)>,
) -> Ran {
    let Some((first, count)) = seeds else {
        return run_one(exe, index, limits, cov_file, None);
    };
    let mut kept = None;
    for seed in first..first.saturating_add(count) {
        let ran = run_one(exe, index, limits, cov_file, Some(seed));
        let replay = |what: &str| {
            let more = sim_flags();
            format!("{what} with --seed {seed}{more}: replay it exactly with `binx test --seed {seed}{more}`")
        };
        match ran.outcome {
            Outcome::Pass(_) => {
                if kept.is_none() {
                    kept = Some(ran);
                }
            }
            Outcome::Fail(out) if count > 1 => {
                return Ran {
                    outcome: Outcome::Fail(format!("{out}\n{}", replay("failed"))),
                    time: ran.time,
                    stderr: ran.stderr,
                }
            }
            Outcome::Timeout if count > 1 => {
                return Ran {
                    outcome: Outcome::Fail(replay("ran out of time")),
                    time: ran.time,
                    stderr: ran.stderr,
                }
            }
            _ => return ran,
        }
    }
    kept.expect("at least one seed")
}

/// Where the tests write what they do (BINX_RECORD), when it's asked for.
static RECORD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// What the tests did that binx.behaviour doesn't list: said, and with
/// `--record` added to it.
fn say_new(acts: &[behaviour::Act], mut known: behaviour::Behaviour, record: bool, root: &Path) {
    let new = known.new_in(acts);
    if new.is_empty() && !record {
        return;
    }
    if !new.is_empty() {
        println!("\nnew in what the program does:");
        for a in &new {
            println!("  {}", behaviour::say(a));
        }
    }
    if record {
        known.acts.extend(new);
        known.write(root).unwrap_or_else(|e| fail(e));
        println!(
            "{} is up to date: read it, and add what only happens in production (your real servers)",
            behaviour::FILE
        );
    } else {
        println!(
            "if that's right, add it to {} with `binx test --record`",
            behaviour::FILE
        );
    }
}

/// Of what a test prints, the first bytes and the last that are kept.
const MOST_SAID: usize = 4 << 20;

/// Runs test `index` of a compiled test file, with a time limit.
fn run_one(
    exe: &Path,
    index: usize,
    limits: (Duration, &Budget),
    cov_file: Option<&Path>,
    seed: Option<u64>,
) -> Ran {
    let start = Instant::now();
    let mut cmd = Command::new(exe);
    if let Some(f) = cov_file {
        cmd.env("BINX_COVERAGE", f);
    }
    match RECORD.get() {
        Some(f) => cmd.env("BINX_RECORD", f),
        None => cmd.env_remove("BINX_RECORD"),
    };
    match seed {
        Some(s) => cmd.env("BINX_SEED", s.to_string()),
        None => cmd.env_remove("BINX_SEED"),
    };
    cmd.env_remove("BINX_FAULTS").env_remove("BINX_NET");
    if let (Some(_), Some((faults, net))) = (seed, SIM_NET.get()) {
        if let Some(f) = faults {
            cmd.env("BINX_FAULTS", f);
        }
        if let Some(n) = net {
            cmd.env("BINX_NET", n);
        }
    }
    crate::child::ends_with_binx(&mut cmd, crate::child::End::AtOnce);
    cmd.env("BINX_TEST", index.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, group) = match crate::child::Group::spawn(&mut cmd) {
        Ok(c) => c,
        Err(e) => {
            return Ran {
                outcome: Outcome::Fail(crate::cannot_start(exe, &e)),
                time: start.elapsed(),
                stderr: String::new(),
            }
        }
    };
    // Read the output on other threads, so a chatty test can't fill a pipe and stall.
    let out_pipe = child.stdout.take().expect("piped");
    let err_pipe = child.stderr.take().expect("piped");
    let out_t = thread::spawn(move || crate::child::keep(out_pipe, MOST_SAID));
    let err_t = thread::spawn(move || crate::child::keep(err_pipe, MOST_SAID));
    let (timeout, memory) = limits;
    let mut looked = Instant::now();
    let mut too_much = None;
    let status = loop {
        // Cheap, and still not needed a thousand times a second.
        if looked.elapsed() >= Duration::from_millis(10) {
            looked = Instant::now();
            too_much = memory.too_much(child.id());
        }
        if group.program_ended() {
            group.end(); // and the programs that it left
            break child.wait().ok();
        }
        if too_much.is_some() || start.elapsed() >= timeout {
            group.end();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(1));
    };
    memory.ended(child.id());
    let time = start.elapsed();
    let out = out_t.join().unwrap_or_default();
    let err = err_t.join().unwrap_or_default();
    let outcome = match status {
        None if too_much.is_some() => Outcome::Fail(too_much.unwrap_or_default()),
        None => Outcome::Timeout,
        Some(st) if st.success() => Outcome::Pass(out),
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
    Ran {
        outcome,
        time,
        stderr: String::from_utf8_lossy(&err).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_limit_says_its_unit() {
        let secs = |t: &str| time_limit(t).map(|d| d.as_secs());
        assert_eq!(secs("30"), Ok(30));
        assert_eq!(secs("30s"), Ok(30));
        assert_eq!(secs("2m"), Ok(120));
        assert_eq!(secs("0"), Ok(1));
        assert_eq!(secs("3599"), Ok(3599));
        // Meant as a minute, in milliseconds; and with a unit it's allowed.
        let why = secs("60000").unwrap_err();
        assert!(why.contains("that's 1000 minutes. Write 60s"), "{why}");
        assert_eq!(secs("90m"), Ok(5400));
        for wrong in [
            "",
            "x",
            "s",
            "-1",
            "1.5",
            "2h",
            "30 s",
            "99999999999999999999",
            "999999999999999999m",
        ] {
            assert!(secs(wrong).is_err(), "{wrong}");
        }
    }
}

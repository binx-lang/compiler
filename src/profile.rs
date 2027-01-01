//! `binx profile`: where a program spends its time and allocates memory,
//! like Go's pprof or `cargo flamegraph`.
//!
//! The program is built as `binx run` would (with frame pointers in every
//! function) and run with BINX_PROFILE set, so its runtime samples it
//! (runtime/profile.c). Afterwards the sampled addresses become function
//! names (from the program's symbol table, read with `nm`): a summary is
//! printed, and a flame graph is written as one HTML file and opened in the
//! browser. `--pprof file` also writes the samples in pprof's format, for
//! `go tool pprof`, Pyroscope, Grafana and the other tools that read it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{compile, fail, link, pkg, report, temp_dir, Opts};

/// One sample: what kind, its weight (microseconds of CPU, or bytes), and its frames,
/// innermost first, as names.
struct Sample {
    alloc: bool,
    weight: u64,
    frames: Vec<String>,
}

extern "C" fn ignore(_: i32) {}

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

/// The program's symbols, sorted by address: (address, name, is code).
/// Data symbols are kept to mark where the code ends.
fn symbols(exe: &Path) -> Vec<(u64, String, bool)> {
    let out = Command::new("nm")
        .arg("-n")
        .arg(exe)
        .output()
        .unwrap_or_else(|e| fail(format!("cannot read the program's names with `nm`: {e}")));
    let mut syms = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut it = line.split_whitespace();
        let (Some(addr), Some(kind), Some(name)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let code = matches!(kind, "t" | "T");
        if !code && !matches!(kind, "d" | "D" | "b" | "B" | "s" | "S" | "r" | "R") {
            continue;
        }
        let Ok(a) = u64::from_str_radix(addr, 16) else {
            continue;
        };
        let name = name.strip_prefix('_').unwrap_or(name);
        if is_label(name) {
            continue;
        }
        syms.push((a, name.to_string(), code));
    }
    syms.sort_by_key(|s| s.0);
    syms
}

/// A label inside a function, not a function: the assembler's own
/// (`ltmp0`, `.L5`) and BinX's (`Lendif3`, `Lstk7`), which Linux keeps in
/// the symbol table.
fn is_label(name: &str) -> bool {
    name.starts_with("ltmp")
        || name.starts_with(".L")
        || (name.starts_with('L')
            && name[1..].starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name.ends_with(|c: char| c.is_ascii_digit()))
}

/// What a symbol means to someone reading BinX: `bx_money__split` is
/// `money.split`; the runtime's and the system's own are marked.
fn shown(sym: &str, names: &HashMap<String, String>) -> String {
    // LLVM's version of a function, and the one that only looks at what it's
    // given: the same function, to its reader.
    let own = match sym.strip_prefix("bxl_") {
        Some(rest) => format!("bx_{rest}"),
        None => sym.replace("$look", ""),
    };
    // On Intel, one that uses `multiply_add` is there twice (llvm.rs, two_ways).
    let own = own.trim_end_matches(".fused").trim_end_matches(".steps");
    let sym = own;
    if let Some(n) = names.get(sym) {
        return n.clone();
    }
    // A loop or closure made from a function: `bx_report__parse$loop0`.
    // (A module in a folder has its own: `bx_models$$order__total$loop0`.)
    for (i, _) in sym.rmatch_indices('$') {
        if let Some(n) = names.get(&sym[..i]) {
            return format!("{n} (inner part)");
        }
    }
    if let Some(r) = sym.strip_prefix("bx_") {
        return format!("[runtime] {r}");
    }
    format!("[system] {sym}")
}

fn read_samples(path: &Path, exe: &Path, names: &HashMap<String, String>) -> (Vec<Sample>, u64) {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut lines = text.lines();
    if lines.next() != Some("binx-profile 1") {
        return (Vec::new(), 0);
    }
    let mut anchor = 0u64;
    let mut dropped = 0u64;
    let syms = symbols(exe);
    let anchor_sym = syms
        .iter()
        .find(|(_, n, _)| n == "bx_profile_alloc")
        .map_or(0, |s| s.0);
    let mut cache: HashMap<u64, String> = HashMap::new();
    let mut out = Vec::new();
    for line in lines {
        let mut it = line.split(' ');
        let Some(kind) = it.next() else { continue };
        match kind {
            "anchor" => {
                anchor = it
                    .next()
                    .and_then(|v| u64::from_str_radix(v, 16).ok())
                    .unwrap_or(0)
            }
            "dropped" => {
                dropped = it
                    .next()
                    .and_then(|v| u64::from_str_radix(v, 16).ok())
                    .unwrap_or(0)
            }
            "t" | "a" => {
                let weight = it
                    .next()
                    .and_then(|v| u64::from_str_radix(v, 16).ok())
                    .unwrap_or(0);
                // Where the program was loaded, against where nm says.
                let slide = anchor.wrapping_sub(anchor_sym);
                let mut frames = Vec::new();
                for pc in it.filter_map(|v| u64::from_str_radix(v, 16).ok()) {
                    let name = cache.entry(pc).or_insert_with(|| {
                        let a = pc.wrapping_sub(slide);
                        let i = syms.partition_point(|s| s.0 <= a);
                        // Not in the program's code: a system library
                        // (macOS loads them apart from the program).
                        if i == 0 || !syms[i - 1].2 {
                            "[system] library code".to_string()
                        } else {
                            shown(&syms[i - 1].1, names)
                        }
                    });
                    frames.push(name.clone());
                }
                // The scheduler and the code that starts a process sit under
                // every stack: they say nothing.
                while frames.last().is_some_and(|f| {
                    f.starts_with("[system]")
                        || f == "?"
                        || f.contains("worker_loop")
                        || f.contains("proc_start")
                        || f.contains("proc_entry")
                        || f.contains("[runtime] main")
                }) {
                    frames.pop();
                }
                if !frames.is_empty() {
                    out.push(Sample {
                        alloc: kind == "a",
                        weight,
                        frames,
                    });
                }
            }
            _ => {}
        }
    }
    (out, dropped)
}

// ---------------------------------------------------------------- pprof

/// Protocol Buffers, as much as pprof's profile.proto needs: varints and
/// length-delimited fields.
struct Pb(Vec<u8>);

impl Pb {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn int(&mut self, field: u64, v: u64) {
        self.varint(field << 3);
        self.varint(v);
    }
    fn bytes(&mut self, field: u64, b: &[u8]) {
        self.varint(field << 3 | 2);
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    /// A repeated number field, packed.
    fn packed(&mut self, field: u64, vs: &[u64]) {
        let mut inner = Pb(Vec::new());
        for &v in vs {
            inner.varint(v);
        }
        self.bytes(field, &inner.0);
    }
}

/// The samples as a pprof profile (profile.proto, uncompressed, which every
/// pprof reader accepts): two sample types, CPU time in nanoseconds and
/// bytes allocated, one function and one location per name.
fn pprof(samples: &[Sample], time_nanos: u64) -> Vec<u8> {
    let mut strings: Vec<String> = vec![String::new()];
    let mut index: HashMap<String, u64> = HashMap::new();
    let mut intern = |s: &str, strings: &mut Vec<String>| -> u64 {
        if let Some(&i) = index.get(s) {
            return i;
        }
        let i = strings.len() as u64;
        strings.push(s.to_string());
        index.insert(s.to_string(), i);
        i
    };
    let cpu = intern("cpu", &mut strings);
    let ns = intern("nanoseconds", &mut strings);
    let alloc = intern("alloc_space", &mut strings);
    let by = intern("bytes", &mut strings);

    let mut funcs: HashMap<String, u64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut out = Pb(Vec::new());
    for (t, u) in [(cpu, ns), (alloc, by)] {
        let mut vt = Pb(Vec::new());
        vt.int(1, t);
        vt.int(2, u);
        out.bytes(1, &vt.0);
    }
    for s in samples {
        let mut ids = Vec::new();
        for f in &s.frames {
            let id = *funcs.entry(f.clone()).or_insert_with(|| {
                order.push(f.clone());
                order.len() as u64
            });
            ids.push(id);
        }
        let mut sample = Pb(Vec::new());
        sample.packed(1, &ids);
        let values = if s.alloc {
            [0, s.weight]
        } else {
            [s.weight * 1000, 0]
        };
        sample.packed(2, &values);
        out.bytes(2, &sample.0);
    }
    for (i, name) in order.iter().enumerate() {
        let id = i as u64 + 1;
        let mut line = Pb(Vec::new());
        line.int(1, id);
        let mut loc = Pb(Vec::new());
        loc.int(1, id);
        loc.bytes(4, &line.0);
        out.bytes(4, &loc.0);
        let n = intern(name, &mut strings);
        let mut func = Pb(Vec::new());
        func.int(1, id);
        func.int(2, n);
        func.int(3, n);
        out.bytes(5, &func.0);
    }
    for st in &strings {
        out.bytes(6, st.as_bytes());
    }
    out.int(9, time_nanos);
    let mut period = Pb(Vec::new());
    period.int(1, cpu);
    period.int(2, ns);
    out.bytes(11, &period.0);
    out.int(12, 1_000_000); // a sample per millisecond of CPU time
    out.int(14, cpu); // tools open on CPU time, not memory
    out.0
}

fn bytes(n: u64) -> String {
    let n = n as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else if n < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

fn is_yours(f: &str) -> bool {
    !f.starts_with('[') && f != "?"
}

/// A loop that LLVM doesn't compile (src/outline.rs), in a function of yours.
pub struct SlowLoop {
    /// The function's symbol, as in `names`.
    pub sym: String,
    /// The file, and the loop's line.
    pub place: (String, usize),
    /// The line of the code that LLVM can't take, and the code.
    pub why: usize,
    pub code: String,
}

/// Code on one line, short enough for the summary.
pub fn one_line(code: &str) -> String {
    let words = code.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= 50 {
        return words;
    }
    words.chars().take(47).collect::<String>() + "..."
}

/// Under this share of the time, a loop isn't worth the reader's attention.
const WORTH_SAYING: f64 = 0.05;

/// The loops worth making simpler: the ones that LLVM can't take, in the
/// functions of yours where the time goes.
fn slow_loops(samples: &[Sample], loops: &[SlowLoop], names: &HashMap<String, String>) -> String {
    let mut own: HashMap<&str, u64> = HashMap::new();
    let mut total = 0;
    for t in samples.iter().filter(|x| !x.alloc) {
        *own.entry(t.frames[0].as_str()).or_default() += t.weight;
        total += t.weight;
    }
    let mut rows: Vec<(u64, &str, &SlowLoop)> = loops
        .iter()
        .filter_map(|l| {
            let name = names.get(&l.sym)?.as_str();
            let time = own.get(name).copied()?;
            (time as f64 >= total as f64 * WORTH_SAYING).then_some((time, name, l))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.place.cmp(&b.2.place)));
    // A function made for several types has the same loop in each copy.
    rows.dedup_by(|a, b| a.2.place == b.2.place);
    if rows.is_empty() {
        return String::new();
    }
    let mut s =
        String::from("Loops that could be faster, and what keeps them from the fastest code:\n");
    for (_, name, l) in rows.iter().take(5) {
        let _ = writeln!(
            s,
            "  {name}, {}:{}: `{}`{}",
            l.place.0,
            l.place.1,
            l.code,
            if l.why == l.place.1 {
                String::new()
            } else {
                format!(" on line {}", l.why)
            }
        );
    }
    s.push_str(
        "  The fastest loops use only numbers, lists of numbers and the bytes of a text\n  (docs/speed.md, \"Loops that only calculate\").\n",
    );
    s
}

/// The printed summary.
fn summary(samples: &[Sample]) -> String {
    let mut s = String::new();
    let ticks: Vec<&Sample> = samples.iter().filter(|x| !x.alloc).collect();
    let total = ticks.iter().map(|t| t.weight).sum::<u64>().max(1) as f64;
    if ticks.is_empty() {
        s.push_str(
            "No time samples: the program used too little CPU to measure (under a few ms).\n",
        );
    } else {
        let _ = writeln!(
            s,
            "Time: {} samples, about {:.2} s of CPU",
            ticks.len(),
            total / 1e6
        );
        let mut own: HashMap<&str, u64> = HashMap::new();
        let mut with: HashMap<&str, u64> = HashMap::new();
        for t in &ticks {
            *own.entry(t.frames[0].as_str()).or_default() += t.weight;
            let mut seen: Vec<&str> = Vec::new();
            for f in &t.frames {
                if !seen.contains(&f.as_str()) {
                    seen.push(f);
                    *with.entry(f.as_str()).or_default() += t.weight;
                }
            }
        }
        let mut rows: Vec<(&str, u64)> = own.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        s.push_str("     own   with calls   function\n");
        for (name, n) in rows.iter().take(12) {
            let w = with.get(name).copied().unwrap_or(*n);
            let _ = writeln!(
                s,
                "  {:>5.1}%   {:>8.1}%   {name}",
                *n as f64 * 100.0 / total,
                w as f64 * 100.0 / total
            );
        }
        // Your functions with the most time including what they call.
        let mut yours: Vec<(&str, u64)> = with
            .into_iter()
            .filter(|(f, _)| is_yours(f) && *f != "main")
            .collect();
        yours.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        if !yours.is_empty() {
            s.push_str("Your functions, with what they call:\n");
            for (name, n) in yours.iter().take(5) {
                let _ = writeln!(s, "  {:>5.1}%   {name}", *n as f64 * 100.0 / total);
            }
        }
    }
    let allocs: Vec<&Sample> = samples.iter().filter(|x| x.alloc).collect();
    if !allocs.is_empty() {
        let all: u64 = allocs.iter().map(|a| a.weight).sum();
        let _ = writeln!(
            s,
            "Memory allocated: about {} (where: the first of your functions in the call)",
            bytes(all)
        );
        let mut by: HashMap<&str, u64> = HashMap::new();
        for a in &allocs {
            let place = a
                .frames
                .iter()
                .find(|f| is_yours(f))
                .map_or("[runtime]", |f| f.as_str());
            *by.entry(place).or_default() += a.weight;
        }
        let mut rows: Vec<(&str, u64)> = by.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for (name, n) in rows.iter().take(8) {
            let _ = writeln!(
                s,
                "  {:>9}  {:>5.1}%   {name}",
                bytes(*n),
                *n as f64 * 100.0 / all.max(1) as f64
            );
        }
    }
    s
}

/// A tree of calls, outermost first, as JSON: `["name", value, [children]]`.
fn tree_json(samples: &[Sample], alloc: bool) -> String {
    #[derive(Default)]
    struct Node {
        value: u64,
        kids: Vec<(String, Node)>,
    }
    let mut root = Node::default();
    for x in samples.iter().filter(|x| x.alloc == alloc) {
        let mut at = &mut root;
        at.value += x.weight;
        for f in x.frames.iter().rev() {
            let i = match at.kids.iter().position(|(n, _)| n == f) {
                Some(i) => i,
                None => {
                    at.kids.push((f.clone(), Node::default()));
                    at.kids.len() - 1
                }
            };
            at = &mut at.kids[i].1;
            at.value += x.weight;
        }
    }
    fn write(out: &mut String, name: &str, n: &Node) {
        out.push_str("[\"");
        for c in name.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '<' => out.push_str("\\u003c"),
                c => out.push(c),
            }
        }
        let _ = write!(out, "\",{},[", n.value);
        let mut kids: Vec<&(String, Node)> = n.kids.iter().collect();
        kids.sort_by(|a, b| a.0.cmp(&b.0));
        for (i, (k, c)) in kids.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write(out, k, c);
        }
        out.push_str("]]");
    }
    let mut out = String::new();
    write(&mut out, "all", &root);
    out
}

const PAGE: &str = include_str!("profile.html");

fn page(title: &str, samples: &[Sample], summary: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    PAGE.replace("__TITLE__", &esc(title))
        .replace("__SUMMARY__", &esc(summary))
        .replace("__CPU__", &tree_json(samples, false))
        .replace("__MEM__", &tree_json(samples, true))
}

pub fn profile_cmd(args: &[String]) {
    let mut opts = Opts {
        top_default: true,
        profiling: true,
        ..Opts::default()
    };
    let mut no_open = false;
    let mut pprof_out: Option<PathBuf> = None;
    let mut rest = args;
    while let Some(a) = rest.first() {
        if a == "--no-open" {
            no_open = true;
        } else if a == "--pprof" {
            let Some(path) = rest.get(1) else {
                crate::mistyped("--pprof needs a file to write, like --pprof cpu.pb")
            };
            pprof_out = Some(PathBuf::from(path));
            rest = &rest[1..];
        } else if let Some(path) = a.strip_prefix("--pprof=") {
            pprof_out = Some(PathBuf::from(path));
        } else if !opts.take(a) {
            if a.starts_with('-') {
                crate::mistyped(format!("`binx profile` has no option `{a}`"));
            }
            break;
        }
        rest = &rest[1..];
    }
    let file = PathBuf::from(rest.first().unwrap_or_else(|| {
        crate::mistyped("usage: binx profile [--no-open] [--pprof file] [options] <file.bx> [program arguments...]")
    }));
    let prog_args = &rest[1..];
    let prog = compile(&file, opts);
    let dir = temp_dir();
    let exe = dir.join(file.file_stem().unwrap_or_default());
    link(&prog, &exe);
    let samples_path = dir.join("samples.txt");
    eprintln!(
        "binx: profiling {} (Ctrl-C ends a server and shows the profile)",
        file.display()
    );
    // Ctrl-C goes to the program; binx waits for it and then reports.
    for sig in [2, 15] {
        // SAFETY: the handler does nothing.
        unsafe {
            signal(sig, ignore);
        }
    }
    let mut cmd = Command::new(&exe);
    crate::child::ends_with_binx(&mut cmd, crate::child::End::Asked);
    let status = cmd
        .args(prog_args)
        .env("BINX_PROFILE", &samples_path)
        .status()
        .unwrap_or_else(|e| fail(format!("cannot run program: {e}")));
    let names = prog.names.iter().cloned().collect();
    let (samples, dropped) = read_samples(&samples_path, &exe, &names);
    let _ = fs::remove_dir_all(&dir);
    if samples.is_empty() {
        eprintln!("binx: no samples: the program ended before using measurable CPU time, or was stopped without a chance to write them");
        std::process::exit(status.code().unwrap_or(1));
    }
    let text = summary(&samples) + &slow_loops(&samples, &prog.slow_loops, &names);
    eprintln!();
    eprint!("{text}");
    if dropped > 0 {
        eprintln!(
            "({dropped} samples were left out: the program ran long enough to fill the buffer)"
        );
    }
    let stem = file
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    if let Some(path) = &pprof_out {
        match fs::write(path, pprof(&samples, now.as_nanos() as u64)) {
            Ok(()) => eprintln!(
                "pprof: {} (go tool pprof -http=: {})",
                path.display(),
                path.display()
            ),
            Err(e) => eprintln!("binx: cannot write {}: {e}", path.display()),
        }
    }
    let out_dir = pkg::home().join("profiles");
    let _ = fs::create_dir_all(&out_dir);
    let html = out_dir.join(format!("{stem}-{secs}.html"));
    match fs::write(
        &html,
        page(&format!("binx profile: {stem}"), &samples, &text),
    ) {
        Ok(()) => {
            let opened = !no_open
                && report::cannot_open_browser().is_none()
                && report::open(&html.display().to_string());
            eprintln!(
                "Flame graph: {}{}",
                html.display(),
                if opened {
                    " (opened in your browser)"
                } else {
                    ""
                }
            );
        }
        Err(e) => eprintln!(
            "binx: cannot write the flame graph to {}: {e}",
            html.display()
        ),
    }
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_like_binx() {
        let names: HashMap<String, String> = [
            ("bx_money__split".to_string(), "money.split".to_string()),
            ("bx_fib".to_string(), "fib".to_string()),
        ]
        .into();
        assert_eq!(shown("bx_money__split", &names), "money.split");
        assert_eq!(shown("bx_fib$loop0", &names), "fib (inner part)");
        assert_eq!(shown("bx_str_concat", &names), "[runtime] str_concat");
        // The other versions of a function are the function.
        assert_eq!(shown("bxl_fib", &names), "fib");
        assert_eq!(shown("bxl_fib.fused", &names), "fib");
        assert_eq!(shown("bxl_fib.steps", &names), "fib");
        assert_eq!(shown("bx_fib$look", &names), "fib");
        assert_eq!(shown("bx_fib$look$loop0", &names), "fib (inner part)");
        assert_eq!(shown("bxl_fib$loop0", &names), "fib (inner part)");
        assert_eq!(shown("memcpy", &names), "[system] memcpy");
        assert!(is_label("Lendif3") && is_label("Lstk7") && is_label("ltmp0") && is_label(".L12"));
        assert!(!is_label("bx_fib") && !is_label("Lock") && !is_label("main"));
    }

    #[test]
    fn loops_that_could_be_faster() {
        let names: HashMap<String, String> = [
            ("bx_total".to_string(), "total".to_string()),
            ("bx_rare".to_string(), "rare".to_string()),
        ]
        .into();
        let s = |name: &str, weight| Sample {
            alloc: false,
            weight,
            frames: vec![name.to_string(), "main".to_string()],
        };
        let l = |sym: &str, line, why| SlowLoop {
            sym: sym.to_string(),
            place: ("a.bx".to_string(), line),
            why,
            code: "lines[i].cents".to_string(),
        };
        let samples = [s("total", 9900), s("rare", 100)];
        // The same loop in two copies of a function is one; `rare` takes 1%.
        let loops = [
            l("bx_total", 8, 9),
            l("bx_total", 8, 9),
            l("bx_rare", 20, 20),
        ];
        let text = slow_loops(&samples, &loops, &names);
        assert!(
            text.contains("  total, a.bx:8: `lines[i].cents` on line 9\n"),
            "{text}"
        );
        assert!(!text.contains("rare"), "{text}");
        assert_eq!(text.matches("a.bx").count(), 1, "{text}");
        assert_eq!(slow_loops(&samples, &loops[2..], &names), "");
        // A loop on one line doesn't say its line twice.
        let one = slow_loops(&samples, &[l("bx_total", 8, 8)], &names);
        assert!(one.contains("`lines[i].cents`\n"), "{one}");
        assert_eq!(one_line("a  +\n    b"), "a + b");
        assert_eq!(one_line(&"x".repeat(60)).len(), 50);
    }

    #[test]
    fn summary_counts_own_and_total_time() {
        let s = |frames: &[&str]| Sample {
            alloc: false,
            weight: 1000,
            frames: frames.iter().map(|f| f.to_string()).collect(),
        };
        let samples = vec![
            s(&["fib", "fib", "main"]),
            s(&["fib", "main"]),
            s(&["[runtime] str_concat", "report", "main"]),
            s(&["report", "main"]),
            Sample {
                alloc: true,
                weight: 2048,
                frames: vec!["[runtime] alloc".into(), "report".into(), "main".into()],
            },
        ];
        let text = summary(&samples);
        assert!(text.contains("4 samples"), "{text}");
        assert!(text.contains(" 50.0%       50.0%   fib"), "{text}");
        assert!(text.contains("2.0 KB  100.0%   report"), "{text}");
        let json = tree_json(&samples, false);
        assert!(
            json.starts_with("[\"all\",4000,[[\"main\",4000,["),
            "{json}"
        );
    }
}

//! `binx`: the BinX compiler.
//!
//!   binx build <file.bx> [-o <output>] [--emit-asm] [--unchecked] [--no-preempt] [--like-c] [--strict]
//!   binx run   [--unchecked] [--no-preempt] [--like-c] [--strict] <file.bx> [args...]
//!   binx check <file.bx>
//!   binx init | add | remove | update          packages (src/pkg.rs)
//!   binx packages | vendor                     the shared store, and vendoring

// `signal` takes a function, or one of two numbers (child.rs).
#![allow(clashing_extern_declarations)]

mod ast;
mod audit;
mod behaviour;
mod bench;
mod calc;
mod casetable;
mod check;
mod child;
mod closures;
mod codegen;
mod consts;
mod critical;
mod dbcheck;
mod decimal;
mod defaults;
mod diag;
mod edition;
mod enums;
mod explain;
mod exports;
mod failures;
mod fmt;
mod frontend;
mod generics;
mod guard;
mod held;
mod ide;
mod imports;
mod interfaces;
mod interp;
mod interp_http;
mod interp_table;
mod jsonv;
mod kits;
mod known;
mod lexer;
mod lists;
mod llvm;
mod lsp;
mod marks;
mod mcp;
mod memory;
mod moves;
mod native;
mod new;
mod nulls;
mod official;
mod outline;
mod owntext;
mod parser;
mod peephole;
mod permissions;
mod pkg;
mod profile;
mod protoc;
mod query;
mod quotes;
mod reach;
mod records;
mod regprio;
mod repl;
mod report;
mod routes;
mod rows;
mod sanitizers;
mod sbom;
mod schema;
mod settings;
mod sha256;
mod signing;
mod skills;
mod sql;
mod stdlib;
mod tables;
mod tags;
mod takes;
mod target;
mod task;
mod testrun;
mod textdiff;
mod top;
mod trust;
mod units;
mod update;
mod upgrade;
mod waiting;
mod watch;
mod x86;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::{env, fs};

/// The runtime, built into the compiler and linked into every program.
/// TLS: mbedTLS, Monocypher, P-256 and SHA-256 for Intel (runtime/mbedtls,
/// runtime/monocypher, runtime/p256 and runtime/sha2, listed by build.rs) and
/// BinX's glue, compiled the first time a program uses TLS (see `tls_objects`).
const MBEDTLS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/mbedtls_files.rs"));
const TLS_GLUE: &[(&str, &str)] = &[
    ("tls.c", include_str!("../runtime/tls.c")),
    ("crypto.c", include_str!("../runtime/crypto.c")),
    ("blowfish_pi.h", include_str!("../runtime/blowfish_pi.h")),
    ("tls_config.h", include_str!("../runtime/tls_config.h")),
    ("tls_hybrid.c", include_str!("../runtime/tls_hybrid.c")),
    ("quantum.c", include_str!("../runtime/quantum.c")),
    ("cert_names.c", include_str!("../runtime/cert_names.c")),
    ("cert_names.h", include_str!("../runtime/cert_names.h")),
    ("ja4.c", include_str!("../runtime/ja4.c")),
    ("ja4.h", include_str!("../runtime/ja4.h")),
    ("mldsa_config.h", include_str!("../runtime/mldsa_config.h")),
    ("mlkem_config.h", include_str!("../runtime/mlkem_config.h")),
    ("bx.h", include_str!("../runtime/bx.h")),
];

/// SQLite (runtime/sqlite, public domain) and BinX's glue, compiled the
/// first time a program imports `sqlite` (see `sqlite_objects`).
const SQLITE: &[(&str, &str)] = &[
    (
        "sqlite/sqlite3.c",
        include_str!("../runtime/sqlite/sqlite3.c"),
    ),
    (
        "sqlite/sqlite3.h",
        include_str!("../runtime/sqlite/sqlite3.h"),
    ),
    ("sqlite.c", include_str!("../runtime/sqlite.c")),
    ("bx.h", include_str!("../runtime/bx.h")),
];

const RUNTIME: &[(&str, &str)] = &[
    ("bx.h", include_str!("../runtime/bx.h")),
    ("binx.h", include_str!("../runtime/binx.h")),
    ("native_glue.h", include_str!("../runtime/native_glue.h")),
    ("native.c", include_str!("../runtime/native.c")),
    ("runtime.c", include_str!("../runtime/runtime.c")),
    ("sched.c", include_str!("../runtime/sched.c")),
    ("json.c", include_str!("../runtime/json.c")),
    ("date.c", include_str!("../runtime/date.c")),
    ("dump.c", include_str!("../runtime/dump.c")),
    ("http.c", include_str!("../runtime/http.c")),
    ("url.c", include_str!("../runtime/url.c")),
    ("find.c", include_str!("../runtime/find.c")),
    ("float.c", include_str!("../runtime/float.c")),
    ("decimal.c", include_str!("../runtime/decimal.c")),
    ("map.c", include_str!("../runtime/map.c")),
    ("table.c", include_str!("../runtime/table.c")),
    ("list.c", include_str!("../runtime/list.c")),
    ("fs.c", include_str!("../runtime/fs.c")),
    ("deflate.c", include_str!("../runtime/deflate.c")),
    ("dns.c", include_str!("../runtime/dns.c")),
    ("udp.c", include_str!("../runtime/udp.c")),
    ("unix.c", include_str!("../runtime/unix.c")),
    ("descriptor.c", include_str!("../runtime/descriptor.c")),
    ("signal.c", include_str!("../runtime/signal.c")),
    ("simnet.c", include_str!("../runtime/simnet.c")),
    ("sandbox.c", include_str!("../runtime/sandbox.c")),
    ("hosts.c", include_str!("../runtime/hosts.c")),
    ("traps.c", include_str!("../runtime/traps.c")),
    ("doors.c", include_str!("../runtime/doors.c")),
    ("idle.c", include_str!("../runtime/idle.c")),
    ("acts.c", include_str!("../runtime/acts.c")),
    ("temp.c", include_str!("../runtime/temp.c")),
    ("websocket.c", include_str!("../runtime/websocket.c")),
    ("profile.c", include_str!("../runtime/profile.c")),
    ("command.c", include_str!("../runtime/command.c")),
    ("io.c", include_str!("../runtime/io.c")),
];

/// The runtime's files for this build's target.
fn runtime_files() -> Vec<(&'static str, &'static str)> {
    let mut v = RUNTIME.to_vec();
    v.push(switch());
    v
}

/// Switching between processes: assembly, one file per processor.
fn switch() -> (&'static str, &'static str) {
    if target::x86_64() {
        (
            "switch_x86_64.s",
            include_str!("../runtime/switch_x86_64.s"),
        )
    } else {
        ("switch.s", include_str!("../runtime/switch.s"))
    }
}
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Every command, as `binx --help` shows them.
fn help_text() -> String {
    format!(
        "BinX {VERSION}

usage:
  binx build <file.bx> [-o <output>] [--emit-asm] [options]   compile to a native executable
  binx build --target linux-x86_64 <file.bx>                  build for another system (linux-arm64,
                                                              linux-x86_64; asks before downloading
                                                              what that needs, once)
  binx run   [options] <file.bx> [args...]                    compile and run
  binx new [none|web|cli|lib] <name>                          a new project (asks which kind if left out)
  binx run --watch [options] <file.bx> [args...]             rebuild and restart on every change
  binx check <file.bx>                                        type-check only
  binx check --fix [--yes] <file.bx>                          show how to remove unused
                                                              code, and apply it if you agree
  binx check --failures [--strict] [--since <rev>] <file.bx>  what each function can fail with,
                                                              what is handled, what stops the program
  binx check --critical <file.bx>                             what a program that can't fail would
                                                              have to change, and to what
  binx upgrade [file.bx]                                      what moving to the newest edition
                                                              changes in your project, and why
  binx upgrade --fix [--yes] [file.bx]                        make those changes (shown first)
  binx self-update [--check]                                  install the newest binx (--check:
                                                              only say whether there's one)
  binx profile [--no-open] [options] <file.bx> [args...]      where the time and memory go, as a
                                                              flame graph in the browser
  binx repl                                                   type BinX and see the results at once
  binx explain <error message>                                an error explained: a program that
                                                              causes it, what binx prints, the fix
  binx report [--info] [program]                              open a bug report on GitHub with your
                                                              binx, system and project filled in
                                                              (--info: print it instead; a program:
                                                              also how that program was built)
  binx lsp                                                    the language server, for editors
                                                              (errors as you type, hover, go to
                                                              definition, completion, formatting)
  binx tags [<name>...] [--json] [--all] [--in <folder>]      list the code marked #[Tag(...)]
  binx top [<pid>] [--process ID] [--once] [--all] [--json]  watch a running program's processes
                                                              from inside, like htop
  binx guard [--within <seconds>] [--tell <program>] [--restart] <program> [args...]
                                                              watch a built program from outside, and
                                                              say when it freezes, crashes or gets stuck
  binx mcp                                                    the MCP server, for AI assistants:
                                                              check, run, format and test code
  binx skills install [--project | --dir <folder>]            install the BinX skills for AI
                                                              assistants (default ~/.claude/skills)
  binx fmt [--check] [files or folders...]                    format .bx files (--check: only
                                                              show the changes, exit 1 if any)
  binx test [files or folders...] [--filter text] [options]  run the tests: every `fn test_...()`
                                                              in every *_test.bx file (default:
                                                              this folder and below)
      --coverage / --min <percent>                            show which lines of your code the
                                                              tests ran / fail below a minimum
      --record                                                write what the program does outside
                                                              itself in binx.behaviour
  binx bench [files or folders...] [--filter text] [options] time every `fn bench_...()` in
                                                              *_test.bx and *_bench.bx files, and
                                                              compare with the last run

packages (binx.json and binx.lock, in your project's folder):
  binx init [name]                                            start a project: create binx.json
  binx add [--exact] <repository>[@version] [--as name]       add a package, e.g.
                                                              binx add github.com/acme/money
  binx install                                                get what binx.json lists: after changing
                                                              it by hand, or on a new computer
  binx allow [name...]                                        let packages use what they need (the
                                                              network, files...), in binx.json
  binx remove <name>                                          remove a package
  binx update [name]                                          newest versions with the same
                                                              major version
  binx outdated                                               packages that have newer versions
  binx audit                                                  packages with known security problems
  binx sbom [-o file]                                         everything inside the program, for
                                                              supply-chain tools (CycloneDX)
  binx sign <version> [--key file]                            tag a package release, signed
                                                              with your SSH key
  binx verify                                                 who signed each package
  binx deps                                                   the project's packages, as a tree
  binx why <name>                                             why a package is in the project
  binx task [name] [args...]                                  run one of the project's tasks
                                                              (binx.json \"tasks\"); without a
                                                              name, list them
  binx toolchain list                                         the targets, and which are ready
  binx toolchain add <target>                                 download what building for <target>
                                                              needs (for CI and offline computers)
  binx toolchain remove <target> | --all                      delete downloaded kits
  binx vendor                                                 copy the project's packages into
                                                              vendor/, to build without downloading
  binx packages                                               list the downloaded packages, shared
                                                              by all projects on this computer
  binx packages remove <name>[@version]                       remove one package or version
  binx packages clean                                         remove every downloaded package

options for build, run and test:
  --profile <name>  turn off the checks another language's fast build skips,
                 in your code: safe (every check, the default), go (no
                 overflow checks), rust (no overflow checks, no time slices),
                 c (no overflow or index checks, no time slices). Overrides
                 the profile in binx.json's build section; `@checked` keeps a
                 function fully checked. The standard library keeps every check.
  --unchecked    leave out integer-overflow and list-bounds checks in your
                 code, for C speed. Overflow wraps around and a bad index
                 reads or writes outside the list (memory corruption), so
                 use it only for code you trust. The standard library
                 (http, json, net, time) keeps every check.
  --no-preempt   no time slices: a process runs until it waits (I/O,
                 channel, sleep) or finishes, so loops need no checks.
                 Slightly faster number crunching; a long computation then
                 holds its thread until it's done.
  --like-c   as close to the hardware as possible, at your own risk:
                 everything --unchecked and --no-preempt do, plus C's rule
                 that signed overflow never happens (the optimizer may
                 assume it, so an overflow can do anything), and one fixed
                 8 MB stack per process with no growth checks (running out
                 crashes the program; a million processes no longer fit).
                 For trusted, run-and-exit number crunching and benchmarks.
  --no-top       leave out what lets `binx top` look into the program while it
                 runs (also `top: false` in binx.json's build section). It costs
                 nothing while nobody looks, and answers only the user who runs
                 the program. --with-top puts it in a critical program.
  --strict       every check on, ignoring the `@unchecked` settings in the
                 code (for tests and security audits). `binx test` also
                 runs code with `@unchecked` this way, and compares.
  --system-libc  Linux only: use the system's C library (libc) instead of
                 building a copy into the program. A smaller file (about
                 580 KB instead of 1.3 MB), but it no longer runs on Alpine
                 or in empty (`scratch`) containers. Without it, the
                 program runs on any Linux, with no C library installed."
)
}

/// A command that can't be run as it was typed: what's wrong, and how this one
/// is written. Nobody finds one wrong word above a page of commands.
fn usage() -> ! {
    let help = help_text();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("{help}");
        exit(2);
    };
    let names: std::collections::BTreeSet<&str> = help
        .lines()
        .filter_map(|l| l.strip_prefix("  binx ")?.split_whitespace().next())
        .collect();
    if !names.contains(cmd.as_str()) {
        let near = check::did_you_mean(cmd, names.iter().copied());
        let hint = match near {
            Some(n) => format!("did you mean `binx {n}`?"),
            None if cmd.ends_with(".bx") => format!("to run a program: `binx run {cmd}`"),
            None => "`binx --help` lists them all".into(),
        };
        eprintln!("error: there's no command `binx {cmd}`\n  help: {hint}");
        exit(2);
    }
    // An option that isn't written anywhere in the help.
    let known = |o: &str| {
        let o = o.split('=').next().unwrap_or(o);
        help.split(|c: char| c.is_whitespace() || "[]():,/`".contains(c))
            .any(|w| w == o)
    };
    let odd = args
        .iter()
        .find(|a| a.starts_with("--") && a.len() > 2 && !known(a));
    eprintln!(
        "error: {}",
        match odd {
            Some(o) => format!("`binx {cmd}` has no option `{o}`"),
            None => format!("`binx {cmd}` isn't used like this"),
        }
    );
    // The command's lines, each with those that go on below it.
    let start = format!("  binx {cmd} ");
    let mut shown = false;
    for l in help.lines() {
        if l.starts_with("  binx ") || !l.starts_with("   ") {
            shown = format!("{l} ").starts_with(&start);
        }
        if shown {
            eprintln!("{l}");
        }
    }
    eprintln!("  (every command and option: `binx --help`)");
    exit(2);
}

/// As `fail`, for a command typed wrong: status 2 (docs/cli.md).
fn mistyped(msg: impl AsRef<str>) -> ! {
    let msg = msg.as_ref();
    // "binx tags: ..." already says whose message it is.
    let who = if msg.starts_with("binx ") {
        ""
    } else {
        "binx: "
    };
    eprintln!("{who}{msg}");
    exit(2);
}

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("binx: {}", msg.as_ref());
    exit(1);
}

/// Writes a file of the user's over: whole, or not at all. `fs::write` empties it
/// first, and when the disk is full that's how it stays. So the new text goes into a
/// file beside it, which then takes its place.
///
/// Not when nothing may be made in its folder, or when the file has other names too (a
/// hard link), which would keep the old text: then it's written where it is.
fn replace_file(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // Through a link, to the file it leads to.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(was) = fs::metadata(&path) else {
        return fs::write(&path, text);
    };
    if was.nlink() > 1 {
        return write_over(&path, text.as_ref());
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let done = fs::write(&part, &text)
        .and_then(|()| fs::set_permissions(&part, was.permissions()))
        .and_then(|()| {
            // (Only the administrator can keep another owner.)
            let _ = std::os::unix::fs::chown(&part, Some(was.uid()), Some(was.gid()));
            fs::rename(&part, &path)
        });
    let Err(e) = done else { return Ok(()) };
    let _ = fs::remove_file(&part);
    if in_place(&e) {
        return write_over(&path, text.as_ref());
    }
    Err(e)
}

/// Whether a file can only be written where it is: nothing may be made beside it, or
/// take its place (one file of the computer's, shown in a container).
fn in_place(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem, ResourceBusy};
    matches!(
        e.kind(),
        PermissionDenied | ReadOnlyFilesystem | ResourceBusy
    )
}

/// Writes over a file where it is. What is longer than before goes first: when there's
/// no room for it, the file is as it was.
fn write_over(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    let f = fs::OpenOptions::new().write(true).open(path)?;
    let was = f.metadata()?.len();
    let same = text.len().min(was as usize);
    if let Err(e) = f.write_all_at(&text[same..], was.min(same as u64)) {
        let _ = f.set_len(was);
        return Err(e);
    }
    f.write_all_at(&text[..same], 0)?;
    f.set_len(text.len() as u64)
}

/// Standard-library modules, built into the compiler.
use stdlib::STD;

/// Whether what goes to `out` gets colors: a terminal that has them, and a
/// person who didn't say no (https://no-color.org).
fn in_color(out: &impl IsTerminal) -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let dumb = std::env::var_os("TERM").is_some_and(|t| t == "dumb");
    out.is_terminal() && !set("NO_COLOR") && !dumb
}

thread_local! {
    /// `binx upgrade --fix` checks your code in the edition it moves to,
    /// before writing anything (and first in `edition::UNRESERVED`, to find
    /// what the names it changes are).
    static OWN_EDITION: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// A module of edition 2027 or later naming something with a reserved word.
fn report_reserved(sm: &diag::SourceMap, uses: &[edition::Use], ed: &str) -> ! {
    let color = in_color(&std::io::stderr());
    for u in uses {
        eprint!(
            "{}",
            sm.render(&reserved_diag(u, ed, &format!("{}_", u.word)), color)
        );
    }
    let n = uses.len();
    eprintln!(
        "\n{n} name{} use{} a word reserved in edition {ed}: `binx upgrade --fix` renames {}",
        if n == 1 { "" } else { "s" },
        if n == 1 { "s" } else { "" },
        if n == 1 { "it" } else { "them" }
    );
    exit(1);
}

fn reserved_diag(u: &edition::Use, ed: &str, to: &str) -> diag::Diag {
    let d = diag::Diag::new(
        format!("`{}` is a reserved word in edition {ed}", u.word),
        u.span,
    );
    if u.manual {
        let (_, what) = edition::reserved(u.word).expect("reserved");
        d.help(format!(
            "edition {ed} keeps `{}` for a feature to come ({what}); this module's file is named after it: rename the file (for example to `{to}.bx`) and its imports",
            u.word
        ))
    } else {
        d.help(edition::help(u.word, to))
    }
}

fn report(sm: &diag::SourceMap, d: diag::Diag) -> ! {
    let terminal = std::io::stderr().is_terminal();
    eprint!("{}", sm.render(&d, in_color(&std::io::stderr())));
    // For a person (not a script): where the long explanation is.
    if terminal && explain::has_entry(&d.msg) {
        eprintln!("  = more: binx explain \"{}\"", d.msg.replace('"', "\\\""));
    }
    exit(1);
}

/// Source -> assembly: loads the file and everything it imports, checks the
/// whole program and generates code. Prints a diagnostic and exits on error.
/// What `build` and `run` were asked for.
#[derive(Default, Clone, Copy)]
struct Opts {
    unchecked: bool,
    no_preempt: bool,
    /// `--like-c`: also C's overflow rules and fixed stacks.
    like_c: bool,
    /// `binx test --coverage`: count which statements of your code run.
    coverage: bool,
    /// `binx build`: a program to ship, so `dd` and `dump` are refused.
    release: bool,
    /// `--system-libc`: on Linux, use the system's C library instead of
    /// building it in (the default makes a file that runs on any Linux).
    system_libc: bool,
    /// `--strict`: every check on, whatever `@unchecked` says (for tests
    /// and security audits).
    strict: bool,
    /// Don't print the settings (`binx test` builds a program twice and
    /// shows them once).
    quiet: bool,
    /// `--profile rust`: the checks to turn off in your code (overrides
    /// binx.json's `"build": {"profile": ...}`).
    profile: Option<&'static str>,
    /// `--with-top` / `--no-top`: whether `binx top` can connect to the
    /// program (overrides binx.json's `"build": {"top": ...}`).
    top: Option<bool>,
    /// Without either: `run` and `build` include it (but not in a critical
    /// program), `test` doesn't.
    top_default: bool,
    /// `binx profile`: build for sampling.
    profiling: bool,
    /// `binx test`: what the program does can be recorded (acts.c).
    testing: bool,
    /// `--emit-asm`: LLVM's part in one file, for whoever reads it.
    emit_asm: bool,
}

impl Opts {
    /// Takes `--unchecked` / `--no-preempt` / `--like-c`; false for anything else.
    fn take(&mut self, a: &str) -> bool {
        match a {
            "--unchecked" => self.unchecked = true,
            "--no-preempt" => self.no_preempt = true,
            "--system-libc" => self.system_libc = true,
            "--strict" => self.strict = true,
            "--with-top" => self.top = Some(true),
            "--no-top" => self.top = Some(false),
            "--like-c" => {
                self.like_c = true;
                self.unchecked = true;
                self.no_preempt = true;
            }
            "--bare-metal" => fail(
                "`--bare-metal` is now `--like-c` (C's rules: no checks, overflow undefined, fixed stacks); \
                 \"bare metal\" will mean running with no operating system",
            ),
            _ if a.starts_with("--target=") => mistyped(
                "`--target` is for `binx build`: a program built for another system can't run here",
            ),
            _ if a.starts_with("--sanitize=") => {
                let _ = SANITIZE.set(sanitizers(&a["--sanitize=".len()..]));
            }
            _ if a.starts_with("--profile=") => {
                let name = &a["--profile=".len()..];
                self.profile = Some(pkg::profile_name(name).unwrap_or_else(|| {
                    mistyped(format!(
                        "there is no profile `{name}`: the profiles are {}",
                        pkg::profile_list()
                    ))
                }));
            }
            _ => return false,
        }
        true
    }
}

/// A compiled program: assembly for BinX's own back end, and LLVM IR for
/// the compute-only functions (src/llvm.rs), if there are any.
struct Compiled {
    asm: String,
    ir: Vec<String>,
    /// With `coverage`: the file and line of each counted statement.
    cov_lines: Vec<(String, usize)>,
    /// Link the C library in (Linux, unless `--system-libc`).
    static_link: bool,
    /// Your code (or an allowed package) has an `@unchecked` setting.
    has_unchecked: bool,
    /// The profile that turned checks off (not `safe`, not under `--strict`).
    profile: Option<&'static str>,
    /// The settings it was built with, for the note every program carries
    /// (`binx report ./app` reads it): empty for the defaults.
    flags: String,
    /// `binx profile`: the runtime samples, and every function keeps a
    /// frame pointer.
    profiling: bool,
    /// Your functions' symbols and their BinX names (`bx_money__split`,
    /// `money.split`), for `binx profile`.
    names: Vec<(String, String)>,
    /// The loops LLVM doesn't compile, for `binx profile`.
    slow_loops: Vec<profile::SlowLoop>,
    /// The C code that comes with it (src/native.rs).
    natives: Vec<native::Library>,
}

impl Compiled {
    /// A Linux build that loads the system's C library (`--system-libc`).
    fn uses_system_libc(&self) -> bool {
        target::linux() && !self.static_link
    }
}

/// How many values are freed before the other processes get their turn, when
/// binx.json doesn't say (`"processes": {"free_at_once": ...}`): about 60 us.
const FREE_AT_ONCE: i64 = 4096;

/// A program loaded and type-checked, with what it declares but never uses.
struct Loaded {
    sm: diag::SourceMap,
    prog: ast::Program,
    checked: check::Checked,
    /// Unused variables and imports in your code (not the standard library),
    /// in source order.
    unused: Vec<check::Unused>,
    /// `@unchecked` settings in packages binx.json doesn't allow, ignored:
    /// (where it's written, the package).
    ignored: Vec<(diag::Span, String)>,
    /// Where packages write `@inline`, `@noinline`, `@cold` and `@checked`: their author's choices,
    /// and nothing for you to know at each build.
    their_hints: Vec<diag::Span>,
    /// `@trusted` functions in packages: (where it's written, the package).
    vouched: Vec<(diag::Span, String)>,
    /// The packages each package uses, directly or not.
    pkgs_used: BTreeMap<String, BTreeSet<String>>,
    /// What each function can fail with (`binx check --failures`), and the
    /// modules that are the program's own code (not std, not packages).
    failures: Vec<failures::FnReport>,
    own_modules: HashSet<String>,
    /// binx.json's `"processes": {"memory": ...}`: (bytes, as written).
    proc_memory: Option<(i64, String)>,
    /// binx.json's `"memory": {"together": ...}`: (bytes, as written).
    proc_together: Option<(i64, String)>,
    proc_cores: Option<i64>,
    free_at_once: Option<i64>,
    /// binx.json's `"build": {"profile": ...}`.
    profile: Option<&'static str>,
    /// binx.json's `"build": {"top": ...}`.
    top: Option<bool>,
    /// What your code and each package reach (src/permissions.rs).
    uses: Vec<permissions::Use>,
    /// The C code that comes with it (src/native.rs).
    natives: Vec<native::Library>,
    /// binx.json's `"c": "forbidden"`.
    no_c: bool,
    /// binx.json's `"permissions"`: what each package may reach.
    allowed: Option<HashMap<String, Vec<String>>>,
    /// Names there that were given to another package: name -> that one's address.
    anothers: HashMap<String, String>,
    /// The same of `"allow_unchecked"`.
    unchecked_anothers: HashMap<String, String>,
    /// binx.json's `"processes": {"channels": "sized"}`.
    sized_channels: bool,
    /// What stops it from being a critical program, when binx.json asks for
    /// one or `binx check --critical` does (src/critical.rs).
    critical: Option<Vec<diag::Diag>>,
    /// binx.json's `"sandbox"`.
    sandbox: Option<pkg::Sandbox>,
    /// binx.json's `"strict_network"`: the only servers it may connect to.
    hosts: Option<Vec<pkg::Host>>,
    /// binx.json's `"traps"`: variables and files nobody should touch.
    traps: Option<pkg::Traps>,
    /// The packages, each with what binx.json allows it.
    packages: Vec<(String, Vec<String>)>,
    /// binx.behaviour, and what happens outside it.
    behaviour: Option<(behaviour::Behaviour, behaviour::Mode)>,
    /// The mistakes in your SQL (dbcheck.rs), and whether they stop the
    /// build.
    sql_mistakes: Vec<diag::Diag>,
    sql_mode: dbcheck::Mode,
}

/// binx.json's rules about what the program may do: packages reaching
/// beyond their `"permissions"`, and channels without a size when every
/// channel must have one. Each is an error pointing at the line; the build
/// stops.
fn enforce_rules(l: &Loaded) {
    let color = in_color(&std::io::stderr());
    let mut errors = 0;
    {
        // Without "permissions" in binx.json, packages may use nothing.
        let none = HashMap::new();
        let allowed = l.allowed.as_ref().unwrap_or(&none);
        let mut said: Vec<(&String, &str)> = Vec::new();
        for u in &l.uses {
            // Your own code may use anything: the list is about packages.
            let Some(owner) = &u.owner else { continue };
            let ok = allowed
                .get(owner)
                .is_some_and(|ks| ks.iter().any(|k| k == u.kind));
            // Once for each package and permission, not at every import.
            if ok || said.contains(&(owner, u.kind)) {
                continue;
            }
            said.push((owner, u.kind));
            let listed = allowed.get(owner).map_or(String::new(), |ks| {
                ks.iter()
                    .map(|k| format!("\"{k}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            });
            let help = if let Some(first) = l.anothers.get(owner) {
                format!(
                    "the {owner} in binx.json's \"permissions\" is another package, {first}: run `binx allow {owner}` if this one should reach {} too",
                    permissions::meaning(u.kind)
                )
            } else if allowed.contains_key(owner) {
                format!(
                    "if {owner} should reach {}, run `binx allow {owner}`, or add it in binx.json: \"permissions\": {{\"{owner}\": [{}{}\"{}\"]}}",
                    permissions::meaning(u.kind),
                    listed,
                    if listed.is_empty() { "" } else { ", " },
                    u.kind
                )
            } else {
                format!(
                    "binx.json's \"permissions\" doesn't list {owner}; if it should reach {}, run `binx allow {owner}`, or add \"{owner}\": [\"{}\"]",
                    permissions::meaning(u.kind),
                    u.kind
                )
            };
            let d = diag::Diag::new(
                format!(
                    "the package {owner} uses {} (`{}`), which binx.json doesn't allow it",
                    permissions::meaning(u.kind),
                    u.import
                ),
                u.span,
            )
            .help(help);
            eprint!("{}", l.sm.render(&d, color));
            errors += 1;
        }
    }
    if l.no_c {
        for u in l.uses.iter().filter(|u| u.kind == "c") {
            let Some(owner) = &u.owner else { continue };
            let d = diag::Diag::new(
                format!("the package {owner} brings C code (`{}`), and binx.json forbids that", u.import),
                u.span,
            )
            .help("this project allows no C from packages (binx.json: \"c\": \"forbidden\"): use a package written in BinX, or take that setting out");
            eprint!("{}", l.sm.render(&d, color));
            errors += 1;
        }
    }
    if l.sized_channels && l.critical.is_none() {
        for (span, module) in &l.checked.unsized_chans {
            if !l.own_modules.contains(module) {
                continue;
            }
            let d = diag::Diag::new("this channel has no size, and binx.json asks every channel to have one", *span)
                .help("give it the most messages it may hold: `channel(1000)` makes a sender wait while 1000 are waiting, so memory stays bounded. One with a name (`channel_named`) can't have a size: make it with `channel(1000)`, and give it to the functions that use it (binx.json: \"processes\": {\"channels\": \"sized\"})");
            eprint!("{}", l.sm.render(&d, color));
            errors += 1;
        }
    }
    // The sandbox: code that needs what it denies would only fail when it
    // runs, so the build refuses it here, at the import.
    if let Some(sb) = &l.sandbox {
        let mut seen: Vec<(String, &str)> = Vec::new();
        for u in &l.uses {
            let denied = match u.kind {
                "network" => !sb.network,
                "files" => sb.read.is_empty() && sb.write.is_empty() && !sb.temp,
                "programs" => true,
                _ => false,
            };
            let (file, line) = l.sm.file_line(u.span.start);
            if !denied || seen.contains(&(format!("{file}:{line}"), u.kind)) {
                continue;
            }
            seen.push((format!("{file}:{line}"), u.kind));
            let who = u
                .owner
                .as_deref()
                .map_or("this program".to_string(), |o| format!("the package {o}"));
            let (what, help) = match u.kind {
                "network" => (
                    "the network",
                    "if it should, allow it in binx.json: \"sandbox\": {\"network\": true}",
                ),
                "programs" => (
                    "other programs",
                    "a sandboxed program never starts another (that one wouldn't be sandboxed): run it outside, or take \"sandbox\" out of binx.json",
                ),
                _ => ("files", "list the folders it may use in binx.json: \"sandbox\": {\"read\": [\"config\"], \"write\": [\"data\"]}, or \"temp\": true for a temporary folder of its own"),
            };
            let d = diag::Diag::new(
                format!(
                    "{who} uses {what} (`{}`), which binx.json's sandbox doesn't allow",
                    u.import
                ),
                u.span,
            )
            .help(help.to_string());
            eprint!("{}", l.sm.render(&d, color));
            errors += 1;
        }
    }
    for d in &l.sql_mistakes {
        let text = l.sm.render(d, color);
        if l.sql_mode == dbcheck::Mode::Error {
            eprint!("{text}");
            errors += 1;
        } else {
            eprint!("{}", text.replacen("error", "warning", 1));
        }
    }
    if let Some(all) = l.critical.as_ref().filter(|all| !all.is_empty()) {
        for d in all {
            eprint!("{}", l.sm.render(d, color));
        }
        let n = all.len();
        eprintln!(
            "\n{n} thing{} to change for a critical program: https://binx-lang.org/docs/critical-mode",
            if n == 1 { "" } else { "s" }
        );
        errors += n;
    }
    if errors > 0 {
        exit(1);
    }
}

/// The packages each package of a project uses, directly or through others.
fn pkgs_used(p: &pkg::Project) -> BTreeMap<String, BTreeSet<String>> {
    let mut all = BTreeMap::new();
    for (i, pkg) in p.pkgs.iter().enumerate() {
        let mut seen = BTreeSet::from([i]);
        let mut queue = vec![i];
        while let Some(at) = queue.pop() {
            for &j in p.pkgs[at].deps.values() {
                if seen.insert(j) {
                    queue.push(j);
                }
            }
        }
        seen.remove(&i);
        let names = seen.iter().map(|&j| p.pkgs[j].name.clone()).collect();
        all.insert(pkg.name.clone(), names);
    }
    all
}

/// `binx check --permissions`: what your code and each package reach.
fn permissions_report(l: &Loaded) {
    let mut owners: Vec<Option<String>> = Vec::new();
    for u in &l.uses {
        if !owners.contains(&u.owner) {
            owners.push(u.owner.clone());
        }
    }
    owners.sort_by(|a, b| match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Less,
        (_, None) => std::cmp::Ordering::Greater,
        (Some(a), Some(b)) => a.cmp(b),
    });
    if owners.is_empty() {
        println!("Nothing reaches the network, files, the environment or other programs.");
    }
    // The module names line up, however long the longest.
    let width = l
        .uses
        .iter()
        .map(|u| u.import.len())
        .max()
        .unwrap_or(0)
        .max("import ".len() + 5);
    for owner in &owners {
        let who = owner
            .as_deref()
            .map_or("your code".to_string(), |o| format!("package {o}"));
        let mut kinds: Vec<&str> = Vec::new();
        for (k, _) in permissions::KINDS {
            if l.uses.iter().any(|u| &u.owner == owner && u.kind == *k) {
                kinds.push(k);
            }
        }
        println!("{who}: {}", kinds.join(", "));
        for k in &kinds {
            let mut seen: Vec<String> = Vec::new();
            for u in l.uses.iter().filter(|u| &u.owner == owner && u.kind == *k) {
                let (file, line) = l.sm.file_line(u.span.start);
                let at = format!("{file}:{line}");
                if !seen.contains(&at) {
                    println!("  {k:<12} {:<width$} {at}", u.import);
                    seen.push(at);
                }
            }
        }
    }
    // A package can also ask another one: what it reaches that way.
    for (pkg, used) in &l.pkgs_used {
        for other in used {
            let mut kinds: Vec<&str> = Vec::new();
            for (k, _) in permissions::KINDS {
                let reaches = |who: &str| {
                    l.uses
                        .iter()
                        .any(|u| u.owner.as_deref() == Some(who) && u.kind == *k)
                };
                if reaches(other) && !reaches(pkg) {
                    kinds.push(k);
                }
            }
            if !kinds.is_empty() {
                println!(
                    "package {pkg}, through package {other}: {}",
                    kinds.join(", ")
                );
            }
        }
    }
    // A package's word that a text is safe to run as SQL or show as HTML.
    let mut vouched: Vec<&(diag::Span, String)> = l.vouched.iter().collect();
    vouched.sort_by_key(|(s, p)| (p, s.start));
    for (span, pkg) in vouched {
        let (file, line) = l.sm.file_line(span.start);
        println!("package {pkg} vouches for its own SQL, HTML or code: @trusted at {file}:{line}");
    }
    if let Some(allowed) = &l.allowed {
        let mut names: Vec<&String> = allowed.keys().collect();
        names.sort();
        let shown: Vec<String> = names
            .iter()
            .map(|n| format!("{n} [{}]", allowed[*n].join(", ")))
            .collect();
        println!(
            "binx.json allows: {}",
            if shown.is_empty() {
                "nothing".to_string()
            } else {
                shown.join("; ")
            }
        );
    } else {
        println!("binx.json has no \"permissions\": packages may use nothing (`binx allow` lets them use what they use today)");
    }
}

/// The settings written in your code and its packages, as `build`, `run`,
/// `test` and `check` print them: always, so nothing changes how a program
/// is compiled without it showing. `strict`: `--strict` turned every
/// `@unchecked` back on.
/// A setting that changes what's accepted, not what the program does.
fn for_the_check(a: &ast::Attr) -> bool {
    let code = owntext::KINDS.iter().any(|(k, _)| *k == a.name);
    code || matches!(
        a.name.as_str(),
        "ignorable" | "trusted" | "fills" | "values"
    )
}

/// They only say how code is compiled, or keep checks on. A package's own aren't
/// listed: how it is fast, and where it's careful, is its own business.
const ITS_AUTHORS: [&str; 4] = ["inline", "noinline", "cold", "checked"];

/// `ship`: for `binx build`, which lists everything. The others leave out the
/// sandbox: every new project has one, it only makes the program safer, and
/// what comes first on the screen should be the program's own.
fn settings_lines(l: &Loaded, strict: bool, profile: Option<&str>, ship: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if !sanitize().is_empty() {
        lines.push(format!(
            "  sanitizers: {} (the runtime checks itself: slower and bigger, for testing, not for shipping)",
            sanitize().replace(',', ", ")
        ));
    }
    if let Some(p) = profile.filter(|p| *p != "safe") {
        if let Some((_, like, what)) = pkg::PROFILES.iter().find(|(n, _, _)| *n == p) {
            if strict {
                lines.push(format!(
                    "  profile {p} (as {like}): off, --strict checks everything"
                ));
            } else {
                lines.push(format!("  profile {p} (as {like}): {what}"));
            }
        }
    }
    for f in &l.prog.funcs {
        // A closure, or code made for a `map`: its function says it.
        if f.method.is_none() && f.name.contains('$') {
            continue;
        }
        // A constant's or a default's hidden function is BinX's, not a
        // setting you wrote.
        if f.attrs.is_empty()
            || STD.iter().any(|(n, _)| *n == f.module)
            || consts::is_hidden(&f.name)
            || defaults::is_hidden(&f.name)
        {
            continue;
        }
        let name = if f.module.is_empty() {
            f.shown()
        } else {
            format!(
                "{}.{}",
                f.module.replace(imports::IN_FOLDER, ".").replace('$', "."),
                f.shown()
            )
        };
        // (`@ignorable` and `@sql` change what's accepted, not what the
        // program does.)
        let theirs = |a: &ast::Attr| {
            ITS_AUTHORS.contains(&a.name.as_str())
                && l.their_hints.iter().any(|s| s.start == a.span.start)
        };
        for a in f.attrs.iter().filter(|a| !for_the_check(a) && !theirs(a)) {
            let args = if a.args.is_empty() {
                String::new()
            } else {
                format!("({})", a.args.join(", "))
            };
            let (file, line) = l.sm.file_line(a.span.start);
            let off = if strict && a.name == "unchecked" {
                ": off, --strict checks everything"
            } else {
                ""
            };
            lines.push(format!(
                "  @{}{args} on `{name}` ({file}:{line}){off}",
                a.name
            ));
        }
    }
    if l.top == Some(false) {
        lines.push(
            "  `binx top` can't look into it (binx.json \"build\": {\"top\": false})".to_string(),
        );
    }
    // (A critical program's `main` has the limits too.)
    let but = if l.critical.is_some() {
        ""
    } else {
        " but `main`"
    };
    if let Some((_, text)) = &l.proc_memory {
        lines.push(format!(
            "  every process{but} starts with a memory limit of {text} (binx.json \"processes\")"
        ));
    }
    if let Some((_, text)) = &l.proc_together {
        lines.push(format!(
            "  the processes{but} share a memory limit of {text}, together (binx.json \"processes\")"
        ));
    }
    if let Some(n) = l.free_at_once {
        lines.push(format!(
            "  a big value is freed {n} at a time (binx.json \"processes\")"
        ));
    }
    if let Some(n) = l.proc_cores {
        lines.push(format!(
            "  the program uses at most {n} core{} (binx.json \"processes\")",
            if n == 1 { "" } else { "s" }
        ));
    }
    if let (Some((each, e)), Some((together, t))) = (&l.proc_memory, &l.proc_together) {
        if each >= together {
            lines.push(format!(
                "  note: \"each\" ({e}) is not below \"together\" ({t}), so it is never reached: the shared limit stops a process first"
            ));
        }
    }
    if let Some(sb) = l.sandbox.as_ref().filter(|_| ship || l.critical.is_some()) {
        let mut can = vec![if sb.network {
            "the network"
        } else {
            "no network"
        }
        .to_string()];
        if !sb.read.is_empty() {
            can.push(format!("reading {}", sb.read.join(", ")));
        }
        if !sb.write.is_empty() {
            can.push(format!("writing {}", sb.write.join(", ")));
        }
        if sb.temp {
            can.push("a temporary folder of its own".to_string());
        }
        if sb.read.is_empty() && sb.write.is_empty() && !sb.temp {
            can.push("no files".to_string());
        }
        lines.push(format!(
            "  sandboxed by the system: {}, never starting other programs (binx.json \"sandbox\")",
            can.join(", ")
        ));
    }
    if l.critical.is_some() {
        lines.push(
            "  critical: code that breaks a rule isn't built (binx.json \"critical\")".to_string(),
        );
    }
    if let Some(hosts) = &l.hosts {
        let list: Vec<&str> = hosts.iter().map(|h| h.written.as_str()).collect();
        lines.push(format!(
            "  connects only to: {} (binx.json \"strict_network\")",
            if list.is_empty() {
                "nothing".to_string()
            } else {
                list.join(", ")
            }
        ));
    }
    if let Some((_, m)) = &l.behaviour {
        lines.push(match m {
            behaviour::Mode::Off => {
                "  binx.behaviour isn't used (binx.json \"behaviour\": \"off\")".to_string()
            }
            behaviour::Mode::Warn => {
                "  warns about anything binx.behaviour doesn't list".to_string()
            }
            behaviour::Mode::Refuse => {
                "  does only what binx.behaviour lists (binx.json \"behaviour\": \"refuse\")"
                    .to_string()
            }
        });
    }
    if let Some(t) = &l.traps {
        lines.push(format!(
            "  traps: {}; touching one {} (binx.json \"traps\")",
            t.env
                .iter()
                .chain(&t.files)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            if t.stop { "stops the program" } else { "warns" }
        ));
    }
    for (span, pkg) in &l.ignored {
        let (file, line) = l.sm.file_line(span.start);
        if let Some(first) = l.unchecked_anothers.get(pkg) {
            lines.push(format!(
                "  @unchecked in package `{pkg}` ignored ({file}:{line}): the {pkg} in binx.json's \"allow_unchecked\" is another package, {first}; to allow this one too, add its address there (`binx install` shows it)"
            ));
            continue;
        }
        lines.push(format!(
            "  @unchecked in package `{pkg}` ignored ({file}:{line}): to allow it, add \"build\": {{\"allow_unchecked\": [\"{pkg}\"]}} to binx.json"
        ));
    }
    lines
}

fn print_settings(l: &Loaded, strict: bool, profile: Option<&str>, ship: bool) {
    let lines = settings_lines(l, strict, profile, ship);
    if !lines.is_empty() {
        eprintln!("settings:");
        for x in lines {
            eprintln!("{x}");
        }
    }
}

/// Source text of a file: from `edits` (`check --fix` working in memory),
/// else from disk.
fn read_source(path: &Path, edits: &HashMap<PathBuf, String>) -> std::io::Result<String> {
    match edits.get(path) {
        Some(s) => Ok(s.clone()),
        None => fs::read_to_string(path),
    }
}

/// A profile: in your own code (not the standard library or packages), each
/// function without `@checked` gets the checks the profile turns off as an
/// `@unchecked` setting, added to any it has; `rust` and `c` also turn off
/// time slices.
fn apply_profile(l: &mut Loaded, profile: Option<&str>, opts: &mut Opts) {
    let off: &[&str] = match profile {
        Some("go") | Some("rust") => &["overflow"],
        Some("c") => &["overflow", "bounds"],
        _ => return,
    };
    if matches!(profile, Some("rust") | Some("c")) {
        opts.no_preempt = true;
    }
    for f in &mut l.prog.funcs {
        if !l.own_modules.contains(&f.module) || f.attr("checked").is_some() {
            continue;
        }
        let span = f.name_span;
        match f.attrs.iter_mut().find(|a| a.name == "unchecked") {
            // A bare `@unchecked` already turns off both.
            Some(a) if a.args.is_empty() => {}
            Some(a) => {
                for w in off {
                    if !a.args.iter().any(|x| x == w) {
                        a.args.push(w.to_string());
                    }
                }
            }
            None => f.attrs.push(ast::Attr {
                name: "unchecked".into(),
                args: off.iter().map(|w| w.to_string()).collect(),
                span,
            }),
        }
    }
}

fn compile(path: &Path, opts: Opts) -> Compiled {
    compile_with(path, opts, &HashMap::new())
}

/// `compile`, with some files' text given in `edits` instead of read from disk.
fn compile_with(path: &Path, opts: Opts, edits: &HashMap<PathBuf, String>) -> Compiled {
    if opts.strict && opts.unchecked {
        mistyped(
            "`--strict` turns every check on and `--unchecked` turns them off: use one of them",
        );
    }
    let mut opts = opts;
    let counted = opts.coverage || std_coverage().is_some();
    lists::COUNTS_LINES.store(counted, std::sync::atomic::Ordering::Relaxed);
    let mut l = load(path, edits);
    if opts.testing {
        // Tests may loop and wait as they like: the program is what's
        // judged, when it's checked and built.
        l.critical = None;
    } else if l.critical.is_some() {
        let off = [
            (opts.like_c, "--like-c"),
            (opts.unchecked, "--unchecked"),
            (opts.no_preempt, "--no-preempt"),
            (opts.profile.is_some_and(|p| p != "safe"), "--profile"),
        ];
        if let Some((_, flag)) = off.iter().find(|(on, _)| *on) {
            fail(format!("`{flag}` turns off checks, and this is a critical program (binx.json: \"critical\": true): build it without `{flag}`"));
        }
    }
    let main_limited = l.critical.is_some();
    // `--profile` wins over binx.json's.
    let profile = opts.profile.or(l.profile);
    if !opts.quiet {
        print_settings(&l, opts.strict, profile, opts.release);
    }
    let profile = profile.filter(|p| *p != "safe" && !opts.strict);
    // Your own `@unchecked` settings, before the profile adds its own (for
    // the note the program carries).
    let own_unchecked = !opts.strict
        && l.prog
            .funcs
            .iter()
            .any(|f| f.attr("unchecked").is_some() && !STD.iter().any(|(n, _)| *n == f.module));
    apply_profile(&mut l, profile, &mut opts);
    let has_unchecked = l
        .prog
        .funcs
        .iter()
        .any(|f| f.attr("unchecked").is_some() && !STD.iter().any(|(n, _)| *n == f.module));
    if opts.strict {
        for f in &mut l.prog.funcs {
            f.attrs.retain(|a| a.name != "unchecked");
        }
    }
    enforce_rules(&l);
    // (The program that imports every module, to say which lines there are.)
    let everything = env::var_os("BINX_STD_COVERAGE_ALL").is_some() && std_coverage().is_some();
    if !l.unused.is_empty() && !everything {
        report_unused(&l, path);
    }
    if opts.release && !l.checked.debug_calls.is_empty() {
        // Debug dumps never reach a shipped program; there is no flag to allow them.
        let color = in_color(&std::io::stderr());
        for &span in &l.checked.debug_calls {
            let name = l.sm.text(span).to_string();
            let d = diag::Diag::new(format!("`{name}` is for debugging and can't be in a build"), span).help(
                "remove it before `binx build` (`binx run`, `binx test` and the playground allow `dd` and `dump`)",
            );
            eprint!("{}", l.sm.render(&d, color));
        }
        exit(1);
    }
    let Loaded {
        sm,
        mut prog,
        checked,
        proc_memory,
        proc_together,
        proc_cores,
        free_at_once,
        sandbox,
        hosts,
        traps,
        packages,
        behaviour,
        natives,
        ..
    } = l;
    // Coverage counts every statement of your code, called or not, and a
    // constant as run when something asks for it.
    let std_cov = if opts.coverage { None } else { std_coverage() };
    if !opts.coverage && !everything {
        consts::inline(&mut prog, &checked);
        known::cases(&mut prog, &checked);
        reachable_only(&mut prog, &checked);
    }
    let std_names: Vec<&str> = STD.iter().map(|(n, _)| *n).collect();
    // BINX_LLVM=0 keeps everything on BinX's own back end (for comparing).
    // So does a Linux system without clang (gcc can't read LLVM IR).
    // Coverage counts statements in BinX's own back end, so it takes them all.
    let use_llvm = env::var("BINX_LLVM").map_or(true, |v| v != "0")
        && ir_compiler().is_some()
        && !opts.coverage
        && std_cov.is_none();
    // Constant tables are data in LLVM's code (tables.rs).
    let tables = if use_llvm {
        tables::name(&prog, &checked)
    } else {
        None
    };
    let quick = tables.as_ref().map_or(&prog, |t| &t.prog);
    let compute = if use_llvm {
        llvm::compute_functions(quick, &checked, opts.unchecked, &std_names)
    } else {
        HashSet::new()
    };
    // Loops that only compute, in the other functions: LLVM compiles them too.
    let outlined = if use_llvm {
        llvm::outlines(quick, &checked, &compute)
    } else {
        outline::Outlines::default()
    };
    let owners: HashMap<String, i64> = prog
        .funcs
        .iter()
        .map(|f| {
            let std = std_names.contains(&f.module.as_str());
            (
                f.module.clone(),
                behaviour::owner(&f.module, std, &packages),
            )
        })
        .collect();
    let mut cov = Vec::new();
    // `--with-top`/`--no-top`, else binx.json, else on for `run` and `build`.
    // A program that can't fail has nothing in it that it wasn't asked for.
    let usual = opts.top_default && l.critical.is_none();
    let top = opts.top.or(l.top).unwrap_or(usual);
    let asm = codegen::generate(
        &prog,
        &checked,
        &sm,
        opts.unchecked,
        &std_names,
        &compute,
        &outlined,
        opts.no_preempt,
        owner_checks(),
        opts.like_c,
        top,
        proc_memory.map_or(0, |(b, _)| b),
        proc_together.map_or(0, |(b, _)| b),
        proc_cores.unwrap_or(0),
        free_at_once.unwrap_or(FREE_AT_ONCE),
        main_limited,
        &sandbox.as_ref().map_or(String::new(), |s| s.encode()),
        &hosts
            .as_ref()
            .map_or(String::new(), |h| pkg::encode_hosts(h)),
        &traps.as_ref().map_or(String::new(), |t| t.encode()),
        &behaviour::encode(
            &packages,
            // The tests are where it's learned, not where it's enforced.
            behaviour
                .as_ref()
                .filter(|_| !opts.testing)
                .map(|(b, m)| (b, *m)),
            opts.testing,
        ),
        &owners,
        (opts.coverage || std_cov.is_some()).then_some(&mut cov),
        std_cov.is_some(),
    );
    let cov_lines: Vec<_> = cov.iter().map(|&p| sm.file_line(p)).collect();
    let asm = match std_cov {
        Some(dir) => asm.replace(codegen::COV_INTO, &std_counters(&dir, &cov_lines)),
        None => asm,
    };
    let ir = if compute.is_empty() && outlined.funcs.is_empty() {
        Vec::new()
    } else {
        let o = llvm::Options {
            unchecked: opts.unchecked,
            preempt: !opts.no_preempt,
            c_overflow: opts.like_c,
            std_modules: &std_names,
            kept: tables.as_ref().map_or(HashSet::new(), |t| {
                let texts = t.all.values().filter_map(|t| match t {
                    tables::Table::Text(s) => tables::label(s),
                    _ => None,
                });
                texts.filter(|n| asm.contains(&format!("_{n}:"))).collect()
            }),
            one_piece: opts.emit_asm,
        };
        let known = tables.as_ref().map(|t| &t.all);
        let mut ir = llvm::generate(quick, &checked, &sm, &compute, &outlined, known, &o);
        if opts.profiling {
            // Leaf functions too, so a sample in one finds its caller.
            for piece in &mut ir {
                *piece = piece.replace(
                    "\"frame-pointer\"=\"non-leaf\"",
                    "\"frame-pointer\"=\"all\"",
                );
            }
        }
        ir
    };
    // What `binx profile` says about the loops of your functions.
    let slow_loops = outlined
        .left
        .iter()
        .filter(|l| opts.profiling && !std_names.contains(&l.module.as_str()))
        .map(|l| profile::SlowLoop {
            sym: l.sym.trim_start_matches('_').to_string(),
            place: sm.file_line(l.at.start),
            why: sm.file_line(l.why.start).1,
            code: profile::one_line(sm.text(l.why)),
        })
        .collect();
    let names: Vec<(String, String)> = prog
        .funcs
        .iter()
        .filter(|f| !f.is_extern)
        .map(|f| {
            let sym = check::symbol(&f.module, &f.name, false);
            let shown = check::qualify(&f.module, &f.name)
                .replace(imports::IN_FOLDER, ".")
                .replace('$', ".");
            (sym.trim_start_matches('_').to_string(), shown)
        })
        .collect();
    let mut flags: Vec<String> = Vec::new();
    for (on, name) in [
        (opts.like_c, "--like-c"),
        (opts.unchecked && !opts.like_c, "--unchecked"),
        (opts.no_preempt && !opts.like_c, "--no-preempt"),
        (opts.system_libc, "--system-libc"),
        (opts.strict, "--strict"),
        (opts.coverage, "--coverage"),
    ] {
        if on {
            flags.push(name.to_string());
        }
    }
    if let Some(p) = profile {
        flags.push(format!("profile {p}"));
    }
    if !sanitize().is_empty() {
        flags.push(format!("--sanitize {}", sanitize()));
    }
    if own_unchecked {
        flags.push("@unchecked in the code".to_string());
    }
    Compiled {
        asm: peephole::load_straight(&asm),
        ir,
        cov_lines,
        // Sanitizers need the system's C library: theirs replaces parts of it.
        static_link: target::linux() && !opts.system_libc && sanitize().is_empty(),
        has_unchecked,
        profile,
        flags: flags.join(", "),
        profiling: opts.profiling,
        names,
        slow_loops,
        natives,
    }
}

/// Prints the errors `binx check --fix` knows about and exits: unused code (as
/// in Go, a program with unused variables or imports doesn't compile) and
/// calculations over several lines without parentheses.
fn report_unused(l: &Loaded, path: &Path) -> ! {
    let color = in_color(&std::io::stderr());
    for u in &l.unused {
        eprint!("{}", l.sm.render(&u.diag, color));
    }
    let n = l.unused.len();
    let s = if n == 1 { "" } else { "s" };
    let splits = l
        .unused
        .iter()
        .filter(|u| matches!(u.fix, check::Fix::Wrap(_)))
        .count();
    let what = match splits {
        0 => format!("{n} piece{s} of unused or unreachable code"),
        k if k == n => format!("{n} calculation{s} without parentheses"),
        _ => format!("{n} errors"),
    };
    if l.unused
        .iter()
        .any(|u| !matches!(u.fix, check::Fix::Manual))
    {
        eprintln!(
            "\n{what}: run `binx check --fix {}` to see the fix and apply it",
            path.display()
        );
    } else {
        eprintln!("\n{what} to fix by hand");
    }
    exit(1);
}

/// Loads `path` and everything it imports, and type-checks the program.
/// Exits with a diagnostic on any error other than unused code.
fn load(path: &Path, edits: &HashMap<PathBuf, String>) -> Loaded {
    match try_load(path, edits) {
        Ok(l) => l,
        Err(LoadError::Message(m)) => fail(m),
        Err(LoadError::Reserved(sm, uses, ed)) => report_reserved(&sm, &uses, ed),
        Err(LoadError::Diag(sm, d)) => report(&sm, hidden_by_ours(path, d)),
    }
}

/// `shared.greeting` isn't defined, and there's a `shared.bx` beside the file:
/// `import shared` brings the standard module, so yours is never read.
fn hidden_by_ours(path: &Path, mut d: diag::Diag) -> diag::Diag {
    let dir = path.parent().unwrap_or(Path::new(""));
    let hidden = STD.iter().map(|(n, _)| *n).find(|n| {
        let yours = dir.join(format!("{n}.bx"));
        d.msg.contains(&format!("`{n}.")) && yours.is_file() && yours != path
    });
    if let Some(n) = hidden {
        d.help = Some(format!(
            "`import {n}` brings the standard module `{n}`, so your file {n}.bx isn't read: give it another name, like my_{n}.bx, and import that"
        ));
    }
    d
}

/// The file itself, however it was reached.
fn real(file: &Path) -> PathBuf {
    file.canonicalize().unwrap_or_else(|_| file.to_path_buf())
}

/// What a file of your own (or of a package) is called program-wide: `shapes`
/// next to the program's main file, `models$$order` in a folder.
fn module_name(file: &Path, main: &Path, top: &Path, yours: bool) -> String {
    let whole = |p: &Path| {
        real(if p.as_os_str().is_empty() {
            Path::new(".")
        } else {
            p
        })
    };
    let at = whole(file.parent().unwrap_or(Path::new("")));
    let mut parts: Vec<String> = [main, top]
        .iter()
        .skip(usize::from(!yours))
        .find_map(|base| at.strip_prefix(whole(base)).ok())
        .unwrap_or(Path::new(""))
        .components()
        .map(|c| {
            c.as_os_str()
                .to_string_lossy()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        })
        .collect();
    parts.push(
        file.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    );
    parts.join(imports::IN_FOLDER)
}

/// The project's folder, for messages and for the files an editor has open:
/// the start of `path` when that's how it was reached, otherwise from the
/// current folder when it's in it.
fn as_written(top: &Path, path: &Path) -> PathBuf {
    let whole = |p: &Path| {
        real(if p.as_os_str().is_empty() {
            Path::new(".")
        } else {
            p
        })
    };
    if let Some(a) = path.ancestors().skip(1).find(|a| whole(a) == top) {
        return a.to_path_buf();
    }
    let here = std::env::current_dir().and_then(|d| d.canonicalize());
    match here {
        Ok(d) if !path.is_absolute() => top.strip_prefix(d).unwrap_or(top).to_path_buf(),
        _ => top.to_path_buf(),
    }
}

/// Why a program didn't load: a message (no file, a bad binx.json), the
/// first error in the code, or names using reserved words (all of them).
enum LoadError {
    Message(String),
    Diag(diag::SourceMap, diag::Diag),
    Reserved(diag::SourceMap, Vec<edition::Use>, &'static str),
}

/// `load`, returning what went wrong instead of reporting it and exiting:
/// for the language server, which shows errors in the editor and goes on.
#[allow(clippy::result_large_err)]
fn try_load(path: &Path, edits: &HashMap<PathBuf, String>) -> Result<Loaded, LoadError> {
    let root = read_source(path, edits)
        .map_err(|e| LoadError::Message(format!("cannot read {}: {e}", path.display())))?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut sm = diag::SourceMap::default();
    let mut prog = ast::Program {
        types: Vec::new(),
        funcs: Vec::new(),
        consts: Vec::new(),
        imports: HashMap::new(),
        import_spans: HashMap::new(),
        listed_spans: HashSet::new(),
        quiet: HashMap::new(),
        aliases: HashMap::new(),
        twins: HashMap::new(),
        templates: Default::default(),
        only_generic: false,
        named: HashMap::new(),
        named_unused: Vec::new(),
        left_out: Vec::new(),
        open_privates: HashSet::new(),
        mark_fns: Vec::new(),
        implements: Vec::new(),
        marked: Vec::new(),
        used_by_marks: Default::default(),
        exports: Vec::new(),
    };
    // Packages from binx.json (src/pkg.rs), if the file is in a project.
    let project = pkg::project_for(path).map_err(LoadError::Message)?;
    let no_deps = HashMap::new();
    let mut seen: HashSet<String> = HashSet::from([String::new()]);
    // Modules of packages: their unused code isn't your build's problem.
    let mut pkg_modules: HashSet<String> = HashSet::new();
    let mut ignored: Vec<(diag::Span, String)> = Vec::new();
    let mut their_hints: Vec<diag::Span> = Vec::new();
    let mut vouched: Vec<(diag::Span, String)> = Vec::new();
    // (module name, path to show, source, is standard library, package or
    // None for your own code)
    let mut queue = vec![(
        String::new(),
        path.to_path_buf(),
        root,
        false,
        None::<usize>,
    )];
    // Your modules and the packages' own: file -> its name program-wide.
    let mut files: HashMap<PathBuf, String> = HashMap::new();
    // The file the program starts in, when it has a `main`.
    let mut starts_in: Option<PathBuf> = None;
    let is_file = |p: &Path| edits.contains_key(p) || p.is_file();
    let mut next_id = 0;
    let mut split = Vec::new();
    // What your code and each package reach outside the program, from
    // their imports (src/permissions.rs).
    let mut uses: Vec<permissions::Use> = Vec::new();
    let mut natives: Vec<native::Library> = Vec::new();

    sm.top = project.as_ref().map(|p| as_written(&p.dir, path));
    while let Some((name, file, text, is_std, ctx)) = queue.pop() {
        let base = sm.add(file.display().to_string(), text.clone());
        let toks = match lexer::lex(&text, base) {
            Ok(t) => t,
            Err(d) => return Err(LoadError::Diag(sm, d)),
        };
        let rules = if is_std {
            edition::LATEST
        } else {
            match (ctx, &project) {
                (Some(i), Some(p)) => p.pkgs[i].edition,
                (None, Some(p)) => OWN_EDITION.with(|e| e.get()).unwrap_or(p.edition),
                _ => OWN_EDITION.with(|e| e.get()).unwrap_or(edition::LATEST),
            }
        };
        if edition::reserves(rules) {
            let uses = edition::reserved_uses(&toks);
            if !uses.is_empty() {
                if let Some(d) = parser::instead(toks, next_id, &name, is_std) {
                    return Err(LoadError::Diag(sm, d));
                }
                return Err(LoadError::Reserved(sm, uses, rules));
            }
        }
        let (mut module, n) = match parser::parse(toks, next_id, &name, is_std) {
            Ok(m) => m,
            Err(d) => return Err(LoadError::Diag(sm, d)),
        };
        next_id = n;
        if name.is_empty() && module.funcs.iter().any(|f| f.name == "main") {
            starts_in = Some(real(path));
        }
        split.extend(calc::split(&module, &name));
        sm.add_spans(&module.spans);
        // C functions it declares: their C is in the folder `c/` of its
        // package, or of your project.
        if !is_std && module.funcs.iter().any(|f| f.is_extern) {
            let (owner, at, settings) = match (ctx, &project) {
                (Some(i), Some(p)) => {
                    let pkg = &p.pkgs[i];
                    (Some(pkg.name.clone()), pkg.dir.clone(), pkg.c.clone())
                }
                (None, Some(p)) => (None, p.dir.clone(), p.c.clone()),
                _ => (None, dir.clone(), native::Settings::default()),
            };
            for f in module.funcs.iter().filter(|f| f.is_extern) {
                if let Err(d) = native::check(f) {
                    return Err(LoadError::Diag(sm, d));
                }
                if !at.join(native::FOLDER).is_dir() {
                    let d = diag::Diag::new(
                        format!("there is no C code for `{}`", f.name),
                        f.name_span,
                    )
                    .help(format!(
                        "put the C file that has it in the folder `c`, next to {}",
                        if project.is_some() {
                            pkg::MANIFEST
                        } else {
                            "this file"
                        }
                    ));
                    return Err(LoadError::Diag(sm, d));
                }
                uses.push(permissions::Use {
                    owner: owner.clone(),
                    kind: "c",
                    import: format!("extern fn {}", f.name),
                    span: f.name_span,
                });
            }
            let funcs = module.funcs.iter().filter(|f| f.is_extern).cloned();
            match natives
                .iter_mut()
                .find(|l: &&mut native::Library| l.dir == at)
            {
                Some(l) => l.funcs.extend(funcs),
                None => natives.push(native::Library {
                    // (A sanitizer watches one program: there it runs inside.)
                    isolated: owner.is_some()
                        && project.as_ref().is_some_and(|p| p.c.isolated)
                        && sanitize().is_empty(),
                    owner,
                    dir: at,
                    settings,
                    funcs: funcs.collect(),
                }),
            }
        }
        // A package's `@unchecked` applies only if binx.json allows it: a
        // dependency can't quietly turn off your program's checks.
        if let (Some(i), Some(p)) = (ctx, &project) {
            let pkg = &p.pkgs[i].name;
            // (The functions it gives with a mark of its own count like the others.)
            let its = || {
                let of_marks = module.mark_fns.iter().flat_map(|m| &m.funcs);
                module.funcs.iter().chain(of_marks)
            };
            for a in its().filter_map(|f| f.attr("trusted")) {
                vouched.push((a.span, pkg.clone()));
            }
            their_hints.extend(
                its()
                    .flat_map(|f| {
                        f.attrs
                            .iter()
                            .filter(|a| ITS_AUTHORS.contains(&a.name.as_str()))
                    })
                    .map(|a| a.span),
            );
            if !p.allow_unchecked.contains(pkg) {
                let of_marks = module.mark_fns.iter_mut().flat_map(|m| &mut m.funcs);
                for f in module.funcs.iter_mut().chain(of_marks) {
                    if let Some(a) = f.attr("unchecked") {
                        ignored.push((a.span, pkg.clone()));
                        f.attrs.retain(|a| a.name != "unchecked");
                    }
                }
            }
        }
        let mut imports = Vec::new();
        let mut spans = Vec::new();
        // Next to this file first, then in the project's folder.
        let here = file.parent().unwrap_or(Path::new("")).to_path_buf();
        let (deps, top) = match (ctx, &project) {
            (Some(i), Some(p)) => (&p.pkgs[i].deps, p.pkgs[i].dir.clone()),
            (None, Some(p)) => (&p.deps, sm.top.clone().unwrap_or(p.dir.clone())),
            _ => (&no_deps, dir.clone()),
        };
        let mut globals: HashMap<String, String> = HashMap::new();
        let mut waiting: Vec<ast::Import> = module.imports;
        waiting.reverse();
        let named = |n: &str| STD.iter().any(|(s, _)| *s == n) || deps.contains_key(n);
        let mut lines: Vec<ast::Import> = Vec::new();
        let mut places: Vec<Option<PathBuf>> = Vec::new();
        while let Some(import) = waiting.pop() {
            let mut found = None;
            if !is_std && !(import.folders.is_empty() && named(&import.module)) {
                match imports::find(&import, &file, &[&here, &top], &is_file) {
                    Ok(imports::Found::File(f)) => found = Some(f),
                    Ok(imports::Found::Each(each)) => {
                        waiting.extend(each.into_iter().rev());
                        continue;
                    }
                    Ok(imports::Found::Nothing) => {}
                    // `import money.rates`, money being a package.
                    Err(d) if import.folders.first().is_some_and(|f| deps.contains_key(f)) => {
                        let name = &import.folders[0];
                        let d = diag::Diag::new(d.msg, d.span).help(format!(
                            "`{name}` is a package, used through its own file: write `import {name}`"
                        ));
                        return Err(LoadError::Diag(sm, d));
                    }
                    Err(d) => return Err(LoadError::Diag(sm, d)),
                }
            }
            lines.push(import);
            places.push(found);
        }
        let both = imports::joined(lines.into_iter().zip(places).collect());
        let (mut lines, places): (Vec<_>, Vec<_>) = both.into_iter().unzip();
        let quiet = imports::quiet(&mut lines);
        if !quiet.is_empty() {
            prog.quiet.insert(name.clone(), quiet);
        }
        let mut so_far: Vec<(String, String)> = Vec::new();
        for (import, found) in lines.into_iter().zip(places) {
            if let Err(d) = imports::once(&import, &so_far) {
                return Err(LoadError::Diag(sm, d));
            }
            let written = import.written().to_string();
            so_far.push((written.clone(), import.path()));
            let span = import.span;
            if !import.names.is_empty() {
                prog.named.entry(name.clone()).or_default().extend(
                    import
                        .names
                        .iter()
                        .map(|(n, s)| (n.clone(), written.clone(), *s)),
                );
            }
            let in_folder = !import.folders.is_empty();
            let (exported, shown_import) = (import.exported, import.clone());
            let imp = import.module;
            // (A type from a folder's braces is reported by its own name.)
            // (Nor is an `export`: it's for others.)
            if (!import.listed || import.names.is_empty()) && !import.exported {
                spans.push((written.clone(), span));
            }
            if import.listed {
                prog.listed_spans.insert(span);
            }
            if !is_std && !in_folder && STD.iter().any(|(n, _)| *n == imp) {
                if let Some(kind) = permissions::of_import(&imp) {
                    let owner = match (ctx, &project) {
                        (Some(i), Some(p)) => Some(p.pkgs[i].name.clone()),
                        _ => None,
                    };
                    uses.push(permissions::Use {
                        owner,
                        kind,
                        import: format!("import {imp}"),
                        span,
                    });
                }
            }
            // Where `import imp` leads: (module name, file to read, its package).
            let target = if !in_folder && STD.iter().any(|(n, _)| *n == imp) {
                None
            } else if let Some(&j) = deps.get(&imp).filter(|_| !in_folder) {
                let p = &project.as_ref().expect("deps come from a project").pkgs[j];
                if here.join(format!("{imp}.bx")).is_file() {
                    return Err(LoadError::Diag(sm, diag::Diag::new(format!("`{imp}` is both a package in binx.json and the file {imp}.bx here"), span)
                            .help(format!("rename {imp}.bx, or import the package under another name: `\"other_name\": ...` in binx.json"))));
                }
                Some((
                    p.name.clone(),
                    p.dir.join(format!("{}.bx", p.entry)),
                    Some(j),
                ))
            } else {
                let file = found.unwrap_or_else(|| here.join(format!("{imp}.bx")));
                // It would be in the program twice, each with types of its own.
                if starts_in.as_ref() == Some(&real(&file)) {
                    return Err(LoadError::Diag(sm, imports::the_start(&imp, span)));
                }
                let known = files.get(&real(&file)).cloned();
                let own = module_name(&file, &dir, &top, ctx.is_none());
                let global = match (known, ctx) {
                    (Some(known), _) => known,
                    (None, Some(i)) => {
                        let p = &project.as_ref().expect("in a package").pkgs[i];
                        let pname = &p.name;
                        if own == p.entry {
                            pname.clone()
                        } else {
                            format!("{pname}${own}")
                        }
                    }
                    (None, None) => {
                        if let Some(p) = project
                            .as_ref()
                            .and_then(|p| p.pkgs.iter().find(|p| p.name == own))
                        {
                            // Nobody has such a file: they meant the package.
                            if !file.is_file() {
                                return Err(LoadError::Diag(
                                    sm,
                                    diag::Diag::new(
                                        format!("the package `{imp}` is here for another package, and binx.json doesn't list it"),
                                        span,
                                    )
                                    .help(format!("to use it yourself, add it to binx.json's \"dependencies\" as the other package has it: `binx add` and its address (it is in {})", p.dir.display())),
                                ));
                            }
                        }
                        // src/order.bx and order.bx in one program, or a file of yours
                        // that's called like a package which another package needs.
                        let of_package = |n: &str| {
                            let all = project.iter().flat_map(|p| &p.pkgs);
                            all.into_iter().any(|p| p.name == n)
                        };
                        let mut name = own;
                        while of_package(&name) || files.values().any(|t| *t == name) {
                            name = format!("top{}{name}", imports::IN_FOLDER);
                        }
                        name
                    }
                };
                files.insert(real(&file), global.clone());
                Some((global, file, ctx))
            };
            let global = target.as_ref().map_or(imp.clone(), |t| t.0.clone());
            if exported {
                // A file of the project, or a package it depends on.
                if target.is_none() {
                    return Err(LoadError::Diag(sm, exports::not_own(&shown_import, &imp)));
                }
                if shown_import.names.is_empty() {
                    return Err(LoadError::Diag(sm, exports::needs_names(&shown_import)));
                }
                prog.exports
                    .extend(shown_import.names.iter().map(|(n, s)| exports::Export {
                        module: name.clone(),
                        name: n.clone(),
                        span: *s,
                        written: written.clone(),
                        home: global.clone(),
                    }));
            }
            // The same module twice (`import math` and `import math as m`).
            if let Some(other) = globals.get(&global) {
                return Err(LoadError::Diag(sm, imports::twice(&imp, other, span)));
            }
            globals.insert(global.clone(), written.clone());
            if global != written {
                prog.aliases
                    .entry(name.clone())
                    .or_default()
                    .insert(written.clone(), global.clone());
            }
            if seen.insert(global.clone()) {
                match target {
                    None => {
                        let src = STD
                            .iter()
                            .find(|(n, _)| *n == imp)
                            .expect("checked above")
                            .1;
                        queue.push((
                            imp.clone(),
                            PathBuf::from(format!("<std>/{imp}.bx")),
                            src.to_string(),
                            true,
                            None,
                        ));
                    }
                    Some((global, file, owner)) => match read_source(&file, edits) {
                        Ok(src) => {
                            if owner.is_some() {
                                pkg_modules.insert(global.clone());
                            }
                            queue.push((global, file, src, false, owner))
                        }
                        Err(_) => {
                            let pkgs = if deps.is_empty() {
                                String::new()
                            } else {
                                let mut d: Vec<&String> = deps.keys().collect();
                                d.sort();
                                format!(
                                    "; packages: {}",
                                    d.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                                )
                            };
                            if let (Some(get), None) = (official::how_to_get(&imp), &ctx) {
                                return Err(LoadError::Diag(sm, diag::Diag::new(format!("module `{imp}` not found"), span).help(format!(
                                    "it's an official package: {get} in this folder brings it (or create `{imp}.bx` next to this file, for one of your own)"
                                ))));
                            }
                            return Err(LoadError::Diag(sm, diag::Diag::new(format!("module `{imp}` not found"), span).help(format!(
                                    "standard modules: {}{pkgs}; or create `{imp}.bx` next to this file{}",
                                    STD.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "),
                                    if ctx.is_none() { ", or add a package with `binx add`" } else { "" }
                                ))));
                        }
                    },
                }
            }
            imports.push(written);
        }
        // A list in the SQL, and a column of JSON, need it (rows.rs), also when
        // nobody wrote the import.
        let speaks = |f: &ast::Func| f.attr("values").is_some() || f.attr("fills").is_some();
        if module.funcs.iter().any(speaks) && seen.insert("json".to_string()) {
            let json = STD.iter().find(|(n, _)| *n == "json").expect("it's there");
            queue.push((
                "json".to_string(),
                PathBuf::from("<std>/json.bx"),
                json.1.to_string(),
                true,
                None,
            ));
        }
        prog.imports.insert(name.clone(), imports);
        prog.import_spans.insert(name, spans);
        prog.types.extend(module.types);
        prog.funcs.extend(module.funcs);
        prog.consts.extend(module.consts);
        prog.twins.extend(module.twins);
        prog.mark_fns.extend(module.mark_fns);
        prog.implements.extend(module.implements);
    }

    // `import stats.{average}`: those names, resolved (imports.rs).
    // A test file (`*_test.bx`) tests your modules, those in folders too,
    // private functions included; packages and the standard library stay closed.
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with("_test.bx"))
    {
        prog.open_privates = prog
            .funcs
            .iter()
            .map(|f| f.module.clone())
            .filter(|m| {
                !m.is_empty() && !STD.iter().any(|(n, _)| n == m) && !pkg_modules.contains(m)
            })
            .collect();
    }
    if let Err(d) = exports::lower(&mut prog) {
        return Err(LoadError::Diag(sm, d));
    }
    if let Err(d) = imports::named(&mut prog, &mut next_id) {
        return Err(LoadError::Diag(sm, d));
    }
    // `#[Model]`: the functions a mark adds to a type (marks.rs).
    if let Err(d) = marks::lower(&mut prog, &mut next_id) {
        return Err(LoadError::Diag(sm, d));
    }
    // `status.text()` and the like, for enums that have a text (enums.rs).
    enums::declare(&mut prog, &mut next_id);
    // `env.settings(Config)`: a hidden function per type (settings.rs).
    if let Err(d) = settings::lower(&mut prog, &mut next_id) {
        return Err(LoadError::Diag(sm, d));
    }
    if let Err(d) = defaults::lower(&mut prog, &mut next_id) {
        return Err(LoadError::Diag(sm, d));
    }
    // `let NAME = value` outside functions (consts.rs).
    if let Err(d) = consts::prepare(&mut prog) {
        return Err(LoadError::Diag(sm, d));
    }
    let mut checked =
        match generics::prepare(&mut prog).and_then(|_| generics::check(&mut prog, &mut next_id)) {
            Ok(c) => c,
            Err(d) => return Err(LoadError::Diag(sm, d)),
        };
    if let Err(d) = check::literals(&mut prog, &checked, &sm) {
        return Err(LoadError::Diag(sm, d));
    }
    // Read before the rewrite below, which hides `catch` and failures
    // passed up by themselves in `match` and `?`.
    if let Err(d) = calc::check(&prog, &checked) {
        return Err(LoadError::Diag(sm, d));
    }
    if let Err(d) = owntext::check(&prog, &checked) {
        return Err(LoadError::Diag(sm, d));
    }
    if let Err(d) = routes::check(&prog, &checked) {
        return Err(LoadError::Diag(sm, d));
    }
    if let Err(d) = quotes::check(&prog, &checked, &sm) {
        return Err(LoadError::Diag(sm, d));
    }
    let failure_report = failures::analyze(&prog, &checked, &sm);
    // A critical program's rules, on the code as written. (A test file
    // isn't part of the program.)
    let is_test = path.to_string_lossy().ends_with("_test.bx");
    let judged = (critical::asked() || project.as_ref().is_some_and(|p| p.critical)) && !is_test;
    let is_std = |m: &str| STD.iter().any(|(n, _)| *n == m);
    let problems = judged.then(|| critical::scan(&prog, &checked, &is_std));
    // `catch`, and failures passed up by themselves: rewritten into
    // `match` and `?`, then checked again, keeping the first warnings.
    // Closures become functions and structs (closures.rs).
    // Database rows that fill a type, and values inside the SQL (rows.rs).
    let database = match &project {
        Some(p) => p.database.clone(),
        None => dbcheck::Settings::by_default(&dir),
    };
    let own = |m: &str| !STD.iter().any(|(n, _)| *n == m) && !pkg_modules.contains(m);
    let sql_mistakes = match dbcheck::mistakes(&checked, &sm, &database, &prog.marked, &own) {
        Ok(all) => all,
        Err(e) => return Err(LoadError::Message(e)),
    };
    let rows = rows::lower(&mut prog, &checked, &mut next_id);
    let closures = closures::lower(&mut prog, &checked, &mut next_id);
    // List tools and `==` that need code for each type (lists.rs).
    let lists = lists::lower(&mut prog, &checked, &mut next_id);
    let texts = enums::lower(&mut prog, &checked, &mut next_id);
    if check::lower_failures(&mut prog, &checked, &mut next_id) | closures | lists | rows | texts {
        let unused = std::mem::take(&mut checked.unused);
        checked = match check::check(&prog, next_id) {
            Ok(c) => c,
            Err(d) => return Err(LoadError::Diag(sm, d)),
        };
        if let Err(d) = check::literals(&mut prog, &checked, &sm) {
            return Err(LoadError::Diag(sm, d));
        }
        checked.unused = unused;
    }
    // `for rec in b.records(n)` loops, rewritten to read in place: check
    // the result again (it is ordinary BinX), keeping the first warnings.
    if let Some((proven, guards)) = records::lower(&mut prog, &checked, &mut next_id) {
        let unused = std::mem::take(&mut checked.unused);
        checked = match check::check(&prog, next_id) {
            Ok(c) => c,
            Err(d) => return Err(LoadError::Diag(sm, d)),
        };
        if let Err(d) = check::literals(&mut prog, &checked, &sm) {
            return Err(LoadError::Diag(sm, d));
        }
        checked.unused = unused;
        checked.proven = proven;
        checked.guards = guards;
    }
    let mut unused: Vec<check::Unused> = std::mem::take(&mut checked.unused)
        .into_iter()
        .chain(split)
        .filter(|u| !STD.iter().any(|(n, _)| *n == u.module) && !pkg_modules.contains(&u.module))
        .collect();
    unused.sort_by_key(|u| u.diag.span.start);
    let own_modules = prog
        .funcs
        .iter()
        .map(|f| f.module.clone())
        .filter(|m| !STD.iter().any(|(n, _)| n == m) && !pkg_modules.contains(m))
        .collect();
    let critical = problems.map(|problems| {
        let manifest = project
            .as_ref()
            .and_then(|p| fs::read_to_string(p.dir.join(pkg::MANIFEST)).ok())
            .map(|text| {
                let top = sm.top.clone().unwrap_or_default();
                let shown = top.join(pkg::MANIFEST).display().to_string();
                let base = sm.add(shown, text.clone());
                (text, base)
            });
        let own: Vec<usize> = (0..prog.funcs.len())
            .filter(|&i| {
                let m = &prog.funcs[i].module;
                !is_std(m) && !pkg_modules.contains(m)
            })
            .collect();
        let live = reachable(&prog, &checked, own);
        let built = prog
            .funcs
            .iter()
            .zip(&live)
            .filter(|(_, live)| **live)
            .map(|(f, _)| (f.module.clone(), f.name.clone()))
            .collect();
        let owner = |m: &str| {
            pkg_modules
                .contains(m)
                .then(|| m.split('$').next().unwrap_or(m).to_string())
        };
        let around = critical::Around {
            project: critical::Project {
                manifest: manifest.as_ref().map(|(t, b)| (t.as_str(), *b)),
                each: project.as_ref().is_some_and(|p| p.proc_memory.is_some()),
                together: project.as_ref().is_some_and(|p| p.proc_together.is_some()),
                sandbox: project.as_ref().is_some_and(|p| p.sandbox.is_some()),
                profile: project.as_ref().and_then(|p| p.profile),
            },
            owner: &owner,
            built: &built,
            part: path.ends_with(CHECK_WRAPPER),
        };
        critical::errors(problems, &failure_report, &prog, &around)
    });
    Ok(Loaded {
        critical,
        sm,
        prog,
        checked,
        unused,
        ignored,
        their_hints,
        vouched,
        pkgs_used: project.as_ref().map(pkgs_used).unwrap_or_default(),
        failures: failure_report,
        own_modules,
        proc_memory: project.as_ref().and_then(|p| p.proc_memory.clone()),
        proc_together: project.as_ref().and_then(|p| p.proc_together.clone()),
        proc_cores: project.as_ref().and_then(|p| p.proc_cores),
        free_at_once: project.as_ref().and_then(|p| p.free_at_once),
        profile: project.as_ref().and_then(|p| p.profile),
        top: project.as_ref().and_then(|p| p.top),
        uses,
        no_c: project.as_ref().is_some_and(|p| p.c.forbidden),
        natives,
        allowed: project.as_ref().and_then(|p| p.permissions.clone()),
        unchecked_anothers: project
            .as_ref()
            .map(|p| p.unchecked_anothers.clone())
            .unwrap_or_default(),
        anothers: project
            .as_ref()
            .map(|p| p.anothers.clone())
            .unwrap_or_default(),
        sized_channels: project.as_ref().is_some_and(|p| p.sized_channels),
        sandbox: project.as_ref().and_then(|p| p.sandbox.clone()),
        hosts: project.as_ref().and_then(|p| p.hosts.clone()),
        traps: project.as_ref().and_then(|p| p.traps.clone()),
        packages: project.as_ref().map_or(Vec::new(), |p| {
            p.pkgs
                .iter()
                .map(|k| {
                    let may = p.permissions.as_ref().and_then(|all| all.get(&k.name));
                    (k.name.clone(), may.cloned().unwrap_or_default())
                })
                .collect()
        }),
        behaviour: project.as_ref().and_then(|p| p.behaviour.clone()),
        sql_mistakes,
        sql_mode: database.check,
    })
}

// ---------------------------------------------------------------- check --failures

/// `binx check --failures`: what each function can fail with, what is
/// handled and what can stop the program. `strict`: exit 1 when something
/// can stop it (for CI). `since`: what changed since that git revision.
fn failures_cmd(file: &Path, strict: bool, since: Option<&str>) {
    let l = load(file, &HashMap::new());
    let own = |m: &str| l.own_modules.contains(m);
    print!("{}", failures::render(&l.failures, &own));
    if let Some(rev) = since {
        let before = failures_at(file, rev);
        print!("{}", failures::changes(&before, &l.failures, &own, rev));
    }
    let stops = l.failures.iter().any(|r| r.is_main && !r.kinds.is_empty());
    if strict && stops {
        eprintln!("error: failures can stop the program: handle them before `main` (with `catch`), or let `main` handle them itself");
        std::process::exit(1);
    }
}

/// The failure report of `file` as it was at git revision `rev`.
fn failures_at(file: &Path, rev: &str) -> Vec<failures::FnReport> {
    let abs =
        std::fs::canonicalize(file).unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
    let dir = abs.parent().unwrap_or(Path::new("."));
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap_or_else(|e| fail(format!("`--since` needs git: {e}")))
    };
    let top = git(&["rev-parse", "--show-toplevel"]);
    if !top.status.success() {
        fail(format!(
            "`--since {rev}`: {} is not in a git repository",
            file.display()
        ));
    }
    let top = PathBuf::from(String::from_utf8_lossy(&top.stdout).trim());
    let rel = abs
        .strip_prefix(std::fs::canonicalize(&top).unwrap_or(top.clone()))
        .unwrap_or(&abs)
        .to_path_buf();
    let tmp = private_dir("since").unwrap_or_else(|e| fail(e));
    let archive = Command::new("git")
        .arg("-C")
        .arg(&top)
        .args(["archive", "--format=tar", rev])
        .output()
        .unwrap_or_else(|e| fail(format!("`--since` needs git: {e}")));
    if !archive.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        fail(format!(
            "`--since {rev}`: {}",
            String::from_utf8_lossy(&archive.stderr).trim()
        ));
    }
    let mut tar = Command::new("tar")
        .args(["-x", "-C"])
        .arg(&tmp)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| fail(format!("`--since` needs tar: {e}")));
    {
        use std::io::Write as _;
        let _ = tar.stdin.take().unwrap().write_all(&archive.stdout);
    }
    let _ = tar.wait();
    let old = tmp.join(&rel);
    let result = match try_load(&old, &HashMap::new()) {
        Ok(l) => l.failures,
        Err(_) => {
            let _ = std::fs::remove_dir_all(&tmp);
            fail(format!(
                "`--since {rev}`: {} doesn't compile at that revision",
                rel.display()
            ))
        }
    };
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

// ---------------------------------------------------------------- check --fix

/// The text edits that fix `unused`, per file: (start, end, replacement)
/// in file offsets. Fixes that can't be applied safely are skipped.
fn fix_edits(l: &Loaded) -> HashMap<PathBuf, Vec<(usize, usize, String)>> {
    let mut out: HashMap<PathBuf, Vec<(usize, usize, String)>> = HashMap::new();
    // The names to take out of each `{...}` of an import, by where it opens.
    let mut names: HashMap<(PathBuf, usize), Vec<(usize, Option<String>)>> = HashMap::new();
    for u in &l.unused {
        let f = l.sm.file_at(u.diag.span.start);
        let text = &f.text;
        let local = |s: diag::Span| (s.start - f.base, s.end - f.base);
        let edits: Option<Vec<(usize, usize, String)>> = match &u.fix {
            check::Fix::Delete(spans) => spans
                .iter()
                .map(|s| whole_lines(text, local(*s), ""))
                .collect(),
            check::Fix::DeleteImport(s) => {
                whole_lines(text, import_as(text, local(*s)), "import").map(|e| vec![e])
            }
            check::Fix::DeleteName(s, file) => {
                let at = local(*s).0;
                if let Some(open) = text[..at].rfind('{') {
                    let key = (PathBuf::from(&f.path), open);
                    names.entry(key).or_default().push((at, file.clone()));
                }
                None
            }
            check::Fix::Rename { span, to } => {
                let (a, b) = local(*span);
                Some(vec![(a, b, to.clone())])
            }
            check::Fix::Wrap(c) => Some(wrap_edits(text, f.base, c)),
            check::Fix::Manual => None,
        };
        if let Some(e) = edits {
            out.entry(PathBuf::from(&f.path)).or_default().extend(e);
        }
    }
    for ((path, open), gone) in names {
        let file = l.sm.files.iter().find(|f| Path::new(&f.path) == path);
        if let Some(e) = file.and_then(|f| without_names(&f.text, open, &gone)) {
            out.entry(path).or_default().push(e);
        }
    }
    out
}

/// `import models.{Order, Line}` without the names that start at `gone`; the
/// whole line goes when no name is left. A name whose file is used too, as in
/// `order.first()`, leaves that file imported: `import shop.order`, or
/// `import models.{order}` for a folder. In a list with comments, a name alone on its line
/// goes with the comment beside it; any other is left to the person: whose comment is it?
fn without_names(
    text: &str,
    open: usize,
    gone: &[(usize, Option<String>)],
) -> Option<(usize, usize, String)> {
    let close = open + text[open..].find('}')?;
    let inside = &text[open + 1..close];
    // `shop.order` of `import shop.order.{`: a file, or the folder of some.
    let path = text[..open].trim_end().trim_end_matches('.');
    let of_file = |f: &str| {
        path.strip_suffix(f)
            .is_some_and(|before| before.ends_with(['.', ' ', '\t']))
    };
    if inside.contains("//") || inside.contains("/*") {
        // (Another name stays, so its file stays imported too.)
        let apart = |g: &(usize, Option<String>)| g.1.as_deref().is_none_or(of_file);
        let all = gone.iter().all(apart);
        return all.then(|| without_lines(text, (open + 1, close), gone))?;
    }
    let mut at = open + 1;
    let mut kept: Vec<String> = Vec::new();
    let mut file_stays = false;
    for part in inside.split(',') {
        match gone.iter().find(|g| (at..at + part.len()).contains(&g.0)) {
            None => kept.push(part.to_string()),
            Some((_, Some(f))) if of_file(f) => file_stays = true,
            Some((_, Some(f))) => kept.push(part.replace(part.trim(), f)),
            Some((_, None)) => {}
        }
        at += part.len() + 1;
    }
    if kept.iter().all(|p| p.trim().is_empty()) {
        if file_stays {
            return Some((path.len(), close + 1, String::new()));
        }
        let line = text[..open].rfind('\n').map_or(0, |p| p + 1);
        return whole_lines(text, (line, close + 1), "");
    }
    // One name per line keeps its lines.
    let list = if inside.contains('\n') {
        kept.join(",")
    } else {
        let names: Vec<&str> = kept.iter().map(|p| p.trim()).collect();
        names.join(", ")
    };
    Some((open + 1, close, list))
}

/// The list between `open` and `close` without the lines of the names in `gone`, when each
/// has one for itself (`area, // in square metres`) and another name stays.
fn without_lines(
    text: &str,
    (open, close): (usize, usize),
    gone: &[(usize, Option<String>)],
) -> Option<(usize, usize, String)> {
    let mut kept = String::new();
    let (mut at, mut names, mut went) = (open, 0, 0);
    for line in text[open..close].split_inclusive('\n') {
        let code = line.split("//").next().unwrap_or("").trim();
        // (A line with only `/* areas */` is no name.)
        let code = match code.strip_prefix("/*").and_then(|c| c.strip_suffix("*/")) {
            Some(inside) if !inside.contains("*/") => "",
            _ => code,
        };
        let here: Vec<_> = gone
            .iter()
            .filter(|g| (at..at + line.len()).contains(&g.0))
            .collect();
        at += line.len();
        if here.is_empty() {
            names += usize::from(!code.is_empty());
            kept.push_str(line);
            continue;
        }
        let alone = !code.trim_end_matches(',').contains([',', '/', '*']);
        if !alone || !line.ends_with('\n') {
            return None;
        }
        went += 1;
    }
    (names > 0 && went == gone.len()).then_some((open, close, kept))
}

/// Parentheses around a calculation written over several lines, each on a line
/// of its own, and the operators at the start of their lines:
///
/// ```text
/// let t = price +        let t = (
///   shipping               price
///                          + shipping
///                        )
/// ```
fn wrap_edits(text: &str, base: usize, c: &ast::SplitCalc) -> Vec<(usize, usize, String)> {
    let (a, b) = (c.whole.start - base, c.whole.end - base);
    let line = text[..a].rfind('\n').map_or(0, |p| p + 1);
    let indent: String = text[line..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let mut edits = vec![
        (a, a, format!("(\n{indent}  ")),
        (b, b, format!("\n{indent})")),
    ];
    for (op, next) in &c.ops {
        let (from, to, next) = (op.start - base, op.end - base, next - base);
        // `not` and signs belong to the value after them, not between two.
        let before = text[..from].trim_end().len();
        let between = !matches!(&text[from..to], "not" | "~")
            && !text[a..before].is_empty()
            && !text[a..before].ends_with(['(', '[', '{', ',', '=', '+', '-', '*', '/']);
        if between {
            edits.push((before, to, String::new()));
            edits.push((next, next, format!("{} ", &text[from..to])));
        }
    }
    edits
}

/// An import's name with what it's called here: `json as j`, where the span is
/// of either of the two.
fn import_as(text: &str, (a, b): (usize, usize)) -> (usize, usize) {
    let word = |s: &str| {
        s.find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(s.len())
    };
    let start = text[..a].rfind('\n').map_or(0, |p| p + 1);
    if let Some(name) = text[start..a].trim_end().strip_suffix(" as") {
        // The span is `j`'s.
        let at = name.len()
            - name
                .trim_start()
                .trim_start_matches("import")
                .trim_start()
                .len();
        return (start + at, b);
    }
    let rest = text[b..].trim_start_matches([' ', '\t']);
    match rest.strip_prefix("as ") {
        Some(name) => {
            let name = name.trim_start_matches([' ', '\t']);
            (a, text.len() - name.len() + word(name))
        }
        None => (a, b),
    }
}

/// The whole lines a statement occupies, if nothing else shares them (a
/// trailing comment goes with the statement, unless it goes on for more lines
/// or has code after it). `lead`: what may come
/// before the span on its line (`import` before a module name).
fn whole_lines(text: &str, (a, b): (usize, usize), lead: &str) -> Option<(usize, usize, String)> {
    let start = text[..a].rfind('\n').map_or(0, |p| p + 1);
    if text[start..a].trim() != lead {
        return None;
    }
    let end = text[b..].find('\n').map_or(text.len(), |p| b + p + 1);
    let rest = text[b..end].trim();
    if !rest.is_empty()
        && !rest.starts_with('#')
        && !rest.starts_with("//")
        && !(rest.starts_with("/*") && rest.find("*/") == Some(rest.len() - 2))
    {
        return None;
    }
    Some((start, end, String::new()))
}

fn apply_edits(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by(|x, y| y.0.cmp(&x.0));
    let mut s = text.to_string();
    let mut limit = usize::MAX;
    for (a, b, r) in edits {
        if b <= limit {
            s.replace_range(a..b, &r);
            limit = a;
        }
    }
    // Removing the first lines (imports) shouldn't leave the file starting blank.
    if !text.starts_with('\n') {
        s = s.trim_start_matches('\n').to_string();
    }
    s
}

/// `binx check --fix`: removes unused code and writes the parentheses long
/// calculations need, showing the change first.
fn check_fix(path: &Path, yes: bool) {
    // As `binx check` does: a module without `main` is checked through a
    // wrapper that imports it, a test file with the `main` that runs its
    // tests. Neither is ever written: the generated `main` is at the end
    // of the test file, after anything a fix touches, and comes off again.
    let (entry, base) = check_entry(path);
    let wrapper = (entry != path).then(|| entry.clone());
    let generated = |file: &Path| -> &str {
        match (base.get(file), fs::read_to_string(file)) {
            (Some(with_main), Ok(own)) if with_main.starts_with(&own) => &with_main[own.len()..],
            _ => "",
        }
    };
    let mut edited: HashMap<PathBuf, String> = base.clone();
    // Removing one variable can leave another unused: repeat until stable.
    for _ in 0..20 {
        let l = load(&entry, &edited);
        let mut edits = fix_edits(&l);
        if let Some(w) = &wrapper {
            edits.remove(w);
        }
        if edits.is_empty() {
            break;
        }
        for (file, e) in edits {
            let text = read_source(&file, &edited)
                .unwrap_or_else(|err| fail(format!("cannot read {}: {err}", file.display())));
            let new = apply_edits(&text, e);
            // A tidy file stays tidy.
            let tidy = fmt::format(&text).is_ok_and(|f| f == text);
            let new = if tidy {
                fmt::format(&new).unwrap_or(new)
            } else {
                new
            };
            edited.insert(file, new);
        }
    }
    let color = in_color(&std::io::stdout());
    let mut files: Vec<(&PathBuf, &String)> = edited.iter().collect();
    files.sort();
    let mut changed = Vec::new();
    for (file, new) in files {
        if Some(file) == wrapper.as_ref() {
            continue;
        }
        let new = new.strip_suffix(generated(file)).unwrap_or(new);
        let old = fs::read_to_string(file).unwrap_or_default();
        let d = textdiff::render(&file.display().to_string(), &old, new, color);
        if !d.is_empty() {
            print!("{d}");
            changed.push((file.clone(), new.to_string()));
        }
    }
    let mut left = load(&entry, &edited);
    if let Some(w) = &wrapper {
        let w = w.display().to_string();
        left.unused
            .retain(|u| left.sm.file_line(u.diag.span.start).0 != w);
    }
    // What's left is what this command can't do: it doesn't say it can.
    for u in &mut left.unused {
        if let Some(h) = &mut u.diag.help {
            *h = h
                .replace(" (`binx check --fix` can do this)", "")
                .replace(" (`binx check --fix` removes it)", "");
        }
        u.fix = check::Fix::Manual;
    }
    if changed.is_empty() {
        if left.unused.is_empty() {
            eprintln!("ok: {}: nothing to fix", path.display());
            return;
        }
        eprintln!("these can't be fixed automatically:");
        report_unused(&left, path);
    }
    let n = changed.len();
    let apply = yes || {
        if !std::io::stdin().is_terminal() {
            eprintln!("not applied: run with --yes to apply without asking");
            exit(1);
        }
        eprint!(
            "\nApply these changes to {n} file{}? [y/N] ",
            if n == 1 { "" } else { "s" }
        );
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        matches!(answer.trim(), "y" | "Y" | "yes" | "Yes")
    };
    if !apply {
        eprintln!("nothing changed");
        exit(1);
    }
    for (file, new) in &changed {
        replace_file(file, new)
            .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", file.display())));
        eprintln!("fixed: {}", file.display());
    }
    if !left.unused.is_empty() {
        eprintln!("these still need a decision from you:");
        report_unused(&left, path);
    }
    eprintln!("ok: {}", path.display());
}

// ---------------------------------------------------------------- fmt

/// A folder itself, not a link to one: a link to a folder above goes round without end, and
/// one that leads out of the project isn't the project.
pub(crate) fn is_folder(e: &fs::DirEntry) -> bool {
    e.file_type().is_ok_and(|t| t.is_dir())
}

/// Whether a folder with this name can hold code of yours. Copies of packages (`vendor`)
/// can't change: binx.lock knows them.
pub(crate) fn is_yours(name: &str) -> bool {
    !name.starts_with('.') && !matches!(name, "target" | "node_modules" | "vendor")
}

/// The `.bx` files under `paths` (folders are searched recursively).
fn bx_files(paths: &[String]) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(p).into_iter().flatten().flatten().collect();
            entries.sort_by_key(|e| e.path());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                let goes = if is_folder(&e) {
                    is_yours(&name)
                } else {
                    !name.starts_with('.') && !e.path().is_dir()
                };
                if goes {
                    walk(&e.path(), out);
                }
            }
        } else if p.extension().is_some_and(|x| x == "bx") {
            out.push(p.to_path_buf());
        }
    }
    let mut out = Vec::new();
    for p in paths {
        let p = Path::new(p);
        if !p.exists() {
            fail(format!("{} does not exist", p.display()));
        }
        if p.is_file() && p.extension().is_none_or(|x| x != "bx") {
            mistyped(format!("{} isn't a .bx file", p.display()));
        }
        walk(p, &mut out);
    }
    out
}

/// `binx fmt [--check] <files or folders>`.
fn fmt_cmd(args: &[String]) {
    let check = args.iter().any(|a| a == "--check");
    let mut paths: Vec<String> = args.iter().filter(|a| *a != "--check").cloned().collect();
    if let Some(odd) = paths.iter().find(|p| p.starts_with('-')) {
        mistyped(format!(
            "`binx fmt` has no option `{odd}`: it takes files, folders and `--check`"
        ));
    }
    // This folder and those below it, as `binx test`.
    if paths.is_empty() {
        paths.push(".".into());
    }
    let color = in_color(&std::io::stdout());
    let mut differ = 0;
    let mut failed = false;
    for file in bx_files(&paths) {
        let src = match fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("binx: cannot read {}: {e}", file.display());
                failed = true;
                continue;
            }
        };
        let out = match fmt::format(&src) {
            Ok(o) => o,
            Err(d) => {
                eprint!(
                    "{}",
                    diag::render(
                        &d,
                        &file.display().to_string(),
                        &src,
                        in_color(&std::io::stderr())
                    )
                );
                failed = true;
                continue;
            }
        };
        if out == src {
            continue;
        }
        differ += 1;
        if check {
            print!(
                "{}",
                textdiff::render(&file.display().to_string(), &src, &out, color)
            );
        } else {
            replace_file(&file, &out)
                .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", file.display())));
            eprintln!("formatted: {}", file.display());
        }
    }
    if check && differ > 0 {
        eprintln!(
            "\n{differ} file{} not formatted: run `binx fmt` on {}",
            if differ == 1 { "" } else { "s" },
            if differ == 1 { "it" } else { "them" }
        );
        exit(1);
    }
    if failed {
        exit(1);
    }
}

fn temp_dir() -> PathBuf {
    let dir = private_dir("build").unwrap_or_else(|e| fail(e));
    static CLEANS: std::sync::Once = std::sync::Once::new();
    CLEANS.call_once(|| {
        // SAFETY: a plain C call; `remove_builds` never unwinds.
        unsafe { atexit(remove_builds) };
        sweep_builds(&env::temp_dir());
    });
    if let Ok(mut all) = BUILDS.lock() {
        all.push(dir.clone());
    }
    dir
}

/// The temporary folders of this `binx`: a command that stops at a mistake
/// leaves by `exit`, past the line that removes its folder.
static BUILDS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

extern "C" fn remove_builds() {
    // (Another thread may be in the middle of adding one: then never mind.)
    if let Ok(all) = BUILDS.try_lock() {
        for dir in all.iter() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

extern "C" {
    fn atexit(f: extern "C" fn()) -> i32;
    fn getuid() -> u32;
}

/// Removes the folders that a `binx` stopped in the middle left behind (Ctrl-C,
/// a computer that went down): they can be large, and nobody else would.
///
/// The temporary folder is everybody's, so only a folder with the exact name
/// that `private_dir` gives, of this user, not a link. A day old too: programs in
/// a container can share the folder and have numbers that nobody has here.
fn sweep_builds(all: &Path) {
    use std::os::unix::fs::MetadataExt as _;
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for entry in fs::read_dir(all).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(build_of) else {
            continue;
        };
        // (Of the entry itself: a link isn't followed.)
        let Ok(about) = entry.metadata() else {
            continue;
        };
        let old = about.modified().ok().and_then(|t| t.elapsed().ok());
        // SAFETY: plain C calls; signal 0 only asks whether the process exists.
        let (mine, runs) = unsafe { (about.uid() == getuid(), kill(pid, 0) == 0) };
        if about.is_dir() && mine && !runs && old.is_some_and(|t| t > day) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// The process in `binx-build-PID-24 hexadecimal digits`.
fn build_of(name: &str) -> Option<i32> {
    let (pid, random) = name.strip_prefix("binx-build-")?.split_once('-')?;
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if random.len() != 24 || !random.bytes().all(hex) {
        return None;
    }
    pid.parse().ok().filter(|p| *p > 1)
}

/// A new temporary folder only this user can open. The temporary folder is
/// shared by everybody on the computer, so the name can't be guessed, and one
/// that exists already is never used: somebody else may have put it there.
pub fn private_dir(what: &str) -> Result<PathBuf, String> {
    use std::io::Read as _;
    use std::os::unix::fs::DirBuilderExt as _;
    let mut random = [0u8; 12];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut random))
        .map_err(|e| format!("cannot read /dev/urandom: {e}"))?;
    let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let dir = env::temp_dir().join(format!("binx-{what}-{}-{name}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// The compiler for compute functions' LLVM IR, if any.
/// - `BINX_CLANG` names one (say Homebrew's newer LLVM,
///   `/opt/homebrew/opt/llvm/bin/clang`). LLVM 23 measured no faster than
///   Apple's clang 17 on BinX's benchmarks (BinX's own range analysis
///   supplies what the newer optimizer infers), so it's for experiments.
/// - macOS: the system's `cc` is clang, so it compiles IR along with the rest
///   (returned as `cc`).
/// - Linux: `clang` if it's installed, or `cc` if that is clang: version 15
///   or newer, since BinX writes LLVM's opaque pointers (`ptr`). Without one,
///   everything stays on BinX's own back end: correct, slower on number loops.
/// The C compiler: `CC` if it's set (as for make and cargo), else `cc`. It
/// compiles the runtime and links programs; on a Mac it also compiles the
/// compute functions.
/// A C compiler that couldn't be started, by the name it was run as.
fn cannot_run_cc(cmd: &Command, e: &std::io::Error) -> String {
    let name = cmd.get_program().to_string_lossy();
    let hint = if env::var("CC").is_ok_and(|c| !c.trim().is_empty()) {
        " (set by CC)"
    } else {
        ""
    };
    let help = if e.kind() != std::io::ErrorKind::NotFound {
        ""
    } else if !hint.is_empty() {
        "\n  help: CC is the name of a C compiler on this computer, like `clang`; without CC, binx uses `cc`"
    } else if cfg!(target_os = "macos") {
        "\n  help: binx needs it to put a program together. To install it: `xcode-select --install`"
    } else {
        "\n  help: binx needs it to put a program together. To install it: `sudo apt install build-essential` (Debian, Ubuntu), `sudo dnf install gcc` (Fedora), `apk add build-base` (Alpine)"
    };
    format!("cannot run the C compiler `{name}`{hint}: {e}{help}")
}

/// What to say when the C compiler stopped halfway: most often the computer ran out of
/// memory or of disk, which is nobody's mistake. `dir` is where it was writing.
fn cc_failed(what: &str, status: Option<std::process::ExitStatus>, dir: &Path) -> String {
    use std::os::unix::process::ExitStatusExt;
    if no_room(dir) {
        return format!(
            "{what} failed: the disk is full: there's no room in {}",
            dir.display()
        );
    }
    // (A compiler that starts others says 128 + the signal, or ends with 1 after a note.)
    if status.is_some_and(|s| s.signal() == Some(9) || s.code() == Some(137)) {
        return format!("{what} failed: the system stopped the C compiler, which happens when the computer has no memory left\n  help: give the container or the virtual machine 1 GB, or build on a larger computer: `binx build --target` makes programs for other systems");
    }
    format!("{what} failed (if the lines above don't say that memory or disk ran out, this is a compiler bug; please report it)")
}

/// Whether the disk of `dir` has no room for a small file.
fn no_room(dir: &Path) -> bool {
    let p = dir.join(format!(".binx-room-{}", std::process::id()));
    let full = fs::write(&p, vec![1u8; 256 * 1024]).is_err_and(|e| {
        matches!(
            e.kind(),
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
        )
    });
    let _ = fs::remove_file(&p);
    full
}

/// A program of ours that the system refused to start: in a folder like `/tmp` that lets
/// no program run (hardened servers, `docker --tmpfs`), say which setting changes it.
pub fn cannot_start(exe: &Path, e: &std::io::Error) -> String {
    let dir = env::temp_dir();
    if e.kind() == std::io::ErrorKind::PermissionDenied && exe.starts_with(&dir) {
        return format!(
            "cannot run the program: {} lets no program run\n  help: choose another folder for temporary files, like `export TMPDIR=$HOME/tmp` (make it first)",
            dir.display()
        );
    }
    format!("cannot run program: {e}")
}

pub fn cc() -> String {
    let chosen = env::var("CC")
        .ok()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    let names = c_sanitize();
    if !names.is_empty() {
        return sanitizers::compiler(&names, chosen);
    }
    chosen.unwrap_or_else(|| "cc".to_string())
}

/// On a Linux without clang 15 or newer, `binx build` still works, but
/// number-heavy code runs slower: said once per computer (a file in BinX's
/// folder remembers it), and never again once it's known.
fn clang_note() {
    if !target::linux() || env::var("BINX_LLVM").is_ok_and(|v| v == "0") || ir_compiler().is_some()
    {
        return;
    }
    let told = pkg::home().join("clang-note");
    if told.exists() {
        return;
    }
    let found = Command::new("clang").arg("--version").output();
    let why = if found.is_ok_and(|o| o.status.success()) {
        "the clang on this computer is older than version 15"
    } else {
        "there is no clang on this computer"
    };
    eprintln!(
        "note: {why}, so number-heavy code runs slower than it could (the program works the same)"
    );
    eprintln!("  = help: install clang 15 or newer (`sudo apt install clang`), or point BINX_CLANG at one, like `export BINX_CLANG=clang-16`, then build again. BinX says this only once");
    let _ = fs::create_dir_all(pkg::home());
    let _ = fs::write(told, "`binx build` said that clang is missing.\n");
}

fn ir_compiler() -> Option<PathBuf> {
    static IR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    IR.get_or_init(|| {
        if let Some(c) = env::var("BINX_CLANG").ok().filter(|c| !c.is_empty()) {
            return Some(PathBuf::from(c));
        }
        if !target::linux() {
            return Some(PathBuf::from(cc()));
        }
        let new_clang = |cmd: &str| {
            let Ok(o) = Command::new(cmd).arg("--version").output() else {
                return false;
            };
            let text = String::from_utf8_lossy(&o.stdout);
            // "Debian clang version 16.0.6 (...)", "clang version 18.1.3", ...
            let major = text
                .split("clang version ")
                .nth(1)
                .and_then(|v| v.split('.').next())
                .and_then(|m| m.trim().parse::<u32>().ok());
            o.status.success() && major.is_some_and(|m| m >= 15)
        };
        ["clang".to_string(), cc()]
            .into_iter()
            .find(|c| new_clang(c))
            .map(PathBuf::from)
    })
    .clone()
}

/// The C compiler for this build: `cc`, or, building for another system,
/// clang told the target and given the kit's C library.
fn c_compiler() -> Command {
    match kits::active() {
        None => Command::new(cc()),
        Some(k) => {
            let mut c = Command::new(&k.clang);
            c.arg(format!("--target={}", target::get().triple()))
                .arg(format!("--sysroot={}", k.sysroot.display()))
                .args(["-Wno-unused-command-line-argument", "-nostdinc", "-isystem"])
                .arg(k.sysroot.join("include"))
                .args(["-isystem"])
                .arg(clang_headers(&k.clang));
            c
        }
    }
}

/// clang's own headers (stddef.h, stdarg.h, arm_neon.h...), which
/// `-nostdinc` leaves out with the system's.
fn clang_headers(clang: &Path) -> PathBuf {
    let dir = Command::new(clang)
        .arg("-print-resource-dir")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    PathBuf::from(dir).join("include")
}

/// What the compiled runtime depends on, for its cache: the C compiler's
/// version, and the target (and kit) it compiles for.
fn c_compiler_id() -> Vec<u8> {
    compiler_id(c_compiler())
}

fn compiler_id(mut compiler: Command) -> Vec<u8> {
    let mut id = compiler
        .arg("--version")
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    id.extend(target::get().name().as_bytes());
    if let Some(k) = kits::active() {
        id.extend(k.sysroot.display().to_string().as_bytes());
    }
    id
}

/// BINX_RUNTIME_COVERAGE=1 (ci/coverage.sh): programs are built with a
/// runtime that counts which of its lines run.
fn runtime_coverage() -> bool {
    std::env::var("BINX_RUNTIME_COVERAGE").is_ok_and(|v| v == "1")
}

/// BINX_STD_COVERAGE=folder (ci/std-coverage.sh): every program counts which
/// lines of the standard library it runs, in files of that folder.
fn std_coverage() -> Option<PathBuf> {
    env::var_os("BINX_STD_COVERAGE")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// The file with the counters of these lines, and beside it `.map`, which says
/// what each one is. Programs with the same lines share it.
fn std_counters(dir: &Path, lines: &[(String, usize)]) -> String {
    let map: String = lines.iter().map(|(f, l)| format!("{f}:{l}\n")).collect();
    let mut h = sha256::Sha256::new();
    h.update(map.as_bytes());
    let id = &h.hex()[..16];
    let name = dir.join(id);
    let at = name.with_extension("map");
    if !at.exists() {
        // Several compilers may be at it: whole, or not there.
        let part = name.with_extension(format!("{}.part", std::process::id()));
        fs::create_dir_all(dir)
            .and_then(|_| fs::write(&part, &map))
            .and_then(|_| fs::rename(&part, &at))
            .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", at.display())));
    }
    name.with_extension("hits").display().to_string()
}

/// `--sanitize address,undefined`: the sanitizers the runtime is built and
/// linked with (empty: none).
static SANITIZE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn sanitize() -> &'static str {
    SANITIZE.get().map_or("", |s| s.as_str())
}

/// The ones that are the C compiler's: `owner` is BinX's own.
fn c_sanitize() -> String {
    let all: Vec<&str> = sanitize().split(',').filter(|n| *n != "owner").collect();
    all.join(",")
}

/// `--sanitize owner`: every value knows whose it is (runtime/runtime.c).
fn owner_checks() -> bool {
    sanitize().split(',').any(|n| n == "owner")
}

/// Checks a `--sanitize` list and puts it in a fixed order (so the same
/// sanitizers share one cached runtime).
fn sanitizers(list: &str) -> String {
    let mut on = [false; 4];
    const NAMES: [&str; 4] = ["address", "owner", "thread", "undefined"];
    for name in list.split(',').map(str::trim) {
        match NAMES.iter().position(|n| *n == name) {
            Some(i) => on[i] = true,
            None => mistyped(format!(
                "there is no sanitizer `{name}`: the sanitizers are address (memory errors), owner (a value touched by the wrong process), thread (data races) and undefined (undefined behavior), as in `--sanitize address,undefined`"
            )),
        }
    }
    if on[0] && on[2] {
        mistyped("`address` and `thread` can't be in one program (each replaces the other's memory allocator): run them one after the other, `--sanitize address` then `--sanitize thread`");
    }
    NAMES
        .iter()
        .zip(on)
        .filter(|(_, o)| *o)
        .map(|(n, _)| *n)
        .collect::<Vec<_>>()
        .join(",")
}

/// Assemble and link `asm` with the runtime into the executable `out`.
/// Flags for compiling the runtime's C: unused functions are dropped per
/// section on Linux (macOS drops them per symbol with -dead_strip).
fn runtime_cflags() -> &'static [&'static str] {
    if target::x86_64() {
        // Frame pointers kept: a panic walks the frames from C back into the
        // process (bx_crash), and on x86-64 GCC otherwise uses rbp freely.
        &[
            "-O2",
            "-D_GNU_SOURCE",
            "-ffunction-sections",
            "-fdata-sections",
            "-fno-omit-frame-pointer",
        ]
    } else if target::linux() {
        &[
            "-O2",
            "-D_GNU_SOURCE",
            "-ffunction-sections",
            "-fdata-sections",
        ]
    } else {
        &["-O2"]
    }
}

/// The runtime, compiled. It only changes when BinX does, so it is compiled
/// once and kept in `~/.binx/cache/runtime-<hash>`: every build after the
/// first only links. The hash covers the runtime's source, the flags and
/// the C compiler's version, so a change in any of them compiles it again.
/// If the cache can't be written, it is compiled into `scratch` instead.
fn runtime_objects(scratch: &Path, profiling: bool) -> Vec<PathBuf> {
    // `binx profile` gets its own runtime, which samples allocations.
    let mut cflags: Vec<String> = runtime_cflags().iter().map(|f| f.to_string()).collect();
    if profiling {
        cflags.push("-DBX_PROFILING".to_string());
    }
    // os.binx_version()
    cflags.push(format!("-DBX_BINX_VERSION=\"{VERSION}\""));
    if !sanitize().is_empty() {
        if !c_sanitize().is_empty() {
            cflags.push(format!("-fsanitize={}", c_sanitize()));
        }
        if owner_checks() {
            cflags.push("-DBX_OWNER".to_string());
        }
        cflags.push("-fno-omit-frame-pointer".to_string());
        cflags.push("-g".to_string());
    }
    // ci/coverage.sh: the runtime with clang's coverage counters, to see
    // which of its lines the tests run (its own cache, by these flags).
    if runtime_coverage() {
        for f in [
            "-fprofile-instr-generate",
            "-fcoverage-mapping",
            "-DBX_RUNTIME_COVERAGE",
        ] {
            cflags.push(f.to_string());
        }
        // Its counters are written by every core: the race detector would
        // report them, and not only what BinX itself does.
        if c_sanitize().contains("thread") {
            cflags.push("-fprofile-update=atomic".to_string());
        }
    }
    let cc_version = c_compiler_id();
    let mut h = sha256::Sha256::new();
    for (name, text) in runtime_files() {
        h.update(name.as_bytes());
        h.update(text.as_bytes());
    }
    h.update(cflags.join(" ").as_bytes());
    h.update(&cc_version);
    let key = h.hex();
    let objects = |dir: &Path| -> Vec<PathBuf> {
        runtime_files()
            .into_iter()
            .filter(|(n, _)| !n.ends_with(".h"))
            .map(|(n, _)| dir.join(n).with_extension("o"))
            .collect()
    };
    let cache = pkg::home()
        .join("cache")
        .join(format!("runtime-{}", &key[..16]));
    if objects(&cache).iter().all(|o| o.is_file()) {
        return objects(&cache);
    }
    // (The first thing a new user sees: seconds without a word look like a hang.)
    if env::var("BINX_STILL_AFTER").map_or(true, |v| v != "0") {
        eprintln!("binx: compiling its runtime, once per version: the first build takes some seconds, the next ones are quick");
    }
    let _w = waiting::on("compiling BinX's runtime (once per version)");
    // Compile into a fresh folder, then move it into place in one step, so
    // two builds at once never see a half-written cache.
    let fresh = pkg::home().join("cache").join(format!(
        "tmp-{}-{}",
        std::process::id(),
        scratch.file_name().and_then(|n| n.to_str()).unwrap_or("x")
    ));
    let dir = if fs::create_dir_all(&fresh).is_ok() {
        fresh.clone()
    } else {
        scratch.to_path_buf()
    };
    let mut jobs = Vec::new();
    for (name, text) in runtime_files() {
        let p = dir.join(name);
        let text = if target::linux() && name == "switch.s" {
            target::elf_asm(text)
        } else {
            text.to_string()
        };
        fs::write(&p, text).unwrap_or_else(|e| fail(format!("cannot write runtime: {e}")));
        if !name.ends_with(".h") {
            let mut cmd = c_compiler();
            let child = cmd
                .args(&cflags)
                .arg("-c")
                .arg("-o")
                .arg(p.with_extension("o"))
                .arg(&p)
                .spawn()
                .unwrap_or_else(|e| fail(cannot_run_cc(&cmd, &e)));
            jobs.push(child);
        }
    }
    for mut j in jobs {
        let ended = j.wait().ok();
        if !ended.is_some_and(|s| s.success()) {
            fail(cc_failed("compiling the runtime", ended, &dir));
        }
    }
    if dir == fresh {
        match fs::rename(&fresh, &cache) {
            Ok(()) => return objects(&cache),
            // Another build got there first: theirs is the same.
            Err(_) if objects(&cache).iter().all(|o| o.is_file()) => {
                let _ = fs::remove_dir_all(&fresh);
                return objects(&cache);
            }
            Err(_) => {}
        }
    }
    objects(&dir)
}

/// Leaves out the functions `main` can't reach: the standard library and
/// packages hold many a program never calls, and some bring C code with them
/// (TLS). Reached: what `main` calls, spawns or passes as a value, and so on.
fn reachable_only(prog: &mut ast::Program, chk: &check::Checked) {
    let main = |f: &ast::Func| f.module.is_empty() && f.name == "main";
    let Some(main) = prog.funcs.iter().position(main) else {
        return;
    };
    let live = reachable(prog, chk, vec![main]);
    let mut i = 0;
    prog.funcs.retain(|_| {
        i += 1;
        live[i - 1]
    });
}

/// For each function, whether those of `from` reach it.
fn reachable(prog: &ast::Program, chk: &check::Checked, from: Vec<usize>) -> Vec<bool> {
    let by_sym: HashMap<String, usize> = prog
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (check::symbol(&f.module, &f.name, f.is_extern), i))
        .collect();
    let mut live = vec![false; prog.funcs.len()];
    let mut todo = from;
    while let Some(i) = todo.pop() {
        if live[i] {
            continue;
        }
        live[i] = true;
        let mut found = Vec::new();
        ide::each_expr(&prog.funcs[i].body, &mut |e| {
            match chk.callees.get(e.id) {
                Some(Some(check::Callee::Func { sym, .. })) => found.push(sym.clone()),
                // The default values of the type it reads.
                Some(Some(check::Callee::JsonDecode(defaults))) => {
                    found.extend(defaults.iter().map(|d| d.sym.clone()));
                }
                _ => {}
            }
            if let Some(Some(sym)) = chk.fnrefs.get(e.id) {
                found.push(sym.clone());
            }
        });
        for sym in found {
            if let Some(&j) = by_sym.get(&sym) {
                if !live[j] {
                    todo.push(j);
                }
            }
        }
    }
    live
}

/// The TLS objects (mbedTLS and runtime/tls.c), compiled once per machine
/// and kept in ~/.binx/cache like the runtime's.
fn tls_objects(scratch: &Path) -> Vec<PathBuf> {
    let files: Vec<(&str, &str)> = MBEDTLS.iter().chain(TLS_GLUE).copied().collect();
    let mut flags: Vec<&str> = runtime_cflags().to_vec();
    flags.extend([
        "-Imbedtls/include",
        "-Imbedtls/library",
        "-Imonocypher",
        "-Iaead/include",
        "-I.",
        "-DBORINGSSL_PREFIX=bx",
        "-DMBEDTLS_USER_CONFIG_FILE=\"tls_config.h\"",
        "-DMLK_CONFIG_FILE=\"mlkem_config.h\"",
        "-DMLD_CONFIG_FILE=\"mldsa_config.h\"",
        "-w", // mbedTLS's code, not ours: its warnings aren't ours to fix
    ]);
    if target::x86_64() {
        // Its AVX2 code goes in, and is used where the processor has it (see
        // mlkem_config.h). It is assembly: the C around it stays plain.
        flags.extend(["-DMLK_SYS_X86_64_AVX2", "-DMLD_SYS_X86_64_AVX2"]);
    }
    cached_objects("tls", &files, &flags, scratch)
}

/// The objects of a package's C code and of the glue between it and BinX
/// (src/native.rs). Everything is compiled from a copy of the folder `c/`:
/// the files binx.lock's checksum covers, and no others next to them.
fn native_objects(lib: &native::Library, scratch: &Path) -> Vec<PathBuf> {
    let who = lib.shown();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, path) in native::files(&lib.dir).unwrap_or_else(|e| fail(e)) {
        let data = fs::read(&path)
            .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", path.display())));
        files.push((name, data));
    }
    if !files.iter().any(|(n, _)| n.ends_with(".c")) {
        fail(format!(
            "there is no .c file in {}",
            lib.dir.join(native::FOLDER).display()
        ));
    }
    let bx = |n: &str| {
        let text = RUNTIME.iter().find(|(f, _)| *f == n).expect("in RUNTIME").1;
        (format!("binx/{n}"), text.as_bytes().to_vec())
    };
    files.push(("binx/binx.h".into(), native::header(lib).into_bytes()));
    files.push(bx("bx.h"));
    files.push(bx("native_glue.h"));
    files.push(("binx/glue.c".into(), native::glue(lib).into_bytes()));

    let mut flags: Vec<String> = runtime_cflags().iter().map(|f| f.to_string()).collect();
    flags.extend(["-Ic", "-Ibinx", "-fstack-protector-strong"].map(String::from));
    flags.extend(lib.settings.defines.iter().map(|d| format!("-D{d}")));
    if !c_sanitize().is_empty() {
        flags.push(format!("-fsanitize={}", c_sanitize()));
        flags.extend(["-fno-omit-frame-pointer", "-g"].map(String::from));
    }

    let mut h = sha256::Sha256::new();
    for (name, data) in &files {
        h.update(name.as_bytes());
        h.update(&[0]);
        h.update(&(data.len() as u64).to_be_bytes());
        h.update(data);
    }
    h.update(flags.join(" ").as_bytes());
    h.update(&c_compiler_id());
    let label = format!("c-{}", &h.hex()[..24]);
    let sources: Vec<&str> = files
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| n.ends_with(".c"))
        .collect();
    let objects = |dir: &Path| -> Vec<PathBuf> {
        sources.iter().map(|n| dir.join(format!("{n}.o"))).collect()
    };
    let cache = pkg::home().join("cache").join(&label);
    if objects(&cache).iter().all(|o| o.is_file()) {
        return objects(&cache);
    }

    let _w = waiting::on("compiling a package's C code (once per version)");
    let fresh = pkg::home().join("cache").join(format!(
        "tmp-{label}-{}-{}",
        std::process::id(),
        scratch.file_name().and_then(|n| n.to_str()).unwrap_or("x")
    ));
    let dir = if fs::create_dir_all(&fresh).is_ok() {
        fresh.clone()
    } else {
        scratch.join(&label)
    };
    for (name, data) in &files {
        let p = dir.join(name);
        let _ = fs::create_dir_all(p.parent().expect("in a folder"));
        fs::write(&p, data).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
    }
    let width = std::thread::available_parallelism().map_or(4, |n| n.get());
    for batch in sources.chunks(width) {
        let jobs: Vec<_> = batch
            .iter()
            .map(|n| {
                let mut cmd = c_compiler();
                cmd.current_dir(&dir)
                    .args(&flags)
                    .arg("-c")
                    .arg("-o")
                    .arg(format!("{n}.o"))
                    .arg(n)
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap_or_else(|e| fail(cannot_run_cc(&cmd, &e)))
            })
            .collect();
        for j in jobs {
            let out = j.wait_with_output();
            // Its warnings are its author's to read; an error is said whole.
            if let Some(said) = out.as_ref().map_or(Some(String::new()), |o| {
                (!o.status.success()).then(|| String::from_utf8_lossy(&o.stderr).into_owned())
            }) {
                let _ = fs::remove_dir_all(&fresh);
                eprint!("{said}");
                fail(format!("the C code of {who} doesn't compile (above). If it's about `binx.h`, a function in C and its `extern fn` don't agree"));
            }
        }
    }
    if dir == fresh {
        match fs::rename(&fresh, &cache) {
            Ok(()) => return objects(&cache),
            Err(_) if objects(&cache).iter().all(|o| o.is_file()) => {
                let _ = fs::remove_dir_all(&fresh);
                return objects(&cache);
            }
            Err(_) => {}
        }
    }
    objects(&dir)
}

/// SQLite's objects, for programs that use the `sqlite` module.
fn sqlite_objects(scratch: &Path) -> Vec<PathBuf> {
    let mut flags: Vec<&str> = runtime_cflags().to_vec();
    flags.extend([
        "-Isqlite",
        "-I.",
        // Safe defaults (sqlite.org/compile.html#recommended_compile_time_options)
        // and the extensions people expect: full-text search, R-trees,
        // JSON (built in), math functions.
        "-DSQLITE_THREADSAFE=1",
        "-DSQLITE_DQS=0",
        "-DSQLITE_DEFAULT_MEMSTATUS=0",
        "-DSQLITE_DEFAULT_WAL_SYNCHRONOUS=1",
        "-DSQLITE_LIKE_DOESNT_MATCH_BLOBS",
        "-DSQLITE_OMIT_DEPRECATED",
        "-DSQLITE_OMIT_LOAD_EXTENSION",
        "-DSQLITE_OMIT_SHARED_CACHE",
        "-DSQLITE_USE_ALLOCA",
        "-DSQLITE_ENABLE_FTS5",
        "-DSQLITE_ENABLE_RTREE",
        "-DSQLITE_ENABLE_MATH_FUNCTIONS",
        "-DSQLITE_ENABLE_PREUPDATE_HOOK",
        "-DSQLITE_USE_URI=1",
        "-w", // SQLite's code, not ours: its warnings aren't ours to fix
    ]);
    cached_objects("sqlite", SQLITE, &flags, scratch)
}

/// Whether a file of `cached_objects` is compiled by itself. The files of
/// mlkem-native and mldsa-native aren't: runtime/mlkem/mlkem.c and
/// mlkem_asm.S include them (and the same for mldsa).
fn compiled_alone(name: &str) -> bool {
    let whole = [
        "mlkem/mlkem.c",
        "mlkem/mlkem_asm.S",
        "mldsa/mldsa.c",
        "mldsa/mldsa_asm.S",
    ];
    let part = name.starts_with("mlkem/") || name.starts_with("mldsa/");
    // Assembler: the files for other systems come out empty. Those of
    // x25519/s2n are included by x25519/*.S.
    let own = name.starts_with("aead/") || name.starts_with("x25519/");
    let assembler = own && !name.starts_with("x25519/s2n/") && name.ends_with(".S");
    whole.contains(&name) || assembler || (!part && name.ends_with(".c"))
}

/// Compiles the source files of `files` (written out with their folders,
/// headers included) with `flags`, in that folder, and keeps the objects in
/// ~/.binx/cache/<label>-<hash of everything>, made once.
fn cached_objects(
    label: &str,
    files: &[(&str, &str)],
    flags: &[&str],
    scratch: &Path,
) -> Vec<PathBuf> {
    let cc_version = c_compiler_id();
    let mut h = sha256::Sha256::new();
    for (name, text) in files {
        h.update(name.as_bytes());
        h.update(text.as_bytes());
    }
    h.update(flags.join(" ").as_bytes());
    h.update(&cc_version);
    let key = h.hex();
    let objects = |dir: &Path| -> Vec<PathBuf> {
        files
            .iter()
            .filter(|(n, _)| compiled_alone(n))
            .map(|(n, _)| dir.join(n).with_extension("o"))
            .collect()
    };
    let cache = pkg::home()
        .join("cache")
        .join(format!("{label}-{}", &key[..16]));
    if objects(&cache).iter().all(|o| o.is_file()) {
        return objects(&cache);
    }
    let fresh = pkg::home().join("cache").join(format!(
        "tmp-{label}-{}-{}",
        std::process::id(),
        scratch.file_name().and_then(|n| n.to_str()).unwrap_or("x")
    ));
    let dir = if fs::create_dir_all(&fresh).is_ok() {
        fresh.clone()
    } else {
        scratch.join(label)
    };
    for (name, text) in files {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&p, text).unwrap_or_else(|e| fail(format!("cannot write {label} sources: {e}")));
    }
    // A few compilers at a time per core, not hundreds at once.
    let width = std::thread::available_parallelism().map_or(4, |n| n.get() * 2);
    let sources: Vec<&str> = files
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| compiled_alone(n))
        .collect();
    for batch in sources.chunks(width) {
        let jobs: Vec<_> = batch
            .iter()
            .map(|n| {
                let mut cmd = c_compiler();
                cmd.current_dir(&dir)
                    .args(flags)
                    .arg("-c")
                    .arg("-o")
                    .arg(Path::new(n).with_extension("o"))
                    .arg(n)
                    .spawn()
                    .unwrap_or_else(|e| fail(cannot_run_cc(&cmd, &e)))
            })
            .collect();
        for mut j in jobs {
            if !j.wait().is_ok_and(|s| s.success()) {
                fail(format!("compiling the {label} library failed (this is a compiler bug; please report it)"));
            }
        }
    }
    if dir == fresh {
        match fs::rename(&fresh, &cache) {
            Ok(()) => return objects(&cache),
            Err(_) if objects(&cache).iter().all(|o| o.is_file()) => {
                let _ = fs::remove_dir_all(&fresh);
                return objects(&cache);
            }
            Err(_) => {}
        }
    }
    objects(&dir)
}

/// The newest glibc version an executable asks for, from the `GLIBC_2.xx`
/// version names its dynamic section lists (the loader checks these).
fn glibc_needed(bytes: &[u8]) -> Option<(u32, u32)> {
    let pat = b"GLIBC_";
    let mut best = None;
    let mut i = 0;
    while let Some(off) = bytes[i..].windows(pat.len()).position(|w| w == pat) {
        let start = i + off + pat.len();
        let end = bytes[start..]
            .iter()
            .position(|&c| !(c.is_ascii_digit() || c == b'.'))
            .map_or(bytes.len(), |n| start + n);
        let text = std::str::from_utf8(&bytes[start..end]).unwrap_or("");
        let mut parts = text.split('.').map(|p| p.parse::<u32>());
        if let (Some(Ok(major)), Some(Ok(minor))) = (parts.next(), parts.next()) {
            best = best.max(Some((major, minor)));
        }
        i = start;
    }
    best
}

/// The note `binx build --system-libc` prints on Linux: which glibc the
/// program needs and where it won't run, so a server mismatch is found
/// before deploying (the loader's own error can't be changed).
fn system_libc_note(bytes: &[u8]) -> String {
    // The first release of common distributions that ships each glibc.
    const DISTROS: &[((u32, u32), &str)] = &[
        ((2, 17), "RHEL 7"),
        ((2, 28), "Debian 10"),
        ((2, 28), "RHEL 8"),
        ((2, 31), "Ubuntu 20.04"),
        ((2, 31), "Debian 11"),
        ((2, 34), "RHEL 9"),
        ((2, 35), "Ubuntu 22.04"),
        ((2, 36), "Debian 12"),
        ((2, 39), "Ubuntu 24.04"),
    ];
    let tail = "         It will not run on Alpine or in scratch/distroless containers.\n         Leave out --system-libc for a program that runs on any Linux.";
    match glibc_needed(bytes) {
        Some((major, minor)) => {
            let ok: Vec<&str> = DISTROS
                .iter()
                .filter(|(v, _)| *v >= (major, minor))
                .map(|(_, name)| *name)
                .take(3)
                .collect();
            let examples = if ok.is_empty() {
                "a recent Linux".to_string()
            } else {
                format!("{} or later", ok.join(", "))
            };
            format!(
                "note: built with --system-libc: this program needs glibc {major}.{minor} or newer\n         (for example {examples}).\n{tail}"
            )
        }
        None => format!(
            "note: built with --system-libc: this program needs the system's glibc.\n{tail}"
        ),
    }
}

/// Where `binx build` writes the program: never over its own code, and only
/// where it can. Said before compiling, and not by the linker.
fn check_output(out: &Path, file: &Path) {
    if out.exists() && real(out) == real(file) {
        fail(format!(
            "the program would be written over its own code, `{}`: give it another name, like `binx build {} -o {}`",
            file.display(),
            file.display(),
            out.with_extension("out").display()
        ));
    }
    if out.extension().is_some_and(|x| x == "bx") {
        fail(format!(
            "`{}` is the name of a file with BinX code, and the program would be written over it: leave `.bx` out of the name after `-o`",
            out.display()
        ));
    }
    if !out.exists() {
        // (`-o build/app` creates `build/` if needed.)
        if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)
                .unwrap_or_else(|e| fail(format!("cannot create {}: {e}", dir.display())));
        }
        let made = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out);
        if let Err(e) = made {
            fail(format!(
                "cannot write the program to `{}`: {e}",
                out.display()
            ));
        }
        let _ = fs::remove_file(out);
    }
}

fn link(prog: &Compiled, out: &Path) {
    if target::x86_64() && !target::linux() {
        fail("BinX builds for Intel and AMD processors on Linux only, so far (macOS on Intel is on the roadmap)");
    }
    let _w = waiting::on("compiling and linking the program");
    let dir = temp_dir();
    // Apart, and then to its place: when that fails, the program that was there is
    // still whole. (With its own name: on macOS its signature has it.)
    let made = dir.join("made");
    let made = match out.file_name() {
        Some(name) => made.join(name),
        None => made.join("program"),
    };
    fs::create_dir_all(made.parent().unwrap_or(&dir))
        .unwrap_or_else(|e| fail(format!("cannot create {}: {e}", dir.display())));
    let asm_path = dir.join("program.s");
    let asm = if target::x86_64() {
        x86::translate(&prog.asm)
    } else if target::linux() {
        target::elf_asm(&prog.asm)
    } else {
        prog.asm.clone()
    };
    let asm = asm + &report::note_asm(&report::build_note(&prog.flags));
    fs::write(&asm_path, asm).unwrap_or_else(|e| fail(format!("cannot write assembly: {e}")));
    let kit = kits::active();
    if kit.is_some() && !sanitize().is_empty() {
        fail("`--sanitize` builds for this computer only: a sanitizer's runtime comes from the C compiler here, not from a target kit. Build with `--sanitize` without `--target`, and test on the system you're building for");
    }
    let mut cmd = match kit {
        None => {
            let mut c = Command::new(cc());
            c.arg("-O2");
            if runtime_coverage() {
                c.arg("-fprofile-instr-generate");
            }
            if !c_sanitize().is_empty() {
                c.arg(format!("-fsanitize={}", c_sanitize()));
            }
            if target::linux() {
                // Assembled first, to a fixed name: in one step, cc picks a
                // random temporary name for the object file, which the
                // linker records in the program, so two builds of the same
                // code would differ (tests/reproducible.rs).
                let obj = dir.join("program.o");
                let mut asm = Command::new(cc());
                asm.args(["-c", "-o"]).arg(&obj).arg(&asm_path);
                match asm.status() {
                    Ok(st) if st.success() => {}
                    Ok(st) => fail(cc_failed("assembling the program", Some(st), &dir)),
                    Err(e) => fail(cannot_run_cc(&asm, &e)),
                }
                c.arg("-Wl,--gc-sections");
                c.arg("-o").arg(&made).arg(&obj);
            } else {
                c.args(["-Wno-override-module", "-Wl,-dead_strip"]);
                c.arg("-o").arg(&made).arg(&asm_path);
            }
            c
        }
        // For another system: clang assembles, the kit's linker links
        // with the kit's C library (always built in).
        Some(k) => {
            let obj = dir.join("program.o");
            let ok = c_compiler()
                .args(["-c", "-o"])
                .arg(&obj)
                .arg(&asm_path)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                fail(format!("assembling the program for {} failed (this is a compiler bug; please report it)", target::get().name()));
            }
            let lib = k.sysroot.join("lib");
            let mut c = Command::new(&k.linker);
            c.args(["-static", "--gc-sections", "-o"])
                .arg(&made)
                .arg(lib.join("crt1.o"))
                .arg(lib.join("crti.o"))
                .arg(&obj);
            c
        }
    };
    // For compiler work: link a hand-edited copy of the IR (from
    // `--emit-asm`) instead, to try an idea before teaching it to the
    // compiler. See docs/development.md.
    let edited = env::var("BINX_IR_FILE").ok().map(|f| {
        vec![fs::read_to_string(&f)
            .unwrap_or_else(|e| fail(format!("BINX_IR_FILE: cannot read {f}: {e}")))]
    });
    let pieces = edited.as_ref().unwrap_or(&prog.ir);
    if !pieces.is_empty() {
        let Some(clang) = ir_compiler() else {
            fail("compute functions need clang to compile (this is a compiler bug: they should have been left out)");
        };
        let run = || match kit {
            Some(_) => c_compiler(),
            None => Command::new(&clang),
        };
        cmd.args(units::objects(
            pieces,
            &dir,
            &units::Clang {
                shown: clang.display().to_string(),
                command: &run,
                id: compiler_id(run()),
            },
        ));
    }
    cmd.args(runtime_objects(&dir, prog.profiling));
    // mbedTLS only for programs that use it: std/tls.bx calls `bx_ssl_*`,
    // std/crypto.bx and std/base64.bx call `bx_crypto_*`.
    if prog.asm.contains("bx_ssl_") || prog.asm.contains("bx_crypto_") {
        cmd.args(tls_objects(&dir));
        // macOS: the trusted certificate authorities come from the Keychain.
        if kit.is_none() && !target::linux() {
            cmd.args(["-framework", "Security", "-framework", "CoreFoundation"]);
        }
    }
    if prog.asm.contains("bx_sqlite_") {
        cmd.args(sqlite_objects(&dir));
    }
    // A package's C, when the program calls some of it.
    let natives: Vec<&native::Library> = prog
        .natives
        .iter()
        .filter(|l| {
            l.funcs
                .iter()
                .any(|f| prog.asm.contains(&native::symbol(&f.module, &f.name)))
        })
        .collect();
    for l in &natives {
        cmd.args(native_objects(l, &dir));
    }
    for name in natives.iter().flat_map(|l| &l.settings.libraries) {
        if kit.is_some() {
            fail(format!("the C code of this program uses the library {name} of the system it runs on, so it can only be built there: build it on that system, without `--target`"));
        }
        cmd.arg(format!("-l{name}"));
    }
    if kit.is_none() && !target::linux() {
        for name in natives.iter().flat_map(|l| &l.settings.frameworks) {
            cmd.args(["-framework", name]);
        }
    }
    if let Some(k) = kit {
        let lib = k.sysroot.join("lib");
        cmd.arg("--start-group")
            .arg(lib.join("libc.a"))
            .arg(lib.join("libclang_rt.builtins.a"))
            .arg("--end-group")
            .arg(lib.join("crtn.o"));
    } else if target::linux() {
        cmd.args(["-lm", "-lpthread"]); // after the files that use them
        if prog.static_link {
            // One self-contained file: no C library needed where it runs
            // (Alpine, `scratch` containers, any Linux version).
            cmd.arg("-static");
        }
    }
    // A package's C may call what a program in one file can't have: the linker
    // only warns.
    let one_file = target::linux() && prog.static_link && kit.is_none() && !natives.is_empty();
    if one_file {
        cmd.env("LC_ALL", "C").stderr(std::process::Stdio::piped());
    }
    let done = cmd
        .spawn()
        .and_then(|child| child.wait_with_output())
        .unwrap_or_else(|e| {
            fail(format!(
                "cannot run the linker {:?}: {e}",
                cmd.get_program()
            ))
        });
    let status = done.status;
    let said = String::from_utf8_lossy(&done.stderr);
    let system = native::needs_the_system(&said);
    let full = !status.success() && disk_is_full(&dir);
    let moved = if status.success() && system.is_none() {
        put_program(&made, out)
    } else {
        Ok(())
    };
    let _ = fs::remove_dir_all(&dir);
    if let Some(call) = system {
        let list: Vec<String> = natives.iter().map(|l| l.shown()).collect();
        fail(format!(
            "the C code of {} calls `{call}`, which loads parts of the system's C library while the program runs. BinX makes programs of one file on Linux, and there it can crash\n  help: do it another way in the C (the names of users are in /etc/passwd, for example); or build with `--system-libc`, for a program that needs the system's library where it runs",
            list.join(" and ")
        ));
    }
    eprint!("{said}");
    if full {
        fail(format!(
            "the disk is full: there's no room in {} to put the program together",
            env::temp_dir().display()
        ));
    }
    if let Err(e) = moved {
        fail(format!(
            "cannot write the program to `{}`: {e}",
            out.display()
        ));
    }
    if !status.success() && !natives.is_empty() {
        let list: Vec<String> = natives.iter().map(|l| l.shown()).collect();
        fail(format!(
            "linking the C code of {} failed\n  help: every `extern fn` needs a C function of the same name in the folder `c`, in a file with `#include \"binx.h\"`; two packages can't bring the same C library; a library of the system goes in binx.json: \"c\": {{\"libraries\": [\"z\"]}}",
            list.join(" and ")
        ));
    }
    if !status.success() {
        fail(cc_failed(
            "assembling/linking",
            Some(status),
            &env::temp_dir(),
        ));
    }
}

/// The finished program goes to `out`, in the place of one that's there.
fn put_program(made: &Path, out: &Path) -> std::io::Result<()> {
    let out = fs::canonicalize(out).unwrap_or_else(|_| out.to_path_buf());
    if fs::metadata(&out).is_ok_and(|m| !m.is_file()) {
        // `-o /dev/null`
        return fs::copy(made, &out).map(|_| ());
    }
    if fs::rename(made, &out).is_ok() {
        return Ok(());
    }
    // On another disk.
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    let part = out.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let done = fs::copy(made, &part).and_then(|_| fs::rename(&part, &out));
    let Err(e) = done else { return Ok(()) };
    let _ = fs::remove_file(&part);
    if in_place(&e) && out.exists() {
        return write_over(&out, &fs::read(made)?);
    }
    Err(e)
}

/// Whether nothing more fits beside `dir`: what a linker says then is not clear.
fn disk_is_full(dir: &Path) -> bool {
    let try_it = dir.join("room");
    let full = fs::write(&try_it, vec![1; 4 << 20])
        .is_err_and(|e| e.kind() == std::io::ErrorKind::StorageFull);
    let _ = fs::remove_file(&try_it);
    full
}

/// The compiler follows the nesting of the code, one call inside another,
/// and `parser::MAX_DEPTH` levels need more stack than a program starts
/// with. It's only an address range: memory is used as the stack grows.
fn main() {
    for mb in [1024, 256, 64] {
        let work = std::thread::Builder::new()
            .name("main".to_string())
            .stack_size(mb << 20)
            .spawn(work);
        if let Ok(work) = work {
            // A panic already said what happened.
            if work.join().is_err() {
                exit(101);
            }
            return;
        }
    }
    work()
}

fn work() {
    // `--profile rust` is taken as `--profile=rust`.
    let mut args: Vec<String> = Vec::new();
    // Bytes that aren't UTF-8 become U+FFFD, as in `os.args()`.
    let mut raw = env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    // `--offline` is binx's until the program file: after it, arguments
    // are the program's.
    let mut seen_file = false;
    while let Some(a) = raw.next() {
        if a == "--offline" && !seen_file {
            pkg::set_offline();
        } else if a == "--target" {
            match raw.next() {
                Some(t) if !t.starts_with('-') => args.push(format!("--target={t}")),
                _ => mistyped("`--target` needs a system: linux-arm64 or linux-x86_64 (`binx build --target linux-x86_64 app.bx`)"),
            }
        } else if a == "--sanitize" {
            match raw.next() {
                Some(p) if !p.starts_with('-') => args.push(format!("--sanitize={p}")),
                _ => mistyped("`--sanitize` needs a sanitizer: address, owner, thread or undefined (`binx test --sanitize address`)"),
            }
        } else if a == "--profile" {
            match raw.next() {
                Some(p) if !p.starts_with('-') => args.push(format!("--profile={p}")),
                _ => mistyped(format!(
                    "`--profile` needs a profile: {} (`binx build --profile rust app.bx`)",
                    pkg::profile_list()
                )),
            }
        } else {
            seen_file |= a.ends_with(".bx") || a == "--";
            args.push(a);
        }
    }
    let Some(cmd) = args.first() else { usage() };
    if matches!(
        cmd.as_str(),
        "build" | "run" | "check" | "test" | "fmt" | "upgrade" | "init" | "add" | "update"
    ) {
        update::notice();
    }
    // `binx build --help`: one page tells about them all.
    if matches!(args.get(1).map(String::as_str), Some("--help" | "-h"))
        && !matches!(cmd.as_str(), "tags" | "top" | "guard")
    {
        println!("{}", help_text());
        return;
    }
    match cmd.as_str() {
        "self-update" => update::self_update(&args[1..]),
        "report" => report::run(&args[1..]),
        "protoc" => protoc::run(&args[1..]),
        "explain" => explain::run(&args[1..]),
        "repl" => repl::run(&args[1..]),
        "__update-check" => update::background_check(),
        "--help" | "-h" | "help" => print!("{}\n", help_text()),
        "--version" | "-V" | "version" => {
            println!(
                "binx {VERSION} (edition{} {})",
                if edition::EDITIONS.len() == 1 {
                    ""
                } else {
                    "s"
                },
                edition::EDITIONS.join(", ")
            )
        }
        "upgrade" => upgrade::upgrade_cmd(&args[1..]),
        "lsp" => lsp::serve(&args[1..]),
        "mcp" => mcp::serve(&args[1..]),
        "tags" => tags::cmd(&args[1..]),
        "top" => top::top_cmd(&args[1..]),
        "guard" => guard::guard_cmd(&args[1..]),
        "skills" => skills::command(&args[1..]),
        "check" => {
            let mut fix = false;
            let mut yes = false;
            let mut file = None;
            let mut show_failures = false;
            let mut show_permissions = false;
            let mut strict = false;
            let mut since = None;
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--fix" => fix = true,
                    "--yes" | "-y" => yes = true,
                    "--failures" => show_failures = true,
                    "--permissions" => show_permissions = true,
                    "--strict" => strict = true,
                    "--critical" => critical::ask(),
                    "--since" => match it.next() {
                        Some(r) => since = Some(r.clone()),
                        None => mistyped("`--since` needs a git revision: `binx check --failures --since v1.2 main.bx`"),
                    },
                    _ if file.is_none() && !a.starts_with('-') => file = Some(PathBuf::from(a)),
                    _ => usage(),
                }
            }
            let file = file.unwrap_or_else(|| usage());
            if (strict || since.is_some()) && !show_failures {
                mistyped("`--strict` and `--since` go with `--failures`: `binx check --failures --strict main.bx`");
            }
            if show_permissions {
                if show_failures || fix {
                    mistyped("`--permissions` goes alone: `binx check --permissions main.bx`");
                }
                let (entry, edits) = check_entry(&file);
                let l = load(&entry, &edits);
                permissions_report(&l);
                enforce_rules(&l);
            } else if show_failures {
                failures_cmd(&file, strict, since.as_deref());
            } else if fix {
                check_fix(&file, yes);
            } else {
                let (entry, edits) = check_entry(&file);
                let mut l = load(&entry, &edits);
                // The wrapper's `import` of the module is not the module's
                // business: only the module's own unused code counts.
                if entry != file {
                    let wrapper = entry.display().to_string();
                    l.unused
                        .retain(|u| l.sm.file_line(u.diag.span.start).0 != wrapper);
                }
                print_settings(&l, false, l.profile, false);
                enforce_rules(&l);
                if !l.unused.is_empty() {
                    report_unused(&l, &file);
                }
                match l.critical {
                    Some(_) => {
                        eprintln!("ok: {}, by the rules for critical programs", file.display())
                    }
                    None => eprintln!("ok: {}", file.display()),
                }
            }
        }
        "fmt" => fmt_cmd(&args[1..]),
        "test" => testrun::test_cmd(&args[1..]),
        "bench" => bench::bench_cmd(&args[1..]),
        "profile" => profile::profile_cmd(&args[1..]),
        "packages" => {
            if let Err(e) = pkg::packages(&args[1..]) {
                fail(e);
            }
        }
        "vendor" => {
            if let Err(e) = pkg::vendor(&args[1..]) {
                fail(e);
            }
        }
        "toolchain" => kits::command(&args[1..]),
        "task" => task::command(&args[1..]),
        "audit" => audit::command(&args[1..]),
        "sbom" => sbom::command(&args[1..]),
        "sign" => {
            if let Err(e) = signing::sign_cmd(&args[1..]) {
                fail(e);
            }
        }
        "verify" => {
            if let Err(e) = pkg::verify(&args[1..]) {
                fail(e);
            }
        }
        "outdated" | "deps" | "why" => {
            let rest = &args[1..];
            let r = match args[0].as_str() {
                "outdated" => pkg::outdated(rest),
                "deps" => pkg::deps(rest),
                _ => pkg::why(rest),
            };
            if let Err(e) = r {
                fail(e);
            }
        }
        "new" => {
            if let Err(e) = new::run(&args[1..]) {
                fail(e)
            }
        }
        "init" | "add" | "allow" | "install" | "remove" | "update" => {
            let rest = &args[1..];
            let r = match args[0].as_str() {
                "init" => pkg::init(rest),
                "add" => pkg::add(rest),
                "allow" => pkg::allow(rest),
                "install" => pkg::install(rest),
                "remove" => pkg::remove(rest),
                _ => pkg::update(rest),
            };
            if let Err(e) = r {
                fail(e);
            }
        }
        // Runs a program with the playground's interpreter (for testing it
        // against the native compiler); not in the usage text.
        "interp" => interp_cmd(&args[1..]),
        // For `binx run --watch`: build as `binx run` would, to this file.
        "__build-run" => {
            let mut opts = Opts {
                top_default: true,
                ..Opts::default()
            };
            let mut rest = &args[1..];
            while rest.first().is_some_and(|a| opts.take(a)) {
                rest = &rest[1..];
            }
            let [file, out] = rest else { usage() };
            let prog = compile(Path::new(file), opts);
            link(&prog, Path::new(out));
        }
        "build" => {
            let mut file = None;
            let mut out = None;
            let mut opts = Opts {
                release: true,
                top_default: true,
                ..Opts::default()
            };
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-o" => out = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
                    "--emit-asm" => opts.emit_asm = true,
                    _ if a.starts_with("--target=") => {
                        let name = &a["--target=".len()..];
                        let t = target::Target::parse(name).unwrap_or_else(|| {
                            mistyped(format!(
                                "there is no target `{name}`: the targets are {}",
                                target::ALL
                                    .iter()
                                    .map(|t| t.0)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ))
                        });
                        target::choose(t);
                    }
                    _ if opts.take(a) => {}
                    _ if a.starts_with("--") => mistyped(format!(
                        "`binx build` has no option `{a}`: `binx --help` lists them"
                    )),
                    _ if file.is_none() => file = Some(PathBuf::from(a)),
                    _ => usage(),
                }
            }
            let file = file.unwrap_or_else(|| usage());
            let named = out.is_some();
            let out = out.unwrap_or_else(|| PathBuf::from(file.file_stem().unwrap_or_default()));
            if out.is_dir() {
                let inside = out.join(file.file_stem().unwrap_or_default());
                let why = if named {
                    ""
                } else {
                    ", and the program would have its name"
                };
                fail(format!(
                    "`{}` is a folder{why}: name the program's file, like `binx build {} -o {}`",
                    out.display(),
                    file.display(),
                    inside.display()
                ));
            }
            check_output(&out, &file);
            // Settings that weaken safety are always shown, so a production
            // build made with them never goes unnoticed.
            let (unchecked, no_preempt) = (opts.unchecked, opts.no_preempt);
            if target::cross() {
                if opts.system_libc {
                    fail(format!("--system-libc needs the build to run on the Linux computer itself: a build for {} from here always builds the C library in", target::get().name()));
                }
                // Asks before downloading, if it must: before compiling.
                kits::active();
            }
            let prog = compile(&file, opts);
            clang_note();
            if opts.system_libc && !target::linux() {
                eprintln!("note: --system-libc changes only Linux builds: on macOS every program uses the system's C library (libSystem), which every Mac has");
            }
            if opts.like_c {
                eprintln!("note: built with --like-c: no overflow or bounds checks (overflow is undefined, as in C), no time slices, and fixed 8 MB stacks");
            } else if unchecked {
                eprintln!("note: built with --unchecked: integer overflow and list bounds are not checked in your code");
            }
            if no_preempt && !opts.like_c {
                eprintln!(
                    "note: built with --no-preempt: a busy process is not paused to let others run"
                );
            }
            if opts.emit_asm {
                let p = out.with_extension("s");
                let asm = if target::x86_64() {
                    x86::translate(&prog.asm)
                } else {
                    prog.asm.clone()
                };
                fs::write(&p, asm)
                    .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
                if let [ir] = &prog.ir[..] {
                    let p = out.with_extension("ll");
                    fs::write(&p, ir)
                        .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", p.display())));
                }
            }
            link(&prog, &out);
            if prog.uses_system_libc() {
                if let Ok(bytes) = fs::read(&out) {
                    eprintln!("{}", system_libc_note(&bytes));
                }
            }
        }
        "run" => {
            // `binx run [options] <file.bx> [program args...]`: options go
            // before the file; everything after it belongs to the program.
            let mut opts = Opts {
                top_default: true,
                ..Opts::default()
            };
            let mut rest = &args[1..];
            let mut watching = false;
            let mut typed: Vec<String> = Vec::new();
            while let Some(a) = rest.first() {
                if a == "--watch" {
                    watching = true;
                } else if opts.take(a) {
                    typed.push(a.clone());
                } else {
                    break;
                }
                rest = &rest[1..];
            }
            let file = PathBuf::from(rest.first().unwrap_or_else(|| usage()));
            if file.to_string_lossy().starts_with('-') && !file.exists() {
                usage();
            }
            let prog_args = &rest[1..];
            if watching {
                watch::run(&typed, &file, prog_args);
            }
            let prog = compile(&file, opts);
            let dir = temp_dir();
            let exe = dir.join("program");
            link(&prog, &exe);
            // Named after the file, so `binx top` shows `app`, not `program`.
            let name = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let code = run_child(&exe, &name, prog_args);
            let _ = fs::remove_dir_all(&dir);
            exit(code);
        }
        _ => usage(),
    }
}

/// The program `binx run` started, for the signal handler.
static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

extern "C" fn forward_signal(sig: i32) {
    let pid = CHILD.load(std::sync::atomic::Ordering::SeqCst);
    if pid > 0 {
        unsafe {
            kill(pid, sig);
        }
    }
}

extern "C" fn leave_to_program(_: i32) {}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

/*
  Runs `binx run`'s program and gives its exit code (128 + the signal, as
  a shell does, if a signal ended it).

  It stops with binx: a TERM sent to `binx run` (by `kill`, `docker stop`,
  systemd or a CI time limit) goes on to the program, which can then finish
  its work as it would on its own. INT, QUIT and HUP from the terminal
  reach the program directly (it shares the terminal), so binx only waits
  for it, instead of leaving it running, or passing them twice. The program
  also gets TERM if binx itself is killed outright (child.rs).
*/
fn run_child(exe: &Path, name: &str, args: &[String]) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    const SIGHUP: i32 = 1;
    const SIGINT: i32 = 2;
    const SIGQUIT: i32 = 3;
    const SIGTERM: i32 = 15;
    let mut cmd = Command::new(exe);
    cmd.arg0(name).args(args);
    child::ends_with_binx(&mut cmd, child::End::Asked);
    // Handlers, not "ignore": an ignored signal would stay ignored in the
    // program too.
    unsafe {
        signal(SIGTERM, forward_signal);
        signal(SIGINT, leave_to_program);
        signal(SIGQUIT, leave_to_program);
        signal(SIGHUP, leave_to_program);
    }
    let mut child = cmd.spawn().unwrap_or_else(|e| fail(cannot_start(exe, &e)));
    CHILD.store(child.id() as i32, std::sync::atomic::Ordering::SeqCst);
    let status = child.wait().unwrap_or_else(|e| fail(cannot_start(exe, &e)));
    match (status.code(), status.signal()) {
        (Some(c), _) => c,
        (None, Some(sig)) => 128 + sig,
        _ => 1,
    }
}

/// What `binx check` compiles for `file`. A program: the file itself. A
/// file without `fn main`: a test file gets the `main` that `binx test`
/// gives it; a module is imported by a small program kept in memory (next
/// to it, so its own imports resolve), so a module and the test files of a
/// package can be checked on their own.
/// A file of ours that imports the one to check, when that has no `main`.
const CHECK_WRAPPER: &str = "__binx_check__.bx";

fn check_entry(file: &Path) -> (PathBuf, HashMap<PathBuf, String>) {
    let Ok(src) = fs::read_to_string(file) else {
        return (file.to_path_buf(), HashMap::new());
    };
    entry_of(file, &src, || testrun::test_names(file))
}

/// The same for a text that may not be saved yet, as an editor has it.
fn entry_of(
    file: &Path,
    src: &str,
    tests: impl Fn() -> Vec<(String, Option<String>, bool)>,
) -> (PathBuf, HashMap<PathBuf, String>) {
    let mut edits = HashMap::new();
    if src.lines().any(|l| l.starts_with("fn main(")) {
        return (file.to_path_buf(), edits);
    }
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.ends_with("_test.bx") {
        let names = tests();
        if !names.is_empty() {
            edits.insert(file.to_path_buf(), testrun::with_main(src, &names));
        }
        return (file.to_path_buf(), edits);
    }
    let stem = file.file_stem().and_then(|n| n.to_str()).unwrap_or("");
    let importable = !stem.is_empty()
        && stem
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !stem.starts_with(|c: char| c.is_ascii_digit());
    if !importable {
        return (file.to_path_buf(), edits);
    }
    let wrapper = file.with_file_name(CHECK_WRAPPER);
    edits.insert(
        wrapper.clone(),
        format!("import {stem}\n\nfn main() {{\n}}\n"),
    );
    (wrapper, edits)
}

/// `binx interp file.bx`: runs a single-file program with the interpreter
/// the playground uses, with the same output and exit codes as native.
fn interp_cmd(args: &[String]) {
    let Some(path) = args.first() else { usage() };
    let src = fs::read_to_string(path).unwrap_or_else(|e| fail(format!("cannot read {path}: {e}")));
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string();
    let ed = pkg::project_for(Path::new(path))
        .unwrap_or_else(|e| fail(e))
        .map_or(edition::LATEST, |p| p.edition);
    let l = match frontend::load_in(&name, &src, ed) {
        Ok(l) => l,
        Err((sm, d)) => report(&sm, d),
    };
    if !l.unused.is_empty() {
        for u in &l.unused {
            eprint!("{}", l.sm.render(&u.diag, false));
        }
        exit(1);
    }
    // The checker has made sure there is a `main`.
    let prog = interp::compile(&l.prog, &l.checked, l.sm).expect("checked: the program has a main");
    let start = std::time::Instant::now();
    let wall = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0)
    };
    let mut vm = interp::Vm::new(
        prog,
        Box::new(move || start.elapsed().as_millis() as i64),
        Box::new(wall),
    );
    loop {
        let st = vm.run(1_000_000);
        print!("{}", std::mem::take(&mut vm.out));
        eprint!("{}", std::mem::take(&mut vm.err));
        match st {
            interp::Status::Running => {}
            interp::Status::Idle(ms) => {
                std::thread::sleep(std::time::Duration::from_millis(ms as u64))
            }
            interp::Status::Done(code) => {
                use std::io::Write;
                std::io::stdout().flush().ok();
                exit(code)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file git doesn't have (`.gitignore` hid the assembly once: on a
    /// Mac, `*.s` is `*.S` too) shows here, not in a link that fails.
    #[test]
    fn every_part_of_the_tls_code_is_there() {
        let here: Vec<&str> = MBEDTLS.iter().map(|(n, _)| *n).collect();
        for part in [
            "mlkem/mlkem.c",
            "mlkem/mlkem_asm.S",
            "mldsa/mldsa.c",
            "mldsa/mldsa_asm.S",
        ] {
            assert!(here.contains(&part) && compiled_alone(part), "{part}");
        }
    }
}

//! Code generator: AST -> AArch64 assembly (Apple / Mach-O flavour).
//!
//! A straightforward single-pass generator: every expression leaves its result
//! in `x0`, temporaries go on the stack (16 bytes each, keeping `sp` aligned),
//! and each local variable has a fixed 8-byte slot in the frame.
//!
//! Memory: heap values (String, structs, lists, optionals) are reference
//! counted. The rule is simple: every expression produces an *owned*
//! reference (+1). Whoever receives it either stores it (variable, field,
//! list item, argument, return value) or releases it. Reading a variable
//! retains; when a variable is only *looked into* (`user.name`, `xs[i]`,
//! `s.len()`), it is borrowed instead, with no count traffic. Variable slots
//! release their old value when overwritten and all are released when the
//! function exits.
//!
//! Processes: code runs on small, growable process stacks, with x28 pointing
//! at the current worker (see runtime/bx.h). Each function checks in its
//! prologue that its frame fits (else bx_morestack moves the stack), and
//! loop back-edges repeat that check. To preempt a process that has run for
//! a whole time slice, the runtime's monitor lowers the worker's stack limit,
//! so the next check fails into bx_morestack, which yields: no counters.
//! Calls into C switch to the worker's own stack first (`ccall`), so C never
//! runs on a small process stack.
//!
//! Frame layout (x29 = frame base):
//!   [x29 + 0]  saved x29     [x29 + 8]  saved x30 (return address)
//!   [x29 + 16 + 8*k]  local slot k

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use crate::ast::*;
use crate::check::{
    builtin_table, byte_sized, conn_bit, is_ref, needs_box, symbol, Callee, Checked, FieldDefault,
    Type,
};
use crate::diag::SourceMap;

#[derive(Clone, Copy)]
enum Hold {
    Reg(u8),
    Mem,
}

#[derive(Clone, Copy, PartialEq)]
enum Simple {
    Imm(i64),
    Slot(usize),
}

#[derive(Clone)]
enum Trap {
    Overflow,
    DivZero,
    /// `<<` or `>>` by less than 0 or more than 63.
    Shift,
    /// The registers holding the index and the list's length, for the message.
    Bounds(String, String),
    /// The same for `s.byte(i)`: the index and the string's length.
    ByteBounds(String, String),
    /// `b.int32_be(at)` and the others: the start, the length, and how many
    /// bytes are read.
    ReadBounds(String, String, u8),
    /// `b.records(size)` with a size under 1: the register holding it.
    RecordSize(String),
    /// A Decimal result needs more than 38 digits.
    DecOverflow,
    /// x0, stored in a List[Byte], isn't 0 to 255.
    Byte,
}

/// `unchecked`: user code (not the standard library) is compiled without
/// overflow and bounds checks (`binx build --unchecked`).
pub fn generate(
    prog: &Program,
    chk: &Checked,
    sm: &SourceMap,
    unchecked: bool,
    std_modules: &[&str],
    compute: &HashSet<String>,
    outlined: &crate::outline::Outlines,
    no_preempt: bool,
    owner_checks: bool,
    like_c: bool,
    top: bool,
    proc_memory: i64,
    proc_together: i64,
    proc_cores: i64,
    free_at_once: i64,
    main_limited: bool,
    sandbox: &str,
    hosts: &str,
    traps: &str,
    acts: &str,
    owners: &HashMap<String, i64>,
    coverage: Option<&mut Vec<usize>>,
    std_coverage: bool,
) -> String {
    let want_cov = coverage.is_some();
    let mut g = Gen {
        cov: want_cov.then(Vec::new),
        cov_here: false,
        cov_std: std_coverage,
        chk,
        no_preempt,
        owner_checks,
        like_c,
        compute: compute.clone(),
        outlined: outlined
            .loops
            .iter()
            .map(|(k, o)| (k.clone(), o.clone()))
            .collect(),
        cur_sym: String::new(),
        unchecked,
        std_modules: std_modules.iter().map(|s| s.to_string()).collect(),
        checks: true,
        bounds: true,
        sm,
        strings: Vec::new(),
        string_ids: HashMap::new(),
        kept: HashMap::new(),
        decimals: Vec::new(),
        text_tables: String::new(),
        label_n: 0,
        body: String::new(),
        scopes: Vec::new(),
        slots: Vec::new(),
        regs: Vec::new(),
        slot_regs: 0,
        reserve: HashMap::new(),
        temp_regs: 0,
        used_regs: 0,
        ctemps: 0,
        slow_paths: Vec::new(),
        push_tags: Vec::new(),
        call_sites: Vec::new(),
        ret_label: String::new(),
        unit_ok: None,
        traps: Vec::new(),
        loops: Vec::new(),
        restless: HashSet::new(),
        given: HashSet::new(),
        passed: HashSet::new(),
        small: small_functions(prog, chk),
        opened: 0,
        handed: HashSet::new(),
        looks: HashMap::new(),
        started: HashSet::new(),
        frameless: false,
        no_frameless: false,
        giving: None,
        emptied: None,
        bares: HashSet::new(),
        bare_answers: HashMap::new(),
        want_bare: false,
        bare_flag: None,
        bare_ends: HashSet::new(),
        ends: HashSet::new(),
        taken: HashSet::new(),
        settled: Vec::new(),
        unique: Vec::new(),
        len_regs: Vec::new(),
        positive: HashSet::new(),
        pos_slots: HashSet::new(),
        at_least: HashMap::new(),
        leaf: false,
        not_leaf: HashSet::new(),
        invariants: Vec::new(),
        flags_reg: None,
        in_bounds: Vec::new(),
        depth: 0,
        max_depth: 0,
        json_descs: HashMap::new(),
        case_objs: std::collections::BTreeSet::new(),
        case_texts: false,
        selected: HashMap::new(),
        dump_descs: HashMap::new(),
        json_data: String::new(),
        fn_objs: Vec::new(),
        frames: String::new(),
        owners,
        frame_data: String::new(),
        nframes: 0,
        // The object's header is 16 bytes, each field 8.
        big_types: chk.structs.iter().any(|s| 16 + 8 * s.fields.len() > 4095),
    };

    let (started, called) = started_and_called(chk, prog);
    g.started = started;
    (g.looks, g.handed) = g.lookers(prog, &called);
    g.bares = prog
        .funcs
        .iter()
        .filter(|f| !f.is_extern && g.bare_type(f).is_some())
        // (A constant's box is made once, and kept.)
        .filter(|f| !crate::consts::is_hidden(&f.name))
        .map(|f| symbol(&f.module, &f.name, false))
        .filter(|sym| !g.compute.contains(sym))
        // (Only started as a process: nobody is there for a second entrance.)
        .filter(|sym| !g.started.contains(sym) || called.contains(sym))
        .collect();

    let mut text = String::new();
    text.push_str("// Generated by the BinX compiler\n");
    text.push_str(".section __TEXT,__text,regular,pure_instructions\n");
    for f in prog.funcs.iter().filter(|f| !f.is_extern) {
        text.push_str(&g.func(f));
    }

    let mut data = String::new();
    data.push_str(".section __TEXT,__const\n");
    let mut emit_str = |label: &str, s: &str| {
        // Immortal string: rc = -1, no descriptor.
        let shared =
            crate::tables::label(s).map_or(String::new(), |n| format!(".globl _{n}\n_{n}:\n"));
        let _ = writeln!(
            data,
            ".p2align 3\n{shared}{label}:\n    .quad -1, 0, {}\n    .ascii \"{}\"",
            s.len(),
            escape(s)
        );
    };
    emit_str("Lmsg_overflow", "integer overflow");
    emit_str("Lmsg_divzero", "division by zero");
    emit_str("Lmsg_shift", "shift out of range");
    emit_str("Lmsg_bounds", "list index out of bounds");
    emit_str(
        "Lmsg_decoverflow",
        "Decimal overflow: the result needs more than 38 digits",
    );
    // An enum's cases, each one object: its text, where the program asks for
    // one, and its place among them, which runtime/json.c goes by.
    let mut cases = String::new();
    for sid in std::mem::take(&mut g.case_objs) {
        let text = match (g.case_texts, chk.case_text(sid)) {
            (true, Some(text)) => g.string_label(text),
            _ => "0".to_string(),
        };
        let _ = writeln!(
            cases,
            ".p2align 3\nLcase{sid}:\n    .quad -1, Ldesc{sid}, {text}, {}",
            chk.text_case(sid).unwrap_or(0)
        );
    }
    // JSON descriptors may add strings (field keys), so they go first.
    let json_data = std::mem::take(&mut g.json_data);
    for (i, s) in g.strings.iter().enumerate() {
        emit_str(&format!("lstr{i}"), s);
    }
    g.json_data = json_data;
    for (i, d) in g.decimals.iter().enumerate() {
        // Immortal Decimal: rc = -1, no descriptor, scale, coefficient (low, high).
        let c = d.coef as u128;
        let _ = writeln!(
            data,
            ".p2align 3\nLdec{i}:\n    .quad -1, 0, {}, {}, {}",
            d.scale,
            c as u64,
            (c >> 64) as u64
        );
    }
    for (i, st) in chk.structs.iter().enumerate() {
        // One bit per field that holds a reference: fields 0 to 63 in the
        // descriptor's mask, the rest in words right after it (BxDesc.more).
        let mut words = vec![0u64; st.fields.len().div_ceil(64).max(1)];
        for (k, (_, t)) in st.fields.iter().enumerate() {
            if is_ref(t) {
                words[k / 64] |= 1u64 << (k % 64);
            }
        }
        words[0] |= conn_bit(&st.name);
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let _ = writeln!(
            data,
            ".p2align 3\nLdesc{i}: // type {}\n    .quad 1, {}, {}",
            st.name,
            st.fields.len(),
            words.join(", ")
        );
    }
    // Descriptors and the frame table hold pointers, which must live in a
    // relocatable section.
    data.push_str(".section __DATA,__const\n");
    data.push_str(&g.text_tables);
    data.push_str(&g.json_data);
    // `dump` of a `#[Sensitive]` field: "[hidden]" (runtime/dump.c).
    data.push_str(".p2align 3\nLdumphidden:\n    .quad 15\n");
    // A function value is an object whose first field is the code: rc -1
    // (immortal: never freed, and copied as is to other processes).
    for (i, sym) in g.fn_objs.iter().enumerate() {
        let _ = writeln!(data, ".p2align 3\nLfnobj{i}:\n    .quad -1, 0, {sym}");
    }
    // A case of an enum with a text is one object, as a text in the code is.
    data.push_str(&cases);
    // Frame table: lets the runtime release a crashed process's references
    // (runtime/runtime.c, crash_process): {start, end, ref slots, name}.
    let _ = writeln!(
        data,
        ".p2align 3\n.globl _bx_frame_table\n_bx_frame_table:\n{}",
        g.frames
    );
    let _ = writeln!(
        data,
        ".globl _bx_frame_count\n_bx_frame_count:\n    .quad {}",
        g.nframes
    );
    let _ = writeln!(data, ".p2align 3\n{}", g.frame_data);
    // Read by the runtime: `--no-preempt` (no time slices).
    let _ = writeln!(
        data,
        ".p2align 3\n.globl _bx_opt_no_preempt\n_bx_opt_no_preempt:\n    .quad {}",
        no_preempt as u8
    );
    // `--like-c`: one fixed stack per process (runtime/sched.c).
    let _ = writeln!(
        data,
        ".globl _bx_opt_like_c\n_bx_opt_like_c:\n    .quad {}",
        like_c as u8
    );
    // Some of the code doesn't check its indexes (`--unchecked`, or
    // `@unchecked` on a function): what a crash says depends on it.
    let no_bounds = prog.funcs.iter().any(|f| {
        let std = g.std_modules.iter().any(|m| *m == f.module);
        !f.keeps_check("bounds", unchecked, std)
    });
    let _ = writeln!(
        data,
        ".globl _bx_opt_no_bounds\n_bx_opt_no_bounds:\n    .quad {}",
        no_bounds as u8
    );
    // What `binx top` connects to (runtime/sched.c, "binx top").
    let _ = writeln!(
        data,
        ".globl _bx_opt_top\n_bx_opt_top:\n    .quad {}",
        top as u8
    );
    // binx.json's `"processes": {"memory": ...}`: the limit every process
    // but `main` starts with, in bytes (0: none).
    let _ = writeln!(
        data,
        ".globl _bx_opt_proc_memory\n_bx_opt_proc_memory:\n    .quad {proc_memory}"
    );
    // And `{"together": ...}`: the limit they share (0: none).
    let _ = writeln!(
        data,
        ".globl _bx_opt_proc_together\n_bx_opt_proc_together:\n    .quad {proc_together}"
    );
    // And `{"cores": 4}`: the cores the whole program uses (0: all).
    let _ = writeln!(
        data,
        ".globl _bx_opt_proc_cores\n_bx_opt_proc_cores:\n    .quad {proc_cores}"
    );
    // And `{"free_at_once": 4096}`: how many values are freed in one go.
    let _ = writeln!(
        data,
        ".globl _bx_opt_free_at_once\n_bx_opt_free_at_once:\n    .quad {free_at_once}"
    );
    // Can a process be started again? If not, nobody keeps its arguments.
    let restarts = prog.funcs.iter().any(|f| f.name == "bx_proc_restart");
    let _ = writeln!(
        data,
        ".globl _bx_opt_restarts\n_bx_opt_restarts:\n    .quad {}",
        restarts as u8
    );
    // `"critical": true`: both memory limits hold for `main` too.
    let _ = writeln!(
        data,
        ".globl _bx_opt_main_limited\n_bx_opt_main_limited:\n    .quad {}",
        main_limited as u8
    );
    // The descriptor of a result's `err` case, for runtime/sched.c
    // (bx_proc_returned): a spawned function's unhandled failure.
    let _ = writeln!(
        data,
        ".p2align 3\n.globl _bx_err_desc_p\n_bx_err_desc_p:\n    .quad Ldesc{}",
        chk.err_sid
    );
    // binx.json's `"sandbox"`, for runtime/sandbox.c (empty: none).
    let _ = writeln!(
        data,
        ".globl _bx_opt_sandbox\n_bx_opt_sandbox:\n    .asciz \"{}\"\n.p2align 3",
        escape(sandbox)
    );
    // binx.json's `"strict_network"`, for runtime/hosts.c (empty: off).
    let _ = writeln!(
        data,
        ".globl _bx_opt_hosts\n_bx_opt_hosts:\n    .asciz \"{}\"\n.p2align 3",
        escape(hosts)
    );
    // binx.json's `"traps"`, for runtime/traps.c (empty: none).
    let _ = writeln!(
        data,
        ".globl _bx_opt_traps\n_bx_opt_traps:\n    .asciz \"{}\"\n.p2align 3",
        escape(traps)
    );
    // Who may do what outside the program, for runtime/acts.c (empty: no
    // limits).
    let _ = writeln!(
        data,
        ".globl _bx_opt_acts\n_bx_opt_acts:\n    .asciz \"{}\"\n.p2align 3",
        escape(acts)
    );
    // `binx test --coverage`: one byte per counted statement, written out by
    // the runtime at exit (runtime/runtime.c, bx_cov_init).
    let cov = g.cov.take().unwrap_or_default();
    // The standard library's lines are counted in a file that every run of
    // the program shares: whole pages, which the file takes the place of.
    let (align, room, into) = match std_coverage {
        true => (14, cov.len().max(1).next_multiple_of(1 << 14), COV_INTO),
        false => (3, cov.len().max(1), ""),
    };
    let _ = writeln!(
        data,
        ".globl _bx_cov_into\n_bx_cov_into:\n    .asciz \"{into}\"\n.p2align 3\n.globl _bx_cov_len\n_bx_cov_len:\n    .quad {}\n.section __DATA,__data\n.p2align {align}\n.globl _bx_cov\n_bx_cov:\n    .space {room}",
        cov.len(),
    );
    if let Some(out) = coverage {
        *out = cov;
    }
    // Where constants' values go, once made: in __DATA,__data still.
    let _ = writeln!(data, ".p2align 3");
    let mut kept: Vec<&usize> = g.kept.values().collect();
    kept.sort_unstable();
    for nth in kept {
        let _ = writeln!(data, "Lconst{nth}:\n    .quad 0");
    }
    text + "\n" + &data
}

/// Where the path of that file goes: its name comes from the lines that are
/// counted, known when the code is written (`std_coverage` in main.rs).
pub const COV_INTO: &str = "bx-cov-into";

/// From how many numbers, and texts, a `match` finds its arm (`find_arm`)
/// instead of asking each in turn: measured where both take as long.
/// In place of its bit: a product worked out before a loop, without a look at overflow.
const UNCHECKED: u8 = u8::MAX;

const MANY_NUMBERS: usize = 5;
const MANY_TEXTS: usize = 5;

/// Escape bytes for an `.ascii` directive.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            // In octal: clang's assembler reads `??>` and its kin as C
            // trigraphs, and warns about each.
            b'?' => out.push_str("\\077"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{:03o}", b);
            }
        }
    }
    out
}

struct Gen<'a> {
    /// `binx test --coverage`: where each counted statement starts (source
    /// offsets); statement k sets byte k of `_bx_cov` when it runs.
    cov: Option<Vec<usize>>,
    /// The function being generated is your code (not the standard library),
    /// so its statements are counted.
    cov_here: bool,
    /// It's the standard library whose statements are counted.
    cov_std: bool,
    chk: &'a Checked,
    sm: &'a SourceMap,
    strings: Vec<String>,
    /// Where each text is in `strings`: a big program has tens of thousands.
    string_ids: HashMap<String, usize>,
    /// Constants read from their place in the binary (`Lconst{i}`), by their
    /// hidden function.
    kept: HashMap<String, usize>,
    /// Decimal literals: immortal objects in the binary (`Ldec{i}`).
    decimals: Vec<crate::decimal::Dec>,
    /// The tables of the big `match`es on a text (`find_text`).
    text_tables: String,
    label_n: usize,
    // per function
    body: String,
    scopes: Vec<HashMap<String, usize>>,
    /// For each slot: does it hold a reference-counted value?
    slots: Vec<bool>,
    /// For each slot: the callee-saved register (19..=26) holding it, if any.
    /// The first Int/Bool slots of a function live in registers, not memory.
    regs: Vec<Option<u8>>,
    /// Callee-saved registers (bit n = xn) taken by slots / held temporaries,
    /// and every one used in this function (saved in the prologue).
    slot_regs: u32,
    /// For each `let`/`for` variable: how many hotter ones come later in its scope.
    reserve: HashMap<usize, usize>,
    temp_regs: u32,
    used_regs: u32,
    /// Temporaries held in caller-saved x9..x15 (only across code with no calls).
    ctemps: u8,
    /// Rarely taken code, placed after the function's return.
    slow_paths: Vec<String>,
    /// For each 16-byte temporary pushed now: does it hold an owned reference?
    /// (Push k sits at x29 - 16*(k+1): BinX frames start with sp == x29.)
    push_tags: Vec<bool>,
    /// Stack map: call sites (return-address labels) made while owned
    /// references sat in pushed temporaries, with their x29 offsets. If the
    /// process crashes below such a call, the runtime releases them.
    call_sites: Vec<(String, Vec<i64>)>,
    ret_label: String,
    /// In a `-> !` function: the `ok` case to give when it finishes, or
    /// `return`s, without a result of its own.
    unit_ok: Option<usize>,
    /// (label, kind, location string label)
    traps: Vec<(String, Trap, String, Vec<i64>)>,
    /// (continue label, break label, temporaries pushed when it started) of
    /// enclosing loops.
    loops: Vec<(String, String, usize)>,
    /// Variables changed by a block inside an expression, while an operand
    /// before that block can be waiting (see `restless_names`).
    restless: HashSet<String>,
    /// The sends that may take their variable's value (see moves.rs).
    given: HashSet<usize>,
    /// Variables that are a function's argument for their last time: moved into
    /// it (moves.rs).
    passed: HashSet<usize>,
    /// `@inline` functions that are one small calculation, by symbol: written
    /// out where they're called (see `open_call`).
    small: HashMap<String, &'a Func>,
    /// How many were, for names of their own.
    opened: usize,
    /// Functions that only look at some of their arguments (bit i: argument
    /// i), by symbol: see `lookers`.
    looks: HashMap<String, u32>,
    /// Those that an interface's function jumps to while another of its types
    /// has to be called: every argument is handed over to them.
    handed: HashSet<String>,
    /// Functions that are started as processes, by symbol.
    started: HashSet<String>,
    /// The function being generated calls nothing and needs no frame: its
    /// values live in registers a call could overwrite (see `entrance`).
    frameless: bool,
    /// Every function gets a frame.
    no_frameless: bool,
    /// `x = f(x, ...)`: the place and the argument to hand over (see `give`).
    giving: Option<(Expr, *const Expr)>,
    /// The variable that the last call took the value of (see `call_moving`):
    /// its place is empty.
    emptied: Option<usize>,
    /// The functions that give a number or a Bool that may be missing (`Int?`,
    /// `Int!`): see `Way::Body` and `bared`.
    bares: HashSet<String>,
    /// `$answer7`, the answer of a `var fn`, kept as `sym$bare` gives it: the
    /// slots of the value (or the error) and of whether it's there.
    bare_answers: HashMap<String, (usize, usize)>,
    /// The next call takes that entrance.
    want_bare: bool,
    /// Writing the code of one: the slot that says whether the value is
    /// there, and the expressions that give the function's answer.
    bare_flag: Option<usize>,
    bare_ends: HashSet<usize>,
    /// What this function gives back when it ends here: a variable among
    /// these is moved out, not copied, as nothing reads it afterwards.
    ends: HashSet<usize>,
    /// Entries read to be changed and put back: taken out meanwhile, not
    /// copied (takes.rs).
    taken: HashSet<usize>,
    /// Index expressions of a place already evaluated, into a slot
    /// (see `settle_indexes`): (expression id, slot, is a reference).
    settled: Vec<(usize, usize, bool)>,
    /// Reference slots known to hold an unshared value for the code being
    /// generated (checked once before a loop), so writes skip copy-on-write.
    unique: Vec<usize>,
    /// Of those, lists whose length is kept in a callee-saved register for
    /// the loop (memory is still updated on every push, so it stays exact).
    /// Lists whose length (and, if the loop never pushes, items pointer)
    /// live in registers during the current loops: (slot, len reg, items reg).
    len_regs: Vec<(usize, u8, Option<u8>)>,
    /// Variables that are always >= 1 (never a zero divisor).
    positive: HashSet<String>,
    pos_slots: HashSet<usize>,
    /// Lower bounds known for variables (by slot) in the branch being
    /// generated: in the `else` of `if n < 2`, `n >= 2`.
    at_least: HashMap<usize, i64>,
    /// Inside a loop that calls nothing: x11..x15 can hold values too.
    leaf: bool,
    /// Loop-invariant products computed before the loop: operands, value
    /// register, bit of the overflow flags register.
    invariants: Vec<(Simple, Simple, u8, u8)>,
    /// Register with one overflow bit per invariant product, if any.
    flags_reg: Option<u8>,
    /// (index variable, list variable) slots of `for i in 0..xs.len()` loops
    /// that never change the list's length: `xs[i]` needs no bounds check.
    in_bounds: Vec<(usize, usize)>,
    /// `--no-preempt`: loops don't check for the end of the time slice.
    no_preempt: bool,
    /// `--sanitize owner`: the runtime looks at every count that changes, so
    /// none changes here.
    owner_checks: bool,
    /// `--like-c`: fixed stacks, so functions don't check theirs.
    like_c: bool,
    /// Functions compiled by LLVM (src/llvm.rs), by symbol.
    compute: HashSet<String>,
    /// The loops LLVM compiles (src/outline.rs), by (function, where).
    outlined: HashMap<(String, crate::outline::LoopId), crate::outline::Outline>,
    /// The function being generated, by symbol.
    cur_sym: String,
    /// `--unchecked` was given.
    unchecked: bool,
    std_modules: Vec<String>,
    /// Emit overflow and bounds checks in the current function
    /// (always on for the standard library).
    /// Index and byte-position checks (`@unchecked(bounds)` turns them off).
    bounds: bool,
    checks: bool,
    /// Loop bodies found to call something (keyed by address).
    not_leaf: HashSet<usize>,
    /// Current / maximum number of 16-byte temporaries pushed in this function.
    depth: usize,
    max_depth: usize,
    /// The frame table (see `func`): one entry per function.
    frames: String,
    /// Whose each module's functions are (src/behaviour.rs, owner).
    owners: &'a HashMap<String, i64>,
    frame_data: String,
    nframes: usize,
    /// JSON shape descriptor label of each encoded type (see runtime/json.c).
    json_descs: HashMap<Type, String>,
    /// Cases of enums with a text that the program makes: `Lcase{sid}`.
    case_objs: std::collections::BTreeSet<usize>,
    /// Does the code read their texts?
    case_texts: bool,
    /// Where the message of a `select` is, by the hidden name of each of its
    /// channels.
    selected: HashMap<String, usize>,
    /// `dd`/`dump` shape descriptors, one per type (see `dump_desc`).
    dump_descs: HashMap<Type, String>,
    json_data: String,
    /// Functions used as values: each gets an immortal object holding its
    /// address (label `Lfnobj{i}`), the same shape as a closure.
    fn_objs: Vec<String>,
    /// A type of the program has fields too far for one instruction
    /// (`far_offsets`).
    big_types: bool,
}

/// An instruction holds an offset of up to 4095 (`add`, `sub`, bytes) or
/// 32760 (`ldr`, `str`). A field or a variable further away than that is
/// reached in two steps. x86-64 needs none of this: its offsets are 32 bits.
fn far_offsets(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for line in text.lines() {
        if far_offset(line, &mut out).is_none() {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Writes `line` in two steps, if it needs them.
fn far_offset(line: &str, out: &mut String) -> Option<()> {
    let number = |s: &str| s.strip_prefix('#')?.parse::<usize>().ok();
    let (op, rest) = line.trim_start().split_once(' ')?;
    if op == "add" || op == "sub" {
        let (to, rest) = rest.split_once(", ")?;
        let (from, by) = rest.split_once(", ")?;
        let by = number(by).filter(|n| *n > 4095)?;
        assert!(by < 1 << 24, "an offset of {by} bytes");
        let _ = writeln!(out, "    {op} {to}, {from}, #{}, lsl #12", by >> 12);
        if by & 4095 != 0 {
            let _ = writeln!(out, "    {op} {to}, {to}, #{}", by & 4095);
        }
        return Some(());
    }
    let limit = match op {
        "ldr" | "str" => 32760,
        "ldrb" | "strb" => 4095,
        _ => return None,
    };
    let (reg, at) = rest.split_once(", [")?;
    let (base, off) = at.strip_suffix(']')?.split_once(", ")?;
    let off = number(off).filter(|n| *n > limit)?;
    assert!(off < 1 << 24, "an offset of {off} bytes");
    // A register being loaded can hold the address first; x16 is free
    // otherwise (as in `slot_op`).
    let by_way = if op == "ldr" && reg.starts_with('x') {
        reg
    } else if reg == "x16" {
        "x17"
    } else {
        "x16"
    };
    let _ = writeln!(
        out,
        "    add {by_way}, {base}, #{}, lsl #12\n    {op} {reg}, [{by_way}, #{}]",
        off >> 12,
        off & 4095
    );
    Some(())
}

/// Calls C function `sym` on the worker's stack (x27 keeps the process sp;
/// C preserves x27 and x28).
fn ccall_text(sym: &str) -> String {
    ccall_text_at(sym, "")
}

/// The same, with `site` (a label line, or empty) at the return address.
fn ccall_text_at(sym: &str, site: &str) -> String {
    format!("    mov x27, sp\n    ldr x16, [x28, #16]\n    mov sp, x16\n    bl {sym}\n{site}    mov sp, x27\n")
}

impl<'a> Gen<'a> {
    // ------------------------------------------------------------ helpers

    fn ty(&self, e: &Expr) -> &'a Type {
        &self.chk.types[e.id]
    }

    /// Is `e`'s value changed on its way (boxed as an optional, wrapped as a
    /// result, turned into JSON, made a function object)? Then no shortcut
    /// that loads a variable or constant as it is may be taken.
    fn converted(&self, e: &Expr) -> bool {
        self.chk.wrap[e.id]
            || self.chk.to_byte[e.id]
            || self.chk.okwrap[e.id].is_some()
            || self.chk.json[e.id].is_some()
            || self.chk.fnrefs[e.id].is_some()
    }

    /// Does the list `id` keep its items as single bytes?
    fn byte_items(&self, id: usize) -> bool {
        matches!(&self.chk.types[id], Type::List(t) if byte_sized(t))
    }

    /// Does the value of `e` (after any conversion: into an optional, a
    /// result, or the JSON text of a number) need reference counting?
    fn val_ref(&self, e: &Expr) -> bool {
        let made =
            self.chk.wrap[e.id] || self.chk.okwrap[e.id].is_some() || self.chk.json[e.id].is_some();
        made || self.counted(self.ty(e))
    }

    /// Is a value of this type reference counted? The cases of an enum that
    /// holds nothing are there for as long as the program (`Lcase{sid}`).
    /// (What the runtime is told about a type stays `is_ref`: it may look
    /// into them.)
    fn counted(&self, t: &Type) -> bool {
        is_ref(t) && self.chk.texts(t).is_none()
    }

    /// x0 (owned) becomes the only field of a new value of struct `sid`:
    /// the `ok` case of a result, or an `Error` and its `err` case. A
    /// struct with no fields (`ok` of `!`) ignores x0.
    fn wrap_in(&mut self, sid: usize) {
        if self.chk.ok_is_value(sid) {
            return;
        }
        if self.chk.is_plain_ok(sid) {
            self.case_objs.insert(sid);
            return self.load_addr("x0", &format!("Lcase{sid}"));
        }
        let fields = &self.chk.structs[sid].fields;
        if fields.is_empty() {
            self.load_addr("x0", &format!("Ldesc{sid}"));
            self.call("bx_struct_new");
            return;
        }
        let r = is_ref(&fields[0].1);
        self.push_owned(r);
        self.load_addr("x0", &format!("Ldesc{sid}"));
        self.call("bx_struct_new");
        self.pop("x1");
        self.emit("str x1, [x0, #16]");
    }

    /// How the runtime hands over a message (bx_chan_recv): bit 0, in a box;
    /// bit 1, it may hold a connection, the receiver's from now on.
    fn recv_how(&self, item: &Type, boxed: bool) -> u8 {
        boxed as u8 | (self.chk.holds_conn(item) as u8) << 1
    }

    /// `ch.receive_within(ms)`: x0 is the answer (`answer`, a `Received[T]`
    /// type), or with None the message as an optional, for `.value()`.
    fn recv_within(&mut self, ch: &Expr, ms: &Expr, answer: Option<&Type>) {
        let Type::Chan(item) = self.ty(ch) else {
            unreachable!("checked: a channel")
        };
        let boxed = answer.is_none() && needs_box(item);
        // The channel first: everything goes from left to right.
        let owned = self.base(ch);
        self.push_owned(owned);
        self.expr(ms, true);
        let limit = self.new_slot(false);
        self.store_slot(limit);
        let top = self.label("recv");
        let got = self.label("got");
        self.place(&top);
        self.load_slot(limit);
        self.emit("mov x2, x0");
        self.emit("ldr x0, [sp]");
        self.emit(format!("mov x1, #{}", self.recv_how(item, boxed)));
        self.call("bx_chan_recv_within");
        self.emit("cmp x0, #1");
        self.emit(format!("b.ne {got}"));
        self.emit("bl _bx_park");
        self.emit(format!("b {top}"));
        self.place(&got);
        if let Some(t) = answer {
            // The status: 0 a message (in x1), 2 closed, 3 the time is up.
            let Type::Enum(eid) = t else {
                unreachable!("checked: a Received")
            };
            let cases = self.chk.enums[*eid].cases.clone();
            let closed = self.label("closed");
            let late = self.label("late");
            let done = self.label("answered");
            self.emit("cmp x0, #2");
            self.emit(format!("b.eq {closed}"));
            self.emit("cmp x0, #3");
            self.emit(format!("b.eq {late}"));
            self.emit("mov x0, x1");
            self.wrap_in(cases[0]);
            self.emit(format!("b {done}"));
            self.place(&late);
            self.wrap_in(cases[1]);
            self.emit(format!("b {done}"));
            self.place(&closed);
            self.wrap_in(cases[2]);
            self.place(&done);
        } else {
            self.emit("mov x0, x1");
        }
        self.drop_base(owned);
    }

    /// The value type inside result `e` (`Int` for `Int!`, Unit for `!`).
    fn ok_type(&self, e: &Expr) -> Type {
        let Type::Enum(eid) = self.ty(e) else {
            unreachable!("checked: a result")
        };
        let ok = self.chk.enums[*eid].cases[0];
        self.chk.structs[ok]
            .fields
            .first()
            .map_or(Type::Unit, |(_, t)| t.clone())
    }

    /// Branches to `label` if the result in x0 is an error (`err`).
    fn if_err(&mut self, label: &str) {
        let err = self.chk.err_sid;
        self.emit("ldr x1, [x0, #8]");
        self.load_addr("x2", &format!("Ldesc{err}"));
        self.emit("cmp x1, x2");
        self.emit(format!("b.eq {label}"));
    }

    /// x0 (owned) is the `ok` case of a result: replaces it with its value
    /// (owned), or nothing for `!`.
    fn unwrap_ok(&mut self, inner: &Type) {
        // `!`'s is there for as long as the program (`Lcase{sid}`), and a
        // value that is an object has no box around it.
        if *inner == Type::Unit || self.chk.unboxed(inner) {
            return;
        }
        // One call instead of a retain and a release that frees the result
        // (see bx_take_ok).
        self.emit(format!("mov x1, #{}", is_ref(inner) as u8));
        self.call("bx_take_ok");
    }

    fn emit(&mut self, s: impl AsRef<str>) {
        self.body.push_str("    ");
        self.body.push_str(s.as_ref());
        self.body.push('\n');
    }

    fn place(&mut self, label: &str) {
        self.body.push_str(label);
        self.body.push_str(":\n");
    }

    /// A place in the code: `L`, what it's for, and a number of its own. What
    /// it's for can't be a word that names data too (`Lcase7`): there the
    /// number means something else, and some day both are 7.
    fn label(&mut self, prefix: &str) -> String {
        self.label_n += 1;
        format!("L{prefix}{}", self.label_n)
    }

    fn push(&mut self) {
        self.push_owned(false);
    }

    /// Pushes x0; `owned` = it is a reference this code must release (the
    /// stack map lets a crash release it too). Immortal strings count as
    /// owned harmlessly.
    fn push_owned(&mut self, owned: bool) {
        self.emit("str x0, [sp, #-16]!");
        self.depth += 1;
        self.max_depth = self.max_depth.max(self.depth);
        self.push_tags.push(owned);
    }

    fn pop(&mut self, reg: &str) {
        self.emit(format!("ldr {reg}, [sp], #16"));
        self.depth -= 1;
        self.push_tags.pop();
    }

    /// The x29 offsets of the owned references pushed now.
    fn owned_temps(&self) -> Vec<i64> {
        self.push_tags
            .iter()
            .enumerate()
            .filter(|(_, o)| **o)
            .map(|(k, _)| -16 * (k as i64 + 1))
            .collect()
    }

    /// The code leaves an unfinished expression here: releases the owned
    /// references among the temporaries pushed after the first `from`,
    /// keeping x0. The code generated next is reached another way, with the
    /// temporaries still there, so what is known about them doesn't change.
    fn release_temps(&mut self, from: usize) {
        let below = -16 * from as i64;
        let offs: Vec<i64> = self
            .owned_temps()
            .into_iter()
            .filter(|o| *o < below)
            .collect();
        if offs.is_empty() {
            return;
        }
        self.max_depth = self.max_depth.max(self.depth + 1);
        self.emit("str x0, [sp, #-16]!");
        for off in offs {
            self.load_temp(-off);
            self.release_x0();
        }
        self.emit("ldr x0, [sp], #16");
    }

    /// x0 = the temporary `off` bytes below x29.
    fn load_temp(&mut self, off: i64) {
        if off <= 4095 {
            self.emit(format!("sub x16, x29, #{off}"));
        } else {
            self.load_imm("x16", off);
            self.emit("sub x16, x29, x16");
        }
        self.emit("ldr x0, [x16]");
    }

    /// `break` and `continue`: drops the temporaries of the expressions they
    /// leave, down to the `depth` there were when the loop started.
    fn unwind_to(&mut self, depth: usize) {
        self.release_temps(depth);
        let bytes = 16 * (self.depth - depth);
        if bytes > 4095 {
            self.load_imm("x16", bytes as i64);
            self.emit("add sp, sp, x16");
        } else if bytes > 0 {
            self.emit(format!("add sp, sp, #{bytes}"));
        }
    }

    /// After a call instruction: labels its return address for the stack map
    /// if owned temporaries are pushed.
    fn call_site(&mut self) -> String {
        let offs = self.owned_temps();
        if offs.is_empty() {
            return String::new();
        }
        let l = self.label("cs");
        self.call_sites.push((l.clone(), offs));
        format!("{l}:\n")
    }

    fn sp_add(&mut self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        self.depth -= bytes / 16;
        let keep = self.push_tags.len() - bytes / 16;
        self.push_tags.truncate(keep);
        if bytes <= 4095 {
            self.emit(format!("add sp, sp, #{bytes}"));
        } else {
            self.load_imm("x16", bytes as i64);
            self.emit("add sp, sp, x16");
        }
    }

    /// Calls a C runtime function (on the worker's stack).
    fn call(&mut self, f: &str) {
        let site = self.call_site();
        self.body.push_str(&ccall_text_at(&format!("_{f}"), &site));
    }

    /// Releases the reference in x0. `none` (0) and inline Decimals (bit 0
    /// set) hold nothing, so they skip it. The usual case, a count above 1,
    /// is done here: the runtime is called (out of line) only to free the
    /// value (count 1), and for literals and shared values (counts below 0).
    fn release_x0(&mut self) {
        let skip = self.label("norel");
        let slow = self.label("relslow");
        self.emit(format!("cbz x0, {skip}"));
        self.emit(format!("tbnz x0, #0, {skip}"));
        self.emit("ldr x16, [x0]");
        self.emit("subs x16, x16, #1");
        self.emit(format!("b.le {slow}"));
        self.emit("str x16, [x0]");
        self.place(&skip);
        let site = self.call_site();
        // A count of -1 is a literal's, never counted: here it's -2 already.
        let literal = self.uncounted(-2, &skip);
        self.slow_paths.push(format!(
            "{slow}:\n{literal}{}    b {skip}\n",
            ccall_text_at("_bx_release", &site)
        ));
    }

    /// Adds a reference to the value in x0 (kept in x0), like `bx_retain`:
    /// the usual case (a count of 1 or more) here, literals and shared
    /// values in the runtime, out of line.
    fn retain_x0(&mut self) {
        let skip = self.label("noret");
        let slow = self.label("retslow");
        self.emit(format!("cbz x0, {skip}"));
        self.emit(format!("tbnz x0, #0, {skip}"));
        if self.owner_checks {
            self.emit(format!("b {slow}"));
        } else {
            self.emit("ldr x16, [x0]");
            self.emit("cmp x16, #0");
            self.emit(format!("b.le {slow}"));
            self.emit("add x16, x16, #1");
            self.emit("str x16, [x0]");
        }
        self.place(&skip);
        let site = self.call_site();
        let literal = self.uncounted(-1, &skip);
        self.slow_paths.push(format!(
            "{slow}:\n{literal}{}    b {skip}\n",
            ccall_text_at("_bx_retain", &site)
        ));
    }

    /// On the way to the runtime: a literal, whose count in x16 is `is`, goes
    /// to `skip` at once. (With `--sanitize owner` the runtime sees them all.)
    fn uncounted(&self, is: i64, skip: &str) -> String {
        if self.owner_checks {
            return String::new();
        }
        format!("    cmn x16, #{}\n    b.eq {skip}\n", -is)
    }

    /// A loop's back edge: yields if the monitor thread says this process's
    /// time slice is over (it moves the stack limit; see runtime/sched.c).
    /// Function calls get the same check from their prologue's stack check.
    fn reductions(&mut self) {
        if self.no_preempt {
            return;
        }
        let back = self.label("nr");
        let slow = self.label("turn");
        self.emit("ldr x9, [x28]");
        self.emit("cmp sp, x9");
        self.emit(format!("b.lo {slow}"));
        self.place(&back);
        if self.leaf {
            // Another process may run meanwhile: keep x11..x15 on the stack.
            self.max_depth = self.max_depth.max(self.depth + 3);
            self.slow_paths.push(format!(
                "{slow}:\n    sub sp, sp, #48\n    stp x11, x12, [sp]\n    stp x13, x14, [sp, #16]\n    str x15, [sp, #32]\n    mov x9, #0\n    bl _bx_morestack\n    ldp x11, x12, [sp]\n    ldp x13, x14, [sp, #16]\n    ldr x15, [sp, #32]\n    add sp, sp, #48\n    b {back}\n"
            ));
        } else {
            self.slow_paths.push(format!(
                "{slow}:\n    mov x9, #0\n    bl _bx_morestack\n    b {back}\n"
            ));
        }
    }

    /// Load any 64-bit constant into `reg`.
    fn load_imm(&mut self, reg: &str, v: i64) {
        if (0..=0xffff).contains(&v) || (-0x10000..0).contains(&v) {
            self.emit(format!("mov {reg}, #{v}"));
            return;
        }
        let u = v as u64;
        self.emit(format!("movz {reg}, #{}", u & 0xffff));
        for shift in [16, 32, 48] {
            let chunk = (u >> shift) & 0xffff;
            if chunk != 0 {
                self.emit(format!("movk {reg}, #{chunk}, lsl #{shift}"));
            }
        }
    }

    /// The label of a text in the program's data. Named `lstr…`, not
    /// `Lstr…`: on macOS an `L` label is only a place in its section, and an
    /// address is then "section + offset", with the offset limited to 8 MB;
    /// an `l` label is a symbol of its own, reachable however much text the
    /// program has (clang names its strings the same way).
    fn string_label(&mut self, s: &str) -> String {
        let idx = match self.string_ids.get(s) {
            Some(&i) => i,
            None => {
                self.strings.push(s.to_string());
                self.string_ids
                    .insert(s.to_string(), self.strings.len() - 1);
                self.strings.len() - 1
            }
        };
        format!("lstr{idx}")
    }

    fn load_addr(&mut self, reg: &str, label: &str) {
        self.emit(format!("adrp {reg}, {label}@PAGE"));
        self.emit(format!("add {reg}, {reg}, {label}@PAGEOFF"));
    }

    fn slot_op(&mut self, op: &str, reg: &str, slot: usize) {
        if let Some(r) = self.regs[slot] {
            match op {
                "ldr" => {
                    if reg != format!("x{r}") {
                        self.emit(format!("mov {reg}, x{r}"));
                    }
                }
                "str" => self.emit(format!("mov x{r}, {reg}")),
                _ => unreachable!("register slots only load and store"),
            }
            return;
        }
        let off = 16 + 8 * slot;
        if off <= 32760 {
            self.emit(format!("{op} {reg}, [x29, #{off}]"));
        } else {
            self.load_imm("x16", off as i64);
            self.emit(format!("{op} {reg}, [x29, x16]"));
        }
    }

    fn load_slot(&mut self, slot: usize) {
        self.slot_op("ldr", "x0", slot);
    }

    /// Store the owned value in x0 into `slot`, releasing what was there.
    fn store_slot(&mut self, slot: usize) {
        if self.slots[slot] {
            self.push();
            self.load_slot(slot);
            self.release_x0();
            self.pop("x0");
        }
        self.slot_op("str", "x0", slot);
    }

    /// Lets go of the strings, lists and other values a block's variables
    /// hold when the block ends, instead of when the slot is next written
    /// or the function returns: a loop body's big values don't live on into
    /// the next pass (so a file's `read_block` can refill the same block).
    /// The block's own value, in x0, is kept: reading a variable takes its
    /// own reference. `break`, `continue` and `return` skip this; the slot
    /// is then released as before.
    fn release_scope(&mut self, scope: &HashMap<String, usize>) {
        let mut refs: Vec<usize> = scope.values().copied().filter(|&s| self.slots[s]).collect();
        refs.sort_unstable();
        for slot in refs {
            self.clear_slot(slot);
        }
    }

    /// Release the slot's value now and clear it.
    fn clear_slot(&mut self, slot: usize) {
        self.push();
        self.load_slot(slot);
        self.release_x0();
        self.slot_op("str", "xzr", slot);
        self.pop("x0");
    }

    fn slot_addr(&mut self, slot: usize) {
        assert!(self.regs[slot].is_none(), "register slots have no address");
        let off = 16 + 8 * slot;
        if off <= 4095 {
            self.emit(format!("add x0, x29, #{off}"));
        } else {
            self.load_imm("x16", off as i64);
            self.emit("add x0, x29, x16");
        }
    }

    fn new_slot(&mut self, is_ref: bool) -> usize {
        self.slots.push(is_ref);
        let reg = if is_ref { None } else { self.free_reg() };
        if let Some(r) = reg {
            self.slot_regs |= 1 << r;
            if r >= 19 {
                self.used_regs |= 1 << r;
            }
        }
        self.regs.push(reg);
        self.slots.len() - 1
    }

    /// A register no variable or temporary holds: callee-saved x19..x26,
    /// or in a loop that calls nothing also x11..x15.
    fn free_reg(&self) -> Option<u8> {
        let busy = self.slot_regs | self.temp_regs;
        // x4..x7 survive a turn (bx_morestack keeps them); x11..x15 are
        // saved around it.
        let leaf: &[u8] = if self.leaf {
            &[11, 12, 13, 14, 15, 4, 5, 6, 7]
        } else {
            &[]
        };
        let saved = if self.frameless { 0..0 } else { 19..27u8 };
        saved
            .chain(leaf.iter().copied())
            .find(|r| busy & (1 << r) == 0)
    }

    /// Generates a loop. The first try lets it keep values in x11..x15; if
    /// the code then turns out to call anything (which would overwrite
    /// them), it is generated again without.
    fn leaf_loop(&mut self, body: &Block, gen: &mut dyn FnMut(&mut Self)) {
        let key = body as *const Block as usize;
        if self.leaf || self.not_leaf.contains(&key) {
            return gen(self);
        }
        let (body_len, slow_len, traps_len, sites_len) = (
            self.body.len(),
            self.slow_paths.len(),
            self.traps.len(),
            self.call_sites.len(),
        );
        self.leaf = true;
        gen(self);
        self.leaf = false;
        let calls = |t: &str| {
            t.lines()
                .map(str::trim)
                .any(|l| (l.starts_with("bl ") && l != "bl _bx_morestack") || l.starts_with("blr "))
        };
        if !calls(&self.body[body_len..]) && !self.slow_paths[slow_len..].iter().any(|p| calls(p)) {
            return;
        }
        self.body.truncate(body_len);
        self.slow_paths.truncate(slow_len);
        self.traps.truncate(traps_len);
        self.call_sites.truncate(sites_len);
        self.not_leaf.insert(key);
        gen(self);
    }

    /// `declare` for a `let` or `for` variable whose name starts at `key`:
    /// it gets a register only if enough are left for the hotter variables
    /// declared later in its scope (src/regprio.rs).
    fn declare_at(&mut self, key: usize, name: &str, is_ref: bool) -> usize {
        let hotter = self.reserve.get(&key).copied().unwrap_or(0);
        if hotter > 0 && !is_ref {
            let busy = self.slot_regs | self.temp_regs;
            let leaf: &[u8] = if self.leaf {
                &[11, 12, 13, 14, 15, 4, 5, 6, 7]
            } else {
                &[]
            };
            let free = (19..=26u8)
                .chain(leaf.iter().copied())
                .filter(|r| busy & (1 << r) == 0)
                .count();
            if free <= hotter {
                return self.declare_in_memory(name);
            }
        }
        self.declare(name, is_ref)
    }

    /// A variable kept on the stack even if a register is free.
    fn declare_in_memory(&mut self, name: &str) -> usize {
        self.slots.push(false);
        self.regs.push(None);
        let slot = self.slots.len() - 1;
        if self.positive.contains(name) {
            self.pos_slots.insert(slot);
        }
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.to_string(), slot);
        slot
    }

    fn declare(&mut self, name: &str, is_ref: bool) -> usize {
        let slot = self.new_slot(is_ref);
        if self.positive.contains(name) {
            self.pos_slots.insert(slot);
        }
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.to_string(), slot);
        slot
    }

    fn lookup(&self, name: &str) -> usize {
        *self
            .scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .expect("type checker guarantees variables are declared")
    }

    /// Branch target that aborts with a runtime error at the line of `span_start`.
    fn trap(&mut self, kind: Trap, span_start: usize) -> String {
        let l = self.label("trap");
        let msg = match kind {
            Trap::Overflow => "integer overflow",
            Trap::DivZero => "division by zero",
            Trap::Shift => "shift out of range",
            Trap::Bounds(..) => "list index out of bounds",
            Trap::ByteBounds(..) => "byte index out of bounds",
            Trap::ReadBounds(..) => "byte index out of bounds: reading",
            Trap::RecordSize(..) => "record size must be at least 1",
            Trap::DecOverflow => "Decimal overflow",
            Trap::Byte => "doesn't fit in a byte",
        };
        let loc = self.sm.runtime_loc(span_start, msg);
        let loc_label = self.string_label(&loc);
        let offs = self.owned_temps();
        self.traps.push((l.clone(), kind, loc_label, offs));
        l
    }

    fn field_index(&self, struct_ty: &Type, name: &str) -> (usize, bool) {
        let Type::Struct(sid) = struct_ty else {
            unreachable!("field of non-struct")
        };
        let fields = &self.chk.structs[*sid].fields;
        let i = fields
            .iter()
            .position(|(n, _)| n == name)
            .expect("checked field");
        (i, self.counted(&fields[i].1))
    }

    /// A pure Int/Bool operand that can be loaded straight into a register,
    /// with no evaluation and no stack traffic: a constant or a variable.
    fn simple(&self, e: &Expr) -> Option<Simple> {
        if let Some((_, slot, false)) = self.settled.iter().find(|(id, ..)| *id == e.id) {
            return Some(Simple::Slot(*slot));
        }
        if self.converted(e) {
            return None;
        }
        match &e.kind {
            ExprKind::Int(v) => Some(Simple::Imm(*v)),
            ExprKind::Bool(b) => Some(Simple::Imm(*b as i64)),
            ExprKind::Var(name)
                if matches!(self.ty(e), Type::Int | Type::Bool)
                    && !self.restless.contains(name) =>
            {
                Some(Simple::Slot(self.lookup(name)))
            }
            _ => None,
        }
    }

    fn load_simple(&mut self, reg: &str, s: Simple) {
        match s {
            Simple::Imm(v) => self.load_imm(reg, v),
            Simple::Slot(k) => self.slot_op("ldr", reg, k),
        }
    }

    /// Evaluates the Int operands of a binary operator and returns where they
    /// are: the left one in a register, the right one in a register or as a
    /// small immediate (`#n`, 0..=4095). Variables kept in registers are used
    /// in place; anything else lands in x0/x1.
    fn int_operands(&mut self, l: &Expr, r: &Expr) -> (String, String) {
        match self.simple(r) {
            Some(Simple::Imm(v)) if (0..=4095).contains(&v) => {
                let a = self.operand(l, "x0");
                (a, format!("#{v}"))
            }
            Some(rs) => {
                let a = self.operand(l, "x0");
                let b = self.simple_reg(rs, "x1");
                (a, b)
            }
            None => {
                if let Some(ls) = self.simple(l) {
                    self.expr(r, true);
                    let a = self.simple_reg(ls, "x1");
                    (a, "x0".to_string())
                } else {
                    self.expr(l, true);
                    let h = self.hold(!self.call_free(r));
                    self.expr(r, true);
                    let a = self.unhold_name(h, "x1");
                    (a, "x0".to_string())
                }
            }
        }
    }

    /// The register holding `e`'s value: its own register if it is a
    /// register variable, else `scratch` (or x0 for a computed value).
    fn operand(&mut self, e: &Expr, scratch: &str) -> String {
        if let ExprKind::Binary(BinOp::Mul, l, r) = &e.kind {
            if !self.chk.wrap[e.id] {
                if let Some(v) = self.hoisted_product(l, r, e.span.start) {
                    return v;
                }
            }
        }
        match self.simple(e) {
            Some(s) => self.simple_reg(s, scratch),
            None => {
                self.expr(e, true);
                // `mov x0, x2` just before: use x2 itself.
                if let Some(src) = self
                    .last_line()
                    .and_then(|l| l.strip_prefix("mov x0, "))
                    .map(str::to_string)
                {
                    if matches!(src.as_str(), "x2" | "x3") {
                        self.drop_last_line();
                        return src;
                    }
                }
                "x0".to_string()
            }
        }
    }

    /// The last instruction emitted, if the last line is one (not a label).
    fn last_line(&self) -> Option<&str> {
        let body = self.body.strip_suffix('\n')?;
        let line = &body[body.rfind('\n').map_or(0, |i| i + 1)..];
        line.strip_prefix("    ")
    }

    fn drop_last_line(&mut self) {
        let body = self.body.strip_suffix('\n').unwrap_or(&self.body);
        let cut = body.rfind('\n').map_or(0, |i| i + 1);
        self.body.truncate(cut);
    }

    /// Like `store_slot`, for a statement storing x0 into a variable, after
    /// which x0 is dead: if the variable lives in a register, the instruction
    /// that computed x0 writes the register directly instead.
    fn store_slot_dead(&mut self, slot: usize) {
        let Some(r) = self.regs[slot] else {
            return self.store_slot(slot);
        };
        let dst = format!("x{r}");
        let Some(last) = self.last_line().map(str::to_string) else {
            return self.store_slot(slot);
        };
        if let Some(src) = last.strip_prefix("mov x0, ") {
            self.drop_last_line();
            if src != dst {
                self.emit(format!("mov {dst}, {src}"));
            }
            return;
        }
        const OPS: [&str; 12] = [
            "add", "sub", "adds", "subs", "msub", "sdiv", "cset", "neg", "ldr", "and", "orr", "eor",
        ];
        if last.starts_with("b.vs ") {
            // `adds x0, a, b` + `b.vs trap`: a trap never comes back.
            let body = self.body.strip_suffix('\n').unwrap();
            let end_prev = body.rfind('\n').unwrap_or(0);
            let prev_start = body[..end_prev].rfind('\n').map_or(0, |i| i + 1);
            let prev = &body[prev_start..end_prev];
            for op in ["adds", "subs"] {
                let pat = format!("    {op} x0, ");
                if prev.starts_with(&pat) {
                    let new = format!("    {op} {dst}, {}", &prev[pat.len()..]);
                    self.body.replace_range(prev_start..end_prev, &new);
                    return;
                }
            }
        } else if let Some((op, rest)) = last.split_once(' ') {
            if OPS.contains(&op) {
                if let Some(rest) = rest.strip_prefix("x0, ") {
                    let rest = rest.to_string();
                    self.drop_last_line();
                    self.emit(format!("{op} {dst}, {rest}"));
                    return;
                }
            }
        }
        self.store_slot(slot)
    }

    /// After `place_addr`: the address as a load/store operand, folding a
    /// final `add x0, base, offset` into the operand itself.
    fn addr_operand(&mut self) -> String {
        if let Some(rest) = self
            .last_line()
            .and_then(|l| l.strip_prefix("add x0, "))
            .map(str::to_string)
        {
            let parts: Vec<&str> = rest.split(", ").collect();
            let reg = |p: &str| p.starts_with('x') && p[1..].parse::<u8>().is_ok();
            let ok = match parts.as_slice() {
                [a, b] => {
                    reg(a)
                        && (reg(b)
                            || b.strip_prefix('#')
                                .and_then(|n| n.parse::<u32>().ok())
                                .is_some_and(|n| n % 8 == 0 && n < 4096))
                }
                [a, b, "lsl #3"] => reg(a) && reg(b),
                _ => false,
            };
            if ok {
                self.drop_last_line();
                return format!("[{rest}]");
            }
        }
        "[x0]".to_string()
    }

    fn simple_reg(&mut self, s: Simple, scratch: &str) -> String {
        match s {
            Simple::Slot(k) if self.regs[k].is_some() => format!("x{}", self.regs[k].unwrap()),
            _ => {
                self.load_simple(scratch, s);
                scratch.to_string()
            }
        }
    }

    /// Can `e` be evaluated without calling anything (so caller-saved
    /// registers survive it)? Conservative: Int/Bool arithmetic on constants
    /// and variables only. (A failed overflow check calls panic, which never
    /// returns.) A list is only looked into without a call where it can be
    /// borrowed: otherwise its count goes up and down around it.
    fn call_free(&self, e: &Expr) -> bool {
        if self.converted(e) {
            return false;
        }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => true,
            ExprKind::Var(_) => matches!(self.ty(e), Type::Int | Type::Bool),
            ExprKind::Unary(UnOp::Case, x) => {
                self.named_case(x).is_some()
                    || matches!(x.kind, ExprKind::Var(_)) && self.can_borrow(x)
            }
            ExprKind::Unary(_, x) => {
                matches!(self.ty(e), Type::Int | Type::Bool) && self.call_free(x)
            }
            ExprKind::Binary(_, l, r) => {
                matches!(self.ty(l), Type::Int | Type::Bool)
                    && self.call_free(l)
                    && self.call_free(r)
            }
            // Reading an Int or Bool out of a list variable: a bounds check.
            ExprKind::Index { base, index } => {
                matches!(base.kind, ExprKind::Var(_))
                    && self.can_borrow(base)
                    && !self.chk.wrap[base.id]
                    && matches!(self.ty(e), Type::Int | Type::Bool)
                    && self.call_free(index)
            }
            ExprKind::Method { recv, args, .. } => {
                matches!(self.chk.callees[e.id], Some(Callee::Len))
                    && matches!(
                        (&recv.kind, self.ty(recv)),
                        (ExprKind::Var(_), Type::List(_))
                    )
                    && self.can_borrow(recv)
                    && args.is_empty()
            }
            _ => false,
        }
    }

    /// `place = place op v` with Int arithmetic, where computing the place
    /// and `v` calls nothing and changes nothing: (op, v).
    fn compound<'e>(&self, target: &Expr, value: &'e Expr) -> Option<(BinOp, &'e Expr)> {
        let ExprKind::Binary(op, l, r) = &value.kind else {
            return None;
        };
        if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul)
            || *self.ty(value) != Type::Int
            || self.chk.wrap[value.id]
            // Into a List[Byte]: what comes out has to fit.
            || self.chk.to_byte[value.id]
        {
            return None;
        }
        let p = as_place(target)?;
        if p.steps.is_empty() || !same_pure(target, l) || !self.call_free(r) {
            return None;
        }
        let pure = p.steps.iter().all(|st| match st {
            Step::Index { index, .. } => self.call_free(index),
            Step::Field { .. } => true,
        });
        pure.then_some((*op, &**r))
    }

    /// Can computing the address of this place call anything? (A shared
    /// list or struct along the way is copied first, which calls.)
    fn place_call_free(&self, target: &Expr) -> bool {
        let Some(p) = as_place(target) else {
            return false;
        };
        let root = self.lookup(p.root);
        p.steps.len() == 1
            && self.unique.contains(&root)
            && p.steps.iter().all(|st| match st {
                Step::Index { base_id, .. }
                    if matches!(self.chk.types[*base_id], Type::Map(..)) =>
                {
                    false
                }
                Step::Index { index, .. } => self.call_free(index),
                Step::Field { .. } => true,
            })
    }

    /// Keeps x0 while other code runs: in a scratch register if that code makes
    /// no calls, else in a free callee-saved register, else on the stack.
    fn hold(&mut self, crosses_call: bool) -> Hold {
        self.hold_owned(crosses_call, false)
    }

    /// `hold`, when x0 is not used again: the instruction that computed x0
    /// writes the holding register directly.
    fn hold_dead(&mut self, crosses_call: bool) -> Hold {
        let before = self.body.len();
        let h = self.hold(crosses_call);
        let Hold::Reg(r) = h else { return h };
        let mov = format!("mov x{r}, x0");
        if self.last_line() != Some(mov.as_str()) {
            return h;
        }
        self.drop_last_line();
        let Some(prev) = self.last_line().map(str::to_string) else {
            self.body.truncate(before);
            self.emit(mov);
            return h;
        };
        let (op, rest) = prev.split_once(' ').unwrap_or((prev.as_str(), ""));
        let retarget = matches!(op, "add" | "sub" | "ldr" | "mov" | "mul" | "msub" | "sdiv")
            && rest.starts_with("x0, ");
        if retarget && self.body.len() == before {
            let new = format!("{op} x{r}, {}", &rest[4..]);
            self.drop_last_line();
            self.emit(new);
        } else {
            self.emit(mov);
        }
        h
    }

    /// `owned_ref`: x0 is a reference this code owns. Those always go on the
    /// stack, where the stack map can find them if the process crashes.
    fn hold_owned(&mut self, crosses_call: bool, owned_ref: bool) -> Hold {
        if owned_ref {
            self.push_owned(true);
            return Hold::Mem;
        }
        if !crosses_call && self.ctemps < if self.leaf { 2 } else { 7 } {
            let r = 9 + self.ctemps;
            self.ctemps += 1;
            self.emit(format!("mov x{r}, x0"));
            return Hold::Reg(r);
        }
        let busy = self.slot_regs | self.temp_regs;
        let r = if self.leaf {
            self.free_reg()
        } else {
            (19..=26u8).find(|r| busy & (1 << r) == 0)
        };
        if let Some(r) = r {
            self.temp_regs |= 1 << r;
            if r >= 19 {
                self.used_regs |= 1 << r;
            }
            self.emit(format!("mov x{r}, x0"));
            return Hold::Reg(r);
        }
        self.push();
        Hold::Mem
    }

    /// Releases a hold and names the register with the value, to be used at
    /// once (a value on the stack is popped into `scratch`).
    fn unhold_name(&mut self, h: Hold, scratch: &str) -> String {
        match h {
            Hold::Reg(r) => {
                if self.temp_regs & (1 << r) == 0 {
                    self.ctemps -= 1;
                } else {
                    self.temp_regs &= !(1 << r);
                }
                format!("x{r}")
            }
            Hold::Mem => {
                self.pop(scratch);
                scratch.to_string()
            }
        }
    }

    /// Moves a held value into `reg`. Holds are released in reverse order.
    fn unhold(&mut self, h: Hold, reg: &str) {
        match h {
            Hold::Reg(r) => {
                if self.temp_regs & (1 << r) == 0 {
                    self.ctemps -= 1;
                } else {
                    self.temp_regs &= !(1 << r);
                }
                self.emit(format!("mov {reg}, x{r}"));
            }
            Hold::Mem => self.pop(reg),
        }
    }

    /// Jumps to `target` when `cond` is false. Comparisons of Ints branch
    /// directly on the flags instead of making a Bool first.
    fn branch_false(&mut self, cond: &Expr, target: &str) {
        self.branch(cond, target, false);
    }

    /// Jumps to `target` when `cond` is `when`, else falls through.
    /// Int comparisons branch on the flags without making a Bool first;
    /// `and`/`or`/`not` become control flow.
    fn branch(&mut self, cond: &Expr, target: &str, when: bool) {
        if !self.chk.wrap[cond.id] {
            match &cond.kind {
                ExprKind::Binary(op, l, r) => {
                    let int_cmp = matches!(self.ty(l), Type::Int | Type::Bool)
                        && matches!(
                            op,
                            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                        );
                    if int_cmp {
                        let (a, b) = self.int_operands(l, r);
                        if b == "#0" && matches!(op, BinOp::Eq | BinOp::Ne) {
                            let zero = (*op == BinOp::Eq) == when;
                            self.emit(format!(
                                "{} {a}, {target}",
                                if zero { "cbz" } else { "cbnz" }
                            ));
                            return;
                        }
                        self.emit(format!("cmp {a}, {b}"));
                        let (yes, no) = match op {
                            BinOp::Eq => ("eq", "ne"),
                            BinOp::Ne => ("ne", "eq"),
                            BinOp::Lt => ("lt", "ge"),
                            BinOp::Le => ("le", "gt"),
                            BinOp::Gt => ("gt", "le"),
                            _ => ("ge", "lt"),
                        };
                        self.emit(format!("b.{} {target}", if when { yes } else { no }));
                        return;
                    }
                    // `a and b` is false if either is; `a or b` true if either is.
                    let all = if when { BinOp::Or } else { BinOp::And };
                    if *op == all {
                        self.branch(l, target, when);
                        self.branch(r, target, when);
                        return;
                    }
                    if matches!(op, BinOp::And | BinOp::Or) {
                        let skip = self.label("sk");
                        self.branch(l, &skip, !when);
                        self.branch(r, target, when);
                        self.place(&skip);
                        return;
                    }
                }
                ExprKind::Unary(UnOp::Not, x) => {
                    self.branch(x, target, !when);
                    return;
                }
                _ => {}
            }
        }
        self.expr(cond, true);
        self.emit(format!(
            "{} x0, {target}",
            if when { "cbnz" } else { "cbz" }
        ));
    }

    /// Evaluates `e` for looking into it. Variables, and fields inside them,
    /// are borrowed (returns false); anything else is computed as an owned
    /// value (returns true) and must be released afterwards.
    fn base(&mut self, e: &Expr) -> bool {
        if self.can_borrow(e) {
            self.borrow(e);
            return false;
        }
        self.expr(e, true);
        !self.is_kept(e)
    }

    /// The text of `e`, a case of an enum that has them: it's in the case
    /// itself, and neither is ever freed.
    fn case_text(&mut self, e: &Expr) {
        self.case_texts = true;
        match &self.chk.callees[e.id] {
            // `Paid`: a name too, but not a variable's.
            Some(_) => self.expr(e, true),
            None => drop(self.base(e)),
        }
        self.emit("ldr x0, [x0, #16]");
    }

    /// Which case `x` is: the address of the case's descriptor, which every
    /// value of it starts with. A case that's written there needs no value.
    fn case_of(&mut self, x: &Expr) {
        if let Some(sid) = self.named_case(x) {
            return self.load_addr("x0", &format!("Ldesc{sid}"));
        }
        if self.can_borrow(x) {
            let at = self.borrowed_reg(x);
            self.emit(format!("ldr x0, [{at}, #8]"));
            return;
        }
        let owned = self.base(x);
        self.push_owned(owned);
        self.emit("ldr x0, [x0, #8]");
        self.drop_base(owned);
    }

    /// The case that `x` names (`Paid`), when it holds nothing.
    fn named_case(&self, x: &Expr) -> Option<usize> {
        match &self.chk.callees[x.id] {
            Some(Callee::Ctor(sid)) if self.chk.structs[*sid].fields.is_empty() => Some(*sid),
            _ => None,
        }
    }

    /// Is `e` a constant that kept_constant reads? It's never freed, so never
    /// counted either.
    fn is_kept(&self, e: &Expr) -> bool {
        !self.converted(e)
            && is_ref(&self.chk.types[e.id])
            && matches!(&self.chk.callees[e.id], Some(Callee::Func { sym, .. }) if crate::consts::is_hidden(sym))
    }

    /// Is `e` a variable, or a field inside one (`order.client.city`), that
    /// nothing changes while it's looked at?
    fn can_borrow(&self, e: &Expr) -> bool {
        !self.converted(e)
            && match &e.kind {
                ExprKind::Var(name) => !self.restless.contains(name),
                ExprKind::Field { base, .. } => {
                    matches!(self.ty(base), Type::Struct(_)) && self.can_borrow(base)
                }
                _ => false,
            }
    }

    /// What `can_borrow` says can be: x0, without a reference of its own.
    fn borrow(&mut self, e: &Expr) {
        self.borrow_into("x0", e);
    }

    /// The same, for looking into it: the register it's in now (the
    /// variable's own, or x0).
    fn borrowed_reg(&mut self, e: &Expr) -> String {
        if let ExprKind::Var(name) = &e.kind {
            if let Some(r) = self.regs[self.lookup(name)] {
                return format!("x{r}");
            }
        }
        self.borrow(e);
        "x0".to_string()
    }

    /// The same, in `reg`, touching no other register.
    fn borrow_into(&mut self, reg: &str, e: &Expr) {
        match &e.kind {
            ExprKind::Var(name) => {
                let slot = self.lookup(name);
                self.slot_op("ldr", reg, slot);
            }
            ExprKind::Field { base, name, .. } => {
                self.borrow_into(reg, base);
                let (fi, _) = self.field_index(self.ty(base), name);
                self.emit(format!("ldr {reg}, [{reg}, #{}]", 16 + 8 * fi));
            }
            _ => unreachable!("can_borrow said so"),
        }
    }

    /// A Map key in x0, as `base()`: true if it is an owned String to release
    /// afterwards (Int keys are plain values).
    fn key_base(&mut self, e: &Expr) -> bool {
        if let Some((_, slot, _)) = self.settled.iter().find(|(id, ..)| *id == e.id) {
            let slot = *slot;
            self.load_slot(slot);
            return false;
        }
        let owned = self.base(e);
        owned && self.counted(self.ty(e))
    }

    /// Stack top holds a base from `base()`, x0 holds the result. Drops the base
    /// (releasing it if owned), keeping x0.
    fn drop_base(&mut self, owned: bool) {
        if owned {
            self.emit("ldr x1, [sp]");
            self.emit("str x0, [sp]");
            self.emit("mov x0, x1");
            self.release_x0();
            self.pop("x0");
        } else {
            self.sp_add(16);
        }
    }

    // ------------------------------------------------------------ functions

    /// A function. One that only looks at some of its arguments has two
    /// entrances. A call that still holds the values takes `sym$look`, and
    /// nobody counts them. The ordinary one owns its arguments, like any
    /// function (a new process, a function used as a value, `x = f(x)`):
    /// it passes them on to the other, and lets go of them afterwards.
    ///
    /// One that gives an `Int?` or an `Int!` (or a Float or a Bool) has one
    /// more, `sym$bare`, which answers in two registers instead of a box:
    /// the value in x0, and in x1 whether it's there. (If not, x0 is 0, or
    /// the error.) The one with the ordinary name calls it and makes the box,
    /// for those who keep the answer as it is.
    fn func(&mut self, f: &Func) -> String {
        let sym = symbol(&f.module, &f.name, false);
        let looks = self.looks_at(&sym);
        let bare = self.bares.contains(&sym);
        let mut code = String::new();
        if (looks != 0 || bare) && self.is_whole_twice(f, &sym) {
            // As if it had no other entrance: when it calls itself, it's this one.
            self.looks.remove(&sym);
            self.bares.remove(&sym);
            code += &self.entrance(f, 0, Way::Body);
            self.looks.insert(sym.clone(), looks);
            if bare {
                self.bares.insert(sym);
                if looks != 0 {
                    // For the calls that keep the answer as it is.
                    code += &self.entrance(f, looks, Way::Boxed);
                }
            }
            return code + &self.entrance(f, looks, Way::Body);
        }
        if looks != 0 {
            code += &self.entrance(f, looks, Way::PassOn);
            // `c.count(words)` that changes `c`: `c` is handed over, and the
            // answer still comes in two registers.
            let answers = f.method.as_ref().is_some_and(|m| m.answers);
            let handed = self.handed.contains(&sym);
            if (answers || handed) && self.bares.contains(&sym) {
                code += &self.entrance(f, looks, Way::PassOnBare);
            }
        }
        if self.bares.contains(&sym) {
            code += &self.entrance(f, looks, Way::Boxed);
        }
        code + &self.entrance(f, looks, Way::Body)
    }

    /// A function that is called, and also started as a process: its ordinary
    /// entrance is the whole function once more. Passing on would take a second
    /// frame, and a small process would need 1 KB instead of 256 bytes.
    fn is_whole_twice(&self, f: &Func, sym: &str) -> bool {
        self.started.contains(sym)
            && self.cov.is_none() // (numbers each line as it's written: once)
            && !f.method.as_ref().is_some_and(|m| m.answers)
            && !self.handed.contains(sym)
            && crate::interfaces::arms(f).is_none()
    }

    /// The type of the value, for a function in `bares`, and the `ok` case
    /// that would hold it.
    fn bare_type(&self, f: &Func) -> Option<(Type, Option<usize>)> {
        let (x, fails) = match f.ret.as_ref()? {
            TypeExpr::Opt(x, _) => (x, false),
            TypeExpr::Res(Some(x), _) => (x, true),
            _ => return None,
        };
        let t = match x.plain()? {
            t @ (Type::Int | Type::Float | Type::Bool) => t,
            // (One byte alone is an Int.)
            Type::Byte => Type::Int,
            _ => return None,
        };
        if !fails {
            return Some((t, None));
        }
        let (eid, _) = self.chk.result_inner.iter().find(|(_, x)| **x == t)?;
        let ok = self.chk.enums[*eid].cases[0];
        Some((t, Some(ok)))
    }

    /// Is `e` a call that can answer in two registers, or the `m[k]` of a Map
    /// of numbers or Bools, which can too?
    fn bare_call(&self, e: &Expr) -> bool {
        if let ExprKind::Var(n) = &e.kind {
            return self.bare_answers.contains_key(n) && !self.converted(e);
        }
        if let ExprKind::Index { base, .. } = &e.kind {
            let scalar = matches!(self.ty(base), Type::Map(_, v) if needs_box(v));
            return scalar && !self.converted(e) && !self.taken.contains(&e.id);
        }
        let sym = match &self.chk.callees[e.id] {
            Some(Callee::Func {
                sym, ext: false, ..
            }) => sym,
            _ => return false,
        };
        let call = matches!(e.kind, ExprKind::Call { .. } | ExprKind::Method { .. });
        call && self.bares.contains(sym) && !self.converted(e)
    }

    /// Makes the call `e` (`bare_call`): x0 and x1 as `sym$bare` leaves them.
    fn two_registers(&mut self, e: &Expr) {
        if let ExprKind::Var(n) = &e.kind {
            let (value, there) = self.bare_answers[n];
            self.slot_op("ldr", "x0", value);
            self.slot_op("ldr", "x1", there);
            return;
        }
        if let ExprKind::Index { base, index } = &e.kind {
            let mo = self.base(base);
            self.push_owned(mo);
            let ko = self.key_base(index);
            self.push_owned(ko);
            self.emit("ldr x0, [sp, #16]");
            self.emit("ldr x1, [sp]");
            self.call("bx_map_look");
            let missing = self.label("miss");
            self.emit("mov x1, #0");
            self.emit(format!("cbz x0, {missing}"));
            self.emit("ldr x0, [x0]");
            self.emit("mov x1, #1");
            self.place(&missing);
            if ko || mo {
                let flag = self.new_slot(false);
                self.slot_op("str", "x1", flag);
                self.push();
                for (owned, at) in [(ko, 16), (mo, 32)] {
                    if owned {
                        self.emit(format!("ldr x0, [sp, #{at}]"));
                        self.release_x0();
                    }
                }
                self.pop("x0");
                self.slot_op("ldr", "x1", flag);
            }
            self.sp_add(32);
            return;
        }
        self.want_bare = true;
        self.expr_inner(e, true);
        if std::mem::take(&mut self.want_bare) {
            self.unbox(e);
        }
    }

    /// x0 holds the `T?` or the `T!` that `e` gives: x0 and x1 as `sym$bare`
    /// leaves them.
    fn unbox(&mut self, e: &Expr) {
        let missing = self.label("miss");
        let end = self.label("there");
        if matches!(self.ty(e), Type::Opt(_)) {
            self.emit(format!("cbz x0, {missing}"));
            self.push();
            self.emit("ldr x0, [x0, #16]");
            self.drop_base(true);
        } else {
            self.if_err(&missing);
            let inner = self.ok_type(e);
            self.unwrap_ok(&inner);
        }
        self.emit("mov x1, #1");
        self.emit(format!("b {end}"));
        self.place(&missing);
        self.emit("mov x1, #0");
        self.place(&end);
    }

    /// `e` gives the answer of a function whose code leaves it in x0 and
    /// `flag`.
    fn bare_end(&mut self, e: &Expr, flag: usize) {
        let err = self.chk.err_sid;
        if self.chk.okwrap[e.id] == Some(err) {
            // `catch e { ...; return e }`: an error, not a value.
            self.expr_inner(e, true);
            self.wrap_in(err);
            self.emit("mov x1, #0");
        } else if self.chk.wrap[e.id] || self.chk.okwrap[e.id].is_some() {
            self.expr_inner(e, true);
            self.emit("mov x1, #1");
        } else if matches!(e.kind, ExprKind::None) {
            self.emit("mov x0, #0");
            self.emit("mov x1, #0");
        } else if *self.ty(e) == Type::Never {
            return self.expr_inner(e, true);
        } else if self.bare_call(e) {
            self.two_registers(e);
        } else {
            self.expr_inner(e, true);
            self.unbox(e);
        }
        self.slot_op("str", "x1", flag);
    }

    /// Which arguments the function `sym` only looks at (bit i: argument i).
    fn looks_at(&self, sym: &str) -> u32 {
        self.looks.get(sym).copied().unwrap_or(0)
    }

    /// One of the entrances of `f`, whose caller keeps the arguments in
    /// `looks` (except for those that pass on).
    ///
    /// One that turns out to call nothing, and to hold nothing it has to let
    /// go of, is written a second time without a frame: no look at the
    /// stack's room, no registers to save. Only an error in it makes one
    /// (in the red zone every stack has), so the crash finds its caller.
    fn entrance(&mut self, f: &Func, looks: u32, way: Way) -> String {
        let label_n = self.label_n;
        match self.entrance_as(f, looks, way, false) {
            Ok(code) => code,
            Err(()) => {
                self.label_n = label_n;
                (self.leaf, self.frameless) = (true, true);
                let code = self.entrance_as(f, looks, way, true);
                (self.leaf, self.frameless) = (false, false);
                match code {
                    Ok(code) => code,
                    Err(()) => self.framed(f, looks, way),
                }
            }
        }
    }

    /// `entrance`, for a function that needs its frame after all: more values
    /// than there are registers.
    fn framed(&mut self, f: &Func, looks: u32, way: Way) -> String {
        let cov = self.no_frameless;
        self.no_frameless = true;
        let code = self.entrance_as(f, looks, way, false);
        self.no_frameless = cov;
        code.expect("with a frame, any function can be written")
    }

    /// `Err`: it should be written the other way, with a frame or without.
    fn entrance_as(
        &mut self,
        f: &Func,
        looks: u32,
        way: Way,
        frameless: bool,
    ) -> Result<String, ()> {
        self.reserve = crate::regprio::reserve(&f.body);
        let std = self.std_modules.iter().any(|m| *m == f.module);
        // `@unchecked(overflow)` / `@unchecked(bounds)`: one kind of check
        // off, in this function only.
        self.checks = f.keeps_check("overflow", self.unchecked, std);
        self.bounds = f.keeps_check("bounds", self.unchecked, std);
        self.cov_here = self.cov.is_some() && std == self.cov_std;
        self.body.clear();
        self.scopes = vec![HashMap::new()];
        self.slots.clear();
        self.regs.clear();
        self.slot_regs = 0;
        self.temp_regs = 0;
        self.used_regs = 0;
        self.ctemps = 0;
        self.slow_paths.clear();
        self.push_tags.clear();
        self.call_sites.clear();
        self.traps.clear();
        self.loops.clear();
        self.settled.clear();
        self.restless = restless_names(self.chk, &f.body);
        (self.given, self.passed) = crate::moves::given_away(self.chk, f);
        self.taken = crate::takes::taken(self.chk, f);
        self.depth = 0;
        self.max_depth = 0;
        self.ret_label = self.label("ret");
        // Unchecked arithmetic can wrap, so "stays positive" proves nothing.
        self.positive = if self.checks {
            positive_names(f)
        } else {
            HashSet::new()
        };
        self.pos_slots.clear();
        self.at_least.clear();

        let owned = |(i, p): (usize, &Param)| match way {
            Way::Boxed => false, // passed on as they came
            _ => param_is_ref(&p.ty) && (looks >> i & 1 != 0) == way.passes_on(),
        };
        let param_types: Vec<bool> = f.params.iter().enumerate().map(owned).collect();
        for (i, p) in f.params.iter().enumerate() {
            let slot = self.declare(&p.name, param_types[i]);
            self.slot_op("str", &format!("x{i}"), slot);
        }
        let want = f.ret.is_some();
        self.ends.clear();
        if want {
            crate::check::tails(&f.body, &mut self.ends);
            returned(&f.body, &mut self.ends);
            if f.method.as_ref().is_some_and(|m| m.answers) {
                // `self` goes to the caller too, whatever the answer is.
                let ends = std::cell::RefCell::new(&mut self.ends);
                each_expr(&f.body, &mut |e| {
                    if matches!(&e.kind, ExprKind::Var(n) if n == "self") {
                        ends.borrow_mut().remove(&e.id);
                    }
                });
            }
        }
        let sym = symbol(&f.module, &f.name, false);
        self.cur_sym = sym.clone();
        let bare = self.bares.contains(&sym);
        (self.bare_flag, self.want_bare) = (None, false);
        self.bare_answers.clear();
        self.bare_ends.clear();
        if bare && way == Way::Body {
            bare_ends(self.chk, &f.body, &mut self.bare_ends);
        }
        if bare && matches!(way, Way::Body | Way::PassOnBare) {
            self.bare_flag = Some(self.new_slot(false));
        }
        let among = |sym: &str| match looks {
            0 => sym.to_string(),
            _ => looking(sym),
        };
        if way != Way::Body {
            for (i, p) in f.params.iter().enumerate() {
                let slot = self.lookup(&p.name);
                self.slot_op("ldr", &format!("x{i}"), slot);
            }
            let to = match way {
                Way::Boxed | Way::PassOnBare => bared(&among(&sym)),
                _ => looking(&sym),
            };
            self.emit(format!("bl {to}"));
            let site = self.call_site();
            self.body.push_str(&site);
            if let (Way::PassOnBare, Some(flag)) = (way, self.bare_flag) {
                self.slot_op("str", "x1", flag);
            }
            if way == Way::Boxed {
                let missing = self.label("miss");
                self.emit(format!("cbz x1, {missing}"));
                match self.bare_type(f) {
                    Some((_, Some(ok))) => self.wrap_in(ok),
                    _ => self.call("bx_box"),
                }
                self.place(&missing);
            }
        } else if self.compute.contains(&sym) && !crate::llvm::leaf(f, self.chk) {
            // Compiled by LLVM: this function only owns the arguments (so a
            // crash releases them as usual) and runs the LLVM code on a
            // compute stack, passing lists borrowed (runtime/switch.s).
            for (i, p) in f.params.iter().enumerate() {
                let slot = self.lookup(&p.name);
                self.slot_op("ldr", &format!("x{i}"), slot);
            }
            let l = crate::llvm::llvm_name(&sym);
            self.emit(format!("adrp x16, _{l}@PAGE"));
            self.emit(format!("add x16, x16, _{l}@PAGEOFF"));
            self.emit("bl _bx_compute_call");
            let site = self.call_site();
            self.body.push_str(&site);
        } else {
            self.unit_ok = self.chk.unit_ok_of(&f.ret);
            self.block(&f.body, want);
            if let Some(ok) = self.unit_ok {
                // Finishing without a result of its own: success.
                let gives_result = match f.body.last().map(|s| &s.kind) {
                    Some(StmtKind::Expr(e)) => matches!(self.ty(e), Type::Enum(_) | Type::Never),
                    Some(StmtKind::Return(_)) => true,
                    _ => false,
                };
                if !gives_result {
                    self.wrap_in(ok);
                }
            }
        }

        let calls_nothing = self.max_depth == 0
            && self.slow_paths.is_empty()
            && !self.slots.contains(&true)
            && !self.body.contains("    bl");
        // (`--coverage` numbers each line as it's written: once.)
        let answers = f.method.as_ref().is_some_and(|m| m.answers);
        let can = calls_nothing
            && !answers
            && !self.no_frameless
            && self.cov.is_none()
            && f.name != "main";
        if frameless && !(can && self.regs.iter().all(|r| r.is_some())) || !frameless && can {
            return Err(());
        }

        // Callee-saved registers used for slots are saved after the slots.
        let save_off = 16 + 8 * self.slots.len();
        let saved: Vec<usize> = (19..=26usize)
            .filter(|r| self.used_regs & (1 << r) != 0)
            .collect();
        let nsave = (saved.len() + 1) & !1;
        let frame = (save_off + 8 * nsave + 15) & !15;
        let save_base = if save_off + 8 * nsave <= 504 {
            None
        } else {
            Some(())
        };
        let save_regs = |op: &str| -> String {
            let mut t = String::new();
            let (base, off0) = match save_base {
                None => ("x29".to_string(), save_off),
                Some(()) => {
                    let _ = writeln!(
                        t,
                        "    mov x16, #{}\n    movk x16, #{}, lsl #16\n    add x16, x29, x16",
                        save_off & 0xffff,
                        save_off >> 16
                    );
                    ("x16".to_string(), 0)
                }
            };
            for (k, pair) in saved.chunks(2).enumerate() {
                match pair {
                    [x, y] => {
                        let _ = writeln!(t, "    {op} x{x}, x{y}, [{base}, #{}]", off0 + 16 * k);
                    }
                    [x] => {
                        let single = if op == "stp" { "str" } else { "ldr" };
                        let _ = writeln!(t, "    {single} x{x}, [{base}, #{}]", off0 + 16 * k);
                    }
                    _ => unreachable!(),
                }
            }
            t
        };
        let look = looks != 0 && !way.passes_on();
        let bare = bare && matches!(way, Way::Body | Way::PassOnBare);
        let sym = match way {
            Way::PassOn => sym,
            Way::PassOnBare => bared(&sym),
            _ if bare => bared(&among(&sym)),
            _ => among(&sym),
        };
        let mut out = String::new();
        let _ = writeln!(out, "\n// fn {}", f.name);
        if sym == "_bx_main" {
            let _ = writeln!(out, ".globl {sym}");
        }
        let _ = writeln!(out, ".p2align 2\n{sym}:");
        if self.choose(f, look, bare, &mut out) {
            return Ok(out);
        }
        // Stack check: frame + temporaries (+ the exit sequence's one push).
        // `--like-c` stacks are fixed, so there is nothing to check.
        let need = frame + 16 * (self.max_depth + 2);
        let ok = self.label("stk");
        let more = self.label("more");
        let check = !self.like_c && !frameless;
        if check {
            out.push_str("    ldr x9, [x28]\n");
            if need <= 4095 {
                let _ = writeln!(out, "    sub x10, sp, #{need}");
            } else {
                let _ = writeln!(
                    out,
                    "    mov x10, #{}\n    movk x10, #{}, lsl #16\n    sub x10, sp, x10",
                    need & 0xffff,
                    need >> 16
                );
            }
            // The common case falls through; growing the stack is out of line.
            let _ = writeln!(out, "    cmp x10, x9\n    b.lo {more}\n{ok}:");
        } else {
            let _ = writeln!(out, "{ok}:");
        }
        if frameless {
        } else if frame <= 504 {
            let _ = writeln!(out, "    stp x29, x30, [sp, #-{frame}]!");
        } else {
            if frame <= 4095 {
                let _ = writeln!(out, "    sub sp, sp, #{frame}");
            } else {
                let _ = writeln!(
                    out,
                    "    mov x16, #{}\n    movk x16, #{}, lsl #16\n    sub sp, sp, x16",
                    frame & 0xffff,
                    frame >> 16
                );
            }
            out.push_str("    stp x29, x30, [sp]\n");
        }
        if !frameless {
            out.push_str("    mov x29, sp\n");
        }
        out.push_str(&save_regs("stp"));
        // Reference slots start empty so overwriting/releasing them is always safe.
        for (k, &r) in self.slots.iter().enumerate().skip(f.params.len()) {
            if r {
                let _ = writeln!(out, "    str xzr, [x29, #{}]", 16 + 8 * k);
            }
        }
        let refs: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, r)| **r)
            .map(|(k, _)| k)
            .collect();
        let mut epi = String::new();
        // A `var fn` with an answer leaves its changed `self` with the worker,
        // last of all: nothing runs before the caller takes it.
        // (The other entrances only pass it on.)
        let answers = way == Way::Body && f.method.as_ref().is_some_and(|m| m.answers);
        let refs: Vec<usize> = refs.into_iter().filter(|k| !answers || *k != 0).collect();
        if !refs.is_empty() {
            // Often nothing is left in them (moved out, or never set), or
            // others keep the value too: then the runtime isn't needed.
            epi.push_str("    str x0, [sp, #-16]!\n");
            for &k in &refs {
                let _ = writeln!(
                    epi,
                    "    ldr x0, [x29, #{}]\n    cbz x0, Lkept{k}_@",
                    16 + 8 * k
                );
                if refs.len() <= 4 {
                    let _ = writeln!(
                        epi,
                        "    tbnz x0, #0, Lkept{k}_@\n    ldr x16, [x0]\n    subs x16, x16, #1\n    b.le Llast{k}_@\n    str x16, [x0]\n    b Lkept{k}_@\nLlast{k}_@:"
                    );
                }
                epi.push_str(&ccall_text("_bx_release"));
                let _ = writeln!(epi, "Lkept{k}_@:");
            }
            epi.push_str("    ldr x0, [sp], #16\n");
        }
        let letting_go = epi.len();
        if answers {
            let _ = match self.regs[0] {
                Some(r) => writeln!(epi, "    mov x16, x{r}"),
                None => writeln!(epi, "    ldr x16, [x29, #16]"),
            };
            let _ = writeln!(epi, "    str x16, [x28, #{CHANGED_AT}]");
        }
        if let Some(flag) = self.bare_flag {
            let _ = match self.regs[flag] {
                Some(r) => writeln!(epi, "    mov x1, x{r}"),
                None => writeln!(epi, "    ldr x1, [x29, #{}]", 16 + 8 * flag),
            };
        }
        epi.push_str(&save_regs("ldp"));
        // With no temporaries ever pushed, sp is still x29 here.
        if self.max_depth > 0 || !refs.is_empty() {
            epi.push_str("    mov sp, x29\n");
        }
        if frameless {
        } else if frame <= 504 {
            let _ = writeln!(epi, "    ldp x29, x30, [sp], #{frame}");
        } else {
            epi.push_str("    ldp x29, x30, [sp]\n");
            if frame <= 4095 {
                let _ = writeln!(epi, "    add sp, sp, #{frame}");
            } else {
                let _ = writeln!(
                    epi,
                    "    mov x16, #{}\n    movk x16, #{}, lsl #16\n    add sp, sp, x16",
                    frame & 0xffff,
                    frame >> 16
                );
            }
        }
        epi.push_str("    ret\n");
        let short = epi[letting_go..].to_string();

        // A jump that only leads to the return (a `return`, or the end of an
        // `if` branch in tail position) becomes a copy of the short exit code:
        // a taken branch costs more than a few extra instructions.
        let mut body = std::mem::take(&mut self.body);
        // (Each copy has labels of its own.)
        let copy = |g: &mut Self| epi.replace('@', g.label("e").trim_start_matches('L'));
        if refs.len() <= 2 {
            let mut exits = vec![self.ret_label.clone()];
            for line in body.lines().rev() {
                if line.starts_with('L') && line.ends_with(':') {
                    exits.push(line.trim_end_matches(':').to_string());
                } else {
                    break;
                }
            }
            // The end of a long `else if` chain has a label for each `if`.
            let exits: HashSet<&str> = exits.iter().map(String::as_str).collect();
            let mut with_exits = String::with_capacity(body.len() + 4 * epi.len());
            for line in body.split_inclusive('\n') {
                let to = line.strip_prefix("    b ").map(str::trim_end);
                if to.is_some_and(|l| exits.contains(l)) {
                    with_exits.push_str(&copy(self));
                } else {
                    with_exits.push_str(line);
                }
            }
            body = with_exits;
        }
        // The answer just left the only place there is: nothing to let go of.
        let emptied = match refs[..] {
            [k] => body.ends_with(&format!("    str xzr, [x29, #{}]\n", 16 + 8 * k)),
            _ => false,
        };
        out.push_str(&body);
        if emptied {
            out.push_str(&short);
        }
        let ret = format!(" {}\n", self.ret_label);
        if !emptied || out.contains(&ret) || self.slow_paths.iter().any(|p| p.contains(&ret)) {
            let _ = writeln!(out, "{}:", self.ret_label);
            out.push_str(&copy(self));
        }
        if check {
            let _ = writeln!(out, "{more}:");
            let _ = writeln!(
                out,
                "    mov x9, #{}\n    movk x9, #{}, lsl #16",
                need & 0xffff,
                need >> 16
            );
            // Which arguments are this function's to let go of, should the
            // process have to stop here (bit i: argument i). One that passes
            // on was handed them all.
            let mine = |(i, p): (usize, &Param)| {
                let its = param_is_ref(&p.ty) && (way.passes_on() || looks >> i & 1 == 0);
                (its as u32) << i
            };
            let mine: u32 = f.params.iter().enumerate().map(mine).sum();
            if mine != 0 {
                let _ = writeln!(out, "    movk x9, #{mine}, lsl #48");
            }
            let _ = writeln!(
                out,
                "    mov x10, x30\n    bl _bx_morestack\n    mov x30, x10\n    b {ok}"
            );
        }
        for p in &self.slow_paths {
            out.push_str(p);
        }
        let fn_end = self.label("fnend");
        let fn_refs = self.label("frefs");
        let fn_name = self.label("fname");
        let traps = std::mem::take(&mut self.traps);
        for (label, kind, loc, offs) in &traps {
            let msg = match kind {
                Trap::Overflow => "Lmsg_overflow",
                Trap::DivZero => "Lmsg_divzero",
                Trap::Shift => "Lmsg_shift",
                Trap::Bounds(..)
                | Trap::ByteBounds(..)
                | Trap::ReadBounds(..)
                | Trap::RecordSize(..) => "Lmsg_bounds",
                Trap::DecOverflow => "Lmsg_decoverflow",
                Trap::Byte => "Lmsg_bounds",
            };
            let _ = writeln!(out, "{label}:");
            if frameless {
                out.push_str("    stp x29, x30, [sp, #-16]!\n    mov x29, sp\n");
            }
            if let Trap::ReadBounds(at, len, w) = kind {
                let _ = writeln!(
                    out,
                    "    mov x16, {at}\n    mov x17, {len}\n    mov x2, x16\n    mov x3, x17\n    mov x4, #{w}"
                );
            }
            if let Trap::Byte = kind {
                out.push_str("    mov x2, x0\n");
            }
            if let Trap::RecordSize(r) = kind {
                let _ = writeln!(out, "    mov x16, {r}\n    mov x2, x16");
            }
            if let Trap::Bounds(idx, len) | Trap::ByteBounds(idx, len) = kind {
                // Index in x2 and length in x3 for the message (through x16
                // and x17, in case they are each other's registers).
                let _ = writeln!(
                    out,
                    "    mov x16, {idx}\n    mov x17, {len}\n    mov x2, x16\n    mov x3, x17"
                );
            }
            let _ = writeln!(
                out,
                "    adrp x0, {msg}@PAGE\n    add x0, x0, {msg}@PAGEOFF\n    adrp x1, {loc}@PAGE\n    add x1, x1, {loc}@PAGEOFF"
            );
            let site = if offs.is_empty() {
                String::new()
            } else {
                let l = self.label("cs");
                self.call_sites.push((l.clone(), offs.clone()));
                format!("{l}:\n")
            };
            let f = if matches!(kind, Trap::Bounds(..)) {
                "_bx_panic_bounds"
            } else if matches!(kind, Trap::ByteBounds(..)) {
                "_bx_panic_byte_bounds"
            } else if matches!(kind, Trap::ReadBounds(..)) {
                "_bx_panic_read_bounds"
            } else if matches!(kind, Trap::RecordSize(..)) {
                "_bx_panic_record_size"
            } else if matches!(kind, Trap::Byte) {
                "_bx_panic_not_a_byte"
            } else {
                "_bx_panic"
            };
            out.push_str(&ccall_text_at(f, &site));
        }
        let _ = writeln!(out, "{fn_end}:");
        // Frame table entry: which stack slots of this function's frame hold
        // references (offsets from x29), for releasing them if it crashes.
        let offs: Vec<String> = refs.iter().map(|&k| (16 + 8 * k).to_string()).collect();
        let fn_calls = self.label("fcalls");
        // `rule.test(path)` goes through a function that nobody wrote: whoever
        // called it acts (bx_acting, runtime/sched.c). Not -1, the standard
        // library's own business, which needs no permission.
        let owner = if crate::held::made(&f.name) {
            crate::behaviour::NOBODYS
        } else {
            self.owners.get(&f.module).copied().unwrap_or(0)
        };
        let _ = writeln!(
            self.frames,
            "    .quad {sym}, {fn_end}, {fn_refs}, {fn_name}, {fn_calls}, {owner}"
        );
        let sites = std::mem::take(&mut self.call_sites);
        let mut lists = String::new();
        let _ = write!(
            self.frame_data,
            ".p2align 3\n{fn_calls}:\n    .quad {}\n",
            sites.len()
        );
        for (i, (l, offs)) in sites.iter().enumerate() {
            let ol = format!("{fn_calls}_{i}");
            let _ = writeln!(self.frame_data, "    .quad {l}, {ol}");
            let o: Vec<String> = offs.iter().map(|x| x.to_string()).collect();
            let _ = writeln!(lists, "{ol}:\n    .quad {}, {}", offs.len(), o.join(", "));
        }
        self.frame_data.push_str(&lists);
        let _ = writeln!(
            self.frame_data,
            ".p2align 3\n{fn_refs}:\n    .quad {}{}{}",
            offs.len(),
            if offs.is_empty() { "" } else { ", " },
            offs.join(", ")
        );
        let _ = writeln!(
            self.frame_data,
            "{fn_name}:\n    .asciz \"{}\"",
            escape(&crate::records::shown_name(&f.name))
        );
        self.nframes += 1;
        if (need > 4095 || self.big_types) && !crate::target::x86_64() {
            out = far_offsets(&out);
        }
        Ok(self.long_branches(out))
    }

    /// Conditional branches reach ±1 MB (`tbz`/`tbnz`: ±32 KB), and error and
    /// slow paths sit at the function's end. In a function too big for that,
    /// each becomes an inverted branch over a plain `b` (±128 MB).
    fn long_branches(&mut self, text: String) -> String {
        let lines = text.lines().count();
        let (cond, tb) = (lines > 60_000, lines > 6_000);
        if !cond && !tb {
            return text;
        }
        let invert = |c: &str| -> Option<&'static str> {
            Some(match c {
                "eq" => "ne",
                "ne" => "eq",
                "hs" | "cs" => "lo",
                "lo" | "cc" => "hs",
                "hi" => "ls",
                "ls" => "hi",
                "ge" => "lt",
                "lt" => "ge",
                "gt" => "le",
                "le" => "gt",
                "mi" => "pl",
                "pl" => "mi",
                "vs" => "vc",
                "vc" => "vs",
                _ => return None,
            })
        };
        let mut out = String::with_capacity(text.len() + text.len() / 8);
        for line in text.lines() {
            let t = line.trim_start();
            let (op, rest) = t.split_once(' ').unwrap_or((t, ""));
            let args: Vec<&str> = rest.split(", ").collect();
            let target = args.last().copied().unwrap_or("");
            let long = match op {
                _ if !target.starts_with('L') => None,
                "cbz" | "cbnz" if cond => {
                    let inv = if op == "cbz" { "cbnz" } else { "cbz" };
                    Some(format!("{inv} {}, ", args[0]))
                }
                "tbz" | "tbnz" if tb => {
                    let inv = if op == "tbz" { "tbnz" } else { "tbz" };
                    Some(format!("{inv} {}, {}, ", args[0], args[1]))
                }
                _ if cond && op.starts_with("b.") => invert(&op[2..]).map(|c| format!("b.{c} ")),
                _ => None,
            };
            match long {
                Some(skip) => {
                    let over = self.label("far");
                    let _ = writeln!(out, "    {skip}{over}\n    b {target}\n{over}:");
                }
                None => {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        out
    }

    fn block(&mut self, b: &Block, want: bool) {
        let saved = self.slot_regs;
        self.scopes.push(HashMap::new());
        for (i, s) in b.iter().enumerate() {
            self.stmt(s, want && i + 1 == b.len());
        }
        let scope = self.scopes.pop().unwrap();
        self.release_scope(&scope);
        // Variables of the block are gone: their registers are free again.
        self.slot_regs = saved;
    }

    // ------------------------------------------------------------ statements

    fn stmt(&mut self, s: &Stmt, keep: bool) {
        // Statements the compiler wrote (zero-width) aren't lines of yours
        // to cover.
        if self.cov_here && s.span.start != s.span.end {
            let cov = self.cov.as_mut().expect("cov_here");
            let k = cov.len();
            cov.push(s.span.start);
            // x16/x17 hold nothing between statements.
            // Only x16/x17 (free between statements), and nothing that
            // changes the condition flags.
            self.emit("adrp x16, _bx_cov@PAGE");
            self.emit("add x16, x16, _bx_cov@PAGEOFF");
            if k < 4096 {
                self.emit(format!("add x16, x16, #{k}"));
            } else {
                self.load_imm("x17", k as i64);
                self.emit("add x16, x16, x17");
            }
            self.emit("mov w17, #1");
            self.emit("strb w17, [x16]");
        }
        match &s.kind {
            StmtKind::Let {
                name,
                name_span,
                value,
                ..
            } => {
                // What a `var fn` with an answer changes is let go of for the
                // call; the next line puts it back.
                if name.starts_with(crate::check::ANSWER) {
                    self.giving = match &value.kind {
                        ExprKind::Method { recv: on, .. } => self.handed_over(on, value),
                        ExprKind::Call { args, .. } => self.handed_over(&args[0].value, value),
                        _ => None,
                    };
                }
                if self.giving.is_some() && self.bare_call(value) {
                    // It's read once, by the statement after that one.
                    self.two_registers(value);
                    self.giving = None;
                    let there = self.new_slot(false);
                    self.slot_op("str", "x1", there);
                    let v = self.new_slot(false);
                    self.store_slot(v);
                    self.bare_answers.insert(name.clone(), (v, there));
                    return;
                }
                // (`$answer` is one name for all of them: this one is a box.)
                self.bare_answers.remove(name);
                self.expr(value, true);
                self.giving = None;
                // Declared after evaluating, so `let x = x + 1` reads the outer `x`.
                let r = self.val_ref(value);
                let slot = self.declare_at(name_span.start, name, r);
                self.store_slot_dead(slot);
            }
            StmtKind::Assign { target, value }
                if as_place(target).is_some_and(|p| p.steps.is_empty()) =>
            {
                // Plain `x = value`: the slot releases the old value itself.
                let root = self.lookup(as_place(target).unwrap().root);
                self.giving = self.handed_over(target, value);
                self.emptied = None;
                self.expr(value, true);
                self.giving = None;
                if self.emptied.take() == Some(root) {
                    // Nothing is there to let go of.
                    self.slot_op("str", "x0", root);
                } else {
                    self.store_slot_dead(root);
                }
            }
            StmtKind::Assign { target, value }
                if !self.counted(self.ty(target)) && self.simple(value).is_some() =>
            {
                // `xs[i] = 0`, `p.x = n`: no stack traffic, nothing to release.
                let sv = self.simple(value).unwrap();
                let byte = self.place_addr(target);
                let at = self.addr_operand();
                if let Simple::Imm(0) = sv {
                    self.emit(if byte {
                        format!("strb wzr, {at}")
                    } else {
                        format!("str xzr, {at}")
                    });
                } else {
                    let r = self.simple_reg(sv, "x2");
                    if byte {
                        self.emit(format!("strb w{}, {at}", &r[1..]));
                    } else {
                        self.emit(format!("str {r}, {at}"));
                    }
                }
            }
            StmtKind::Assign { target, value }
                if !self.counted(self.ty(target)) && self.compound(target, value).is_some() =>
            {
                // `xs[i] = xs[i] + v`: find the cell once, then read,
                // compute and write it.
                let (op, rhs) = self.compound(target, value).unwrap();
                let byte = self.place_addr(target);
                let ha = self.hold_dead(false);
                let addr = match ha {
                    Hold::Reg(r) => format!("x{r}"),
                    Hold::Mem => {
                        self.emit("ldr x1, [sp]");
                        "x1".to_string()
                    }
                };
                self.emit(if byte {
                    format!("ldrb w0, [{addr}]")
                } else {
                    format!("ldr x0, [{addr}]")
                });
                let hv = self.hold_dead(false);
                let b = match self.simple(rhs) {
                    Some(Simple::Imm(v)) if (0..=4095).contains(&v) => format!("#{v}"),
                    _ => self.operand(rhs, "x1"),
                };
                let a = self.unhold_name(hv, "x17");
                self.int_arith(op, a, b, rhs, value.span.start, false);
                let addr = self.unhold_name(ha, "x1");
                self.emit(if byte {
                    format!("strb w0, [{addr}]")
                } else {
                    format!("str x0, [{addr}]")
                });
            }
            StmtKind::Assign { target, value } if !self.counted(self.ty(target)) => {
                // An Int or Bool into a list item or field: value first,
                // kept in a register while the cell is found.
                let mark = self.settle_indexes(target, &mut std::iter::once(value));
                self.expr(value, true);
                let h = self.hold(!self.place_call_free(target));
                let byte = self.place_addr(target);
                let at = self.addr_operand();
                let v = self.unhold_name(h, "x2");
                if byte {
                    self.emit(format!("strb w{}, {at}", &v[1..]));
                } else {
                    self.emit(format!("str {v}, {at}"));
                }
                self.drop_settled(mark);
            }
            StmtKind::Assign { target, value } => {
                let mark = self.settle_indexes(target, &mut std::iter::once(value));
                self.giving = self.handed_over(target, value);
                self.expr(value, true);
                self.giving = None;
                let o = self.val_ref(value);
                self.push_owned(o);
                let byte = self.place_addr(target);
                self.emit("mov x1, x0");
                self.pop("x2");
                if byte {
                    self.emit("strb w2, [x1]");
                } else {
                    self.emit("ldr x0, [x1]");
                    self.emit("str x2, [x1]");
                }
                if self.counted(self.ty(target)) {
                    self.release_x0();
                }
                self.drop_settled(mark);
            }
            StmtKind::While { .. } | StmtKind::For { .. } if self.outline_call(s) => {}
            StmtKind::While { cond, body } => {
                self.leaf_loop(body, &mut |g| g.while_loop(cond, body))
            }
            StmtKind::Spawn(call) => self.spawn(call, false),
            StmtKind::For {
                var,
                var_span,
                iter,
                body,
            } => self.leaf_loop(body, &mut |g| g.for_loop(var, var_span.start, iter, body)),
            StmtKind::Break => {
                let (_, l, depth) = self.loops.last().expect("checked").clone();
                self.unwind_to(depth);
                self.emit(format!("b {l}"));
            }
            StmtKind::Continue => {
                let (l, _, depth) = self.loops.last().expect("checked").clone();
                self.unwind_to(depth);
                self.emit(format!("b {l}"));
            }
            StmtKind::Return(value) => {
                if let Some(v) = value {
                    self.expr(v, true);
                } else if let Some(ok) = self.unit_ok {
                    self.wrap_in(ok);
                }
                self.release_temps(0);
                let l = self.ret_label.clone();
                self.emit(format!("b {l}"));
            }
            StmtKind::Expr(e) => self.expr_stmt(e, keep),
        }
    }

    /// A loop LLVM compiled on its own (src/outline.rs): passes it the
    /// variables it uses in an environment on the stack, one 16-byte cell
    /// each, and loads back the ones it changed. False if the loop at
    /// `at` isn't one.
    fn outline_call(&mut self, s: &Stmt) -> bool {
        let Some(which) = crate::outline::loop_id(s) else {
            return false;
        };
        let Some(o) = self.outlined.get(&(self.cur_sym.clone(), which)).cloned() else {
            return false;
        };
        use crate::outline::CapKind;
        for c in &o.caps {
            let slot = self.lookup(&c.name);
            if c.kind == CapKind::ListMut && !self.unique.contains(&slot) {
                // Unshared first, so the loop writes into it in place.
                if self.regs[slot].is_some() {
                    self.load_slot(slot);
                    self.push();
                    self.emit("mov x0, sp");
                    self.make_unique_at();
                    self.pop("x0");
                    self.slot_op("str", "x0", slot);
                } else {
                    self.slot_addr(slot);
                    self.make_unique_at();
                }
            }
        }
        for c in &o.caps {
            let slot = self.lookup(&c.name);
            self.load_slot(slot);
            self.push();
        }
        self.emit("mov x0, sp");
        let l = crate::llvm::llvm_name(&o.sym);
        self.emit(format!("adrp x16, _{l}@PAGE"));
        self.emit(format!("add x16, x16, _{l}@PAGEOFF"));
        self.emit("bl _bx_compute_call");
        let site = self.call_site();
        self.body.push_str(&site);
        let n = o.caps.len();
        for (i, c) in o.caps.iter().enumerate() {
            if c.written {
                let slot = self.lookup(&c.name);
                if c.kind == CapKind::Dec {
                    // The loop made a new Decimal (owned): the old one goes.
                    self.load_slot(slot);
                    self.release_x0();
                }
                self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - 1 - i)));
                self.slot_op("str", "x0", slot);
            }
        }
        self.sp_add(16 * n);
        true
    }

    fn while_loop(&mut self, cond: &Expr, body: &Block) {
        // The test is at the bottom: one branch per turn, not two.
        let top = self.label("while");
        let cont = self.label("wnext");
        let test = self.label("wtest");
        let done = self.label("wend");
        let mark = self.hoist_unique(Some(cond), body, None);
        self.emit(format!("b {test}"));
        self.place(&top);
        self.loops.push((cont.clone(), done.clone(), self.depth));
        self.block(body, false);
        self.loops.pop();
        self.place(&cont);
        self.reductions();
        self.place(&test);
        self.branch(cond, &top, true);
        self.place(&done);
        self.end_hoist(mark);
    }

    fn expr_stmt(&mut self, e: &Expr, keep: bool) {
        if matches!(e.kind, ExprKind::If { .. } | ExprKind::Match { .. }) {
            self.expr(e, keep);
        } else {
            self.expr(e, true);
            if !keep && self.val_ref(e) && *self.ty(e) != Type::Never {
                self.release_x0();
            }
        }
    }

    fn for_loop(&mut self, var: &str, key: usize, iter: &ForIter, body: &Block) {
        let top = self.label("for");
        let cont = self.label("fnext");
        let done = self.label("fend");
        let saved_regs = self.slot_regs;
        self.scopes.push(HashMap::new());
        match iter {
            ForIter::Range(a, b) => {
                // `0..n` with `n` a variable the loop never sets: compare
                // with `n` itself instead of a copy.
                let fixed_end = match &b.kind {
                    ExprKind::Var(n)
                        if self.simple(b).is_some() && !assigns(body, n) && n != var =>
                    {
                        Some(self.lookup(n))
                    }
                    _ => None,
                };
                let end = if let Some(end) = fixed_end {
                    self.expr(a, true);
                    end
                } else {
                    self.expr(a, true);
                    self.push();
                    self.expr(b, true);
                    let end = self.new_slot(false);
                    self.store_slot(end);
                    self.pop("x0");
                    end
                };
                let i = self.declare_at(key, var, false);
                self.store_slot_dead(i);
                // Room for every item the loop pushes, in one allocation.
                for (list, kind) in pushed_once(self.chk, body) {
                    if list == var {
                        continue;
                    }
                    let l = self.lookup(&list);
                    self.slot_op("ldr", "x1", end);
                    self.slot_op("ldr", "x2", i);
                    self.emit("sub x1, x1, x2");
                    self.emit(format!("mov x2, #{kind}"));
                    self.slot_op("ldr", "x0", l);
                    self.call("bx_list_reserve");
                }
                // `for i in 0..xs.len()`: if the loop never changes i or the
                // length of xs, every `xs[i]` in it is in bounds.
                let bound_list = match (&a.kind, &b.kind) {
                    (ExprKind::Int(start), ExprKind::Method { recv, args, .. })
                        if *start >= 0
                            && args.is_empty()
                            && matches!(self.chk.callees[b.id], Some(Callee::Len))
                            && matches!(self.ty(recv), Type::List(_))
                            && !assigns(body, var) =>
                    {
                        match &recv.kind {
                            ExprKind::Var(xs)
                                if !assigns(body, xs) && !pushes(self.chk, body, xs) =>
                            {
                                Some(self.lookup(xs))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(l) = bound_list {
                    self.in_bounds.push((i, l));
                }
                let mark = self.hoist_unique(None, body, Some(var));
                // The test is at the bottom: one branch per turn, not two.
                let test = self.label("ftest");
                self.emit(format!("b {test}"));
                self.place(&top);
                self.loops.push((cont.clone(), done.clone(), self.depth));
                self.block(body, false);
                self.loops.pop();
                self.place(&cont);
                let ir = self.simple_reg(Simple::Slot(i), "x0");
                self.emit(format!("add {ir}, {ir}, #1"));
                if ir == "x0" {
                    self.store_slot(i);
                }
                self.reductions();
                self.place(&test);
                let ir = self.simple_reg(Simple::Slot(i), "x0");
                let er = self.simple_reg(Simple::Slot(end), "x1");
                self.emit(format!("cmp {ir}, {er}"));
                self.emit(format!("b.lt {top}"));
                self.place(&done);
                self.end_hoist(mark);
                if bound_list.is_some() {
                    self.in_bounds.pop();
                }
            }
            ForIter::List(list) if matches!(self.ty(list), Type::Chan(_)) => {
                let Type::Chan(item) = self.ty(list) else {
                    unreachable!()
                };
                let item_ref = self.counted(item);
                self.expr(list, true);
                let ch = self.new_slot(true);
                self.store_slot(ch);
                let x = self.declare_at(key, var, item_ref);
                self.place(&top);
                self.load_slot(ch);
                self.emit(format!("mov x1, #{}", self.recv_how(item, false)));
                self.call("bx_chan_recv");
                let got = self.label("got");
                self.emit("cmp x0, #1");
                self.emit(format!("b.ne {got}"));
                self.emit("bl _bx_park");
                self.emit(format!("b {top}"));
                self.place(&got);
                self.emit("cmp x0, #2");
                self.emit(format!("b.eq {done}"));
                self.emit("mov x0, x1");
                self.store_slot(x);
                self.loops.push((cont.clone(), done.clone(), self.depth));
                self.block(body, false);
                self.loops.pop();
                self.place(&cont);
                if item_ref {
                    // Nobody can read it any more, and the next may be long in coming.
                    self.clear_slot(x);
                }
                self.reductions();
                self.emit(format!("b {top}"));
                self.place(&done);
                self.clear_slot(ch);
            }
            ForIter::List(list) => {
                let Type::List(item) = self.ty(list) else {
                    unreachable!("checked")
                };
                self.expr(list, true);
                let l = self.new_slot(true);
                self.store_slot(l);
                let idx = self.new_slot(false);
                self.slot_op("str", "xzr", idx);
                // The loop holds its own reference to the list, which nothing
                // can change: its items stay alive without being counted, and
                // its length and items can stay in registers.
                let x = self.declare_at(key, var, false);
                let cache = match (self.grab_reg(), self.grab_reg()) {
                    (Some(n), Some(d)) => Some((n, d)),
                    (a, b) => {
                        for r in [a, b].into_iter().flatten() {
                            self.temp_regs &= !(1 << r);
                        }
                        None
                    }
                };
                if let Some((n, d)) = cache {
                    self.slot_op("ldr", "x1", l);
                    self.emit(format!("ldr x{n}, [x1, #16]"));
                    self.emit(format!("ldr x{d}, [x1, #32]"));
                }
                self.place(&top);
                let ir = self.simple_reg(Simple::Slot(idx), "x0");
                match cache {
                    Some((n, d)) => {
                        self.emit(format!("cmp {ir}, x{n}"));
                        self.emit(format!("b.ge {done}"));
                        self.emit(load_item("x0", &format!("x{d}"), &ir, byte_sized(item)));
                    }
                    None => {
                        self.slot_op("ldr", "x1", l);
                        self.emit("ldr x2, [x1, #16]");
                        self.emit(format!("cmp {ir}, x2"));
                        self.emit(format!("b.ge {done}"));
                        self.emit("ldr x1, [x1, #32]");
                        self.emit(load_item("x0", "x1", &ir, byte_sized(item)));
                    }
                }
                self.store_slot(x);
                self.loops.push((cont.clone(), done.clone(), self.depth));
                self.block(body, false);
                self.loops.pop();
                self.place(&cont);
                let ir = self.simple_reg(Simple::Slot(idx), "x0");
                self.emit(format!("add {ir}, {ir}, #1"));
                if ir == "x0" {
                    self.slot_op("str", "x0", idx);
                }
                self.reductions();
                self.emit(format!("b {top}"));
                self.place(&done);
                if let Some((n, d)) = cache {
                    self.temp_regs &= !((1 << n) | (1 << d));
                }
                self.clear_slot(l);
            }
        }
        self.scopes.pop();
        self.slot_regs = saved_regs;
    }

    /// Leaves in x0 the address of the cell a place refers to, making every
    /// struct/list along the path unique first (copy-on-write).
    /// Returns whether the cell is a byte (an item of a `List[Bool]`).
    fn place_addr(&mut self, target: &Expr) -> bool {
        let mark = self.settle_indexes(target, &mut std::iter::empty());
        let byte = self.place_addr_settled(target);
        self.drop_settled(mark);
        byte
    }

    /// Evaluates into slots the index expressions of a place that can run
    /// code (a call, a block), left to right, before its address is taken:
    /// that code could share or replace the very value the address is in.
    /// And every one, when `then` (what's worked out before the place is
    /// used) can change a variable: `xs[i] = if late { i = 2 ... }`.
    /// Returns the mark for `drop_settled`.
    fn settle_indexes<'e>(
        &mut self,
        target: &Expr,
        then: &mut dyn Iterator<Item = &'e Expr>,
    ) -> usize {
        let mark = self.settled.len();
        let place = as_place(target).expect("checked place");
        if !place.steps.iter().any(|s| matches!(s, Step::Index { .. })) {
            return mark;
        }
        let (mut all, mut runs) = (false, false);
        for e in then {
            all |= changes(self.chk, e);
            runs |= !quiet(self.chk, e);
        }
        for step in &place.steps {
            let Step::Index { index, .. } = step else {
                continue;
            };
            if self.stays(index, all, runs) {
                continue;
            }
            self.expr(index, true);
            let r = self.val_ref(index);
            let slot = self.new_slot(r);
            self.store_slot(slot);
            self.settled.push((index.id, slot, r));
        }
        mark
    }

    /// Is this index the same whenever it's worked out? `all`: a variable can
    /// change in between. `runs`: code runs in between, so an index that can stop
    /// the program (`xs[k]`, `1 / n`) does so before it.
    fn stays(&self, index: &Expr, all: bool, runs: bool) -> bool {
        (quiet(self.chk, index)
            && (!all || matches!(index.kind, ExprKind::Int(_)))
            && (!runs || !can_stop(index)))
            || self.settled.iter().any(|(id, ..)| *id == index.id)
    }

    /// Does this call change a list or Map whose place has to be settled
    /// before the arguments are worked out?
    fn picks_first(&self, e: &Expr, recv: &Expr, args: &[Arg]) -> bool {
        let Some(place) = as_place(recv).filter(|_| edits(self.chk, e) && !args.is_empty()) else {
            return false;
        };
        let all = args.iter().any(|a| changes(self.chk, &a.value));
        let runs = args.iter().any(|a| !quiet(self.chk, &a.value));
        place
            .steps
            .iter()
            .any(|s| matches!(s, Step::Index { index, .. } if !self.stays(index, all, runs)))
    }

    /// Forgets the indexes settled since `mark`, keeping x0.
    fn drop_settled(&mut self, mark: usize) {
        for (_, slot, r) in self.settled.split_off(mark) {
            if r {
                self.clear_slot(slot);
            }
        }
    }

    fn place_addr_settled(&mut self, target: &Expr) -> bool {
        let place = as_place(target).expect("checked place");
        let root = self.lookup(place.root);
        let pre_unique = !place.steps.is_empty() && self.unique.contains(&root);
        let cached = self
            .len_regs
            .iter()
            .find(|(s, _, _)| *s == root)
            .and_then(|(_, l, d)| d.map(|d| (*l, d)));
        let mut byte = false;
        let mut first = 0;
        match (&place.steps.first(), cached) {
            (Some(Step::Index { base_id, index, .. }), Some((l, d))) if pre_unique => {
                // The loop keeps this (unshared) list's length and items in registers.
                byte = self.byte_items(*base_id);
                let idx = match self.simple(index) {
                    Some(si) => self.simple_reg(si, "x0"),
                    None => {
                        self.expr(index, true);
                        "x0".to_string()
                    }
                };
                if !self.known_in_bounds_of(place.root, index) {
                    let t = self.trap(Trap::Bounds(idx.clone(), format!("x{l}")), index.span.start);
                    self.emit(format!("cmp {idx}, x{l}"));
                    self.emit(format!("b.hs {t}"));
                }
                if byte {
                    self.emit(format!("add x0, x{d}, {idx}"));
                } else {
                    self.emit(format!("add x0, x{d}, {idx}, lsl #3"));
                }
                first = 1;
            }
            _ if pre_unique => self.load_slot(root),
            _ => self.slot_addr(root),
        }
        for (k, step) in place.steps.iter().enumerate().skip(first) {
            if !(k == 0 && pre_unique) {
                self.make_unique_at();
            }
            match step {
                Step::Field { base_id, name } => {
                    let (fi, _) = self.field_index(&self.chk.types[*base_id], name);
                    self.emit(format!("add x0, x0, #{}", 16 + 8 * fi));
                    byte = false;
                }
                Step::Index { base_id, index, .. }
                    if matches!(self.chk.types[*base_id], Type::Map(..)) =>
                {
                    // x0 = the (unshared) Map: the cell of the key, added if missing.
                    let kind = map_kind(&self.chk.types[*base_id]);
                    self.push();
                    let ko = self.key_base(index);
                    self.push_owned(ko);
                    self.emit("ldr x0, [sp, #16]");
                    self.emit("ldr x1, [sp]");
                    self.emit(format!("mov x2, #{kind}"));
                    self.call("bx_map_slot");
                    if ko {
                        self.emit("str x0, [sp, #16]");
                        self.pop("x0");
                        self.release_x0();
                        self.pop("x0");
                    } else {
                        self.emit("str x0, [sp, #16]");
                        self.sp_add(16);
                        self.pop("x0");
                    }
                    byte = false;
                }
                Step::Index { base_id, index, .. } => {
                    byte = self.byte_items(*base_id);
                    let idx = if let Some(si) = self.simple(index) {
                        self.emit("mov x3, x0");
                        self.simple_reg(si, "x0")
                    } else {
                        self.push();
                        self.expr(index, true);
                        self.pop("x3");
                        "x0".to_string()
                    };
                    if !(k == 0 && self.known_in_bounds_of(place.root, index)) {
                        let len = match self.len_reg_of(root).filter(|_| k == 0 && pre_unique) {
                            Some(r) => format!("x{r}"),
                            None => {
                                self.emit("ldr x2, [x3, #16]");
                                "x2".to_string()
                            }
                        };
                        let t = self.trap(Trap::Bounds(idx.clone(), len.clone()), index.span.start);
                        self.emit(format!("cmp {idx}, {len}"));
                        self.emit(format!("b.hs {t}"));
                    }
                    self.emit("ldr x3, [x3, #32]");
                    if byte {
                        self.emit(format!("add x0, x3, {idx}"));
                    } else {
                        self.emit(format!("add x0, x3, {idx}, lsl #3"));
                    }
                }
            }
        }
        byte
    }

    /// x0 = the address of a reference. Makes the object there unique (copies
    /// it if it is shared: values never change under anyone else) and leaves
    /// the object in x0. Not shared is the common case, checked inline.
    fn make_unique_at(&mut self) {
        let slow = self.label("cow");
        let back = self.label("uniq");
        self.emit("mov x1, x0");
        self.emit("ldr x0, [x1]");
        if self.owner_checks {
            self.emit(format!("b {slow}"));
        } else {
            self.emit("ldr x16, [x0]");
            self.emit("cmp x16, #1");
            self.emit(format!("b.ne {slow}"));
        }
        self.place(&back);
        self.max_depth = self.max_depth.max(self.depth + 1);
        let mut p = format!("{slow}:\n    str x1, [sp, #-16]!\n");
        p.push_str(&ccall_text("_bx_make_unique"));
        let _ = write!(p, "    ldr x1, [sp], #16\n    str x0, [x1]\n    b {back}\n");
        self.slow_paths.push(p);
    }

    // ------------------------------------------------------------ expressions

    /// Before a loop: for each list/struct variable the loop writes into
    /// (`xs[i] = v`, `p.x = v`, `xs.push(v)`) but never copies, passes on or
    /// replaces, make its value unshared once here; inside the loop nothing
    /// can share it again, so the writes skip their copy-on-write check.
    /// Returns the mark to truncate `unique` back to after the loop.
    fn hoist_unique(
        &mut self,
        cond: Option<&Expr>,
        body: &Block,
        loop_var: Option<&str>,
    ) -> (usize, usize, usize) {
        let mark = (
            self.unique.len(),
            self.len_regs.len(),
            self.invariants.len(),
        );
        self.hoist_products(cond, body, loop_var);
        let mut names: Vec<(String, u8)> = Vec::new();
        written_roots(self.chk, body, &mut names);
        // Lists the loop only reads (`xs[i]`, `xs.len()`): their length and
        // items can't change during it, so both stay in registers.
        let mut reads: Vec<String> = Vec::new();
        if let Some(c) = cond {
            read_lists(self.chk, c, &mut reads);
        }
        read_lists_block(self.chk, body, &mut reads);
        for name in reads {
            let (name, string) = match name.strip_prefix('"') {
                Some(n) => (n.to_string(), true),
                None => (name, false),
            };
            if names.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let Some(slot) = self.scopes.iter().rev().find_map(|s| s.get(&name)).copied() else {
                continue;
            };
            if !self.slots[slot] || self.len_reg_of(slot).is_some() {
                continue;
            }
            let safe = cond.is_none_or(|c| only_in_place_expr(self.chk, &name, c))
                && only_in_place_block(self.chk, &name, body);
            if !safe {
                continue;
            }
            let Some(l) = self.grab_reg() else { break };
            let Some(d) = self.grab_reg() else {
                self.temp_regs &= !(1 << l);
                break;
            };
            self.load_slot(slot);
            self.emit(format!("ldr x{l}, [x0, #16]"));
            if string {
                // A String's bytes follow its header: their address.
                self.emit(format!("add x{d}, x0, #24"));
            } else {
                self.emit(format!("ldr x{d}, [x0, #32]"));
            }
            self.len_regs.push((slot, l, Some(d)));
        }
        for (name, flags) in names {
            if self.restless.contains(&name) {
                continue;
            }
            let is_list = flags & 1 != 0;
            let Some(slot) = self.scopes.iter().rev().find_map(|s| s.get(&name)).copied() else {
                continue;
            };
            if !self.slots[slot] || self.unique.contains(&slot) {
                continue;
            }
            let safe = cond.is_none_or(|c| only_in_place_expr(self.chk, &name, c))
                && only_in_place_block(self.chk, &name, body);
            if !safe {
                continue;
            }
            self.slot_addr(slot);
            self.make_unique_at();
            self.unique.push(slot);
            if !is_list || self.len_reg_of(slot).is_some() {
                continue;
            }
            if let Some(r) = self.grab_reg() {
                self.emit(format!("ldr x{r}, [x0, #16]"));
                // Only a push can move the items: without one, keep them too.
                let d = if flags & 2 == 0 {
                    self.grab_reg()
                } else {
                    None
                };
                if let Some(d) = d {
                    self.emit(format!("ldr x{d}, [x0, #32]"));
                }
                self.len_regs.push((slot, r, d));
            }
        }
        mark
    }

    /// Products of values the loop never changes (`i * n` inside a loop over
    /// `j`) are computed once before it. They can't trap there: an overflow
    /// only sets a bit, and the place in the loop that uses the product
    /// traps if its bit is set, exactly when the plain code would have.
    fn hoist_products(&mut self, cond: Option<&Expr>, body: &Block, loop_var: Option<&str>) {
        let found = std::cell::RefCell::new(Vec::new());
        if let Some(c) = cond {
            collect_products(c, &found);
        }
        for_each_expr(body, &mut |e| collect_products(e, &found));
        for (l, r) in found.into_inner() {
            if self.invariants.len() >= 32 {
                break;
            }
            let fixed = |g: &Self, leaf: &Leaf| match leaf {
                Leaf::Int(v) => Some(Simple::Imm(*v)),
                Leaf::Var(n) => {
                    let ok = Some(n.as_str()) != loop_var
                        && g.scopes.iter().any(|s| s.contains_key(n))
                        && !assigns(body, n)
                        && !declares(body, n)
                        // The condition runs every turn too.
                        && !cond.is_some_and(|c| assigns_in(c, n));
                    let slot = ok.then(|| g.lookup(n))?;
                    (!g.slots[slot]).then_some(Simple::Slot(slot))
                }
            };
            if matches!((&l, &r), (Leaf::Int(_), Leaf::Int(_))) {
                continue;
            }
            let (Some(a), Some(b)) = (fixed(self, &l), fixed(self, &r)) else {
                continue;
            };
            if self
                .invariants
                .iter()
                .any(|(x, y, _, _)| *x == a && *y == b)
            {
                continue;
            }
            let flags = match self.flags_reg {
                _ if !self.checks => 0,
                Some(f) => f,
                None => {
                    let Some(f) = self.grab_reg() else { break };
                    self.emit(format!("mov x{f}, #0"));
                    self.flags_reg = Some(f);
                    f
                }
            };
            let Some(v) = self.grab_reg() else { break };
            let bit = self.invariants.len() as u8;
            let ra = self.simple_reg(a, "x1");
            let rb = match b {
                Simple::Imm(k) => {
                    self.load_imm("x2", k);
                    "x2".to_string()
                }
                _ => self.simple_reg(b, "x2"),
            };
            let ra = if ra.starts_with('#') {
                unreachable!()
            } else {
                ra
            };
            self.emit(format!("mul x{v}, {ra}, {rb}"));
            if !self.checks {
                self.invariants.push((a, b, v, UNCHECKED));
                continue;
            }
            self.emit(format!("smulh x3, {ra}, {rb}"));
            self.emit(format!("cmp x3, x{v}, asr #63"));
            self.emit("cset x3, ne");
            // Set (or clear) this product's bit: the loop may run again.
            self.emit(format!("bfi x{flags}, x3, #{bit}, #1"));
            self.invariants.push((a, b, v, bit));
        }
    }

    /// If `l * r` was computed before the loop: checks its overflow bit
    /// (trapping at `at`) and names the register with the product.
    fn hoisted_product(&mut self, l: &Expr, r: &Expr, at: usize) -> Option<String> {
        if self.invariants.is_empty() {
            return None;
        }
        let (a, b) = (self.simple(l)?, self.simple(r)?);
        let &(_, _, v, bit) = self
            .invariants
            .iter()
            .find(|(x, y, _, _)| *x == a && *y == b)?;
        // A small function written out here may check what this one doesn't.
        if self.checks && bit == UNCHECKED {
            return None;
        }
        if self.checks {
            let f = self.flags_reg.expect("invariants have a flags register");
            let t = self.trap(Trap::Overflow, at);
            self.emit(format!("tbnz x{f}, #{bit}, {t}"));
        }
        Some(format!("x{v}"))
    }

    /// A free callee-saved register for a temporary value, if any.
    fn grab_reg(&mut self) -> Option<u8> {
        let r = self.free_reg()?;
        self.temp_regs |= 1 << r;
        if r >= 19 {
            self.used_regs |= 1 << r;
        }
        Some(r)
    }

    /// After the loop `hoist_unique` prepared.
    fn end_hoist(&mut self, mark: (usize, usize, usize)) {
        for (_, _, r, _) in self.invariants.drain(mark.2..) {
            self.temp_regs &= !(1 << r);
        }
        if self.invariants.is_empty() {
            if let Some(f) = self.flags_reg.take() {
                self.temp_regs &= !(1 << f);
            }
        }
        self.unique.truncate(mark.0);
        for (_, r, d) in self.len_regs.drain(mark.1..) {
            self.temp_regs &= !(1 << r);
            if let Some(d) = d {
                self.temp_regs &= !(1 << d);
            }
        }
    }

    fn len_reg_of(&self, slot: usize) -> Option<u8> {
        self.len_regs
            .iter()
            .find(|(s, _, _)| *s == slot)
            .map(|(_, r, _)| *r)
    }

    /// Is `base[index]` known to be in bounds (`for i in 0..xs.len()`)?
    fn known_in_bounds(&self, base: &Expr, index: &Expr) -> bool {
        match &base.kind {
            ExprKind::Var(l) => self.known_in_bounds_of(l, index),
            _ => false,
        }
    }

    /// Is `list[index]` known to be in bounds, for list variable `list`?
    fn known_in_bounds_of(&self, list: &str, index: &Expr) -> bool {
        if !self.bounds {
            return true;
        }
        if self.in_bounds.is_empty() {
            return false;
        }
        let ExprKind::Var(i) = &index.kind else {
            return false;
        };
        let (ls, is) = (self.lookup(list), self.lookup(i));
        self.in_bounds.iter().any(|&(a, b)| a == is && b == ls)
    }

    /// The registers holding list variable `e`'s length and items, if any.
    fn items_regs_expr(&self, e: &Expr) -> Option<(u8, u8)> {
        let ExprKind::Var(n) = &e.kind else {
            return None;
        };
        if self.len_regs.is_empty() {
            return None;
        }
        let slot = self.lookup(n);
        self.len_regs
            .iter()
            .find(|(s, _, _)| *s == slot)
            .and_then(|(_, r, d)| d.map(|d| (*r, d)))
    }

    /// The length register of list variable `e`, if it has one now.
    fn len_reg_expr(&self, e: &Expr) -> Option<u8> {
        match &e.kind {
            ExprKind::Var(n) if !self.len_regs.is_empty() => self.len_reg_of(self.lookup(n)),
            _ => None,
        }
    }

    /// Evaluates `e` into x0 (owned, if a reference). `want` = the value is
    /// used; only matters for `if`/`match`, whose branches otherwise discard.
    fn expr(&mut self, e: &Expr, want: bool) {
        if let Some(sym) = &self.chk.fnrefs[e.id] {
            let sym = sym.clone();
            if matches!(e.kind, ExprKind::CodeAddr(_)) {
                // A closure's code: the function's address itself.
                self.load_addr("x0", &sym);
            } else {
                // A function used as a value: its immortal object.
                let i = match self.fn_objs.iter().position(|s| *s == sym) {
                    Some(i) => i,
                    None => {
                        self.fn_objs.push(sym);
                        self.fn_objs.len() - 1
                    }
                };
                self.load_addr("x0", &format!("Lfnobj{i}"));
            }
            // Given back by a `-> (fn(Int) -> Int)!`.
            if let Some(sid) = self.chk.okwrap[e.id] {
                self.wrap_in(sid);
            }
            return;
        }
        if let Some(flag) = self.bare_flag.filter(|_| self.bare_ends.contains(&e.id)) {
            return self.bare_end(e, flag);
        }
        self.expr_inner(e, want);
        if self.chk.to_byte[e.id] {
            // Stored in a List[Byte].
            let t = self.trap(Trap::Byte, e.span.start);
            self.emit("cmp x0, #255");
            self.emit(format!("b.hi {t}"));
        }
        if self.chk.wrap[e.id] {
            self.call("bx_box");
        }
        if let Some(sid) = self.chk.okwrap[e.id] {
            self.wrap_in(sid);
        }
        if let Some(t) = &self.chk.json[e.id] {
            // Passed to a `Json` parameter: convert to JSON text.
            let t = t.clone();
            let desc = self.json_desc(&t);
            self.push_owned(is_ref(&t));
            self.load_addr("x1", &desc);
            if self.chk.json_reveal.contains(&e.id) {
                self.call("bx_json_encode_revealed");
            } else {
                self.call("bx_json_encode");
            }
            self.drop_base(is_ref(&t));
        }
    }

    /// The JSON shape descriptor of `t`, generated once per type:
    ///   .quad kind [, ...]   kind 0 Int, 1 Bool, 2 String, 3 type, 4 List, 5 optional
    ///   (reference inside), 6 optional Int/Bool (boxed), 7 always null
    ///   type: .quad 3, nfields, then per field .quad key, field_desc, where key
    ///   is the String `"name":` written before the field's value.
    fn json_desc(&mut self, t: &Type) -> String {
        if let Some(l) = self.json_descs.get(t) {
            return l.clone();
        }
        let label = format!("Ljson{}", self.json_descs.len());
        self.json_descs.insert(t.clone(), label.clone());
        let body = match t {
            Type::Int => ".quad 0".to_string(),
            Type::Float => ".quad 8".to_string(),
            Type::Decimal => ".quad 9".to_string(),
            Type::Bool => ".quad 1".to_string(),
            Type::Str => ".quad 2".to_string(),
            Type::Never => ".quad 7".to_string(),
            Type::List(x) => format!(".quad 4, {}", self.json_desc(x)),
            Type::Map(k, v) => format!(".quad 10, {}, {}", self.json_desc(k), self.json_desc(v)),
            Type::Opt(x) => {
                let kind = if needs_box(x) { 6 } else { 5 };
                format!(".quad {kind}, {}", self.json_desc(x))
            }
            // An enum is the text of its case: for each, the text as JSON,
            // the text, and the value.
            Type::Enum(eid) => {
                let e = &self.chk.enums[*eid];
                let mut b = format!(".quad 16, {}", e.cases.len());
                for (sid, text) in e.cases.iter().zip(&e.texts) {
                    let quoted = self.string_label(&crate::enums::in_json(text));
                    let text = self.string_label(text);
                    self.case_objs.insert(*sid);
                    let _ = write!(b, "\n    .quad {quoted}, {text}, Lcase{sid}");
                }
                b
            }
            // time.Time is ISO 8601 text, as in Go and JavaScript (runtime/json.c).
            Type::Struct(sid) if self.chk.is_time(*sid) => format!(".quad 14, Ldesc{sid}"),
            Type::Struct(sid) => {
                let fields = self.chk.structs[*sid].fields.clone();
                let mut b = format!(".quad 3, {}", fields.len());
                for (i, (name, ft)) in fields.iter().enumerate() {
                    let key = format!(
                        "{}\"{}\":",
                        if i == 0 { "" } else { "," },
                        json_escape(name)
                    );
                    let kl = self.string_label(&key);
                    let mut fl = self.json_desc(ft);
                    if self.hidden(*sid, i) {
                        // `#[Sensitive]`: written "[hidden]", read as usual.
                        let h = format!("Ljsonh{sid}_{i}");
                        let _ = writeln!(self.json_data, ".p2align 3\n{h}:\n    .quad 15, {fl}");
                        fl = h;
                    }
                    let _ = write!(b, "\n    .quad {kl}, {fl}");
                }
                // For decoding: the type's own descriptor, to create values.
                let _ = write!(b, "\n    .quad Ldesc{sid}");
                b
            }
            other => unreachable!("checker allows only encodable types, got {other:?}"),
        };
        let _ = writeln!(self.json_data, ".p2align 3\n{label}:\n    {body}");
        label
    }

    /// Pushes the default values a text read into a type may leave out, for
    /// the runtime to take the ones it needs (`Defaults` in runtime/bx.h).
    /// Gives whether each is a reference to release afterwards.
    fn push_defaults(&mut self, defaults: &[FieldDefault]) -> Vec<bool> {
        let mut given = Vec::new();
        for d in defaults {
            self.emit(format!("bl {}", d.sym));
            let site = self.call_site();
            self.body.push_str(&site);
            let o = self.counted(&self.chk.structs[d.sid].fields[d.field].1);
            self.push_owned(o);
            given.push(o);
        }
        given
    }

    /// The table saying whose defaults were just pushed goes in `table`
    /// (`.quad count`, then a type's descriptor and a field's position for
    /// each), and where they are in `values`. Both 0 when there are none.
    fn defaults_args(&mut self, defaults: &[FieldDefault], table: &str, values: &str) {
        if defaults.is_empty() {
            self.emit(format!("mov {table}, #0"));
            self.emit(format!("mov {values}, #0"));
            return;
        }
        let mut body = format!(".quad {}", defaults.len());
        for d in defaults {
            let l = self.json_desc(&Type::Struct(d.sid));
            let _ = write!(body, "\n    .quad {l}, {}", d.field);
        }
        let label = self.label("jsondef");
        let _ = writeln!(self.json_data, ".p2align 3\n{label}:\n    {body}");
        self.load_addr(table, &label);
        self.emit(format!("mov {values}, sp"));
    }

    /// The `dd`/`dump` shape descriptor of `t` (runtime/dump.c), once per type:
    ///   .quad kind [, ...]   kind 0 Int, 1 Bool, 2 String, 3 type, 4 List,
    ///   5 optional (reference inside), 6 optional Int/Bool/Float (boxed),
    ///   7 always none, 8 Float, 9 Decimal, 10 Map, 11 anything else (shown
    ///   by name only: channels, functions)
    ///   type: .quad 3, name, nfields, then per field .quad name, field_desc
    ///   (names are String literals); 11: .quad 11, name. 13: Bytes.
    ///   12, an enum: .quad 12, ncases, then per case .quad its type
    ///   descriptor (Ldesc), its shape (a type, kind 3).
    /// Is field `i` of type `sid` hidden by `#[Sensitive]`?
    fn hidden(&self, sid: usize, i: usize) -> bool {
        self.chk
            .hidden
            .get(sid)
            .is_some_and(|h| h.get(i) == Some(&true))
    }

    fn dump_desc(&mut self, t: &Type) -> String {
        if let Some(l) = self.dump_descs.get(t) {
            return l.clone();
        }
        let label = format!("Ldump{}", self.dump_descs.len());
        self.dump_descs.insert(t.clone(), label.clone());
        let body = match t {
            Type::Int => ".quad 0".to_string(),
            Type::Bool => ".quad 1".to_string(),
            Type::Str => ".quad 2".to_string(),
            Type::Bytes => ".quad 13".to_string(),
            Type::Float => ".quad 8".to_string(),
            Type::Decimal => ".quad 9".to_string(),
            Type::Never => ".quad 7".to_string(),
            Type::List(x) if **x == Type::Byte => ".quad 14".to_string(),
            Type::List(x) => format!(".quad 4, {}", self.dump_desc(x)),
            Type::Map(k, v) => format!(".quad 10, {}, {}", self.dump_desc(k), self.dump_desc(v)),
            Type::Opt(x) => {
                let kind = if needs_box(x) { 6 } else { 5 };
                format!(".quad {kind}, {}", self.dump_desc(x))
            }
            Type::Struct(sid) => {
                // As the program calls it: `mail.Message`, not its inner folders.
                let name = self.chk.structs[*sid].name.clone();
                let name = crate::diag::without_folders(name, "");
                let fields = self.chk.structs[*sid].fields.clone();
                let nl = self.string_label(&name);
                let mut b = format!(".quad 3, {nl}, {}", fields.len());
                for (i, (name, ft)) in fields.iter().enumerate() {
                    let kl = self.string_label(name);
                    let fl = if self.hidden(*sid, i) {
                        "Ldumphidden".to_string()
                    } else {
                        self.dump_desc(ft)
                    };
                    let _ = write!(b, "\n    .quad {kl}, {fl}");
                }
                b
            }
            Type::Enum(eid) => {
                let cases = self.chk.enums[*eid].cases.clone();
                let mut b = format!(".quad 12, {}", cases.len());
                // An `ok` with no box around its value has no type to go by
                // (0): it's what isn't the failure, which goes first.
                // (An interface that no type implements has no cases.)
                let bare = cases.first().is_some_and(|c| self.chk.ok_is_value(*c));
                let cases = if bare {
                    vec![cases[1], cases[0]]
                } else {
                    cases
                };
                for (at, sid) in cases.into_iter().enumerate() {
                    // An interface shows what's in it. (The 1 is where the
                    // case of an enum says that it has fields.)
                    if self.chk.interfaces.contains(eid) {
                        let same = self.chk.structs[sid].same;
                        let field = self.chk.structs[sid].fields[0].1.clone();
                        let held = self.dump_desc(&field);
                        let kind = if same.is_some() { 5 } else { 6 };
                        let of = same.unwrap_or(sid);
                        let _ = writeln!(
                            self.json_data,
                            ".p2align 3\n{label}c{sid}:\n    .quad {kind}, {held}, 1"
                        );
                        let _ = write!(b, "\n    .quad Ldesc{of}, {label}c{sid}");
                        continue;
                    }
                    let cl = self.dump_desc(&Type::Struct(sid));
                    if bare && at == 1 {
                        let _ = write!(b, "\n    .quad 0, {cl}");
                        continue;
                    }
                    let _ = write!(b, "\n    .quad Ldesc{sid}, {cl}");
                }
                b
            }
            other => {
                let nl = self.string_label(dump_opaque_name(other));
                format!(".quad 11, {nl}")
            }
        };
        let _ = writeln!(self.json_data, ".p2align 3\n{label}:\n    {body}");
        label
    }

    fn expr_inner(&mut self, e: &Expr, want: bool) {
        match &e.kind {
            // The captured values' struct, already the function value.
            ExprKind::AsFunc(inner, _) => self.expr(inner, true),
            ExprKind::Closure { .. } | ExprKind::CodeAddr(_) => {
                unreachable!("closures::lower makes closures functions")
            }
            ExprKind::Int(v) => self.load_imm("x0", *v),
            ExprKind::Float(bits) => self.load_imm("x0", *bits as i64),
            ExprKind::BigInt => unreachable!("checked: became a Decimal"),
            ExprKind::Map(entries) => {
                let kind = map_kind(self.ty(e));
                self.emit(format!("mov x0, #{kind}"));
                self.call("bx_map_new");
                self.push_owned(true);
                for (k, v) in entries {
                    let ko = self.key_base(k);
                    self.push_owned(ko);
                    self.expr(v, true);
                    self.emit("mov x2, x0");
                    self.emit("ldr x1, [sp]");
                    self.emit("ldr x0, [sp, #16]");
                    self.call("bx_map_put");
                    self.pop("x0");
                    if ko {
                        self.release_x0();
                    }
                }
                self.pop("x0");
            }
            ExprKind::Decimal(d) if d.coef.unsigned_abs() < 1 << 56 => {
                // Fits inline: the value is the word itself (see runtime/decimal.c).
                let w = ((d.coef as i64 as u64) << 7) | ((d.scale as u64) << 1) | 1;
                self.load_imm("x0", w as i64);
            }
            ExprKind::Decimal(d) => {
                let i = match self.decimals.iter().position(|x| x == d) {
                    Some(i) => i,
                    None => {
                        self.decimals.push(*d);
                        self.decimals.len() - 1
                    }
                };
                self.load_addr("x0", &format!("Ldec{i}"));
            }
            ExprKind::Bool(b) => self.emit(format!("mov x0, #{}", *b as u8)),
            ExprKind::None => self.emit("mov x0, #0"),
            ExprKind::Str(s) => {
                let l = self.string_label(s);
                self.load_addr("x0", &l);
            }
            ExprKind::Var(name) if self.bare_answers.contains_key(name) => {
                self.two_registers(e);
                let missing = self.label("miss");
                self.emit(format!("cbz x1, {missing}"));
                match self.ty(e).clone() {
                    Type::Opt(_) => self.call("bx_box"),
                    Type::Enum(eid) => self.wrap_in(self.chk.enums[eid].cases[0]),
                    t => unreachable!("{t:?} in two registers"),
                }
                self.place(&missing);
            }
            ExprKind::Var(name) => {
                let slot = self.lookup(name);
                self.load_slot(slot);
                let last = [&self.ends, &self.given, &self.passed];
                if self.slots[slot] && last.iter().any(|x| x.contains(&e.id)) {
                    self.slot_op("str", "xzr", slot);
                } else if self.counted(self.ty(e)) {
                    self.retain_x0();
                }
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => {
                            let l = self.string_label(s);
                            self.load_addr("x0", &l);
                        }
                        // Only in `assert_eq`'s message: as `dump` writes it.
                        InterpPart::Expr(x) if self.ty(x).shown_whole() => {
                            self.expr(x, true);
                            self.push_owned(true);
                            let desc = self.dump_desc(&self.ty(x).clone());
                            self.emit("ldr x0, [sp]");
                            self.load_addr("x1", &desc);
                            self.call("bx_dump_text");
                            self.emit("ldr x1, [sp]");
                            self.emit("str x0, [sp]");
                            self.emit("mov x0, x1");
                            self.release_x0();
                            continue;
                        }
                        InterpPart::Expr(x) => {
                            self.expr(x, true);
                            match self.ty(x) {
                                Type::Int => self.call("bx_int_to_str"),
                                Type::Float => self.call("bx_float_to_str"),
                                Type::Decimal => self.call("bx_dec_into_str"),
                                Type::Bool => self.call("bx_bool_to_str"),
                                _ => {}
                            }
                        }
                    }
                    self.push_owned(true);
                }
                self.emit("mov x0, sp");
                self.load_imm("x1", parts.len() as i64);
                self.call("bx_str_join");
                self.sp_add(16 * parts.len());
            }
            ExprKind::List(items) => {
                let Type::List(item) = self.ty(e) else {
                    unreachable!()
                };
                let kind = list_kind(item);
                for it in items {
                    self.expr(it, true);
                    let o = self.val_ref(it);
                    self.push_owned(o);
                }
                self.emit(format!("mov x0, #{kind}"));
                self.load_imm("x1", items.len() as i64);
                self.call("bx_list_new");
                self.emit("ldr x1, [x0, #32]");
                let size = if kind == 2 { 1 } else { 8 };
                for i in (0..items.len()).rev() {
                    self.pop("x2");
                    let st = if kind == 2 { "strb w2" } else { "str x2" };
                    if size * i <= 4095 {
                        self.emit(format!("{st}, [x1, #{}]", size * i));
                    } else {
                        self.load_imm("x3", (size * i) as i64);
                        self.emit(format!("{st}, [x1, x3]"));
                    }
                }
            }
            ExprKind::Unary(UnOp::Case, x) => self.case_of(x),
            ExprKind::Unary(op, inner) => {
                self.expr(inner, true);
                match op {
                    // Flip the sign bit: exact for every Float, NaN included.
                    UnOp::Neg if *self.ty(e) == Type::Float => {
                        self.emit("eor x0, x0, #0x8000000000000000")
                    }
                    UnOp::Neg if *self.ty(e) == Type::Decimal => self.call("bx_dec_neg_take"),
                    UnOp::Neg if !self.checks => self.emit("neg x0, x0"),
                    UnOp::Neg => {
                        let t = self.trap(Trap::Overflow, e.span.start);
                        self.emit("negs x0, x0");
                        self.emit(format!("b.vs {t}"));
                    }
                    UnOp::Not => self.emit("eor x0, x0, #1"),
                    UnOp::BitNot => self.emit("mvn x0, x0"),
                    UnOp::Case => unreachable!("case_of"),
                }
            }
            ExprKind::Binary(op, l, r) => self.binary(*op, l, r, e),
            ExprKind::Coalesce(l, r)
                if needs_box(self.ty(e))
                    && self.simple(r).is_some()
                    && matches!(&l.kind, ExprKind::Index { base, .. } if matches!(self.ty(base), Type::Map(..))) =>
            {
                // `m[k] ?? 0`: the value itself, or the default; no box.
                let ExprKind::Index { base, index } = &l.kind else {
                    unreachable!()
                };
                let mo = self.base(base);
                self.push_owned(mo);
                let ko = self.key_base(index);
                self.push_owned(ko);
                let si = self.simple(r).expect("checked above");
                let d = self.simple_reg(si, "x2");
                if d != "x2" {
                    self.emit(format!("mov x2, {d}"));
                }
                self.emit("ldr x0, [sp, #16]");
                self.emit("ldr x1, [sp]");
                self.call("bx_map_get_or");
                self.push();
                if ko {
                    self.emit("ldr x0, [sp, #16]");
                    self.release_x0();
                }
                if mo {
                    self.emit("ldr x0, [sp, #32]");
                    self.release_x0();
                }
                self.pop("x0");
                self.sp_add(32);
            }
            ExprKind::Spawn(call) => self.spawn(call, true),
            ExprKind::Try(x) => {
                // The value of an `ok`, or the `err` returned as it is
                // (every result type shares the `err` case).
                let fail = self.label("tryerr");
                let end = self.label("tryok");
                if self.bare_call(x) {
                    self.two_registers(x);
                    self.emit(format!("cbz x1, {fail}"));
                } else {
                    self.expr(x, true);
                    self.if_err(&fail);
                    let inner = self.ok_type(x);
                    self.unwrap_ok(&inner);
                }
                let mut path = std::mem::take(&mut self.slow_paths);
                let saved = std::mem::take(&mut self.body);
                // The error path, placed out of line: release the owned
                // temporaries pushed so far, then return the error.
                self.place(&fail);
                if let Some(flag) = self.bare_flag {
                    self.emit("mov x1, #0");
                    self.slot_op("str", "x1", flag);
                }
                self.release_temps(0);
                let l = self.ret_label.clone();
                self.emit(format!("b {l}"));
                let out_of_line = std::mem::replace(&mut self.body, saved);
                path.push(out_of_line);
                path.extend(std::mem::take(&mut self.slow_paths));
                self.slow_paths = path;
                self.place(&end);
            }
            ExprKind::Coalesce(l, r)
                if self.chk.types[l.id] != Type::Never && !matches!(self.ty(l), Type::Opt(_)) =>
            {
                // `load(id) ?? default`: the `ok` value, or the default.
                let fail = self.label("cerr");
                let end = self.label("coal");
                if self.bare_call(l) {
                    self.two_registers(l);
                    self.emit(format!("cbz x1, {fail}"));
                } else {
                    self.expr(l, true);
                    self.if_err(&fail);
                    let inner = self.ok_type(l);
                    self.unwrap_ok(&inner);
                }
                self.emit(format!("b {end}"));
                self.place(&fail);
                self.release_x0();
                self.expr(r, true);
                self.place(&end);
            }
            ExprKind::Elvis(l, r) => {
                // `a ?: b`: Strings, Lists and Maps keep their length at
                // offset 16. Empty: drop `a` and compute `b`.
                let end = self.label("elvis");
                self.expr(l, true);
                self.emit("ldr x16, [x0, #16]");
                self.emit(format!("cbnz x16, {end}"));
                self.release_x0();
                self.expr(r, true);
                self.place(&end);
            }
            ExprKind::Coalesce(l, r) if self.bare_call(l) && !self.chk.wrap[l.id] => {
                // `find(id) ?? 0`: no box.
                self.two_registers(l);
                if let Some(si) = self.simple(r) {
                    let d = self.simple_reg(si, "x2");
                    self.emit("cmp x1, #0");
                    self.emit(format!("csel x0, x0, {d}, ne"));
                } else {
                    let end = self.label("coal");
                    self.emit(format!("cbnz x1, {end}"));
                    self.expr(r, true);
                    self.place(&end);
                }
            }
            ExprKind::Coalesce(l, r) => {
                let none = self.label("none");
                let end = self.label("coal");
                self.expr(l, true);
                self.emit(format!("cbz x0, {none}"));
                if needs_box(self.ty(e)) {
                    // Unbox the value and free the box.
                    self.push();
                    self.emit("ldr x0, [x0, #16]");
                    self.drop_base(true);
                }
                self.emit(format!("b {end}"));
                self.place(&none);
                self.expr(r, true);
                self.place(&end);
            }
            ExprKind::Call { args, .. } => self.call_expr(args, e),
            ExprKind::Method { args, .. }
                if matches!(self.chk.callees[e.id], Some(Callee::ListFilled)) =>
            {
                let Type::List(item) = self.ty(e) else {
                    unreachable!()
                };
                let kind = list_kind(item);
                self.expr(&args[0].value, true);
                self.push();
                self.expr(&args[1].value, true);
                self.emit("mov x1, x0");
                self.pop("x0");
                self.emit(format!("mov x2, #{kind}"));
                self.call("bx_list_filled");
            }
            ExprKind::Method { args, .. }
                if matches!(
                    self.chk.callees[e.id],
                    Some(Callee::StrFromBytes | Callee::BytesFromList)
                ) =>
            {
                let from_list = matches!(self.chk.callees[e.id], Some(Callee::BytesFromList));
                let owned = self.base(&args[0].value);
                self.push_owned(owned);
                self.call(if from_list {
                    "bx_bytes_from_list"
                } else {
                    "bx_str_from_bytes"
                });
                self.drop_base(owned);
            }
            // `rows[pick()].push(next())`: which list, and then what.
            ExprKind::Method { recv, args, .. } if self.picks_first(e, recv, args) => {
                let mark = self.settle_indexes(recv, &mut args.iter().map(|a| &a.value));
                self.expr_inner(e, want);
                self.drop_settled(mark);
            }
            ExprKind::Method { recv, args, .. } => match self.callee(e) {
                Callee::JsonDecode(defaults) => {
                    let Type::Opt(inner) = self.ty(e).clone() else {
                        unreachable!()
                    };
                    let desc = self.json_desc(&inner);
                    let owned = self.base(&args[0].value);
                    self.push_owned(owned);
                    let given = self.push_defaults(&defaults);
                    self.emit(format!("ldr x0, [sp, #{}]", 16 * given.len()));
                    self.load_addr("x1", &desc);
                    self.defaults_args(&defaults, "x2", "x3");
                    self.call(if crate::check::is_strict(e) {
                        "bx_json_decode_strict"
                    } else {
                        "bx_json_decode"
                    });
                    for o in given.into_iter().rev() {
                        self.drop_base(o);
                    }
                    self.drop_base(owned);
                    let _ = recv;
                }
                Callee::Len if self.len_reg_expr(recv).is_some() => {
                    let r = self.len_reg_expr(recv).unwrap();
                    self.emit(format!("mov x0, x{r}"));
                }
                Callee::Len => {
                    if self.can_borrow(recv) {
                        let at = self.borrowed_reg(recv);
                        self.emit(format!("ldr x0, [{at}, #16]"));
                    } else {
                        let owned = self.base(recv);
                        self.push_owned(owned);
                        self.emit("ldr x0, [x0, #16]");
                        self.drop_base(owned);
                    }
                }
                Callee::Push => {
                    let Type::List(item) = self.ty(recv) else {
                        unreachable!()
                    };
                    let kind = list_kind(item);
                    let simple = self.simple(&args[0].value);
                    if simple.is_none() {
                        self.expr(&args[0].value, true);
                        let o = self.val_ref(&args[0].value);
                        self.push_owned(o);
                    }
                    match &recv.kind {
                        ExprKind::Var(n) if self.unique.contains(&self.lookup(n)) => {
                            let slot = self.lookup(n);
                            self.load_slot(slot);
                        }
                        _ => {
                            let _ = self.place_addr(recv);
                            self.make_unique_at();
                        }
                    }
                    let item_reg = match simple {
                        Some(si) => self.simple_reg(si, "x1"),
                        None => {
                            self.pop("x1");
                            "x1".to_string()
                        }
                    };
                    // Room left: store it inline. Full (or new): the runtime grows
                    // the list (which also records whether items are references).
                    let slow = self.label("grow");
                    let done = self.label("pushed");
                    if let Some(r) = self.len_reg_expr(recv) {
                        // Length in x{r}: no load of it, so turns don't wait on each other.
                        self.emit("ldr x3, [x0, #24]");
                        self.emit(format!("cmp x{r}, x3"));
                        self.emit(format!("b.hs {slow}"));
                        self.emit("ldr x3, [x0, #32]");
                        if kind == 2 {
                            self.emit(format!("strb w{}, [x3, x{r}]", &item_reg[1..]));
                        } else {
                            self.emit(format!("str {item_reg}, [x3, x{r}, lsl #3]"));
                        }
                        self.emit(format!("add x{r}, x{r}, #1"));
                        self.emit(format!("str x{r}, [x0, #16]"));
                        self.place(&done);
                        let mut p = format!("{slow}:\n");
                        if item_reg != "x1" {
                            let _ = writeln!(p, "    mov x1, {item_reg}");
                        }
                        let _ = writeln!(p, "    mov x2, #{kind}");
                        p.push_str(&ccall_text("_bx_list_push"));
                        let _ = writeln!(p, "    mov x{r}, x0\n    b {done}");
                        self.slow_paths.push(p);
                        return;
                    }
                    self.emit("ldp x2, x3, [x0, #16]");
                    self.emit("cmp x2, x3");
                    self.emit(format!("b.hs {slow}"));
                    self.emit("ldr x3, [x0, #32]");
                    if kind == 2 {
                        self.emit(format!("strb w{}, [x3, x2]", &item_reg[1..]));
                    } else {
                        self.emit(format!("str {item_reg}, [x3, x2, lsl #3]"));
                    }
                    self.emit("add x2, x2, #1");
                    self.emit("str x2, [x0, #16]");
                    self.place(&done);
                    let mut p = format!("{slow}:\n");
                    if item_reg != "x1" {
                        let _ = writeln!(p, "    mov x1, {item_reg}");
                    }
                    let _ = writeln!(p, "    mov x2, #{kind}");
                    p.push_str(&ccall_text("_bx_list_push"));
                    let _ = writeln!(p, "    b {done}");
                    self.slow_paths.push(p);
                }
                Callee::ListTool(i) => self.list_tool(&crate::check::LIST_TOOLS[i], recv, args),
                Callee::MapHas => self.call_fn("_bx_map_has", true, &[recv, &args[0].value], &[]),
                Callee::MapKeys | Callee::MapValues => {
                    let Type::Map(kt, vt) = self.ty(recv).clone() else {
                        unreachable!()
                    };
                    let (sym, item) = match self.callee(e) {
                        Callee::MapKeys => ("_bx_map_keys", kt),
                        _ => ("_bx_map_values", vt),
                    };
                    self.call_fn(sym, true, &[recv], &[list_kind(&item) as i64]);
                }
                Callee::MapRemove => {
                    // The key first, then the Map made unshared (as `push`).
                    let ko = self.key_base(&args[0].value);
                    self.push_owned(ko);
                    match &recv.kind {
                        ExprKind::Var(n) if self.unique.contains(&self.lookup(n)) => {
                            let slot = self.lookup(n);
                            self.load_slot(slot);
                        }
                        _ => {
                            let _ = self.place_addr(recv);
                            self.make_unique_at();
                        }
                    }
                    self.emit("ldr x1, [sp]");
                    self.call("bx_map_remove");
                    self.drop_base(ko);
                }
                // s.byte(i): read inline; out of range, the runtime stops with the message.
                Callee::StrMethod(_) | Callee::BytesMethod(_)
                    if crate::check::is_byte_method(&self.callee(e))
                        && self.items_regs_expr(recv).is_some() =>
                {
                    // The loop keeps the String's length and bytes in registers.
                    let (l, d) = self.items_regs_expr(recv).unwrap();
                    let idx = match self.simple(&args[0].value) {
                        Some(si) => self.simple_reg(si, "x0"),
                        None => {
                            self.expr(&args[0].value, true);
                            "x0".to_string()
                        }
                    };
                    if self.bounds {
                        let t = self.trap(
                            Trap::ByteBounds(idx.clone(), format!("x{l}")),
                            args[0].value.span.start,
                        );
                        self.emit(format!("cmp {idx}, x{l}"));
                        self.emit(format!("b.hs {t}"));
                    }
                    self.emit(format!("ldrb w0, [x{d}, {idx}]"));
                }
                Callee::StrMethod(_) | Callee::BytesMethod(_)
                    if crate::check::is_byte_method(&self.callee(e)) =>
                {
                    let owned = self.base(recv);
                    self.push_owned(owned);
                    self.expr(&args[0].value, true);
                    self.emit("ldr x1, [sp]");
                    if self.bounds {
                        let t = self.trap(
                            Trap::ByteBounds("x0".into(), "x2".into()),
                            args[0].value.span.start,
                        );
                        self.emit("ldr x2, [x1, #16]");
                        self.emit("cmp x0, x2");
                        self.emit(format!("b.hs {t}"));
                    }
                    self.emit("add x1, x1, #24");
                    self.emit("ldrb w0, [x1, x0]");
                    self.drop_base(owned);
                }
                // A read outside a record read in place (records.rs): the
                // error a copy of the record would give, with its line.
                Callee::BytesMethod(i)
                    if crate::check::BYTES_METHODS[i].name.starts_with("$oob") =>
                {
                    let byte = crate::check::BYTES_METHODS[i].name == "$oob_byte";
                    // index -> x0, size -> x2 (the width is a number).
                    self.expr(&args[0].value, true);
                    self.push();
                    self.expr(&args[args.len() - 1].value, true);
                    self.emit("mov x2, x0");
                    self.pop("x0");
                    let kind = if byte {
                        Trap::ByteBounds("x0".into(), "x2".into())
                    } else {
                        let ExprKind::Int(w) = args[1].value.kind else {
                            unreachable!("records.rs writes the width")
                        };
                        Trap::ReadBounds("x0".into(), "x2".into(), w as u8)
                    };
                    let t = self.trap(kind, args[0].value.span.start);
                    self.emit(format!("b {t}"));
                }
                // b.records(size): the size is checked here, so a mistake
                // stops with its line; the runtime makes the list.
                Callee::BytesMethod(i) if crate::check::BYTES_METHODS[i].name == "records" => {
                    let owned = self.base(recv);
                    self.push_owned(owned);
                    self.expr(&args[0].value, true);
                    let t = self.trap(Trap::RecordSize("x0".into()), args[0].value.span.start);
                    self.emit("cmp x0, #1");
                    self.emit(format!("b.lt {t}"));
                    self.emit("ldr x1, [sp]");
                    self.emit("mov x2, x0");
                    self.emit("mov x0, x1");
                    self.emit("mov x1, x2");
                    self.call(crate::check::BYTES_METHODS[i].sym);
                    self.drop_base(owned);
                }
                // b.int32_be(at) and the others: the range is checked here, so
                // a mistake stops with its line; the runtime does the read.
                Callee::BytesMethod(i)
                    if crate::interp::fixed_read(crate::check::BYTES_METHODS[i].name).is_some() =>
                {
                    let (w, ..) =
                        crate::interp::fixed_read(crate::check::BYTES_METHODS[i].name).unwrap();
                    let owned = self.base(recv);
                    self.push_owned(owned);
                    self.expr(&args[0].value, true);
                    self.emit("ldr x1, [sp]");
                    if self.bounds {
                        let t = self.trap(
                            Trap::ReadBounds("x0".into(), "x2".into(), w as u8),
                            args[0].value.span.start,
                        );
                        self.emit("ldr x2, [x1, #16]");
                        self.emit("cmp x0, #0");
                        self.emit(format!("b.lt {t}"));
                        // From the length: `at + w` would pass the largest Int.
                        self.emit(format!("sub x3, x2, #{w}"));
                        self.emit("cmp x0, x3");
                        self.emit(format!("b.gt {t}"));
                    }
                    self.emit("mov x2, x0");
                    self.emit("mov x0, x1");
                    self.emit("mov x1, x2");
                    self.call(crate::check::BYTES_METHODS[i].sym);
                    self.drop_base(owned);
                }
                Callee::StrMethod(i)
                | Callee::BytesMethod(i)
                | Callee::IntMethod(i)
                | Callee::FloatMethod(i)
                | Callee::DecMethod(i) => {
                    let m = &builtin_table(self.ty(recv))[i];
                    let mut all: Vec<&Expr> = vec![recv];
                    all.extend(args.iter().map(|a| &a.value));
                    self.call_fn(&format!("_{}", m.sym), true, &all, &[]);
                    if matches!(self.chk.callees[e.id], Some(Callee::DecMethod(_)))
                        && matches!(m.ret, crate::check::BT::Dec)
                    {
                        // Rounding that needs more than 38 digits: NULL.
                        let t = self.trap(Trap::DecOverflow, e.span.start);
                        self.emit(format!("cbz x0, {t}"));
                    }
                }
                Callee::Ctor(sid) => self.construct(sid, args),
                // `names.CITIES`: another file's constant, as one of this file.
                Callee::Func { sym, .. }
                    if crate::consts::is_hidden(&sym) && is_ref(&self.chk.types[e.id]) =>
                {
                    self.kept_constant(&sym);
                }
                Callee::Func { sym, ufcs, .. } if crate::enums::is_text(&sym) => {
                    // (Without `ufcs`, what's before the dot is a module.)
                    self.case_text(if ufcs { recv } else { &args[0].value })
                }
                Callee::Func { sym, ext, ufcs } => {
                    let mut all: Vec<&Expr> = Vec::new();
                    if ufcs {
                        all.push(recv);
                    }
                    all.extend(args.iter().map(|a| &a.value));
                    self.call_fn(&sym, ext, &all, &[]);
                }
                callee @ (Callee::ChanSend | Callee::ChanSendWithin) => {
                    let Type::Chan(item) = self.ty(recv) else {
                        unreachable!()
                    };
                    let refs = is_ref(item) as i64;
                    // A channel with a size that is full: wait, then send again.
                    let value = &args[0].value;
                    let oc = self.base(recv);
                    let oc = oc && self.val_ref(recv);
                    self.push_owned(oc);
                    let ov = self.base(value);
                    let ov = ov && self.val_ref(value);
                    self.push_owned(ov);
                    let limit = if matches!(callee, Callee::ChanSendWithin) {
                        self.expr(&args[1].value, true);
                        let slot = self.new_slot(false);
                        self.store_slot(slot);
                        Some(slot)
                    } else {
                        None
                    };
                    let top = self.label("send");
                    let sent = self.label("sent");
                    self.place(&top);
                    self.emit("ldr x0, [sp, #16]");
                    self.emit("ldr x1, [sp]");
                    // The message may take the value itself, instead of a
                    // copy: one nobody else has, or a variable's last one.
                    let from = match &value.kind {
                        // (Only what this function owns: an item of a list
                        // being looped over is the list's.)
                        ExprKind::Var(n) if !ov && self.given.contains(&e.id) => {
                            Some(self.lookup(n)).filter(|&slot| self.slots[slot])
                        }
                        _ => None,
                    };
                    let gives = refs == 1 && (ov || from.is_some());
                    let open = refs == 1 && self.chk.holds_open(item);
                    self.load_imm("x2", refs | (gives as i64) << 1 | (open as i64) << 2);
                    if let Some(slot) = limit {
                        self.slot_op("ldr", "x3", slot);
                    }
                    let site = self.call_site();
                    let call = match limit {
                        Some(_) => "_bx_chan_send_within",
                        None => "_bx_chan_send",
                    };
                    self.body.push_str(&ccall_text_at(call, &site));
                    self.emit("cmp x0, #1");
                    self.emit(format!("b.ne {sent}"));
                    self.emit("bl _bx_park");
                    self.emit(format!("b {top}"));
                    self.place(&sent);
                    if gives {
                        // 2: taken, so there's nothing left to release here.
                        let kept = self.label("holds");
                        self.emit("cmp x0, #2");
                        self.emit(format!("b.ne {kept}"));
                        match from {
                            Some(slot) => self.slot_op("str", "xzr", slot),
                            None => self.emit("str xzr, [sp]"),
                        }
                        self.place(&kept);
                    }
                    if limit.is_some() {
                        // 3: the time was up, and it's still the sender's.
                        self.emit("cmp x0, #3");
                        self.emit("cset x0, ne");
                    }
                    self.drop_base(ov);
                    self.drop_base(oc);
                }
                Callee::ChanRecv => {
                    let Type::Chan(item) = self.ty(recv) else {
                        unreachable!()
                    };
                    let boxed = needs_box(item);
                    let owned = self.base(recv);
                    self.push_owned(owned);
                    let top = self.label("recv");
                    let got = self.label("got");
                    self.place(&top);
                    self.emit("ldr x0, [sp]");
                    self.emit(format!("mov x1, #{}", self.recv_how(item, boxed)));
                    self.call("bx_chan_recv");
                    self.emit("cmp x0, #1");
                    self.emit(format!("b.ne {got}"));
                    self.emit("bl _bx_park");
                    self.emit(format!("b {top}"));
                    self.place(&got);
                    self.emit("mov x0, x1");
                    self.drop_base(owned);
                }
                Callee::ChanRecvWithin => self.recv_within(recv, &args[0].value, Some(self.ty(e))),
                Callee::Select(limited) => {
                    let (others, ms) = args.split_at(args.len() - usize::from(limited));
                    let limit = self.new_slot(false);
                    match ms.first() {
                        // A limit below 0 is none left, not no limit.
                        Some(ms) => {
                            self.expr(&ms.value, true);
                            self.emit("cmp x0, #0");
                            self.emit("csel x0, x0, xzr, gt");
                        }
                        None => self.emit("mov x0, #-1"),
                    }
                    self.store_slot(limit);
                    // The message, until `SelectGot`, the first thing each line does.
                    let got = self.new_slot(false);
                    let channels = std::iter::once(&**recv).chain(others.iter().map(|a| &a.value));
                    let mut count = 0;
                    for c in channels {
                        let (ExprKind::Var(name), Type::Chan(item)) = (&c.kind, self.ty(c)) else {
                            unreachable!("the parser's own variables")
                        };
                        self.selected.insert(name.clone(), got);
                        let how = self.recv_how(item, needs_box(item));
                        let owned = self.base(c);
                        if how > 0 {
                            self.emit(format!("add x0, x0, #{how}"));
                        }
                        debug_assert!(!owned);
                        self.push();
                        count += 1;
                    }
                    let top = self.label("select");
                    let done = self.label("got");
                    self.place(&top);
                    self.load_slot(limit);
                    self.emit("mov x2, x0");
                    self.emit(format!("mov x1, #{count}"));
                    self.emit("mov x0, sp");
                    self.call("bx_select");
                    self.emit("cmp x0, #1");
                    self.emit(format!("b.ne {done}"));
                    self.emit("bl _bx_park");
                    self.emit(format!("b {top}"));
                    self.place(&done);
                    self.sp_add(16 * count);
                    self.emit("sub x9, x0, #2");
                    self.emit("mov x0, x1");
                    self.store_slot(got);
                    self.emit("mov x0, x9");
                }
                Callee::SelectGot => {
                    let ExprKind::Var(name) = &recv.kind else {
                        unreachable!("the parser's own variable")
                    };
                    let got = self.selected[name];
                    self.load_slot(got);
                }
                Callee::ReceivedValue => {
                    // `ch.receive_within(ms).value()`: no answer is built,
                    // just the optional.
                    if let ExprKind::Method { recv: ch, args, .. } = &recv.kind {
                        if matches!(self.chk.callees[recv.id], Some(Callee::ChanRecvWithin)) {
                            return self.recv_within(ch, &args[0].value, None);
                        }
                    }
                    let Type::Enum(eid) = self.ty(recv) else {
                        unreachable!("checked: a Received")
                    };
                    let message = self.chk.enums[*eid].cases[0];
                    let item = self.chk.structs[message].fields[0].1.clone();
                    let owned = self.base(recv);
                    self.push_owned(owned);
                    let nothing = self.label("novalue");
                    let done = self.label("value");
                    self.emit("ldr x1, [x0, #8]");
                    self.load_addr("x2", &format!("Ldesc{message}"));
                    self.emit("cmp x1, x2");
                    self.emit(format!("b.ne {nothing}"));
                    self.emit("ldr x0, [x0, #16]");
                    if needs_box(&item) {
                        self.call("bx_box");
                    } else {
                        self.retain_x0();
                    }
                    self.emit(format!("b {done}"));
                    self.place(&nothing);
                    self.emit("mov x0, #0");
                    self.place(&done);
                    self.drop_base(owned);
                }
                Callee::ChanClose => self.call_fn("_bx_chan_close", true, &[recv], &[]),
                Callee::ListJoin => {
                    let owned_list = self.base(recv);
                    self.push_owned(owned_list);
                    let owned_sep = self.base(&args[0].value);
                    self.push_owned(owned_sep);
                    self.emit("mov x1, x0");
                    self.emit("ldr x0, [sp, #16]");
                    self.call("bx_list_join");
                    self.drop_base(owned_sep);
                    self.drop_base(owned_list);
                }
                Callee::Print
                | Callee::Dump { .. }
                | Callee::Panic
                | Callee::ChanNew(_)
                | Callee::ChanNamed(_)
                | Callee::ListFilled
                | Callee::ListSortWith
                | Callee::ListMap
                | Callee::ListFilter
                | Callee::StrFromBytes
                | Callee::BytesFromList
                | Callee::MakeError { .. }
                | Callee::Reraise
                | Callee::MainFailed
                | Callee::Changed
                | Callee::Indirect => {
                    unreachable!()
                }
            },
            ExprKind::Index { .. } | ExprKind::Field { .. } if self.taken.contains(&e.id) => {
                self.place_addr(e);
                self.emit("ldr x1, [x0]");
                self.emit("str xzr, [x0]");
                self.emit("mov x0, x1");
            }
            ExprKind::Field { base, name, .. } if self.can_borrow(base) => {
                let at = self.borrowed_reg(base);
                let (fi, fref) = self.field_index(self.ty(base), name);
                self.emit(format!("ldr x0, [{at}, #{}]", 16 + 8 * fi));
                if fref {
                    self.retain_x0();
                }
            }
            ExprKind::Field { base, name, .. } => {
                let (fi, fref) = self.field_index(self.ty(base), name);
                let owned = self.base(base);
                self.push_owned(owned);
                self.emit(format!("ldr x0, [x0, #{}]", 16 + 8 * fi));
                if fref {
                    self.retain_x0();
                }
                self.drop_base(owned);
            }
            ExprKind::Index { base, index }
                if !self.chk.wrap[base.id] && self.items_regs_expr(base).is_some() =>
            {
                // A list whose length and items a loop keeps in registers.
                let (l, d) = self.items_regs_expr(base).unwrap();
                let idx = match self.simple(index) {
                    Some(si) => self.simple_reg(si, "x0"),
                    None => {
                        self.expr(index, true);
                        "x0".to_string()
                    }
                };
                if !self.known_in_bounds(base, index) {
                    let t = self.trap(Trap::Bounds(idx.clone(), format!("x{l}")), index.span.start);
                    self.emit(format!("cmp {idx}, x{l}"));
                    self.emit(format!("b.hs {t}"));
                }
                self.emit(load_item(
                    "x0",
                    &format!("x{d}"),
                    &idx,
                    self.byte_items(base.id),
                ));
                if self.counted(self.ty(e)) {
                    self.retain_x0();
                }
            }
            ExprKind::Index { base, index } if matches!(self.ty(base), Type::Map(..)) => {
                // m[k]: an optional, none when the key isn't there.
                let Type::Map(_, vt) = self.ty(base).clone() else {
                    unreachable!()
                };
                let mo = self.base(base);
                self.push_owned(mo);
                let ko = self.key_base(index);
                self.push_owned(ko);
                self.emit("ldr x0, [sp, #16]");
                self.emit("ldr x1, [sp]");
                self.emit(format!("mov x2, #{}", needs_box(&vt) as u8));
                self.call("bx_map_get");
                self.push();
                if ko {
                    self.emit("ldr x0, [sp, #16]");
                    self.release_x0();
                }
                if mo {
                    self.emit("ldr x0, [sp, #32]");
                    self.release_x0();
                }
                self.pop("x0");
                self.sp_add(32);
            }
            ExprKind::Index { base, index } if self.can_borrow(base) => {
                // A list in a variable: borrow it in a register, no stack
                // traffic.
                let item_ref = self.counted(self.ty(e));
                let owned = self.base(base);
                debug_assert!(!owned);
                let (obj, idx) = if let Some(si) = self.simple(index) {
                    self.emit("mov x3, x0");
                    ("x3".to_string(), self.simple_reg(si, "x0"))
                } else {
                    let h = self.hold(!self.call_free(index));
                    self.expr(index, true);
                    (self.unhold_name(h, "x1"), "x0".to_string())
                };
                if !self.known_in_bounds(base, index) {
                    let len = match self.len_reg_expr(base) {
                        Some(r) => format!("x{r}"),
                        None => {
                            self.emit(format!("ldr x2, [{obj}, #16]"));
                            "x2".to_string()
                        }
                    };
                    let t = self.trap(Trap::Bounds(idx.clone(), len.clone()), index.span.start);
                    self.emit(format!("cmp {idx}, {len}"));
                    self.emit(format!("b.hs {t}"));
                }
                self.emit(format!("ldr x2, [{obj}, #32]"));
                self.emit(load_item("x0", "x2", &idx, self.byte_items(base.id)));
                if item_ref {
                    self.retain_x0();
                }
            }
            ExprKind::Index { base, index } => {
                let item_ref = self.counted(self.ty(e));
                let owned = self.base(base);
                self.push_owned(owned);
                self.expr(index, true);
                self.emit("ldr x1, [sp]");
                if self.bounds {
                    let t = self.trap(Trap::Bounds("x0".into(), "x2".into()), index.span.start);
                    self.emit("ldr x2, [x1, #16]");
                    self.emit("cmp x0, x2");
                    self.emit(format!("b.hs {t}"));
                }
                self.emit("ldr x1, [x1, #32]");
                self.emit(load_item("x0", "x1", "x0", self.byte_items(base.id)));
                if item_ref {
                    self.retain_x0();
                }
                self.drop_base(owned);
            }
            ExprKind::If { cond, then, els } => {
                let else_l = self.label("else");
                let end_l = self.label("endif");
                self.branch_false(cond, &else_l);
                if els.is_none() && self.chosen(then, &else_l) {
                    return;
                }
                let (in_then, in_else) = self.branch_bounds(cond);
                let saved = self.at_least.clone();
                if let Some((n, k)) = in_then.filter(|(n, _)| crate::llvm::changes(then, n) == 0) {
                    let slot = self.lookup(&n);
                    self.at_least.insert(slot, k);
                }
                self.block(then, want);
                self.at_least = saved.clone();
                self.emit(format!("b {end_l}"));
                self.place(&else_l);
                if let Some(eb) = els {
                    if let Some((n, k)) = in_else.filter(|(n, _)| crate::llvm::changes(eb, n) == 0)
                    {
                        let slot = self.lookup(&n);
                        self.at_least.insert(slot, k);
                    }
                    self.block(eb, want);
                    self.at_least = saved;
                }
                self.place(&end_l);
            }
            ExprKind::Match { scrut, arms } => self.match_expr(scrut, arms, want),
            ExprKind::Catch { .. } => unreachable!("rewritten into a match after checking"),
        }
    }

    /// `if a > b { n += 100 }`, once its condition is written: computes the
    /// sum either way and picks one of the two, without a jump. A small
    /// method that did this 100 million times took 180 ms with the jump, 137
    /// without. False, and nothing changed, when it's anything else.
    fn chosen(&mut self, then: &Block, else_l: &str) -> bool {
        let [stmt] = &then[..] else {
            return false;
        };
        let StmtKind::Assign { target, value } = &stmt.kind else {
            return false;
        };
        let (target, value): (&Expr, &Expr) = (target, value);
        let (ExprKind::Var(name), ExprKind::Binary(op, l, by)) = (&target.kind, &value.kind) else {
            return false;
        };
        let (ExprKind::Var(from), ExprKind::Int(by)) = (&l.kind, &by.kind) else {
            return false;
        };
        if from != name
            || !matches!(op, BinOp::Add | BinOp::Sub)
            || !(1..=4095).contains(by)
            || *self.ty(value) != Type::Int
            || self.chk.wrap[value.id]
            || self.cov.is_some()
        {
            return false;
        }
        let Some(Simple::Slot(slot)) = self.simple(target) else {
            return false;
        };
        let Some(var) = self.regs[slot] else {
            return false;
        };
        // The condition's last two lines: `cmp`, and the jump when it's false.
        // (`and`, `or` and `== 0` jump in other ways, and are left alone.)
        let jump = self.last_line().unwrap_or("").to_string();
        let Some(no) = jump
            .strip_suffix(else_l)
            .and_then(|j| j.trim_end().strip_prefix("b."))
        else {
            return false;
        };
        if self.body.matches(else_l).count() != 1 {
            return false;
        }
        self.drop_last_line();
        let cmp = self.last_line().unwrap_or("").to_string();
        if !cmp.starts_with("cmp ") || cmp.contains("x3") {
            self.emit(jump);
            return false;
        }
        self.drop_last_line();
        let (sum, wrong) = match op {
            BinOp::Add => ("add", "lt"),
            _ => ("sub", "gt"),
        };
        self.emit(format!("{sum} x3, x{var}, #{by}"));
        self.emit(cmp);
        self.emit(format!("csel x3, x{var}, x3, {no}"));
        // Past the largest (or smallest) Int, it comes out on the wrong side.
        if self.checks {
            let t = self.trap(Trap::Overflow, value.span.start);
            self.emit(format!("cmp x3, x{var}"));
            self.emit(format!("b.{wrong} {t}"));
        }
        self.emit(format!("mov x{var}, x3"));
        true
    }

    /// The lower bound an `if` condition gives a variable in each branch:
    /// `n < 2` gives `n >= 2` in the `else`, `n > 0` gives `n >= 1` in the
    /// `then` (also written the other way round, `2 > n`).
    #[allow(clippy::type_complexity)]
    fn branch_bounds(&self, cond: &Expr) -> (Option<(String, i64)>, Option<(String, i64)>) {
        let ExprKind::Binary(op, l, r) = &cond.kind else {
            return (None, None);
        };
        let (op, var, k) = match (&l.kind, &r.kind) {
            (ExprKind::Var(n), ExprKind::Int(k)) => (*op, n, *k),
            (ExprKind::Int(k), ExprKind::Var(n)) => match op {
                BinOp::Lt => (BinOp::Gt, n, *k),
                BinOp::Le => (BinOp::Ge, n, *k),
                BinOp::Gt => (BinOp::Lt, n, *k),
                BinOp::Ge => (BinOp::Le, n, *k),
                _ => return (None, None),
            },
            _ => return (None, None),
        };
        if *self.ty(l) != Type::Int && *self.ty(r) != Type::Int {
            return (None, None);
        }
        let v = var.clone();
        match op {
            BinOp::Lt => (None, Some((v, k))),
            BinOp::Le => (None, k.checked_add(1).map(|k| (v, k))),
            BinOp::Ge => (Some((v, k)), None),
            BinOp::Gt => (k.checked_add(1).map(|k| (v, k)), None),
            _ => (None, None),
        }
    }

    /// Whether `l - c` (or `l + -c`) can't overflow because of a lower bound
    /// known for the variable `l` (see `at_least`).
    fn bounded_step(&self, op: BinOp, l: &Expr, r: &Expr) -> bool {
        let (ExprKind::Var(n), ExprKind::Int(c)) = (&l.kind, &r.kind) else {
            return false;
        };
        let c = match op {
            BinOp::Sub => *c,
            BinOp::Add => match c.checked_neg() {
                Some(c) => c,
                None => return false,
            },
            _ => return false,
        };
        let Some(&low) = self.at_least.get(&self.lookup(n)) else {
            return false;
        };
        c >= 0 && low.checked_sub(c).is_some()
    }

    fn callee(&self, e: &Expr) -> Callee {
        self.chk.callees[e.id]
            .clone()
            .expect("checker resolves every call")
    }

    fn call_expr(&mut self, args: &[Arg], e: &Expr) {
        match self.callee(e) {
            Callee::Print => {
                // Evaluate everything first (that may switch processes), then
                // print the line with runtime calls only, so it can't be split.
                let mut owned = Vec::new();
                for a in args {
                    let v = &a.value;
                    if matches!(self.ty(v), Type::Str | Type::Decimal) {
                        owned.push(self.base(v));
                    } else {
                        self.expr(v, true);
                        owned.push(false);
                    }
                    let o = *owned.last().unwrap();
                    self.push_owned(o);
                }
                let n = args.len();
                for (i, a) in args.iter().enumerate() {
                    let off = 16 * (n - 1 - i);
                    self.emit(format!("ldr x0, [sp, #{off}]"));
                    self.call(match self.ty(&a.value) {
                        Type::Str => "bx_print_str",
                        Type::Bool => "bx_print_bool",
                        Type::Float => "bx_print_float",
                        Type::Decimal => "bx_print_dec",
                        _ => "bx_print_int",
                    });
                }
                self.call("bx_print_newline");
                for (i, &o) in owned.iter().enumerate() {
                    if o {
                        self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - 1 - i)));
                        self.release_x0();
                    }
                }
                self.sp_add(16 * n);
            }
            Callee::Dump { stop } => {
                // As for print: evaluate everything first, then build the
                // text with runtime calls only and write it at once.
                let mut owned = Vec::new();
                for a in args {
                    let v = &a.value;
                    let o = if self.counted(self.ty(v)) || self.chk.wrap[v.id] {
                        self.base(v)
                    } else {
                        self.expr(v, true);
                        false
                    };
                    owned.push(o);
                    self.push_owned(o);
                }
                let what = if stop { "dd" } else { "dump" };
                let head = format!("{what} at {}", self.sm.location(e.span.start));
                let head = self.string_label(&head);
                self.load_addr("x0", &head);
                self.call("bx_dump_begin");
                let n = args.len();
                for (i, a) in args.iter().enumerate() {
                    let v = &a.value;
                    let t = if self.chk.wrap[v.id] {
                        Type::Opt(Box::new(self.ty(v).clone()))
                    } else {
                        self.ty(v).clone()
                    };
                    let desc = self.dump_desc(&t);
                    let text = self.sm.text(v.span).to_string();
                    let text = self.string_label(&text);
                    self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - 1 - i)));
                    self.load_addr("x1", &desc);
                    self.load_addr("x2", &text);
                    self.call("bx_dump_value");
                }
                self.emit(format!("mov x0, #{}", stop as u8));
                self.call("bx_dump_end");
                for (i, &o) in owned.iter().enumerate() {
                    if o {
                        self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - 1 - i)));
                        self.release_x0();
                    }
                }
                self.sp_add(16 * n);
            }
            Callee::Panic => {
                // The message in x0 (the process stops, so it is never released),
                // and where `panic` was called in x1, as for a built-in check.
                self.expr(&args[0].value, true);
                let loc = self.sm.runtime_loc(e.span.start, "");
                let loc_label = self.string_label(&loc);
                self.load_addr("x1", &loc_label);
                self.call("bx_panic");
            }
            Callee::Ctor(sid) => self.construct(sid, args),
            Callee::Changed => self.emit(format!("ldr x0, [x28, #{CHANGED_AT}]")),
            Callee::MainFailed => {
                let all: Vec<&Expr> = args.iter().map(|a| &a.value).collect();
                self.call_fn("_bx_main_failed", true, &all, &[]);
            }
            Callee::Reraise => {
                self.expr(&args[0].value, true);
                self.wrap_in(self.chk.err_sid);
            }
            Callee::MakeError { kind, fields, kept } => {
                // Error { message, kind, fields }, inside the `err` case.
                self.expr(&args[0].value, true);
                self.push_owned(true);
                self.load_addr("x0", &format!("Ldesc{kind}"));
                self.call("bx_struct_new");
                self.push_owned(true);
                if fields {
                    self.expr(&args[1].value, true);
                } else {
                    // Map[String, String]: both keys and values are references.
                    self.emit("mov x0, #3");
                    self.call("bx_map_new");
                }
                self.push_owned(true);
                self.load_addr("x0", &format!("Ldesc{}", self.chk.error_sid));
                self.call("bx_struct_new");
                for fi in (0..3).rev() {
                    self.pop("x1");
                    self.emit(format!("str x1, [x0, #{}]", 16 + 8 * fi));
                }
                if !kept {
                    self.wrap_in(self.chk.err_sid);
                }
            }
            Callee::Func { sym, .. }
                if crate::consts::is_hidden(&sym) && is_ref(&self.chk.types[e.id]) =>
            {
                self.kept_constant(&sym);
            }
            Callee::Func { sym, .. } if crate::enums::is_text(&sym) => {
                self.case_text(&args[0].value)
            }
            Callee::Func { sym, ext, .. } => {
                let all: Vec<&Expr> = args.iter().map(|a| &a.value).collect();
                self.call_fn(&sym, ext, &all, &[]);
            }
            Callee::ChanNew(item) => {
                if args.is_empty() {
                    self.call("bx_chan_new");
                } else {
                    self.expr(&args[0].value, true);
                    self.call("bx_chan_new_max");
                }
                if self.chk.channel_loops(&item) {
                    self.call("bx_chan_loops");
                }
            }
            Callee::ChanNamed(item) => {
                let refs = is_ref(&item) as i64;
                let ty = crate::check::type_id(&item);
                self.call_fn("_bx_chan_named", true, &[&args[0].value], &[refs, ty]);
            }
            Callee::Indirect => {
                let ExprKind::Call { name, .. } = &e.kind else {
                    unreachable!()
                };
                // The last one is the function value itself (closures.rs), for
                // what a closure copied. A function has at most eight parameters,
                // so after eight nobody reads it, and Intel has no place for it.
                let all: Vec<&Expr> = args.iter().map(|a| &a.value).take(8).collect();
                self.args_to_regs(&all);
                let slot = self.lookup(name);
                // A function value is an object; its first field is the code.
                self.slot_op("ldr", "x16", slot);
                self.emit("ldr x16, [x16, #16]");
                self.emit("blr x16");
                let site = self.call_site();
                self.body.push_str(&site);
            }
            other => unreachable!("call resolved to {other:?}"),
        }
    }

    /// The value of a constant that isn't a plain number or text (those are in
    /// the code already): a list, a map. Made at its first use, by its hidden
    /// function, and kept for every process: from then on it's one read.
    fn kept_constant(&mut self, sym: &str) {
        let next = self.kept.len();
        let nth = *self.kept.entry(sym.to_string()).or_insert(next);
        let place = format!("Lconst{nth}");
        let there = self.label("there");
        self.load_addr("x0", &place);
        self.emit("ldr x0, [x0]");
        self.emit(format!("cbnz x0, {there}"));
        self.call_fn(sym, false, &[], &[]);
        self.load_addr("x1", &place);
        self.call("bx_const_keep");
        self.body.push_str(&format!("{there}:\n"));
    }

    /// Calls a function. BinX functions take ownership of their arguments;
    /// C functions (`ext`) only borrow them, so the caller releases afterwards.
    /// `xs.sort()`, `xs.contains(v)`...: a function of runtime/list.c. One
    /// that changes the list gets it unshared, as `push` does.
    fn list_tool(&mut self, tool: &crate::check::ListTool, recv: &Expr, args: &[Arg]) {
        use crate::check::LP;
        let Type::List(item) = self.ty(recv).clone() else {
            unreachable!("checked: a list")
        };
        let key = match args.first().map(|a| self.ty(&a.value)) {
            Some(Type::List(k)) if tool.params == [LP::Keys] => Some((**k).clone()),
            _ => None,
        };
        let extra: Vec<i64> =
            crate::check::list_extra(tool, &item, key.as_ref(), list_kind(&item) as i64)
                .into_iter()
                .collect();
        if !tool.edits {
            let mut all = vec![recv];
            all.extend(args.iter().map(|a| &a.value));
            return self.call_fn(tool.sym, true, &all, &extra);
        }
        if let ([LP::Bytes], Some(b)) = (
            tool.params,
            args.first().and_then(|a| self.looked_bytes(&a.value)),
        ) {
            // `out.append(text.to_bytes())`: they're copied from where they are.
            self.list_to_change(recv);
            // (x0 has the list.)
            self.look_into_regs(&[recv, b], &[1]);
            self.call("bx_list_append_from");
            return;
        }
        // The arguments first, then the list made unshared. An item goes
        // into the list; keys are only looked at.
        let mut keys = None;
        for (a, p) in args.iter().zip(tool.params) {
            if *p == LP::Keys {
                let o = self.base(&a.value) && self.val_ref(&a.value);
                self.push_owned(o);
                keys = Some(o);
            } else {
                self.expr(&a.value, true);
                let o = self.val_ref(&a.value);
                self.push_owned(o);
            }
        }
        self.list_to_change(recv);
        if keys.is_some() {
            self.emit("ldr x1, [sp]");
        } else {
            for i in (0..args.len()).rev() {
                self.pop(&format!("x{}", i + 1));
            }
        }
        for v in &extra {
            self.load_imm(&format!("x{}", args.len() + 1), *v);
        }
        self.call(tool.sym.trim_start_matches('_'));
        if let Some(o) = keys {
            self.drop_base(o);
        }
    }

    /// x0: the list that `recv` names, which nobody else has from here on.
    fn list_to_change(&mut self, recv: &Expr) {
        match &recv.kind {
            ExprKind::Var(n) if self.unique.contains(&self.lookup(n)) => {
                let slot = self.lookup(n);
                self.load_slot(slot);
            }
            _ => {
                let _ = self.place_addr(recv);
                self.make_unique_at();
            }
        }
    }

    /// Bytes that can be read where they are: a variable, a field or a text
    /// written in the program, or the text of one with `.to_bytes()` (the same bytes in the same place).
    fn looked_bytes<'e>(&self, e: &'e Expr) -> Option<&'e Expr> {
        let of = match &e.kind {
            ExprKind::Method {
                recv, name, args, ..
            } if name == "to_bytes"
                && args.is_empty()
                && *self.ty(recv) == Type::Str
                && !self.converted(e) =>
            {
                recv
            }
            _ => e,
        };
        (self.can_borrow(of) || self.constant(of)).then_some(of)
    }

    fn call_fn(&mut self, sym: &str, ext: bool, args: &[&Expr], extra: &[i64]) {
        let n = args.len();
        // Taken before the arguments, whose own calls must not see it.
        let giving = self.giving.take();
        let bare = std::mem::take(&mut self.want_bare);
        if !ext && !bare && self.open_call(sym, args) {
            return;
        }
        if sym == "_bx_park" {
            // Switches processes: must run on the process stack.
            self.emit("bl _bx_park");
            return;
        }
        let looks = if ext { 0 } else { self.looks_at(sym) };
        // `x = f(x)`: a function that wants it for itself gets it.
        let handed = giving.as_ref().and_then(|(_, arg)| {
            let i = args.iter().position(|a| std::ptr::eq(*a, *arg))?;
            (looks >> i & 1 == 0).then_some(i)
        });
        if looks != 0 && handed.is_none() {
            self.call_looking(sym, args, looks, bare);
            return;
        }
        if let (Some((target, _)), Some(i)) = (&giving, handed) {
            if self.call_moving(sym, args, looks, bare, target, i) {
                return;
            }
        }
        if !ext {
            self.args_to_regs(args);
            if let Some((target, arg)) = giving {
                if args.iter().any(|a| std::ptr::eq(*a, arg)) {
                    self.give(&target, args);
                }
            }
            let sym = if bare { bared(sym) } else { sym.to_string() };
            self.emit(format!("bl {sym}"));
            let site = self.call_site();
            self.body.push_str(&site);
            return;
        }
        let mut owned = Vec::new();
        for a in args {
            let o = self.base(a);
            owned.push(o && self.val_ref(a));
            let o = *owned.last().unwrap();
            self.push_owned(o);
        }
        for i in 0..n {
            self.emit(format!("ldr x{i}, [sp, #{}]", 16 * (n - 1 - i)));
        }
        for (k, v) in extra.iter().enumerate() {
            self.load_imm(&format!("x{}", n + k), *v);
        }
        let site = self.call_site();
        self.body.push_str(&ccall_text_at(sym, &site));
        if owned.iter().any(|o| *o) {
            self.push();
            for (i, o) in owned.iter().enumerate() {
                if *o {
                    self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - i)));
                    self.release_x0();
                }
            }
            self.pop("x0");
        }
        self.sp_add(16 * n);
    }

    /// Calls the entrance of `sym` that leaves the arguments in `looks` to
    /// its caller. A variable, or a field inside one, is passed as it is:
    /// nothing can change it before the function returns. Another value
    /// waits on the stack meanwhile, and is let go of afterwards (by the
    /// runtime, if the function crashes).
    fn call_looking(&mut self, sym: &str, args: &[&Expr], looks: u32, bare: bool) {
        let mut sym = looking(sym);
        if bare {
            sym = bared(&sym);
        }
        let as_it_is = |g: &Self, i: usize| {
            looks >> i & 1 != 0 && (g.can_borrow(args[i]) || g.constant(args[i]))
        };
        let late: Vec<usize> = (0..args.len()).filter(|&i| as_it_is(self, i)).collect();
        let kept =
            |g: &Self, i: usize| looks >> i & 1 != 0 && !late.contains(&i) && g.val_ref(args[i]);
        let keeps: Vec<bool> = (0..args.len()).map(|i| kept(self, i)).collect();
        if !keeps.contains(&true) {
            self.args_to_regs_but(args, &late);
            self.look_into_regs(args, &late);
            self.emit(format!("bl {sym}"));
            let site = self.call_site();
            self.body.push_str(&site);
            return;
        }
        // Every other argument waits on the stack, in order.
        let waits: Vec<usize> = (0..args.len())
            .filter(|i| !late.contains(i) && self.simple(args[*i]).is_none())
            .collect();
        for &i in &waits {
            self.expr(args[i], true);
            let owned = self.val_ref(args[i]);
            self.push_owned(owned);
        }
        let n = waits.len();
        let first = self.push_tags.len() - n;
        for (k, &i) in waits.iter().enumerate() {
            self.emit(format!("ldr x{i}, [sp, #{}]", 16 * (n - 1 - k)));
            if !keeps[i] {
                self.push_tags[first + k] = false; // the function's, from here
            }
        }
        for (i, a) in args.iter().enumerate() {
            if let (Some(s), false) = (self.simple(a), waits.contains(&i)) {
                self.load_simple(&format!("x{i}"), s);
            }
        }
        self.look_into_regs(args, &late);
        self.emit(format!("bl {sym}"));
        let site = self.call_site();
        self.body.push_str(&site);
        // (x1 says whether the value is there.)
        let flag = bare.then(|| self.new_slot(false));
        if let Some(flag) = flag {
            self.slot_op("str", "x1", flag);
        }
        self.push();
        for (k, &i) in waits.iter().enumerate() {
            if keeps[i] {
                self.emit(format!("ldr x0, [sp, #{}]", 16 * (n - k)));
                // (No longer held here once it's let go of.)
                self.push_tags[first + k] = false;
                self.release_x0();
            }
        }
        self.pop("x0");
        self.sp_add(16 * n);
        if let Some(flag) = flag {
            self.slot_op("ldr", "x1", flag);
        }
    }

    /// `x = f(x, ...)`, where `x` is a variable that no other argument reads:
    /// its value moves into the call, last of all, and its place stays empty
    /// until the answer is there. So nothing is counted up and down again.
    /// The other arguments are only looked at where `f` allows it. False: it
    /// can't be done this way, and nothing was written.
    fn call_moving(
        &mut self,
        sym: &str,
        args: &[&Expr],
        looks: u32,
        bare: bool,
        target: &Expr,
        moved: usize,
    ) -> bool {
        let ExprKind::Var(name) = &target.kind else {
            return false;
        };
        let read_again = |(i, a): (usize, &&Expr)| i != moved && mentions(a, name);
        if self.restless.contains(name) || args.iter().enumerate().any(read_again) {
            return false;
        }
        let looked = |i: usize| looks >> i & 1 != 0;
        let mut late = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if looked(i) && (self.can_borrow(a) || self.constant(a)) {
                late.push(i);
            } else if looked(i) && self.val_ref(a) {
                // A new value, to let go of after the call.
                return false;
            }
        }

        let slot = self.lookup(name);
        let waiting: Vec<usize> = late.iter().copied().chain([moved]).collect();
        self.args_to_regs_but(args, &waiting);
        self.look_into_regs(args, &late);
        self.slot_op("ldr", &format!("x{moved}"), slot);
        self.slot_op("str", "xzr", slot);
        let mut sym = if looks != 0 {
            looking(sym)
        } else {
            sym.to_string()
        };
        if bare {
            sym = bared(&sym);
        }
        self.emit(format!("bl {sym}"));
        let site = self.call_site();
        self.body.push_str(&site);
        self.emptied = Some(slot);
        true
    }

    /// Text and numbers written in the program: never freed, so never counted.
    fn constant(&self, e: &Expr) -> bool {
        let written = matches!(
            e.kind,
            ExprKind::Str(_) | ExprKind::Decimal(_) | ExprKind::None
        );
        written && !self.converted(e)
    }

    /// The arguments in `late` go straight to their registers, through no
    /// other (the rest are in theirs already).
    fn look_into_regs(&mut self, args: &[&Expr], late: &[usize]) {
        for &i in late {
            let reg = format!("x{i}");
            if self.constant(args[i]) {
                let held = self.body.len();
                self.expr(args[i], true);
                // It only sets x0: that instruction, for this register.
                let code = self.body.split_off(held);
                self.body.push_str(&code.replace("x0", &reg));
            } else {
                self.borrow_into(&reg, args[i]);
            }
        }
    }

    /// Writes a small `@inline` function out in place of the call: true if it
    /// did. Its body only calculates (`small_functions`), so nothing can
    /// change while it runs: variables and fields are looked at where they
    /// are, with no count traffic, and other arguments wait in a slot.
    fn open_call(&mut self, sym: &str, args: &[&Expr]) -> bool {
        // Counting lines (`--coverage`) needs the function itself.
        let Some(&f) = self.small.get(sym) else {
            return false;
        };
        if self.cov.is_some() || f.params.len() != args.len() {
            return false;
        }
        // (Kept here: an argument can be such a call too.)
        self.opened += 1;
        let me = self.opened;
        let saved_regs = self.slot_regs;
        let mut names = HashMap::new();
        let mut mine = Vec::new();
        for (p, a) in f.params.iter().zip(args) {
            let slot = match &a.kind {
                ExprKind::Var(n) if self.can_borrow(a) => self.lookup(n),
                _ if self.can_borrow(a) => {
                    self.borrow(a);
                    let slot = self.new_slot(false);
                    self.store_slot(slot);
                    slot
                }
                _ => {
                    self.expr(a, true);
                    let owned = param_is_ref(&p.ty);
                    let slot = self.new_slot(owned);
                    self.store_slot(slot);
                    if owned {
                        mine.push(slot);
                    }
                    slot
                }
            };
            // `=` can't be in a name, so what is known about the caller's
            // names never reaches the function's.
            names.insert(format!("{}={me}", p.name), slot);
        }
        let mut body = f.body.clone();
        for s in &mut body {
            if let StmtKind::Let { name, .. } = &mut s.kind {
                *name = format!("{name}={me}");
            }
        }
        crate::ast::each_expr_in_mut(&mut body, &mut |e| {
            if let ExprKind::Var(name) = &mut e.kind {
                *name = format!("{name}={me}");
            }
        });
        self.scopes.push(names);

        let checks = (self.checks, self.bounds);
        let std = self.std_modules.iter().any(|m| *m == f.module);
        self.checks = f.keeps_check("overflow", self.unchecked, std);
        self.bounds = f.keeps_check("bounds", self.unchecked, std);
        self.block(&body, true);
        (self.checks, self.bounds) = checks;

        self.scopes.pop();
        for slot in mine {
            self.clear_slot(slot);
        }
        self.slot_regs = saved_regs;
        true
    }

    /// What `give` needs for `target = value`, if `handed_over` says so.
    fn handed_over(&self, target: &Expr, value: &Expr) -> Option<(Expr, *const Expr)> {
        if !self.counted(self.ty(target)) {
            return None;
        }
        crate::check::handed_over(self.chk, target, value)
            .filter(|a| !self.converted(a))
            .map(|a| (target.clone(), a as *const Expr))
    }

    /// The arguments are in their registers, one of them the value of
    /// `target`, which the call's result replaces. Lets go of the target's
    /// own reference and leaves it empty, so the function can hold the only
    /// one and change the value in place instead of copying it. (A crash in
    /// the function finds an empty place, which is nothing to release.)
    fn give(&mut self, target: &Expr, args: &[&Expr]) {
        let place = as_place(target).expect("checked place");
        let slot = place.steps.is_empty().then(|| self.lookup(place.root));
        if let Some(slot) = slot {
            self.slot_op("ldr", "x16", slot);
        } else {
            // Finding a field can unshare what's around it: the arguments
            // wait on the stack.
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    self.emit(format!("mov x0, x{i}"));
                }
                self.push_owned(self.val_ref(a));
            }
            self.place_addr(target);
            self.emit("ldr x16, [x0]");
        }
        let keep = self.label("keep");
        self.emit(format!("cbz x16, {keep}"));
        self.emit(format!("tbnz x16, #0, {keep}"));
        self.emit("ldr x17, [x16]");
        self.emit("cmp x17, #1");
        self.emit(format!("b.le {keep}"));
        if self.owner_checks {
            // The arguments wait in x0..x7, or x0 is where the value was.
            self.max_depth = self.max_depth.max(self.depth + 4);
            for r in [0, 2, 4, 6] {
                self.emit(format!("stp x{r}, x{}, [sp, #-16]!", r + 1));
            }
            self.emit("mov x0, x16");
            self.emit(ccall_text("_bx_release").trim());
            for r in [6, 4, 2, 0] {
                self.emit(format!("ldp x{r}, x{}, [sp], #16", r + 1));
            }
        } else {
            self.emit("sub x17, x17, #1");
            self.emit("str x17, [x16]");
        }
        match slot {
            Some(slot) => self.slot_op("str", "xzr", slot),
            None => self.emit("str xzr, [x0]"),
        }
        self.place(&keep);
        if slot.is_none() {
            for i in (0..args.len()).rev() {
                self.pop(&format!("x{i}"));
            }
        }
    }

    /// Evaluates call arguments into x0..x7. Constants and Int/Bool
    /// variables are loaded last, straight into their registers (loading them
    /// has no effects, so the order does not matter); other arguments are
    /// evaluated in order, through the stack only if there is more than one.
    fn args_to_regs(&mut self, args: &[&Expr]) {
        self.args_to_regs_but(args, &[]);
    }

    /// `args_to_regs`, except the arguments in `later`.
    fn args_to_regs_but(&mut self, args: &[&Expr], later: &[usize]) {
        let simple: Vec<Option<Simple>> = args.iter().map(|a| self.simple(a)).collect();
        let complex: Vec<usize> = (0..args.len())
            .filter(|i| simple[*i].is_none() && !later.contains(i))
            .collect();
        if complex.len() == 1 {
            let i = complex[0];
            self.expr(args[i], true);
            if i != 0 {
                self.emit(format!("mov x{i}, x0"));
            }
        } else if let Some((&last, rest)) = complex.split_last() {
            let mut holds = Vec::new();
            for (k, &i) in rest.iter().enumerate() {
                self.expr(args[i], true);
                let later_calls = complex[k + 1..].iter().any(|&j| !self.call_free(args[j]));
                let owned = self.val_ref(args[i]);
                holds.push((i, self.hold_owned(later_calls, owned)));
            }
            self.expr(args[last], true);
            if last != 0 {
                self.emit(format!("mov x{last}, x0"));
            }
            for (i, h) in holds.into_iter().rev() {
                self.unhold(h, &format!("x{i}"));
            }
        }
        for (i, s) in simple.iter().enumerate() {
            if let Some(s) = s {
                self.load_simple(&format!("x{i}"), *s);
            }
        }
    }

    /// `spawn f(args)`: the runtime deep-copies the arguments for the new
    /// process. `handle`: used as a value, leaving its Process in x0.
    fn spawn(&mut self, call: &Expr, handle: bool) {
        let Some(Callee::Func { sym, ufcs, .. }) = self.chk.callees[call.id].clone() else {
            unreachable!()
        };
        let mut args: Vec<&Expr> = Vec::new();
        match &call.kind {
            ExprKind::Call { args: a, .. } => args.extend(a.iter().map(|a| &a.value)),
            ExprKind::Method { recv, args: a, .. } => {
                if ufcs {
                    args.push(recv);
                }
                args.extend(a.iter().map(|a| &a.value));
            }
            _ => unreachable!(),
        }
        let mut mask: i64 = 0;
        for (i, a) in args.iter().enumerate() {
            self.expr(a, true);
            let o = self.val_ref(a);
            self.push_owned(o);
            if self.val_ref(a) {
                mask |= 1 << i;
            }
            // It may hold a connection, the new process's from now on.
            if self.chk.holds_conn(self.ty(a)) {
                mask |= 1 << (8 + i);
            }
            // Or a file, or a function that copied one: no longer only the
            // spawner's.
            if self.chk.holds_open(self.ty(a)) {
                mask |= 1 << (24 + i);
            }
        }
        // 2: a result, whose failure crashes the process if nothing handled
        // it (bx_proc_returned, runtime/sched.c).
        let is_result = matches!(self.ty(call), Type::Enum(e) if self.chk.enums[*e].cases.get(1) == Some(&self.chk.err_sid));
        let ret_ref = if is_result {
            2
        } else {
            is_ref(self.ty(call)) as u8
        };
        self.load_addr("x0", &sym);
        self.load_imm("x1", args.len() as i64);
        self.load_imm("x2", mask);
        self.emit("mov x3, sp");
        self.emit(format!("mov x4, #{ret_ref}"));
        self.call(if handle { "bx_spawn_h" } else { "bx_spawn" });
        self.sp_add(16 * args.len());
    }

    /// Creates a value of a `type`: evaluates the fields in source order, then fills them in.
    fn construct(&mut self, sid: usize, args: &[Arg]) {
        if self.chk.structs[sid].same.is_some() || self.chk.ok_is_value(sid) {
            return self.expr(&args[0].value, true);
        }
        if self.chk.is_plain_ok(sid) {
            return self.wrap_in(sid);
        }
        if self.chk.text_case(sid).is_some() {
            self.case_objs.insert(sid);
            return self.load_addr("x0", &format!("Lcase{sid}"));
        }
        let fields = &self.chk.structs[sid].fields;
        let order: Vec<usize> = args
            .iter()
            .enumerate()
            .map(|(i, a)| match &a.name {
                None => i,
                Some((n, _)) => fields.iter().position(|(f, _)| f == n).expect("checked"),
            })
            .collect();
        for a in args {
            self.expr(&a.value, true);
            let o = self.val_ref(&a.value);
            self.push_owned(o);
        }
        self.load_addr("x0", &format!("Ldesc{sid}"));
        self.call("bx_struct_new");
        for fi in order.iter().rev() {
            self.pop("x1");
            self.emit(format!("str x1, [x0, #{}]", 16 + 8 * fi));
        }
    }

    /// A function of an interface (interfaces.rs): looks at which type the
    /// value is, and jumps to that type's own function, which finds every
    /// argument where it wants it and returns straight to the caller. True
    /// when that covers every type; what's left goes on to the function's
    /// ordinary code.
    /// `look`: for the entrance `sym$look`, which they then all have.
    fn choose(&mut self, f: &Func, look: bool, bare: bool, out: &mut String) -> bool {
        let Some((of, arms)) = crate::interfaces::arms(f) else {
            return false;
        };
        let direct: Vec<Option<(usize, String)>> = arms
            .iter()
            .map(|a| self.jumps_to(f, of, a))
            .map(|to| to.filter(|(_, sym)| !bare || self.bares.contains(sym)))
            .collect();
        let whole = direct.iter().all(|d| d.is_some());
        let direct: Vec<(usize, String)> = direct.into_iter().flatten().collect();
        let count = direct.len();
        if count > 0 {
            out.push_str("    ldr x16, [x0, #8]\n");
        }
        for (i, (sid, sym)) in direct.into_iter().enumerate() {
            let sym = if look { looking(&sym) } else { sym };
            let sym = if bare { bared(&sym) } else { sym };
            if whole && i + 1 == count {
                let _ = writeln!(out, "    b {sym}");
                break;
            }
            let next = self.label("type");
            let desc = format!("Ldesc{sid}");
            let _ = writeln!(
                out,
                "    adrp x17, {desc}@PAGE\n    add x17, x17, {desc}@PAGEOFF\n    cmp x16, x17\n    b.ne {next}\n    b {sym}\n{next}:"
            );
        }
        whole && count > 0
    }

    /// Which arguments each function only looks at (bit i: argument i): those
    /// it never changes, gives back as they are, or sends away. (What it
    /// keeps a copy of, it counts itself.)
    ///
    /// A function that's only started as a process, and never called, owns
    /// them all: nobody else could keep them for it.
    ///
    /// And those that are handed everything all the same (`handed`).
    fn lookers(
        &self,
        prog: &Program,
        called: &HashSet<String>,
    ) -> (HashMap<String, u32>, HashSet<String>) {
        let mut all: HashMap<String, u32> = HashMap::new();
        let mut handed = HashSet::new();
        for f in prog.funcs.iter().filter(|f| !f.is_extern) {
            let wanted = wanted_names(self.chk, f);
            let mut looks = 0;
            for (i, p) in f.params.iter().enumerate() {
                if param_is_ref(&p.ty) && !wanted.contains(p.name.as_str()) {
                    looks |= 1 << i;
                }
            }
            let sym = symbol(&f.module, &f.name, false);
            if self.started.contains(&sym) && !called.contains(&sym) {
                looks = 0;
            }
            all.insert(sym, looks);
        }
        // An interface's function jumps to the types' own: they all have to
        // agree on whose the arguments are.
        let mut groups: Vec<Vec<String>> = Vec::new();
        for f in &prog.funcs {
            let Some((of, arms)) = crate::interfaces::arms(f) else {
                continue;
            };
            let me = symbol(&f.module, &f.name, false);
            let to: Vec<_> = arms.iter().map(|a| self.jumps_to(f, of, a)).collect();
            if to.iter().any(|t| t.is_none()) {
                all.insert(me, 0);
                handed.extend(to.into_iter().flatten().map(|(_, sym)| sym));
                continue;
            }
            // (Its own arms only pass the arguments on.)
            let refs = f.params.iter().enumerate();
            let refs = refs.filter(|(_, p)| param_is_ref(&p.ty));
            all.insert(me.clone(), refs.fold(0, |m, (i, _)| m | 1 << i));
            let mut group: Vec<String> = to.into_iter().flatten().map(|(_, sym)| sym).collect();
            group.push(me);
            groups.push(group);
        }
        // A type can be in several interfaces: until nothing changes.
        loop {
            let mut changed = false;
            for group in &groups {
                let of = |s: &String| all.get(s).copied().unwrap_or(0);
                let agreed = group.iter().map(of).fold(u32::MAX, |a, b| a & b);
                for sym in group {
                    changed |= all.insert(sym.clone(), agreed) != Some(agreed);
                }
            }
            if !changed {
                return (all, handed);
            }
        }
    }

    /// The type of the arm `a`, and the function it only passes its arguments
    /// on to: one that gives what `f` gives, as it is.
    fn jumps_to(&self, f: &Func, of: &Expr, a: &Arm) -> Option<(usize, String)> {
        let Pattern::Case(name, _) = &a.pat else {
            return None;
        };
        let Type::Enum(eid) = self.ty(of) else {
            return None;
        };
        let mut cases = self.chk.enums[*eid].cases.iter();
        let sid = *cases.find(|&&s| self.chk.structs[s].name == *name)?;
        let same = self.chk.structs[sid].same?;
        // A `var fn` with an answer leaves its changed value too: only
        // another such function does that for it.
        let answers = f.method.as_ref().is_some_and(|m| m.answers);
        let mut call = match (&a.body[0].kind, a.body.len()) {
            (StmtKind::Let { value, .. }, 3) if answers => {
                let gives = |s: &Stmt| match &s.kind {
                    StmtKind::Return(Some(e)) => {
                        self.chk.okwrap[e.id].is_none() && !self.chk.wrap[e.id]
                    }
                    _ => false,
                };
                gives(&a.body[2]).then_some(value)?
            }
            _ if answers => return None,
            (StmtKind::Return(Some(e)), 1) => e,
            // It gives nothing, and neither does `f`.
            (StmtKind::Expr(e), 2) if f.ret.is_none() => e,
            _ => return None,
        };
        // The changed value of a `var fn`, back in the interface.
        if let (Some(Callee::Ctor(_)), ExprKind::Call { args, .. }) =
            (&self.chk.callees[call.id], &call.kind)
        {
            call = &args[0].value;
        }
        let as_it_is = self.chk.okwrap[call.id].is_none() && !self.chk.wrap[call.id];
        match &self.chk.callees[call.id] {
            Some(Callee::Func {
                sym, ext: false, ..
            }) if as_it_is => Some((same, sym.clone())),
            _ => None,
        }
    }

    /// `match find(id) { some(n) -> ...  none -> ... }`, or `ok(n)` and
    /// `err(e)`, for a number or a Bool: the value and the error each have
    /// their place, and no box is made.
    fn match_bare(&mut self, scrut: &Expr, arms: &[Arm], want: bool) {
        let fails = !matches!(self.ty(scrut), Type::Opt(_));
        self.two_registers(scrut);
        let there = self.new_slot(false);
        self.slot_op("str", "x1", there);
        let v = self.new_slot(false);
        self.store_slot(v);
        // The error, when that's what came.
        let error = fails.then(|| self.new_slot(true));
        if let Some(error) = error {
            self.slot_op("ldr", "x1", there);
            self.emit("cmp x1, #0");
            self.emit("csel x0, xzr, x0, ne");
            self.store_slot(error);
        }
        let end = self.label("mend");
        for arm in arms {
            let next = self.label("arm");
            let saved_regs = self.slot_regs;
            self.scopes.push(HashMap::new());
            let (when, name) = match &arm.pat {
                Pattern::None => (Some(false), None),
                Pattern::Some(name) => (Some(true), Some(name)),
                Pattern::Case(name, binds) => (Some(name == "ok"), binds.first()),
                _ => (None, None),
            };
            if let Some(when) = when {
                self.load_slot(there);
                let br = if when { "cbz" } else { "cbnz" };
                self.emit(format!("{br} x0, {next}"));
            }
            if let Some(name) = name.filter(|n| names_used(&arm.body).contains(*n)) {
                match error {
                    Some(error) if when == Some(false) => {
                        self.load_slot(error);
                        self.emit("ldr x0, [x0, #16]");
                        self.retain_x0();
                        let s = self.declare(name, true);
                        self.store_slot(s);
                    }
                    _ => {
                        self.load_slot(v);
                        let s = self.declare(name, false);
                        self.store_slot(s);
                    }
                }
            }
            self.block(&arm.body, want);
            let binds = self.scopes.pop().unwrap();
            self.release_scope(&binds);
            self.slot_regs = saved_regs;
            self.emit(format!("b {end}"));
            self.place(&next);
        }
        self.place(&end);
        if let Some(error) = error {
            self.clear_slot(error);
        }
    }

    /// For a `match` of many numbers or texts on the value in slot `h`: goes
    /// to the arm that fits, instead of asking each in turn. Gives the label
    /// of each arm; none for a small one, which is quicker as it's written.
    fn find_arm(&mut self, h: usize, arms: &[Arm]) -> Vec<String> {
        // (The last arm takes everything else: the checker made sure.)
        let mut numbers: BTreeMap<i64, usize> = BTreeMap::new();
        let mut texts: Vec<&str> = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            match &arm.pat {
                Pattern::Int(v) => {
                    numbers.entry(*v).or_insert(i);
                }
                Pattern::Str(s) => texts.push(s),
                Pattern::Wildcard if i == arms.len() - 1 => {}
                _ => return Vec::new(),
            }
        }
        if numbers.len() < MANY_NUMBERS && texts.len() < MANY_TEXTS {
            return Vec::new();
        }

        let to: Vec<String> = arms.iter().map(|_| self.label("is")).collect();
        self.load_slot(h);
        if texts.is_empty() {
            let numbers: Vec<(i64, usize)> = numbers.into_iter().collect();
            self.go_to(&numbers, &to);
            return to;
        }
        let table = self.label("texts");
        let labels: Vec<String> = texts.iter().map(|s| self.string_label(s)).collect();
        crate::casetable::write(&mut self.text_tables, &table, &texts, &labels);
        self.load_addr("x1", &table);
        self.call("bx_find_text");
        self.go_between(0, texts.len(), &to);
        to
    }

    /// To the arm of the number in x0, halving what's left at each step.
    fn go_to(&mut self, numbers: &[(i64, usize)], to: &[String]) {
        let Some(&(v, arm)) = numbers.get(numbers.len() / 2) else {
            self.emit(format!("b {}", to[to.len() - 1]));
            return;
        };
        let (below, above) = (
            &numbers[..numbers.len() / 2],
            &numbers[numbers.len() / 2 + 1..],
        );
        self.load_imm("x1", v);
        self.emit("cmp x0, x1");
        self.emit(format!("b.eq {}", to[arm]));
        if !below.is_empty() {
            let less = self.label("less");
            self.emit(format!("b.lt {less}"));
            self.go_to(above, to);
            self.place(&less);
            return self.go_to(below, to);
        }
        self.go_to(above, to);
    }

    /// To arm number x0, from `first` to `last`.
    fn go_between(&mut self, first: usize, last: usize, to: &[String]) {
        if first == last {
            self.emit(format!("b {}", to[first]));
            return;
        }
        let half = first + (last - first) / 2;
        let more = self.label("more");
        self.load_imm("x1", half as i64);
        self.emit("cmp x0, x1");
        self.emit(format!("b.gt {more}"));
        self.go_between(first, half, to);
        self.place(&more);
        self.go_between(half + 1, last, to);
    }

    fn match_expr(&mut self, scrut: &Expr, arms: &[Arm], want: bool) {
        let st = self.ty(scrut);
        let scrut_ref = self.counted(st);
        if self.bare_call(scrut) {
            return self.match_bare(scrut, arms, want);
        }
        self.expr(scrut, true);
        let h = self.new_slot(scrut_ref);
        self.store_slot(h);
        let end = self.label("mend");
        let found = self.find_arm(h, arms);
        for (i, arm) in arms.iter().enumerate() {
            // `"sat", "sun" -> x` is two arms with one body: written once.
            if !found.is_empty() && arm.as_next {
                self.place(&found[i]);
                continue;
            }
            let next = self.label("arm");
            let saved_regs = self.slot_regs;
            self.scopes.push(HashMap::new());
            match &arm.pat {
                // The way here is found already.
                _ if !found.is_empty() => self.place(&found[i]),
                Pattern::Wildcard => {}
                Pattern::None => {
                    self.load_slot(h);
                    self.emit(format!("cbnz x0, {next}"));
                }
                Pattern::Some(name) => {
                    self.load_slot(h);
                    self.emit(format!("cbz x0, {next}"));
                    if names_used(&arm.body).contains(name) {
                        let Type::Opt(inner) = st else { unreachable!() };
                        if needs_box(inner) {
                            self.emit("ldr x0, [x0, #16]");
                            let s = self.declare(name, false);
                            self.store_slot(s);
                        } else {
                            // The value itself goes to the name: nothing
                            // else looks at what was matched any more.
                            let s = self.declare(name, true);
                            self.store_slot(s);
                            self.slot_op("str", "xzr", h);
                        }
                    }
                }
                Pattern::Int(v) => {
                    self.load_slot(h);
                    self.load_imm("x1", *v);
                    self.emit("cmp x0, x1");
                    self.emit(format!("b.ne {next}"));
                }
                Pattern::Bool(b) => {
                    self.load_slot(h);
                    self.emit(format!("cmp x0, #{}", *b as u8));
                    self.emit(format!("b.ne {next}"));
                }
                Pattern::Str(s) => {
                    let l = self.string_label(s);
                    self.load_slot(h);
                    self.load_addr("x1", &l);
                    self.call("bx_str_eq");
                    self.emit(format!("cbz x0, {next}"));
                }
                Pattern::Case(name, binds) => {
                    // Each case has its own descriptor: compare the value's.
                    let Type::Enum(eid) = st else { unreachable!() };
                    let sid = *self.chk.enums[*eid]
                        .cases
                        .iter()
                        .find(|&&s| self.chk.structs[s].name == *name)
                        .expect("checked case");
                    // An interface's is the type's own object (check.rs, `same`).
                    let same = self.chk.structs[sid].same;
                    self.load_slot(h);
                    // `ok(v)` of a value with no box: anything but the failure.
                    let bare = self.chk.ok_is_value(sid);
                    if bare {
                        self.if_err(&next);
                    } else {
                        self.emit("ldr x1, [x0, #8]");
                        self.load_addr("x2", &format!("Ldesc{}", same.unwrap_or(sid)));
                        self.emit("cmp x1, x2");
                        self.emit(format!("b.ne {next}"));
                    }
                    let fields = self.chk.structs[sid].fields.clone();
                    let used = names_used(&arm.body);
                    for (i, (b, (_, ft))) in binds.iter().zip(&fields).enumerate() {
                        if !used.contains(b) {
                            continue;
                        }
                        self.load_slot(h);
                        if same.is_none() && !bare {
                            self.emit(format!("ldr x0, [x0, #{}]", 16 + 8 * i));
                        }
                        let r = self.counted(ft);
                        if r {
                            self.retain_x0();
                        }
                        let s = self.declare(b, r);
                        self.store_slot(s);
                    }
                }
            }
            self.block(&arm.body, want);
            let binds = self.scopes.pop().unwrap();
            self.release_scope(&binds);
            self.slot_regs = saved_regs;
            self.emit(format!("b {end}"));
            self.place(&next);
        }
        self.place(&end);
        if scrut_ref {
            self.clear_slot(h);
        }
    }

    fn binary(&mut self, op: BinOp, l: &Expr, r: &Expr, e: &Expr) {
        // Short-circuit logic.
        if matches!(op, BinOp::And | BinOp::Or) {
            let done = self.label("sc");
            self.expr(l, true);
            let br = if op == BinOp::And { "cbz" } else { "cbnz" };
            self.emit(format!("{br} x0, {done}"));
            self.expr(r, true);
            self.place(&done);
            return;
        }

        if matches!(self.ty(l), Type::Str | Type::Bytes) {
            // String (and Bytes) + and ==/!=: borrow variables, release temporaries.
            let lo = self.base(l);
            self.push_owned(lo);
            let ro = self.base(r);
            self.push_owned(ro);
            self.emit("ldr x0, [sp, #16]");
            self.emit("ldr x1, [sp]");
            self.call(match op {
                BinOp::Add => "bx_str_concat",
                BinOp::Eq | BinOp::Ne => "bx_str_eq",
                _ => "bx_str_cmp",
            });
            let order = match op {
                BinOp::Lt => "lt",
                BinOp::Le => "le",
                BinOp::Gt => "gt",
                BinOp::Ge => "ge",
                _ => "",
            };
            if op == BinOp::Ne {
                self.emit("eor x0, x0, #1");
            } else if !order.is_empty() {
                self.emit("cmp x0, #0");
                self.emit(format!("cset x0, {order}"));
            }
            self.push();
            if ro {
                self.emit("ldr x0, [sp, #16]");
                self.release_x0();
            }
            if lo {
                self.emit("ldr x0, [sp, #32]");
                self.release_x0();
            }
            self.pop("x0");
            self.sp_add(32);
            return;
        }

        if *self.ty(l) == Type::Decimal {
            // Runtime calls on borrowed operands (temporaries released after).
            // Arithmetic results that don't fit stop the program, in every
            // build mode: a Decimal is never silently shortened.
            let lo = self.base(l);
            self.push_owned(lo);
            let ro = self.base(r);
            self.push_owned(ro);
            self.emit("ldr x0, [sp, #16]");
            self.emit("ldr x1, [sp]");
            match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                    self.call(match op {
                        BinOp::Add => "bx_dec_add",
                        BinOp::Sub => "bx_dec_sub",
                        BinOp::Mul => "bx_dec_mul",
                        _ => "bx_dec_div",
                    });
                    if op == BinOp::Div {
                        let t = self.trap(Trap::DivZero, e.span.start);
                        // DIV_ZERO in runtime/decimal.c.
                        self.emit("cmp x0, #2");
                        self.emit(format!("b.eq {t}"));
                    }
                    let t = self.trap(Trap::DecOverflow, e.span.start);
                    self.emit(format!("cbz x0, {t}"));
                }
                _ => {
                    self.call("bx_dec_cmp");
                    let cond = match op {
                        BinOp::Eq => "eq",
                        BinOp::Ne => "ne",
                        BinOp::Lt => "lt",
                        BinOp::Le => "le",
                        BinOp::Gt => "gt",
                        _ => "ge",
                    };
                    self.emit("cmp x0, #0");
                    self.emit(format!("cset x0, {cond}"));
                }
            }
            self.push();
            if ro {
                self.emit("ldr x0, [sp, #16]");
                self.release_x0();
            }
            if lo {
                self.emit("ldr x0, [sp, #32]");
                self.release_x0();
            }
            self.pop("x0");
            self.sp_add(32);
            return;
        }

        if *self.ty(l) == Type::Float {
            // IEEE 754 arithmetic: no traps (overflow gives inf, 0/0 NaN).
            self.expr(l, true);
            self.push();
            self.expr(r, true);
            self.emit("fmov d1, x0");
            self.pop("x0");
            self.emit("fmov d0, x0");
            let arith = match op {
                BinOp::Add => Some("fadd"),
                BinOp::Sub => Some("fsub"),
                BinOp::Mul => Some("fmul"),
                BinOp::Div => Some("fdiv"),
                _ => None,
            };
            if let Some(ins) = arith {
                self.emit(format!("{ins} d0, d0, d1"));
                self.emit("fmov x0, d0");
            } else {
                // Conditions that are false when either side is NaN (except `!=`).
                let cond = match op {
                    BinOp::Eq => "eq",
                    BinOp::Ne => "ne",
                    BinOp::Lt => "mi",
                    BinOp::Le => "ls",
                    BinOp::Gt => "gt",
                    _ => "ge",
                };
                self.emit("fcmp d0, d1");
                self.emit(format!("cset x0, {cond}"));
            }
            return;
        }
        if op == BinOp::Mul {
            if let Some(v) = self.hoisted_product(l, r, e.span.start) {
                self.emit(format!("mov x0, {v}"));
                return;
            }
        }
        let safe = self.bounded_step(op, l, r);
        let (a, b) = self.int_operands(l, r);
        self.int_arith(op, a, b, r, e.span.start, safe);
    }

    /// x0 = `a op b` for Ints, with its checks; `r` is the right operand.
    /// `safe`: the result is known to fit (`bounded_step`).
    fn int_arith(&mut self, op: BinOp, a: String, mut b: String, r: &Expr, at: usize, safe: bool) {
        // A divisor known to be >= 1 can't be zero or -1.
        let positive = match &r.kind {
            ExprKind::Int(v) => *v >= 1,
            ExprKind::Var(n) => self.pos_slots.contains(&self.lookup(n)),
            _ => false,
        };
        // Dividing by a constant power of two, 2..4096: no division (which
        // takes 7 to 10 cycles), as C compilers do. Rounds toward zero like
        // `sdiv`: a negative `a` gets k - 1 added before the shift. It can't
        // overflow or divide by zero, so there's nothing to check.
        if let (BinOp::Div | BinOp::Rem, Some(k)) =
            (op, b.strip_prefix('#').and_then(|k| k.parse::<i64>().ok()))
        {
            if (2..=4096).contains(&k) && k.count_ones() == 1 && a != "x2" {
                let n = k.trailing_zeros();
                self.emit(format!("add x2, {a}, #{}", k - 1));
                self.emit(format!("cmp {a}, #0"));
                self.emit(format!("csel x2, x2, {a}, lt"));
                if op == BinOp::Div {
                    self.emit(format!("asr x0, x2, #{n}"));
                } else {
                    // a - (a / k) * k: the quotient times k is x2 with its
                    // low n bits cleared.
                    self.emit(format!("and x2, x2, #{:#x}", !(k as u64 - 1)));
                    self.emit(format!("sub x0, {a}, x2"));
                }
                return;
            }
        }
        if matches!(op, BinOp::Mul | BinOp::WrapMul | BinOp::Div | BinOp::Rem) && b.starts_with('#')
        {
            // These take registers only.
            self.load_imm("x1", b[1..].parse().unwrap());
            b = "x1".to_string();
        }

        // Scratch registers that are neither operand (an operand may be
        // passed in x2 or x3 straight from the code that computed it).
        let mut free = ["x2", "x3", "x17"]
            .into_iter()
            .filter(|r| *r != a && *r != b);
        let (p, h) = (free.next().unwrap(), free.next().unwrap());
        match op {
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                let b = if b.starts_with('#') {
                    // ARM takes only some bit patterns as immediates.
                    self.load_imm("x1", b[1..].parse().unwrap());
                    "x1".to_string()
                } else {
                    b
                };
                let m = match op {
                    BinOp::BitAnd => "and",
                    BinOp::BitOr => "orr",
                    _ => "eor",
                };
                self.emit(format!("{m} x0, {a}, {b}"));
            }
            BinOp::Shl | BinOp::Shr => {
                let m = if op == BinOp::Shl { "lsl" } else { "asr" };
                if let Some(k) = b.strip_prefix('#') {
                    // A constant: the checker made sure it's 0 to 63.
                    self.emit(format!("{m} x0, {a}, #{k}"));
                } else {
                    if self.checks {
                        let t = self.trap(Trap::Shift, at);
                        self.emit(format!("cmp {b}, #63"));
                        self.emit(format!("b.hi {t}"));
                    }
                    self.emit(format!("{m} x0, {a}, {b}"));
                }
            }
            // `+%`, `-%`, `*%`: the processor's own arithmetic wraps around.
            BinOp::WrapAdd => self.emit(format!("add x0, {a}, {b}")),
            BinOp::WrapSub => self.emit(format!("sub x0, {a}, {b}")),
            BinOp::WrapMul => self.emit(format!("mul x0, {a}, {b}")),
            BinOp::Add | BinOp::Sub if !self.checks || safe => {
                self.emit(format!(
                    "{} x0, {a}, {b}",
                    if op == BinOp::Add { "add" } else { "sub" }
                ));
            }
            BinOp::Mul if !self.checks => self.emit(format!("mul x0, {a}, {b}")),
            BinOp::Add | BinOp::Sub => {
                let t = self.trap(Trap::Overflow, at);
                self.emit(format!(
                    "{} x0, {a}, {b}",
                    if op == BinOp::Add { "adds" } else { "subs" }
                ));
                self.emit(format!("b.vs {t}"));
            }
            BinOp::Mul => {
                let t = self.trap(Trap::Overflow, at);
                self.emit(format!("mul {p}, {a}, {b}"));
                self.emit(format!("smulh {h}, {a}, {b}"));
                self.emit(format!("cmp {h}, {p}, asr #63"));
                self.emit(format!("b.ne {t}"));
                self.emit(format!("mov x0, {p}"));
            }
            BinOp::Div | BinOp::Rem => {
                if !positive {
                    let z = self.trap(Trap::DivZero, at);
                    self.emit(format!("cbz {b}, {z}"));
                }
                if op == BinOp::Div {
                    if !positive && self.checks {
                        // Int.MIN / -1 does not fit in an Int.
                        let ok = self.label("divok");
                        let t = self.trap(Trap::Overflow, at);
                        self.emit(format!("cmn {b}, #1"));
                        self.emit(format!("b.ne {ok}"));
                        self.emit(format!("negs {p}, {a}"));
                        self.emit(format!("b.vs {t}"));
                        self.place(&ok);
                    }
                    self.emit(format!("sdiv x0, {a}, {b}"));
                } else {
                    self.emit(format!("sdiv {p}, {a}, {b}"));
                    self.emit(format!("msub x0, {p}, {b}, {a}"));
                }
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cond = match op {
                    BinOp::Eq => "eq",
                    BinOp::Ne => "ne",
                    BinOp::Lt => "lt",
                    BinOp::Le => "le",
                    BinOp::Gt => "gt",
                    _ => "ge",
                };
                self.emit(format!("cmp {a}, {b}"));
                self.emit(format!("cset x0, {cond}"));
            }
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }
}

/// How a list stores items of type `t` (runtime/bx.h): 0 values, 1
/// references, 2 Bools and Bytes as single bytes.
/// A Map's kind for the runtime: bit 0 keys are Strings, bit 1 values are references.
fn map_kind(t: &Type) -> u8 {
    match t {
        Type::Map(k, v) => is_ref(k) as u8 | (is_ref(v) as u8) << 1,
        _ => 0,
    }
}

fn list_kind(t: &Type) -> u8 {
    match t {
        _ if byte_sized(t) => 2,
        _ if is_ref(t) => 1,
        _ => 0,
    }
}

/// The instruction loading list item `idx` from the items array at `items`
/// into `dst` (an x register).
fn load_item(dst: &str, items: &str, idx: &str, byte: bool) -> String {
    if byte {
        format!("ldrb w{}, [{items}, {idx}]", &dst[1..])
    } else {
        format!("ldr {dst}, [{items}, {idx}, lsl #3]")
    }
}

/// Where a worker keeps what a `var fn` with an answer changed (bx.h).
const CHANGED_AT: usize = 440;

/// The `@inline` functions that `open_call` can write out: one calculation
/// over the parameters, after a few `let`s if need be, with nothing that
/// changes or waits for anything.
fn small_functions<'a>(prog: &'a Program, chk: &Checked) -> HashMap<String, &'a Func> {
    fn one(b: &Block) -> Option<&Expr> {
        match b.as_slice() {
            [Stmt {
                kind: StmtKind::Expr(e),
                ..
            }] => Some(e),
            _ => None,
        }
    }
    /// The size of a whole function: its `let`s and its last expression.
    fn whole(chk: &Checked, all: &HashMap<String, &Func>, f: &Func) -> Option<usize> {
        let (last, lets) = f.body.split_last()?;
        let mut n = 0;
        for s in lets {
            let StmtKind::Let {
                mutable: false,
                value,
                ..
            } = &s.kind
            else {
                return None;
            };
            n += size(chk, all, f, value)?;
        }
        let StmtKind::Expr(e) = &last.kind else {
            return None;
        };
        Some(n + size(chk, all, f, e)?)
    }
    /// Is `name` a parameter or a `let` of `f`?
    fn known(f: &Func, name: &str) -> bool {
        f.params.iter().any(|p| p.name == name)
            || f.body
                .iter()
                .any(|s| matches!(&s.kind, StmtKind::Let { name: n, .. } if n == name))
    }
    /// How many expressions `e` is made of, or nothing when it isn't one of
    /// these. Its own `@inline` calls are written out too, so they count.
    fn size(chk: &Checked, all: &HashMap<String, &Func>, f: &Func, e: &Expr) -> Option<usize> {
        if chk.fnrefs[e.id].is_some() || chk.json[e.id].is_some() || chk.auto_try.contains(&e.id) {
            return None;
        }
        let call = |args: &[&Expr]| match &chk.callees[e.id] {
            Some(Callee::Func {
                sym, ext: false, ..
            }) => {
                let g = all.get(sym)?;
                // One level: a function that calls itself would never end.
                let inner = whole(chk, &HashMap::new(), g)?;
                args.iter()
                    .try_fold(inner, |n, a| Some(n + size(chk, all, f, a)?))
            }
            Some(
                Callee::StrMethod(_)
                | Callee::BytesMethod(_)
                | Callee::IntMethod(_)
                | Callee::FloatMethod(_),
            ) => args
                .iter()
                .try_fold(1, |n, a| Some(n + size(chk, all, f, a)?)),
            _ => None,
        };
        Some(match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => 1,
            ExprKind::None => 1,
            ExprKind::Var(n) if known(f, n) => 1,
            ExprKind::Field { base, .. } if matches!(chk.types[base.id], Type::Struct(_)) => {
                1 + size(chk, all, f, base)?
            }
            ExprKind::Index { base, index } if matches!(chk.types[base.id], Type::List(_)) => {
                1 + size(chk, all, f, base)? + size(chk, all, f, index)?
            }
            ExprKind::Unary(_, x) => 1 + size(chk, all, f, x)?,
            ExprKind::Binary(_, l, r) if !chk.deep_eqs.contains_key(&e.id) => {
                1 + size(chk, all, f, l)? + size(chk, all, f, r)?
            }
            ExprKind::If { cond, then, els } => {
                let (t, o) = (one(then)?, one(els.as_ref()?)?);
                1 + size(chk, all, f, cond)? + size(chk, all, f, t)? + size(chk, all, f, o)?
            }
            ExprKind::Method { recv, args, .. } => {
                let ufcs = !matches!(&chk.callees[e.id], Some(Callee::Func { ufcs: false, .. }));
                let mut every: Vec<&Expr> = Vec::new();
                if ufcs {
                    every.push(recv);
                }
                every.extend(args.iter().map(|a| &a.value));
                call(&every)?
            }
            ExprKind::Call { args, .. } => {
                let every: Vec<&Expr> = args.iter().map(|a| &a.value).collect();
                call(&every)?
            }
            _ => return None,
        })
    }
    // Asked for (`@inline`), or so small that a call costs more than the work.
    const MOST: usize = 40;
    const BY_ITSELF: usize = 12;
    let limit = |f: &Func| {
        // (A `var fn` with an answer leaves its changed value with the worker,
        // where the caller takes it: that's done by the end of a real call.)
        let answers = f.method.as_ref().is_some_and(|m| m.answers);
        if f.is_extern || f.ret.is_none() || answers {
            0
        } else if f.attr("inline").is_some() {
            MOST
        } else if f.attr("noinline").is_some() || f.attr("cold").is_some() {
            0
        } else {
            BY_ITSELF
        }
    };
    let fits = |all: &HashMap<String, &'a Func>, f: &Func| {
        whole(chk, all, f).is_some_and(|n| n <= limit(f))
    };
    // First those that call nothing of the kind, then those that call them.
    let named = |f: &&'a Func| (symbol(&f.module, &f.name, false), *f);
    let none = HashMap::new();
    let mut all: HashMap<String, &Func> = prog
        .funcs
        .iter()
        .filter(|f| fits(&none, f))
        .map(|f| named(&f))
        .collect();
    let callers: Vec<_> = prog
        .funcs
        .iter()
        .map(|f| named(&f))
        .filter(|(sym, f)| !all.contains_key(sym) && fits(&all, f))
        .collect();
    all.extend(callers);
    all
}

/// The entrances a function can have (`Gen::func`).
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The function's own code.
    Body,
    /// Owns every argument, and keeps those that the code only looks at.
    PassOn,
    /// The same, for the answer in two registers.
    PassOnBare,
    /// Puts the answer of `sym$bare` in a box.
    Boxed,
}

impl Way {
    fn passes_on(self) -> bool {
        matches!(self, Way::PassOn | Way::PassOnBare)
    }
}

/// The entrance of `sym` that answers in two registers.
fn bared(sym: &str) -> String {
    format!("{sym}$bare")
}

/// The expressions that give the answer of a function with the body `b`: the
/// last one and every `return`'s, or what gives theirs when that is an `if`
/// or a `match`.
fn bare_ends(chk: &Checked, b: &Block, out: &mut HashSet<usize>) {
    fn end(chk: &Checked, e: &Expr, out: &mut HashSet<usize>) {
        let own = chk.wrap[e.id] || chk.okwrap[e.id].is_some();
        match &e.kind {
            ExprKind::If {
                then,
                els: Some(els),
                ..
            } if !own => {
                last(chk, then, out);
                last(chk, els, out);
            }
            ExprKind::Match { arms, .. } if !own => {
                arms.iter().for_each(|a| last(chk, &a.body, out))
            }
            _ => {
                out.insert(e.id);
            }
        }
    }
    fn last(chk: &Checked, b: &Block, out: &mut HashSet<usize>) {
        if let Some(StmtKind::Expr(e)) = b.last().map(|s| &s.kind) {
            end(chk, e, out);
        }
    }
    fn returns(chk: &Checked, b: &Block, out: &mut HashSet<usize>) {
        fn inside(chk: &Checked, e: &Expr, out: &mut HashSet<usize>) {
            let out = std::cell::RefCell::new(out);
            each_child(
                e,
                &mut |x| inside(chk, x, &mut out.borrow_mut()),
                &mut |b| returns(chk, b, &mut out.borrow_mut()),
            );
        }
        for s in b {
            match &s.kind {
                StmtKind::Return(Some(e)) => {
                    end(chk, e, out);
                    inside(chk, e, out);
                }
                StmtKind::Let { value: e, .. } | StmtKind::Expr(e) | StmtKind::Spawn(e) => {
                    inside(chk, e, out)
                }
                StmtKind::Assign { target, value } => {
                    inside(chk, target, out);
                    inside(chk, value, out);
                }
                StmtKind::While { cond, body } => {
                    inside(chk, cond, out);
                    returns(chk, body, out);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::List(l) => inside(chk, l, out),
                        ForIter::Range(a, b) => {
                            inside(chk, a, out);
                            inside(chk, b, out);
                        }
                    }
                    returns(chk, body, out);
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    last(chk, b, out);
    returns(chk, b, out);
}

/// The functions that are started as processes (`spawn f()`), and those that
/// are called.
fn started_and_called(chk: &Checked, prog: &Program) -> (HashSet<String>, HashSet<String>) {
    type Found = std::cell::RefCell<(HashSet<String>, HashSet<String>)>;

    fn statements(chk: &Checked, b: &Block, found: &Found) {
        let mut spawned = HashSet::new();
        spawns(b, &mut spawned);
        for_each_expr(b, &mut |e| expr(chk, e, spawned.contains(&e.id), found));
    }

    fn spawns(b: &Block, out: &mut HashSet<usize>) {
        for s in b {
            match &s.kind {
                StmtKind::Spawn(e) => {
                    out.insert(e.id);
                }
                StmtKind::While { body, .. } | StmtKind::For { body, .. } => spawns(body, out),
                _ => {}
            }
        }
    }

    fn expr(chk: &Checked, e: &Expr, starts: bool, found: &Found) {
        if let Some(Callee::Func { sym, .. }) = &chk.callees[e.id] {
            let mut found = found.borrow_mut();
            let set = if starts { &mut found.0 } else { &mut found.1 };
            set.insert(sym.clone());
        }
        let spawn = matches!(e.kind, ExprKind::Spawn(_));
        each_child(e, &mut |x| expr(chk, x, spawn, found), &mut |b| {
            statements(chk, b, found)
        });
    }

    let found = Found::default();
    for f in prog.funcs.iter().filter(|f| !f.is_extern) {
        statements(chk, &f.body, &found);
    }
    found.into_inner()
}

/// The entrance of the function `sym` that only looks at arguments.
fn looking(sym: &str) -> String {
    format!("{sym}$look")
}

/// The names in `f` whose values it wants for itself: given back as they are
/// or to another variable (then moved out, not copied), sent away, or changed.
fn wanted_names(chk: &Checked, f: &Func) -> HashSet<String> {
    let mut ends = HashSet::new();
    crate::check::tails(&f.body, &mut ends);
    returned(&f.body, &mut ends);
    let (given, _) = crate::moves::given_away(chk, f);
    let mut wanted = HashSet::new();
    // `var fn`: `self` is the value it changes. (No other parameter can.)
    if f.method.as_ref().is_some_and(|m| m.var) {
        wanted.insert("self".to_string());
    }
    each_expr(&f.body, &mut |e| match &e.kind {
        ExprKind::Var(n) if ends.contains(&e.id) || given.contains(&e.id) => {
            wanted.insert(n.clone());
        }
        ExprKind::Method { args, .. } if given.contains(&e.id) => {
            if let ExprKind::Var(n) = &args[0].value.kind {
                wanted.insert(n.clone());
            }
        }
        _ => {}
    });
    wanted
}

/// Is the variable `name` read somewhere in `e`?
fn mentions(e: &Expr, name: &str) -> bool {
    let mut found = false;
    each_inside(e, &mut |x| {
        found |= matches!(&x.kind, ExprKind::Var(n) if n == name)
    });
    found
}

/// Whether a parameter of this declared type is reference counted.
fn param_is_ref(t: &TypeExpr) -> bool {
    match t {
        TypeExpr::Named(n, _) => !matches!(n.as_str(), "Int" | "Float" | "Bool"),
        TypeExpr::App(..)
        | TypeExpr::List(..)
        | TypeExpr::Map(..)
        | TypeExpr::Chan(..)
        | TypeExpr::Received(..)
        | TypeExpr::Opt(..)
        | TypeExpr::Res(..) => true,
        TypeExpr::Fn(..) => true,
        TypeExpr::Known(t, _) => is_ref(t),
    }
}

/// Escapes a field name for use inside a JSON string.
fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Variables the block writes into through a place (`xs[i] = v`, `p.x = v`,
/// `rows[i].push(v)`) or changes with a method (`xs.push(v)`, `xs.pop()`).
/// Flags: 1 = written as a list (`xs[i] = v`, `xs.push(v)`), 2 = changed with
/// a method: its length and where its items are can be others.
fn written_roots(chk: &Checked, b: &Block, out: &mut Vec<(String, u8)>) {
    /// An item of a list (`xs[i]`), not a Map's value or a field.
    fn by_number(chk: &Checked, s: &Step) -> bool {
        matches!(s, Step::Index { base_id, .. } if matches!(chk.types[*base_id], Type::List(_)))
    }
    fn add(out: &mut Vec<(String, u8)>, n: &str, flags: u8) {
        match out.iter_mut().find(|(x, _)| x == n) {
            Some(e) => e.1 |= flags,
            None => out.push((n.to_string(), flags)),
        }
    }
    fn expr(chk: &Checked, e: &Expr, out: &mut Vec<(String, u8)>) {
        match &e.kind {
            ExprKind::Method { recv, args, .. } => {
                if let Some(p) = as_place(recv).filter(|_| edits(chk, e)) {
                    match p.steps.first() {
                        None => add(out, p.root, 3),
                        Some(first) => add(out, p.root, by_number(chk, first) as u8),
                    }
                }
                expr(chk, recv, out);
                args.iter().for_each(|a| expr(chk, &a.value, out));
            }
            _ => {
                let cell = std::cell::RefCell::new(out);
                each_child(e, &mut |x| expr(chk, x, &mut cell.borrow_mut()), &mut |b| {
                    written_roots(chk, b, &mut cell.borrow_mut())
                });
            }
        }
    }
    for s in b {
        match &s.kind {
            StmtKind::Assign { target, value } => {
                if let Some(p) = as_place(target) {
                    if let Some(first) = p.steps.first() {
                        add(out, p.root, by_number(chk, first) as u8);
                    }
                }
                expr(chk, target, out);
                expr(chk, value, out);
            }
            StmtKind::While { cond, body } => {
                expr(chk, cond, out);
                written_roots(chk, body, out);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range(a, z) => {
                        expr(chk, a, out);
                        expr(chk, z, out);
                    }
                    ForIter::List(x) => expr(chk, x, out),
                }
                written_roots(chk, body, out)
            }
            StmtKind::Let { value: e, .. }
            | StmtKind::Expr(e)
            | StmtKind::Spawn(e)
            | StmtKind::Return(Some(e)) => expr(chk, e, out),
            _ => {}
        }
    }
}

/// Is every use of variable `name` in the block one that can't share its
/// value: reading `name[i]`, `name.field` or `name.len()`, writing through
/// `name[i] = v` / `name.field = v`, or `name.push(v)`? (Not: using `name`
/// itself as a value, assigning `name = v`, or declaring another `name`.)
fn only_in_place_block(chk: &Checked, name: &str, b: &Block) -> bool {
    b.iter().all(|s| match &s.kind {
        StmtKind::Let { name: n, value, .. } => n != name && only_in_place_expr(chk, name, value),
        StmtKind::Assign { target, value } => {
            let Some(p) = as_place(target) else {
                return false;
            };
            if p.root == name && p.steps.is_empty() {
                return false;
            }
            let idx_ok = p.steps.iter().all(|st| match st {
                Step::Index { index, .. } => only_in_place_expr(chk, name, index),
                Step::Field { .. } => true,
            });
            idx_ok && only_in_place_expr(chk, name, value)
        }
        StmtKind::While { cond, body } => {
            only_in_place_expr(chk, name, cond) && only_in_place_block(chk, name, body)
        }
        StmtKind::For {
            var, iter, body, ..
        } => {
            var != name
                && match iter {
                    ForIter::Range(a, z) => {
                        only_in_place_expr(chk, name, a) && only_in_place_expr(chk, name, z)
                    }
                    ForIter::List(e) => only_in_place_expr(chk, name, e),
                }
                && only_in_place_block(chk, name, body)
        }
        StmtKind::Break | StmtKind::Continue => true,
        StmtKind::Spawn(e) | StmtKind::Expr(e) => only_in_place_expr(chk, name, e),
        StmtKind::Return(v) => v.as_ref().is_none_or(|e| only_in_place_expr(chk, name, e)),
    })
}

fn only_in_place_expr(chk: &Checked, name: &str, e: &Expr) -> bool {
    let is_it = |x: &Expr| matches!(&x.kind, ExprKind::Var(n) if n == name);
    let ok = |x: &Expr| only_in_place_expr(chk, name, x);
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Decimal(_)
        | ExprKind::BigInt
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None => true,
        ExprKind::Var(n) => n != name,
        ExprKind::Interp(parts) => parts.iter().all(|p| match p {
            InterpPart::Lit(_) => true,
            InterpPart::Expr(x) => ok(x),
        }),
        ExprKind::List(items) => items.iter().all(ok),
        ExprKind::Map(entries) => entries.iter().all(|(k, v)| ok(k) && ok(v)),
        ExprKind::Unary(UnOp::Case, x) => is_it(x) || ok(x),
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) | ExprKind::AsFunc(x, _) => {
            ok(x)
        }
        ExprKind::CodeAddr(_) => true,
        ExprKind::Closure { .. } => false,
        ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
            ok(l) && ok(r)
        }
        ExprKind::Call { args, .. } => args.iter().all(|a| ok(&a.value)),
        ExprKind::Method {
            recv,
            name: m,
            args,
            ..
        } => {
            let builtin = matches!(chk.callees[e.id], Some(Callee::Len | Callee::Push))
                || string_reader(chk, e);
            let _ = m;
            (if is_it(recv) { builtin } else { ok(recv) }) && args.iter().all(|a| ok(&a.value))
        }
        ExprKind::Field { base, .. } => is_it(base) || ok(base),
        ExprKind::Index { base, index } => (is_it(base) || ok(base)) && ok(index),
        ExprKind::If { cond, then, els } => {
            ok(cond)
                && only_in_place_block(chk, name, then)
                && els
                    .as_ref()
                    .is_none_or(|b| only_in_place_block(chk, name, b))
        }
        ExprKind::Catch { .. } => false,
        ExprKind::Match { scrut, arms } => {
            ok(scrut)
                && arms.iter().all(|a| {
                    !a.pat.binds().iter().any(|n| n == name)
                        && only_in_place_block(chk, name, &a.body)
                })
        }
    }
}

/// List variables the expression reads by index or `.len()`.
/// `s.byte(i)` or `s.len()` on a String: reads it without changing or sharing it.
fn string_reader(chk: &Checked, e: &Expr) -> bool {
    match &chk.callees[e.id] {
        Some(Callee::Len) => true,
        Some(c) => crate::check::is_byte_method(c),
        _ => false,
    }
}

/// The list variables `e` only reads (`xs[i]`, `xs.len()`), and the String
/// variables it reads with `byte`/`len` (with a leading `"`).
fn read_lists(chk: &Checked, e: &Expr, out: &mut Vec<String>) {
    let add = |n: &String, out: &mut Vec<String>| {
        if !out.contains(n) {
            out.push(n.clone());
        }
    };
    match &e.kind {
        ExprKind::Index { base, index } => {
            if let (ExprKind::Var(n), Type::List(_)) = (&base.kind, &chk.types[base.id]) {
                add(n, out);
            } else {
                read_lists(chk, base, out);
            }
            read_lists(chk, index, out);
        }
        ExprKind::Method { recv, args, .. } => {
            if let (ExprKind::Var(n), Some(Callee::Len), Type::List(_)) =
                (&recv.kind, &chk.callees[e.id], &chk.types[recv.id])
            {
                add(n, out);
            } else if let (ExprKind::Var(n), Type::Str | Type::Bytes) =
                (&recv.kind, &chk.types[recv.id])
            {
                // A String read with `s.byte(i)` or `s.len()`: marked with a
                // leading `"` (no name has one).
                if string_reader(chk, e) {
                    add(&format!("\"{n}"), out);
                }
            } else {
                read_lists(chk, recv, out);
            }
            args.iter().for_each(|a| read_lists(chk, &a.value, out));
        }
        ExprKind::Interp(parts) => parts.iter().for_each(|p| {
            if let InterpPart::Expr(x) = p {
                read_lists(chk, x, out);
            }
        }),
        ExprKind::List(items) => items.iter().for_each(|x| read_lists(chk, x, out)),
        ExprKind::Map(entries) => entries.iter().for_each(|(k, v)| {
            read_lists(chk, k, out);
            read_lists(chk, v, out);
        }),
        ExprKind::Unary(_, x) | ExprKind::Try(x) | ExprKind::Spawn(x) => read_lists(chk, x, out),
        ExprKind::Binary(_, l, r) | ExprKind::Coalesce(l, r) | ExprKind::Elvis(l, r) => {
            read_lists(chk, l, out);
            read_lists(chk, r, out);
        }
        ExprKind::Call { args, .. } => args.iter().for_each(|a| read_lists(chk, &a.value, out)),
        ExprKind::Field { base, .. } => read_lists(chk, base, out),
        ExprKind::If { cond, then, els } => {
            read_lists(chk, cond, out);
            read_lists_block(chk, then, out);
            if let Some(b) = els {
                read_lists_block(chk, b, out);
            }
        }
        ExprKind::Match { scrut, arms } => {
            read_lists(chk, scrut, out);
            arms.iter()
                .for_each(|a| read_lists_block(chk, &a.body, out));
        }
        _ => {}
    }
}

fn read_lists_block(chk: &Checked, b: &Block, out: &mut Vec<String>) {
    for s in b {
        match &s.kind {
            StmtKind::Let { value, .. } => read_lists(chk, value, out),
            StmtKind::Assign { target, value } => {
                read_lists(chk, target, out);
                read_lists(chk, value, out);
            }
            StmtKind::While { cond, body } => {
                read_lists(chk, cond, out);
                read_lists_block(chk, body, out);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range(a, z) => {
                        read_lists(chk, a, out);
                        read_lists(chk, z, out);
                    }
                    ForIter::List(x) => read_lists(chk, x, out),
                }
                read_lists_block(chk, body, out);
            }
            StmtKind::Spawn(e) | StmtKind::Expr(e) => read_lists(chk, e, out),
            StmtKind::Return(Some(e)) => read_lists(chk, e, out),
            _ => {}
        }
    }
}

/// Variables of `f` that are always >= 1: declared once (`var d = 2`, or
/// `for i in 1..n`) and only ever set to a constant >= 1, increased by a
/// constant >= 0 or multiplied by one >= 1. Overflow traps, so they can't
/// wrap around to zero or below.
fn positive_names(f: &Func) -> HashSet<String> {
    #[derive(Default)]
    struct St {
        decls: HashMap<String, usize>,
        good_init: HashSet<String>,
        bad: HashSet<String>,
    }
    fn is_int(e: &Expr, min: i64) -> bool {
        matches!(e.kind, ExprKind::Int(v) if v >= min)
    }
    fn is_var(e: &Expr, n: &str) -> bool {
        matches!(&e.kind, ExprKind::Var(x) if x == n)
    }
    fn keeps(n: &str, v: &Expr) -> bool {
        match &v.kind {
            ExprKind::Int(c) => *c >= 1,
            ExprKind::Binary(BinOp::Add, l, r) => {
                (is_var(l, n) && is_int(r, 0)) || (is_int(l, 0) && is_var(r, n))
            }
            ExprKind::Binary(BinOp::Mul, l, r) => {
                (is_var(l, n) && is_int(r, 1)) || (is_int(l, 1) && is_var(r, n))
            }
            _ => false,
        }
    }
    fn decl(st: &mut St, n: &str) {
        *st.decls.entry(n.to_string()).or_default() += 1;
    }
    fn expr(st: &mut St, e: &Expr) {
        if let ExprKind::Match { arms, .. } = &e.kind {
            for a in arms {
                for n in a.pat.binds() {
                    decl(st, n);
                }
            }
        }
        let cell = std::cell::RefCell::new(st);
        each_child(e, &mut |x| expr(&mut cell.borrow_mut(), x), &mut |b| {
            block(&mut cell.borrow_mut(), b)
        });
    }
    fn block(st: &mut St, b: &Block) {
        for s in b {
            match &s.kind {
                StmtKind::Let { name, value, .. } => {
                    decl(st, name);
                    if is_int(value, 1) {
                        st.good_init.insert(name.clone());
                    }
                    expr(st, value);
                }
                StmtKind::Assign { target, value } => {
                    if let ExprKind::Var(n) = &target.kind {
                        if !keeps(n, value) {
                            st.bad.insert(n.clone());
                        }
                    }
                    expr(st, target);
                    expr(st, value);
                }
                StmtKind::While { cond, body } => {
                    expr(st, cond);
                    block(st, body);
                }
                StmtKind::For {
                    var, iter, body, ..
                } => {
                    decl(st, var);
                    match iter {
                        ForIter::Range(a, z) => {
                            if is_int(a, 1) {
                                st.good_init.insert(var.clone());
                            }
                            expr(st, a);
                            expr(st, z);
                        }
                        ForIter::List(x) => expr(st, x),
                    }
                    block(st, body);
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => expr(st, e),
                _ => {}
            }
        }
    }
    let mut st = St::default();
    for p in &f.params {
        decl(&mut st, &p.name);
    }
    block(&mut st, &f.body);
    st.good_init
        .into_iter()
        .filter(|n| st.decls.get(n) == Some(&1) && !st.bad.contains(n))
        .collect()
}

/// Is `e` a method that changes the list or Map it's called on?
fn edits(chk: &Checked, e: &Expr) -> bool {
    match &chk.callees[e.id] {
        Some(Callee::Push | Callee::MapRemove) => true,
        Some(Callee::ListTool(i)) => crate::check::LIST_TOOLS[*i].edits,
        _ => false,
    }
}

/// Has `e` a block that changes a variable: `if c { i = 2 ... }`?
fn changes(chk: &Checked, e: &Expr) -> bool {
    if quiet(chk, e) {
        return false;
    }
    let found = std::cell::Cell::new(edits(chk, e));
    each_child(
        e,
        &mut |x| found.set(found.get() || changes(chk, x)),
        &mut |b| {
            let assigns = |s: &Stmt| matches!(s.kind, StmtKind::Assign { .. });
            fn any(b: &Block, is: &dyn Fn(&Stmt) -> bool) -> bool {
                b.iter().any(|s| {
                    is(s)
                        || match &s.kind {
                            StmtKind::While { body, .. } | StmtKind::For { body, .. } => {
                                any(body, is)
                            }
                            _ => false,
                        }
                })
            }
            let mut hit = any(b, &assigns);
            for_each_expr(b, &mut |x| hit |= changes(chk, x));
            found.set(found.get() || hit);
        },
    );
    found.get()
}

/// Can working out `e`, which is `quiet`, stop the program? A number, a variable, a field
/// and a length can't; a sum may be too large, and an index outside its list.
fn can_stop(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Var(_) => false,
        ExprKind::Field { base, .. } => can_stop(base),
        ExprKind::Method { recv, .. } => can_stop(recv),
        _ => true,
    }
}

/// Can evaluating `e` change or share any variable? Not when it only reads:
/// no call, no block.
fn quiet(chk: &Checked, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Method { .. } if !matches!(chk.callees[e.id], Some(Callee::Len)) => false,
        ExprKind::Call { .. }
        | ExprKind::Spawn(_)
        | ExprKind::Try(_)
        | ExprKind::If { .. }
        | ExprKind::Match { .. }
        | ExprKind::Catch { .. } => false,
        _ => {
            let ok = std::cell::Cell::new(true);
            each_child(e, &mut |x| ok.set(ok.get() && quiet(chk, x)), &mut |_| {
                ok.set(false)
            });
            ok.get()
        }
    }
}

/// Variables changed by a block inside an expression, where an operand
/// evaluated before the block can still be waiting: `s + (if c { s = "x" ... })`.
/// Such an operand must be a value of its own, not a look at the variable
/// later: the change would show in it, or free it.
fn restless_names(chk: &Checked, b: &Block) -> HashSet<String> {
    type Out = std::cell::RefCell<HashSet<String>>;
    /// `waiting`: an operand of an outer expression can be waiting.
    fn expr(chk: &Checked, e: &Expr, waiting: bool, out: &Out) {
        if waiting
            && matches!(
                chk.callees[e.id],
                Some(Callee::ChanSend | Callee::ChanSendWithin)
            )
        {
            // A send can take the variable's value (see moves.rs).
            if let ExprKind::Method { args, .. } = &e.kind {
                if let ExprKind::Var(n) = &args[0].value.kind {
                    out.borrow_mut().insert(n.clone());
                }
            }
        }
        if waiting
            && matches!(
                chk.callees[e.id],
                Some(Callee::Push | Callee::MapRemove | Callee::ListTool(_))
            )
        {
            if let ExprKind::Method { recv, .. } = &e.kind {
                if let Some(p) = as_place(recv) {
                    out.borrow_mut().insert(p.root.to_string());
                }
            }
        }
        let inner = waiting
            || !matches!(
                e.kind,
                ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Try(_)
            );
        each_child(e, &mut |x| expr(chk, x, inner, out), &mut |b| {
            block(chk, b, waiting, out)
        });
    }
    fn block(chk: &Checked, b: &Block, waiting: bool, out: &Out) {
        for s in b {
            match &s.kind {
                StmtKind::Let { value, .. } => expr(chk, value, waiting, out),
                StmtKind::Assign { target, value } => {
                    if let Some(p) = as_place(target) {
                        if waiting {
                            out.borrow_mut().insert(p.root.to_string());
                        }
                        for step in &p.steps {
                            if let Step::Index { index, .. } = step {
                                expr(chk, index, waiting, out);
                            }
                        }
                    }
                    expr(chk, value, waiting, out);
                }
                StmtKind::While { cond, body } => {
                    expr(chk, cond, waiting, out);
                    block(chk, body, waiting, out);
                }
                StmtKind::For { iter, body, .. } => {
                    match iter {
                        ForIter::Range(a, z) => {
                            expr(chk, a, waiting, out);
                            expr(chk, z, waiting, out);
                        }
                        ForIter::List(x) => expr(chk, x, waiting, out),
                    }
                    block(chk, body, waiting, out);
                }
                StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                    expr(chk, e, waiting, out)
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }
    let out: Out = Default::default();
    block(chk, b, false, &out);
    out.into_inner()
}

/// Whether a block inside `e` assigns `name` (see `assigns`).
fn assigns_in(e: &Expr, name: &str) -> bool {
    let found = std::cell::Cell::new(false);
    each_child(
        e,
        &mut |x| found.set(found.get() || assigns_in(x, name)),
        &mut |b| found.set(found.get() || assigns(b, name)),
    );
    found.get()
}

/// Does the block assign to variable `name` (`name = v`) anywhere?
fn assigns(b: &Block, name: &str) -> bool {
    let expr = assigns_in;
    b.iter().any(|s| match &s.kind {
        StmtKind::Assign { target, value } => {
            matches!(&target.kind, ExprKind::Var(n) if n == name)
                || expr(target, name)
                || expr(value, name)
        }
        StmtKind::Let { value, .. } => expr(value, name),
        StmtKind::While { cond, body } => expr(cond, name) || assigns(body, name),
        StmtKind::For { iter, body, .. } => {
            (match iter {
                ForIter::Range(a, z) => expr(a, name) || expr(z, name),
                ForIter::List(x) => expr(x, name),
            }) || assigns(body, name)
        }
        StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => expr(e, name),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    })
}

/// Are `a` and `b` the same side-effect-free place expression?
fn same_pure(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Var(x), ExprKind::Var(y)) => x == y,
        (ExprKind::Int(x), ExprKind::Int(y)) => x == y,
        (
            ExprKind::Field {
                base: b1, name: n1, ..
            },
            ExprKind::Field {
                base: b2, name: n2, ..
            },
        ) => n1 == n2 && same_pure(b1, b2),
        (
            ExprKind::Index {
                base: b1,
                index: i1,
            },
            ExprKind::Index {
                base: b2,
                index: i2,
            },
        ) => same_pure(b1, b2) && same_pure(i1, i2),
        (ExprKind::Binary(o1, l1, r1), ExprKind::Binary(o2, l2, r2)) => {
            o1 == o2 && same_pure(l1, l2) && same_pure(r1, r2)
        }
        (ExprKind::Unary(o1, x1), ExprKind::Unary(o2, x2)) => o1 == o2 && same_pure(x1, x2),
        _ => false,
    }
}

enum Leaf {
    Var(String),
    Int(i64),
}

/// The `l * r` products in `e` whose operands are both variables or constants.
fn collect_products(e: &Expr, out: &std::cell::RefCell<Vec<(Leaf, Leaf)>>) {
    if let ExprKind::Binary(BinOp::Mul, l, r) = &e.kind {
        let leaf = |x: &Expr| match &x.kind {
            ExprKind::Var(n) => Some(Leaf::Var(n.clone())),
            ExprKind::Int(v) => Some(Leaf::Int(*v)),
            _ => None,
        };
        if let (Some(a), Some(b)) = (leaf(l), leaf(r)) {
            out.borrow_mut().push((a, b));
        }
    }
    each_child(e, &mut |x| collect_products(x, out), &mut |b| {
        for_each_expr(b, &mut |x| collect_products(x, out))
    });
}

/// Calls `f` on each top-level expression of the block's statements
/// (`f` is expected to recurse itself), including those of nested blocks.
/// The names a match arm's body reads, calls or changes: a case's value it
/// never names isn't taken out.
fn names_used(b: &Block) -> HashSet<String> {
    fn expr(e: &Expr, names: &std::cell::RefCell<HashSet<String>>) {
        if let ExprKind::Var(n) | ExprKind::Call { name: n, .. } = &e.kind {
            names.borrow_mut().insert(n.clone());
        }
        each_child(e, &mut |x| expr(x, names), &mut |b| {
            for_each_expr(b, &mut |x| expr(x, names))
        });
    }
    let names = Default::default();
    for_each_expr(b, &mut |e| expr(e, &names));
    names.into_inner()
}

pub(crate) fn for_each_expr(b: &Block, f: &mut dyn FnMut(&Expr)) {
    for s in b {
        match &s.kind {
            StmtKind::Let { value, .. } => f(value),
            StmtKind::Assign { target, value } => {
                f(target);
                f(value);
            }
            StmtKind::While { cond, body } => {
                f(cond);
                for_each_expr(body, f);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range(a, z) => {
                        f(a);
                        f(z);
                    }
                    ForIter::List(x) => f(x),
                }
                for_each_expr(body, f);
            }
            StmtKind::Spawn(e) | StmtKind::Expr(e) | StmtKind::Return(Some(e)) => f(e),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

/// List variables a loop body pushes to exactly once per pass, each with a
/// push that is one of the body's own statements (not inside an `if`), and
/// not declared inside the body. The loop reserves room for all their items
/// first (`bx_list_reserve`): one allocation of the right size instead of a
/// buffer that doubles and moves, which also sits better in the CPU caches.
/// Each with its item kind (`list_kind`), which an empty list learns there.
pub(crate) fn pushed_once(chk: &Checked, body: &Block) -> Vec<(String, u8)> {
    let push_on = |e: &Expr| match &e.kind {
        ExprKind::Method { recv, .. } if matches!(chk.callees[e.id], Some(Callee::Push)) => {
            match (&recv.kind, &chk.types[recv.id]) {
                (ExprKind::Var(n), Type::List(item)) => Some((n.clone(), list_kind(item))),
                _ => None,
            }
        }
        _ => None,
    };
    fn count(e: &Expr, chk: &Checked, name: &str, n: &std::cell::Cell<usize>) {
        if let ExprKind::Method { recv, .. } = &e.kind {
            if matches!(chk.callees[e.id], Some(Callee::Push))
                && matches!(&recv.kind, ExprKind::Var(v) if v == name)
            {
                n.set(n.get() + 1);
            }
        }
        each_child(e, &mut |x| count(x, chk, name, n), &mut |b| {
            for_each_expr(b, &mut |x| count(x, chk, name, n))
        });
    }
    let mut out: Vec<(String, u8)> = Vec::new();
    for s in body {
        let StmtKind::Expr(e) = &s.kind else { continue };
        let Some((name, kind)) = push_on(e) else {
            continue;
        };
        if out.iter().any(|(n, _)| *n == name) || declares(body, &name) {
            continue;
        }
        let n = std::cell::Cell::new(0);
        for_each_expr(body, &mut |e| count(e, chk, &name, &n));
        if n.get() == 1 {
            out.push((name, kind));
        }
    }
    out
}

/// Does the block declare a variable called `name` anywhere?
fn declares(b: &Block, name: &str) -> bool {
    fn expr(e: &Expr, name: &str) -> bool {
        let found = std::cell::Cell::new(false);
        if let ExprKind::Match { arms, .. } = &e.kind {
            if arms.iter().any(|a| a.pat.binds().iter().any(|n| n == name)) {
                return true;
            }
        }
        each_child(
            e,
            &mut |x| found.set(found.get() || expr(x, name)),
            &mut |b| found.set(found.get() || declares(b, name)),
        );
        found.get()
    }
    let mut hit = false;
    for s in b {
        match &s.kind {
            StmtKind::Let { name: n, .. } if n == name => return true,
            StmtKind::For { var, .. } if var == name => return true,
            _ => {}
        }
    }
    for_each_expr(b, &mut |e| hit |= expr(e, name));
    hit || b.iter().any(|s| match &s.kind {
        StmtKind::While { body, .. } | StmtKind::For { body, .. } => declares(body, name),
        _ => false,
    })
}

/// The expressions of every `return` in the block.
fn returned(b: &Block, out: &mut HashSet<usize>) {
    fn expr(e: &Expr, out: &mut HashSet<usize>) {
        let out = std::cell::RefCell::new(out);
        each_child(e, &mut |x| expr(x, &mut out.borrow_mut()), &mut |b| {
            returned(b, &mut out.borrow_mut())
        });
    }
    for s in b {
        match &s.kind {
            StmtKind::Return(Some(e)) => {
                out.insert(e.id);
                expr(e, out);
            }
            StmtKind::Let { value, .. } => expr(value, out),
            StmtKind::Assign { value, .. } => expr(value, out),
            StmtKind::Expr(e) | StmtKind::Spawn(e) => expr(e, out),
            StmtKind::While { cond, body } => {
                expr(cond, out);
                returned(body, out);
            }
            StmtKind::For { iter, body, .. } => {
                if let ForIter::List(l) = iter {
                    expr(l, out);
                }
                returned(body, out);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

/// Does the block push onto variable `name` anywhere?
fn pushes(chk: &Checked, b: &Block, name: &str) -> bool {
    let mut names = Vec::new();
    written_roots(chk, b, &mut names);
    names.iter().any(|(n, f)| n == name && f & 2 != 0)
}

/// How `dd`/`dump` show a value they can't look into.
fn dump_opaque_name(t: &Type) -> &'static str {
    match t {
        Type::Chan(_) => "<channel>",
        Type::Proc => "<process>",
        Type::Func(..) => "<function>",
        _ => "<value>",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// The words after `before` in the source, up to `after`.
    fn words(before: &str, after: char) -> BTreeSet<&'static str> {
        let code = include_str!("codegen.rs");
        let code = &code[..code.find("#[cfg(test)]").unwrap()];
        code.split(before)
            .skip(1)
            .filter_map(|rest| rest.split(after).next())
            .filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
            .collect()
    }

    /// A big program had enum case 36 and jump 36, both `Lcase36`.
    #[test]
    fn places_and_data_never_share_a_name() {
        let places = words("label(\"", '"');
        let data = words("L", '{');
        assert!(places.contains("mend") && data.contains("case"), "{data:?}");
        let both: Vec<_> = places.intersection(&data).collect();
        assert!(both.is_empty(), "used for a place and for data: {both:?}");
    }
}

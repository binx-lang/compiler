//! x86-64 (Intel and AMD processors) on Linux.
//!
//! The code generator writes ARM64 assembly in macOS's Mach-O form. For Linux
//! on ARM, `target::elf_asm` only renames a few things; for x86-64 this module
//! translates every instruction. One code generator for every processor keeps
//! the two from drifting apart, and the ARM code it writes is simple and
//! regular (every value goes through x0; temporaries are 16-byte stack slots;
//! variables live in a fixed set of registers), which makes the translation
//! mechanical.
//!
//! **Registers.** ARM has 31, x86-64 16. The busy ones get real registers,
//! chosen so that the first six ARM argument registers are exactly the x86
//! C argument registers (calls into the C runtime and into LLVM-compiled
//! compute functions need no shuffling):
//!
//! | ARM | x86 | | ARM | x86 |
//! |---|---|---|---|---|
//! | x0..x3 | rdi, rsi, rdx, rcx | | x19..x21 | rbx, r12, r13 |
//! | x4, x5 | r8, r9 | | x27 (sp during C calls) | r14 |
//! | x16 | r10 | | x28 (the worker) | r15 |
//! | sp | rsp | | x29 (frame pointer) | rbp |
//!
//! rax and r11 are this translator's scratch registers. The rarely used ones
//! (x6, x7, x9..x15, x17, x22..x26 and x30, the return address) live in a
//! small area of the worker (`BxWorker.xregs`, at `[r15 + 312]`), which the
//! process switch saves and restores like registers (runtime/switch_x86_64.s).
//!
//! **Frames.** A BinX function pops its return address on entry (into x30's
//! slot) and pushes it back to return, so frames are laid out exactly as on
//! ARM: `[rbp]` = the caller's frame, `[rbp + 8]` = the return address, the
//! variables above. The runtime's stack moving (bx_morestack_c) and crash
//! cleanup (bx_crash) walk these frames and work unchanged.
//!
//! **Flags.** ARM instructions only set the condition flags when they say so
//! (`adds`, `cmp`); many x86 ones always do. Where a translation would
//! destroy flags that a later branch still needs, it is wrapped in
//! `pushfq`/`popfq` (rare: the code generator branches right after it
//! compares).

use std::collections::HashSet;
use std::fmt::Write;

/// `BxWorker.xregs`: where the ARM registers without an x86 one live.
const XREGS: i64 = 312;

/// ARM registers kept in memory, in `xregs` order.
const IN_MEMORY: [u8; 16] = [6, 7, 9, 10, 11, 12, 13, 14, 15, 17, 22, 23, 24, 25, 26, 30];

/// The slot of an ARM register kept in memory.
fn slot(n: u8) -> Option<i64> {
    IN_MEMORY
        .iter()
        .position(|&r| r == n)
        .map(|i| XREGS + 8 * i as i64)
}

/// The x86 register of an ARM register that has one: (64-bit, 32-bit, 8-bit name).
fn real(n: u8) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match n {
        0 => ("rdi", "edi", "dil"),
        1 => ("rsi", "esi", "sil"),
        2 => ("rdx", "edx", "dl"),
        3 => ("rcx", "ecx", "cl"),
        4 => ("r8", "r8d", "r8b"),
        5 => ("r9", "r9d", "r9b"),
        16 => ("r10", "r10d", "r10b"),
        19 => ("rbx", "ebx", "bl"),
        20 => ("r12", "r12d", "r12b"),
        21 => ("r13", "r13d", "r13b"),
        27 => ("r14", "r14d", "r14b"),
        28 => ("r15", "r15d", "r15b"),
        29 => ("rbp", "ebp", "bpl"),
        _ => return None,
    })
}

/// Runtime functions written in assembly for BinX's own conventions (result
/// in x0 = rdi, not rax). Every other symbol outside the file is a C function.
const BINX_ASM: [&str; 6] = [
    "bx_park",
    "bx_yield",
    "bx_proc_finish",
    "bx_morestack",
    "bx_compute_call",
    "bx_proc_crash",
];

/// The x30 (return address) slot.
fn x30() -> String {
    format!("qword ptr [r15 + {}]", slot(30).unwrap())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reg {
    X(u8), // x0..x30 (and w0..w30: the same register)
    D(u8), // d0..d31
    Sp,
    Zr,
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Reg(Reg),
    Imm(i64),
    /// `[base, #off]`, `[base, idx, lsl #s]`; `pre` = `[...]!`.
    Mem {
        base: Reg,
        off: i64,
        idx: Option<(Reg, u8)>,
        pre: bool,
    },
    /// `lsl #3`, `asr #63`
    Shift(String, u8),
    /// A label or symbol, already renamed for ELF; `page`: `@PAGE` (1) or `@PAGEOFF` (2).
    Sym(String, u8),
    Cond(String),
}

/// Where a register is on x86.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Loc {
    R(&'static str, &'static str, &'static str),
    M(i64),
    Sp,
    Zero,
    Xmm(u8),
}

fn loc(r: Reg) -> Loc {
    match r {
        Reg::Sp => Loc::Sp,
        Reg::Zr => Loc::Zero,
        Reg::D(n) => Loc::Xmm(n),
        Reg::X(n) => match real(n) {
            Some((q, d, b)) => Loc::R(q, d, b),
            None => Loc::M(slot(n).unwrap_or_else(|| panic!("x86: no place for x{n}"))),
        },
    }
}

/// A 64-bit operand for reading or writing (not for immediates).
fn q(l: Loc) -> String {
    match l {
        Loc::R(q, _, _) => q.to_string(),
        Loc::M(off) => format!("qword ptr [r15 + {off}]"),
        Loc::Sp => "rsp".into(),
        Loc::Zero => "0".into(),
        Loc::Xmm(n) => format!("xmm{n}"),
    }
}

fn is_mem(l: Loc) -> bool {
    matches!(l, Loc::M(_))
}

fn fits32(v: i64) -> bool {
    v >= i32::MIN as i64 && v <= i32::MAX as i64
}

/// Drops the leading `_` of a Mach-O symbol (`_bx_main` is `bx_main` in ELF).
fn elf_name(s: &str) -> String {
    match s.strip_prefix('_') {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => s.to_string(),
    }
}

fn parse_reg(s: &str) -> Option<Reg> {
    match s {
        "sp" => return Some(Reg::Sp),
        "xzr" | "wzr" => return Some(Reg::Zr),
        _ => {}
    }
    let (k, n) = s.split_at(1);
    let n: u8 = n.parse().ok()?;
    match k {
        "x" | "w" if n <= 30 => Some(Reg::X(n)),
        "d" if n <= 31 => Some(Reg::D(n)),
        _ => None,
    }
}

fn parse_imm(s: &str) -> Option<i64> {
    let s = s.strip_prefix('#')?;
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let v = if let Some(h) = s.strip_prefix("0x") {
        u64::from_str_radix(h, 16).ok()? as i64
    } else {
        s.parse::<u64>().ok()? as i64
    };
    Some(if neg { v.wrapping_neg() } else { v })
}

const CONDS: [&str; 14] = [
    "eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le",
];

/// Splits operands at the commas outside brackets.
fn split_ops(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn parse_op(s: &str) -> Op {
    if let Some(inner) = s.strip_prefix('[') {
        let (inner, pre) = match inner.strip_suffix("]!") {
            Some(i) => (i, true),
            None => (
                inner
                    .strip_suffix(']')
                    .unwrap_or_else(|| panic!("x86: bad address `{s}`")),
                false,
            ),
        };
        let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
        let base = parse_reg(parts[0]).unwrap_or_else(|| panic!("x86: bad base in `{s}`"));
        let mut off = 0;
        let mut idx = None;
        if let Some(p) = parts.get(1) {
            if let Some(v) = parse_imm(p) {
                off = v;
            } else if let Some(r) = parse_reg(p) {
                let mut sh = 0;
                if let Some(l) = parts.get(2) {
                    let l = l
                        .strip_prefix("lsl")
                        .unwrap_or_else(|| panic!("x86: bad index in `{s}`"));
                    sh = parse_imm(l.trim()).unwrap() as u8;
                }
                idx = Some((r, sh));
            } else {
                panic!("x86: unsupported address `{s}`");
            }
        }
        return Op::Mem {
            base,
            off,
            idx,
            pre,
        };
    }
    if let Some(v) = parse_imm(s) {
        return Op::Imm(v);
    }
    if let Some(r) = parse_reg(s) {
        return Op::Reg(r);
    }
    for sh in ["lsl", "lsr", "asr"] {
        if let Some(rest) = s.strip_prefix(sh) {
            if let Some(v) = parse_imm(rest.trim()) {
                return Op::Shift(sh.to_string(), v as u8);
            }
        }
    }
    if CONDS.contains(&s) {
        return Op::Cond(s.to_string());
    }
    let (name, page) = if let Some(n) = s.strip_suffix("@PAGEOFF") {
        (n, 2)
    } else if let Some(n) = s.strip_suffix("@PAGE") {
        (n, 1)
    } else {
        (s, 0)
    };
    Op::Sym(elf_name(name), page)
}

#[derive(Debug)]
enum Line {
    Instr(String, Vec<Op>),
    Label(String),
    /// A directive, already rewritten for ELF.
    Other(String),
}

fn sets_flags(m: &str) -> bool {
    matches!(m, "cmp" | "cmn" | "adds" | "subs" | "negs" | "fcmp" | "tst")
}

fn uses_flags(m: &str) -> bool {
    m.starts_with("b.") || matches!(m, "cset" | "csel")
}

/// After a branch away, a call or a return, no flags are needed any more.
fn ends_flags(m: &str) -> bool {
    matches!(m, "b" | "bl" | "blr" | "ret" | "br")
}

/// What last set the flags: decides how ARM conditions map to x86 ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Setter {
    /// `cmp`/`subs`: x86's carry is ARM's inverted (borrow vs no-borrow).
    Sub,
    /// `adds`/`cmn`/`negs`: carry differs, so only the other conditions are used.
    Add,
    /// `fcmp dA, dB` (ucomisd): unordered results need care.
    Float(u8, u8),
}

/// The x86 condition after an integer compare (`cmp a, b` on both).
fn int_cond(c: &str, s: Setter) -> &'static str {
    let carry = matches!(c, "hs" | "lo" | "hi" | "ls");
    assert!(
        !(carry && s == Setter::Add),
        "x86: carry condition `{c}` after an add"
    );
    match c {
        "eq" => "e",
        "ne" => "ne",
        "hs" => "ae",
        "lo" => "b",
        "mi" => "s",
        "pl" => "ns",
        "vs" => "o",
        "vc" => "no",
        "hi" => "a",
        "ls" => "be",
        "ge" => "ge",
        "lt" => "l",
        "gt" => "g",
        "le" => "le",
        _ => panic!("x86: unknown condition `{c}`"),
    }
}

pub fn translate(src: &str) -> String {
    // Parse.
    let mut lines = Vec::new();
    let mut in_text = false;
    let mut entries = HashSet::new();
    let mut defined = HashSet::new();
    for raw in src.lines() {
        let mut t = raw.trim();
        if let Some(i) = find_comment(t) {
            t = t[..i].trim();
        }
        if t.is_empty() {
            continue;
        }
        if let Some(name) = t.strip_suffix(':') {
            if !name.contains(' ') && !name.contains('"') {
                let n = elf_name(name);
                if in_text && name.starts_with('_') {
                    entries.insert(n.clone());
                }
                defined.insert(n.clone());
                lines.push(Line::Label(n));
                continue;
            }
        }
        if t.starts_with('.') {
            let d = match t {
                ".section __TEXT,__text,regular,pure_instructions" => {
                    in_text = true;
                    ".text".to_string()
                }
                ".section __TEXT,__const" => {
                    in_text = false;
                    ".section .rodata".to_string()
                }
                ".section __DATA,__const" => {
                    in_text = false;
                    ".section .data.rel.ro,\"aw\"".to_string()
                }
                ".section __DATA,__data" => {
                    in_text = false;
                    ".data".to_string()
                }
                ".p2align 2" if in_text => ".p2align 4".to_string(),
                _ => crate::target::rename_symbols(t),
            };
            lines.push(Line::Other(d));
            continue;
        }
        let (m, rest) = match t.split_once(char::is_whitespace) {
            Some((m, r)) => (m, r.trim()),
            None => (t, ""),
        };
        let ops = split_ops(rest).iter().map(|o| parse_op(o)).collect();
        lines.push(Line::Instr(m.to_string(), ops));
    }

    // Which instructions must keep the flags (a later branch still reads them).
    let mut keep = vec![false; lines.len()];
    let mut needed = false;
    for i in (0..lines.len()).rev() {
        keep[i] = needed;
        if let Line::Instr(m, _) = &lines[i] {
            if sets_flags(m) || ends_flags(m) {
                needed = false;
            }
            if uses_flags(m) {
                needed = true;
            }
        }
    }

    let mut tx = Tx {
        out: String::with_capacity(src.len() * 2),
        uniq: 0,
        defined,
        setter: Setter::Sub,
        after_c_call: false,
    };
    tx.out.push_str(".intel_syntax noprefix\n");
    let mut i = 0;
    // In the first lines of an interface's function (codegen.rs, `choose`),
    // which jumps to another one: that one takes the return address.
    let mut choosing = false;
    while i < lines.len() {
        if let (true, Line::Instr(m, ops)) = (choosing, &lines[i]) {
            if !chooses(m, ops) {
                choosing = false;
                tx.emit(format!("pop {}", x30()));
            }
        }
        // After a C call the result moves from rax to rdi, once the labels
        // that mark the call's return address are out.
        if tx.after_c_call {
            let cs = matches!(&lines[i], Line::Label(l) if l.starts_with("Lcs"));
            if !cs {
                tx.c_result();
                tx.after_c_call = false;
            }
        }
        match &lines[i] {
            Line::Label(l) => {
                let _ = writeln!(tx.out, "{l}:");
                if entries.contains(l) {
                    choosing = matches!(lines.get(i + 1), Some(Line::Instr(m, o)) if chooses(m, o));
                    if !choosing {
                        tx.emit(format!("pop {}", x30()));
                    }
                }
                i += 1;
            }
            Line::Other(d) => {
                tx.out.push_str(d);
                tx.out.push('\n');
                i += 1;
            }
            Line::Instr(m, ops) => {
                i += match tx.fused(&lines[i..]) {
                    Some(n) => n,
                    None => tx.instr(m, ops, keep[i], &lines[i + 1..]),
                };
            }
        }
    }
    if tx.after_c_call {
        tx.c_result();
    }
    tx.out.push_str(".section .note.GNU-stack,\"\",@progbits\n");
    tx.out
}

/// Is it one of the instructions that `choose` (codegen.rs) starts an
/// interface's function with? Nothing else uses x16 and x17 there.
fn chooses(m: &str, ops: &[Op]) -> bool {
    match m {
        "b" | "b.ne" => true,
        "ldr" | "cmp" => ops[0] == Op::Reg(Reg::X(16)),
        "adrp" | "add" => ops[0] == Op::Reg(Reg::X(17)),
        _ => false,
    }
}

/// Where a `//` comment starts, outside strings.
fn find_comment(t: &str) -> Option<usize> {
    let b = t.as_bytes();
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'/' if !in_str && b.get(i + 1) == Some(&b'/') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

struct Tx {
    out: String,
    uniq: usize,
    defined: HashSet<String>,
    setter: Setter,
    after_c_call: bool,
}

fn reg(op: &Op) -> Reg {
    match op {
        Op::Reg(r) => *r,
        _ => panic!("x86: expected a register, got {op:?}"),
    }
}

fn imm(op: &Op) -> i64 {
    match op {
        Op::Imm(v) => *v,
        _ => panic!("x86: expected an immediate, got {op:?}"),
    }
}

impl Tx {
    fn emit(&mut self, s: impl AsRef<str>) {
        self.out.push_str("    ");
        self.out.push_str(s.as_ref());
        self.out.push('\n');
    }

    /// A C function's result into x0 (and x1: a two-word struct, such as
    /// bx_chan_recv's, comes back in rax and rdx, on ARM in x0 and x1).
    fn c_result(&mut self) {
        self.emit("mov rdi, rax");
        self.emit("mov rsi, rdx");
    }

    fn label(&mut self, what: &str) -> String {
        self.uniq += 1;
        format!(".Lx{what}{}", self.uniq)
    }

    /// The value of `op` in a register: its own, or `scratch` (loaded).
    fn in_reg(&mut self, op: &Op, scratch: &str) -> String {
        match op {
            Op::Reg(r) => match loc(*r) {
                Loc::R(q, _, _) => q.to_string(),
                Loc::Sp => "rsp".into(),
                Loc::Zero => {
                    self.emit(format!("mov {scratch}, 0"));
                    scratch.into()
                }
                Loc::M(off) => {
                    self.emit(format!("mov {scratch}, qword ptr [r15 + {off}]"));
                    scratch.into()
                }
                Loc::Xmm(_) => panic!("x86: float register as an integer"),
            },
            Op::Imm(v) => {
                self.emit(format!("mov {scratch}, {v}"));
                scratch.into()
            }
            _ => panic!("x86: expected a register, got {op:?}"),
        }
    }

    /// A source operand: a register, memory, or a 32-bit immediate.
    fn src(&mut self, op: &Op, scratch: &str) -> String {
        match op {
            Op::Imm(v) if fits32(*v) => v.to_string(),
            Op::Reg(r) if loc(*r) == Loc::Zero => "0".into(),
            Op::Reg(r) if is_mem(loc(*r)) => q(loc(*r)),
            _ => self.in_reg(op, scratch),
        }
    }

    /// Writes register `v` (or an immediate) into ARM register `d`.
    fn set(&mut self, d: Reg, v: &str) {
        let dst = q(loc(d));
        match loc(d) {
            Loc::Zero => {}
            Loc::M(_) if v.parse::<i64>().is_ok_and(|n| !fits32(n)) => {
                self.emit(format!("mov rax, {v}"));
                self.emit(format!("mov {dst}, rax"));
            }
            _ if dst == v => {}
            _ => self.emit(format!("mov {dst}, {v}")),
        }
    }

    /// The x86 form of an address. Uses r11 (and briefly rax) when the base
    /// or index lives in memory; pre/post-index updates are done by the caller.
    fn addr(&mut self, base: Reg, off: i64, idx: Option<(Reg, u8)>) -> String {
        let b = match loc(base) {
            Loc::R(q, _, _) => q.to_string(),
            Loc::Sp => "rsp".into(),
            Loc::M(o) => {
                self.emit(format!("mov r11, qword ptr [r15 + {o}]"));
                "r11".into()
            }
            l => panic!("x86: bad base {l:?}"),
        };
        let mut s = format!("[{b}");
        if let Some((r, sh)) = idx {
            let scale = 1u8 << sh;
            assert!(scale <= 8, "x86: index shift {sh}");
            let ix = match loc(r) {
                Loc::R(q, _, _) => q.to_string(),
                Loc::M(o) if b != "r11" => {
                    self.emit(format!("mov r11, qword ptr [r15 + {o}]"));
                    "r11".into()
                }
                Loc::M(o) => {
                    self.emit(format!("mov rax, qword ptr [r15 + {o}]"));
                    self.emit(format!("lea r11, [r11 + rax*{scale}]"));
                    s = "[r11".into();
                    if off != 0 {
                        let _ = write!(s, " + {off}");
                    }
                    s.push(']');
                    return s;
                }
                l => panic!("x86: bad index {l:?}"),
            };
            let _ = write!(s, " + {ix}*{scale}");
        }
        if off > 0 {
            let _ = write!(s, " + {off}");
        } else if off < 0 {
            let _ = write!(s, " - {}", -off);
        }
        s.push(']');
        s
    }

    /// Memory operand `op` (with pre-index done), for `ldr`/`str`/`ldp`/`stp`.
    /// Returns the address and the post-index to apply afterwards.
    fn mem(&mut self, op: &Op, post: Option<&Op>) -> (String, i64, Reg) {
        let Op::Mem {
            base,
            off,
            idx,
            pre,
        } = op
        else {
            panic!("x86: expected an address, got {op:?}")
        };
        let mut off = *off;
        if *pre {
            assert!(idx.is_none());
            self.bump(*base, off);
            off = 0;
        }
        let post = post.map(imm).unwrap_or(0);
        (self.addr(*base, off, *idx), post, *base)
    }

    /// base += by, without touching the flags.
    fn bump(&mut self, base: Reg, by: i64) {
        if by == 0 {
            return;
        }
        match loc(base) {
            Loc::Sp => self.emit(format!(
                "lea rsp, [rsp {} {}]",
                if by < 0 { '-' } else { '+' },
                by.abs()
            )),
            Loc::R(q, _, _) => self.emit(format!(
                "lea {q}, [{q} {} {}]",
                if by < 0 { '-' } else { '+' },
                by.abs()
            )),
            l => panic!("x86: write-back to {l:?}"),
        }
    }

    /// Runs `body` (which may change the flags) so that the flags survive.
    fn keeping(&mut self, keep: bool, body: impl FnOnce(&mut Tx)) {
        if keep {
            self.emit("pushfq");
        }
        body(self);
        if keep {
            self.emit("popfq");
        }
    }

    /// Sequences translated as a whole, for speed (each is how the code
    /// generator writes a stack check or an overflow-checked multiply).
    fn fused(&mut self, l: &[Line]) -> Option<usize> {
        let ins = |k: usize| match l.get(k) {
            Some(Line::Instr(m, ops)) => Some((m.as_str(), ops.as_slice())),
            _ => None,
        };
        let r = |n| Op::Reg(Reg::X(n));
        let (m0, o0) = ins(0)?;
        // Stack checks: `ldr x9, [x28]` then a compare with sp.
        if m0 == "ldr"
            && o0
                == [
                    r(9),
                    Op::Mem {
                        base: Reg::X(28),
                        off: 0,
                        idx: None,
                        pre: false,
                    },
                ]
        {
            // Loop back edge: is the turn over?
            if let (Some(("cmp", [Op::Reg(Reg::Sp), x9])), Some(("b.lo", [Op::Sym(t, 0)]))) =
                (ins(1), ins(2))
            {
                if *x9 == r(9) {
                    self.emit("cmp rsp, qword ptr [r15]");
                    self.emit(format!("jb {t}"));
                    self.setter = Setter::Sub;
                    return Some(3);
                }
            }
            // Function entry: room for `need` more bytes?
            let (need, k) = match (ins(1), ins(2), ins(3)) {
                (Some(("sub", [a, Op::Reg(Reg::Sp), Op::Imm(n)])), _, _) if *a == r(10) => (*n, 2),
                (
                    Some(("mov", [a, Op::Imm(lo)])),
                    Some(("movk", [b, Op::Imm(hi), Op::Shift(_, 16)])),
                    Some(("sub", [c, Op::Reg(Reg::Sp), d])),
                ) if *a == r(10) && *b == r(10) && *c == r(10) && *d == r(10) => (lo | hi << 16, 4),
                _ => return None,
            };
            if let (Some(("cmp", [a, b])), Some(("b.lo", [Op::Sym(t, 0)]))) = (ins(k), ins(k + 1)) {
                if *a == r(10) && *b == r(9) {
                    self.emit(format!("lea rax, [rsp - {need}]"));
                    self.emit("cmp rax, qword ptr [r15]");
                    self.emit(format!("jb {t}"));
                    self.setter = Setter::Sub;
                    return Some(k + 2);
                }
            }
            return None;
        }
        // Checked multiply: mul p, a, b / smulh h, a, b / cmp h, p, asr #63 / b.ne trap.
        if m0 == "mul" {
            if let (
                Some(("smulh", [_, a2, b2])),
                Some(("cmp", [h2, p2, Op::Shift(s, 63)])),
                Some(("b.ne", [Op::Sym(t, 0)])),
            ) = (ins(1), ins(2), ins(3))
            {
                let (p, a, b) = (&o0[0], &o0[1], &o0[2]);
                let Some(("smulh", [h, ..])) = ins(1) else {
                    unreachable!()
                };
                if a2 == a && b2 == b && h2 == h && p2 == p && s == "asr" {
                    let ra = self.src(a, "rax");
                    if ra != "rax" {
                        self.emit(format!("mov rax, {ra}"));
                    }
                    let rb = self.src(b, "r11");
                    self.emit(format!("imul rax, {rb}"));
                    self.set(reg(p), "rax");
                    self.emit(format!("jo {t}"));
                    return Some(4);
                }
            }
        }
        // Return: `ldp x29, x30, [sp], #n` then `ret`.
        if m0 == "ldp" {
            if let (
                [x29, x30, Op::Mem {
                    base: Reg::Sp,
                    off: 0,
                    idx: None,
                    pre: false,
                }, Op::Imm(n)],
                Some(("ret", [])),
            ) = (o0, ins(1))
            {
                if *x29 == r(29) && *x30 == r(30) {
                    self.emit("mov rbp, qword ptr [rsp]");
                    self.emit("mov rax, qword ptr [rsp + 8]");
                    self.emit(format!("lea rsp, [rsp + {n}]"));
                    self.emit("push rax");
                    self.emit("ret");
                    return Some(2);
                }
            }
        }
        None
    }

    /// Translates one instruction; returns how many lines it used (a `mov`
    /// takes the `movk`s after it).
    fn instr(&mut self, m: &str, o: &[Op], keep: bool, rest: &[Line]) -> usize {
        let mut used = 1;
        match m {
            "mov" | "movz" => {
                let d = reg(&o[0]);
                if let Op::Imm(mut v) = o[1] {
                    if let Some(Op::Shift(_, s)) = o.get(2) {
                        v <<= s;
                    }
                    // Fold the `movk`s that follow into one constant.
                    let mut k = 0;
                    while let Some(Line::Instr(m2, o2)) = rest.get(k) {
                        if m2 != "movk" || reg(&o2[0]) != d {
                            break;
                        }
                        let s = match o2.get(2) {
                            Some(Op::Shift(_, s)) => *s,
                            _ => 0,
                        };
                        v = (v & !(0xffff << s)) | (imm(&o2[1]) << s);
                        k += 1;
                    }
                    used = 1 + k;
                    self.set(d, &v.to_string());
                } else {
                    let s = reg(&o[1]);
                    match (loc(d), loc(s)) {
                        (Loc::M(_), Loc::M(_)) => {
                            self.emit(format!("mov rax, {}", q(loc(s))));
                            self.set(d, "rax");
                        }
                        (_, Loc::Zero) => self.set(d, "0"),
                        _ => self.set(d, &q(loc(s))),
                    }
                }
            }
            "movk" => {
                // Not after a mov (those are folded): insert 16 bits.
                let d = reg(&o[0]);
                let s = match o.get(2) {
                    Some(Op::Shift(_, s)) => *s,
                    _ => 0,
                };
                let v = imm(&o[1]);
                self.keeping(keep, |t| {
                    let r = t.in_reg(&o[0], "rax");
                    if r != "rax" {
                        t.emit(format!("mov rax, {r}"));
                    }
                    t.emit(format!("mov r11, {}", !(0xffffi64 << s)));
                    t.emit("and rax, r11");
                    t.emit(format!("mov r11, {}", v << s));
                    t.emit("or rax, r11");
                    t.set(d, "rax");
                });
            }
            "adrp" => {
                let d = reg(&o[0]);
                let Op::Sym(s, 1) = &o[1] else {
                    panic!("x86: adrp {o:?}")
                };
                match loc(d) {
                    Loc::R(q, _, _) => self.emit(format!("lea {q}, [rip + {s}]")),
                    _ => {
                        self.emit(format!("lea rax, [rip + {s}]"));
                        self.set(d, "rax");
                    }
                }
            }
            "add" | "sub" => self.add_sub(m, o, keep),
            "adds" | "subs" => {
                let (d, a) = (reg(&o[0]), &o[1]);
                assert!(o.len() == 3, "x86: {m} with a shift");
                let op = if m == "adds" { "add" } else { "sub" };
                let d_l = loc(d);
                if Op::Reg(d) == *a && !is_mem(d_l) {
                    let b = self.src(&o[2], "r11");
                    self.emit(format!("{op} {}, {b}", q(d_l)));
                } else if m == "adds" && Op::Reg(d) == o[2] && !is_mem(d_l) {
                    let b = self.src(a, "r11");
                    self.emit(format!("add {}, {b}", q(d_l)));
                } else {
                    let ra = self.src(a, "rax");
                    if ra != "rax" {
                        self.emit(format!("mov rax, {ra}"));
                    }
                    let b = self.src(&o[2], "r11");
                    self.emit(format!("{op} rax, {b}"));
                    self.set(d, "rax");
                }
                self.setter = if m == "adds" {
                    Setter::Add
                } else {
                    Setter::Sub
                };
            }
            "cmp" | "cmn" => {
                let a = &o[0];
                let mut b = o[1].clone();
                if m == "cmn" {
                    b = Op::Imm(-imm(&b));
                }
                let ra = self.src(a, "rax");
                let rb = if let Some(Op::Shift(s, n)) = o.get(2) {
                    let r = self.in_reg(&b, "r11");
                    if r != "r11" {
                        self.emit(format!("mov r11, {r}"));
                    }
                    let x = match s.as_str() {
                        "asr" => "sar",
                        "lsr" => "shr",
                        _ => "shl",
                    };
                    self.emit(format!("{x} r11, {n}"));
                    "r11".to_string()
                } else {
                    self.src(&b, "r11")
                };
                if ra.starts_with("qword") && rb.starts_with("qword") {
                    self.emit(format!("mov rax, {ra}"));
                    self.emit(format!("cmp rax, {rb}"));
                } else if ra.parse::<i64>().is_ok() {
                    self.emit(format!("mov rax, {ra}"));
                    self.emit(format!("cmp rax, {rb}"));
                } else {
                    self.emit(format!("cmp {ra}, {rb}"));
                }
                self.setter = if m == "cmn" { Setter::Add } else { Setter::Sub };
            }
            "negs" | "neg" => {
                let d = reg(&o[0]);
                let body = |t: &mut Tx| {
                    if Op::Reg(d) == o[1] && !is_mem(loc(d)) {
                        t.emit(format!("neg {}", q(loc(d))));
                    } else {
                        let r = t.src(&o[1], "rax");
                        if r != "rax" {
                            t.emit(format!("mov rax, {r}"));
                        }
                        t.emit("neg rax");
                        t.set(d, "rax");
                    }
                };
                if m == "negs" {
                    body(self);
                    self.setter = Setter::Add;
                } else {
                    self.keeping(keep, body);
                }
            }
            "mul" => {
                let d = reg(&o[0]);
                self.keeping(keep, |t| {
                    let dl = loc(d);
                    if !is_mem(dl) && Op::Reg(d) == o[1] {
                        let b = t.src(&o[2], "r11");
                        t.emit(format!("imul {}, {b}", q(dl)));
                    } else if !is_mem(dl) && Op::Reg(d) == o[2] {
                        let a = t.src(&o[1], "r11");
                        t.emit(format!("imul {}, {a}", q(dl)));
                    } else {
                        let a = t.src(&o[1], "rax");
                        if a != "rax" {
                            t.emit(format!("mov rax, {a}"));
                        }
                        let b = t.src(&o[2], "r11");
                        t.emit(format!("imul rax, {b}"));
                        t.set(d, "rax");
                    }
                });
            }
            "smulh" => {
                let d = reg(&o[0]);
                self.keeping(keep, |t| {
                    t.emit("mov r11, rdx");
                    let a = t.src(&o[1], "rax");
                    if a != "rax" {
                        t.emit(format!("mov rax, {a}"));
                    }
                    let b = match &o[2] {
                        Op::Reg(r) if loc(*r) == Loc::Zero => {
                            t.emit("xor edx, edx");
                            "rdx".to_string()
                        }
                        op => t.src(op, "rdx"),
                    };
                    t.emit(format!("imul {b}"));
                    if d == Reg::X(2) {
                        // the result is in rdx already
                    } else {
                        t.emit("mov rax, rdx");
                        t.emit("mov rdx, r11");
                        t.set(d, "rax");
                    }
                });
            }
            "sdiv" => {
                let d = reg(&o[0]);
                self.keeping(keep, |t| {
                    // idiv divides rdx:rax and traps on MIN / -1, which ARM
                    // gives as MIN: that case is a negation.
                    t.emit("mov r11, rdx");
                    let a = t.src(&o[1], "rax");
                    if a != "rax" {
                        t.emit(format!("mov rax, {a}"));
                    }
                    let b = match &o[2] {
                        Op::Reg(Reg::X(2)) => "r11".to_string(),
                        op => t.src(op, "rdx"),
                    };
                    assert!(b != "rdx", "x86: sdiv by a constant");
                    let neg = t.label("neg");
                    let done = t.label("div");
                    t.emit(format!("cmp {b}, -1"));
                    t.emit(format!("je {neg}"));
                    t.emit("cqo");
                    t.emit(format!("idiv {b}"));
                    t.emit(format!("jmp {done}"));
                    let _ = writeln!(t.out, "{neg}:");
                    t.emit("neg rax");
                    let _ = writeln!(t.out, "{done}:");
                    t.emit("mov rdx, r11");
                    t.set(d, "rax");
                });
            }
            "msub" => {
                // d = c - a * b
                let d = reg(&o[0]);
                self.keeping(keep, |t| {
                    let a = t.src(&o[1], "rax");
                    if a != "rax" {
                        t.emit(format!("mov rax, {a}"));
                    }
                    let b = t.src(&o[2], "r11");
                    t.emit(format!("imul rax, {b}"));
                    let c = t.src(&o[3], "r11");
                    if c != "r11" {
                        t.emit(format!("mov r11, {c}"));
                    }
                    t.emit("sub r11, rax");
                    t.set(d, "r11");
                });
            }
            "eor" | "and" | "orr" => {
                let d = reg(&o[0]);
                let op = match m {
                    "eor" => "xor",
                    "and" => "and",
                    _ => "or",
                };
                self.keeping(keep, |t| {
                    let a = t.src(&o[1], "rax");
                    if a != "rax" {
                        t.emit(format!("mov rax, {a}"));
                    }
                    let b = match &o[2] {
                        Op::Imm(v) if fits32(*v) => v.to_string(),
                        op => t.in_reg(op, "r11"),
                    };
                    t.emit(format!("{op} rax, {b}"));
                    t.set(d, "rax");
                });
            }
            "lsl" | "asr" | "lsr" => {
                // ARM uses the count modulo 64, as x86 does; x86 takes a
                // register count only in cl (rcx, which is x3).
                let d = reg(&o[0]);
                let x = match m {
                    "lsl" => "shl",
                    "asr" => "sar",
                    _ => "shr",
                };
                self.keeping(keep, |t| {
                    let a = t.src(&o[1], "rax");
                    if a != "rax" {
                        t.emit(format!("mov rax, {a}"));
                    }
                    match &o[2] {
                        Op::Imm(k) => t.emit(format!("{x} rax, {}", k & 63)),
                        Op::Reg(Reg::X(3)) => t.emit(format!("{x} rax, cl")),
                        n => {
                            t.emit("mov r11, rcx");
                            let c = t.src(n, "rcx");
                            if c != "rcx" {
                                t.emit(format!("mov rcx, {c}"));
                            }
                            t.emit(format!("{x} rax, cl"));
                            t.emit("mov rcx, r11");
                        }
                    }
                    t.set(d, "rax");
                });
            }
            "mvn" => {
                let d = reg(&o[0]);
                let a = self.src(&o[1], "rax");
                if a != "rax" {
                    self.emit(format!("mov rax, {a}"));
                }
                self.emit("not rax");
                self.set(d, "rax");
            }
            "bfi" => {
                // bfi d, s, #lsb, #width: copy s's low bits into d at lsb.
                let d = reg(&o[0]);
                let (lsb, w) = (imm(&o[2]), imm(&o[3]));
                let mask: i64 = if w >= 64 { -1 } else { (1i64 << w) - 1 };
                self.keeping(keep, |t| {
                    let s = t.src(&o[1], "rax");
                    if s != "rax" {
                        t.emit(format!("mov rax, {s}"));
                    }
                    t.emit(format!("mov r11, {mask}"));
                    t.emit("and rax, r11");
                    if lsb > 0 {
                        t.emit(format!("shl rax, {lsb}"));
                    }
                    t.emit(format!("mov r11, {}", !(mask << lsb)));
                    let dq = q(loc(d));
                    t.emit(format!("and {dq}, r11"));
                    t.emit(format!("or {dq}, rax"));
                });
            }
            "cset" => {
                let d = reg(&o[0]);
                let Op::Cond(c) = &o[1] else {
                    panic!("x86: cset {o:?}")
                };
                match self.setter {
                    Setter::Float(a, b) => match c.as_str() {
                        "eq" => {
                            self.emit("sete al");
                            self.emit("setnp r11b");
                            self.emit("and al, r11b");
                        }
                        "ne" => {
                            self.emit("setne al");
                            self.emit("setp r11b");
                            self.emit("or al, r11b");
                        }
                        "gt" => self.emit("seta al"),
                        "ge" => self.emit("setae al"),
                        "lt" => self.emit("setb al"),
                        "le" => self.emit("setbe al"),
                        "mi" | "lo" => {
                            self.emit(format!("ucomisd xmm{b}, xmm{a}"));
                            self.emit("seta al");
                        }
                        "ls" => {
                            self.emit(format!("ucomisd xmm{b}, xmm{a}"));
                            self.emit("setae al");
                        }
                        "vs" => self.emit("setp al"),
                        "vc" => self.emit("setnp al"),
                        _ => panic!("x86: cset {c} after fcmp"),
                    },
                    s => {
                        let cc = int_cond(c, s);
                        self.emit(format!("set{cc} al"));
                    }
                }
                match loc(d) {
                    Loc::R(_, d32, _) => self.emit(format!("movzx {d32}, al")),
                    _ => {
                        self.emit("movzx eax, al");
                        self.set(d, "rax");
                    }
                }
            }
            "csel" => {
                // d = cond ? a : b, after an integer compare.
                let d = reg(&o[0]);
                let Op::Cond(c) = &o[3] else {
                    panic!("x86: csel {o:?}")
                };
                if matches!(self.setter, Setter::Float(..)) {
                    panic!("x86: csel after fcmp");
                }
                let inverse = match c.as_str() {
                    "eq" => "ne",
                    "ne" => "eq",
                    "hs" => "lo",
                    "lo" => "hs",
                    "mi" => "pl",
                    "pl" => "mi",
                    "vs" => "vc",
                    "vc" => "vs",
                    "hi" => "ls",
                    "ls" => "hi",
                    "ge" => "lt",
                    "lt" => "ge",
                    "gt" => "le",
                    "le" => "gt",
                    _ => panic!("x86: csel {c}"),
                };
                let ncc = int_cond(inverse, self.setter);
                // Loads (`mov`) leave the flags alone.
                let a = self.in_reg(&o[1], "rax");
                let b = self.in_reg(&o[2], "r11");
                if a != "rax" {
                    self.emit(format!("mov rax, {a}"));
                }
                self.emit(format!("cmov{ncc} rax, {b}"));
                self.set(d, "rax");
            }
            "ldr" | "ldrb" => {
                let d = reg(&o[0]);
                let (a, post, base) = self.mem(&o[1], o.get(2));
                let byte = m == "ldrb";
                match loc(d) {
                    Loc::R(q, d32, _) => {
                        if byte {
                            self.emit(format!("movzx {d32}, byte ptr {a}"));
                        } else {
                            self.emit(format!("mov {q}, qword ptr {a}"));
                        }
                    }
                    Loc::M(_) => {
                        if byte {
                            self.emit(format!("movzx eax, byte ptr {a}"));
                        } else {
                            self.emit(format!("mov rax, qword ptr {a}"));
                        }
                        self.set(d, "rax");
                    }
                    Loc::Sp => self.emit(format!("mov rsp, qword ptr {a}")),
                    l => panic!("x86: ldr into {l:?}"),
                }
                self.bump(base, post);
            }
            "str" | "strb" => {
                let s = reg(&o[0]);
                let (a, post, base) = self.mem(&o[1], o.get(2));
                let byte = m == "strb";
                let v = match loc(s) {
                    Loc::R(q, _, b) => {
                        if byte {
                            b.to_string()
                        } else {
                            q.to_string()
                        }
                    }
                    Loc::Zero => "0".to_string(),
                    Loc::Sp => "rsp".to_string(),
                    Loc::M(off) => {
                        self.emit(format!("mov rax, qword ptr [r15 + {off}]"));
                        if byte { "al" } else { "rax" }.to_string()
                    }
                    l => panic!("x86: str from {l:?}"),
                };
                let w = if byte { "byte" } else { "qword" };
                self.emit(format!("mov {w} ptr {a}, {v}"));
                self.bump(base, post);
            }
            "ldp" | "stp" => {
                let (r1, r2) = (reg(&o[0]), reg(&o[1]));
                let Op::Mem {
                    base,
                    off,
                    idx: None,
                    pre,
                } = o[2].clone()
                else {
                    panic!("x86: {m} {o:?}")
                };
                let mut off = off;
                if pre {
                    self.bump(base, off);
                    off = 0;
                }
                let post = o.get(3).map(imm).unwrap_or(0);
                let a1 = Op::Mem {
                    base,
                    off,
                    idx: None,
                    pre: false,
                };
                let a2 = Op::Mem {
                    base,
                    off: off + 8,
                    idx: None,
                    pre: false,
                };
                if m == "ldp" {
                    // Load the one that overwrites the base last.
                    if loc(r1) == loc(base) {
                        self.instr("ldr", &[Op::Reg(r2), a2], false, &[]);
                        self.instr("ldr", &[Op::Reg(r1), a1], false, &[]);
                    } else {
                        self.instr("ldr", &[Op::Reg(r1), a1], false, &[]);
                        self.instr("ldr", &[Op::Reg(r2), a2], false, &[]);
                    }
                } else {
                    self.instr("str", &[Op::Reg(r1), a1], false, &[]);
                    self.instr("str", &[Op::Reg(r2), a2], false, &[]);
                }
                self.bump(base, post);
            }
            "fmov" => {
                let (d, s) = (reg(&o[0]), reg(&o[1]));
                match (loc(d), loc(s)) {
                    (Loc::Xmm(x), l) => self.emit(format!("movq xmm{x}, {}", q(l))),
                    (l, Loc::Xmm(x)) => match l {
                        Loc::R(..) => self.emit(format!("movq {}, xmm{x}", q(l))),
                        _ => {
                            self.emit(format!("movq rax, xmm{x}"));
                            self.set(d, "rax");
                        }
                    },
                    _ => panic!("x86: fmov {o:?}"),
                }
            }
            "fadd" | "fsub" | "fmul" | "fdiv" => {
                let (Loc::Xmm(d), Loc::Xmm(a), Loc::Xmm(b)) =
                    (loc(reg(&o[0])), loc(reg(&o[1])), loc(reg(&o[2])))
                else {
                    panic!("x86: {m} {o:?}")
                };
                let op = &m[1..];
                if d == a {
                    self.emit(format!("{op}sd xmm{d}, xmm{b}"));
                } else {
                    assert!(d != b, "x86: {m} {o:?}");
                    self.emit(format!("movapd xmm{d}, xmm{a}"));
                    self.emit(format!("{op}sd xmm{d}, xmm{b}"));
                }
            }
            "fcmp" => {
                let (Loc::Xmm(a), Loc::Xmm(b)) = (loc(reg(&o[0])), loc(reg(&o[1]))) else {
                    panic!("x86: fcmp {o:?}")
                };
                self.emit(format!("ucomisd xmm{a}, xmm{b}"));
                self.setter = Setter::Float(a, b);
            }
            "b" => {
                let Op::Sym(t, 0) = &o[0] else {
                    panic!("x86: b {o:?}")
                };
                self.emit(format!("jmp {t}"));
            }
            "cbz" | "cbnz" | "tbz" | "tbnz" => {
                let r = reg(&o[0]);
                let Some(Op::Sym(target, 0)) = o.last() else {
                    panic!("x86: {m} {o:?}")
                };
                let target = target.clone();
                let nz = m.ends_with("nz");
                let (test, jcc) = if m.starts_with("cb") {
                    let t = match loc(r) {
                        Loc::M(off) => format!("cmp qword ptr [r15 + {off}], 0"),
                        l => format!("test {0}, {0}", q(l)),
                    };
                    (t, if nz { "jne" } else { "je" })
                } else {
                    let bit = imm(&o[1]);
                    match loc(r) {
                        Loc::R(_, _, b8) if bit < 8 => (
                            format!("test {b8}, {}", 1 << bit),
                            if nz { "jne" } else { "je" },
                        ),
                        Loc::M(off) if bit < 8 => (
                            format!("test byte ptr [r15 + {off}], {}", 1 << bit),
                            if nz { "jne" } else { "je" },
                        ),
                        // bt copies the bit into the carry flag.
                        l => (format!("bt {}, {bit}", q(l)), if nz { "jc" } else { "jnc" }),
                    }
                };
                if !keep {
                    self.emit(test);
                    self.emit(format!("{jcc} {target}"));
                } else {
                    // Keep the flags on both ways out.
                    let taken = self.label("taken");
                    let on = self.label("on");
                    self.emit("pushfq");
                    self.emit(test);
                    self.emit(format!("{jcc} {taken}"));
                    self.emit("popfq");
                    self.emit(format!("jmp {on}"));
                    let _ = writeln!(self.out, "{taken}:");
                    self.emit("popfq");
                    self.emit(format!("jmp {target}"));
                    let _ = writeln!(self.out, "{on}:");
                }
            }
            "bl" => {
                let Op::Sym(t, 0) = &o[0] else {
                    panic!("x86: bl {o:?}")
                };
                self.emit(format!("call {t}"));
                if !self.defined.contains(t) && !BINX_ASM.contains(&t.as_str()) {
                    self.after_c_call = true;
                }
            }
            "blr" => {
                let r = reg(&o[0]);
                self.emit(format!("call {}", q(loc(r))));
            }
            "ret" => {
                self.emit(format!("push {}", x30()));
                self.emit("ret");
            }
            _ if m.starts_with("b.") => {
                let c = &m[2..];
                let Op::Sym(t, 0) = &o[0] else {
                    panic!("x86: {m} {o:?}")
                };
                match self.setter {
                    Setter::Float(a, b) => match c {
                        "eq" => {
                            let skip = self.label("nan");
                            self.emit(format!("jp {skip}"));
                            self.emit(format!("je {t}"));
                            let _ = writeln!(self.out, "{skip}:");
                        }
                        "ne" => {
                            self.emit(format!("jp {t}"));
                            self.emit(format!("jne {t}"));
                        }
                        "gt" => self.emit(format!("ja {t}")),
                        "ge" => self.emit(format!("jae {t}")),
                        "lt" => self.emit(format!("jb {t}")),
                        "le" => self.emit(format!("jbe {t}")),
                        "mi" | "lo" => {
                            self.emit(format!("ucomisd xmm{b}, xmm{a}"));
                            self.emit(format!("ja {t}"));
                        }
                        "ls" => {
                            self.emit(format!("ucomisd xmm{b}, xmm{a}"));
                            self.emit(format!("jae {t}"));
                        }
                        "vs" => self.emit(format!("jp {t}")),
                        "vc" => self.emit(format!("jnp {t}")),
                        _ => panic!("x86: b.{c} after fcmp"),
                    },
                    s => {
                        let cc = int_cond(c, s);
                        self.emit(format!("j{cc} {t}"));
                    }
                }
            }
            _ => panic!("x86: no translation for `{m}` ({o:?})"),
        }
        used
    }

    fn add_sub(&mut self, m: &str, o: &[Op], keep: bool) {
        let d = reg(&o[0]);
        // `add x19, x0, sym@PAGEOFF`: adrp took the whole address already,
        // so only a copy is left (if the registers differ).
        if let Op::Sym(_, 2) = &o[2] {
            let a = reg(&o[1]);
            if loc(a) != loc(d) {
                match (loc(d), loc(a)) {
                    (Loc::M(_), Loc::M(_)) => {
                        self.emit(format!("mov rax, {}", q(loc(a))));
                        self.set(d, "rax");
                    }
                    _ => self.set(d, &q(loc(a))),
                }
            }
            return;
        }
        let shift = match o.get(3) {
            Some(Op::Shift(s, n)) if s == "lsl" => *n,
            Some(op) => panic!("x86: {m} with {op:?}"),
            None => 0,
        };
        // lea computes base + index*scale + constant without touching flags.
        let reg_of = |t: &mut Tx, op: &Op, scr: &str| -> String {
            match op {
                Op::Reg(r) => match loc(*r) {
                    Loc::R(q, _, _) => q.to_string(),
                    Loc::Sp => "rsp".into(),
                    _ => t.in_reg(op, scr),
                },
                _ => t.in_reg(op, scr),
            }
        };
        let a = reg_of(self, &o[1], "rax");
        let expr = match (&o[2], m) {
            (Op::Imm(v), "add") if fits32(*v) => format!("[{a} + {v}]"),
            (Op::Imm(v), "sub") if fits32(*v) => format!("[{a} - {v}]"),
            (b, "add") if shift <= 3 => {
                let r = reg_of(self, b, "r11");
                format!("[{a} + {r}*{}]", 1 << shift)
            }
            (b, _) => {
                // sub with a register (or a large shift): flags change.
                let r = reg_of(self, b, "r11");
                let a2 = a.clone();
                let d2 = d;
                self.keeping(keep, |t| {
                    if a2 != "rax" {
                        t.emit(format!("mov rax, {a2}"));
                    }
                    if shift > 0 {
                        if r != "r11" {
                            t.emit(format!("mov r11, {r}"));
                        }
                        t.emit(format!("shl r11, {shift}"));
                        t.emit(format!("{m} rax, r11"));
                    } else {
                        t.emit(format!("{m} rax, {r}"));
                    }
                    t.set(d2, "rax");
                });
                return;
            }
        };
        match loc(d) {
            Loc::R(q, _, _) => self.emit(format!("lea {q}, {expr}")),
            Loc::Sp => self.emit(format!("lea rsp, {expr}")),
            _ => {
                self.emit(format!("lea rax, {expr}"));
                self.set(d, "rax");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::translate;

    fn tx(body: &str) -> String {
        translate(&format!(
            ".section __TEXT,__text,regular,pure_instructions\n{body}"
        ))
    }

    fn has(out: &str, lines: &[&str]) {
        let got: Vec<&str> = out.lines().map(|l| l.trim()).collect();
        let at = got.windows(lines.len()).position(|w| w == lines);
        assert!(at.is_some(), "expected {lines:?} in:\n{out}");
    }

    #[test]
    fn functions_pop_and_push_their_return_address() {
        let out = tx("_bx_f:\n    stp x29, x30, [sp, #-32]!\n    mov x29, sp\n    ldp x29, x30, [sp], #32\n    ret\nLend:\n");
        has(
            &out,
            &[
                "bx_f:",
                "pop qword ptr [r15 + 432]",
                "lea rsp, [rsp - 32]",
                "mov qword ptr [rsp], rbp",
            ],
        );
        has(
            &out,
            &[
                "mov rbp, qword ptr [rsp]",
                "mov rax, qword ptr [rsp + 8]",
                "lea rsp, [rsp + 32]",
                "push rax",
                "ret",
            ],
        );
    }

    #[test]
    fn csel_is_a_conditional_move() {
        // x2 = x0 < 0 ? x2 : x0 (power-of-two division rounding).
        let out = tx("_bx_f:\n    add x2, x0, #3\n    cmp x0, #0\n    csel x2, x2, x0, lt\n    asr x0, x2, #2\n    ret\n");
        let cmp = out.find("cmp").expect("a compare");
        let mv = out
            .find("cmovge rax,")
            .expect("csel lt becomes cmovge of the other value");
        assert!(cmp < mv, "{out}");
        assert!(
            !out[cmp..mv].contains("add ") && !out[cmp..mv].contains("sub "),
            "flags changed between cmp and cmov:\n{out}"
        );
    }

    #[test]
    fn stack_checks_are_fused() {
        let out = tx("_bx_f:\n    ldr x9, [x28]\n    sub x10, sp, #112\n    cmp x10, x9\n    b.lo Lmore\n    ldr x9, [x28]\n    cmp sp, x9\n    b.lo Lturn\n");
        has(
            &out,
            &[
                "lea rax, [rsp - 112]",
                "cmp rax, qword ptr [r15]",
                "jb Lmore",
                "cmp rsp, qword ptr [r15]",
                "jb Lturn",
            ],
        );
    }

    #[test]
    fn c_calls_return_two_words_after_the_call_site_label() {
        let out = tx(
            "    bl _bx_chan_recv\nLcs3:\n    mov sp, x27\n    bl _bx_park\n    bl _bx_g\n_bx_g:\n",
        );
        has(
            &out,
            &[
                "call bx_chan_recv",
                "Lcs3:",
                "mov rdi, rax",
                "mov rsi, rdx",
                "mov rsp, r14",
            ],
        );
        // BinX functions and the runtime's own assembly return in rdi already.
        has(&out, &["call bx_park", "call bx_g", "bx_g:"]);
    }

    #[test]
    fn division_by_minus_one_does_not_trap() {
        // x86's idiv faults on MIN / -1; ARM gives MIN.
        let out = tx("    sdiv x3, x2, x21\n");
        has(&out, &["mov r11, rdx", "mov rax, rdx", "cmp r13, -1"]);
        assert!(
            out.contains("neg rax") && out.contains("cqo") && out.contains("idiv r13"),
            "{out}"
        );
        has(&out, &["mov rdx, r11", "mov rcx, rax"]);
    }

    #[test]
    fn dividing_by_x2_uses_its_saved_copy() {
        let out = tx("    sdiv x0, x1, x2\n");
        assert!(
            out.contains("idiv r11") && out.contains("cmp r11, -1"),
            "{out}"
        );
    }

    #[test]
    fn flags_survive_instructions_that_change_them_on_x86() {
        // ARM's mul leaves the flags alone; x86's imul doesn't.
        let out = tx("    cmp x0, x1\n    mul x2, x0, x1\n    b.lt L1\n");
        has(&out, &["cmp rdi, rsi", "pushfq"]);
        assert!(out.contains("popfq\n    jl L1"), "{out}");
        // Nothing to keep: no pushfq.
        let out = tx("    mul x2, x0, x1\n    cmp x0, x1\n    b.lt L1\n");
        assert!(!out.contains("pushfq"), "{out}");
    }

    #[test]
    fn addresses_taken_in_two_registers() {
        let out = tx("    adrp x0, _bx_shout@PAGE\n    add x19, x0, _bx_shout@PAGEOFF\n");
        has(&out, &["lea rdi, [rip + bx_shout]", "mov rbx, rdi"]);
    }

    #[test]
    fn registers_without_an_x86_one_live_in_the_worker() {
        let out = tx("    mov x22, x0\n    ldr x23, [x22, #8]\n    str x9, [x26, x0, lsl #3]\n");
        has(&out, &["mov qword ptr [r15 + 392], rdi"]);
        has(
            &out,
            &[
                "mov r11, qword ptr [r15 + 392]",
                "mov rax, qword ptr [r11 + 8]",
                "mov qword ptr [r15 + 400], rax",
            ],
        );
        has(
            &out,
            &[
                "mov r11, qword ptr [r15 + 424]",
                "mov rax, qword ptr [r15 + 328]",
                "mov qword ptr [r11 + rdi*8], rax",
            ],
        );
    }

    #[test]
    fn constants_built_with_movk_become_one() {
        let out = tx("    movz x1, #50880\n    movk x1, #45, lsl #16\n");
        has(&out, &["mov rsi, 3000000"]);
        assert!(!out.contains("movk"), "{out}");
    }

    #[test]
    fn float_compares_handle_nan() {
        // NaN is unordered: "equal" must be false and "not equal" true.
        let out = tx("    fcmp d0, d1\n    cset x0, eq\n");
        has(
            &out,
            &[
                "ucomisd xmm0, xmm1",
                "sete al",
                "setnp r11b",
                "and al, r11b",
                "movzx edi, al",
            ],
        );
        // "less than" is "greater than" with the operands swapped.
        let out = tx("    fcmp d0, d1\n    cset x0, mi\n");
        has(
            &out,
            &["ucomisd xmm0, xmm1", "ucomisd xmm1, xmm0", "seta al"],
        );
    }

    #[test]
    fn checked_multiply_uses_the_overflow_flag() {
        let out = tx(
            "    mul x2, x0, x1\n    smulh x3, x0, x1\n    cmp x3, x2, asr #63\n    b.ne Ltrap\n",
        );
        has(
            &out,
            &["mov rax, rdi", "imul rax, rsi", "mov rdx, rax", "jo Ltrap"],
        );
    }

    #[test]
    fn loading_a_pair_into_its_own_base() {
        let out = tx("    ldp x0, x1, [x0, #8]\n");
        has(
            &out,
            &[
                "mov rsi, qword ptr [rdi + 16]",
                "mov rdi, qword ptr [rdi + 8]",
            ],
        );
    }

    #[test]
    fn shifts_take_their_count_in_cl() {
        let out = translate("_f:\n    lsl x0, x0, x1\n    asr x2, x19, #3\n    lsl x0, x0, x3\n    mvn x1, x1\n    ret\n");
        assert!(
            out.contains("mov r11, rcx\n    mov rcx, rsi\n    shl rax, cl\n    mov rcx, r11"),
            "{out}"
        );
        assert!(out.contains("sar rax, 3"), "{out}");
        assert!(out.contains("shl rax, cl\n    mov rdi, rax"), "{out}");
        assert!(out.contains("not rax"), "{out}");
    }

    /// The function jumped to takes the return address: this one leaves it,
    /// until its own code starts.
    #[test]
    fn an_interface_jumps_with_the_return_address_in_place() {
        let start = ".section __TEXT,__text,regular,pure_instructions\n.p2align 2\n_bx_0Shape$area:\n    ldr x16, [x0, #8]\n    adrp x17, Ldesc4@PAGE\n    add x17, x17, Ldesc4@PAGEOFF\n    cmp x16, x17\n    b.ne Ltype1\n    b _bx_0Square$area\nLtype1:\n";
        let whole = translate(&format!("{start}    b _bx_0Rect$area\n"));
        assert!(!whole.contains("pop"), "{whole}");
        let more = translate(&format!("{start}    ldr x9, [x28]\n    ret\n"));
        let (first, rest) = more.split_once("Ltype1:\n").unwrap();
        assert!(!first.contains("pop"), "{more}");
        assert!(rest.trim_start().starts_with("pop"), "{more}");
    }

    #[test]
    fn symbols_and_sections_for_elf() {
        let out = translate(".section __TEXT,__const\n.p2align 3\nLmsg:\n    .quad -1, 0, 16\n.section __DATA,__const\n    .quad _bx_main, Lcs1\n");
        assert!(
            out.contains(".section .rodata") && out.contains(".quad bx_main, Lcs1"),
            "{out}"
        );
        assert!(out.contains(".section .note.GNU-stack"), "{out}");
    }
}

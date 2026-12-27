//! Small rewrites of finished machine code: LLVM's, for what it can't be
//! told, and BinX's own (`load_straight`).
//!
//! **Compare order.** Apple's M-series cores run `cmp x10, x8` + `b.le`
//! noticeably slower when `x10` was computed by the multiply just before it
//! than the same test written the other way round, `cmp x8, x10` + `b.ge`
//! (primes by trial division, `while d * d <= n`: 0.28 s against 0.23 s,
//! which is how Go writes it). LLVM always puts the freshly computed value
//! first. Swapping the operands and mirroring the condition takes the same
//! branch, but leaves different flags behind, so it is only done when no
//! instruction can read those flags afterwards on either path.

use std::collections::HashMap;

/// Loads a value straight into the register it's for:
///
/// ```text
/// ldr x0, [x22, #16]        ldr x25, [x22, #16]
/// mov x25, x0          ->
/// ldr x0, [x22, #24]        ldr x0, [x22, #24]
/// ```
///
/// BinX's own code makes every value in `x0` first. The copy can go when the
/// next instruction gives `x0` a new value without reading the old one, and
/// no label is in between. A loop over a list that reads two fields takes
/// about 10% less time.
pub fn load_straight(asm: &str) -> String {
    let lines: Vec<&str> = asm.lines().collect();
    let mut out = String::with_capacity(asm.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(line) = straight(&lines[i..]) {
            out.push_str(&line);
            i += 2;
        } else {
            out.push_str(lines[i]);
            i += 1;
        }
        out.push('\n');
    }
    out
}

/// The one load that does the work of the first two lines.
fn straight(lines: &[&str]) -> Option<String> {
    let [load, copy, next, ..] = lines else {
        return None;
    };
    let from = load.trim().strip_prefix("ldr x0, [")?;
    let to = copy.trim().strip_prefix("mov ")?.strip_suffix(", x0")?;
    // `[x1], #8` also moves x1: only the stack is read that way.
    let plain = from.ends_with(']') || from.starts_with("sp]");
    if !to.starts_with('x') || !plain || !gives_x0(next.trim()) {
        return None;
    }
    Some(format!("    ldr {to}, [{from}"))
}

/// Does this instruction write `x0` without reading it?
fn gives_x0(ins: &str) -> bool {
    let Some((name, rest)) = ins.split_once(' ') else {
        return false;
    };
    let Some(sources) = rest.trim_start().strip_prefix("x0, ") else {
        return false;
    };
    let reads = sources
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == "x0" || w == "w0");
    matches!(
        name,
        "ldr" | "mov" | "add" | "sub" | "and" | "orr" | "lsl" | "asr"
    ) && !reads
}

/// Mirrors a condition for swapped operands: `a <= b` is `b >= a`.
fn mirrored(cond: &str) -> Option<&'static str> {
    Some(match cond {
        "eq" => "eq",
        "ne" => "ne",
        "lt" => "gt",
        "gt" => "lt",
        "le" => "ge",
        "ge" => "le",
        "lo" => "hi",
        "hi" => "lo",
        "ls" => "hs",
        "hs" => "ls",
        _ => return None,
    })
}

enum Line<'a> {
    /// Directives, comments, blank lines.
    Other,
    Label(&'a str),
    Ins(&'a str, Vec<&'a str>),
}

fn parse(line: &str) -> Line<'_> {
    // Drop end-of-line comments (`;` on macOS, `//` on Linux).
    let code = line.split([';']).next().unwrap_or("");
    let code = code.split("//").next().unwrap_or("").trim();
    if code.is_empty() || code.starts_with('.') && !code.ends_with(':') {
        return Line::Other;
    }
    if let Some(label) = code.strip_suffix(':') {
        return Line::Label(label);
    }
    let (op, rest) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
    let args = rest
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .collect();
    Line::Ins(op, args)
}

const READERS: &[&str] = &[
    "csel", "csinc", "csinv", "csneg", "cset", "csetm", "cinc", "cinv", "cneg", "ccmp", "ccmn",
    "adc", "adcs", "sbc", "sbcs", "ngc", "ngcs", "fcsel", "fccmp", "fccmpe", "mrs",
];
const WRITERS: &[&str] = &[
    "cmp", "cmn", "tst", "subs", "adds", "ands", "bics", "negs", "fcmp", "fcmpe",
];

/// Whether the flags are certainly dead from line `at` on: every path
/// sets them again, returns or calls before anything reads them.
fn flags_dead(
    lines: &[Line],
    labels: &HashMap<&str, usize>,
    at: usize,
    budget: &mut usize,
) -> bool {
    let mut i = at;
    while i < lines.len() {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if let Line::Ins(op, args) = &lines[i] {
            let op = *op;
            if op.starts_with("b.") || READERS.contains(&op) {
                return false;
            }
            if WRITERS.contains(&op) || op == "ret" || op == "bl" || op == "blr" {
                return true;
            }
            match op {
                "b" => {
                    return labels
                        .get(args.first().copied().unwrap_or(""))
                        .is_some_and(|&t| flags_dead(lines, labels, t, budget));
                }
                "cbz" | "cbnz" | "tbz" | "tbnz" => {
                    let ok = args
                        .last()
                        .and_then(|l| labels.get(l))
                        .is_some_and(|&t| flags_dead(lines, labels, t, budget));
                    if !ok {
                        return false;
                    }
                }
                "br" | "brk" | "udf" => return op != "br",
                _ => {}
            }
        }
        i += 1;
    }
    false
}

/// Whether register `a`, compared at line `at`, was last written by a
/// multiply at most 4 instructions earlier, with no label or branch between.
fn multiplied(lines: &[Line], at: usize, a: &str) -> bool {
    let mut seen = 0;
    for j in (0..at).rev() {
        match &lines[j] {
            Line::Other => {}
            Line::Label(_) => return false,
            Line::Ins(op, args) => {
                if op.starts_with('b') && !op.starts_with("bic")
                    || op.starts_with("cb")
                    || op.starts_with("tb")
                {
                    return false;
                }
                // Most instructions write their first operand; stores and
                // compares don't, but treating them as writes only makes
                // the rewrite rarer.
                if args.first() == Some(&a) {
                    return matches!(*op, "mul" | "madd" | "msub" | "mneg" | "smulh" | "umulh");
                }
                seen += 1;
                if seen == 4 {
                    return false;
                }
            }
        }
    }
    false
}

/// Applies the compare-order rewrite to a whole assembly file.
pub fn swap_compares(asm: &str) -> String {
    let text: Vec<&str> = asm.lines().collect();
    let lines: Vec<Line> = text.iter().map(|l| parse(l)).collect();
    let labels: HashMap<&str, usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| match l {
            Line::Label(n) => Some((*n, i)),
            _ => None,
        })
        .collect();
    let mut out: Vec<String> = text.iter().map(|s| s.to_string()).collect();
    for i in 0..lines.len() {
        let Line::Ins("cmp", cmp) = &lines[i] else {
            continue;
        };
        let [a, b] = cmp.as_slice() else { continue };
        // Both registers of the same width; not an immediate.
        let reg =
            |r: &str| (r.starts_with('x') || r.starts_with('w')) && r[1..].parse::<u8>().is_ok();
        if !reg(a) || !reg(b) || a[..1] != b[..1] {
            continue;
        }
        // `a` was computed by a multiply a few instructions before, in the
        // same straight run of code.
        if !multiplied(&lines, i, a) {
            continue;
        }
        // Then the conditional branch, which must be the only reader.
        let Some(Line::Ins(bop, bargs)) = lines.get(i + 1) else {
            continue;
        };
        let Some(cond) = bop.strip_prefix("b.") else {
            continue;
        };
        let Some(m) = mirrored(cond) else { continue };
        let Some(&target) = bargs.first().and_then(|t| labels.get(t)) else {
            continue;
        };
        let mut budget = 400;
        if !flags_dead(&lines, &labels, i + 2, &mut budget)
            || !flags_dead(&lines, &labels, target, &mut budget)
        {
            continue;
        }
        let indent: String = text[i].chars().take_while(|c| c.is_whitespace()).collect();
        out[i] = format!("{indent}cmp\t{b}, {a}");
        let bindent: String = text[i + 1]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        out[i + 1] = format!("{bindent}b.{m}\t{}", bargs[0]);
    }
    let mut s = out.join("\n");
    if asm.ends_with('\n') {
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{load_straight, swap_compares};

    fn lines(all: &[&str]) -> String {
        all.iter().map(|l| format!("    {l}\n")).collect()
    }

    #[test]
    fn loads_straight_into_the_register_it_is_for() {
        for next in ["ldr x0, [x22, #24]", "mov x0, x3", "add x0, x1, #8"] {
            let code = lines(&["ldr x0, [x22, #16]", "mov x25, x0", next, "ret"]);
            assert_eq!(
                load_straight(&code),
                lines(&["ldr x25, [x22, #16]", next, "ret"])
            );
        }
        let popped = lines(&["ldr x0, [sp], #16", "mov x1, x0", "ldr x0, [sp], #16"]);
        assert_eq!(
            load_straight(&popped),
            lines(&["ldr x1, [sp], #16", "ldr x0, [sp], #16"])
        );
    }

    #[test]
    fn keeps_a_copy_whose_value_is_still_needed() {
        for code in [
            // x0 is read by the next one, or by who knows what comes later.
            ["ldr x0, [x22]", "mov x25, x0", "ldr x0, [x0, #8]"],
            ["ldr x0, [x22]", "mov x25, x0", "add x0, x1, w0, uxtw"],
            ["ldr x0, [x22]", "mov x25, x0", "bl _bx_retain"],
            ["ldr x0, [x22]", "mov x25, x0", "str x0, [x3]"],
            ["ldr x0, [x22]", "mov x25, x0", "ret"],
            // Another way in, between the copy and what follows.
            ["ldr x0, [x22]", "mov x25, x0", "Lfor3:"],
            ["ldr x0, [x22]", "Lfor3:", "mov x25, x0"],
            // It moves x22 as well.
            ["ldr x0, [x22], #8", "mov x22, x0", "mov x0, x3"],
            // Not into a whole register.
            ["ldr x0, [x22]", "mov w1, x0", "mov x0, x3"],
            ["ldr x0, [x22]", "mov x25, x1", "mov x0, x3"],
        ] {
            assert_eq!(load_straight(&lines(&code)), lines(&code), "{code:?}");
        }
        let end = lines(&["ldr x0, [x22]", "mov x25, x0"]);
        assert_eq!(load_straight(&end), end);
    }

    const LOOP: &str = "LBB0_5:\n\tudiv\tx10, x8, x9\n\tmsub\tx10, x10, x9, x8\n\tcbz\tx10, LBB0_1\n\tadd\tx9, x9, #1\n\tmul\tx10, x9, x9\n\tcmp\tx10, x8 ; trailing\n\tb.le\tLBB0_5\n\tret\nLBB0_1:\n\tmov\tx0, #0\n\tret\n";

    #[test]
    fn swaps_a_compare_after_a_multiply() {
        let out = swap_compares(LOOP);
        assert!(out.contains("\tcmp\tx8, x10\n\tb.ge\tLBB0_5\n"), "{out}");
    }

    #[test]
    fn looks_past_unrelated_instructions() {
        let asm = LOOP.replace(
            "\tmul\tx10, x9, x9\n",
            "\tmul\tx10, x9, x9\n\tadd\tx9, x9, #1\n",
        );
        let out = swap_compares(&asm);
        assert!(out.contains("\tcmp\tx8, x10\n\tb.ge\tLBB0_5\n"), "{out}");
    }

    #[test]
    fn keeps_it_when_a_later_instruction_reads_the_flags() {
        // The fall-through reads the flags with `cset`.
        let asm = LOOP.replace(
            "\tb.le\tLBB0_5\n\tret\n",
            "\tb.le\tLBB0_5\n\tcset\tw0, gt\n\tret\n",
        );
        assert_eq!(swap_compares(&asm), asm);
        // So does the branch target.
        let asm = LOOP.replace(
            "LBB0_1:\n\tmov\tx0, #0\n",
            "LBB0_1:\n\tcsel\tx0, x1, x2, lt\n",
        );
        let asm = asm.replace("b.le\tLBB0_5", "b.le\tLBB0_1");
        assert_eq!(swap_compares(&asm), asm);
    }

    #[test]
    fn keeps_other_compares() {
        // Not right after a multiply, an immediate operand, or a condition
        // that has no mirror.
        for asm in [
            LOOP.replace("\tmul\tx10, x9, x9\n", "\tadd\tx10, x9, x9\n"),
            // Written again after the multiply.
            LOOP.replace(
                "\tmul\tx10, x9, x9\n",
                "\tmul\tx10, x9, x9\n\tadd\tx10, x10, #1\n",
            ),
            LOOP.replace("\tcmp\tx10, x8", "\tcmp\tx10, #8"),
            LOOP.replace("b.le", "b.vs"),
            LOOP.replace("b.le\tLBB0_5", "b.le\tLBB9_9"),
        ] {
            assert_eq!(swap_compares(&asm), asm);
        }
    }

    #[test]
    fn follows_jumps_and_test_branches() {
        let asm = "\tmul\tx1, x2, x2\n\tcmp\tx1, x3\n\tb.hi\tL2\n\ttbz\tx4, #0, L3\n\tb\tL2\nL3:\n\tbl\t_f\n\tret\nL2:\n\tsubs\tx5, x5, #1\n\tret\n";
        let out = swap_compares(asm);
        assert!(out.contains("\tcmp\tx3, x1\n\tb.lo\tL2\n"), "{out}");
        // A flag reader behind the `tbz` keeps it.
        let asm2 = asm.replace("L3:\n\tbl\t_f\n", "L3:\n\tcinc\tx0, x0, eq\n");
        assert_eq!(swap_compares(&asm2), asm2);
    }
}

//! The operating system BinX compiles for: the one it runs on, macOS or
//! Linux, both on 64-bit ARM.
//!
//! Code generation writes Mach-O assembly (macOS's object format). For Linux
//! (ELF), `elf_asm` rewrites the handful of things that differ, which keeps
//! the code generator free of per-system branches:
//!
//! - Symbols: C names get a leading `_` on macOS (`bx_main` is `_bx_main`)
//!   and none on Linux, so exactly one is removed from every symbol.
//! - Addresses: `adrp x0, sym@PAGE` + `add x0, x0, sym@PAGEOFF` become
//!   `adrp x0, sym` + `add x0, x0, :lo12:sym`.
//! - Sections: `__TEXT,__text` is `.text`, `__TEXT,__const` is `.rodata`,
//!   and `__DATA,__const` (constants holding addresses) is `.data.rel.ro`.

/// Linux? Decided when the compiler itself is built: BinX compiles for the
/// system it runs on.
pub const LINUX: bool = cfg!(target_os = "linux");

/// Intel or AMD (x86-64)? Then the ARM64 assembly is translated (`x86`).
pub const X86_64: bool = cfg!(target_arch = "x86_64");

/// Rewrites macOS assembly (as `codegen` and `runtime/switch.s` write it)
/// for Linux.
pub fn elf_asm(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let t = line.trim_start();
        let line = match t {
            ".section __TEXT,__text,regular,pure_instructions" => ".text",
            ".section __TEXT,__const" => ".section .rodata",
            ".section __DATA,__const" => ".section .data.rel.ro,\"aw\"",
            ".section __DATA,__data" => ".data",
            _ => line,
        };
        out.push_str(&rewrite_line(line));
        out.push('\n');
    }
    out
}

/// A directive line with Mach-O symbol names made ELF ones (for `x86`).
pub fn rename_symbols(line: &str) -> String {
    rewrite_line(line)
}

/// One line: symbols and `@PAGE` forms outside strings and comments.
fn rewrite_line(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 8);
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c as char);
            if c == b'\\' && i + 1 < b.len() {
                out.push(b[i + 1] as char);
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            out.push_str(&line[i..]); // a comment: as it is
            break;
        }
        if is_start(c) && (i == 0 || !is_part(b[i - 1])) {
            // A whole identifier, and what follows it.
            let mut j = i + 1;
            while j < b.len() && is_part(b[j]) {
                j += 1;
            }
            let mut name = &line[i..j];
            if name.len() > 1 && name.starts_with('_') {
                name = &name[1..];
            }
            if line[j..].starts_with("@PAGEOFF") {
                out.push_str(":lo12:");
                out.push_str(name);
                j += "@PAGEOFF".len();
            } else if line[j..].starts_with("@PAGE") {
                out.push_str(name);
                j += "@PAGE".len();
            } else {
                out.push_str(name);
            }
            i = j;
            continue;
        }
        out.push(c as char);
        i += 1;
    }
    out
}

fn is_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

/// `$` appears in module symbols (`_bx_money$util_round`); `.` in directives.
fn is_part(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b'.'
}

#[cfg(test)]
mod tests {
    use super::elf_asm;

    #[test]
    fn mach_o_to_elf() {
        let src = "\
.section __TEXT,__text,regular,pure_instructions
.globl _bx_main
.p2align 2
_bx_main:
    adrp x0, Lstr3@PAGE
    add x0, x0, Lstr3@PAGEOFF
    bl _bx_money$util_round
    ldr x1, [x2, _bx_x@PAGEOFF]
    b.ne Ltrap_12 // _keep this comment
.section __DATA,__const
    .quad _bx_main
    .quad ___stack_chk_guard
    .asciz \"_not a symbol\\\" _still not\"
";
        let want = "\
.text
.globl bx_main
.p2align 2
bx_main:
    adrp x0, Lstr3
    add x0, x0, :lo12:Lstr3
    bl bx_money$util_round
    ldr x1, [x2, :lo12:bx_x]
    b.ne Ltrap_12 // _keep this comment
.section .data.rel.ro,\"aw\"
    .quad bx_main
    .quad __stack_chk_guard
    .asciz \"_not a symbol\\\" _still not\"
";
        assert_eq!(elf_asm(src), want);
    }
}

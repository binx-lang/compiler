//! The system and processor a build is for: the one BinX runs on, unless
//! `binx build --target` names another (src/kits.rs brings the linker and
//! C library that needs).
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

use std::sync::OnceLock;

/// The machine BinX itself runs on (for opening a browser, and as the
/// default target). Decided when the compiler is built.
pub const HOST_LINUX: bool = cfg!(target_os = "linux");
pub const HOST_X86_64: bool = cfg!(target_arch = "x86_64");

/// A system BinX builds for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Target {
    pub linux: bool,
    pub x86_64: bool,
}

/// Every target, by its name in `--target`.
pub const ALL: &[(&str, Target)] = &[
    (
        "macos-arm64",
        Target {
            linux: false,
            x86_64: false,
        },
    ),
    (
        "linux-arm64",
        Target {
            linux: true,
            x86_64: false,
        },
    ),
    (
        "linux-x86_64",
        Target {
            linux: true,
            x86_64: true,
        },
    ),
];

pub const HOST: Target = Target {
    linux: HOST_LINUX,
    x86_64: HOST_X86_64,
};

static CHOSEN: OnceLock<Target> = OnceLock::new();

impl Target {
    pub fn name(self) -> &'static str {
        match (self.linux, self.x86_64) {
            (true, true) => "linux-x86_64",
            (true, false) => "linux-arm64",
            (false, true) => "macos-x86_64",
            (false, false) => "macos-arm64",
        }
    }

    /// `linux-x86_64`, and the names people also write for it (`linux-amd64`,
    /// `x86_64-linux`, `linux-aarch64`, `darwin-arm64`...).
    pub fn parse(s: &str) -> Option<Target> {
        let s = s.to_ascii_lowercase().replace('_', "-");
        let mut sys = None;
        let mut cpu = None;
        for part in s.split(['-', '/']) {
            match part {
                "linux" => sys = Some(true),
                "macos" | "darwin" | "mac" | "apple" => sys = Some(false),
                "x86" | "64" | "amd64" | "x64" => cpu = Some(true),
                "arm64" | "aarch64" => cpu = Some(false),
                "unknown" | "gnu" | "musl" | "pc" => {}
                _ => return None,
            }
        }
        Some(Target {
            linux: sys?,
            x86_64: cpu?,
        })
    }

    /// For clang's `--target`.
    pub fn triple(self) -> &'static str {
        match (self.linux, self.x86_64) {
            (true, true) => "x86_64-linux-musl",
            (true, false) => "aarch64-linux-musl",
            (false, true) => "x86_64-apple-macos11",
            (false, false) => "arm64-apple-macos11",
        }
    }
}

/// Chooses the target, once, before anything is compiled.
pub fn choose(t: Target) {
    let _ = CHOSEN.set(t);
}

/// The target this build is for.
pub fn get() -> Target {
    *CHOSEN.get().unwrap_or(&HOST)
}

/// Building for another system than this one (with a kit).
pub fn cross() -> bool {
    get() != HOST
}

/// Linux?
pub fn linux() -> bool {
    get().linux
}

/// Intel or AMD (x86-64)? Then the ARM64 assembly is translated (`x86`).
pub fn x86_64() -> bool {
    get().x86_64
}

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
    use super::{elf_asm, Target, ALL};

    #[test]
    fn target_names() {
        let t = |s| Target::parse(s).map(Target::name);
        assert_eq!(t("linux-x86_64"), Some("linux-x86_64"));
        assert_eq!(t("linux-amd64"), Some("linux-x86_64"));
        assert_eq!(t("x86_64-unknown-linux-musl"), Some("linux-x86_64"));
        assert_eq!(t("Linux/ARM64"), Some("linux-arm64"));
        assert_eq!(t("aarch64-linux-gnu"), Some("linux-arm64"));
        assert_eq!(t("darwin-arm64"), Some("macos-arm64"));
        assert_eq!(t("linux"), None);
        assert_eq!(t("windows-x86_64"), None);
        assert_eq!(t("linux-riscv64"), None);
        for (name, target) in ALL {
            assert_eq!(Target::parse(name), Some(*target));
        }
    }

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

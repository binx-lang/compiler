//! The table of a big `match` on a text: which arm has this text? Written
//! into the program, read by `bx_find_text` (runtime/runtime.c), which hashes
//! a text as `hash` does here.

use std::fmt::Write;

/// How many places the table has for `n` texts, as a power of two: at least
/// half of them empty, so a text is found, or missed, in a step or two.
fn bits(n: usize) -> u32 {
    (2 * n).next_power_of_two().trailing_zeros()
}

/// A text's bytes at its start, middle and end, and its length, mixed: every
/// byte of one of up to 16, and enough to tell longer ones apart. Two texts
/// with one hash are still told apart: the text found is compared whole.
fn hash(s: &[u8]) -> u64 {
    let n = s.len();
    let word = |at: usize, size: usize| {
        let mut w = [0; 8];
        w[..size].copy_from_slice(&s[at..at + size]);
        u64::from_le_bytes(w)
    };
    let (a, b) = match n {
        0 => (0, 0),
        1..=3 => (
            s[0] as u64 | (s[n / 2] as u64) << 8 | (s[n - 1] as u64) << 16,
            0,
        ),
        4..=7 => (word(0, 4), word(n - 4, 4)),
        8..=16 => (word(0, 8), word(n - 8, 8)),
        _ => (
            word(0, 8) ^ word(n / 2 - 4, 8).rotate_left(23),
            word(n - 8, 8),
        ),
    };
    let h = (a ^ n as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(31)
        ^ b;
    let h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^ h >> 32
}

/// Writes the table `label` of `texts` (in the order of their arms; the first
/// of two that are the same counts), whose objects are at `objects`:
///
///   how far to shift a hash for its place, how many texts,
///   then for each place its text's object (0 for none), hash and number
pub fn write(out: &mut String, label: &str, texts: &[&str], objects: &[String]) {
    let bits = bits(texts.len());
    let mut places: Vec<Option<usize>> = vec![None; 1 << bits];
    for (i, s) in texts.iter().enumerate() {
        let mut at = (hash(s.as_bytes()) >> (64 - bits)) as usize;
        while places[at].is_some_and(|j| texts[j] != *s) {
            at = (at + 1) % places.len();
        }
        places[at].get_or_insert(i);
    }
    let _ = writeln!(
        out,
        ".p2align 3\n{label}:\n    .quad {}, {}",
        64 - bits,
        texts.len()
    );
    for place in places {
        let _ = match place {
            Some(i) => writeln!(
                out,
                "    .quad {}, {}, {i}",
                objects[i],
                hash(texts[i].as_bytes())
            ),
            None => writeln!(out, "    .quad 0, 0, 0"),
        };
    }
}

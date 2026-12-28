//! Floats as text, both ways: runtime/float.c against Rust, which the
//! playground's interpreter uses. Every exponent there is, the numbers at the
//! edges of each, and numbers like those people write.

use std::fmt::Write;
use std::process::Command;

const PROGRAM: &str = r#"
import math

fn show(bits: Int) {
  let x = math.float_from_bits(bits)
  let text = "{x}"
  let back = text.to_float() ?? 0.5
  let same = math.float_bits(back) == bits
  print("{text} {same} {x.fixed(0)} {x.fixed(2)} {x.fixed(7)}")
}

fn main() {
  // Every exponent, with the fractions at its edges and one from the middle.
  for e in 0..2047 {
    for f in [0, 1, 2, 2251799813685248, 4503599627370494, 4503599627370495, e * 2199023255 + 12345] {
      show(e * 4503599627370496 + f)
    }
  }
  // Prices, halves (a tie when rounded), and numbers without a pattern.
  var seed = 88172645463325252
  for i in 0..20000 {
    seed = seed ^ (seed << 13)
    seed = seed ^ ((seed >> 7) & 144115188075855871)
    seed = seed ^ (seed << 17)
    let n = seed & 1048575
    show(math.float_bits(n.to_float() / 100.0))
    show(math.float_bits(0.0 - n.to_float() / 8.0))
    show(((i % 2046) * 4503599627370496) | (seed & 4503599627370495))
  }
  for text in TEXTS {
    print("{math.float_bits(text.to_float() ?? 0.5)}")
  }
}
"#;

/// Texts whose number is hard to round, or that leave the short way of reading.
const TEXTS: &[&str] = &[
    "0",
    "-0",
    "-0.0",
    "+7",
    ".5",
    "5.",
    "1e22",
    "1e23",
    "1e-22",
    "1e-23",
    "9007199254740992",
    "9007199254740993",
    "9007199254740993e0",
    "90071992547409920e-1",
    "0.1e1",
    "1E+3",
    "-1.5e-7",
    "1e0005",
    "1e00005",
    "0e99999",
    "123456789012345678901234567890",
    "0.000000000000000000000000000001",
    "8.5e-22",
    "3.3e22",
    "2.2250738585072011e-308",
    "2.2250738585072014e-308",
    "4.9e-324",
    "2e-324",
    "1.7976931348623157e308",
    "1448997445238699",
    "9999999999999999999",
    "18446744073709551616",
    "0000000000000000000000001.25",
    "1.00000000000000011102230246251565",
];

fn expected() -> String {
    let mut out = String::new();
    let mut show = |bits: u64| {
        let x = f64::from_bits(bits);
        writeln!(out, "{x:?} true {x:.0} {x:.2} {x:.7}").unwrap();
    };
    for e in 0..2047u64 {
        for f in [
            0,
            1,
            2,
            1 << 51,
            (1 << 52) - 2,
            (1 << 52) - 1,
            e * 2199023255 + 12345,
        ] {
            show((e << 52) + f);
        }
    }
    let mut seed = 88172645463325252u64;
    for i in 0..20000u64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let n = (seed & 0xfffff) as f64;
        show((n / 100.0).to_bits());
        show((0.0 - n / 8.0).to_bits());
        show((i % 2046) << 52 | (seed & ((1 << 52) - 1)));
    }
    for t in TEXTS {
        writeln!(out, "{}", t.parse::<f64>().unwrap().to_bits() as i64).unwrap();
    }
    out
}

#[test]
fn floats_are_written_and_read_as_rust_does() {
    let dir = std::env::temp_dir().join(format!("binx-floats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("floats.bx");
    std::fs::write(&file, PROGRAM.replace("TEXTS", &format!("{TEXTS:?}"))).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (got, wanted) = (String::from_utf8(out.stdout).unwrap(), expected());
    for (n, (g, w)) in got.lines().zip(wanted.lines()).enumerate() {
        assert_eq!(g, w, "line {}", n + 1);
    }
    assert_eq!(got.lines().count(), wanted.lines().count());
    std::fs::remove_dir_all(&dir).unwrap();
}

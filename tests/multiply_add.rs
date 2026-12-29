//! `x.multiply_add(y, z)` is the same with the processor's instruction and
//! without it, on Intel and AMD (two_ways in src/llvm.rs). A processor of today
//! has it, so C turns it off for the second half. What it gives is checked on
//! every engine by tests/regressions/multiply_add.bx.

use std::fs;
use std::process::Command;

const C: &str = r#"#include "binx.h"
#if defined(__x86_64__)
extern uint8_t bx_has_fma;
bool without(void) {
    uint8_t had = bx_has_fma;
    bx_has_fma = 0;
    return had;
}
#else
bool without(void) { return true; }
#endif
"#;

const MAIN: &str = r#"import math

extern fn without() -> Bool

@noinline
fn dot(a: List[Float], b: List[Float]) -> Float {
  var sum = 0.0
  for i in 0..a.len() {
    sum = a[i].multiply_add(b[i], sum)
  }
  sum
}

@noinline
fn add_scaled(to: List[Float], a: List[Float], by: Float) -> List[Float] {
  var out = to
  for i in 0..a.len() {
    out[i] = a[i].multiply_add(by, out[i])
  }
  out
}

@inline
fn step(x: Float) -> Float {
  x.multiply_add(0.999, 0.5)
}

@noinline
fn many_steps(times: Int) -> Float {
  var x = 1.0
  for i in 0..times {
    x = step(x)
  }
  x
}

fn answers() -> String {
  var a: List[Float] = []
  var b: List[Float] = []
  for i in 0..1003 {
    a.push(1.0 / (i + 1).to_float())
    b.push((i * i % 97).to_float() / 7)
  }
  let scaled = add_scaled(b, a, 0.3)
  "{dot(a, b)} {dot(scaled, a)} {many_steps(10_000)} {0.1.multiply_add(math.pi(), -0.3)}"
}

fn main() {
  let first = answers()
  print(first)
  print(without())
  print(answers() == first)
}
"#;

#[test]
fn the_same_with_the_instruction_and_without() {
    let d = std::env::temp_dir().join(format!("binx-multiply-add-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("c")).unwrap();
    fs::write(d.join("binx.json"), r#"{"name": "app", "edition": "2027"}"#).unwrap();
    fs::write(d.join("c/without.c"), C).unwrap();
    fs::write(d.join("main.bx"), MAIN).unwrap();
    for llvm in ["1", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .current_dir(&d)
            .env("BINX_LLVM", llvm)
            .output()
            .expect("binx runs");
        let out = String::from_utf8_lossy(&o.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.first(),
            Some(&"36.97935974617177 37.472541012588856 499.97745850035676 0.01415926535897934"),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        // GitHub's Intel computers have the instruction; a container on an
        // Apple computer may hide it.
        if std::env::var_os("CI").is_some() {
            assert_eq!(lines[1], "true", "this processor has no FMA");
        }
        assert_eq!(lines[2], "true");
    }
    let _ = fs::remove_dir_all(&d);
}

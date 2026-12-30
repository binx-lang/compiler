//! `out.push_int32_le(n)`, `out.set_int64_be(at, n)` and the others: whole
//! numbers written into a List[Byte], in both back ends and in the interpreter.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-wide-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// What the program prints and says, the same in the three ways to run it.
fn run(name: &str, program: &str) -> String {
    let dir = temp(name);
    fs::write(dir.join("main.bx"), program).unwrap();
    let mut outs = Vec::new();
    for (how, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args([how, "main.bx"]).current_dir(&dir);
        if llvm == "0" {
            c.env("BINX_LLVM", llvm);
        }
        let o = c.output().unwrap();
        // (Where it stopped is told in other ways: only the message counts.)
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        let said = said.lines().next().unwrap_or("");
        let said = said.split(" (in `").next().unwrap_or("");
        outs.push(format!("{}{said}", String::from_utf8_lossy(&o.stdout)));
    }
    assert_eq!(outs[0], outs[1], "the two back ends differ");
    assert_eq!(outs[0], outs[2], "the interpreter differs");
    let _ = fs::remove_dir_all(&dir);
    outs.remove(0)
}

#[test]
fn numbers_go_in_and_come_back() {
    let out = run(
        "back",
        r#"type Out {
  bytes: List[Byte] = []

  var fn both(self, n: Int) {
    self.bytes.push_int32_le(n)
    self.bytes.push_int32_be(n)
  }
}

fn main() {
  var a: List[Byte] = []
  a.push_int16_be(300)
  a.push_int16_le(300)
  a.push_int32_be(-2)
  a.push_int32_le(4_294_967_294)
  a.push_int64_be(1_234_567_890_123_456_789)
  a.push_int64_le(-1_234_567_890_123_456_789)
  let b = a.to_bytes()
  print(b.hex())
  print(b.int16_be(0), " ", b.int16_le(2), " ", b.int32_be(4), " ", b.uint32_le(8))
  print(b.int64_be(12), " ", b.int64_le(20))

  // The ends of what fits.
  var ends: List[Byte] = []
  for n in [-32_768, 65_535] {
    ends.push_int16_be(n)
    ends.push_int16_le(n)
  }
  for n in [-2_147_483_648, 4_294_967_295] {
    ends.push_int32_be(n)
    ends.push_int32_le(n)
  }
  print(ends.to_bytes().hex())

  // Over other bytes, at both ends of the list.
  var c: List[Byte] = List.filled(12, 7)
  let before = c
  c.set_int16_be(0, 258)
  c.set_int16_le(2, 258)
  c.set_int32_be(4, 1)
  c.set_int32_le(8, 1)
  print(c.to_bytes().hex(), " ", before.to_bytes().hex())
  c.set_int64_be(4, -1)
  c.set_int64_le(0, 3)
  print(c.to_bytes().hex())

  // In a field, and in a list of lists; a copy keeps what it had.
  var o = Out()
  o.both(66_051)
  let kept = o
  o.both(1)
  o.bytes.set_int16_be(0, 0)
  print(o.bytes.to_bytes().hex(), " ", kept.bytes.to_bytes().hex())
  var rows: List[List[Byte]] = [[], [9]]
  rows[1].push_int16_be(1)
  rows[0].push_int64_le(1)
  print(rows[1].to_bytes().hex(), " ", rows[0].to_bytes().hex())

  // Many, from every length: the room grows at any place.
  var wrong = 0
  for first in 0..9 {
    var many: List[Byte] = []
    for _ in 0..first {
      many.push(1)
    }
    for i in 0..1_000 {
      many.push_int64_le(i * 1_000_003)
    }
    let all = many.to_bytes()
    for i in 0..1_000 {
      if all.int64_le(first + 8 * i) != i * 1_000_003 {
        wrong += 1
      }
    }
  }
  print("wrong: {wrong}")
}
"#,
    );
    assert_eq!(
        out,
        "\
012c2c01fffffffefeffffff112210f47de98115eb7e16820bef\
ddee\n300 300 -2 4294967294\n1234567890123456789 -1234567890123456789\n\
80000080ffffffff8000000000000080ffffffffffffffff\n\
010202010000000101000000 070707070707070707070707\n\
0300000000000000ffffffff\n\
00000100000102030100000000000001 0302010000010203\n\
090001 0100000000000000\nwrong: 0\n"
    );
}

#[test]
fn what_does_not_fit_stops_the_program() {
    for (call, message) in [
        ("push_int16_be(65_536)", "65536 doesn't fit in 2 bytes"),
        ("push_int16_le(-32_769)", "-32769 doesn't fit in 2 bytes"),
        (
            "push_int32_le(4_294_967_296)",
            "4294967296 doesn't fit in 4 bytes",
        ),
        (
            "set_int32_be(0, -2_147_483_649)",
            "-2147483649 doesn't fit in 4 bytes",
        ),
        (
            "set_int64_le(0, 1)",
            "byte index out of bounds: writing 8 bytes from index 0, but the list has 4 bytes (indexes 0 to 3)",
        ),
        (
            "set_int16_be(-1, 1)",
            "byte index out of bounds: writing 2 bytes from index -1, but the list has 4 bytes (indexes 0 to 3)",
        ),
        (
            "set_int16_be(3, 1)",
            "byte index out of bounds: writing 2 bytes from index 3, but the list has 4 bytes (indexes 0 to 3)",
        ),
    ] {
        let program = format!(
            "fn main() {{\n  var out: List[Byte] = [1, 2, 3, 4]\n  out.{call}\n  print(out.len())\n}}\n"
        );
        let out = run("fit", &program);
        assert!(out.contains(message), "{call}: {out}");
    }
    let empty = run(
        "empty",
        "fn main() {\n  var out: List[Byte] = []\n  out.set_int16_le(0, 1)\n  print(out.len())\n}\n",
    );
    assert!(empty.contains("but the list is empty"), "{empty}");
}

//! gzip.compress and gzip.decompress: standard gzip that the system's own
//! gunzip reads (and gzip files it reads back), exact round trips for
//! awkward sizes and data, the same bytes for the same input, and clear
//! failures for data that isn't gzip or is damaged. Compiled with LLVM and
//! with BinX's own code generator.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-gzip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn run(dir: &Path, main: &str, llvm: bool) -> String {
    fs::write(dir.join("main.bx"), main).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.args(["run", "main.bx"]).current_dir(dir);
    if !llvm {
        c.env("BINX_LLVM", "0");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    String::from_utf8_lossy(&o.stdout).to_string()
}

const ROUND_TRIPS: &str = r#"import crypto
import gzip

fn check(name: String, data: Bytes) {
  for level in [-3, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12] {
    let z = gzip.compress_level(data, level)
    let back = gzip.decompress(z) ?? panic("{name}, level {level}: can't decompress")
    if back != data {
      panic("{name}, level {level}: different after a round trip")
    }
  }
  print("{name}: ok")
}

fn main() {
  check("empty", "".to_bytes())
  check("random 300 KB", crypto.random_bytes(300_000))
  var same = ""
  while same.len() < 400_000 {
    same = same + "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  }
  check("one byte repeated", same.to_bytes())
  var all: List[Int] = []
  for k in 0..70000 {
    all.push(k * 31 % 256)
  }
  check("every byte value", Bytes.from_list(all) ?? panic("bytes"))
  for size in [1, 2, 3, 4, 257, 258, 259, 32767, 32768, 32769, 65535, 65536, 65537] {
    var t = ""
    var i = 0
    while t.len() < size {
      t = t + "{i % 13}{i * i % 97},"
      i += 1
    }
    check("text {size}", t.to_bytes().slice(0, size))
    check("random {size}", crypto.random_bytes(size))
  }

  // Noise around a few values, which copies hardly help, then text, then
  // noise that comes again exactly as far back as a copy can reach.
  var mixed: List[Int] = []
  var seed = 7
  for k in 0..250_000 {
    seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648
    let noise = (seed >> 16) % 7 * ((seed >> 20) % 3)
    mixed.push(if k < 90_000 { noise } else if k < 150_000 { k / 9 % 90 } else { k < 183_000 ? seed >> 23 : mixed[k - 32_768] })
  }
  check("mixed", Bytes.from_list(mixed) ?? panic("bytes"))

  // Each value 1.6 times as common as the one before, shuffled: the ideal
  // codes would be longer than the 15 bits deflate allows.
  var steep: List[Int] = []
  var count = 1
  var next = 1
  for v in 0..20 {
    for _k in 0..count {
      steep.push(v * 11)
    }
    let sum = count + next
    count = next
    next = sum
  }
  for k in 1..steep.len() {
    seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648
    let j = (seed >> 8) % (k + 1)
    let was = steep[k]
    steep[k] = steep[j]
    steep[j] = was
  }
  check("steep", Bytes.from_list(steep) ?? panic("bytes"))
}
"#;

#[test]
fn every_kind_of_data_comes_back_exactly() {
    for llvm in [true, false] {
        let d = temp(if llvm { "trips-llvm" } else { "trips-own" });
        let out = run(&d, ROUND_TRIPS, llvm);
        assert_eq!(out.lines().count(), 32, "{out}");
        assert!(out.lines().all(|l| l.ends_with(": ok")), "{out}");
    }
}

#[test]
fn the_system_gunzip_reads_it() {
    let d = temp("system");
    let mut plain = String::new();
    for i in 0..3000 {
        plain.push_str(&format!(
            "Montreal order {}: {} items, to Quebec\n",
            i % 37,
            i * 7919 % 1000
        ));
    }
    fs::write(d.join("plain.txt"), &plain).unwrap();
    let out = run(
        &d,
        r#"import fs
import gzip

fn main() -> ! {
  let plain = fs.read_bytes("plain.txt")?
  for level in [0, 1, 6, 9] {
    fs.write_bytes("binx{level}.gz", gzip.compress_level(plain, level))?
  }
  print("ok")
}
"#,
        true,
    );
    assert_eq!(out, "ok\n");
    for level in [0, 1, 6, 9] {
        let o = Command::new("gunzip")
            .args(["-c", &format!("binx{level}.gz")])
            .current_dir(&d)
            .output()
            .unwrap();
        assert!(o.status.success(), "level {level}: {}", text(&o));
        assert_eq!(String::from_utf8_lossy(&o.stdout), plain, "level {level}");
    }
    // Level 6 is about as small as gzip's own; 0 stores.
    let six = fs::metadata(d.join("binx6.gz")).unwrap().len();
    let gzip6 = Command::new("gzip")
        .args(["-6", "-n", "-c", "plain.txt"])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(
        six as f64 <= gzip6.stdout.len() as f64 * 1.1,
        "{six} vs {}",
        gzip6.stdout.len()
    );
    assert!(fs::metadata(d.join("binx0.gz")).unwrap().len() > plain.len() as u64);
}

/// A photo's rows, as PNG filters them: small differences, noise all the
/// way. A short copy from far back costs more than the bytes it saves, so
/// weighing them makes it clearly smaller than gzip's, at every level.
#[test]
fn photos_come_out_smaller_than_gzips() {
    let d = temp("photo");
    let mut plain = Vec::new();
    let mut seed = 1u64;
    while plain.len() < 400_000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Mostly near 0, on both sides of it.
        let size = (seed as u8).trailing_ones() * 2 + (seed >> 8) as u32 % 3;
        let v = if seed >> 63 == 1 {
            -(size as i32)
        } else {
            size as i32
        };
        plain.push(v as u8);
    }
    fs::write(d.join("photo.raw"), &plain).unwrap();
    run(
        &d,
        r#"import fs
import gzip

fn main() -> ! {
  let plain = fs.read_bytes("photo.raw")?
  for level in 1..10 {
    fs.write_bytes("binx{level}.gz", gzip.compress_level(plain, level))?
  }
}
"#,
        true,
    );
    let size = |args: &[&str]| {
        let o = Command::new("gzip")
            .args(args)
            .current_dir(&d)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        o.stdout
    };
    let best = size(&["-9", "-n", "-c", "photo.raw"]).len();
    for level in 1..10 {
        let name = format!("binx{level}.gz");
        assert_eq!(size(&["-d", "-c", &name]), plain, "level {level}");
        let ours = fs::metadata(d.join(&name)).unwrap().len() as usize;
        assert!(ours * 100 < best * 97, "level {level}: {ours} vs {best}");
    }
}

/// A file with one of the three flags that mean nothing yet was unpacked as if it had none:
/// what it says may be wrong (RFC 1952, 2.3.1.2). And one that ends inside its extra field.
#[test]
fn flags_that_mean_nothing_are_refused() {
    let d = temp("flags");
    let out = run(
        &d,
        r#"import gzip

fn show(what: String, l: List[Int]) {
  let data = Bytes.from_list(l) ?? panic("bytes")
  match gzip.decompress(data) {
    ok(b) -> print("{what}: {b.to_string() ?? ""}")
    err(_) -> print("{what}: refused")
  }
}

fn main() {
  let whole = gzip.compress("Laval".to_bytes()).to_list().map(fn(b) => b)
  for flag in [0, 32, 64, 128] {
    var l: List[Int] = []
    for b in whole {
      l.push(b)
    }
    l[3] = flag
    show("flags {flag}", l)
  }
  show("cut", [31, 139, 8, 4, 0, 0, 0, 0, 0, 19, 1])
}
"#,
        true,
    );
    assert_eq!(
        out,
        "flags 0: Laval\nflags 32: refused\nflags 64: refused\nflags 128: refused\ncut: refused\n"
    );
}

#[test]
fn it_decompresses_the_systems_gzip_and_several_members() {
    let d = temp("members");
    fs::write(d.join("a.txt"), "first part, Montreal\n").unwrap();
    fs::write(d.join("b.txt"), "second part, Quebec\n").unwrap();
    let a = Command::new("gzip")
        .args(["-c", "a.txt"])
        .current_dir(&d)
        .output()
        .unwrap()
        .stdout;
    let b = Command::new("gzip")
        .args(["-c", "b.txt"])
        .current_dir(&d)
        .output()
        .unwrap()
        .stdout;
    let hex = |v: &[u8]| v.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let both = format!("{}{}", hex(&a), hex(&b));
    let out = run(
        &d,
        &format!(
            r#"import gzip

fn unhex(h: String) -> Bytes {{
  let digits = "0123456789abcdef"
  var out: List[Int] = []
  var i = 0
  while i < h.len() {{
    out.push((digits.find(h.slice(i, i + 1)) ?? 0) * 16 + (digits.find(h.slice(i + 1, i + 2)) ?? 0))
    i += 2
  }}
  Bytes.from_list(out) ?? panic("bytes")
}}

fn main() -> ! {{
  let data = gzip.decompress(unhex("{both}"))?
  print(data.to_string() ?? "not text")
}}
"#
        ),
        true,
    );
    assert_eq!(out, "first part, Montreal\nsecond part, Quebec\n\n");
}

#[test]
fn bad_data_is_a_clear_failure() {
    let d = temp("bad");
    let out = run(
        &d,
        r#"import gzip

fn kind(e: Error) -> String {
  match e.kind {
    Invalid -> "Invalid"
    _ -> "other"
  }
}

fn show(data: Bytes) {
  match gzip.decompress(data) {
    ok(_) -> print("decompressed?")
    err(e) -> print("{e.message} ({kind(e)})")
  }
}

fn main() {
  let good = gzip.compress("Montreal, Quebec, Laval, Gatineau, Sherbrooke".to_bytes())
  show("not gzip at all".to_bytes())
  show("".to_bytes())
  show(good.slice(0, good.len() - 6))
  // A changed byte in the checksum.
  var bytes: List[Int] = []
  for i in 0..good.len() {
    bytes.push(if i == good.len() - 6 { (good.byte(i) + 1) % 256 } else { good.byte(i) })
  }
  show(Bytes.from_list(bytes) ?? panic("bytes"))
}
"#,
        true,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "it is not gzip data (Invalid)");
    assert_eq!(lines[1], "it is not gzip data (Invalid)");
    assert!(
        lines[2].starts_with("could not decompress: ") && lines[2].ends_with("(Invalid)"),
        "{out}"
    );
    assert_eq!(
        lines[3],
        "could not decompress: its checksum doesn't match: the data is damaged (Invalid)"
    );
}

#[test]
fn the_same_data_always_gives_the_same_bytes() {
    let d = temp("same");
    let out = run(
        &d,
        r#"import gzip

fn main() {
  let a = gzip.compress("the same text, twice over, the same text".to_bytes())
  let b = gzip.compress("the same text, twice over, the same text".to_bytes())
  print(a == b)
  print(a.hex().slice(0, 20))
}
"#,
        true,
    );
    // No time and no name in the header.
    assert_eq!(out, "true\n1f8b08000000000000ff\n");
}

#[test]
fn the_docs_describe_it() {
    let docs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/stdlib.md")).unwrap();
    for f in [
        "gzip.compress(data)",
        "gzip.compress_level(data, level)",
        "gzip.decompress(data)",
    ] {
        assert!(docs.contains(f), "docs/stdlib.md doesn't mention {f}");
    }
}

/// `fs.read_raw` and `fs.open_raw` give a gzip file as it is on the disk;
/// everything else unpacks it.
#[test]
fn a_gzip_file_can_be_read_still_packed() {
    let dir = temp("raw");
    let src = r#"import fs
import gzip

fn main() -> ! {
  let packed = gzip.compress("Montreal, 42 orders".to_bytes())
  fs.write_bytes("orders.gz", packed)
  print("{fs.read_raw("orders.gz") == packed} {fs.read("orders.gz")}")

  let f = fs.open_raw("orders.gz")
  let start = f.read_block(2)
  match start {
    some(first) -> print(first.hex())
    none -> print("empty")
  }
  f.seek(0)
  let whole = f.read_block(1_000_000)
  match whole {
    some(all) -> print(all == packed)
    none -> print("empty")
  }
  f.close()

  fs.write("plain.txt", "allo")
  print(fs.read_raw("plain.txt").to_string() ?? "?")
  fs.read_raw("nothing.gz") catch e {
    print(e.message)
    return
  }
}
"#;
    for llvm in [true, false] {
        let out = run(&dir, src, llvm);
        assert!(
            out.starts_with("true Montreal, 42 orders\n1f8b\ntrue\nallo\ncould not open \"nothing.gz\": no such file"),
            "{out}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// gzip.deflate, gzip.inflate, gzip.crc32 and gzip.crc32c: values other
/// programs give (zlib's packed "Hello", the check values every CRC-32 and
/// CRC-32C is tested with, RFC 3720's 32 zeros),
/// round trips, damaged data and the limit.
#[test]
fn the_pieces_by_themselves() {
    let dir = temp("pieces");
    let src = r#"import crypto
import gzip

fn try_it(data: List[Int], max: Int) -> String {
  let out = gzip.inflate(Bytes.from_list(data) ?? "".to_bytes(), max) catch e {
    return "{e.message} {e.fields["too_large"] ?? "no"}"
  }
  out.to_string() ?? "?"
}

fn main() -> ! {
  let hello = [0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00]
  print(try_it(hello, 5))
  print(try_it(hello, 4))
  print(try_it(hello.slice(0, 4), 100))
  print(try_it([0xff, 0xff], 100))
  print(try_it([], 100))

  print(gzip.crc32("123456789".to_bytes(), 0))
  print(gzip.crc32("56789".to_bytes(), gzip.crc32("1234".to_bytes(), 0)))
  print(gzip.crc32c("123456789".to_bytes(), 0))
  print(gzip.crc32c("56789".to_bytes(), gzip.crc32c("1234".to_bytes(), 0)))
  print(gzip.crc32c("".to_bytes(), 7))
  let zeros: List[Byte] = List.filled(32, 0)
  print(gzip.crc32c(zeros.to_bytes(), 0))

  let noise = crypto.random_bytes(300_000)
  for data in ["".to_bytes(), "a".to_bytes(), noise + noise] {
    for level in [-1, 0, 1, 6, 9, 10] {
      if gzip.inflate(gzip.deflate(data, level), data.len())? != data {
        panic("{data.len()} bytes, level {level}: different after a round trip")
      }
    }
  }
  print("round trips: ok")
  let _ = gzip.inflate(noise, -1)?
}
"#;
    for llvm in [true, false] {
        fs::write(dir.join("main.bx"), src).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(&dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "Hello\n\
             it unpacks to more than 4 bytes yes\n\
             could not decompress: the file ends too early (it is truncated) no\n\
             could not decompress: a block has an invalid type no\n\
             could not decompress: the file ends too early (it is truncated) no\n\
             3421780262\n3421780262\n3808858755\n3808858755\n7\n2324772522\nround trips: ok\n",
            "{}",
            text(&o)
        );
        assert!(text(&o).contains("the limit can't be negative, got -1"));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// `gzip.writer`: one ordinary gzip in pieces of any size, that the system's
/// gunzip reads; what was flushed can be unpacked already; and a function
/// that fails, or a write after the end, is a failure.
#[test]
fn a_writer_gives_one_gzip_in_pieces() {
    let dir = temp("writer");
    let src = r#"import crypto
import fs
import gzip

fn full(_piece: Bytes) -> ! {
  return Unavailable("the disk is full")
}

fn main() -> ! {
  var text = ""
  for i in 0..20_000 {
    text += "order {i} from Laval, {i * 7919 % 1000} cents\n"
  }
  let data = text.to_bytes() + crypto.random_bytes(50_000)
  for level in [0, 1, 6, 9] {
    for step in [1_000, 70_000, 2_000_000] {
      let file = fs.create("out.gz")
      var out = gzip.writer(file.write_block)
      out.level = level
      out.part = 40_000
      var at = 0
      while at < data.len() {
        let end = at + step < data.len() ? at + step : data.len()
        out.write(data.slice(at, end))
        at = end
      }
      out.finish()
      out.finish()
      file.close()
      if gzip.decompress(fs.read_raw("out.gz")) != data {
        panic("level {level}, step {step}: different after a round trip")
      }
      let whole = gzip.compress_level(data, level).len()
      if fs.read_raw("out.gz").len() > whole + whole / 20 {
        panic("level {level}, step {step}: too large")
      }
    }
  }
  print("round trips: ok")

  // Nothing at all is a gzip too, and nobody writes after the end.
  let empty = fs.create("empty.gz")
  var none_yet = gzip.writer(empty.write_block)
  none_yet.flush()
  none_yet.finish()
  empty.close()
  print("empty: {gzip.decompress(fs.read_raw("empty.gz")).len()}")
  none_yet.write_text("late") catch e {
    print(e.message)
  }

  // After a flush, what was written is there, though the end isn't.
  let live = fs.create("live.gz")
  var out = gzip.writer(live.write_block)
  out.write_text("first line\n")
  out.flush()
  out.flush()
  live.flush()
  let sent = fs.read_raw("live.gz")
  let cut = gzip.decompress(sent) catch e {
    print("{sent.len() > 10} {e.message}")
    "".to_bytes()
  }
  print("{cut.len()}")
  out.finish()
  live.close()
  print(gzip.decompress(fs.read_raw("live.gz")).to_string() ?? "?")

  var lost = gzip.writer(full)
  lost.write_text("a little: it waits")
  lost.finish() catch Unavailable(e) {
    print(e.message)
  }

  // Parts made apart, one after the other.
  let half = data.len() / 2
  let parts = gzip.deflate_part(data, 0, half, 6, false) + gzip.deflate_part(data, half, data.len(), 6, true)
  print("parts: {gzip.inflate(parts, data.len()) == data}")
  let _ = gzip.deflate_part(data, 5, 4, 6, true)
}
"#;
    for llvm in [true, false] {
        fs::write(dir.join("main.bx"), src).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["run", "main.bx"]).current_dir(&dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        assert_eq!(
            out,
            "round trips: ok\nempty: 0\n\
             this gzip is finished: nothing can be written after finish()\n\
             true could not decompress: the file ends too early (it is truncated)\n0\n\
             first line\n\nthe disk is full\nparts: true\n",
            "{}",
            text(&o)
        );
        assert!(
            text(&o).contains("there is no part from 5 to 4"),
            "{}",
            text(&o)
        );
        let ok = Command::new("gunzip")
            .args(["-t", "out.gz", "live.gz", "empty.gz"])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(ok.success());
    }
    let _ = fs::remove_dir_all(&dir);
}

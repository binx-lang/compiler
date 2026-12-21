//! `binx protoc`: code from .proto files that writes exactly the bytes
//! Google's protoc writes, and reads them back.
//!
//! tests/protoc/ has .proto files, the bytes protoc wrote for a message of
//! each (make.sh), a copy of the protobuf package's wire format
//! (protobuf.bx, the same as binx-packages/protobuf's), and check.bx, which
//! builds the same messages in BinX and compares.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binx() -> Command {
    Command::new(env!("CARGO_BIN_EXE_binx"))
}

/// A new empty folder: tests run at the same time, each in its own.
fn temp(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("binx-protoc-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protoc")
}

#[test]
fn generated_code_matches_protoc_byte_for_byte() {
    let out = temp("gen");
    let r = binx()
        .args(["protoc", "shop.proto", "all.proto", "old.proto", "-o"])
        .arg(&out)
        .current_dir(src())
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let said = String::from_utf8_lossy(&r.stdout);
    for f in [
        "shop_pb.bx",
        "all_pb.bx",
        "old_pb.bx",
        "common_pb.bx",
        "timestamp_pb.bx",
    ] {
        assert!(out.join(f).is_file(), "{f} not written:\n{said}");
        assert!(said.contains(f), "{said}");
    }
    for f in [
        "check.bx",
        "protobuf.bx",
        "shop_order.bin",
        "all_full.bin",
        "old_box.bin",
    ] {
        fs::copy(src().join(f), out.join(f)).unwrap();
    }
    let want = fs::read_to_string(src().join("check.out")).unwrap();
    for llvm in ["1", "0"] {
        let r = binx()
            .args(["run", "check.bx"])
            .env("BINX_LLVM", llvm)
            .current_dir(&out)
            .output()
            .unwrap();
        let got = String::from_utf8_lossy(&r.stdout);
        assert!(
            r.status.success(),
            "{got}{}",
            String::from_utf8_lossy(&r.stderr)
        );
        assert_eq!(got, want, "BINX_LLVM={llvm}");
        assert!(!got.contains("DIFFERENT"));
    }
    // Generated code is already formatted.
    let r = binx().args(["fmt", "--check"]).arg(&out).output().unwrap();
    assert!(
        r.status.success(),
        "{}{}",
        String::from_utf8_lossy(&r.stdout),
        String::from_utf8_lossy(&r.stderr)
    );
    let _ = fs::remove_dir_all(&out);
}

/// The copy of the wire format used here is the package's own, when the
/// package is checked out next to the compiler.
#[test]
fn the_wire_format_copy_is_the_packages() {
    let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../protobuf/protobuf.bx");
    if let Ok(theirs) = fs::read_to_string(&pkg) {
        let ours = fs::read_to_string(src().join("protobuf.bx")).unwrap();
        assert!(
            ours == theirs,
            "tests/protoc/protobuf.bx differs from {}: copy it again",
            pkg.display()
        );
    }
}

/// Writes `files` (name, text) to a folder and runs `binx protoc` on the first.
fn protoc(files: &[(&str, &str)]) -> (bool, String, PathBuf) {
    let d = temp("case");
    for (n, t) in files {
        let p = d.join(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, t).unwrap();
    }
    let r = binx()
        .args(["protoc", files[0].0, "-o", "out"])
        .current_dir(&d)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&r.stdout),
        String::from_utf8_lossy(&r.stderr)
    );
    (r.status.success(), text, d)
}

#[test]
fn broken_proto_files_say_what_and_where() {
    let cases: &[(&str, &str)] = &[
        ("syntax = \"proto4\";", "a.proto:1:10: unknown syntax \"proto4\""),
        ("edition = \"2023\";", "editions (`edition = \"2023\"`) aren't supported yet"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 0; }", "a.proto:2:23: field numbers are 1 to 536870911, not 0"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 19500; }", "kept for protobuf itself"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 1; string y = 1; }", "`y` and `x` both have the number 1"),
        ("syntax = \"proto3\";\nmessage A { Missing m = 1; }", "a.proto:2: unknown type `Missing`"),
        ("syntax = \"proto3\";\nmessage A { required int32 x = 1; }", "proto3 has no `required` fields"),
        ("syntax = \"proto2\";\nmessage A { int32 x = 1; }", "proto2 fields need a label"),
        ("syntax = \"proto3\";\nenum E { A = 1; }", "the first value must be 0"),
        ("syntax = \"proto3\";\nenum E { A = 0; B = 0; }", "add `option allow_alias = true;`"),
        ("syntax = \"proto3\";\nmessage A { map<float, int32> m = 1; }", "a map's key is a whole number, a bool or a string"),
        ("syntax = \"proto3\";\nmessage A { map<bool, int32> m = 1; }", "maps with bool keys aren't supported yet"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 1 [default = 3]; }", "proto3 has no `default` values"),
        ("syntax = \"proto3\";\nmessage A { optional group G = 1 {} }", "proto3 has no groups"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 1 [packed = true]; }", "only repeated fields can be packed"),
        ("syntax = \"proto3\";\nmessage A { string s = 1 [default = \"x]; }", "a string that never ends"),
        ("syntax = \"proto3\";\n/* never closed", "a /* comment that never ends"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 1; ", "message A has no closing `}`"),
        ("syntax = \"proto3\";\nimport \"nowhere.proto\";", "cannot find the import \"nowhere.proto\""),
        ("syntax = \"proto3\";\nmessage A {} message B {} message A {}", "would both be called `A`"),
        ("syntax = \"proto3\";\nmessage A { message B {} } message AB {}", "would both be called `AB`"),
        ("syntax = \"proto3\";\nservice S { rpc Do(Missing) returns (Missing); }", "S.Do uses `Missing`, which isn't a message"),
        ("syntax = \"proto3\";\nwhat A {}", "unexpected `what`"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 99999999999999999999; }", "is too big"),
        ("syntax = \"proto3\";\nmessage A { int32 x = 1abc; }", "a number with letters straight after it"),
        ("syntax = \"proto2\";\nmessage A { optional int32 x = 1 [default = \"a\"]; }", "the default of x isn't a valid value"),
        ("syntax = \"proto2\";\nenum E { A = 1; }\nmessage M { optional E e = 1 [default = B]; }", "the default of e isn't a valid value"),
    ];
    for (text, want) in cases {
        let (ok, said, d) = protoc(&[("a.proto", text)]);
        assert!(!ok, "{text}: no error");
        assert!(said.contains(want), "{text}:\nwant {want}\ngot  {said}");
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn every_kind_of_declaration_is_read() {
    // Options, reserved names, extensions, nested oneofs, aliases, escapes,
    // services with streams and option blocks, imports from folders.
    let (ok, said, d) = protoc(&[
        (
            "shop/a.proto",
            r#"// Comments of /* both */ kinds.
syntax = "proto2";
package shop.v1;
option java_package = "com.example";
option (my.ext).deep = { a: 1 b { c: "{}" } };
import public "shop/b.proto";
import weak "shop/b.proto";

enum Kind {
  option allow_alias = true;
  KIND_ONE = 1;
  KIND_UNO = 1 [deprecated = true];
  KIND_TWO = 2;
  reserved 5 to 9, 20;
  reserved "OLD";
}

message A {
  option deprecated = true;
  reserved 3, 4 to 6;
  reserved "gone";
  extensions 100 to 199;
  optional string text = 1 [default = "tab\there \x41\101é\"q\" 'x'", json_name = "t"];
  optional bytes raw = 2 [default = "\001\377"];
  optional double big = 7 [default = inf];
  optional double small = 8 [default = -inf];
  optional double odd = 9 [default = nan];
  optional float f = 10 [default = 2];
  optional int64 h = 11 [default = 0x1F];
  optional int64 neg = 12 [default = -0x10];
  optional uint64 top = 13 [default = 18446744073709551615];
  optional Kind kind = 14 [default = KIND_TWO];
  optional bool yes = 15 [default = false];
  optional int32 oct = 16 [default = 017];
  repeated .shop.v1.B bs = 17;
  oneof choice {
    B.Inner inner = 18;
    int32 n = 19;
  }
  optional sfixed64 sf = 20 [default = -1];
  optional float e = 21 [default = 1e3];
  optional string adjacent = 22 [default = "a" "b"];
  extend B { optional int32 more = 100; }
  ;
}

extend B { optional int32 other = 101; }

service Shop {
  option deprecated = true;
  rpc Get(A) returns (B);
  rpc Stream(stream A) returns (stream B) { option deprecated = true; };
  ;
}
"#,
        ),
        (
            "shop/b.proto",
            "syntax = \"proto2\";\npackage shop.v1;\nmessage B { message Inner { optional int32 x = 1; } extensions 100 to 200; }\n",
        ),
    ]);
    assert!(ok, "{said}");
    let a = fs::read_to_string(d.join("out/a_pb.bx")).unwrap();
    for want in [
        "\"tab\\there AAé\\\"q\\\" 'x'\"",
        "(Bytes.from_list([1, 255]) ?? \"\".to_bytes())",
        "math.float_from_bits(9218868437227405312)",
        "math.float_from_bits(-4503599627370496)",
        "math.float_from_bits(9221120237041090560)",
        "self.f ?? 2.0",
        "self.h ?? 31",
        "self.neg ?? -16",
        "self.top ?? -1",
        "self.kind ?? KindTwo",
        "self.oct ?? 15",
        "self.adjacent ?? \"ab\"",
        "import b_pb",
        "b_pb.BInner",
        "enum AChoice",
    ] {
        assert!(a.contains(want), "{want} not in:\n{a}");
    }
    // And it compiles and gives each default.
    let out = d.join("out");
    fs::copy(src().join("protobuf.bx"), out.join("protobuf.bx")).unwrap();
    fs::write(
        out.join("m.bx"),
        "import a_pb\n\nfn main() {\n  let a = a_pb.A()\n  print(\"{a.get_text()} {a.get_raw().hex()} {a.get_big()} {a.get_small()} {a.get_odd()} {a.get_oct()} {a.get_kind().number()} {a.get_adjacent()} {a.get_top()} {a.encode().len()}\")\n}\n",
    )
    .unwrap();
    let r = binx()
        .args(["run", "m.bx"])
        .current_dir(&out)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert_eq!(
        String::from_utf8_lossy(&r.stdout),
        "tab\there AAé\"q\" 'x' 01ff inf -inf NaN 15 2 ab -1 0\n"
    );
    let _ = fs::remove_dir_all(d);
}

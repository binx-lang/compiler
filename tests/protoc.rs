//! `binx protoc`: code from .proto files that writes exactly the bytes
//! Google's protoc writes, and reads them back.
//!
//! tests/protoc/ has .proto files, the bytes protoc wrote for a message of
//! each (make.sh), a copy of the protobuf package's wire format
//! (protobuf.bx, the same as binx-packages/protobuf's), and check.bx, which
//! builds the same messages in BinX and compares.

mod ports;
use ports::free_port;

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

/// The packages generated code imports, next to it: protobuf, and all the
/// files of grpc for files with services.
fn packages_into(dir: &Path) {
    fs::copy(src().join("protobuf.bx"), dir.join("protobuf.bx")).unwrap();
    for f in bx_files(&src().join("grpc")) {
        let to = dir.join(&f);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(src().join("grpc").join(&f), to).unwrap();
    }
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
    for f in ["check.bx", "shop_order.bin", "all_full.bin", "old_box.bin"] {
        fs::copy(src().join(f), out.join(f)).unwrap();
    }
    packages_into(&out);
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

/// File `name` of the package checked out next to the compiler, as published:
/// at origin/main, not as it is in the folder, where unfinished work may be.
/// None where the package isn't there (GitHub's machines, most computers).
fn published(package: &str, name: &str) -> Option<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(package);
    let o = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["show", &format!("origin/main:{name}")])
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The `.bx` files under `dir`, by their paths from there.
fn bx_files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else if path.extension().is_some_and(|e| e == "bx") {
                let name = path.strip_prefix(dir).unwrap();
                found.push(name.to_string_lossy().into_owned());
            }
        }
    }
    found.sort();
    found
}

/// The copies of the protobuf and grpc packages used here are the published
/// ones, so these tests run what users get.
#[test]
fn the_copies_are_the_published_packages() {
    let mut all = vec![(
        "protobuf",
        "protobuf.bx".to_string(),
        "protobuf.bx".to_string(),
    )];
    for name in bx_files(&src().join("grpc")) {
        all.push(("grpc", name.clone(), format!("grpc/{name}")));
    }
    assert!(all.len() > 20, "the files of grpc: {all:?}");
    for (package, name, copy) in all {
        if let Some(theirs) = published(package, &name) {
            let ours = fs::read_to_string(src().join(&copy)).unwrap();
            assert!(
                ours == theirs,
                "tests/protoc/{copy} differs from the published {package} package: copy it again"
            );
        }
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
        // A number or a name that was used once, and another message would be read as something else.
        ("syntax = \"proto3\";\nmessage A { reserved 2, 5 to 7; string s = 7; }", "a.proto:2: `s` has the number 7, which is reserved in A"),
        ("syntax = \"proto3\";\nmessage A { reserved \"s\"; string s = 7; }", "a.proto:2: `s` is a reserved name in A"),
        ("syntax = \"proto3\";\nenum E { A = 0; B = 8; reserved 8 to max; }", "a.proto:2:17: `B` has the number 8, which is reserved in E"),
        ("syntax = \"proto3\";\nenum E { reserved \"B\"; A = 0; B = 8; }", "a.proto:2:31: `B` is a reserved name in E"),
        ("syntax = \"proto2\";\nmessage A { extensions 100 to 199; optional int32 s = 100; }", "`s` has the number 100, which is kept for extensions in A"),
        // One name for two things.
        ("syntax = \"proto3\";\nmessage A { int32 s = 1; string s = 2; }", "a.proto:2:33: `s` is already the name of a field here"),
        ("syntax = \"proto3\";\nmessage A { int32 s = 1; oneof p { string s = 2; } }", "a.proto:2:43: `s` is already the name of a field here"),
        ("syntax = \"proto3\";\nmessage A { int32 s = 1; oneof s { string t = 2; } }", "`s` is already the name of a field here"),
        ("syntax = \"proto3\";\nmessage A { int32 s = 1; map<string, int32> s = 2; }", "`s` is already the name of a field here"),
        ("syntax = \"proto3\";\nmessage A { A Status = 1; enum Status { Z = 0; } }", "a.proto:2:32: `Status` is already the name of a field here"),
        ("syntax = \"proto2\";\nmessage A { optional int32 g = 1; optional group G = 2 {} }", "`g` is already the name of a field here"),
        ("syntax = \"proto3\";\nenum E { Z = 0; }\nenum F { Z = 0; }", "a.proto:3:10: `Z` is already the name of a value of an enum here (an enum's values have"),
        ("syntax = \"proto3\";\nmessage A { int32 fooBar = 1; int32 foo_bar = 2; }", "`foo_bar` and `fooBar` are both called `fooBar` in JSON"),
        // Defaults that the type can't hold.
        ("syntax = \"proto2\";\nmessage A { optional int32 d = 1 [default = 2147483648]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional sint32 d = 1 [default = -2147483649]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional uint32 d = 1 [default = -1]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional fixed32 d = 1 [default = 4294967296]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional uint64 d = 1 [default = 18446744073709551616]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional int64 d = 1 [default = 9223372036854775808]; }", "the default of d isn't a valid value"),
        ("syntax = \"proto2\";\nmessage A { optional double d = 1 [default = 089]; }", "the default of d isn't a valid value"),
    ];
    for (text, want) in cases {
        let (ok, said, d) = protoc(&[("a.proto", text)]);
        assert!(!ok, "{text}: no error");
        assert!(said.contains(want), "{text}:\nwant {want}\ngot  {said}");
        let _ = fs::remove_dir_all(d);
    }
}

/// One beyond what a float holds stopped the compiler; those in octal were read as decimal.
#[test]
fn defaults_at_the_edge() {
    let text = "syntax = \"proto2\";
message A {
  optional float a = 1 [default = 1e39];
  optional float b = 2 [default = -1e39];
  optional double c = 3 [default = 1e400];
  optional double d = 4 [default = 1e39];
  optional double e = 5 [default = 010];
  optional float f = 6 [default = -0x10];
  optional double g = 7 [default = 0.5];
  optional double h = 8 [default = 0];
  optional uint64 i = 9 [default = 18446744073709551615];
  optional int32 j = 10 [default = -2147483648];
  optional uint32 k = 11 [default = 0xffffffff];
  // The same number and name as in another message, and aliases.
  enum E { option allow_alias = true; X = 0; Y = 0; }
  enum F { Z = 0; }
  reserved 12 to 20, \"l\";
}
message B { optional int32 a = 12; enum E { X = 0; } }";
    let (ok, said, d) = protoc(&[("a.proto", text)]);
    assert!(ok, "{said}");
    let code = fs::read_to_string(d.join("out/a_pb.bx")).unwrap();
    for (field, want) in [
        ("a", "math.float_from_bits(9218868437227405312)"),
        ("b", "math.float_from_bits(-4503599627370496)"),
        ("c", "math.float_from_bits(9218868437227405312)"),
        ("d", "1e39"),
        ("e", "8.0"),
        ("f", "-16.0"),
        ("g", "0.5"),
        ("h", "0.0"),
        ("i", "-1"),
        ("j", "-2147483648"),
        ("k", "4294967295"),
    ] {
        let line = format!("    self.{field} ?? {want}\n");
        assert!(code.contains(&line), "{line}\n{code}");
    }
    let _ = fs::remove_dir_all(d);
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
option (about).deep = { a: 1 b { c: "{}" } };
import "google/protobuf/descriptor.proto";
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

message About {
  message Deep { optional int32 a = 1; optional B b = 2; }
  message B { optional string c = 1; }
  optional Deep deep = 1;
}
extend google.protobuf.FileOptions { optional About about = 50000; }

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
    packages_into(&out);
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

/// The bytes of `file_descriptor()` in generated code.
fn generated_descriptor(code: &str) -> Vec<u8> {
    let at = code
        .find("fn file_descriptor()")
        .expect("file_descriptor is written");
    let end = code[at..].find("?? \"\".to_bytes()").expect("its end") + at;
    let mut b64 = String::new();
    for part in code[at..end].split('"').skip(1).step_by(2) {
        b64.push_str(part);
    }
    // Base64, by hand: the test needs no crate.
    let abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for c in b64.chars().filter(|&c| c != '=') {
        acc = acc << 6 | abc.find(c).expect("base64") as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// The one file in a FileDescriptorSet protoc wrote.
fn set_file(set: &[u8]) -> Vec<u8> {
    assert_eq!(set[0], 0x0a, "a FileDescriptorSet's first field");
    let (mut n, mut shift, mut i) = (0usize, 0, 1);
    loop {
        let b = set[i];
        i += 1;
        n |= ((b & 0x7f) as usize) << shift;
        shift += 7;
        if b < 0x80 {
            break;
        }
    }
    assert_eq!(i + n, set.len(), "one file in the set");
    set[i..i + n].to_vec()
}

#[test]
fn descriptors_match_protoc_byte_for_byte() {
    let cases: [(&str, &[&str], &str, &str); 10] = [
        (".", &["shop.proto"], "shop_pb.bx", "shop.desc"),
        (".", &["all.proto"], "all_pb.bx", "all.desc"),
        (".", &["old.proto"], "old_pb.bx", "old.desc"),
        (".", &["shop.proto"], "common_pb.bx", "common.desc"),
        ("desc", &["desc/edge.proto"], "edge_pb.bx", "desc/edge.desc"),
        ("desc", &["desc/edge.proto"], "dep_pb.bx", "desc/dep.desc"),
        (
            "desc",
            &["desc/three.proto"],
            "three_pb.bx",
            "desc/three.desc",
        ),
        (
            "desc",
            &["desc/options.proto"],
            "options_pb.bx",
            "desc/options.desc",
        ),
        (
            "desc",
            &["desc/old_options.proto"],
            "old_options_pb.bx",
            "desc/old_options.desc",
        ),
        (
            "desc",
            &["desc/defaults.proto"],
            "defaults_pb.bx",
            "desc/defaults.desc",
        ),
    ];
    for (include, files, module, desc) in cases {
        let out = temp("desc");
        let r = binx()
            .arg("protoc")
            .args(["-I", include])
            .args(files)
            .arg("-o")
            .arg(&out)
            .current_dir(src())
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        let code = fs::read_to_string(out.join(module)).unwrap();
        let ours = generated_descriptor(&code);
        let theirs = set_file(&fs::read(src().join(desc)).unwrap());
        assert!(
            ours == theirs,
            "{module}: the descriptor differs from protoc's {desc}"
        );
    }
}

#[test]
fn services_get_a_typed_client_and_server() {
    let out = temp("svc");
    let r = binx()
        .args(["protoc", "-I", "desc", "desc/edge.proto", "-o"])
        .arg(&out)
        .current_dir(src())
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let code = fs::read_to_string(out.join("edge_pb.bx")).unwrap();
    for want in [
        "import grpc\n",
        // The client: one method each, by kind.
        "type EdgesClient {",
        "fn with_timeout(self, ms: Int) -> EdgesClient {",
        "fn get(self, request: Box) -> Box! {",
        "decode_box(self.call.call(\"/edge.v1.Edges/Get\", request.encode())?)",
        "fn up(self) -> EdgesUpStream! {",
        "fn down(self, request: Box) -> EdgesDownStream! {",
        "fn both(self) -> EdgesBothStream! {",
        "fn edges_client(c: grpc.Client) -> EdgesClient {",
        "fn close_and_receive(self) -> Box! {",
        "fn receive(self) -> Box?! {",
        // The server: a function per method, and their streams.
        "type EdgesServer {",
        "get: fn(grpc.Context, Box) -> Box!",
        "up: fn(EdgesUpServerStream) -> Box!",
        "down: fn(grpc.Context, Box, EdgesDownServerStream) -> !",
        "both: fn(EdgesBothServerStream) -> !",
        "fn add_edges(s: grpc.Server, h: EdgesServer) -> grpc.Server {",
        ".unary(\"/edge.v1.Edges/Get\"",
        ".stream(\"/edge.v1.Edges/Both\"",
        "type EdgesDownServerStream {",
        "fn file_descriptor() -> Bytes {",
    ] {
        assert!(code.contains(want), "edge_pb.bx lacks `{want}`:\n{code}");
    }
    // No service, no grpc import; a file of only services needs no protobuf.
    let dep = fs::read_to_string(out.join("dep_pb.bx")).unwrap();
    assert!(!dep.contains("import grpc"), "{dep}");
    let (ok, said, dir) = protoc(&[
        (
            "only.proto",
            "syntax = \"proto3\";\nimport \"m.proto\";\nservice S { rpc Do(M) returns (M); }\n",
        ),
        ("m.proto", "syntax = \"proto3\";\nmessage M {}\n"),
    ]);
    assert!(ok, "{said}");
    let only = fs::read_to_string(dir.join("out/only_pb.bx")).unwrap();
    assert!(!only.contains("import protobuf"), "{only}");
}

#[test]
fn service_names_that_clash_are_refused() {
    for (proto, want) in [
        (
            "syntax = \"proto3\";\nmessage M {}\nservice S { rpc WithTimeout(M) returns (M); }\n",
            "method S.WithTimeout would be `with_timeout`, which the generated client uses for its settings",
        ),
        (
            "syntax = \"proto3\";\nmessage M {}\nservice S { rpc GetX(M) returns (M); rpc get_x(M) returns (M); }\n",
            "two methods of S would both be `get_x` in BinX",
        ),
        (
            "syntax = \"proto3\";\nmessage SClient {}\nservice S { rpc Do(SClient) returns (SClient); }\n",
            "would both be called `SClient`",
        ),
    ] {
        let (ok, said, _) = protoc(&[("x.proto", proto)]);
        assert!(!ok, "{proto} was accepted");
        assert!(said.contains(want), "{said}");
    }
}

#[test]
fn a_typed_client_calls_a_typed_server() {
    let out = temp("rpc");
    let r = binx()
        .args(["protoc", "-I", "desc", "desc/edge.proto", "-o"])
        .arg(&out)
        .current_dir(src())
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    packages_into(&out);
    fs::copy(src().join("rpc.bx"), out.join("rpc.bx")).unwrap();
    let want = fs::read_to_string(src().join("rpc.out")).unwrap();
    for llvm in ["1", "0"] {
        let port = free_port().to_string();
        let r = binx()
            .args(["run", "rpc.bx", &port])
            .env("BINX_LLVM", llvm)
            .current_dir(&out)
            .output()
            .unwrap();
        // (A busy computer also says that it's still compiling, on stderr.)
        let text = String::from_utf8_lossy(&r.stdout);
        let wrong = String::from_utf8_lossy(&r.stderr);
        assert!(r.status.success(), "BINX_LLVM={llvm}:\n{text}{wrong}");
        assert_eq!(text, want, "BINX_LLVM={llvm}");
    }
}

/// A message or an enum named like a type or a word of BinX gets a `_`: the
/// file used to be written with a `type Int` that doesn't compile.
#[test]
fn names_that_binx_uses_get_an_underscore() {
    let names = [
        "Int", "Float", "Decimal", "Bool", "String", "Bytes", "List", "Map", "Channel", "Received",
        "Json", "Error", "Process", "match",
    ];
    let mut common = String::from("syntax = \"proto3\";\npackage common;\n");
    let mut main = String::from(
        "syntax = \"proto3\";\npackage shop;\nimport \"common.proto\";\nenum List { LIST_NONE = 0; LIST_LONG = 1; }\nmessage Order { common.Int count = 1; common.Error error = 2; List list = 3; Bytes raw = 4;\n  message Bytes { oneof data { int32 size = 1; common.match other = 2; } } }\n",
    );
    for n in names {
        common +=
            &format!("message {n} {{ int32 id = 1; {n} next = 2; repeated {n} more = 3; }}\n");
    }
    main += "message Error { string text = 1; }\n";
    let (ok, said, d) = protoc(&[("shop.proto", &main), ("common.proto", &common)]);
    assert!(ok, "{said}");
    let out = d.join("out");
    packages_into(&out);
    fs::write(
        out.join("app.bx"),
        "import common_pb
import shop_pb

fn main() -> ! {
  let order = shop_pb.Order(
    count: some_int(4),
    error: common_pb.Error_(id: 5),
    list: shop_pb.ListLong,
    raw: shop_pb.OrderBytes(data: shop_pb.OrderBytesDataOther(common_pb.match_(id: 6)))
  )
  let back = shop_pb.decode_order(order.encode())
  let count = back.count ?? common_pb.Int_()
  let next = count.next ?? common_pb.Int_()
  let error = back.error ?? common_pb.Error_()
  print(\"{count.id} {next.id} {error.id} {back.list.number()}\")
  print(shop_pb.Error_(text: \"no\").encode().hex())
}

fn some_int(n: Int) -> common_pb.Int_ {
  common_pb.Int_(id: n, next: common_pb.Int_(id: n * 10))
}
",
    )
    .unwrap();
    let r = binx()
        .args(["run", "app.bx"])
        .current_dir(&out)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&r.stdout),
        "4 40 5 1\n0a026e6f\n",
        "{}",
        String::from_utf8_lossy(&r.stderr)
    );
    // `Int` and `Int_` would both be `Int_`.
    let clash = "syntax = \"proto3\";\nmessage Int {}\nmessage Int_ {}\n";
    let (ok, said, _) = protoc(&[("x.proto", clash)]);
    assert!(
        !ok && said.contains("would both be called `Int_` in BinX"),
        "{said}"
    );
}

/// Right files gave code that doesn't compile: a method called like a word or a function of
/// BinX, or like a name that the written code uses itself, a message called `Failed`, and a
/// default that is no number.
#[test]
fn methods_and_defaults_with_names_of_their_own() {
    let methods = [
        "Print", "Panic", "Assert", "Dump", "Channel", "Select", "Where", "Is", "Const", "Match",
        "C", "B", "S", "St", "H", "Out",
    ];
    let mut shop = String::from(
        "syntax = \"proto3\";\npackage shop;\nmessage Doc { string text = 1; int32 select = 2; int32 where = 3; }\nmessage Failed { string why = 1; }\nmessage is { int32 n = 1; }\nservice Shop {\n  rpc Up(stream Doc) returns (Failed);\n",
    );
    for m in methods {
        shop +=
            &format!("  rpc {m}(Doc) returns (Doc);\n  rpc Each{m}(Doc) returns (stream Doc);\n");
    }
    shop += "}\n";
    let odd = "syntax = \"proto2\";\nmessage Odd { optional double x = 1 [default = -nan]; optional double y = 2 [default = nan]; }\n";
    shop = shop.replacen("message Doc", "import \"odd.proto\";\nmessage Doc", 1);
    let (ok, said, d) = protoc(&[("shop.proto", &shop), ("odd.proto", odd)]);
    assert!(ok, "{said}");
    let ran = run_app(
        &d,
        "import odd_pb
import shop_pb

fn main() {
  let doc = shop_pb.Doc(text: \"roof\", select: 4, where: 5)
  print(\"{doc.select} {doc.where} {shop_pb.is_(n: 3).n} {shop_pb.Failed_(why: \"no\").why}\")
  let odd = odd_pb.Odd()
  print(\"{odd.get_x().is_nan()} {odd.get_y().is_nan()}\")
}
",
    );
    assert_eq!(ran, "4 5 3 no\ntrue true\n");

    let clash = "syntax = \"proto2\";\nmessage Doc { optional int32 a = 1 [default = 3]; optional int32 get_a = 2; }\n";
    let (ok, said, _) = protoc(&[("x.proto", clash)]);
    assert!(
        !ok && said.contains("x.proto:2: the function that gives Doc.a or its default, and the field get_a, would both be called `get_a` in BinX"),
        "{said}"
    );
}

/// Runs `app.bx`, whose text is `app`, next to the code `protoc` wrote in `d`.
fn run_app(d: &Path, app: &str) -> String {
    let out = d.join("out");
    packages_into(&out);
    fs::write(out.join("app.bx"), app).unwrap();
    let r = binx()
        .args(["run", "app.bx"])
        .current_dir(&out)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    String::from_utf8_lossy(&r.stdout).into_owned()
}

/// Each unknown field copied all those before it, and each part of a message field read
/// the whole message again: 800 KB took 5 seconds, 4 MB would take minutes.
#[test]
fn many_small_fields_take_time_only_by_their_number() {
    let (ok, said, d) = protoc(&[(
        "big.proto",
        "syntax = \"proto3\"; message Inner { repeated int32 n = 1; } message Small { int32 id = 1; Inner inner = 2; repeated int32 list = 3; }",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        r#"import big_pb
import time

fn many(field: Bytes) -> Bytes {
  let list: List[Byte] = []
  var all = list
  for _ in 0..1_000_000 {
    all.append(field)
  }
  all.to_bytes()
}

fn main() -> ! {
  // A field that Small doesn't have, one it knows in another shape, and its message in parts.
  let begin = time.now_ms()
  let a = big_pb.decode_small(many("\u{38}\u{1}".to_bytes()))
  let b = big_pb.decode_small(many("\u{10}\u{1}".to_bytes()))
  let c = big_pb.decode_small(many("\u{12}\u{2}\u{8}\u{5}".to_bytes()))
  let inner = c.inner ?? big_pb.Inner()
  print("{a.unknown_fields.len()} {b.unknown_fields.len()} {inner.n.len()}")
  print("{a.encode().len()} {c.encode().len()}")
  let took = time.now_ms() - begin
  print(took < 20_000 ? "in time" : "{took} ms")
}
"#,
    );
    assert_eq!(said, "2000000 2000000 1000000\n2000000 1000008\nin time\n");
}

/// As Google's protoc: a number that a proto2 enum doesn't list is an unknown field, also
/// in a `oneof`, where it used to throw away what was set, or be lost itself.
#[test]
fn a_oneof_keeps_what_was_set_beside_an_unlisted_number() {
    let (ok, said, d) = protoc(&[(
        "pay.proto",
        "syntax = \"proto2\"; enum Kind { CASH = 1; CARD = 2; } message Pay { oneof how { Kind kind = 1; string coupon = 2; } }",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        r#"import pay_pb

fn show(data: String) -> ! {
  let p = pay_pb.decode_pay(data.to_bytes())
  match p.how {
    some(PayHowKind(k)) -> print("kind {k.number()}, kept {p.unknown_fields.hex()}, sent on {p.encode().hex()}")
    some(PayHowCoupon(c)) -> print("coupon {c}, kept {p.unknown_fields.hex()}, sent on {p.encode().hex()}")
    _ -> print("nothing, kept {p.unknown_fields.hex()}")
  }
}

fn main() -> ! {
  show("\u{12}\u{2}AB\u{8}\u{9}")?
  show("\u{8}\u{9}\u{12}\u{2}AB")?
  show("\u{12}\u{2}AB\u{8}\u{2}")?
  show("\u{8}\u{9}")?
}
"#,
    );
    assert_eq!(
        said,
        "coupon AB, kept 0809, sent on 120241420809\ncoupon AB, kept 0809, sent on 120241420809\n\
         kind 2, kept , sent on 0802\nnothing, kept 0809\n"
    );
}

/// A `oneof` whose fields stand around another one: each is written at the place of its own
/// number, as Google's does (bytes that are signed or compared).
#[test]
fn a_oneof_around_another_field_is_written_in_order() {
    let (ok, said, d) = protoc(&[(
        "m.proto",
        "syntax = \"proto3\"; message M { oneof u { int32 a = 1; int32 c = 3; int32 d = 4; } int32 b = 2; oneof v { int32 e = 5; int32 f = 6; } }",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        r#"import m_pb

fn show(u: m_pb.MU?, v: m_pb.MV?) {
  let sent = m_pb.M(b: 5, u: u, v: v).encode()
  let again = m_pb.decode_m(sent) catch _ { panic("decode") }
  print("{sent.hex()} {again.encode() == sent}")
}

fn main() {
  show(m_pb.MUA(7), none)
  show(m_pb.MUC(7), m_pb.MVE(1))
  show(m_pb.MUD(7), m_pb.MVF(1))
  show(none, none)
}
"#,
    );
    assert_eq!(
        said,
        "08071005 true\n100518072801 true\n100520073001 true\n1005 true\n"
    );
}

/// Names that the code written here uses itself: it didn't compile.
#[test]
fn messages_named_like_what_the_code_uses() {
    let (ok, said, d) = protoc(&[(
        "names.proto",
        "syntax = \"proto3\"; package names; message Byte { int32 a = 1; } message data { Byte b = 1; } message print { data d = 1; }",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        "import names_pb\n\nfn main() {\n  let p = names_pb.print_(d: names_pb.data_(b: names_pb.Byte_(a: 5)))\n  print(p.encode().hex())\n}\n",
    );
    assert_eq!(said, "0a040a020805\n");
    let (ok, said, _) = protoc(&[(
        "twice.proto",
        "syntax = \"proto2\"; message A { optional int32 type = 1; optional int32 type_ = 2; }",
    )]);
    assert!(!ok && said.contains("would both be `type_`"), "{said}");
}

/// `.shop.Money`, with the dot that says it's the whole name, as tools write it.
#[test]
fn a_type_can_begin_with_a_dot() {
    let (ok, said, _) = protoc(&[(
        "shop.proto",
        "syntax = \"proto3\"; package shop; message Money { int64 cents = 1; } message Order { .shop.Money total = 1; oneof more { .shop.Money tip = 2; } repeated .shop.Money parts = 3; }",
    )]);
    assert!(ok, "{said}");
}

/// A message called like a failure of BinX that the code written here gives.
#[test]
fn a_message_can_be_called_invalid() {
    let (ok, said, d) = protoc(&[(
        "x.proto",
        "syntax = \"proto2\"; message Invalid { required string why = 1; optional Invalid inner = 2; }",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        r#"import x_pb

fn main() {
  match x_pb.decode_invalid_("".to_bytes()) {
    ok(_) -> print("read")
    err(e) -> print(e.message)
  }
}
"#,
    );
    assert_eq!(
        said,
        "protobuf: Invalid is missing its required field why\n"
    );
    // Where nothing clashes, the name stays what it was.
    let (ok, said, d) = protoc(&[(
        "y.proto",
        "syntax = \"proto3\"; message Invalid { int32 a = 1; }",
    )]);
    assert!(ok, "{said}");
    let code = fs::read_to_string(d.join("out/y_pb.bx")).unwrap();
    assert!(code.contains("type Invalid {"), "{code}");
}

#[test]
fn a_message_can_have_several_lists_of_enums() {
    // Each was written through a `var numbers`: a second one didn't compile.
    let (ok, said, d) = protoc(&[(
        "box.proto",
        "syntax = \"proto3\";
enum Color { COLOR_NONE = 0; COLOR_RED = 1; }
enum Size { SIZE_NONE = 0; SIZE_BIG = 300; }
message Box { repeated Color colors = 1; repeated Size sizes = 2; repeated Color more = 3; repeated Size one_by_one = 4 [packed = false]; }
",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        "import box_pb

fn main() -> ! {
  let b = box_pb.Box(
    colors: [box_pb.ColorRed, box_pb.ColorNone],
    sizes: [box_pb.SizeBig],
    more: [box_pb.ColorRed],
    one_by_one: [box_pb.SizeBig, box_pb.SizeNone]
  )
  let back = box_pb.decode_box(b.encode())
  print(\"{b.encode().hex()} {back.colors.len()} {back.sizes[0].number()} {back.more.len()} {back.one_by_one.len()}\")
}
",
    );
    // protoc --encode=Box writes the same bytes.
    assert_eq!(said, "0a0201001202ac021a010120ac022000 2 300 1 2\n");
    let _ = fs::remove_dir_all(d);
}

#[test]
fn a_program_can_read_its_methods_options() {
    let (ok, said, d) = protoc(&[(
        "shop.proto",
        "syntax = \"proto3\";
package shop;
import \"google/protobuf/descriptor.proto\";
message Policy { bool admin_only = 1; string topic = 2; }
extend google.protobuf.MethodOptions { Policy policy = 50001; }
message Order {}
service Orders {
  rpc Get(Order) returns (Order) { option idempotency_level = NO_SIDE_EFFECTS; }
  rpc Drop(Order) returns (Order) { option (policy) = { admin_only: true, topic: \"orders\" }; }
}
",
    )]);
    assert!(ok, "{said}");
    let said = run_app(
        &d,
        "import descriptor_pb
import protobuf
import shop_pb

fn main() -> ! {
  let file = descriptor_pb.decode_file_descriptor_proto(shop_pb.file_descriptor())
  for m in file.service[0].method {
    let o = m.options ?? descriptor_pb.MethodOptions()
    let level = o.get_idempotency_level().number()
    var topic = \"none\"
    for f in protobuf.fields(o.unknown_fields) {
      if f.number == 50001 {
        topic = shop_pb.decode_policy(f.bytes()).topic
      }
    }
    print(\"{m.name ?? \"\"} {level} {topic}\")
  }
}
",
    );
    assert_eq!(said, "Get 1 none\nDrop 0 orders\n");
    let _ = fs::remove_dir_all(d);
}

#[test]
fn wrong_options_say_what_and_where() {
    let head = "syntax = \"proto3\";
import \"google/protobuf/any.proto\";
import \"google/protobuf/descriptor.proto\";
enum E { E_NONE = 0; }
message P { int32 n = 1; repeated int32 list = 2; map<string, P> map = 3; P p = 4; bool on = 5;
  string s = 6; double d = 7; uint32 u = 8; E e = 9; repeated P ps = 10; google.protobuf.Any any = 11; bytes b = 12; }
extend google.protobuf.MessageOptions { P p = 50000; }
extend google.protobuf.FieldOptions { P field = 50000; }
";
    let cases: &[(&str, &str)] = &[
        ("(nowhere) = 1", "a.proto:9:20: unknown option `(nowhere)` (no imported file has an `extend google.protobuf.MessageOptions` with it)"),
        ("nowhere = 1", "a.proto:9:20: google.protobuf.MessageOptions has no `nowhere`"),
        ("(field).n = 1", "`field` extends google.protobuf.FieldOptions, not google.protobuf.MessageOptions"),
        ("(p).nope = 1", "P has no `nope`"),
        ("(p).n.x = 1", "`n` isn't a single message"),
        ("(p).ps.n = 1", "`ps` isn't a single message"),
        ("(p) = 1", "`p` is a message: `{ ... }`"),
        ("(p).map = 1", "`map` is a map: `{ key: ..., value: ... }`"),
        ("(p).map = { kee: 1 }", "a map has a `key` and a `value`, not `kee`"),
        ("(p).n = 3000000000", "`n` is a whole number from -2147483648 to 2147483647"),
        ("(p).n = \"a\"", "`n` is a whole number"),
        ("(p).u = -1", "`u` is a whole number from 0 to 4294967295"),
        ("(p).on = 3", "`on` is true or false"),
        ("(p).s = 3", "`s` is text in quotes"),
        ("(p).b = 3", "`b` is text in quotes"),
        ("(p).d = \"a\"", "`d` is a number"),
        ("(p).e = E_MORE", "`e` is one of E's values"),
        ("(p).e = \"a\"", "`e` is one of E's values"),
        ("(p) = { n: 1 n: 2 }", "`n` is set twice"),
        ("(p) = { n: [1] }", "`n` holds one value, not a list"),
        ("(p) = { n }", "expected `:`, found `}`"),
        ("(p) = { n: : }", "expected a value, found `:`"),
        ("(p) = { n: 1", "expected a name, found the end of the file"),
        ("(p) = { n:", "expected a value, found the end of the file"),
        ("(p) = { [no.ext]: 1 }", "unknown option `(no.ext)`"),
        ("(p) = { p { [a.b/P] {} } }", "`[a.b/P]` goes in a google.protobuf.Any"),
        ("(p) = { any { [a.b/Q] {} } }", "no imported file has the message Q"),
    ];
    for (option, want) in cases {
        let end = if option.contains('{') && !option.contains('}') {
            ""
        } else {
            "; }"
        };
        let text = format!("{head}message M {{ option {option}{end}");
        let (ok, said, d) = protoc(&[("a.proto", &text)]);
        assert!(!ok, "{option}: no error");
        assert!(said.contains(want), "{option}:\nwant {want}\ngot  {said}");
        let _ = fs::remove_dir_all(d);
    }
    // Twice, and one inside another without end.
    let twice = format!("{head}message M {{ option (p).n = 1; option (p).n = 2; }}");
    let (ok, said, _) = protoc(&[("a.proto", &twice)]);
    assert!(!ok && said.contains("option `n` is set twice"), "{said}");
    let deep = format!(
        "{head}message M {{ option (p) = {{ {} ",
        "p { ".repeat(5000)
    );
    let (ok, said, _) = protoc(&[("a.proto", &deep)]);
    assert!(!ok && said.contains("more than 100 deep"), "{said}");
}

#[test]
fn files_with_the_same_name_get_their_folders_names() {
    let m = |package: &str, more: &str| {
        format!(
            "syntax = \"proto3\";\npackage {package};\nmessage Paid {{ int32 id = 1; }}\n{more}"
        )
    };
    let main = "syntax = \"proto3\";
import \"shop/v1/events.proto\";
import \"billing/v1/events.proto\";
import \"events.proto\";
import \"shop/v1/order.proto\";
message All { shop.Paid shop = 1; billing.Paid billing = 2; top.Paid top = 3; order.Paid order = 4; }
";
    let files = [
        ("all.proto", main.to_string()),
        ("shop/v1/events.proto", m("shop", "")),
        ("billing/v1/events.proto", m("billing", "")),
        ("events.proto", m("top", "")),
        ("shop/v1/order.proto", m("order", "")),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let (ok, said, d) = protoc(&files);
    assert!(ok, "{said}");
    // As many folders as it takes, and none where the name is the only one.
    let said = run_app(
        &d,
        "import all_pb
import billing_v1_events_pb
import events_pb
import order_pb
import shop_v1_events_pb

fn main() {
  let all = all_pb.All(
    shop: shop_v1_events_pb.Paid(id: 1),
    billing: billing_v1_events_pb.Paid(id: 2),
    top: events_pb.Paid(id: 3),
    order: order_pb.Paid(id: 4)
  )
  print(all.encode().hex())
}
",
    );
    assert_eq!(
        said,
        "0a0208011202080 21a0208032202080 4\n".replace(' ', "")
    );

    // --full-names: the whole path, whichever files are together.
    let r = binx()
        .args([
            "protoc",
            "shop/v1/order.proto",
            "-I",
            ".",
            "-o",
            "full",
            "--full-names",
        ])
        .current_dir(&d)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let named = String::from_utf8_lossy(&r.stdout).into_owned();
    assert!(named.contains("shop_v1_order_pb.bx"), "{named}");
    let _ = fs::remove_dir_all(d);

    // Names that are the same once written as a module still stop.
    let (ok, said, _) = protoc(&[
        (
            "all.proto",
            "syntax = \"proto3\";\nimport \"a_b.proto\";\nimport \"a-b.proto\";\n",
        ),
        ("a_b.proto", "syntax = \"proto3\";\n"),
        ("a-b.proto", "syntax = \"proto3\";\n"),
    ]);
    assert!(
        !ok && said.contains("would both be written to a_b_pb.bx: rename one of them"),
        "{said}"
    );
}

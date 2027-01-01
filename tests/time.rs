//! The `time` module (std/time.bx): calendar arithmetic, durations, parsing
//! and formatting give the same results as Go's time package (the expected
//! output was checked against it), in every back end; JSON writes and reads
//! a `time.Time` as ISO 8601 text with its offset; named time zones, read
//! from the system's files, give what Go gives; `time.now()` is the
//! computer's clock.

mod skip;

use skip::skip;
use std::path::Path;
use std::process::Command;

fn binx(args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("binx runs");
    assert!(
        o.status.success(),
        "binx {args:?} failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn check(name: &str) {
    check_modes(name, true);
}

/// `name.bx` gives `name.out` natively (checked, unchecked, the c profile)
/// and, with `interp`, in the playground's interpreter too (or
/// `name.interp.out` when it differs there).
fn check_modes(name: &str, interp: bool) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/time");
    let file = dir.join(format!("{name}.bx"));
    let file = file.to_str().unwrap();
    let want = std::fs::read_to_string(dir.join(format!("{name}.out"))).unwrap();
    for mode in [
        &["run"][..],
        &["run", "--unchecked"],
        &["run", "--profile", "c"],
    ] {
        let mut args = mode.to_vec();
        args.push(file);
        assert_eq!(binx(&args), want, "{name}.bx with {mode:?}");
    }
    if interp {
        let want = std::fs::read_to_string(dir.join(format!("{name}.interp.out"))).unwrap_or(want);
        assert_eq!(
            binx(&["interp", file]),
            want,
            "{name}.bx in the interpreter"
        );
    }
}

/// The system's time zone files are there (they are on macOS and in the
/// Linux test images; a minimal container may lack them).
fn have_zone_files() -> bool {
    let there = Path::new("/usr/share/zoneinfo/America/Toronto").exists();
    if !there {
        skip("zoneinfo", "no time zone files in /usr/share/zoneinfo");
    }
    there
}

#[test]
fn zones_match_go() {
    if have_zone_files() {
        check_modes("zones", false);
    }
}

/// The nights the clocks change, as Python's zoneinfo sees them.
#[test]
fn skipped_and_repeated_hours_have_one_rule() {
    if have_zone_files() {
        check_modes("changes", false);
    }
}

#[test]
fn zone_names_json_and_the_playground() {
    if have_zone_files() {
        check_modes("zone_errors", true);
    }
}

#[test]
fn zone_names_ignore_capitals_everywhere() {
    if have_zone_files() {
        check_modes("zone_caps", false);
    }
}

#[test]
fn the_local_zone_follows_tz() {
    if !have_zone_files() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("binx-time-local-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("local.bx");
    std::fs::write(
        &file,
        "import time\n\nfn main() -> ! {\n  let z = time.zone(\"Local\")\n  print(time.date(2026, 7, 1).in_zone(z).iso())\n}\n",
    )
    .unwrap();
    for (tz, want) in [
        ("America/Sao_Paulo", "2026-06-30T21:00:00-03:00"),
        (":Asia/Kolkata", "2026-07-01T05:30:00+05:30"),
        // A file, as the system's own programs take it, and the rule of UTC.
        (
            ":/usr/share/zoneinfo/Asia/Kolkata",
            "2026-07-01T05:30:00+05:30",
        ),
        ("UTC0", "2026-07-01T00:00:00Z"),
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", file.to_str().unwrap()])
            .env("NO_COLOR", "1")
            .env("TZ", tz)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), want, "TZ={tz}");
    }

    // A file of another place.
    let mine = dir.join("mine");
    std::fs::copy("/usr/share/zoneinfo/Asia/Kolkata", &mine).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(["run", file.to_str().unwrap()])
        .env("TZ", format!(":{}", mine.display()))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(said.contains("+05:30"), "{o:?}");

    // TZ=Local asked for itself without end. It's the computer's own zone,
    // as without TZ; a container may have none (no /etc/localtime).
    let own = |tz: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", file.to_str().unwrap()])
            .env("NO_COLOR", "1")
            .env("TZ", tz)
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    };
    let want = own("");
    for tz in ["Local", ":local", ":"] {
        assert_eq!(own(tz), want, "TZ={tz}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn calendar_matches_go() {
    check("calendar");
}

#[test]
fn edges_match_go() {
    check("edges");
}

/// The quick way of `time.parse` against the careful one, over 10,000 texts.
#[test]
fn both_ways_of_reading_agree() {
    check("reading");
}

#[test]
fn json_writes_and_reads_iso_text() {
    check("json");
}

#[test]
fn helpers_match_carbon() {
    check("carbon");
}

#[test]
fn helpers_that_read_the_clock() {
    check("clock");
}

#[test]
fn now_is_the_computers_clock() {
    let dir = std::env::temp_dir().join(format!("binx-time-now-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("now.bx");
    std::fs::write(
        &file,
        "import time\n\nfn main() {\n  print(time.now().unix())\n}\n",
    )
    .unwrap();
    let file = file.to_str().unwrap();
    for mode in ["run", "interp"] {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let got: i64 = binx(&[mode, file]).trim().parse().unwrap();
        let after = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(
            before <= got && got <= after,
            "{mode}: {before} <= {got} <= {after}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The interpreter (and so the playground) wakes processes in the order they
/// are due, and those due together in the order they went to sleep. It used to
/// move the last one into the place of each it woke: 1 6 5 4 3 2.
#[test]
fn the_interpreter_wakes_in_order() {
    let dir = std::env::temp_dir().join(format!("binx-wake-order-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wake.bx");
    std::fs::write(
        &file,
        r#"import time

fn asleep(id: Int, ch: Channel[Int]) {
  time.sleep(20)
  ch.send(id)
}

fn waiting(id: Int, ch: Channel[Int]) {
  let quiet: Channel[Int] = channel()
  let _ = quiet.receive_within(20)
  ch.send(id)
}

fn show(ch: Channel[Int]) {
  var line = ""
  for _ in 0..6 {
    line = "{line}{ch.receive() ?? 0} "
  }
  print(line.trim())
}

fn main() {
  let ch: Channel[Int] = channel()
  for id in 1..7 {
    spawn asleep(id, ch)
  }
  show(ch)
  for id in 1..7 {
    spawn waiting(id, ch)
  }
  show(ch)
}
"#,
    )
    .unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("interp")
        .arg(&file)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "1 2 3 4 5 6\n1 2 3 4 5 6\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

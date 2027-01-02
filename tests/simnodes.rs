//! Simulated nodes (std/sim.bx, runtime/simnet.c): several machines in one
//! seeded test, crashed, restarted, cut apart and set wrong by the test or
//! by the seed (`--faults crash,partition,skew,disk`), and replayed exactly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-simnodes-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A copy of tests/simnodes/<file> in `d`, as `as_name`.
fn copy(d: &Path, file: &str, as_name: &str) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/simnodes")
        .join(file);
    fs::copy(src, d.join(as_name)).unwrap();
}

fn binx(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_binx"))
        .args(args)
        .current_dir(dir)
        .env_remove("BINX_SEED")
        .env_remove("BINX_FAULTS")
        .env_remove("BINX_NET")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn passes(d: &Path, args: &[&str]) {
    let o = binx(d, args);
    assert!(o.status.success(), "{args:?}: {}", text(&o));
}

#[test]
fn nodes_crash_restart_and_are_cut_apart() {
    let d = temp("nodes");
    copy(&d, "nodes_test.bx", "nodes_test.bx");
    passes(&d, &["test", "--seeds", "50", "nodes_test.bx"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_seed_crashes_cuts_and_skews_nodes() {
    let d = temp("faults");
    copy(&d, "faults_test.bx", "faults_test.bx");
    for (fault, filter) in [
        ("crash:100", "crash"),
        ("partition:100", "partition"),
        ("skew:100", "skew"),
        ("disk:100", "disk"),
    ] {
        passes(
            &d,
            &[
                "test",
                "--seeds",
                "30",
                "--faults",
                fault,
                "--filter",
                filter,
                "faults_test.bx",
            ],
        );
    }
    let _ = fs::remove_dir_all(&d);
}

/// Kept HTTP connections, named channels and process names were one for all nodes, and
/// what waited in a channel was still there after a crash.
#[test]
fn nodes_share_nothing_by_name() {
    let d = temp("apart");
    copy(&d, "apart_test.bx", "apart_test.bx");
    copy(&d, "names_test.bx", "names_test.bx");
    passes(&d, &["test", "--seed", "1", "apart_test.bx"]);
    passes(&d, &["test", "--seeds", "10", "names_test.bx"]);
}

/// The seed had crashed it first, and it came back by itself.
#[test]
fn a_node_the_test_crashed_stays_down() {
    let d = temp("down");
    copy(&d, "stays_down_test.bx", "stays_down_test.bx");
    passes(
        &d,
        &[
            "test",
            "--seeds",
            "20",
            "--faults",
            "crash:60",
            "stays_down_test.bx",
        ],
    );
}

#[test]
fn what_sim_refuses() {
    let d = temp("mistakes");
    copy(&d, "mistakes_test.bx", "mistakes_test.bx");
    for (test, msg) in [
        ("a_name_taken", "sim.node: there's already a node named \"bank\""),
        ("localhost", "sim.node: \"localhost\" is taken"),
        ("an_empty_name", "sim.node: a node's name has 1 to 63 characters, like api-a"),
        (
            "a_name_with_a_space",
            "sim.node: a node's name has letters, digits, - and . only, like api-a: got \"bank a\"",
        ),
        (
            "a_name_without_a_letter",
            "sim.node: a node's name needs a letter, so it can't be taken for an address: got \"10.0.0.1\"",
        ),
        ("crashing_the_test", "sim: the test itself can't crash"),
        ("restarting_the_test", "sim: the test itself can't restart"),
        (
            "waiting_for_a_port_nobody_opens",
            "sim: quiet never listened on port 9 (a minute went by)",
        ),
        ("skewing_a_number", "sim: there is no node with the number 1000000000"),
        ("slowing_a_number", "sim: there is no node with the number -1"),
        ("asking_a_number", "sim: there is no node with the number 2"),
        ("crashing_a_number", "sim: there is no node with the number 2"),
        ("restarting_a_number", "sim: there is no node with the number 2"),
        ("waiting_for_a_number", "sim: there is no node with the number 2"),
        ("cutting_a_number", "sim: there is no node with the number 4294967297"),
        ("healing_a_number", "sim: there is no node with the number -1"),
    ] {
        let o = binx(
            &d,
            &["test", "--seed", "1", "--filter", test, "mistakes_test.bx"],
        );
        assert!(!o.status.success(), "{test}");
        assert!(text(&o).contains(msg), "{test}: {}", text(&o));
    }
    // Outside a seeded run there are no nodes, and the test says how to
    // get them.
    let o = binx(
        &d,
        &["test", "--filter", "a_name_taken", "mistakes_test.bx"],
    );
    assert!(
        text(&o).contains("sim.node needs a seeded run: `binx test --seed 1` or `--seeds 100`"),
        "{}",
        text(&o)
    );
    let o = binx(
        &d,
        &["test", "--filter", "skewing_a_number", "mistakes_test.bx"],
    );
    assert!(
        text(&o).contains("sim: this needs a seeded run: `binx test --seed 1` or `--seeds 100`"),
        "{}",
        text(&o)
    );
    // Nor with the real network.
    let o = binx(
        &d,
        &[
            "test",
            "--seed",
            "1",
            "--net",
            "real",
            "--filter",
            "a_name_taken",
            "mistakes_test.bx",
        ],
    );
    assert!(
        text(&o).contains("sim.node needs a seeded run"),
        "{}",
        text(&o)
    );
    let _ = fs::remove_dir_all(&d);
}

/// The test itself can be asked and set before there is any other node: that was a crash.
#[test]
fn the_test_is_a_node_from_the_start() {
    let d = temp("itself");
    for (what, want) in [
        ("sim.test().skew(5_000)", "true"),
        ("sim.test().slow_disk(100)", "false"),
        ("assert(sim.test().alive())", "false"),
        ("sim.heal_all()", "false"),
    ] {
        fs::write(
            d.join("main.bx"),
            format!(
                "import sim\nimport time\n\nfn main() {{\n  let before = time.now()\n  {what}\n  print(time.now().unix() - before.unix() >= 4)\n}}\n"
            ),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args(["run", "main.bx"])
            .current_dir(&d)
            .env("BINX_SEED", "1")
            .output()
            .unwrap();
        assert_eq!(text(&o).trim(), want, "{what}");
    }
    let _ = fs::remove_dir_all(&d);
}

/// The guide's example: an API that retries a charge charges twice when a
/// crash or a partition loses the bank's answer. The seed finds it, replays
/// it exactly, and the fix (the bank remembers what it charged) passes.
#[test]
fn faults_find_a_double_charge_and_replay_it() {
    let d = temp("charge");
    copy(&d, "bug.bx.txt", "pay_test.bx");
    passes(&d, &["test", "--seeds", "50", "pay_test.bx"]);

    let found = binx(
        &d,
        &[
            "test",
            "--seeds",
            "300",
            "--faults",
            "crash,partition",
            "pay_test.bx",
        ],
    );
    let o = text(&found);
    assert!(!found.status.success(), "{o}");
    assert!(o.contains("order 1043 was charged"), "{o}");
    let at = o.find("failed with --seed ").expect("names the seed") + "failed with --seed ".len();
    let seed: String = o[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    let said = |o: &str| {
        let at = o.find("was charged ").expect("says how often") + "was charged ".len();
        o[at..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
    };
    let times = said(&o);
    for _ in 0..3 {
        let again = binx(
            &d,
            &[
                "test",
                "--seed",
                &seed,
                "--faults",
                "crash,partition",
                "pay_test.bx",
            ],
        );
        assert!(!again.status.success());
        assert_eq!(said(&text(&again)), times, "the same seed, the same run");
    }

    copy(&d, "fixed.bx.txt", "pay_test.bx");
    passes(
        &d,
        &[
            "test",
            "--seeds",
            "300",
            "--faults",
            "crash,partition,skew",
            "pay_test.bx",
        ],
    );
    let _ = fs::remove_dir_all(&d);
}

/// The seed stops a node just as one of its processes sends over TLS. It was stopped with
/// the session's lock in its hands, and its own cleanup waited for that lock for ever.
#[test]
fn a_node_may_crash_inside_tls() {
    let d = temp("crashtls");
    copy(&d, "tls_test.bx", "tls_test.bx");
    let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    for f in ["ca.pem", "server.pem", "server.key"] {
        fs::copy(tls.join(f), d.join(f)).unwrap();
    }
    for faults in ["crash:5", "all"] {
        passes(
            &d,
            &[
                "test",
                "--seeds",
                "60",
                "--timeout",
                "20",
                "--faults",
                faults,
                "tls_test.bx",
            ],
        );
    }
    let _ = fs::remove_dir_all(&d);
}

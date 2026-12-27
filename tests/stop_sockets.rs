//! `p.stop()` reaches a process that waits on a socket at once
//! (tests/stop_sockets/): it used to stop only when that wait ended.

use std::path::Path;
use std::process::Command;

fn passes(args: &[&str], workers: Option<&str>) {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stop_sockets");
    let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
    c.arg("test").args(args).current_dir(d);
    c.env_remove("BINX_WORKERS");
    if let Some(n) = workers {
        c.env("BINX_WORKERS", n);
    }
    let o = c.output().unwrap();
    let said =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?} {workers:?}\n{said}");
}

#[test]
fn on_real_sockets() {
    for workers in ["1", "2", "8"] {
        passes(&["stops_test.bx"], Some(workers));
        passes(&["writes_test.bx"], Some(workers));
    }
}

#[test]
fn on_the_simulated_network() {
    passes(&["--seeds", "200", "stops_test.bx"], None);
}

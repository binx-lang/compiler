//! The tests are divided over several machines (ci/part.py): none may be forgotten.

use std::process::Command;

mod share;

#[test]
fn every_test_is_in_one_part() {
    for parts in ["1", "3", "4", "7"] {
        let mut check = Command::new("python3");
        let o = check
            .args(["ci/part.py", "--check", parts])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
}

#[test]
fn a_list_is_divided_whole() {
    let all: Vec<usize> = (0..23).collect();
    for parts in 1..6 {
        let part = |p| share::of(&format!("{p}/{parts}"), all.clone());
        let mut found: Vec<usize> = (1..=parts).flat_map(part).collect();
        found.sort();
        assert_eq!(found, all);
    }
    if std::env::var("BINX_PART").is_err() {
        assert_eq!(share::mine(all.clone()), all);
    }
}

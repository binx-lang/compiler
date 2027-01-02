//! A long list of programs, divided over the machines that test together (ci/part.py):
//! `BINX_PART=2/4` is the second of four. Without it, all of them.

/// The items that this machine runs: every fourth one, of four machines. Neighbours in the
/// list often take as long as each other, so each machine gets some of them.
pub fn mine<T>(all: Vec<T>) -> Vec<T> {
    match std::env::var("BINX_PART") {
        Ok(part) => of(&part, all),
        Err(_) => all,
    }
}

pub fn of<T>(part: &str, all: Vec<T>) -> Vec<T> {
    let (part, parts) = part.split_once('/').expect("BINX_PART is like 2/4");
    let (part, parts): (usize, usize) = (part.parse().unwrap(), parts.parse().unwrap());
    assert!(1 <= part && part <= parts, "BINX_PART is like 2/4");
    let kept = |(i, x)| (i % parts == part - 1).then_some(x);
    all.into_iter().enumerate().filter_map(kept).collect()
}

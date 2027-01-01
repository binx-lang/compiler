//! A test that can't run here says so. On GitHub, where nobody reads what a passing test
//! says, `BINX_MAY_SKIP` lists what that machine is known not to have; anything else that
//! is missing is a failure. Without it a test that tested nothing counted as passed.

/// Says that a test, or the rest of it, is left out: `what` is the name for
/// `BINX_MAY_SKIP` ("php,leaks"), `why` is for people.
pub fn skip(what: &str, why: &str) {
    if let Ok(may) = std::env::var("BINX_MAY_SKIP") {
        assert!(
            may.split(',').any(|one| one.trim() == what),
            "a test was skipped ({why}), and BINX_MAY_SKIP doesn't have \"{what}\""
        );
    }
    eprintln!("skipped: {why}");
}

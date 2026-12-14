//! Line diffs, shown like GitHub's: removed lines in red with `-`, added
//! lines in green with `+`, and a little unchanged context around them.
//! Used by `binx check --fix` and `binx fmt --check`.

use std::fmt::Write;

/// Lines around each change that are shown unchanged.
const CONTEXT: usize = 2;

enum Op {
    Same(usize),
    Del(usize),
    Add(usize),
}

/// The edit script from `a` to `b` (longest common subsequence of lines).
fn ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    // Shared start and end first: most edits touch a few lines.
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<Op> = (0..pre).map(|i| Op::Same(i)).collect();
    let (n, m) = (am.len(), bm.len());
    if n * m > 16_000_000 {
        // Too big to compare line by line: show it as replaced.
        out.extend((0..n).map(|i| Op::Del(pre + i)));
        out.extend((0..m).map(|j| Op::Add(pre + j)));
    } else {
        // lcs[i][j]: common lines of am[i..] and bm[j..].
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[at(i, j)] = if am[i] == bm[j] {
                    lcs[at(i + 1, j + 1)] + 1
                } else {
                    lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                out.push(Op::Same(pre + i));
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[at(i + 1, j)] >= lcs[at(i, j + 1)]) {
                // Removed lines first, as GitHub shows them.
                out.push(Op::Del(pre + i));
                i += 1;
            } else {
                out.push(Op::Add(pre + j));
                j += 1;
            }
        }
    }
    let a_end = a.len() - suf;
    out.extend((0..suf).map(|k| Op::Same(a_end + k)));
    out
}

/// A readable diff of `old` -> `new` for file `path`; empty if they're equal.
pub fn render(path: &str, old: &str, new: &str, color: bool) -> String {
    if old == new {
        return String::new();
    }
    let (red, green, cyan, bold, reset) = if color {
        ("\x1b[31m", "\x1b[32m", "\x1b[36m", "\x1b[1m", "\x1b[0m")
    } else {
        ("", "", "", "", "")
    };
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = ops(&a, &b);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, o)| !matches!(o, Op::Same(..)))
        .map(|(i, _)| i)
        .collect();
    let mut s = String::new();
    let _ = writeln!(s, "{bold}--- {path}{reset}");
    let _ = writeln!(s, "{bold}+++ {path} (after){reset}");
    if changed.is_empty() {
        // Only the final newline or line endings differ.
        let _ = writeln!(
            s,
            "{cyan}@@ end of file @@{reset}\n {green}+ newline at the end of the file{reset}"
        );
        return s;
    }
    // Group changes that are close together into hunks.
    let mut k = 0;
    while k < changed.len() {
        let first = changed[k];
        let mut last = first;
        while k + 1 < changed.len() && changed[k + 1] <= last + 2 * CONTEXT + 1 {
            k += 1;
            last = changed[k];
        }
        k += 1;
        let from = first.saturating_sub(CONTEXT);
        let to = (last + CONTEXT + 1).min(ops.len());
        let line = ops[from..to]
            .iter()
            .find_map(|o| match o {
                Op::Same(i) | Op::Del(i) => Some(i + 1),
                Op::Add(_) => None,
            })
            .unwrap_or(1);
        let _ = writeln!(s, "{cyan}@@ line {line} @@{reset}");
        for o in &ops[from..to] {
            match o {
                Op::Same(i) => {
                    let _ = writeln!(s, "  {}", a[*i]);
                }
                Op::Del(i) => {
                    let _ = writeln!(s, "{red}- {}{reset}", a[*i]);
                }
                Op::Add(j) => {
                    let _ = writeln!(s, "{green}+ {}{reset}", b[*j]);
                }
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn equal_texts_have_no_diff() {
        assert_eq!(render("a.bx", "x\ny\n", "x\ny\n", false), "");
    }

    #[test]
    fn removed_added_and_changed_lines() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\n";
        let d = render("app.bx", old, new, false);
        assert!(d.starts_with("--- app.bx\n+++ app.bx (after)\n"), "{d}");
        assert!(d.contains("- b\n+ B\n"), "{d}");
        assert!(d.contains("+ i\n"), "{d}");
        // Lines far from any change aren't shown.
        assert!(!d.contains("  e\n"), "{d}");
        let only_added = render("app.bx", "a\nz\n", "a\nb\nc\nz\n", false);
        assert!(only_added.contains("+ b\n+ c\n"), "{only_added}");
        assert!(
            !only_added.lines().any(|l| l.starts_with("- ")),
            "{only_added}"
        );
    }

    #[test]
    fn only_the_final_newline() {
        let d = render("app.bx", "a\nb", "a\nb\n", false);
        assert!(d.contains("@@ end of file @@"), "{d}");
        assert!(d.contains("+ newline at the end of the file"), "{d}");
    }

    #[test]
    fn colors_and_huge_files() {
        let d = render("app.bx", "a\n", "b\n", true);
        assert!(
            d.contains("\x1b[31m- a") && d.contains("\x1b[32m+ b"),
            "{d:?}"
        );
        // Too many lines to compare one by one: shown as replaced.
        let old: String = (0..4100).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..4100).map(|i| format!("new {i}\n")).collect();
        let d = render("big.bx", &old, &new, false);
        assert!(d.contains("- old 0\n") && d.contains("+ new 4099\n"));
    }
}

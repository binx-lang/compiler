//! crypto.password_verify on bcrypt hashes ($2y$, $2b$, $2a$: PHP's and
//! Laravel's default), so passwords stored by them keep working after a move
//! to BinX: hashes made by PHP's password_hash (written down here, so the
//! test needs no PHP), Openwall's crypt_blowfish vector, the 72-byte limit,
//! salts written another way, every malformed hash, and fresh hashes from
//! PHP when it's installed. password_needs_rehash says to move them to
//! Argon2id. Compiled with LLVM and with BinX's own code generator.

mod skip;

use skip::skip;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("binx-bcrypt-{name}-{}", std::process::id()));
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

/// Each line of cases.txt is `password<TAB>hash`; the program prints, for
/// each, whether it verifies and whether it needs a rehash.
const CHECK: &str = r#"import crypto
import fs

fn main() -> ! {
  let costs = crypto.Argon2()
  for line in fs.lines("cases.txt") {
    let parts = line.split("\t")
    let password = parts[0]
    let hash = parts[1]
    print("{crypto.password_verify(password, hash, costs)} {crypto.password_needs_rehash(hash, costs)}")
  }
}
"#;

/// Runs CHECK on `cases` with both back ends: their (same) output.
fn check(dir: &Path, cases: &[(String, String)]) -> String {
    let lines: Vec<String> = cases.iter().map(|(p, h)| format!("{p}\t{h}")).collect();
    fs::write(dir.join("cases.txt"), lines.join("\n") + "\n").unwrap();
    fs::write(dir.join("main.bx"), CHECK).unwrap();
    let mut outs = Vec::new();
    for (llvm, name) in [(true, "llvm"), (false, "own")] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_binx"));
        c.args(["build", "main.bx", "-o", name]).current_dir(dir);
        if !llvm {
            c.env("BINX_LLVM", "0");
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        let o = Command::new(dir.join(name))
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        outs.push(text(&o));
    }
    assert_eq!(outs[0], outs[1], "the two back ends differ");
    outs.remove(0)
}

fn case(password: &str, hash: &str) -> (String, String) {
    (password.to_string(), hash.to_string())
}

// Made by PHP 8's password_hash(..., PASSWORD_BCRYPT, ["cost" => n]).
const MONTREAL: &str = "$2y$04$4jrUWTLtdyCzaYEhf6Dd/eliZcX8vpvA0o9JZVabxQShU.hDvpfDO";
const EMPTY: &str = "$2y$04$kyKiXZBuAT5TjtNs5Yl/ju99TPoxDWrL5aYgU3OsE4i7nU3xrZRC6";
const POUTINE: &str = "$2y$05$tdtZveboSCZzAf3cF59J6.c7VmIm2jJ5iIS6j3QEj2sjoBKLHA9Dm";
const Q72: &str = "$2y$04$HKKIoTvu4v0iEwFLWNcXIelvqnZp6HpeSdGkxpXInKsQtQv4wAfxO";
const LAVAL: &str = "$2y$06$bT3cNyiMTW5Tne5hlpF5ue6EhQGkznxSCQcrP9ewcy6vQk2bTbhx6";
const LARAVEL: &str = "$2y$12$Lh/1Iph6Y8lC9fGWqiq02eE5guu/AlYTI1NLHLtqxzXTbFzX4rZeO";
// Openwall's crypt_blowfish test vector (public domain).
const OPENWALL: &str = "$2a$05$CCCCCCCCCCCCCCCCCCCCC.E5YPO9kmyuRGyh0XouQYb4YMJKvyOeW";

#[test]
fn php_hashes_verify() {
    let dir = temp("php-hashes");
    let q = |n: usize| "q".repeat(n);
    let cases = vec![
        case("Montréal-2026", MONTREAL),
        case("Montreal-2026", MONTREAL),
        case("", EMPTY),
        case(" ", EMPTY),
        case("poutine", POUTINE),
        case("Poutine", POUTINE),
        // Only the first 72 bytes count, as in PHP.
        case(&q(72), Q72),
        case(&q(100), Q72),
        case(&q(71), Q72),
        case("Laval 🌨 H7N", LAVAL),
        case("Laval 🌨 H7n", LAVAL),
        case("laravel-default", LARAVEL),
        case("U*U", OPENWALL),
        case("U*V", OPENWALL),
        // The same hash as $2b$ and $2a$: the same answer.
        case("Montréal-2026", &MONTREAL.replacen("$2y$", "$2b$", 1)),
        case("Montréal-2026", &MONTREAL.replacen("$2y$", "$2a$", 1)),
    ];
    let out = check(&dir, &cases);
    let want = "true true\nfalse true\ntrue true\nfalse true\ntrue true\nfalse true\n\
                true true\ntrue true\nfalse true\ntrue true\nfalse true\ntrue true\n\
                true true\nfalse true\ntrue true\ntrue true\n";
    assert_eq!(out, want);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn malformed_hashes_are_false() {
    let dir = temp("malformed");
    let m = MONTREAL;
    let with = |at: usize, s: &str| format!("{}{s}{}", &m[..at], &m[at + s.len()..]);
    // The salt's last character carries 2 bits; another character with the
    // same 2 bits is the same salt written differently: PHP refuses it too.
    let other_salt = with(28, "f");
    let cases = vec![
        case("Montréal-2026", &m[..59]),
        case("Montréal-2026", &format!("{m}x")),
        case("Montréal-2026", &with(2, "x")),
        case("Montréal-2026", &with(0, "#")),
        case("Montréal-2026", &with(3, "#")),
        case("Montréal-2026", &with(4, "41")),
        case("Montréal-2026", &with(4, "/4")),
        case("Montréal-2026", &with(5, "x")),
        case("Montréal-2026", &with(6, "#")),
        case("Montréal-2026", &with(4, "03")),
        case("Montréal-2026", &with(4, "32")),
        case("Montréal-2026", &with(10, "!")),
        case("Montréal-2026", &other_salt),
        case("Montréal-2026", "$2"),
    ];
    let out = check(&dir, &cases);
    assert_eq!(out, "false true\n".repeat(cases.len()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn agrees_with_php() {
    let has_php = Command::new("php")
        .args(["-r", "echo 'yes';"])
        .output()
        .is_ok_and(|o| o.stdout == b"yes");
    if !has_php {
        skip("php", "no PHP here");
        return;
    }
    let dir = temp("live");
    let mut cases = Vec::new();
    for (password, cost) in [("tourtière", 4), ("Gatineau J8X 3X7", 5), ("", 4)] {
        let o = Command::new("php")
            .args([
                "-r",
                "echo password_hash($argv[1], PASSWORD_BCRYPT, ['cost' => (int)$argv[2]]);",
                password,
                &cost.to_string(),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        let hash = String::from_utf8(o.stdout).unwrap();
        cases.push(case(password, &hash));
        cases.push(case(&format!("{password}!"), &hash));
    }
    let out = check(&dir, &cases);
    assert_eq!(out, "true true\nfalse true\n".repeat(3));
    let _ = fs::remove_dir_all(&dir);
}

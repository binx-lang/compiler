//! Searching in a text (runtime/find.c): what `find`, `contains`, `split`,
//! `replace` and Bytes' `find` give is what a search place by place gives, and
//! no text, however it is made, takes them more than a moment.

use std::process::Command;

fn run(name: &str, program: &str, llvm: &str) -> String {
    let dir = std::env::temp_dir().join(format!("binx-find-{name}{llvm}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("find.bx");
    std::fs::write(&file, program).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_binx"))
        .arg("run")
        .arg(&file)
        .env("NO_COLOR", "1")
        .env("BINX_LLVM", llvm)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Texts of one, two or three letters, with or without a pattern that repeats,
/// and words cut out of them, whole or with one letter changed: most places
/// look right for a while, so both ways of searching are used.
const SAME: &str = r#"
type Dice {
  seed: Int

  var fn roll(self) {
    var s = self.seed
    s = s ^ (s << 13)
    s = s ^ ((s >> 7) & 144115188075855871)
    s = s ^ (s << 17)
    self.seed = s
  }

  fn below(self, n: Int) -> Int {
    ((self.seed >> 8) & 1048575) % n
  }
}

// Place by place: slow, and easy to believe.
fn plain(text: Bytes, word: Bytes, from: Int) -> Int {
  var at = from
  while at + word.len() <= text.len() {
    var i = 0
    while i < word.len() and text.byte(at + i) == word.byte(i) {
      i += 1
    }
    if i == word.len() {
      return at
    }
    at += 1
  }
  -1
}

// Some of its letters as capitals.
fn mix(text: String, seed: Int) -> String {
  var out: List[Byte] = []
  let b = text.to_bytes()
  for i in 0..b.len() {
    out.push((seed >> (i % 40)) & 1 == 1 ? b.byte(i) - 32 : b.byte(i))
  }
  out.to_bytes().to_string() ?? ""
}

// Is `at` the last place? The word is there, and nowhere after it.
fn is_last(text: Bytes, word: Bytes, at: Int) -> Bool {
  if word.len() == 0 {
    return at == text.len()
  }
  plain(text, word, at + 1) < 0 and (at < 0 or text.slice(at, at + word.len()) == word)
}

fn main() {
  var d = Dice(88172645463325252)
  var found = 0
  var wrong = 0
  for round in 0..6000 {
    d.roll()
    let long = round % 20 == 0
    let size = d.below(if long { 5000 } else { 200 })
    d.roll()
    let letters = 1 + d.below(3)
    d.roll()
    let period = 1 + d.below(if long { 700 } else { 9 })
    d.roll()
    let repeats = d.below(3) > 0
    var text: List[Byte] = []
    for i in 0..size {
      d.roll()
      if repeats and i >= period {
        text.push(text[i - period])
      } else {
        text.push(97 + d.below(letters))
      }
    }
    d.roll()
    let from = d.below(size + 1)
    d.roll()
    let len = d.below(size - from + 1)
    var word = text.slice(from, from + len)
    d.roll()
    if len > 0 and d.below(2) == 0 {
      d.roll()
      let changed = d.below(len)
      word[changed] = 97 + d.below(4)
    }

    let t = text.to_bytes()
    let w = word.to_bytes()
    let want = plain(t, w, 0)
    let s = t.to_string() ?? ""
    let p = w.to_string() ?? ""
    if (t.find(w) ?? -1) != want or (s.find(p) ?? -1) != want or s.contains(p) != (want >= 0) {
      wrong += 1
    }
    if want >= 0 {
      found += 1
    }

    // From the end, and from any place on.
    let last = t.find_last(w) ?? -1
    if not is_last(t, w, last) or (s.find_last(p) ?? -1) != last {
      wrong += 1
    }
    d.roll()
    let begin = d.below(size + 1)
    let next = plain(t, w, begin)
    if (t.find(w, begin) ?? -1) != next or (s.find(p, begin) ?? -1) != next {
      wrong += 1
    }

    // The first of several words: this one, some letters, and a part of the text.
    d.roll()
    var words = [p]
    for _ in 0..d.below(d.below(4) == 0 ? 40 : 4) {
      d.roll()
      let a = d.below(size + 1)
      d.roll()
      let b = a + d.below(size - a + 1)
      d.roll()
      words.push(s.slice(a, d.below(3) > 0 and b > a + 6 ? a + 6 : b))
    }
    var first = -1
    for one in words {
      let at = plain(t, one.to_bytes(), begin)
      first = at >= 0 and (first < 0 or at < first) ? at : first
    }
    if (t.find_any(words, begin) ?? -1) != first or (s.find_any(words, begin) ?? -1) != first {
      wrong += 1
    }
    let mixed = mix(s, d.seed)
    if (mixed.find_any_ignoring_case(words, begin) ?? -1) != first or (s.find_any(words) ?? -1) != (t.find_any_ignoring_case(words) ?? -1) {
      wrong += 1
    }

    // Every place it is, one after the other.
    if len > 0 {
      var parts = 1
      var at = plain(t, w, 0)
      while at >= 0 {
        parts += 1
        at = plain(t, w, at + len)
      }
      let cut = s.split(p)
      if cut.len() != parts or cut.join(p) != s or s.replace(p, "<>") != cut.join("<>") {
        wrong += 1
      }
    }
  }
  print("wrong: {wrong}, found and not found: {found > 1000 and found < 5900}")
}
"#;

#[test]
fn it_finds_what_a_plain_search_finds() {
    for llvm in ["1", "0"] {
        assert_eq!(
            run("same", SAME, llvm),
            "wrong: 0, found and not found: true\n"
        );
    }
}

/// 1 MB where every place looks right for up to 50,000 letters. Each of the
/// five took 2 seconds, on every core a visitor cared to send it to.
const HOSTILE: &str = r#"
import time

fn main() {
  let half = "a".repeat(25_000)
  let words = ["{half}{half}b", "b{half}{half}", "{half}b{half}", "{"ab".repeat(20_000)}b"]
  let texts = ["a".repeat(1_000_000), "ab".repeat(500_000)]
  let start = time.now().ns
  var found = 0
  for text in texts {
    let bytes = text.to_bytes()
    for word in words {
      if text.contains(word) or (bytes.find(word.to_bytes()) ?? -1) >= 0 {
        found += 1
      }
      found += (text.find(word) ?? 0) + text.split(word).len() - 1
      found += (text.find(word, 7) ?? 0) + (text.find_last(word) ?? 0)
      found += (text.find_any([word, "x"]) ?? 0) + (text.find_any_ignoring_case([word, "x", word]) ?? 0)
      found += text.replace(word, "").len() - text.len()
    }
  }

  // A word that's nowhere but looks right everywhere, and another one after
  // every 5,000 letters: each search ends at the near one.
  let marked = "{"a".repeat(5000)}x".repeat(1600)
  let two = ["a".repeat(6000), "x"]
  var at = 0
  while at < marked.len() {
    let next = marked.find_any(two, at) ?? marked.len()
    if next < marked.len() and (marked.find_any_ignoring_case(two, at) ?? -1) == next {
      found += 1
    }
    at = next + 1
  }
  let ms = (time.now().ns - start) / 1_000_000
  print("{found} {if ms < 2_000 { "quick" } else { "slow: {ms} ms" }}")
}
"#;

#[test]
fn no_text_makes_it_slow() {
    assert_eq!(run("hostile", HOSTILE, "1"), "1600 quick\n");
}

/// `find` from a place on, and `find_last`: at the ends, with an empty word, and
/// in the three engines. A place outside the text is a mistake, and said.
const PLACES: &str = r#"
fn main() {
  let text = "Laval, Montréal, Laval"
  print("{text.find("Laval") ?? -1} {text.find("Laval", 1) ?? -1} {text.find("Laval", 19) ?? -1}")
  print("{text.find_last("Laval") ?? -1} {text.find_last("é") ?? -1} {text.find_last("Gatineau") ?? -1}")
  print("{text.find("", 3) ?? -1} {text.find("", 23) ?? -1} {text.find_last("") ?? -1} {"".find_last("") ?? -1}")
  let b = text.to_bytes()
  print("{b.find("Laval".to_bytes(), 18) ?? -1} {b.find_last(", ".to_bytes()) ?? -1} {b.find_last(b) ?? -1}")

  // Each one, as PHP's strpos with an offset.
  var at = text.find("al") ?? -1
  var places = ""
  while at >= 0 {
    places = "{places}{at} "
    at = text.find("al", at + 2) ?? -1
  }
  print(places)
  print(text.find("a", 24) ?? -1)
}
"#;

#[test]
fn from_a_place_on_and_from_the_end() {
    let dir = std::env::temp_dir().join(format!("binx-find-places-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("places.bx"), PLACES).unwrap();
    for (how, llvm) in [("run", "1"), ("run", "0"), ("interp", "1")] {
        let o = Command::new(env!("CARGO_BIN_EXE_binx"))
            .args([how, "places.bx"])
            .current_dir(&dir)
            .env("NO_COLOR", "1")
            .env("BINX_LLVM", llvm)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "0 18 -1\n18 12 -1\n3 23 23 0\n18 16 0\n3 14 21 \n",
            "{how} {llvm}"
        );
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(
            said.contains("`find` can't begin at byte 24: there are 23 bytes"),
            "{how} {llvm}: {said}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

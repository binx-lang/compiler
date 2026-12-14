use std::collections::HashMap;
fn ints() -> i64 {
    let mut m: HashMap<i64, i64> = HashMap::new();
    let mut x: i64 = 1;
    for i in 0..1_000_000 { x = (x * 1_103_515_245 + 12_345) % 2_147_483_648; m.insert(x, i); }
    let mut hits: i64 = 0; let mut y: i64 = 1;
    for i in 0..10_000_000i64 {
        y = (y * 1_103_515_245 + 12_345) % 2_147_483_648;
        if i % 2 == 0 { hits += *m.get(&y).unwrap_or(&0); } else { hits += *m.get(&i).unwrap_or(&1); }
        hits %= 1_000_000_007;
    }
    let mut z: i64 = 1;
    for _ in 0..500_000 { z = (z * 1_103_515_245 + 12_345) % 2_147_483_648; m.remove(&z); }
    hits + m.len() as i64
}
fn strings() -> i64 {
    let mut m: HashMap<String, i64> = HashMap::new();
    for i in 0..200_000 { m.insert(format!("key-{i}"), i); }
    let mut total: i64 = 0;
    for round in 0..5 { for i in 0..200_000 { total += *m.get(&format!("key-{}", i + round)).unwrap_or(&0); } }
    total + m.len() as i64
}
fn main() { println!("{}", ints()); println!("{}", strings()); }

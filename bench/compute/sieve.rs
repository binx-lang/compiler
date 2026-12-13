fn sieve(limit: usize) -> i64 {
    let mut marks: Vec<bool> = Vec::new();
    for _ in 0..limit {
        marks.push(true);
    }
    let mut count = 0;
    let mut i = 2;
    while i < limit {
        if marks[i] {
            count += 1;
            let mut j = i * i;
            while j < limit {
                marks[j] = false;
                j += i;
            }
        }
        i += 1;
    }
    count
}

fn main() {
    let mut total = 0;
    for _ in 0..10 {
        total += sieve(20000000);
    }
    println!("primes found: {}", total);
}

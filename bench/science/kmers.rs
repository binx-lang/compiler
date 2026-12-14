// The core of k-mer counting (see kmers.bx).
fn main() {
    let (n, k): (i64, u32) = (200_000_000, 8);
    let size: i64 = 4i64.pow(k);
    let mut counts = vec![0i64; size as usize];
    let (mut x, mut code): (i64, i64) = (42, 0);
    for i in 0..n {
        x = (x * 1103515245 + 12345) % 2147483648;
        code = (code * 4 + x / 65536 % 4) % size;
        if i >= k as i64 - 1 {
            counts[code as usize] += 1;
        }
    }
    let mut best = 0;
    let mut distinct = 0;
    for i in 0..counts.len() {
        if counts[i] > counts[best] {
            best = i;
        }
        if counts[i] > 0 {
            distinct += 1;
        }
    }
    println!("distinct {distinct}, most frequent {best} x {}", counts[best]);
}

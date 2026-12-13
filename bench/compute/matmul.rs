fn matmul(a: &[i64], b: &[i64], n: usize) -> Vec<i64> {
    let mut c = vec![0i64; n * n];
    for i in 0..n {
        for k in 0..n {
            let x = a[i * n + k];
            for j in 0..n {
                c[i * n + j] += x * b[k * n + j];
            }
        }
    }
    c
}

fn main() {
    let n = 300;
    let a: Vec<i64> = (0..n * n).map(|i| (i % 7) as i64).collect();
    let b: Vec<i64> = (0..n * n).map(|i| (i % 5) as i64).collect();
    let mut check = 0;
    for r in 0..5 {
        let c = matmul(&a, &b, n);
        check += c[r * 1000 + 17];
    }
    println!("check: {}", check);
}

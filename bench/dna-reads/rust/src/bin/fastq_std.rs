//! The same FASTQ statistics as fastq_stats.bx, with Rust's standard library.
use std::io::{BufRead, BufReader};

fn main() {
    let path = std::env::args().nth(1).expect("usage: fastq_std FILE.fastq");
    let f = BufReader::with_capacity(1 << 16, std::fs::File::open(&path).expect("open"));
    let k = 11;
    let mask: u64 = (1 << (2 * k)) - 1;
    let mut counts = vec![0i64; 1 << (2 * k)];
    let mut codes = [-1i64; 256];
    codes[b'A' as usize] = 0;
    codes[b'C' as usize] = 1;
    codes[b'G' as usize] = 2;
    codes[b'T' as usize] = 3;
    let (mut reads, mut bases, mut gc, mut qual) = (0i64, 0i64, 0i64, 0i64);
    for (line_no, line) in f.split(b'\n').enumerate() {
        let line = line.expect("read");
        match line_no % 4 {
            1 => {
                reads += 1;
                bases += line.len() as i64;
                let (mut kmer, mut have) = (0u64, 0);
                for &b in &line {
                    let c = codes[b as usize];
                    if c < 0 {
                        have = 0;
                        continue;
                    }
                    if c == 1 || c == 2 {
                        gc += 1;
                    }
                    kmer = ((kmer << 2) | c as u64) & mask;
                    have += 1;
                    if have >= k {
                        counts[kmer as usize] += 1;
                    }
                }
            }
            3 => {
                for &b in &line {
                    qual += b as i64 - 33;
                }
            }
            _ => {}
        }
    }
    report(reads, bases, gc, qual, k, &counts);
}

fn report(reads: i64, bases: i64, gc: i64, qual: i64, k: usize, counts: &[i64]) {
    let distinct = counts.iter().filter(|&&c| c > 0).count();
    let top = counts.iter().max().copied().unwrap_or(0);
    println!("reads {reads}, bases {bases}");
    println!("GC {} (x0.01 %), mean quality {} (x0.01)", gc * 10000 / bases, qual * 100 / bases);
    println!("distinct {k}-mers {distinct}, most common seen {top} times");
}

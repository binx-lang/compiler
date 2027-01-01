// The benchmark job in Rust, written the usual way: the same totals as
// totals.cbl, totals.c and the BinX version, read 1 MB at a time into one
// reused buffer.
//   rustc -C opt-level=3 totals.rs -o totals_rs && ./totals_rs cobol_benchmark.dat
use std::env;
use std::fs::File;
use std::io::Read;
use std::process;

const REC: usize = 100;
const BLOCK: usize = REC * 10_000;

fn packed(p: &[u8]) -> i64 {
    let mut n: i64 = 0;
    for &x in &p[..p.len() - 1] {
        let (hi, lo) = (x >> 4, x & 15);
        if hi > 9 || lo > 9 {
            eprintln!("bad packed decimal");
            process::exit(1);
        }
        n = n * 100 + (hi as i64) * 10 + lo as i64;
    }
    let x = p[p.len() - 1];
    let (d, sign) = (x >> 4, x & 15);
    if d > 9 || sign < 10 {
        eprintln!("bad packed decimal");
        process::exit(1);
    }
    n = n * 10 + d as i64;
    if sign == 13 || sign == 11 { -n } else { n }
}

// Fills `buf` unless the file ends first; the number of bytes read.
fn fill(f: &mut File, buf: &mut [u8]) -> usize {
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => {
                eprintln!("read: {e}");
                process::exit(1);
            }
        }
    }
    got
}

fn main() {
    let path = env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: totals_rs <file>");
        process::exit(2)
    });
    let mut f = File::open(&path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        process::exit(1)
    });
    let mut buf = vec![0u8; BLOCK];
    let (mut records, mut cents, mut negative, mut tx, mut type_a) = (0i64, 0i64, 0i64, 0i64, 0i64);
    loop {
        let n = fill(&mut f, &mut buf);
        if n == 0 {
            break;
        }
        for r in buf[..n].chunks_exact(REC) {
            let c = packed(&r[10..18]);
            cents += c;
            negative += (c < 0) as i64;
            tx += i32::from_be_bytes([r[18], r[19], r[20], r[21]]) as i64;
            type_a += (r[22] == 0xC1) as i64;
            records += 1;
        }
    }
    println!("records {records}");
    println!("balance_cents {cents}");
    println!("negative {negative}");
    println!("tx_count {tx}");
    println!("type_a {type_a}");
    println!("type_b {}", records - type_a);
}

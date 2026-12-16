// The benchmark job in Rust on every CPU core: one thread per core, each
// totalling its own part of the file (whole records), then the parts are
// added. Same totals as totals.rs.
//   rustc -C opt-level=3 totals_threads.rs -o totals_threads && ./totals_threads cobol_benchmark.dat
use std::env;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::process;
use std::thread;

const REC: usize = 100;
const BLOCK: usize = REC * 1_000;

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

// records, cents, negative, tx, type_a for bytes `from..to` of the file.
fn part(path: &str, from: u64, to: u64) -> [i64; 5] {
    let mut f = File::open(path).expect("open");
    f.seek(SeekFrom::Start(from)).expect("seek");
    let mut left = (to - from) as usize;
    let mut buf = vec![0u8; BLOCK];
    let mut t = [0i64; 5];
    while left > 0 {
        let want = left.min(BLOCK);
        f.read_exact(&mut buf[..want]).expect("read");
        left -= want;
        for r in buf[..want].chunks_exact(REC) {
            let c = packed(&r[10..18]);
            t[1] += c;
            t[2] += (c < 0) as i64;
            t[3] += i32::from_be_bytes([r[18], r[19], r[20], r[21]]) as i64;
            t[4] += (r[22] == 0xC1) as i64;
            t[0] += 1;
        }
    }
    t
}

fn main() {
    let path = env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: totals_threads <file>");
        process::exit(2)
    });
    let records = std::fs::metadata(&path).expect("size").len() / REC as u64;
    let n = thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as u64;
    let per = records.div_ceil(n);
    let t = thread::scope(|s| {
        let parts: Vec<_> = (0..n)
            .map(|i| {
                let (first, last) = ((i * per).min(records), ((i + 1) * per).min(records));
                let path = &path;
                s.spawn(move || part(path, first * REC as u64, last * REC as u64))
            })
            .collect();
        parts.into_iter().fold([0i64; 5], |mut t, h| {
            let p = h.join().expect("thread");
            for k in 0..5 {
                t[k] += p[k];
            }
            t
        })
    });
    println!("records {}", t[0]);
    println!("balance_cents {}", t[1]);
    println!("negative {}", t[2]);
    println!("tx_count {}", t[3]);
    println!("type_a {}", t[4]);
    println!("type_b {}", t[0] - t[4]);
}

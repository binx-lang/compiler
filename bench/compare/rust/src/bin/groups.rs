// 20,000 groups of 100 tokio tasks, each group with a channel of its own.
use std::time::Instant;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() {
    let t = Instant::now();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    for _ in 0..20_000 {
        let done = done_tx.clone();
        tokio::spawn(async move {
            let (tx, mut rx) = mpsc::unbounded_channel();
            for i in 0..100u64 {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(i % 7);
                });
            }
            let mut sum = 0;
            for _ in 0..100 {
                sum += rx.recv().await.unwrap();
            }
            let _ = done.send(sum);
        });
    }
    let mut sum = 0u64;
    for _ in 0..20_000 {
        sum += done_rx.recv().await.unwrap();
    }
    println!("{sum} in {} ms", t.elapsed().as_millis());
}

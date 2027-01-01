// 1,000,000 tokio tasks, all alive and waiting at once, then released.
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

#[tokio::main]
async fn main() {
    let n: u64 = 1_000_000;
    let (go_tx, go_rx) = watch::channel(false);
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let t0 = Instant::now();
    for i in 0..n {
        let mut rx = go_rx.clone();
        let tx = done_tx.clone();
        tokio::spawn(async move {
            let _ = rx.changed().await;
            let _ = tx.send(i);
        });
    }
    let t1 = Instant::now();
    tokio::time::sleep(Duration::from_millis(500)).await;
    go_tx.send(true).unwrap();
    let mut sum = 0u64;
    for _ in 0..n {
        sum += done_rx.recv().await.unwrap();
    }
    let t2 = Instant::now();
    println!(
        "spawned {n} in {} ms, all finished {} ms later, sum = {sum}",
        (t1 - t0).as_millis(),
        (t2 - t1).as_millis() - 500
    );
}

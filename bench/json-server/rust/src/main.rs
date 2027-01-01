// Same minimal HTTP as the BinX server: one tokio task per connection.
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn route(path: &[u8]) -> String {
    let (status, body) = match path {
        b"/" => ("200 OK", r#"{"message":"Hello from BinX!","version":1}"#),
        b"/health" => ("200 OK", r#"{"status":"ok"}"#),
        _ => ("404 Not Found", r#"{"status":"not found"}"#),
    };
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("0.0.0.0:8082").await.unwrap();
    loop {
        let Ok((mut s, _)) = listener.accept().await else { continue };
        let _ = s.set_nodelay(true);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            loop {
                let n = match s.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                let path = buf[..n].split(|&b| b == b' ').nth(1).unwrap_or(b"/");
                if s.write_all(route(path).as_bytes()).await.is_err() {
                    return;
                }
            }
        });
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:8099".into());
    let s = wormhole_testserver::start(&addr).await?;
    println!("http://{}/file.bin?size=1073741824", s.addr);
    std::future::pending().await
}

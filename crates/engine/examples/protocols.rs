//! Fetches the same 16 MB range over each protocol: `protocols <https url> [rounds]`
use std::time::Instant;
use wormhole_engine::connection::{Conn, header_map, resolve};
use wormhole_engine::route::{Protocol, Route, Via};

#[tokio::main]
async fn main() {
    let url: url::Url = std::env::args().nth(1).expect("url").parse().unwrap();
    let rounds: usize = std::env::args().nth(2).map_or(3, |n| n.parse().unwrap());
    let addrs = resolve(&url).await.unwrap();
    println!("{addrs:?}");
    for _ in 0..rounds {
        for protocol in [Protocol::H2, Protocol::H1] {
            let run = async {
                let t = Instant::now();
                let route = Route { source: 0, addr: addrs[0], via: Via::Direct, protocol };
                let mut c = Conn::open(&url, route).await?;
                let opened = t.elapsed();
                let mut r = c.get(&url, &header_map(&[]), Some((0, Some(16_000_000)))).await?;
                let (mut n, begun) = (0, Instant::now());
                while let Some(d) = r.body.next().await {
                    n += d.map_err(wormhole_engine::Error::Network)?.len();
                }
                let rate = n as f64 / 1e6 / begun.elapsed().as_secs_f64();
                Ok::<_, wormhole_engine::Error>(format!("{} opened in {opened:.0?}, {n} bytes, {rate:.2} MB/s", r.status))
            };
            println!("{protocol:?}: {}", run.await.unwrap_or_else(|e| format!("failed: {e}")));
        }
    }
}

//! Downloads repeatedly with the CPU kept busy, and checks every byte.
//! usage: stress <seconds> <cached|direct|mapped> <query> [bounded]
//! "bounded" limits every request to 1 MiB, the first one included.
use std::time::{Duration, Instant};
use wormhole_engine::{Options, Progress, Request, download};
use wormhole_testserver::{fill, start};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (secs, direct, query) = (a[1].parse().unwrap(), a[2] == "direct", &a[3]);
    let s = start("127.0.0.1:0").await.unwrap();
    let size = 20 * (1usize << 20) + 3;
    let mut want = vec![0; size];
    fill(&mut want, 0, 0);
    let t = Instant::now();
    let (mut runs, mut bad) = (0, 0);
    while t.elapsed() < Duration::from_secs(secs) {
        let d = tempfile::tempdir().unwrap();
        let url = format!("http://{}/f.bin?size={size}&{query}", s.addr);
        let req = Request { url, headers: vec![], dir: d.path().into(), name: None, sha256: None, existing: None, mirrors: vec![], key: None, form: None };
        let mut opts = Options { remember_hosts: false, unbuffered: direct, cached_up_to: if a[2] == "mapped" { u64::MAX } else { 0 }, ..Default::default() };
        if a.get(4).is_some_and(|x| x == "bounded") {
            (opts.bounded_start, opts.max_chunk) = (true, 1 << 20);
        }
        let o = download(req, opts, Default::default(), tokio::sync::watch::Sender::new(Progress::default())).await.unwrap();
        let got = std::fs::read(&o.path).unwrap();
        runs += 1;
        if got != want {
            bad += 1;
            let wrong: Vec<usize> = (0..size.min(got.len())).filter(|&i| got[i] != want[i]).collect();
            if let (Some(&x), Some(&y)) = (wrong.first(), wrong.last()) {
                let zeros = got[x..=y].iter().filter(|b| **b == 0).count();
                println!("  bad: bytes {x}..={y}, {zeros} of {} are zero, length {} of {size}", y - x + 1, got.len());
            }
        }
    }
    println!("{} {query}: {bad} corrupt of {runs}", a[2]);
}

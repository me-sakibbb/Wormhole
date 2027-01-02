//! Pauses a big download, prints how long that takes, resumes it, and checks every byte.
//! usage: pause <MB> <seconds until the pause> <query> [before]
//! "before" writes as version 0.4.0 did.
use std::io::Read;
use std::time::{Duration, Instant};
use wormhole_engine::{Error, Options, Progress, Request, download};
use wormhole_testserver::{fill, start};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mb, secs): (u64, f64) = (a[1].parse().unwrap(), a[2].parse().unwrap());
    let s = start("127.0.0.1:0").await.unwrap();
    let d = tempfile::tempdir().unwrap();
    let url = format!("http://{}/f.bin?size={}&{}", s.addr, mb * 1_000_000, a[3]);
    let req = Request { url, headers: vec![], dir: d.path().into(), name: None, sha256: None, existing: None, mirrors: vec![], key: None, form: None };
    let mut opts = Options { remember_hosts: false, ..Default::default() };
    if a.get(4).is_some_and(|x| x == "before") {
        opts.mapped = false;
    }
    let (cancel, progress) = (tokio_util::sync::CancellationToken::new(), tokio::sync::watch::Sender::new(Progress::default()));
    let (c, seen) = (cancel.clone(), progress.subscribe());
    let clicked = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs_f64(secs)).await;
        c.cancel();
        (Instant::now(), seen.borrow().received)
    });
    match download(req.clone(), opts.clone(), cancel, progress).await {
        Err(Error::Cancelled) => {}
        r => return println!("ended before the pause: {:?}", r.map(|o| o.elapsed)),
    }
    let (at, received) = clicked.await.unwrap();
    let paused = at.elapsed().as_secs_f64();
    let o = download(req, opts, Default::default(), tokio::sync::watch::Sender::new(Progress::default())).await.unwrap();
    let (mut f, mut got, mut want, mut pos, mut same) = (std::fs::File::open(&o.path).unwrap(), vec![0; 1 << 20], vec![0; 1 << 20], 0, true);
    loop {
        let n = f.read(&mut got).unwrap();
        if n == 0 {
            break;
        }
        fill(&mut want[..n], pos, 0);
        same &= got[..n] == want[..n];
        pos += n as u64;
    }
    same &= pos == mb * 1_000_000;
    println!("pausing after {:.1} GB took {paused:.1} s, resumed from {:.1} GB, {}", received as f64 / 1e9, o.resumed_from as f64 / 1e9, if same { "identical" } else { "CORRUPT" });
    if !same {
        std::process::exit(1);
    }
}

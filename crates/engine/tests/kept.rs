//! Alone in its program, because all downloads of a program share the connections left open.
use std::sync::atomic::Ordering::SeqCst;
use tempfile::TempDir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Options, Progress, Request, download};

#[tokio::test(flavor = "multi_thread")]
async fn the_next_download_uses_connections_left_open() {
    for keep_connections in [true, false] {
        let s = wormhole_testserver::start("127.0.0.1:0").await.unwrap();
        let mut opened = vec![];
        for _ in 0..2 {
            let dir = TempDir::new().unwrap();
            let r = Request { url: format!("http://{}/f.bin?size=30000000&cap=5000000", s.addr), dir: dir.path().into(), headers: vec![], name: None, sha256: None, existing: None, mirrors: vec![], key: None, form: None };
            let o = Options { keep_connections, start_connections: 4, max_connections: 4, remember_hosts: false, ..Default::default() };
            let o = download(r, o, CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap();
            assert_eq!(o.bytes, 30_000_000);
            opened.push(s.stats.connections.load(SeqCst));
        }
        let more = opened[1] - opened[0];
        assert!(if keep_connections { more < 4 } else { more >= 4 }, "{keep_connections}: {opened:?}");
    }
}

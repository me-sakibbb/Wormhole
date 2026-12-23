use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Error, Existing, Options, Outcome, Progress, Request, download};
use wormhole_testserver::{Server, fill, start};

const MB: u64 = 1 << 20;

async fn server() -> Server {
    start("127.0.0.1:0").await.unwrap()
}

fn request(s: &Server, query: &str, dir: &TempDir) -> Request {
    Request {
        url: format!("http://{}/file.bin?{query}", s.addr),
        headers: vec![],
        dir: dir.path().into(),
        name: None,
        sha256: None,
        existing: None,
    }
}

fn options() -> Options {
    Options { remember_hosts: false, ..Default::default() }
}

async fn get(req: Request, opts: Options) -> Result<Outcome, Error> {
    let run = download(req, opts, CancellationToken::new(), watch::Sender::new(Progress::default()));
    tokio::time::timeout(Duration::from_secs(90), run).await.expect("download hung")
}

fn check(o: &Outcome, size: u64, version: u64) {
    let got = std::fs::read(&o.path).unwrap();
    let mut want = vec![0; size as usize];
    fill(&mut want, 0, version);
    assert_eq!(got.len(), want.len());
    let bad = got.iter().zip(&want).position(|(a, b)| a != b);
    assert_eq!(bad, None, "first wrong byte");
    let left: Vec<_> = std::fs::read_dir(o.path.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "leftovers: {left:?}");
}

async fn simple(query: &str, size: u64) -> (Server, Outcome) {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let o = get(request(&s, &format!("size={size}&{query}"), &d), options()).await.unwrap();
    check(&o, size, 0);
    (s, o)
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_sizes() {
    for size in [0, 1, 4095, 65537, 3 * MB + 7, 200 * MB + 1] {
        simple("", size).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn beats_a_per_connection_cap() {
    // One connection would need 40 s.
    let (_, o) = simple("cap=1000000", 40_000_000).await;
    assert!(o.elapsed < Duration::from_secs(12), "{:?}", o.elapsed);
    assert!(o.peak_connections > 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_resets_and_latency() {
    simple("reset=1500000&latency=20", 60 * MB).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn respects_connection_limits() {
    let (s, _) = simple("maxconn=5&cap=2000000", 40 * MB).await;
    assert_eq!(s.stats.peak.load(SeqCst), 5);
    assert!(s.stats.refused.load(SeqCst) < 40, "kept hammering");
}

#[tokio::test(flavor = "multi_thread")]
async fn works_without_ranges() {
    simple("norange", 20 * MB).await;
    simple("chunked", 20 * MB + 3).await;
    simple("lie&cap=8000000", 20 * MB).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_connections_do_not_hold_up_the_end() {
    let (_, o) = simple("cap=2000000&slow=5", 60 * MB).await;
    assert!(o.elapsed < Duration::from_secs(12), "{:?}", o.elapsed);
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_when_the_file_changes() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let o = get(request(&s, &format!("size={}&cap=2000000&change=10", 30 * MB), &d), options()).await.unwrap();
    check(&o, 30 * MB, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cookies_stay_on_their_own_site() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let mut r = request(&s, "size=5000000&redirect", &d);
    r.headers = vec![("Cookie".into(), "secret=1".into()), ("Referer".into(), "http://x.test/".into())];
    get(r, options()).await.unwrap();
    let heads = s.stats.heads.lock().unwrap();
    assert!(heads[0].contains("secret=1"));
    assert!(heads[1..].iter().all(|h| !h.contains("secret") && h.contains("x.test")));
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_and_resume_keeps_progress() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let r = request(&s, &format!("size={}&cap=2000000", 60 * MB), &d);
    let mut rounds = 0;
    let o = loop {
        let cancel = CancellationToken::new();
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(900)).await;
            c.cancel();
        });
        match download(r.clone(), options(), cancel, watch::Sender::new(Progress::default())).await {
            Ok(o) => break o,
            Err(Error::Cancelled) => rounds += 1,
            Err(e) => panic!("{e}"),
        }
        assert!(rounds < 30, "no progress");
    };
    check(&o, 60 * MB, 0);
    assert!(rounds >= 1 && o.resumed_from > 0);
    let sent = s.stats.sent.load(SeqCst);
    assert!(sent < 90 * MB, "fetched too much again: {sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn checksum_and_missing_files_are_reported() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let mut r = request(&s, "size=1000", &d);
    r.sha256 = Some("00".repeat(32));
    assert!(matches!(get(r, options()).await, Err(Error::Checksum { .. })));
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    // A correct one, hashed while downloading.
    use sha2::{Digest, Sha256};
    let mut data = vec![0; 30_000_000];
    fill(&mut data, 0, 0);
    let mut r = request(&s, "size=30000000&cap=2000000", &d);
    r.sha256 = Some(wormhole_engine::hasher::hex(&Sha256::digest(&data)));
    check(&get(r, options()).await.unwrap(), 30_000_000, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unchanged_files_are_copied_not_downloaded() {
    let (s, d, d2) = (server().await, TempDir::new().unwrap(), TempDir::new().unwrap());
    let first = get(request(&s, "size=9000000&cap=3000000", &d), options()).await.unwrap();
    let mut again = request(&s, "size=9000000&cap=3000000", &d2);
    again.existing = Some(Existing { path: first.path, len: 9_000_000, etag: first.etag.unwrap() });
    let o = get(again.clone(), options()).await.unwrap();
    assert!(o.copied);
    check(&o, 9_000_000, 0);
    again.existing.as_mut().unwrap().etag = "\"other\"".into();
    assert!(!get(again, options()).await.unwrap().copied);
}

#[tokio::test(flavor = "multi_thread")]
async fn speed_limit_is_respected() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let o = options();
    o.limiter.set(5_000_000);
    let o = get(request(&s, "size=15000000", &d), o).await.unwrap();
    // Only the lower bound shows the limit works; a busy PC can always be slower.
    assert!(o.elapsed.as_secs_f64() > 2.4, "{:?}", o.elapsed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_line_keeps_connections_low() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let t = Instant::now();
    let o = get(request(&s, &format!("size={}&total=20000000", 160_000_000), &d), options()).await.unwrap();
    // 8 s is the theoretical best.
    assert!(t.elapsed() < Duration::from_millis(9500), "{:?}", t.elapsed());
    // 32 is normal. One noisy reading may double it once more, but never to the maximum.
    assert!(o.peak_connections <= 64, "{}", o.peak_connections);
}

#[tokio::test(flavor = "multi_thread")]
async fn cached_writes_are_correct() {
    // The other tests use the default, which bypasses the Windows cache.
    let (s, d) = (server().await, TempDir::new().unwrap());
    let r = request(&s, &format!("size={}&reset=700001", 50 * MB + 123), &d);
    let o = get(r, Options { unbuffered: false, ..options() }).await.unwrap();
    check(&o, 50 * MB + 123, 0);
}

/// The first reply is open-ended, so its connection carries on from piece to piece.
/// Bytes that arrive across a boundary must not be lost.
#[tokio::test(flavor = "multi_thread")]
async fn one_connection_crosses_piece_boundaries_intact() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    for i in 0..5 {
        let size = 20 * MB + 3 + i;
        let o = Options { start_connections: 1, max_connections: 1, adaptive: false, ..options() };
        let o = get(request(&s, &format!("size={size}"), &d), o).await.unwrap();
        check(&o, size, 0);
        std::fs::remove_file(o.path).unwrap();
    }
}

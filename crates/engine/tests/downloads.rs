use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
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
        mirrors: vec![],
        key: None,
        form: None,
    }
}

fn options() -> Options {
    Options { remember_hosts: false, ..Default::default() }
}

/// Tests that judge speed run alone, because the others would slow them down.
static QUIET: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

async fn run(req: Request, opts: Options) -> Result<Outcome, Error> {
    let run = download(req, opts, CancellationToken::new(), watch::Sender::new(Progress::default()));
    tokio::time::timeout(Duration::from_secs(90), run).await.expect("download hung")
}

async fn get(req: Request, opts: Options) -> Result<Outcome, Error> {
    let _others_welcome = QUIET.read().await;
    run(req, opts).await
}

async fn get_alone(req: Request, opts: Options) -> Result<Outcome, Error> {
    let _alone = QUIET.write().await;
    run(req, opts).await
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
    let _others_welcome = QUIET.read().await;
    measured(query, size).await
}

async fn simple_alone(query: &str, size: u64) -> (Server, Outcome) {
    let _alone = QUIET.write().await;
    measured(query, size).await
}

async fn measured(query: &str, size: u64) -> (Server, Outcome) {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let o = run(request(&s, &format!("size={size}&{query}"), &d), options()).await.unwrap();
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
    let (_, o) = simple_alone("cap=1000000", 40_000_000).await;
    assert!(o.elapsed < Duration::from_secs(12), "{:?}", o.elapsed);
    assert!(o.peak_connections > 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_exceeds_a_chosen_maximum() {
    for max in [1, 20] {
        let (s, d) = (server().await, TempDir::new().unwrap());
        let o = Options { start_connections: 16.min(max), max_connections: max, ..options() };
        let size = 4_000_000 * max as u64;
        let o = get(request(&s, &format!("size={size}&cap=1000000"), &d), o).await.unwrap();
        check(&o, size, 0);
        assert!(o.peak_connections <= max, "{} of {max}", o.peak_connections);
    }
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

/// Some video sites answer every range request for a playlist like this.
#[tokio::test(flavor = "multi_thread")]
async fn asks_again_when_a_partial_reply_does_not_say_which_part() {
    for size in [1, 300, 5 * MB + 3] {
        let (s, _) = simple("vague", size).await;
        let heads = s.stats.heads.lock().unwrap();
        assert_eq!(heads.len(), 2);
        assert!(!heads[1].to_ascii_lowercase().contains("range:"), "{}", heads[1]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_connections_do_not_hold_up_the_end() {
    let (_, o) = simple_alone("cap=2000000&slow=5", 60 * MB).await;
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
    let r = request(&s, &format!("size={}&cap=1000000", 60 * MB), &d);
    let mut rounds = 0;
    let o = loop {
        let cancel = CancellationToken::new();
        let c = cancel.clone();
        let (tx, mut rx) = watch::channel(Progress::default());
        tokio::spawn(async move {
            // Every pause drops what is under way, so this allows about three.
            if rx.wait_for(|p| p.received > 18 * MB).await.is_ok() {
                c.cancel();
            }
        });
        match download(r.clone(), options(), cancel, tx).await {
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

/// Downloads until some data has arrived, then pauses.
async fn part_of(r: &Request, bytes: u64) {
    let cancel = CancellationToken::new();
    let (tx, mut rx) = watch::channel(Progress::default());
    let c = cancel.clone();
    tokio::spawn(async move {
        if rx.wait_for(|p| p.done > bytes).await.is_ok() {
            c.cancel();
        }
    });
    let _others_welcome = QUIET.read().await;
    assert!(matches!(download(r.clone(), options(), cancel, tx).await, Err(Error::Cancelled)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_page_never_replaces_a_partial_file() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let mut r = request(&s, &format!("size={}&cap=2000000", 60 * MB), &d);
    r.key = Some("film".into());
    part_of(&r, 10 * MB).await;
    let good = std::mem::replace(&mut r.url, format!("http://{}/file.bin?html=0", s.addr));
    let e = get(r.clone(), options()).await.unwrap_err();
    assert!(matches!(e, Error::NotTheFile), "{e}");
    r.url = good;
    let o = get(r, options()).await.unwrap();
    assert!(o.resumed_from > 10 * MB, "the partial file was lost");
    check(&o, 60 * MB, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_reply_of_unknown_length_is_tried_again() {
    // The limit must not include the time spent waiting for tests that run alone.
    let _others_welcome = QUIET.read().await;
    for query in ["chunked&stall=1", "norange&stall=1"] {
        tokio::time::timeout(Duration::from_secs(30), measured(query, 3 * MB)).await.expect("hung");
    }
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
    let o = get_alone(request(&s, "size=15000000", &d), o).await.unwrap();
    // Only the lower bound shows the limit works; a busy PC can always be slower.
    assert!(o.elapsed.as_secs_f64() > 2.4, "{:?}", o.elapsed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_line_keeps_connections_low() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let o = get_alone(request(&s, &format!("size={}&total=20000000", 160_000_000), &d), options()).await.unwrap();
    // 8 s is the theoretical best.
    assert!(o.elapsed < Duration::from_millis(9500), "{:?}", o.elapsed);
    // 32 is normal. One noisy reading may double it once more, but never to the maximum.
    assert!(o.peak_connections <= 64, "{}", o.peak_connections);
    // Whatever is sent twice or thrown away costs time here. Usually it is below 0.5%.
    let wasted = s.stats.sent.load(SeqCst) - 160_000_000;
    assert!(wasted < 3_200_000, "{wasted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_open_during_the_first_request() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let _others_welcome = QUIET.read().await;
    let download = run(request(&s, &format!("size={}&latency=1500", 20 * MB), &d), options());
    let early = async {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        (s.stats.connections.load(SeqCst), s.stats.requests.load(SeqCst))
    };
    let (o, (connections, requests)) = tokio::join!(download, early);
    check(&o.unwrap(), 20 * MB, 0);
    // Like a browser, because the address might only be a redirect. Nothing is asked of them yet.
    assert_eq!((connections, requests), (6, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn cached_and_direct_writes_are_correct() {
    // Which one is the default depends on the size of the file and the free memory.
    for (unbuffered, cached_up_to, mapped) in [(false, 0, true), (true, 0, true), (true, u64::MAX, false), (true, u64::MAX, true)] {
        let (s, d) = (server().await, TempDir::new().unwrap());
        let r = request(&s, &format!("size={}&reset=700001", 50 * MB + 123), &d);
        let o = get(r, Options { unbuffered, cached_up_to, mapped, ..options() }).await.unwrap();
        check(&o, 50 * MB + 123, 0);
    }
}

/// Windows refuses to open sparse disc images, so those are ready only when the mark is gone.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn finished_files_do_not_stay_sparse() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    // Nor temporary: backup programs may skip such files.
    let sparse = |o: &Outcome| std::os::windows::fs::MetadataExt::file_attributes(&o.path.metadata().unwrap()) & (0x200 | 0x100) != 0;
    let r = Request { name: Some("a.ISO".into()), ..request(&s, &format!("size={}", 20 * MB), &d) };
    let o = get(r, options()).await.unwrap();
    assert!(!sparse(&o));
    let o = get(Request { name: Some("a.bin".into()), ..request(&s, &format!("size={}", 20 * MB), &d) }, options()).await.unwrap();
    wormhole_engine::platform::finish_later_work();
    assert!(!sparse(&o));
}

/// Windows refuses to start a program that somebody has open for writing.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_can_be_started_at_once() {
    use std::os::windows::fs::OpenOptionsExt;
    let (s, d) = (server().await, TempDir::new().unwrap());
    for i in 0..5 {
        let r = Request { name: Some(format!("{i}.exe")), ..request(&s, &format!("size={}", 60 * MB), &d) };
        let o = get(r, options()).await.unwrap();
        let read_and_delete = 5;
        std::fs::OpenOptions::new().read(true).share_mode(read_and_delete).open(&o.path).unwrap();
        let mark = std::fs::read_to_string(format!("{}:Zone.Identifier", o.path.display())).unwrap();
        assert!(mark.contains("ZoneId=3"), "{mark}");
    }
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

fn sha(size: u64) -> String {
    use sha2::Digest;
    let mut data = vec![0; size as usize];
    fill(&mut data, 0, 0);
    wormhole_engine::hasher::hex(&sha2::Sha256::digest(&data))
}

fn bytes_from(o: &Outcome, what: &str) -> u64 {
    o.routes.iter().filter(|r| r.label.contains(what)).map(|r| r.bytes).sum()
}

const SLOW: &str = "size=41943040&cap=1000000&maxconn=8";

#[tokio::test(flavor = "multi_thread")]
async fn announced_mirrors_share_the_work() {
    let (a, b, d) = (server().await, server().await, TempDir::new().unwrap());
    let mut r = request(&a, &format!("{SLOW}&link={}", b.addr.port()), &d);
    r.headers = vec![("Cookie".into(), "secret=1".into())];
    let o = get_alone(r, options()).await.unwrap();
    check(&o, 40 * MB, 0);
    assert!(bytes_from(&o, "mirror 1") > 20 * MB, "{:?}", o.routes);
    let heads = b.stats.heads.lock().unwrap();
    assert!(heads.iter().all(|h| !h.contains("secret")), "cookies reached a mirror");
}

#[tokio::test(flavor = "multi_thread")]
async fn unproven_mirrors_are_not_used() {
    // No checksum, and an ETag that differs, is missing, or a different length.
    for query in ["size=41943040&change=0", "size=41943040&notag", "size=41943041"] {
        let (a, b, d) = (server().await, server().await, TempDir::new().unwrap());
        let mut r = request(&a, SLOW, &d);
        r.mirrors = vec![format!("http://{}/m.bin?{query}", b.addr)];
        let o = get(r, options()).await.unwrap();
        check(&o, 40 * MB, 0);
        assert_eq!(bytes_from(&o, "mirror"), 0, "{query}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrupt_mirror_is_caught_and_dropped() {
    let (a, b, d) = (server().await, server().await, TempDir::new().unwrap());
    let mut r = request(&a, "size=41943040&cap=2000000", &d);
    r.mirrors = vec![format!("http://{}/m.bin?size=41943040&cap=8000000&data=5", b.addr)];
    r.sha256 = Some(sha(40 * MB));
    let o = get(r, options()).await.unwrap();
    check(&o, 40 * MB, 0);
    assert!(o.received > 50 * MB, "the mirror was never used, so this proved nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn metalink_files_lead_to_the_real_file() {
    let (a, b, d) = (server().await, server().await, TempDir::new().unwrap());
    // The first address is dead.
    let q = format!("ports=1,{},{}&size=41943040&with=cap.2000000&sha={}", a.addr.port(), b.addr.port(), sha(40 * MB));
    let mut r = request(&a, "", &d);
    r.url = format!("http://{}/x.meta4?{q}", a.addr);
    let o = get_alone(r, options()).await.unwrap();
    check(&o, 40 * MB, 0);
    assert_eq!(o.path.file_name().unwrap(), "meta.bin");
    assert!(bytes_from(&o, "mirror 1") > 5 * MB, "{:?}", o.routes);
}

/// A small proxy that speaks both CONNECT and SOCKS5, and demands a login.
async fn proxy() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            tokio::spawn(async move {
                let first = c.read_u8().await?;
                let target = if first == 5 {
                    let mut two = [0; 2];
                    c.read_exact(&mut two).await?;
                    c.write_all(&[5, 2]).await?;
                    let mut login = [0; 11];
                    c.read_exact(&mut login).await?;
                    assert_eq!(&login, b"\x01\x04user\x04p@ss");
                    c.write_all(&[1, 0]).await?;
                    let mut head = [0; 5];
                    c.read_exact(&mut head).await?;
                    let mut name = vec![0; head[4] as usize];
                    c.read_exact(&mut name).await?;
                    let port = c.read_u16().await?;
                    c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                    format!("{}:{port}", String::from_utf8(name).unwrap())
                } else {
                    let mut head = vec![first];
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(c.read_u8().await?);
                    }
                    let head = String::from_utf8(head).unwrap();
                    assert!(head.contains("Proxy-Authorization: Basic dXNlcjpwQHNz\r\n"), "{head}");
                    c.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                    head.split(' ').nth(1).unwrap().to_string()
                };
                let mut s = tokio::net::TcpStream::connect(target).await?;
                tokio::io::copy_bidirectional(&mut c, &mut s).await
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn proxies_carry_part_of_the_file() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let (port, second) = (proxy().await, proxy().await);
    let mut o = options();
    // The last one does not exist and must not get in the way.
    for p in [format!("socks5://user:p%40ss@127.0.0.1:{port}"), format!("http://user:p%40ss@127.0.0.1:{second}"), "http://127.0.0.1:1".into()] {
        o.proxies.push(std::sync::Arc::new(p.parse().unwrap()));
    }
    let o = get_alone(request(&s, "size=41943040&cap=300000", &d), o).await.unwrap();
    check(&o, 40 * MB, 0);
    assert!(bytes_from(&o, "through socks5") > MB && bytes_from(&o, "through http 127") > MB, "{:?}", o.routes);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_better_mirror_wins_over_busy_connections() {
    let (a, b, d) = (server().await, server().await, TempDir::new().unwrap());
    let mut r = request(&a, "size=62914560&cap=300000", &d);
    r.mirrors = vec![format!("http://{}/m.bin?size=62914560&cap=1500000", b.addr)];
    // No connections to spare, as when the best number is already known.
    let o = get_alone(r, Options { start_connections: 32, max_connections: 32, max_chunk: MB, ..options() }).await.unwrap();
    check(&o, 60 * MB, 0);
    // About 18 MB if connections only moved between pieces, and far less if they never did.
    assert!(bytes_from(&o, "mirror") > 25_000_000, "{:?}", o.routes);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bounded_first_request_gets_the_whole_file() {
    for query in ["", "norange", "vague", "chunked", "lie", "reset=700001", "cap=8000000"] {
        for size in [0, 1, MB, 7 * MB + 3] {
            let (s, dir) = (server().await, TempDir::new().unwrap());
            let opts = Options { bounded_start: true, max_chunk: MB, ..options() };
            let o = get(request(&s, &format!("size={size}&{query}"), &dir), opts).await.unwrap();
            check(&o, size, 0);
            let heads = s.stats.heads.lock().unwrap();
            assert!(heads[0].to_ascii_lowercase().contains("range: bytes=0-1048575"), "{}", heads[0]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_opened_early_is_used() {
    // First, because the connection is kept only for a while.
    let _others_welcome = QUIET.read().await;
    for warm in [true, false] {
        let (s, dir) = (server().await, TempDir::new().unwrap());
        let r = request(&s, "size=1000", &dir);
        let url = url::Url::parse(&r.url).unwrap();
        wormhole_engine::warm::warm(&url).await;
        wormhole_engine::warm::warm(&url).await; // Does not open a second one.
        let o = run(r, Options { warm, preconnect: false, ..options() }).await.unwrap();
        check(&o, 1000, 0);
        assert_eq!(s.stats.connections.load(SeqCst), if warm { 1 } else { 2 });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_the_server_closed_does_no_harm() {
    let (s, dir) = (server().await, TempDir::new().unwrap());
    // Accepts one connection, closes it, and leaves the address to nobody.
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = dead.local_addr().unwrap();
    let url = url::Url::parse(&format!("http://{addr}/f.bin")).unwrap();
    let close = tokio::spawn(async move { drop(dead.accept().await) });
    wormhole_engine::warm::warm(&url).await;
    close.await.unwrap();
    // The same address now answers properly.
    let again = tokio::net::TcpListener::bind(addr).await.unwrap();
    let to = s.addr;
    tokio::spawn(async move {
        while let Ok((mut a, _)) = again.accept().await {
            tokio::spawn(async move {
                let mut b = tokio::net::TcpStream::connect(to).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
            });
        }
    });
    let mut r = request(&s, "size=1000", &dir);
    r.url = r.url.replace(&s.addr.to_string(), &addr.to_string());
    check(&get(r, options()).await.unwrap(), 1000, 0);
}

/// Each of these once failed or gave a wrong file.
#[tokio::test(flavor = "multi_thread")]
async fn odd_servers_give_the_right_file() {
    for query in ["noranges=400", "noranges=403", "noranges=405", "noranges=416", "noranges=500", "noranges=501", "ok=203&norange", "short=300000", "short=2000000&cap=3000000", "gzip", "pass", "pass&redirect"] {
        let size = 5 * MB + 3;
        let (s, d) = (server().await, TempDir::new().unwrap());
        match get(request(&s, &format!("size={size}&{query}"), &d), options()).await {
            Ok(o) => check(&o, size, 0),
            Err(e) => panic!("{query}: {e}"),
        }
    }
}

/// The same servers, when half of the file is already there.
#[tokio::test(flavor = "multi_thread")]
async fn odd_servers_allow_resuming() {
    for query in ["short=2000000", "pass", "noranges=400", "chunked"] {
        let size = 20 * MB + 3;
        let (s, d) = (server().await, TempDir::new().unwrap());
        let r = || request(&s, &format!("size={size}&cap=2000000&{query}"), &d);
        part_of(&r(), 3 * MB).await;
        match get(r(), options()).await {
            Ok(o) => check(&o, size, 0),
            Err(e) => panic!("{query}: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_in_the_address_is_used_on_its_own_site_only() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let mut r = request(&s, "size=3000000&login", &d);
    assert!(matches!(get(r.clone(), options()).await, Err(Error::Status(401))));
    r.url = r.url.replace("http://", "http://me:p%20w@");
    check(&get(r.clone(), options()).await.unwrap(), 3_000_000, 0);
    // The redirect leads to another site, which must not see the password.
    r.url = r.url.replace("login", "redirect");
    get(r, options()).await.unwrap();
    let heads = s.stats.heads.lock().unwrap();
    assert!(heads.iter().filter(|h| h.contains("host: localhost")).all(|h| !h.to_lowercase().contains("authorization")), "{heads:?}");
}

/// A .gz file is a file of its own. Some servers mark it as compressed all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_gz_file_stays_as_it_is() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let mut r = request(&s, "size=100000&gzip", &d);
    r.url = r.url.replace("file.bin", "file.tar.gz");
    let o = get(r, options()).await.unwrap();
    assert!(std::fs::read(&o.path).unwrap().starts_with(&[0x1f, 0x8b]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_form_is_sent_once_and_brings_its_file() {
    let (s, d) = (server().await, TempDir::new().unwrap());
    let form = Some(wormhole_engine::Form { mime: "application/x-www-form-urlencoded".into(), data: b"a=1".to_vec() });
    let with = |query: &str| Request { form: form.clone(), ..request(&s, query, &d) };
    check(&get(with(&format!("form=a.1&size={}", 5 * MB)), options()).await.unwrap(), 5 * MB, 0);
    assert_eq!(s.stats.requests.load(SeqCst), 1);
    // A broken connection is not mended by sending it again.
    let e = get(with("form=a.1&reset=700001&size=20000000"), options()).await;
    assert!(matches!(e, Err(Error::Network(_))), "{e:?}");
    assert_eq!(s.stats.requests.load(SeqCst), 2);
}

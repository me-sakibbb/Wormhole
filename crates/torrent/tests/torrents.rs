//! Torrents served from this PC only.
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{CreateTorrentOptions, create_torrent};
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Error, Options, Outcome, Progress, Result};
use wormhole_testserver::{Server, fill, start_dir};
use wormhole_torrent::{Engine, Job};

/// Files with awkward sizes, so that pieces span several of them.
const FILES: [(&str, usize); 4] = [("a.bin", 3_000_001), ("sub dir/b.bin", 17), ("sub dir/c.bin", 9_000_000), ("d.bin", 1)];

struct Rig {
    server: Server,
    _site: TempDir,
    to: TempDir,
    torrent: Vec<u8>,
}

/// A torrent whose only source is a web server. `list` names it relative to the server.
async fn rig(path: &str, list: &str, query: &str) -> Rig {
    let site = TempDir::new().unwrap();
    let film = site.path().join("My film");
    std::fs::create_dir_all(film.join("sub dir")).unwrap();
    for (i, (name, size)) in FILES.iter().enumerate() {
        let mut data = vec![0; *size];
        fill(&mut data, 0, i as u64);
        std::fs::write(film.join(name), data).unwrap();
    }
    // The server decodes nothing, so it also needs the encoded names.
    std::fs::create_dir_all(site.path().join("My%20film/sub%20dir")).unwrap();
    for (name, _) in FILES {
        std::fs::copy(film.join(name), site.path().join("My%20film").join(name.replace(' ', "%20"))).unwrap();
    }
    let options = CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(1 << 18) };
    let made = create_torrent(&site.path().join(path), options, &BlockingSpawner::new(4)).await.unwrap();
    let server = start_dir("127.0.0.1:0", site.path(), query).await.unwrap();
    let mut torrent = made.as_bytes().unwrap().to_vec();
    let url = format!("http://{}/{list}", server.addr);
    assert_eq!(torrent.pop(), Some(b'e'));
    torrent.extend(format!("8:url-list{}:{url}e", url.len()).bytes());
    Rig { server, _site: site, to: TempDir::new().unwrap(), torrent }
}

async fn get(r: &Rig, engine: &Engine, cancel: &CancellationToken) -> Result<Outcome> {
    let job = Job {
        url: "magnet:?xt=urn:btih:test".into(),
        torrent: Some(r.torrent.clone()),
        headers: vec![],
        dir: r.to.path().into(),
        name: None,
        web_seeds: true,
    };
    let run = engine.download(job, Options::default(), cancel.clone(), watch::Sender::new(Progress::default()));
    tokio::time::timeout(Duration::from_secs(60), run).await.expect("hung")
}

fn check(at: &Path, version: usize, size: usize) {
    let mut want = vec![0; size];
    fill(&mut want, 0, version as u64);
    assert!(std::fs::read(at).unwrap() == want, "{at:?} is wrong");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_comes_from_a_web_server_alone() {
    let r = rig("My film", "", "reset=600000").await;
    let o = get(&r, &Engine::for_tests().await.unwrap(), &CancellationToken::new()).await.unwrap();
    assert_eq!(o.path, r.to.path().join("My film"));
    for (i, (name, size)) in FILES.iter().enumerate() {
        check(&o.path.join(name), i, *size);
    }
    assert_eq!(std::fs::read_dir(r.to.path()).unwrap().count(), 1, "leftovers");
    assert_eq!(o.routes[1].bytes, o.received, "all of it came over HTTP");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_single_file_resumes() {
    let r = rig("My film/sub dir/c.bin", "My%20film/sub%20dir/c.bin", "total=6000000").await;
    let engine = Engine::for_tests().await.unwrap();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        stop.cancel();
    });
    assert!(matches!(get(&r, &engine, &cancel).await, Err(Error::Cancelled)));
    let o = get(&r, &engine, &CancellationToken::new()).await.unwrap();
    assert!(o.resumed_from > 0, "started again");
    check(&o.path, 2, FILES[2].1);
    assert_eq!(o.path, r.to.path().join("c.bin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_data_is_never_accepted() {
    // The server has another file under that name.
    let r = rig("My film/sub dir/c.bin", "My%20film/a.bin", "").await;
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        stop.cancel();
    });
    assert!(get(&r, &Engine::for_tests().await.unwrap(), &cancel).await.is_err());
    assert!(r.server.stats.requests.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert!(!r.to.path().join("c.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_that_nobody_shares_says_so() {
    let r = rig("My film", "", "").await;
    let job = Job {
        url: "magnet:?xt=urn:btih:test".into(),
        torrent: Some(r.torrent.clone()),
        headers: vec![],
        dir: r.to.path().into(),
        name: None,
        web_seeds: false,
    };
    let engine = Engine::for_tests().await.unwrap();
    let run = engine.download(job, Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default()));
    let e = tokio::time::timeout(Duration::from_secs(40), run).await.expect("hung").unwrap_err();
    assert!(matches!(e, Error::Known(wormhole_engine::Cause::NoPeers, _)), "{e}");
}

//! Has its own process, because it changes where Wormhole remembers servers.
use std::sync::atomic::Ordering::SeqCst;
use tempfile::TempDir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Error, Options, Outcome, Progress, Request, Result, download};
use wormhole_testserver::{Server, fill, start};

const SIZE: u64 = 18_000_000;

async fn get(s: &Server, dir: &TempDir, path: &str, query: &str, key: Option<String>) -> Result<Outcome> {
    let opts = Options { heed_limits: key.is_none(), ..Default::default() };
    let req = Request {
        url: format!("http://{}/{path}?size={SIZE}&cap=4000000&{query}", s.addr),
        headers: vec![],
        dir: dir.path().into(),
        name: None,
        sha256: None,
        existing: None,
        mirrors: vec![],
        key,
        form: None,
    };
    download(req, opts, CancellationToken::new(), watch::Sender::new(Progress::default())).await
}

#[test]
fn a_site_that_limits_its_links_gets_one_connection_next_time() {
    let (data, dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    // SAFETY: no other thread exists yet that could read the environment.
    unsafe { std::env::set_var("LOCALAPPDATA", data.path()) };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let s = start("127.0.0.1:0").await.unwrap();
        let limited = data.path().join("Wormhole/limited.json");

        // The links of video tracks expire anyway, so they prove nothing about the site.
        let e = get(&s, &dir, "video.bin", "uses=12", Some("track".into())).await.unwrap_err();
        assert!(matches!(e, Error::Status(403)), "{e}");
        assert!(!limited.exists());

        let e = get(&s, &dir, "first.bin", "uses=12", None).await.unwrap_err();
        assert!(matches!(e, Error::LinkUsedUp), "{e}");
        assert!(limited.exists());

        let before = s.stats.requests.load(SeqCst);
        let o = get(&s, &dir, "second.bin", "uses=1", None).await.unwrap();
        assert_eq!(s.stats.requests.load(SeqCst) - before, 1);
        let mut want = vec![0; SIZE as usize];
        fill(&mut want, 0, 0);
        assert!(std::fs::read(o.path).unwrap() == want, "wrong bytes");
    });
}

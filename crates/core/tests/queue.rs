use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use tempfile::TempDir;
use wormhole_core::{Manager, NewDownload, Settings, State};
use wormhole_engine::Options;
use wormhole_testserver::{Server, start};

struct Rig {
    server: Server,
    data: TempDir,
    files: TempDir,
}

impl Rig {
    async fn new() -> Self {
        let server = start("127.0.0.1:0").await.unwrap();
        Self { server, data: TempDir::new().unwrap(), files: TempDir::new().unwrap() }
    }
    fn open(&self) -> Manager {
        let m = Manager::with_options(self.data.path(), Options { remember_hosts: false, ..Default::default() }).unwrap();
        m.set_settings(Settings { folder: self.files.path().into(), ..m.settings() }).unwrap();
        m
    }
    fn new_download(&self, name: &str, query: &str) -> NewDownload {
        NewDownload { url: format!("http://{}/{name}?{query}", self.server.addr), ..Default::default() }
    }
}

async fn wait(m: &Manager, id: i64, want: State) {
    for _ in 0..400 {
        let item = m.list().unwrap().into_iter().find(|i| i.id == id).unwrap();
        if item.state == want {
            return;
        }
        assert!(want == State::Failed || item.state != State::Failed, "{:?}", item.error);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never became {want:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_run_one_at_a_time_per_server() {
    let r = Rig::new().await;
    let m = r.open();
    let ids: Vec<_> = (0..3).map(|i| m.add(r.new_download(&format!("{i}.zip"), "size=3000000&cap=1000000")).unwrap()).collect();
    assert_eq!(m.list().unwrap().iter().filter(|i| i.state == State::Running).count(), 1);
    for id in ids {
        wait(&m, id, State::Done).await;
    }
    assert!(m.list().unwrap().iter().all(|i| i.category == "Compressed" && i.path.as_ref().unwrap().exists()));
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_survives_a_restart() {
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(r.new_download("a.bin", "size=60000000&cap=1000000")).unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    m.shutdown().await;
    drop(m);
    let sent = r.server.stats.sent.load(SeqCst);
    assert!(sent > 1_000_000);
    let m = r.open(); // Applying settings starts the queue.
    wait(&m, id, State::Done).await;
    assert!(r.server.stats.sent.load(SeqCst) < 80_000_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_resume_and_remove() {
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(r.new_download("a.bin", "size=90000000&cap=1000000")).unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    m.resume(id).unwrap();
    wait(&m, id, State::Running).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    m.remove(id, false).unwrap();
    for _ in 0..100 {
        if m.list().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(m.list().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(r.files.path()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn cookies_are_encrypted_then_forgotten() {
    let r = Rig::new().await;
    let m = r.open();
    let mut n = r.new_download("a.bin", "size=1000");
    n.headers = vec![("Cookie".into(), "token=supersecret".into())];
    n.paused = true;
    let id = m.add(n).unwrap();
    for f in std::fs::read_dir(r.data.path()).unwrap().flatten() {
        let raw = std::fs::read(f.path()).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"supersecret"), "{:?}", f.path());
    }
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    assert!(r.server.stats.heads.lock().unwrap()[0].contains("supersecret"));
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_addresses_are_rejected() {
    let m = Rig::new().await.open();
    for url in ["", "hello", "file:///C:/Windows/win.ini", "javascript:alert(1)"] {
        assert!(m.add(NewDownload { url: url.into(), ..Default::default() }).is_err(), "{url}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn captures_only_the_file_the_browser_saw() {
    let r = Rig::new().await;
    let m = r.open();
    let n = || r.new_download("a.bin", "size=5000000&cap=1000000");
    let id = m.capture(n(), Some(5_000_000), None).await.unwrap();
    wait(&m, id, State::Done).await;
    // A different size means the server sent us something else, such as a login page.
    assert!(m.capture(n(), Some(4_999_999), None).await.is_err());
    let t = std::time::Instant::now();
    assert!(m.capture(r.new_download("a.bin", "expire=0"), None, None).await.is_err());
    assert!(t.elapsed() < Duration::from_secs(1), "the browser is waiting");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(m.list().unwrap().len(), 1, "rejected captures must leave no trace");
    assert_eq!(std::fs::read_dir(r.files.path()).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn mirrors_and_proxies_survive_a_restart() {
    let rig = Rig::new().await;
    let m = rig.open();
    let bad = Settings { proxies: vec!["ftp://x".into()], ..m.settings() };
    assert!(m.set_settings(bad).is_err());
    m.set_settings(Settings { proxies: vec![" socks5://user:hunter2@127.0.0.1:1 ".into()], ..m.settings() }).unwrap();
    let mirror = format!("http://{}/m.bin?size=41943040", rig.server.addr);
    let new = NewDownload { mirrors: vec![mirror], paused: true, ..rig.new_download("a.bin", "size=41943040&cap=1000000") };
    let id = m.add(new).unwrap();
    m.shutdown().await;
    drop(m);
    for file in std::fs::read_dir(rig.data.path()).unwrap().flatten() {
        let raw = std::fs::read(file.path()).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"hunter2"), "password in plain text in {:?}", file.path());
    }
    let m = rig.open();
    assert_eq!(m.settings().proxies, ["socks5://user:hunter2@127.0.0.1:1"]);
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    let heads = rig.server.stats.heads.lock().unwrap();
    assert!(heads.iter().any(|h| h.contains("/m.bin")), "the mirror was forgotten");
}

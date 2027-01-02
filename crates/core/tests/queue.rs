use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use tempfile::TempDir;
use wormhole_core::{Cookie, Kind, Manager, NewDownload, Pick, Settings, State, Stopping};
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

/// Waits until this much of the only download is saved. A fixed time is too short on a busy PC.
async fn arrived(m: &Manager, bytes: u64) {
    for _ in 0..1000 {
        if m.live().first().is_some_and(|l| l.done >= bytes) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nothing arrives");
}

/// The app exits after one `shutdown`. Here the old list lives on, so on a slow disk it must
/// really have let go of its files before another one opens them.
async fn stop(m: &Manager) {
    for _ in 0..6 {
        m.shutdown().await;
        if m.live().is_empty() {
            return;
        }
    }
    panic!("never stopped");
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
    let id = m.add(r.new_download("a.bin", "size=60000000&cap=1000000&total=20000000")).unwrap();
    arrived(&m, 10_000_000).await;
    stop(&m).await;
    // The server's connections may each write one last block before they notice.
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(30)).await;
        if r.server.stats.active.load(SeqCst) == 0 {
            break;
        }
    }
    // A stopped list must not take the download up again from the queue.
    let sent = r.server.stats.sent.load(SeqCst);
    let item = m.list().unwrap().remove(0);
    assert!(item.state == State::Queued && item.done > 0 && item.done < 60_000_000, "{:?} {}", item.state, item.done);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(r.server.stats.sent.load(SeqCst), sent);
    drop(m);
    let m = r.open(); // Applying settings starts the queue.
    wait(&m, id, State::Done).await;
    let sent = r.server.stats.sent.load(SeqCst);
    assert!(sent < 80_000_000, "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_resume_and_remove() {
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(r.new_download("a.bin", "size=900000000&cap=1000000")).unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    m.pause(id).unwrap();
    // The click must show at once, even if the engine still has data to write.
    let item = m.list().unwrap().remove(0);
    assert!(item.stopping == Some(Stopping::Pausing) || item.state == State::Paused, "{item:?}");
    wait(&m, id, State::Paused).await;
    assert_eq!(m.list().unwrap()[0].stopping, None);
    m.resume(id).unwrap();
    wait(&m, id, State::Running).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    m.remove(id, false).unwrap();
    for _ in 0..600 {
        if m.list().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(m.list().unwrap().is_empty());
    let left: Vec<_> = std::fs::read_dir(r.files.path()).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name(), e.metadata().unwrap().len())).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cookies_are_encrypted_then_forgotten() {
    let r = Rig::new().await;
    let m = r.open();
    let mut n = r.new_download("a.bin", "size=1000");
    n.headers = vec![("Cookie".into(), "token=supersecret".into())];
    n.paused = true;
    let cookie = Cookie { domain: "127.0.0.1".into(), name: "session".into(), value: "supersecret".into(), ..Default::default() };
    let page = NewDownload { kind: Some(Kind::Video), cookies: vec![cookie], ..n.clone() };
    let page = m.add(page).unwrap();
    let id = m.add(n).unwrap();
    for f in std::fs::read_dir(r.data.path()).unwrap().flatten() {
        let raw = std::fs::read(f.path()).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"supersecret"), "{:?}", f.path());
    }
    m.remove(page, false).unwrap();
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
    // Addresses that would otherwise mean a stream or torrent are plain files here.
    let id = m.capture(r.new_download("big.torrent", "size=5000000&cap=1000000"), Some(5_000_000), None).await.unwrap();
    wait(&m, id, State::Done).await;
    m.remove(id, true).unwrap();
    // A different size means the server sent us something else, such as a login page.
    assert!(m.capture(n(), Some(4_999_999), None).await.is_err());
    let t = std::time::Instant::now();
    assert!(m.capture(r.new_download("a.bin", "expire=0"), None, None).await.is_err());
    // Trying again, or waiting for the time limit, would take longer than this even on a slow PC.
    assert!(t.elapsed() < Duration::from_secs(4), "the browser is waiting");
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

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_is_recognised_and_its_leftovers_are_removed() {
    let site = TempDir::new().unwrap();
    // Lasts 40 s, so that even a busy PC pauses it in time: this is not real video, and cannot be joined.
    let parts: String = (0..400).map(|i| format!("#EXTINF:2,\np{}.ts\n", i % 50)).collect();
    std::fs::write(site.path().join("film.m3u8"), format!("#EXTM3U\n{parts}#EXT-X-ENDLIST\n")).unwrap();
    for i in 0..50 {
        std::fs::write(site.path().join(format!("p{i}.ts")), vec![0x47; 200_000]).unwrap();
    }
    let rig = Rig::new().await;
    let server = wormhole_testserver::start_dir("127.0.0.1:0", site.path(), "total=2000000").await.unwrap();
    let m = rig.open();
    let id = m.add(NewDownload { url: format!("http://{}/film.m3u8", server.addr), ..Default::default() }).unwrap();
    for _ in 0..200 {
        if m.live().iter().any(|l| l.done > 0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    let item = m.list().unwrap().remove(0);
    assert!(item.done > 0 && item.name == "film" && item.category == "Video", "{item:?}");
    let files = || std::fs::read_dir(rig.files.path()).unwrap().flatten().map(|f| f.file_name()).collect::<Vec<_>>();
    assert_eq!(files().len(), 1, "{:?}", files());
    m.remove(id, false).unwrap();
    assert!(files().is_empty(), "{:?}", files());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_can_change_while_downloading() {
    let r = Rig::new().await;
    let m = r.open();
    let other = TempDir::new().unwrap();
    let id = m.add(r.new_download("big.zip", "size=6000000&cap=300000")).unwrap();
    m.set_folder(id, other.path()).await.unwrap();
    assert_eq!(m.list().unwrap()[0].state, State::Running);
    // The choice also survives a pause.
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    for _ in 0..100 {
        if m.list().unwrap()[0].path.as_ref().is_some_and(|p| p.starts_with(other.path())) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let item = m.list().unwrap().remove(0);
    assert_eq!((item.dir.as_path(), item.move_to), (other.path(), None));
    assert_eq!(std::fs::metadata(item.path.unwrap()).unwrap().len(), 6_000_000);
    assert_eq!(std::fs::read_dir(r.files.path()).unwrap().count(), 0);

    // Finished files move at once, and never replace another file.
    let third = TempDir::new().unwrap();
    std::fs::write(third.path().join("big.zip"), "mine").unwrap();
    m.set_folder(id, third.path()).await.unwrap();
    assert_eq!(m.list().unwrap()[0].path.as_deref(), Some(third.path().join("big (1).zip").as_path()));
    assert_eq!(std::fs::read(third.path().join("big.zip")).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_are_remembered_and_stay_with_their_video() {
    let site = TempDir::new().unwrap();
    let write = |name: &str, data: &[u8]| std::fs::write(site.path().join(name), data).unwrap();
    let made = std::process::Command::new("ffmpeg")
        .args("-v error -f lavfi -i testsrc2=size=320x180:rate=25:duration=2 -c:v libx264 -preset ultrafast -f hls -hls_playlist_type vod out.m3u8".split(' '))
        .current_dir(site.path())
        .status();
    if !made.is_ok_and(|s| s.success()) {
        eprintln!("ffmpeg is not installed, so this test is skipped");
        return;
    }
    write("film.m3u8", b"#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"English\",LANGUAGE=\"en-GB\",URI=\"en.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=320x180\nout.m3u8\n");
    write("en.m3u8", b"#EXTM3U\n#EXTINF:2,\nen.vtt\n#EXT-X-ENDLIST\n");
    write("en.vtt", b"WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n");
    let rig = Rig::new().await;
    let server = wormhole_testserver::start_dir("127.0.0.1:0", site.path(), "").await.unwrap();
    let url = format!("http://{}/film.m3u8", server.addr);
    let m = rig.open();
    let pick = Pick { subtitles: Some(vec!["en".into()]), ..Default::default() };
    let id = m.add(NewDownload { url: url.clone(), pick: Some(pick), ..Default::default() }).unwrap();
    wait(&m, id, State::Done).await;
    assert_eq!(m.settings().subtitles, ["en"]);
    assert_eq!(m.video_menu(&url, &[], &[], None, None).await.unwrap().unwrap().chosen, ["en-GB"]);
    assert!(rig.files.path().join("film.en-GB.srt").exists());

    // Another film.mp4 is already there, so both files get a new name.
    let other = TempDir::new().unwrap();
    std::fs::write(other.path().join("film.mp4"), "mine").unwrap();
    m.set_folder(id, other.path()).await.unwrap();
    assert!(other.path().join("film (1).mp4").exists() && other.path().join("film (1).en-GB.srt").exists());
    assert_eq!(std::fs::read_dir(rig.files.path()).unwrap().count(), 0);
    m.remove(id, true).unwrap();
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 1);

    // Two qualities at once keep to themselves.
    m.set_settings(Settings { parallel_per_server: 4, ..m.settings() }).unwrap();
    let add = |pick| m.add(NewDownload { url: url.clone(), pick: Some(pick), ..Default::default() }).unwrap();
    let (a, b) = (add(Pick::default()), add(Pick { max_height: Some(100), subtitles: Some(vec![]), ..Default::default() }));
    wait(&m, a, State::Done).await;
    wait(&m, b, State::Done).await;
    assert!(m.settings().subtitles.is_empty());
    assert_eq!(std::fs::read_dir(rig.files.path()).unwrap().count(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_graph_covers_pauses_restarts_and_failures() {
    let r = Rig::new().await;
    let m = r.open();
    let added = std::time::Instant::now();
    let id = m.add(r.new_download("a.bin", "size=20000000&total=8000000")).unwrap();
    let took = |m: &Manager| m.list().unwrap().into_iter().find(|i| i.id == id).unwrap().took;
    arrived(&m, 4_000_000).await;
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    let first = took(&m).unwrap();
    let before = m.speeds(id).unwrap();
    assert!(before.average > 0 && before.speeds.iter().any(|s| *s > 0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    stop(&m).await;
    drop(m);

    let m = r.open();
    assert_eq!(m.speeds(id).unwrap(), before);
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    let after = m.speeds(id).unwrap();
    // Both runs count, and the two seconds between them do not.
    let whole = took(&m).unwrap();
    assert!(whole > first && whole >= after.seconds - 0.1, "{first} {whole} {}", after.seconds);
    assert!(whole < added.elapsed().as_secs_f64() - 2.0, "{whole}");
    assert!(after.seconds > before.seconds && after.speeds.len() > before.speeds.len());
    // Everything received is in the graph, and a little may have been received twice.
    let bytes = after.average as f64 * after.seconds;
    assert!((19e6..26e6).contains(&bytes), "{bytes}");

    let empty = wormhole_testserver::start_dir("127.0.0.1:0", TempDir::new().unwrap().path(), "").await.unwrap();
    let id = m.add(NewDownload { url: format!("http://{}/gone.bin", empty.addr), ..Default::default() }).unwrap();
    wait(&m, id, State::Failed).await;
    assert_eq!(m.speeds(id), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_site_is_tried_again_later() {
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(r.new_download("a.bin", "size=1000&busy=1")).unwrap();
    wait(&m, id, State::Waiting).await;
    let i = m.list().unwrap().remove(0);
    let left = i.next_try.unwrap() - wormhole_engine::log::now();
    assert!((50..=60).contains(&left), "{left}");
    assert_eq!(i.problem.unwrap().code, "busy");
    // It does not hold up others, and can be started by hand.
    let other = m.add(r.new_download("b.bin", "size=1000")).unwrap();
    wait(&m, other, State::Done).await;
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    let i = m.list().unwrap().into_iter().find(|i| i.id == id).unwrap();
    assert!(i.problem.is_none() && i.error.is_none() && i.next_try.is_none());
}

#[test]
fn a_download_outlives_a_long_outage() {
    let runtime = || tokio::runtime::Runtime::new().unwrap();
    let (site, app) = (runtime(), runtime());
    let server = site.block_on(start("127.0.0.1:0")).unwrap();
    let (data, files) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let _in = app.enter();
    let m = Manager::with_options(data.path(), Options { remember_hosts: false, ..Default::default() }).unwrap();
    m.set_settings(Settings { folder: files.path().into(), ..m.settings() }).unwrap();
    m.set_patience(vec![Duration::from_millis(300)]);
    let id = m.add(NewDownload { url: format!("http://{}/a.bin?size=40000000&cap=1000000", server.addr), ..Default::default() }).unwrap();
    app.block_on(arrived(&m, 4_000_000));
    site.shutdown_background(); // The server is gone.
    app.block_on(async {
        for _ in 0..900 {
            if m.list().unwrap()[0].state == State::Waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let i = m.list().unwrap().remove(0);
        assert!(i.state == State::Waiting && i.done > 0, "{i:?}");
        let _server = start(&server.addr.to_string()).await.unwrap();
        wait(&m, id, State::Done).await;
    });
    assert_eq!(std::fs::metadata(files.path().join("a.bin")).unwrap().len(), 40_000_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_list_is_replaced_and_kept() {
    let r = Rig::new().await;
    std::fs::write(r.data.path().join("wormhole.db"), "this is no database, but long enough to be looked at".repeat(50)).unwrap();
    let m = r.open();
    assert!(m.notice().unwrap().contains("wormhole-damaged-"));
    let id = m.add(r.new_download("a.bin", "size=1000")).unwrap();
    wait(&m, id, State::Done).await;
    let kept = std::fs::read_dir(r.data.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("wormhole-damaged-"));
    assert!(kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_say_what_to_do_and_the_folder_can_change_afterwards() {
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(r.new_download("a.bin", "size=30000000&cap=1000000")).unwrap();
    arrived(&m, 10_000_000).await;
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    let other = TempDir::new().unwrap();
    m.set_folder(id, other.path()).await.unwrap();
    assert_eq!(std::fs::read_dir(r.files.path()).unwrap().count(), 0, "parts were left behind");
    let (sent, had) = (r.server.stats.sent.load(SeqCst), m.list().unwrap()[0].done);
    m.resume(id).unwrap();
    wait(&m, id, State::Done).await;
    assert!(other.path().join("a.bin").exists());
    let sent = r.server.stats.sent.load(SeqCst) - sent;
    // Beginning again would send all 30 MB on top of the 10 MB or more that were there.
    assert!(had + sent < 37_000_000, "began again with {had} there: {sent}");
    let gone = m.add(r.new_download("b.bin", "html=0&uses=0&secret=1")).unwrap();
    wait(&m, gone, State::Failed).await;
    let i = m.list().unwrap().remove(0);
    assert_eq!(i.problem.unwrap().code, "refused");
    let report = m.report(gone).unwrap();
    assert!(report.contains("refused") && !report.contains("secret"), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_link_continues_the_old_file() {
    let r = Rig::new().await;
    let m = r.open();
    let page = "http://127.0.0.1/page".to_string();
    let id = m.add(NewDownload { page: Some(page.clone()), ..r.new_download("a.bin", "size=40000000&cap=1000000&old") }).unwrap();
    arrived(&m, 8_000_000).await;
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    assert_eq!(m.renew(id).unwrap(), page);
    // Something else from the browser is not mistaken for it.
    let other = m.capture(r.new_download("b.bin", "size=1000"), Some(1000), None).await.unwrap();
    assert_ne!(other, id);
    let sent = r.server.stats.sent.load(SeqCst);
    let new = m.capture(r.new_download("fresh/a.bin", "size=40000000&cap=1000000&new"), Some(40_000_000), None).await.unwrap();
    assert_eq!(new, id);
    wait(&m, id, State::Done).await;
    assert!(r.server.stats.sent.load(SeqCst) - sent < 34_000_000, "began again");
    // Nothing is left behind, and the offer is used up.
    assert_eq!(std::fs::read_dir(r.files.path()).unwrap().count(), 2);
    let third = m.capture(r.new_download("a.bin", "size=40000000&more"), Some(40_000_000), None).await.unwrap();
    assert_ne!(third, id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_is_what_the_server_sends() {
    let r = Rig::new().await;
    let site = TempDir::new().unwrap();
    std::fs::write(site.path().join("play"), "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-KEY:METHOD=SAMPLE-AES\n").unwrap();
    std::fs::write(site.path().join("dl"), "d8:announce5:wrong").unwrap();
    std::fs::write(site.path().join("song"), b"ID3 and so on").unwrap();
    std::fs::write(site.path().join("reel"), "<!DOCTYPE html><title>Hello</title>").unwrap();
    let files = wormhole_testserver::start_dir("127.0.0.1:0", site.path(), "").await.unwrap();
    let m = r.open();
    let add = |name: &str| m.add(NewDownload { url: format!("http://{}/{name}", files.addr), ..Default::default() }).unwrap();
    let get = |id| m.list().unwrap().into_iter().find(|i| i.id == id).unwrap();
    // Neither works here, but both must be handled as what they are.
    for (name, kind) in [("play", Kind::Stream), ("dl", Kind::Torrent)] {
        let id = add(name);
        wait(&m, id, State::Failed).await;
        assert_eq!(get(id).kind, kind, "{:?}", get(id).error);
    }
    let id = add("song");
    wait(&m, id, State::Done).await;
    assert_eq!((get(id).name.as_str(), get(id).category.as_str()), ("song.mp3", "Music"));
    // Without the video tools, or with nothing on the page, it says so and can save the page.
    let id = add("reel");
    wait(&m, id, State::Failed).await;
    let p = get(id).problem.unwrap();
    assert!(["tools", "web_page"].contains(&p.code.as_str()), "{p:?}");
    assert!(p.actions.contains(&wormhole_core::problem::Action::SavePage));
    m.save_page(id).unwrap();
    wait(&m, id, State::Done).await;
    assert_eq!(get(id).name, "reel.html");
}

#[tokio::test(flavor = "multi_thread")]
async fn forms_are_sent_by_capture_and_never_again() {
    let r = Rig::new().await;
    let m = r.open();
    let form = || Some(wormhole_engine::Form { mime: "application/x-www-form-urlencoded".into(), data: b"a=1".to_vec() });
    let new = |name: &str, more: &str| NewDownload { form: form(), ..r.new_download(name, &format!("form=a.1&size=9000000{more}")) };
    let id = m.capture(new("a.bin", ""), Some(9_000_000), None).await.unwrap();
    wait(&m, id, State::Done).await;
    // Stopped half-way, it needs the page again.
    let id = m.capture(new("b.bin", "&cap=2000000"), Some(9_000_000), None).await.unwrap();
    m.pause(id).unwrap();
    wait(&m, id, State::Paused).await;
    let before = r.server.stats.requests.load(SeqCst);
    m.resume(id).unwrap();
    wait(&m, id, State::Failed).await;
    assert_eq!(m.list().unwrap()[0].problem.clone().unwrap().code, "form");
    assert_eq!(r.server.stats.requests.load(SeqCst), before, "asked without the user");
    // The browser keeps what the app cannot get.
    assert!(m.capture(NewDownload { form: None, ..new("c.bin", "") }, Some(9_000_000), None).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_playlist_without_an_address_is_kept_with_the_download() {
    let r = Rig::new().await;
    let m = r.open();
    let text = format!("#EXTM3U\n#EXTINF:2,\nhttp://{}/p.ts?size=1000&uses=0\n#EXT-X-ENDLIST\n", r.server.addr);
    let page = format!("http://{}/page#playlist-0123456789abcdef", r.server.addr);
    let new = |url: &str| NewDownload { url: url.into(), kind: Some(Kind::Stream), playlist: Some(text.clone()), ..Default::default() };
    assert!(m.add(new("http://127.0.0.1/#playlist-..\\..\\0123456789")).is_err());
    let id = m.add(new(&page)).unwrap();
    wait(&m, id, State::Failed).await;
    let heads = r.server.stats.heads.lock().unwrap().clone();
    assert!(heads.iter().all(|h| h.starts_with("GET /p.ts")) && !heads.is_empty(), "{heads:?}");
    let kept = || std::fs::read_dir(r.data.path().join("playlists")).unwrap().count();
    assert_eq!(kept(), 1);
    m.remove(id, true).unwrap();
    assert_eq!(kept(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recording_is_saved_on_request_and_holds_up_nobody() {
    let site = TempDir::new().unwrap();
    let args = "-v error -f lavfi -i testsrc2=size=160x90:rate=10:duration=60 -c:v libx264 -preset ultrafast -g 10 -f hls -hls_time 1 -hls_playlist_type vod all.m3u8";
    let Ok(made) = std::process::Command::new("ffmpeg").args(args.split(' ')).current_dir(site.path()).status() else { return };
    assert!(made.success());
    let all = std::fs::read_to_string(site.path().join("all.m3u8")).unwrap();
    let parts: Vec<_> = all[all.find("#EXTINF").unwrap()..].split_inclusive(".ts\n").map(str::to_owned).collect();
    let folder = site.path().to_path_buf();
    let broadcast = tokio::spawn(async move {
        for n in 4..60 {
            std::fs::write(folder.join("tmp"), format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:0\n{}", parts[..n].concat())).unwrap();
            std::fs::rename(folder.join("tmp"), folder.join("live.m3u8")).unwrap();
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
    });
    std::fs::write(site.path().join("file.zip"), [7u8; 100_000]).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let server = wormhole_testserver::start_dir("127.0.0.1:0", site.path(), "").await.unwrap();
    let r = Rig::new().await;
    let m = r.open();
    let id = m.add(NewDownload { url: format!("http://{}/live.m3u8", server.addr), name: Some("Show".into()), ..Default::default() }).unwrap();
    // Each server gets one download at a time, so this waits until the first is known to be live.
    let other = m.add(NewDownload { url: format!("http://{}/file.zip", server.addr), ..Default::default() }).unwrap();
    assert_eq!(m.list().unwrap().iter().find(|i| i.id == other).unwrap().state, State::Queued);
    wait(&m, other, State::Done).await;
    for _ in 0..200 {
        if m.live().first().is_some_and(|l| l.live && l.done > 0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    m.finish(other); // Too late, and no recording.
    assert_eq!(m.list().unwrap().iter().find(|i| i.id == id).unwrap().stopping, None);
    m.finish(id);
    assert_eq!(m.list().unwrap().iter().find(|i| i.id == id).unwrap().stopping, Some(Stopping::Saving));
    wait(&m, id, State::Done).await;
    broadcast.abort();
    let item = m.list().unwrap().into_iter().find(|i| i.id == id).unwrap();
    assert!(item.path.is_some_and(|p| p.ends_with("Show.mp4") && p.is_file()) && item.error.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_address_that_is_refused_is_not_called_expired() {
    let r = Rig::new().await;
    let m = r.open();
    for (page, code) in [(None, "refused"), (Some("http://a.test/".to_string()), "link_expired")] {
        let id = m.add(NewDownload { page, ..r.new_download(&format!("{code}.bin"), "uses=0") }).unwrap();
        wait(&m, id, State::Failed).await;
        assert_eq!(m.list().unwrap().into_iter().find(|i| i.id == id).unwrap().problem.unwrap().code, code);
    }
}

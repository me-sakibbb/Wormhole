//! Real streams, made with ffmpeg. Without ffmpeg on PATH these tests do nothing.
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Options, Outcome, Progress, Result};
use wormhole_media::{Choice, Job, stream, tools};
use wormhole_testserver::start_dir;

const SOURCE: &str = "-f lavfi -i testsrc2=size=320x180:rate=25:duration=12 -f lavfi -i sine=duration=12 \
    -c:v libx264 -preset ultrafast -g 50 -bf 0 -c:a aac";

fn ffmpeg() -> Option<PathBuf> {
    let found = tools::find(Path::new("none")).ffmpeg;
    if found.is_none() {
        eprintln!("ffmpeg is not installed, so this test is skipped");
    }
    found
}

fn run(ffmpeg: &Path, dir: &Path, args: &str) -> String {
    let out = Command::new(ffmpeg).current_dir(dir).args(["-v", "error", "-y"]).args(args.split_ascii_whitespace().map(|a| a.replace('\u{a0}', " "))).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

async fn get(dir: &Path, playlist: &str, to: &TempDir, max_height: u32) -> Result<Outcome> {
    let server = start_dir("127.0.0.1:0", dir, "reset=900001").await.unwrap();
    let job = Job {
        playlist: None,
        url: format!("http://{}/{playlist}", server.addr),
        headers: vec![],
        cookies: vec![],
        dir: to.path().into(),
        name: Some("My: film".into()),
        choice: Choice { max_height, ..Default::default() },
        tools: tools::Found { ffmpeg: ffmpeg(), ..Default::default() },
        finish: Default::default(),
    };
    let (tx, progress) = watch::channel(Progress::default());
    let result = stream(job, Options::default(), CancellationToken::new(), tx).await;
    // The last thing reported is that the parts are being joined.
    let last = progress.borrow();
    assert!(result.is_err() || last.joining && last.done > 0 && last.total == Some(last.done));
    result
}

/// Every decoded picture and sound sample must match the original.
async fn check(make: &str, playlist: &str) {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    std::fs::write(dir.path().join("key"), [7u8; 16]).unwrap();
    std::fs::write(dir.path().join("keyinfo"), "key\nkey\n").unwrap();
    run(&ffmpeg, dir.path(), &format!("{SOURCE} {make}"));
    run(&ffmpeg, dir.path(), &format!("{SOURCE} original.mkv"));
    let o = get(dir.path(), playlist, &to, 0).await.unwrap();
    assert_eq!(o.path, to.path().join("My_ film.mp4"));
    let pictures = |f: &str| run(&ffmpeg, dir.path(), &format!("-i {f} -map 0:v -fps_mode passthrough -f md5 -"));
    std::fs::copy(&o.path, dir.path().join("result.mp4")).unwrap();
    assert_eq!(pictures("result.mp4"), pictures("original.mkv"));
    let sound = run(&ffmpeg, dir.path(), "-i result.mp4 -map 0:a -f s16le -ac 1 -ar 8000 sound.raw");
    assert!(sound.is_empty());
    let samples = std::fs::metadata(dir.path().join("sound.raw")).unwrap().len() / 2;
    assert!((95_000..98_000).contains(&samples), "{samples} sound samples, expected about 96000");
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 1, "leftovers");
}

#[tokio::test(flavor = "multi_thread")]
async fn hls_with_encryption() {
    check("-f hls -hls_time 2 -hls_playlist_type vod -hls_key_info_file keyinfo out.m3u8", "out.m3u8").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hls_with_separate_sound() {
    let make = "-map 0:v -map 1:a -f hls -hls_time 2 -hls_playlist_type vod -hls_segment_type fmp4 -hls_fmp4_init_filename i%v.mp4 \
        -master_pl_name master.m3u8 -var_stream_map v:0,agroup:s,a:0,agroup:s out%v.m3u8";
    // One argument with a space in it; `run` turns this character back into a space.
    let make = make.replace("v:0,agroup:s,a:0,agroup:s", "v:0,agroup:s\u{a0}a:0,agroup:s");
    check(&make, "master.m3u8").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hls_in_one_file() {
    check("-f hls -hls_time 2 -hls_playlist_type vod -hls_flags single_file out.m3u8", "out.m3u8").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dash_with_templates_and_with_timelines() {
    let make = |timeline| format!("-map 0:v -map 1:a -f dash -seg_duration 2 -use_timeline {timeline} out.mpd");
    let (a, b) = (make(0), make(1));
    tokio::join!(check(&a, "out.mpd"), check(&b, "out.mpd"));
}

#[tokio::test(flavor = "multi_thread")]
async fn dash_in_one_file() {
    check("-map 0:v -map 1:a -f dash -seg_duration 2 -single_file 1 out.mpd", "out.mpd").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_playlist_in_disguise_is_never_opened_by_ffmpeg() {
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    std::fs::write(dir.path().join("a.m3u8"), "#EXTM3U\n#EXTINF:1,\nevil\n#EXT-X-ENDLIST").unwrap();
    std::fs::write(dir.path().join("evil"), "#EXTM3U\n#EXTINF:1,\nfile:///C:/Windows/win.ini\n#EXT-X-ENDLIST").unwrap();
    assert!(get(dir.path(), "a.m3u8", &to, 0).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_and_sound_only() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    run(&ffmpeg, dir.path(), &format!("{SOURCE} -f hls -hls_time 2 -hls_playlist_type vod out.m3u8"));
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    let sub = |l: &str| format!("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"{l}\",LANGUAGE=\"{l}\",URI=\"{l}.m3u8\"\n");
    write("main.m3u8", &format!("#EXTM3U\n{}{}#EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=320x180,SUBTITLES=\"s\"\nout.m3u8\n", sub("en"), sub("fr")));
    write("en.m3u8", "#EXTM3U\n#EXTINF:6,\n1.vtt\n#EXTINF:6,\n2.vtt\n#EXT-X-ENDLIST\n");
    write("1.vtt", "WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n");
    write("2.vtt", "WEBVTT\n\n00:07.000 --> 00:08.000\nGoodbye\n");

    let server = start_dir("127.0.0.1:0", dir.path(), "").await.unwrap();
    let url = format!("http://{}/main.m3u8", server.addr);
    let tools = tools::Found { ffmpeg: Some(ffmpeg.clone()), ..Default::default() };
    let menu = wormhole_media::menu(&url, &[], &[], wormhole_media::Kind::Stream, None, &tools).await.unwrap();
    assert_eq!((menu.qualities[0].height, menu.subtitles.len()), (180, 2));

    let get = async |choice: Choice| {
        let job = Job { url: url.clone(), headers: vec![], cookies: vec![], dir: to.path().into(), name: Some("a".into()), playlist: None, choice, tools: tools.clone(), finish: Default::default() };
        stream(job, Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap()
    };
    // French is listed but missing on the server. That must not cost the user the video.
    let o = get(Choice { subtitles: vec!["en".into(), "fr".into(), "xx".into()], ..Default::default() }).await;
    assert_eq!(o.extra, [to.path().join("a.en.srt")]);
    assert!(o.note.unwrap().contains("fr"));
    let text = std::fs::read_to_string(&o.extra[0]).unwrap();
    assert_eq!(text, "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n2\n00:00:07,000 --> 00:00:08,000\nGoodbye\n\n");

    let o = get(Choice { audio_only: true, ..Default::default() }).await;
    assert_eq!(o.path, to.path().join("a.m4a"));
    std::fs::copy(&o.path, dir.path().join("a.m4a")).unwrap();
    assert!(run(&ffmpeg, dir.path(), "-i a.m4a -map 0:v? -map 0:a -c copy -f framemd5 -").matches("codec_type").count() <= 1);
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 3, "leftovers");

    // A silent video says so.
    run(&ffmpeg, dir.path(), "-f lavfi -i testsrc2=duration=2 -c:v libx264 -preset ultrafast -f hls -hls_playlist_type vod main.m3u8");
    let job = Job { url: url.clone(), headers: vec![], cookies: vec![], dir: to.path().into(), name: None, playlist: None, choice: Choice { audio_only: true, ..Default::default() }, tools: tools.clone(), finish: Default::default() };
    let e = stream(job, Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap_err();
    assert_eq!(e.to_string(), "This video has no sound.");
}

/// Pictures, size and length of a finished video, as a decoder sees them.
fn shape(ffmpeg: &Path, file: &Path) -> (usize, String, f64) {
    let at = file.parent().unwrap();
    let name = file.file_name().unwrap().to_str().unwrap().replace(' ', "\u{a0}");
    let text = run(ffmpeg, at, &format!("-i {name} -map 0:v -fps_mode passthrough -f framemd5 -"));
    let size = text.lines().find_map(|l| l.strip_prefix("#dimensions 0: ")).unwrap().to_string();
    let sound = run(ffmpeg, at, &format!("-i {name} -map 0:a -f framemd5 -ar 8000 -"));
    let samples: f64 = sound.lines().filter(|l| !l.starts_with('#')).map(|l| l.split(',').nth(3).unwrap().trim().parse::<f64>().unwrap()).sum();
    (text.lines().filter(|l| !l.starts_with('#')).count(), size, samples / 8000.0)
}

const PIECE: &str = "-c:v libx264 -preset ultrafast -g 50 -bf 0 -c:a aac -f hls -hls_time 2 -hls_playlist_type vod";

/// The parts of a playlist without its head and its end.
fn parts(dir: &Path, playlist: &str) -> String {
    let text = std::fs::read_to_string(dir.join(playlist)).unwrap();
    let from = text.find("#EXT-X-MAP").or(text.find("#EXTINF")).unwrap();
    text[from..].replace("#EXT-X-ENDLIST\n", "")
}

#[tokio::test(flavor = "multi_thread")]
async fn adverts_of_another_format_fit_in() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    run(&ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=320x180:rate=25:duration=8 -f lavfi -i sine=duration=8 {PIECE} film.m3u8"));
    run(&ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=640x480:rate=25:duration=4 -f lavfi -i sine=duration=4:sample_rate=48000 {PIECE} ad.m3u8"));
    // Without any sound, and as MP4 parts.
    run(&ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=320x180:rate=25:duration=4 {PIECE} -hls_segment_type fmp4 -hls_fmp4_init_filename mute.mp4 mute.m3u8"));
    let text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n{}#EXT-X-DISCONTINUITY\n{}", parts(dir.path(), "ad.m3u8"), parts(dir.path(), "film.m3u8"));
    std::fs::write(dir.path().join("all.m3u8"), format!("{text}#EXT-X-DISCONTINUITY\n{}#EXT-X-ENDLIST\n", parts(dir.path(), "mute.m3u8"))).unwrap();
    let o = get(dir.path(), "all.m3u8", &to, 0).await.unwrap();
    let (frames, size, sound) = shape(&ffmpeg, &o.path);
    assert_eq!(size, "320x180");
    assert!((395..=405).contains(&frames), "{frames} pictures, expected 400");
    assert!((15.5..16.6).contains(&sound), "{sound} s of sound, expected 16");
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 1, "leftovers");
}

#[tokio::test(flavor = "multi_thread")]
async fn adverts_of_the_same_format_are_not_converted() {
    let Some(ffmpeg) = ffmpeg() else { return };
    for kind in ["", "-hls_segment_type fmp4 -hls_fmp4_init_filename"] {
        let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        for (name, n) in [("film", 8), ("ad", 4)] {
            let init = if kind.is_empty() { String::new() } else { format!("{kind} {name}.mp4") };
            run(&ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=320x180:rate=25:duration={n} -f lavfi -i sine=duration={n} {PIECE} {init} {name}.m3u8"));
        }
        let (film, ad) = (parts(dir.path(), "film.m3u8"), parts(dir.path(), "ad.m3u8"));
        std::fs::write(dir.path().join("all.m3u8"), format!("#EXTM3U\n{film}#EXT-X-DISCONTINUITY\n{ad}#EXT-X-DISCONTINUITY\n{film}#EXT-X-ENDLIST\n")).unwrap();
        let o = get(dir.path(), "all.m3u8", &to, 0).await.unwrap();
        let (frames, size, sound) = shape(&ffmpeg, &o.path);
        assert_eq!((frames, size.as_str()), (500, "320x180"), "{kind}");
        assert!((19.5..20.6).contains(&sound), "{sound} s of sound, expected 20");
        // The pictures are the very same ones.
        let pictures = |f: &Path| -> std::collections::BTreeSet<String> {
            std::fs::copy(f, dir.path().join("x")).unwrap();
            run(&ffmpeg, dir.path(), "-i x -map 0:v -fps_mode passthrough -f framemd5 -").lines().filter(|l| !l.starts_with('#')).map(|l| l.rsplit(',').next().unwrap().trim().to_string()).collect()
        };
        run(&ffmpeg, dir.path(), "-f lavfi -i testsrc2=size=320x180:rate=25:duration=8 -c:v libx264 -preset ultrafast -g 50 -bf 0 original.mkv");
        assert_eq!(pictures(&o.path), pictures(&dir.path().join("original.mkv")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn periods_of_a_dash_stream_follow_each_other() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let mut periods = String::new();
    for (name, n) in [("a", 6), ("b", 4)] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
        run(&ffmpeg, &dir.path().join(name), &format!("-f lavfi -i testsrc2=size=320x180:rate=25:duration={n} -f lavfi -i sine=duration={n} -map 0:v -map 1:a -c:v libx264 -preset ultrafast -g 50 -bf 0 -c:a aac -f dash -seg_duration 2 -use_timeline 0 out.mpd"));
        let text = std::fs::read_to_string(dir.path().join(name).join("out.mpd")).unwrap();
        let (from, end) = (text.find("<AdaptationSet").unwrap(), text.find("</Period>").unwrap());
        periods += &format!("<Period duration=\"PT{n}S\"><BaseURL>{name}/</BaseURL>{}</Period>", &text[from..end]);
    }
    std::fs::write(dir.path().join("all.mpd"), format!("<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" type=\"static\">{periods}</MPD>")).unwrap();
    let o = get(dir.path(), "all.mpd", &to, 0).await.unwrap();
    let (frames, _, sound) = shape(&ffmpeg, &o.path);
    assert_eq!(frames, 250);
    assert!((9.5..10.6).contains(&sound), "{sound} s of sound, expected 10");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_missing_part_is_noted_and_many_are_an_error() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    run(&ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=160x90:rate=5:duration=240 -f lavfi -i sine=duration=240 {} -g 10 out.m3u8", PIECE.replace("-g 50 ", "")));
    std::fs::remove_file(dir.path().join("out30.ts")).unwrap();
    let o = get(dir.path(), "out.m3u8", &to, 0).await.unwrap();
    assert_eq!(o.note.as_deref(), Some("Missing because the site did not deliver it: 1:00 to 1:02."));
    assert!((1185..=1195).contains(&shape(&ffmpeg, &o.path).0));
    for i in 40..45 {
        std::fs::remove_file(dir.path().join(format!("out{i}.ts"))).unwrap();
    }
    assert!(get(dir.path(), "out.m3u8", &TempDir::new().unwrap(), 0).await.is_err());
}

/// Publishes the parts of a finished stream one after the other, as a broadcaster does.
struct Broadcast {
    dir: TempDir,
    parts: Vec<String>,
    target: f64,
}

impl Broadcast {
    fn new(ffmpeg: &Path, seconds: u32) -> Self {
        let dir = TempDir::new().unwrap();
        run(ffmpeg, dir.path(), &format!("-f lavfi -i testsrc2=size=320x180:rate=25:duration={seconds} -f lavfi -i sine=duration={seconds} {} -g 25 whole.m3u8", PIECE.replace("-g 50 ", "").replace("-hls_time 2", "-hls_time 1")));
        let text = parts(dir.path(), "whole.m3u8");
        let parts = text.split_inclusive(".ts\n").filter(|p| p.contains("#EXTINF")).map(Into::into).collect();
        Self { dir, parts, target: 1.0 }
    }

    /// Shows the parts `from..to`, with the mark that nothing follows if `end`.
    fn show(&self, from: usize, to: usize, end: bool) {
        let text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:{from}\n{}{}", self.target, self.parts[from..to].concat(), if end { "#EXT-X-ENDLIST\n" } else { "" });
        std::fs::write(self.dir.path().join("new"), text).unwrap();
        std::fs::rename(self.dir.path().join("new"), self.dir.path().join("live.m3u8")).unwrap();
    }

    fn job(&self, addr: std::net::SocketAddr, to: &TempDir) -> Job {
        Job { url: format!("http://{addr}/live.m3u8"), dir: to.path().into(), name: Some("Live".into()), tools: tools::Found { ffmpeg: ffmpeg(), ..Default::default() }, ..Default::default() }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_is_recorded_until_it_ends() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (b, to) = (Broadcast::new(&ffmpeg, 12), TempDir::new().unwrap());
    let server = start_dir("127.0.0.1:0", b.dir.path(), "").await.unwrap();
    b.show(0, 4, false);
    let (tx, progress) = watch::channel(Progress::default());
    let get = stream(b.job(server.addr, &to), Options::default(), CancellationToken::new(), tx);
    let publish = async {
        for n in 5..=12 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            assert!(n < 9 || progress.borrow().live);
            b.show(n - 4, n, n == 12); // Old parts disappear, as they do on most sites.
        }
    };
    let (o, ()) = tokio::join!(get, publish);
    let o = o.unwrap();
    assert_eq!(o.note, None);
    assert_eq!(shape(&ffmpeg, &o.path).0, 300);
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 1, "leftovers");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recording_can_pause_and_be_saved_at_any_time() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (b, to) = (Broadcast::new(&ffmpeg, 20), TempDir::new().unwrap());
    let server = start_dir("127.0.0.1:0", b.dir.path(), "").await.unwrap();
    let all = std::time::Duration::from_secs(1);
    b.show(0, 3, false);
    let run_until = async |from: usize, until: usize, job: Job, pause: bool| {
        let (cancel, finish) = (CancellationToken::new(), job.finish.clone());
        let get = stream(job, Options::default(), cancel.clone(), watch::Sender::new(Progress::default()));
        let publish = async {
            for n in from..=until {
                tokio::time::sleep(all).await;
                b.show(n - 3, n, false);
            }
            tokio::time::sleep(all * 2).await;
            if pause { cancel.cancel() } else { finish.cancel() }
        };
        tokio::join!(get, publish).0
    };
    assert!(matches!(run_until(4, 7, b.job(server.addr, &to), true).await, Err(wormhole_engine::Error::Cancelled)));
    // What was broadcast meanwhile is lost, but that was the user's wish.
    b.show(10, 13, false);
    let o = run_until(14, 16, b.job(server.addr, &to), false).await.unwrap();
    assert_eq!(o.note, None);
    assert_eq!(shape(&ffmpeg, &o.path).0, (7 + 6) * 25);

    // Continuing after the broadcast has gone saves what there is.
    b.show(0, 3, false);
    assert!(run_until(4, 6, b.job(server.addr, &to), true).await.is_err());
    std::fs::remove_file(b.dir.path().join("live.m3u8")).unwrap();
    let o = stream(b.job(server.addr, &to), Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap();
    assert!(o.note.unwrap().contains("no longer there"));
    assert_eq!(shape(&ffmpeg, &o.path).0, 150);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_recording_without_its_mark_is_no_broadcast() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let (b, to) = (Broadcast::new(&ffmpeg, 6), TempDir::new().unwrap());
    let server = start_dir("127.0.0.1:0", b.dir.path(), "").await.unwrap();
    b.show(0, 6, false);
    let o = stream(b.job(server.addr, &to), Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap();
    assert_eq!(shape(&ffmpeg, &o.path).0, 150);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_that_has_not_begun_says_so() {
    let (dir, to) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    std::fs::write(dir.path().join("a.m3u8"), "#EXTM3U\n#EXT-X-TARGETDURATION:1\n").unwrap();
    assert!(get(dir.path(), "a.m3u8", &to, 0).await.unwrap_err().to_string().contains("not begun"));
}

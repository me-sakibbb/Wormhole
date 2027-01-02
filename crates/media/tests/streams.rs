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
        let job = Job { url: url.clone(), headers: vec![], cookies: vec![], dir: to.path().into(), name: Some("a".into()), playlist: None, choice, tools: tools.clone() };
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
    let job = Job { url: url.clone(), headers: vec![], cookies: vec![], dir: to.path().into(), name: None, playlist: None, choice: Choice { audio_only: true, ..Default::default() }, tools: tools.clone() };
    let e = stream(job, Options::default(), CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap_err();
    assert_eq!(e.to_string(), "This video has no sound.");
}

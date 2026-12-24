//! Videos made of many parts: HLS and DASH streams, and pages that yt-dlp understands.
//!
//! Tracks are collected in a work folder next to the final file, then joined by ffmpeg.
mod dash;
mod hls;
mod mux;
mod segments;
pub mod tools;
mod ytdlp;

use hyper::header::HeaderMap;
use segments::Input;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::{header_map, strip_credentials};
use wormhole_engine::{Error, Options, Outcome, Progress, Request, Result, filename, platform, work};

pub(crate) fn err(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

fn protected() -> Error {
    err("This video is copy-protected, so Wormhole cannot download it.")
}

fn changes_format() -> Error {
    err("This stream changes format part-way, for example for adverts. Wormhole cannot join that yet.")
}

/// What an address leads to, and so which engine handles it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    File,
    /// An HLS or DASH playlist.
    Stream,
    /// A web page showing a video.
    Video,
    /// A magnet link or .torrent file.
    Torrent,
}

impl Kind {
    /// Judges by the address alone. Other video pages have to be marked by the user.
    pub fn of(url: &Url) -> Self {
        let path = url.path().to_ascii_lowercase();
        if url.scheme() == "magnet" || path.ends_with(".torrent") {
            return Kind::Torrent;
        }
        if path.ends_with(".m3u8") || path.ends_with(".mpd") {
            return Kind::Stream;
        }
        let host = url.host_str().unwrap_or_default();
        let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(host);
        let video = match host {
            "youtube.com" => ["/watch", "/shorts/", "/live/"].iter().any(|p| path.starts_with(p)),
            "youtu.be" => path.len() > 1,
            "vimeo.com" => path.len() > 1 && path[1..].bytes().all(|b| b.is_ascii_digit()),
            "dailymotion.com" => path.starts_with("/video/"),
            "twitch.tv" => path.starts_with("/videos/"),
            _ => false,
        };
        if video { Kind::Video } else { Kind::File }
    }
}

#[derive(Debug, Clone)]
pub struct Key {
    url: Url,
    iv: [u8; 16],
}

#[derive(Debug, Clone)]
pub struct Segment {
    url: Url,
    range: Option<(u64, u64)>,
    key: Option<Key>,
    /// Playing time.
    seconds: f64,
}

#[derive(Debug, Clone)]
enum Source {
    Segments(Vec<Segment>),
    /// One ordinary file.
    File(Url),
}

#[derive(Debug, Clone)]
struct Track {
    /// Names the track's file, so it must be the same on every run.
    id: String,
    source: Source,
}

impl Track {
    fn new(id: &str, source: Source) -> Self {
        Self { id: filename::sanitise(&id.replace(['/', '\\'], "_")), source }
    }
}

/// The largest that fits `max_height` (0 = no limit), or else the smallest.
fn choose<T>(all: &[T], max_height: u32, rank: impl Fn(&T) -> (u32, u64)) -> Option<&T> {
    let fits = |t: &&T| max_height == 0 || rank(t).0 <= max_height;
    all.iter().filter(fits).max_by_key(|t| rank(t)).or_else(|| all.iter().min_by_key(|t| rank(t)))
}

#[derive(Debug, Clone)]
pub struct Job {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub dir: PathBuf,
    /// Without an extension, because that depends on the contents.
    pub name: Option<String>,
    /// Tallest picture wanted; 0 for the best there is.
    pub max_height: u32,
    pub tools: tools::Found,
}

struct Work {
    folder: PathBuf,
    name: String,
    job: Job,
    opts: Options,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
    started: Instant,
    _awake: platform::KeepAwake,
}

/// A track with the login details its site may see.
struct Ready {
    track: Track,
    headers: HeaderMap,
    site: Url,
    opts: Options,
}

impl Work {
    fn open(job: Job, name: &str, opts: Options, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Self> {
        let work::Work { folder, name } = work::Work::open(&job.dir, &job.url, name)?;
        Ok(Self { folder, name, job, opts, cancel, progress, started: Instant::now(), _awake: platform::KeepAwake::new() })
    }

    /// Downloads all tracks at once.
    async fn collect(&self, tracks: Vec<Ready>) -> Result<(Vec<PathBuf>, segments::Fetched)> {
        let paths: Vec<_> = tracks.iter().map(|t| self.folder.join(&t.track.id)).collect();
        // One slot per plain file, and the last for all the segments together.
        let parts = Arc::new(Mutex::new(vec![Progress::default(); tracks.len() + 1]));
        let report = |slot: usize, p: Progress| {
            let mut all = parts.lock().unwrap();
            all[slot] = p;
            let busy = all.iter().filter(|p| p.done + p.received > 0 || p.connections > 0);
            self.progress.send_replace(Progress {
                name: self.name.clone(),
                total: busy.clone().map(|p| p.total).sum(),
                done: busy.clone().map(|p| p.done).sum(),
                received: busy.clone().map(|p| p.received).sum(),
                connections: busy.map(|p| p.connections).sum(),
                ..Default::default()
            });
        };
        let slot = tracks.len();
        let (mut files, mut inputs, mut pool) = (Vec::new(), Vec::new(), self.opts.clone());
        for (i, t) in tracks.into_iter().enumerate() {
            let file = paths[i].clone();
            match t.track.source {
                Source::Segments(segments) => {
                    pool = t.opts;
                    inputs.push(Input { file, segments, headers: t.headers, site: t.site });
                }
                Source::File(url) => {
                    let mut headers = t.headers;
                    if url.origin() != t.site.origin() {
                        strip_credentials(&mut headers);
                    }
                    let plain = |(k, v): (&hyper::header::HeaderName, &hyper::header::HeaderValue)| {
                        Some((k.to_string(), String::from_utf8(v.as_bytes().to_vec()).ok()?))
                    };
                    let request = Request {
                        url: url.into(),
                        headers: headers.iter().filter_map(plain).collect(),
                        dir: self.folder.clone(),
                        name: Some(t.track.id.clone()),
                        sha256: None,
                        existing: None,
                        mirrors: vec![],
                        key: Some(t.track.id),
                    };
                    files.push((i, file, request, t.opts));
                }
            }
        }
        // If one track fails, the others stop but keep their progress.
        let stop = self.cancel.child_token();
        let guard = |r: Result<segments::Fetched>| {
            if r.is_err() {
                stop.cancel();
            }
            r
        };
        let segments = async {
            if inputs.is_empty() {
                return Ok(segments::Fetched { received: 0, peak: 0, resumed_from: 0 });
            }
            guard(segments::fetch(inputs, pool, &stop, |p| report(slot, p)).await)
        };
        let files = files.into_iter().map(|(i, path, request, opts)| {
            let (report, guard, stop) = (&report, &guard, &stop);
            async move {
                if let Ok(m) = fs::metadata(&path) {
                    // Finished in an earlier run; the engine renames files only when complete.
                    report(i, Progress { total: Some(m.len()), done: m.len(), ..Default::default() });
                    return Ok(segments::Fetched { received: 0, peak: 0, resumed_from: m.len() });
                }
                let (tx, mut rx) = watch::channel(Progress::default());
                let run = wormhole_engine::download(request, opts, stop.clone(), tx);
                let watch = async {
                    while rx.changed().await.is_ok() {
                        let p = rx.borrow_and_update().clone();
                        report(i, p);
                    }
                    std::future::pending::<()>().await
                };
                let done = tokio::select! { r = run => r, _ = watch => unreachable!() };
                guard(done.map(|o| segments::Fetched { received: o.received, peak: o.peak_connections, resumed_from: o.resumed_from }))
            }
        });
        // Two tracks at most: picture and sound.
        let mut files = files;
        let (a, b, c) = tokio::join!(segments, maybe(files.next()), maybe(files.next()));
        let mut sum = segments::Fetched { received: 0, peak: 0, resumed_from: 0 };
        let mut cancelled = false;
        for r in [Some(a), b, c].into_iter().flatten() {
            match r {
                Ok(f) => {
                    sum.received += f.received;
                    sum.peak += f.peak;
                    sum.resumed_from += f.resumed_from;
                }
                Err(Error::Cancelled) => cancelled = true,
                Err(e) => return Err(e),
            }
        }
        if cancelled { Err(Error::Cancelled) } else { Ok((paths, sum)) }
    }

    /// Moves the finished file into place and clears up.
    fn finish(self, file: &Path, fetched: segments::Fetched) -> Result<Outcome> {
        let ext = file.extension().unwrap_or_default().to_string_lossy();
        let path = filename::unique(&self.job.dir, &filename::sanitise(&format!("{}.{ext}", self.name)));
        platform::rename(file, &path)?;
        if let Ok(url) = Url::parse(&self.job.url) {
            platform::mark_of_the_web(&path, &url);
        }
        let _ = fs::remove_dir_all(&self.folder);
        Ok(Outcome {
            bytes: fs::metadata(&path)?.len(),
            path,
            received: fetched.received,
            elapsed: self.started.elapsed(),
            resumed_from: fetched.resumed_from,
            peak_connections: fetched.peak,
            etag: None,
            copied: false,
            routes: vec![],
        })
    }

    async fn run(self, tracks: Vec<Ready>) -> Result<Outcome> {
        let (paths, fetched) = self.collect(tracks).await?;
        let joined = mux::join(&paths, &self.folder, self.job.tools.ffmpeg.as_deref(), &self.cancel).await?;
        self.finish(&joined, fetched)
    }
}

async fn maybe<F: Future>(f: Option<F>) -> Option<F::Output> {
    Some(f?.await)
}

async fn playlist(url: &Url, site: &Url, headers: &HeaderMap) -> Result<(String, Url)> {
    let mut headers = headers.clone();
    if url.origin() != site.origin() {
        strip_credentials(&mut headers);
    }
    let mut tries = 0;
    loop {
        match segments::small(url, &headers, 32 << 20).await {
            Ok((text, url)) => return Ok((String::from_utf8_lossy(&text).into_owned(), url)),
            Err(e) if e.is_transient() && tries < 3 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(250 << tries)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Reads a playlist and everything it refers to, up to the list of parts.
async fn read(url: &Url, headers: &HeaderMap, max_height: u32) -> Result<Vec<Track>> {
    let (text, base) = playlist(url, url, headers).await?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('<') && text.contains("<MPD") {
        return dash::parse(text, &base, max_height);
    }
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(err("That address is not a video stream."));
    }
    let (video, audio) = match hls::parse(text, &base, max_height)? {
        hls::Playlist::Media(t) => return Ok(vec![t]),
        hls::Playlist::Master { video, audio } => (video, audio),
    };
    let load = async |u: Url, id: &str| {
        let (text, base) = playlist(&u, url, headers).await?;
        match hls::parse(&text, &base, 0)? {
            hls::Playlist::Media(t) => Ok(Track { id: id.into(), ..t }),
            _ => Err(err("The stream's playlists refer to each other.")),
        }
    };
    let (v, a) = tokio::join!(load(video, "video"), async { Some(load(audio?, "audio").await) });
    let mut tracks = vec![v?];
    tracks.extend(a.transpose()?);
    Ok(tracks)
}

/// Playlists have generic names, so look for a telling part of the address.
pub fn title(url: &Url) -> String {
    let dull = ["master", "index", "playlist", "manifest", "main", "video", "stream", "chunklist", "prog_index", "hls", "dash"];
    let parts = url.path_segments().into_iter().flatten().rev().map(|s| filename::from_response(None, &url.join(&format!("/{s}")).unwrap_or(url.clone()), None));
    let stems = parts.map(|s| s.rsplit_once('.').map_or(s.clone(), |(a, _)| a.to_string()));
    stems
        .into_iter()
        .find(|s| s != "download" && s.len() > 2 && !dull.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or_else(|| url.host_str().unwrap_or("video").to_string())
}

/// Downloads an HLS or DASH stream.
pub async fn stream(job: Job, opts: Options, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Outcome> {
    let url = Url::parse(&job.url).map_err(|e| Error::Url(e.to_string()))?;
    let headers = header_map(&job.headers);
    let tracks = tokio::select! {
        t = read(&url, &headers, job.max_height) => t?,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    let name = job.name.clone().unwrap_or_else(|| title(&url));
    let work = Work::open(job, &name, opts.clone(), cancel, progress)?;
    let ready = tracks.into_iter().map(|track| Ready { track, headers: headers.clone(), site: url.clone(), opts: opts.clone() });
    work.run(ready.collect()).await
}

/// Downloads the video shown on a web page, with the help of yt-dlp.
pub async fn video(job: Job, opts: Options, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Outcome> {
    let mut found = ytdlp::look_up(&job, &cancel).await?;
    let name = job.name.clone().unwrap_or_else(|| found.title.clone());
    let work = Work::open(job, &name, opts.clone(), cancel.clone(), progress)?;
    // Refusals come at the start, and fresh links are a better answer to them than waiting.
    let opts = Options { fail_fast: true, ..opts };
    for again in [true, false] {
        let Some(tracks) = found.tracks(&opts, work.job.max_height, &cancel).await? else { break };
        match work.collect(tracks).await {
            Ok((paths, fetched)) => {
                let joined = mux::join(&paths, &work.folder, work.job.tools.ffmpeg.as_deref(), &work.cancel).await?;
                return work.finish(&joined, fetched);
            }
            Err(e @ (Error::Cancelled | Error::Disk(_) | Error::NoSpace { .. })) => return Err(e),
            Err(e) => eprintln!("the video site refused: {e}"),
        }
        if again {
            found = ytdlp::look_up(&work.job, &cancel).await?;
        }
    }
    // Some sites only answer yt-dlp itself.
    let file = ytdlp::download(&work.job, &work.folder, &work.name, &work.cancel, &work.progress).await?;
    work.finish(&file, segments::Fetched { received: 0, peak: 0, resumed_from: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_telling_part_of_the_address() {
        let t = |u| title(&Url::parse(u).unwrap());
        assert_eq!(t("https://a.test/films/My%20Trip/master.m3u8?x=1"), "My Trip");
        assert_eq!(t("https://a.test/clip.mp4/index.m3u8"), "clip");
        assert_eq!(t("https://a.test/index.m3u8"), "a.test");
    }

    #[test]
    fn kinds_follow_from_the_address() {
        let k = |u| Kind::of(&Url::parse(u).unwrap());
        assert_eq!(k("https://a.test/x/Master.M3U8?token=1"), Kind::Stream);
        assert_eq!(k("https://www.youtube.com/watch?v=abc"), Kind::Video);
        assert_eq!(k("https://www.youtube.com/feed"), Kind::File);
        assert_eq!(k("https://vimeo.com/12345"), Kind::Video);
        assert_eq!(k("https://a.test/watch.zip"), Kind::File);
        assert_eq!(k("magnet:?xt=urn:btih:abc"), Kind::Torrent);
    }
}

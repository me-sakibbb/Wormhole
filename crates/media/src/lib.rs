//! Videos made of many parts: HLS and DASH streams, and pages that yt-dlp understands.
//!
//! Tracks are collected in a work folder next to the final file, then joined by ffmpeg.
mod dash;
mod hls;
mod live;
mod login;
mod mux;
mod segments;
mod subs;
pub mod tools;
mod ytdlp;

use hyper::header::HeaderMap;
pub use login::Cookie;
use segments::{Input, Missing, Rules};
pub use segments::small;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subs::Sub;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::{header_map, strip_credentials};
use wormhole_engine::{Cause, Error, Options, Outcome, Progress, Request, Result, filename, log, platform, work};

pub(crate) fn err(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

pub(crate) fn known(cause: Cause, message: impl Into<String>) -> Error {
    Error::Known(cause, message.into())
}

fn protected() -> Error {
    known(Cause::Protected, "This video is copy-protected, so Wormhole cannot download it.")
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
            "youtube.com" => ["/watch", "/shorts/", "/live/", "/playlist"].iter().any(|p| path.starts_with(p)),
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
    /// The broadcaster says that there is nothing to load.
    gap: bool,
}

impl Segment {
    fn new(url: Url, seconds: f64) -> Self {
        Self { url, range: None, key: None, seconds, gap: false }
    }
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
    /// Videos with adverts consist of several stretches, one after the other.
    stretch: usize,
    /// Sound by itself.
    sound: bool,
}

/// A finished track on disk.
struct Piece {
    stretch: usize,
    sound: bool,
    path: PathBuf,
}

impl Track {
    fn new(id: &str, source: Source) -> Self {
        Self { id: filename::sanitise(&id.replace(['/', '\\'], "_")), source, stretch: 0, sound: false }
    }
}

/// What to take from a video.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    /// Tallest picture wanted; 0 for the best there is.
    pub max_height: u32,
    pub audio_only: bool,
    /// Languages, with "auto:" in front for subtitles made by speech recognition.
    pub subtitles: Vec<String>,
}

impl Choice {
    /// Names the unfinished download. Two qualities of one video must not share a folder,
    /// or parts of both would end up in one file.
    pub fn work_key(&self, url: &str) -> String {
        match (self.audio_only, self.max_height) {
            (true, _) => format!("{url} sound"),
            (_, 0) => url.into(),
            (_, h) => format!("{url} {h}p"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quality {
    pub height: u32,
    /// What people call it: the shorter side, so that upright videos are not "1920p".
    pub name: u32,
    /// Bytes, sound included, if the site says so.
    pub size: Option<u64>,
}

impl Quality {
    fn new(width: u32, height: u32, size: Option<u64>) -> Self {
        Self { height, name: if width == 0 { height } else { width.min(height) }, size }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Language {
    pub id: String,
    pub name: Option<String>,
    pub automatic: bool,
}

/// What a video offers to choose from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Menu {
    pub title: String,
    /// Best first.
    pub qualities: Vec<Quality>,
    pub sound_size: Option<u64>,
    pub subtitles: Vec<Language>,
    /// The videos of a playlist or album. Empty for a single video.
    pub entries: Vec<Entry>,
    /// There are more than could be listed.
    pub more: bool,
}

/// One video of a list, to be added as a download of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub seconds: Option<f64>,
    pub kind: Kind,
}

impl Menu {
    fn new(title: String, mut qualities: Vec<Quality>, sound_size: Option<u64>, subs: &[Sub]) -> Self {
        qualities.sort_by_key(|q| std::cmp::Reverse(q.height));
        qualities.dedup_by_key(|q| q.height);
        let language = |s: &Sub| Language { id: s.id.clone(), name: s.name.clone(), automatic: s.id.starts_with(subs::AUTO) };
        Self { title, qualities, sound_size, subtitles: subs.iter().map(language).collect(), ..Default::default() }
    }

    /// Which of the subtitles these wishes stand for.
    pub fn matching(&self, wishes: &[String]) -> Vec<String> {
        let all: Vec<_> = self.subtitles.iter().map(|l| Sub { id: l.id.clone(), name: None, place: subs::Place::Segments(vec![]) }).collect();
        subs::wanted(&all, wishes).into_iter().map(|s| s.id.clone()).collect()
    }
}

/// Lists what there is to choose. For web pages the look-up is kept for the download itself.
pub async fn menu(url: &str, headers: &[(String, String)], cookies: &[Cookie], kind: Kind, text: Option<String>, tools: &tools::Found) -> Result<Menu> {
    let parsed = Url::parse(url).map_err(|e| Error::Url(e.to_string()))?;
    if kind == Kind::Video {
        return ytdlp::menu(url, headers, cookies, tools).await;
    }
    let (text, base) = match text {
        Some(t) => (t, parsed.clone()),
        None => playlist(&parsed, &parsed, &header_map(headers)).await?,
    };
    let text = text.trim_start_matches('\u{feff}');
    let (qualities, subs) = if is_dash(text) { dash::menu(text, &base)? } else { (hls::qualities(text), hls::subtitles(text, &base)) };
    Ok(Menu::new(title(&parsed), qualities, None, &subs))
}

fn is_dash(text: &str) -> bool {
    text.trim_start().starts_with('<') && text.contains("<MPD")
}

/// The largest that fits `max_height` (0 = no limit), or else the smallest.
fn choose<T>(all: &[T], max_height: u32, rank: impl Fn(&T) -> (u32, u64)) -> Option<&T> {
    let fits = |t: &&T| max_height == 0 || rank(t).0 <= max_height;
    all.iter().filter(fits).max_by_key(|t| rank(t)).or_else(|| all.iter().min_by_key(|t| rank(t)))
}

#[derive(Debug, Clone, Default)]
pub struct Job {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The user's login for a web page. Used only if the site refuses without it.
    pub cookies: Vec<Cookie>,
    pub dir: PathBuf,
    /// Without an extension, because that depends on the contents.
    pub name: Option<String>,
    /// The text of the stream's playlist, if that has no address. `url` is then the page it is from.
    pub playlist: Option<String>,
    pub choice: Choice,
    pub tools: tools::Found,
    /// Ends the recording of a broadcast and keeps what there is.
    pub finish: CancellationToken,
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

/// Subtitles as SRT, by language, and the languages that could not be had.
#[derive(Default)]
struct Texts {
    good: Vec<(String, String)>,
    failed: Vec<String>,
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
        let work::Work { folder, name } = work::Work::open(&job.dir, &job.choice.work_key(&job.url), name)?;
        Ok(Self { folder, name, job, opts, cancel, progress, started: Instant::now(), _awake: platform::KeepAwake::new() })
    }

    /// Downloads all tracks at once.
    async fn collect(&self, tracks: Vec<Ready>, rules: Rules) -> Result<(Vec<Piece>, segments::Fetched)> {
        let pieces: Vec<_> = tracks.iter().map(|t| Piece { stretch: t.track.stretch, sound: t.track.sound, path: self.folder.join(&t.track.id) }).collect();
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
        // How far picture and sound have come, for telling where something is missing.
        let mut at = [0.0; 2];
        for (i, t) in tracks.into_iter().enumerate() {
            let file = pieces[i].path.clone();
            match t.track.source {
                Source::Segments(segments) => {
                    pool = t.opts;
                    let sound = t.track.sound;
                    let begins = at[usize::from(sound)];
                    at[usize::from(sound)] += segments.iter().map(|s| s.seconds).sum::<f64>();
                    inputs.push(Input { file, segments, headers: t.headers, site: t.site, sound, begins });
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
                        form: None,
                    };
                    // Links of tracks expire, and are replaced without the user.
                    files.push((t.track.sound, i, file, request, Options { heed_limits: false, ..t.opts }));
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
                return Ok(segments::Fetched::default());
            }
            guard(segments::fetch(inputs, pool, rules, &stop, |p| report(slot, p)).await)
        };
        let one = |i: usize, path: PathBuf, request: Request, opts: Options| {
            let (report, guard, stop) = (&report, &guard, &stop);
            async move {
                if let Ok(m) = fs::metadata(&path) {
                    // Finished in an earlier run; the engine renames files only when complete.
                    report(i, Progress { total: Some(m.len()), done: m.len(), ..Default::default() });
                    return Ok(segments::Fetched { resumed_from: m.len(), ..Default::default() });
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
                guard(done.map(|o| segments::Fetched { received: o.received, peak: o.peak_connections, resumed_from: o.resumed_from, ..Default::default() }))
            }
        };
        // Picture and sound at once, but the stretches of each in order.
        let (sounds, pictures): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.0);
        let in_order = async |files: Vec<(bool, usize, PathBuf, Request, Options)>| {
            let mut all = Vec::new();
            for (_, i, path, request, opts) in files {
                all.push(one(i, path, request, opts).await);
                if all.last().is_some_and(Result::is_err) {
                    break;
                }
            }
            all
        };
        let (a, b, c) = tokio::join!(segments, in_order(pictures), in_order(sounds));
        let mut sum = segments::Fetched::default();
        let mut cancelled = false;
        for r in std::iter::once(a).chain(b).chain(c) {
            match r {
                Ok(f) => {
                    sum.received += f.received;
                    sum.peak += f.peak;
                    sum.resumed_from += f.resumed_from;
                    sum.missing.extend(f.missing);
                }
                Err(Error::Cancelled) => cancelled = true,
                Err(e) => return Err(e),
            }
        }
        if cancelled { Err(Error::Cancelled) } else { Ok((pieces, sum)) }
    }

    /// Never fails, because the video matters more.
    async fn subtitles(&self, all: &[Sub], site: &Url, headers: &HeaderMap) -> Texts {
        let mut out = Texts::default();
        let wanted = subs::wanted(all, &self.job.choice.subtitles);
        // One after the other: sites are quick to refuse many requests for subtitles.
        for (i, s) in wanted.into_iter().enumerate() {
            let folder = self.folder.join(format!("subtitles-{i}"));
            let got = tokio::select! {
                r = subs::fetch(s, site, headers, &folder, &self.opts, &self.cancel) => r,
                _ = self.cancel.cancelled() => return out,
            };
            match got {
                Ok(text) => {
                    let mut language = subs::language(&s.id);
                    if out.good.iter().any(|(l, _)| *l == language) {
                        language += "-auto"; // The user wanted both kinds.
                    }
                    out.good.push((language, text));
                }
                Err(e) => {
                    log::note(format!("no subtitles for {}: {e}", s.id));
                    out.failed.push(s.name.clone().unwrap_or_else(|| s.id.clone()));
                }
            }
        }
        out
    }

    /// Moves the finished file into place and clears up.
    fn finish(self, file: &Path, fetched: segments::Fetched, mut texts: Texts, more: Option<String>) -> Result<Outcome> {
        let ext = file.extension().unwrap_or_default().to_string_lossy();
        let path = filename::place(file, &self.job.dir, &filename::sanitise(&format!("{}.{ext}", self.name)))?;
        if let Ok(url) = Url::parse(&self.job.url) {
            platform::mark_of_the_web(&path, &url);
        }
        let mut extra = Vec::new();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        for (language, text) in texts.good {
            // Players look for the video's name followed by the language.
            let written = self.folder.join("subtitles.srt");
            let placed = fs::write(&written, text).and_then(|()| filename::place(&written, &self.job.dir, &format!("{stem}.{language}.srt")));
            match placed {
                Ok(to) => extra.push(to),
                Err(_) => texts.failed.push(language),
            }
        }
        let subtitles = (!texts.failed.is_empty()).then(|| format!("Without subtitles for: {}. The site did not deliver them.", texts.failed.join(", ")));
        let notes: Vec<_> = [more, missing(&fetched.missing), subtitles].into_iter().flatten().collect();
        let note = (!notes.is_empty()).then(|| notes.join(" "));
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
            extra,
            note,
        })
    }

    async fn join(&self, pieces: Vec<Piece>) -> Result<PathBuf> {
        let size = pieces.iter().filter_map(|p| fs::metadata(&p.path).ok()).map(|m| m.len()).sum();
        self.progress.send_modify(|p| (p.joining, p.connections, p.done, p.total) = (true, 0, size, Some(size)));
        let (folder, ffmpeg, sound) = (&self.folder, self.job.tools.ffmpeg.as_deref(), self.job.choice.audio_only);
        let mut stretches: BTreeMap<usize, Vec<PathBuf>> = BTreeMap::new();
        let mut apart: [Vec<PathBuf>; 2] = Default::default();
        for p in pieces {
            stretches.entry(p.stretch).or_default().push(p.path.clone());
            apart[usize::from(p.sound)].push(p.path);
        }
        if stretches.len() == 1 {
            let only = stretches.into_values().next().unwrap_or_default();
            return mux::join(&only, folder, "joined", ffmpeg, sound, &self.cancel).await;
        }
        let uneven = apart.iter().all(|a| !a.is_empty()) && apart[0].len() != apart[1].len();
        if uneven {
            // Picture and sound were cut at different places, so put each together first.
            let mut whole = Vec::new();
            for (i, files) in apart.into_iter().enumerate() {
                let own = folder.join(format!("apart-{i}"));
                fs::create_dir_all(&own)?;
                let mut out = Vec::new();
                for (n, f) in files.into_iter().enumerate() {
                    out.push(mux::join(&[f], &own, &format!("joined-{n}"), ffmpeg, i == 1, &self.cancel).await?);
                }
                whole.push(mux::follow_on(out, &own, ffmpeg, i == 1, &self.cancel).await?);
            }
            return mux::join(&whole, folder, "joined", ffmpeg, sound, &self.cancel).await;
        }
        let mut out = Vec::new();
        for (i, tracks) in stretches {
            out.push(mux::join(&tracks, folder, &format!("joined-{i}"), ffmpeg, sound, &self.cancel).await?);
        }
        mux::follow_on(out, folder, ffmpeg, sound, &self.cancel).await
    }
}

/// Tells where the video has holes.
fn missing(all: &[Missing]) -> Option<String> {
    let mut all: Vec<_> = all.iter().map(|m| (m.at, m.at + m.seconds)).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for (from, to) in all {
        match spans.last_mut() {
            Some(s) if from <= s.1 + 0.5 => s.1 = s.1.max(to),
            _ => spans.push((from, to)),
        }
    }
    let clock = |s: f64| {
        let s = s.round() as u64;
        if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
    };
    let text: Vec<_> = spans.iter().take(5).map(|(a, b)| format!("{} to {}", clock(*a), clock(*b))).collect();
    let more = if spans.len() > 5 { format!(" and {} more places", spans.len() - 5) } else { String::new() };
    (!spans.is_empty()).then(|| format!("Missing because the site did not deliver it: {}{more}.", text.join(", ")))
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

/// What a playlist leads to.
struct Stream {
    /// Everything there is so far, by stretch.
    tracks: Vec<Track>,
    subs: Vec<Sub>,
    /// The playlists themselves, for broadcasts that go on.
    feeds: Vec<live::Feed>,
    live: bool,
}

/// Loads the first of these playlists that answers.
async fn load(places: &[Url], site: &Url, headers: &HeaderMap, names: &hls::Names, turn: usize) -> Result<hls::Media> {
    let mut problem = err("The stream lists no videos.");
    for i in 0..places.len() {
        let read = async {
            let (text, base) = playlist(&places[(turn + i) % places.len()], site, headers).await?;
            match hls::parse(&text, &base, &Choice::default(), names)? {
                hls::Playlist::Media(m) => Ok(m),
                _ => Err(err("The stream's playlists refer to each other.")),
            }
        };
        match read.await {
            Ok(m) => return Ok(m),
            Err(e) => problem = e,
        }
    }
    Err(problem)
}

/// Reads a playlist and everything it refers to, up to the list of parts. `text` is the playlist
/// itself, if it is known already. Each `turn` prefers other servers, if the stream names several.
async fn read(url: &Url, text: Option<&str>, headers: &HeaderMap, choice: &Choice, turn: usize) -> Result<Stream> {
    let (text, base) = match text {
        Some(t) => (t.to_string(), url.clone()),
        None => playlist(url, url, headers).await?,
    };
    let text = text.trim_start_matches('\u{feff}');
    if is_dash(text) {
        return Ok(Stream { tracks: dash::parse(text, &base, choice, turn)?, subs: dash::menu(text, &base)?.1, feeds: vec![], live: false });
    }
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(known(Cause::Unreadable, "That address is not a video stream."));
    }
    let feed = |places, names, sound| live::Feed { places, names, sound, headers: headers.clone(), site: url.clone(), seen: None, renewable: false };
    let (mut feeds, mut lists, subs) = match hls::parse(text, &base, choice, &hls::Names::new())? {
        hls::Playlist::Media(m) => (vec![feed(vec![url.clone()], hls::Names::new(), false)], vec![m], vec![]),
        hls::Playlist::Master { video, audio, names } => {
            let of = async |places: &[Url]| if places.is_empty() { Ok(None) } else { load(places, url, headers, &names, turn).await.map(Some) };
            let (v, a) = tokio::join!(of(&video), of(&audio));
            let lists = [v?, a?];
            // Sound goes beside a picture, but alone it is the main track.
            let beside = !video.is_empty();
            let feeds = [(video, false), (audio, beside)].into_iter().filter(|(p, _)| !p.is_empty()).map(|(p, s)| feed(p, names.clone(), s)).collect();
            (feeds, lists.into_iter().flatten().collect(), hls::subtitles(text, &base))
        }
    };
    let mut live = false;
    // Many finished recordings lack the mark at their end. Those do not grow any more.
    // A playlist that only came as text cannot be read again.
    let usable = !feeds.iter().flat_map(|f| &f.places).any(|u| u.fragment().is_some_and(|f| f.starts_with("playlist-")));
    if usable && let Some(wait) = lists.iter().filter(|l| !l.ended).map(|l| l.target * 1.5).reduce(f64::max) {
        tokio::time::sleep(Duration::from_secs_f64(wait.clamp(2.0, 15.0))).await;
        for (feed, list) in feeds.iter().zip(&mut lists).filter(|(_, l)| !l.ended) {
            let mut now = load(&feed.places, url, headers, &feed.names, turn).await?;
            let last = |m: &hls::Media| m.parts.last().map(|p| p.sequence);
            if now.parts.is_empty() {
                return Err(known(Cause::Live, "The broadcast has not begun yet. Start the download again once it has."));
            }
            live |= !now.ended && last(&now) != last(list);
            // Broadcasts drop their oldest parts from the list, often before the server does.
            if let Some(first) = now.parts.first().map(|p| p.sequence) {
                let mut all = std::mem::take(&mut list.parts);
                all.retain(|p| p.sequence < first);
                all.append(&mut now.parts);
                now.parts = all;
            }
            *list = now;
        }
        if live {
            for (feed, list) in feeds.iter_mut().zip(&lists) {
                feed.seen = Some(list.clone());
            }
        }
    }
    let mut tracks = Vec::new();
    for (feed, list) in feeds.iter().zip(lists) {
        let name = if feed.sound { "audio" } else { "video" };
        for (i, segments) in list.stretches().into_iter().enumerate() {
            let id = if i == 0 { name.to_string() } else { format!("{name}-{i}") };
            tracks.push(Track { stretch: i, sound: feed.sound, ..Track::new(&id, Source::Segments(segments)) });
        }
    }
    Ok(Stream { tracks, subs, feeds, live })
}

/// Reads the playlist again when its links have expired.
fn reload(url: &Url, headers: &HeaderMap, choice: &Choice) -> segments::Reload {
    let (url, headers, choice) = (url.clone(), headers.clone(), choice.clone());
    Arc::new(move |turn| {
        let (url, headers, choice) = (url.clone(), headers.clone(), choice.clone());
        Box::pin(async move {
            let s = read(&url, None, &headers, &choice, turn).await?;
            let parts = |t: Track| match t.source {
                Source::Segments(s) => Some(s),
                Source::File(_) => None,
            };
            Ok(s.tracks.into_iter().filter_map(parts).collect())
        })
    })
}

/// The share of a video that may be missing. The user is told what is.
const MAY_MISS: f64 = 0.01;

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

/// Downloads an HLS or DASH stream, or records it for as long as it is live.
pub async fn stream(job: Job, opts: Options, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Outcome> {
    let url = Url::parse(&job.url).map_err(|e| Error::Url(e.to_string()))?;
    let headers = header_map(&job.headers);
    let begun = work::Work::find(&job.dir, &job.choice.work_key(&job.url)).is_some_and(|w| live::begun(&w.folder));
    let found = tokio::select! {
        t = read(&url, job.playlist.as_deref(), &headers, &job.choice, 0) => t,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    let name = job.name.clone().unwrap_or_else(|| title(&url));
    let found = match found {
        // The broadcast is over, but there is something to show for it.
        Err(Error::Status(_) | Error::Known(..)) if begun => {
            let work = Work::open(job, &name, opts, cancel, progress)?;
            let (pieces, fetched, note) = live::recorded(&work.folder);
            let joined = work.join(pieces).await?;
            return work.finish(&joined, fetched, Texts::default(), note);
        }
        f => f?,
    };
    let rules = Rules { reload: job.playlist.is_none().then(|| reload(&url, &headers, &job.choice)), may_miss: MAY_MISS };
    let work = Work::open(job, &name, opts.clone(), cancel, progress)?;
    if found.live || begun {
        return record(work, &found.feeds).await;
    }
    let ready = found.tracks.into_iter().map(|track| Ready { track, headers: headers.clone(), site: url.clone(), opts: opts.clone() });
    let (got, texts) = tokio::join!(work.collect(ready.collect(), rules), work.subtitles(&found.subs, &url, &headers));
    let (pieces, fetched) = got?;
    let joined = work.join(pieces).await?;
    work.finish(&joined, fetched, texts, None)
}

async fn record(work: Work, feeds: &[live::Feed]) -> Result<Outcome> {
    let (pieces, fetched, note) = live::record(&work, feeds).await?;
    save_recording(work, pieces, fetched, note).await
}

async fn save_recording(work: Work, pieces: Vec<Piece>, fetched: segments::Fetched, note: Option<String>) -> Result<Outcome> {
    if pieces.is_empty() {
        work::Work { folder: work.folder.clone(), name: String::new() }.remove();
        return Err(known(Cause::Live, "Nothing of the broadcast has arrived yet, so there is nothing to save."));
    }
    let joined = work.join(pieces).await?;
    work.finish(&joined, fetched, Texts::default(), note)
}

/// Downloads the video shown on a web page, with the help of yt-dlp.
pub async fn video(job: Job, opts: Options, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Outcome> {
    let page = Url::parse(&job.url).map_err(|e| Error::Url(e.to_string()))?;
    let begun = work::Work::find(&job.dir, &job.choice.work_key(&job.url)).is_some_and(|w| live::begun(&w.folder));
    let mut found = match ytdlp::look_up(&job, &cancel).await {
        Err(Error::Known(..)) if begun => {
            let name = job.name.clone().unwrap_or_default();
            let work = Work::open(job, &name, opts, cancel, progress)?;
            let (pieces, fetched, note) = live::recorded(&work.folder);
            return save_recording(work, pieces, fetched, note).await;
        }
        f => f?,
    };
    let mut texts = None;
    let name = job.name.clone().unwrap_or_else(|| found.title.clone());
    let work = Work::open(job, &name, opts.clone(), cancel.clone(), progress)?;
    while found.live {
        let before = live::size(&work.folder);
        match live::record(&work, &found.feeds()).await {
            Ok((pieces, fetched, note)) => return save_recording(work, pieces, fetched, note).await,
            // The links of long broadcasts expire on the way.
            Err(Error::Status(401 | 403 | 404 | 410)) if live::size(&work.folder) > before => match ytdlp::look_up(&work.job, &cancel).await {
                Ok(f) if f.live => found = f,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                _ => {
                    let (pieces, fetched, _) = live::recorded(&work.folder);
                    return save_recording(work, pieces, fetched, None).await;
                }
            },
            Err(Error::Status(_)) if live::begun(&work.folder) => {
                let (pieces, fetched, note) = live::recorded(&work.folder);
                return save_recording(work, pieces, fetched, note).await;
            }
            Err(e) => return Err(e),
        }
    }
    // Refusals come at the start, and fresh links are a better answer to them than waiting.
    let opts = Options { fail_fast: true, ..opts };
    for again in [true, false] {
        let Some(tracks) = found.tracks(&opts, &work.job.choice, &cancel).await? else { break };
        // The first round also fetches the subtitles.
        let side = async { if texts.is_none() { texts = Some(work.subtitles(&found.subs, &page, &found.headers).await) } };
        // Fresh links may still bring what the first ones do not.
        let rules = Rules { reload: None, may_miss: if again { 0.0 } else { MAY_MISS } };
        match tokio::join!(work.collect(tracks, rules), side).0 {
            Ok((pieces, fetched)) => {
                let joined = work.join(pieces).await?;
                return work.finish(&joined, fetched, texts.unwrap_or_default(), None);
            }
            Err(e @ (Error::Cancelled | Error::Disk(_) | Error::NoSpace { .. })) => return Err(e),
            Err(e) => log::note(format!("the video site refused: {e}")),
        }
        if again {
            found = ytdlp::look_up(&work.job, &cancel).await?;
        }
    }
    // Some sites only answer yt-dlp itself.
    let file = match ytdlp::download(&work.job, found.login, &work.folder, &work.name, &work.cancel, &work.progress).await {
        // The full video cannot be had, but an earlier run recorded some of it live.
        Err(Error::Known(..) | Error::Other(_)) if live::begun(&work.folder) => {
            let (pieces, fetched, note) = live::recorded(&work.folder);
            return save_recording(work, pieces, fetched, note).await;
        }
        f => f?,
    };
    let texts = match texts {
        Some(t) => t,
        None => work.subtitles(&found.subs, &page, &found.headers).await,
    };
    work.finish(&file, segments::Fetched::default(), texts, None)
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
    fn holes_are_described_once() {
        let m = |at, seconds| Missing::at(at, seconds);
        assert_eq!(missing(&[]), None);
        let all = [m(3700.0, 6.0), m(10.0, 6.0), m(10.0, 6.0), m(16.0, 6.0)];
        assert_eq!(missing(&all).unwrap(), "Missing because the site did not deliver it: 0:10 to 0:22, 1:01:40 to 1:01:46.");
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

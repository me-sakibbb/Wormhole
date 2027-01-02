//! Downloads many small parts at once and joins them in order, without temporary files:
//! parts that arrive early wait in memory.
use crate::{Segment, err};
use aes::Aes128;
use bytes::Bytes;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use hyper::header::{self, HeaderMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::{Conn, resolve, strip_credentials};
use wormhole_engine::controller::Controller;
use wormhole_engine::probe::{Tag, content_range, probe, text};
use wormhole_engine::route::{Protocol, Route, Via};
use wormhole_engine::{Error, Options, Progress, Result, edges, log};

const STALL: Duration = Duration::from_secs(20);
const TRIES: u32 = 6;
/// Bytes that make it worth continuing a broken part instead of starting it again.
const WORTHWHILE: u64 = 64 << 10;
const SAVE_EVERY: Duration = Duration::from_secs(3);

/// One track to assemble.
pub struct Input {
    pub file: PathBuf,
    pub segments: Vec<Segment>,
    /// Login details in here only go to `site`.
    pub headers: HeaderMap,
    pub site: Url,
    /// Sound by itself, as opposed to the picture or both.
    pub sound: bool,
    /// Where this begins in the whole video, in seconds.
    pub begins: f64,
}

type Parts = Vec<Vec<Segment>>;
/// Reads the playlist again and gives the parts of every input. The number goes up each time, so
/// that other servers can be tried.
pub type Reload = Arc<dyn Fn(usize) -> Pin<Box<dyn Future<Output = Result<Parts>> + Send>> + Send + Sync>;

/// What to do about parts that cannot be had.
#[derive(Clone, Default)]
pub struct Rules {
    pub reload: Option<Reload>,
    /// The share of the playing time that may be missing in the end.
    pub may_miss: f64,
}

/// A part that is missing in the file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Missing {
    index: usize,
    /// Seconds from the start of the video.
    pub at: f64,
    pub seconds: f64,
}

impl Missing {
    pub fn at(at: f64, seconds: f64) -> Self {
        Self { index: 0, at, seconds }
    }
}

/// How far a track had been written when it was last known to be safely on disk.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
struct Saved {
    /// Tells whether the playlist still describes the same parts.
    identity: String,
    parts: usize,
    bytes: u64,
    #[serde(default)]
    missing: Vec<Missing>,
}

type Record = BTreeMap<String, Saved>;

fn record_path(folder: &Path) -> PathBuf {
    folder.join("parts.json")
}

fn save(folder: &Path, record: &Record) -> std::io::Result<()> {
    let (path, tmp) = (record_path(folder), folder.join("parts.tmp"));
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(record)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)
}

/// Addresses often carry fresh tokens each time, so only the layout counts.
fn identity(segments: &[Segment]) -> String {
    let mut h = Sha256::new();
    for s in segments {
        h.update(s.seconds.to_bits().to_le_bytes());
        h.update(format!("{:?}{}", s.range, s.key.is_some()));
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads a small text or key completely.
pub async fn small(url: &Url, headers: &HeaderMap, most: usize) -> Result<(Vec<u8>, Url)> {
    let read = async {
        let mut p = probe(url, headers, 0, &[]).await?;
        let mut all = Vec::new();
        while let Some(part) = p.body.next().await {
            all.extend_from_slice(&part.map_err(Error::Network)?);
            if all.len() > most {
                return Err(err("The server sent something other than a video stream."));
            }
        }
        Ok((all, p.url))
    };
    tokio::time::timeout(Duration::from_secs(30), read).await.map_err(|_| Error::Network("timed out".into()))?
}

struct Job {
    track: usize,
    index: usize,
    tries: u32,
    copies: u32,
    started: Instant,
    done: bool,
    /// How often the playlist was read again for this part.
    renewed: u32,
    /// How many parts were finished when this one first failed.
    failed_at: Option<u32>,
    /// Stops the slower copy.
    cancel: CancellationToken,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    fresh: usize,
    again: VecDeque<(Instant, usize)>,
    /// Parts that wait for the playlist to be read again.
    stuck: Vec<usize>,
    /// Finished parts waiting for an earlier one, by track.
    early: Vec<BTreeMap<usize, Vec<Bytes>>>,
    /// The next part to write, by track.
    next: Vec<usize>,
    finished: u32,
    /// Sum of the time that finished parts took.
    took: Duration,
}

struct Ctx {
    inputs: Vec<Input>,
    /// Like those of the inputs, with the newest links.
    segments: RwLock<Parts>,
    rules: Rules,
    /// By track.
    missing: Mutex<Vec<Vec<Missing>>>,
    opts: Options,
    queue: Mutex<Queue>,
    addresses: tokio::sync::Mutex<HashMap<String, Vec<SocketAddr>>>,
    keys: Mutex<HashMap<Url, Arc<OnceCell<[u8; 16]>>>>,
    /// The playlist came from the internet, so its parts must too.
    public: bool,
    stop: CancellationToken,
    fatal: Mutex<Option<Error>>,
    received: AtomicU64,
    /// Bytes in memory.
    held: AtomicU64,
    reading: AtomicUsize,
    live: AtomicUsize,
    target: AtomicUsize,
    turn: AtomicUsize,
    refused: Mutex<Option<(usize, Duration)>>,
}

/// Counts a connection as busy while alive.
struct Reading<'a>(&'a AtomicUsize);
impl<'a> Reading<'a> {
    fn new(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Relaxed);
        Self(n)
    }
}
impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

fn site(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Some sites put a picture in front of each part to hide what it is, and sound by itself comes
/// with a time stamp. Players skip both.
fn without_wrapping(data: Vec<Bytes>) -> Vec<Bytes> {
    const PICTURES: [&[u8]; 4] = [b"\x89PNG", b"\xff\xd8\xff", b"GIF8", b"BM"];
    let starts = |with: &[u8]| data.first().is_some_and(|d| d.starts_with(with));
    let stamp = starts(b"ID3");
    if !stamp && !PICTURES.iter().any(|p| starts(p)) {
        return data;
    }
    let all = Bytes::from(data.concat());
    let from = if stamp {
        let mut at = 0;
        while let Some(h) = all.get(at..at + 10).filter(|h| h.starts_with(b"ID3")) {
            at += 10 + h[6..].iter().fold(0, |n, b| n << 7 | usize::from(b & 0x7f));
        }
        at
    } else {
        // MPEG-TS repeats its mark every 188 bytes.
        let is_start = |at: &usize| (0..4).all(|i| all.get(at + i * 188) == Some(&0x47));
        (0..all.len().min(1 << 20)).find(is_start).unwrap_or(0)
    };
    vec![if from < all.len() { all.slice(from..) } else { all }]
}

fn decrypt(key: &[u8; 16], iv: &[u8; 16], parts: Vec<Bytes>) -> Result<Vec<Bytes>> {
    let mut data = parts.concat();
    let n = cbc::Decryptor::<Aes128>::new(key.into(), iv.into())
        .decrypt_padded::<Pkcs7>(&mut data)
        .map_err(|_| Error::Protocol("a part could not be decrypted".into()))?
        .len();
    data.truncate(n);
    Ok(vec![data.into()])
}

impl Ctx {
    fn fail(&self, e: Error) {
        self.fatal.lock().unwrap().get_or_insert(e);
        self.stop.cancel();
    }

    fn headers(&self, track: usize, url: &Url) -> HeaderMap {
        let input = &self.inputs[track];
        let mut h = input.headers.clone();
        if url.origin() != input.site.origin() {
            strip_credentials(&mut h);
        }
        h
    }

    async fn addresses(&self, url: &Url) -> Result<Vec<SocketAddr>> {
        let mut known = self.addresses.lock().await;
        if let Some(a) = known.get(&site(url)) {
            return Ok(a.clone());
        }
        let found = resolve(url).await?;
        // A public site must not make this PC send requests inside the home network.
        if self.public && !found.iter().all(|a| edges::is_public(a.ip())) {
            return Err(err("The stream points to an address inside your own network."));
        }
        known.insert(site(url), found.clone());
        Ok(found)
    }

    async fn connect(&self, url: &Url) -> Result<Conn> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(err("The stream contains an unsupported address."));
        }
        let mut addrs = self.addresses(url).await?;
        if self.opts.all_addresses && !addrs.is_empty() {
            let n = self.turn.fetch_add(1, Relaxed) % addrs.len();
            addrs.rotate_left(n);
        }
        let routes = addrs.into_iter().map(|addr| Route { source: 0, addr, via: Via::Direct, protocol: Protocol::H1 });
        Conn::open_any(url, routes.collect()).await
    }

    /// Picks the next part, or a second copy of one that is taking too long.
    fn take(&self) -> Option<(usize, CancellationToken)> {
        let mut q = self.queue.lock().unwrap();
        let now = Instant::now();
        let due = q.again.iter().position(|(at, _)| *at <= now);
        let i = if let Some(i) = due.and_then(|i| q.again.remove(i)) {
            i.1
        } else if !q.stuck.is_empty() {
            return None; // The links of the others have probably expired too.
        } else if q.fresh < q.jobs.len() && self.held.load(Relaxed) < self.opts.memory as u64 {
            q.fresh += 1;
            q.fresh - 1
        } else {
            let usual = if q.finished > 0 { q.took / q.finished } else { return None };
            let late = (usual * 2).max(Duration::from_millis(500));
            let slow = |j: &Job| j.copies == 1 && !j.done && now - j.started > late;
            let fresh = q.fresh;
            if !self.opts.hedge {
                return None;
            }
            q.jobs[..fresh].iter().position(slow)?
        };
        let j = &mut q.jobs[i];
        j.copies += 1;
        if j.copies == 1 {
            j.started = now;
        }
        Some((i, j.cancel.clone()))
    }

    /// Hands every part whose turn has come to the writer.
    fn deliver(&self, i: usize, data: Vec<Bytes>, out: &mpsc::Sender<Chunk>) {
        let mut q = self.queue.lock().unwrap();
        q.jobs[i].copies -= 1;
        self.settle(&mut q, i, data, out);
    }

    fn settle(&self, q: &mut Queue, i: usize, data: Vec<Bytes>, out: &mpsc::Sender<Chunk>) {
        let j = &mut q.jobs[i];
        if j.done {
            return;
        }
        j.done = true;
        j.cancel.cancel();
        let (track, index, took) = (j.track, j.index, j.started.elapsed());
        q.finished += 1;
        q.took += took;
        self.held.fetch_add(data.iter().map(|d| d.len() as u64).sum(), Relaxed);
        q.early[track].insert(index, data);
        while let Some(data) = { let n = q.next[track]; q.early[track].remove(&n) } {
            q.next[track] += 1;
            let _ = out.send(Chunk { track, data });
        }
    }

    fn failed(&self, i: usize, e: Error, out: &mpsc::Sender<Chunk>) {
        let mut q = self.queue.lock().unwrap();
        let finished = q.finished;
        let j = &mut q.jobs[i];
        j.copies -= 1;
        if j.done || matches!(e, Error::Cancelled) {
            return;
        }
        let busy = matches!(e, Error::Status(429 | 503));
        let healthy = self.reading.load(Relaxed);
        if busy && healthy > 0 {
            let mut r = self.refused.lock().unwrap();
            let most = r.map_or(0, |r| r.0).max(healthy);
            *r = Some((most, Duration::from_secs(1)));
        } else {
            j.tries += 1;
        }
        let before = *j.failed_at.get_or_insert(finished);
        if matches!(e, Error::Other(_) | Error::Known(..)) {
            drop(q);
            return self.fail(e);
        }
        let gone = matches!(e, Error::Status(400..=499)) && !e.is_transient();
        // Expired links stay expired, so do not make the user wait for long.
        let tries = if matches!(e, Error::Status(401 | 403 | 410)) { 3 } else { TRIES };
        if !gone && j.tries < tries {
            let wait = Duration::from_millis(250 << j.tries);
            if j.copies == 0 {
                q.again.push_back((Instant::now() + wait, i));
            }
            return;
        }
        if j.copies > 0 {
            return; // The other copy may still make it.
        }
        // If nothing else arrives either, the connection is at fault and not this part.
        if matches!(e, Error::Network(_) | Error::Connect { .. }) && finished < before + 3 {
            drop(q);
            return self.fail(e);
        }
        if self.rules.reload.is_some() && j.renewed < 2 {
            (j.renewed, j.tries) = (j.renewed + 1, 0);
            q.stuck.push(i);
            return;
        }
        let (track, index) = (j.track, j.index);
        if self.may_miss(track, index) {
            self.note_missing(track, index);
            return self.settle(&mut q, i, vec![], out);
        }
        drop(q);
        let of = self.inputs[track].segments.len();
        self.fail(match e {
            // Worth waiting for.
            Error::Status(429 | 500..) | Error::Busy(..) | Error::Network(_) | Error::Connect { .. } => e,
            e => err(format!("Part {} of {of} could not be downloaded: {e}", index + 1)),
        });
    }

    /// Takes over fresh links, if they are for the same parts.
    fn renew(&self, fresh: Parts) {
        let same = fresh.len() == self.inputs.len() && fresh.iter().zip(&self.inputs).all(|(f, i)| f.len() == i.segments.len() && identity(f) == identity(&i.segments));
        if same {
            *self.segments.write().unwrap() = fresh;
        } else {
            log::note("the playlist has changed, so its new links are of no use");
        }
    }

    /// Whether the video is still worth having without this part as well.
    fn may_miss(&self, track: usize, index: usize) -> bool {
        let sound = self.inputs[track].sound;
        let alike = || self.inputs.iter().enumerate().filter(move |(_, i)| i.sound == sound);
        let whole: f64 = alike().flat_map(|(_, i)| &i.segments).map(|s| s.seconds).sum();
        let missing = self.missing.lock().unwrap();
        let (segments, lost) = (&self.inputs[track].segments, alike().flat_map(|(t, _)| &missing[t]).map(|m| m.seconds).sum::<f64>());
        // Parts without a length are what players have to read first.
        let seconds = segments[index].seconds;
        seconds > 0.0 && lost + seconds <= whole * self.rules.may_miss
    }

    fn note_missing(&self, track: usize, index: usize) {
        let input = &self.inputs[track];
        let at = input.begins + input.segments[..index].iter().map(|s| s.seconds).sum::<f64>();
        self.missing.lock().unwrap()[track].push(Missing { index, at, seconds: input.segments[index].seconds });
    }

    async fn key(&self, track: usize, url: &Url) -> Result<[u8; 16]> {
        let cell = self.keys.lock().unwrap().entry(url.clone()).or_default().clone();
        let fetch = async || {
            self.addresses(url).await?;
            let (key, _) = small(url, &self.headers(track, url), 4096).await?;
            <[u8; 16]>::try_from(key).map_err(|_| crate::protected())
        };
        cell.get_or_try_init(fetch).await.copied()
    }

    async fn get(&self, idle: &mut Option<(String, Conn)>, track: usize, s: &Segment) -> Result<Vec<Bytes>> {
        let mut url = s.url.clone();
        // What a broken reply already delivered: data, bytes, whole length and version.
        let mut kept: Option<(Vec<Bytes>, u64, u64, Tag)> = None;
        let mut hops = 0;
        while hops < 8 {
            let headers = self.headers(track, &url);
            let from = s.range.map_or(0, |r| r.0);
            let wanted = match &kept {
                Some((_, got, whole, _)) => Some((from + got, from + whole)),
                None => s.range,
            };
            let range = wanted.map(|(a, b)| (a, Some(b)));
            let mut reply = None;
            let mut conn = None;
            if let Some((origin, mut c)) = idle.take()
                && origin == site(&url)
                && c.reusable().await
            {
                // Servers may close idle connections at any time; then a new one is opened.
                reply = c.get(&url, &headers, range).await.ok();
                conn = Some(c);
            }
            let (conn, mut reply) = match (conn, reply) {
                (Some(c), Some(r)) => (c, r),
                _ => {
                    let mut c = self.connect(&url).await?;
                    let r = c.get(&url, &headers, range).await?;
                    (c, r)
                }
            };
            // Bytes of the reply that come before the wanted ones, and how many it has for us.
            let (mut skip, due) = match reply.status.as_u16() {
                301 | 302 | 303 | 307 | 308 => {
                    let to = text(&reply.headers, header::LOCATION).unwrap_or_default();
                    url = url.join(&to).map_err(|e| Error::Url(e.to_string()))?;
                    hops += 1;
                    continue;
                }
                // Without range support it starts again, or sends the whole file each time.
                200 | 203 => {
                    kept = None;
                    s.range.map_or((0, None), |(a, b)| (a, Some(b - a)))
                }
                206 if wanted.is_some() && kept.as_ref().is_none_or(|k| k.3.compatible(&Tag::of(&reply.headers))) => {
                    let ((from, to), sent) = (wanted.expect("just checked"), content_range(&reply.headers));
                    match sent {
                        Some((a, b, _)) if a <= from && b > from => (from - a, Some(b.min(to) - from)),
                        _ => return Err(Error::Protocol("the server sent a different part".into())),
                    }
                }
                206 => return Err(Error::Protocol("the server sent a different part".into())),
                n => return Err(Error::Status(n)),
            };
            let _reading = Reading::new(&self.reading);
            let length = due.or_else(|| text(&reply.headers, header::CONTENT_LENGTH).and_then(|l| l.parse::<u64>().ok()));
            let tag = Tag::of(&reply.headers);
            let (mut data, before, whole) = kept.take().map_or((vec![], 0, None), |k| (k.0, k.1, Some(k.2)));
            let whole = whole.or(s.range.map(|(a, b)| b - a));
            let mut got = 0;
            let mut cut = false;
            let problem = loop {
                if due == Some(got) {
                    cut = true; // Whatever else the server sends is of no use.
                    break None;
                }
                let mut part = match tokio::time::timeout(STALL, reply.body.next()).await {
                    Err(_) => break Some("the server stopped sending".to_string()),
                    Ok(None) => break length.is_some_and(|l| l != got).then(|| "the connection was cut off".into()),
                    Ok(Some(Err(e))) => break Some(e),
                    Ok(Some(Ok(part))) => part,
                };
                self.received.fetch_add(part.len() as u64, Relaxed);
                self.opts.limiter.take(part.len()).await;
                let before = skip.min(part.len() as u64);
                skip -= before;
                part = part.slice(before as usize..);
                if let Some(due) = due {
                    part.truncate((due - got).min(part.len() as u64) as usize);
                }
                got += part.len() as u64;
                if !part.is_empty() {
                    data.push(part);
                }
            };
            if let Some(problem) = problem {
                // Going on from here only pays, and only ends, if the reply got somewhere.
                let Some(length) = length.filter(|_| got >= WORTHWHILE) else { return Err(Error::Network(problem)) };
                kept = Some((data, before + got, whole.unwrap_or(before + length), tag));
                continue;
            }
            if whole.is_some_and(|w| before + got < w) {
                // Some servers send less than asked for. Every round brings at least one byte.
                kept = Some((data, before + got, whole.unwrap_or_default(), tag));
                continue;
            }
            // Only a reply that was read to its end leaves the connection free.
            if !cut || matches!(tokio::time::timeout(Duration::from_millis(50), reply.body.next()).await, Ok(None)) {
                *idle = Some((site(&url), conn));
            }
            if let Some(k) = &s.key {
                data = decrypt(&self.key(track, &k.url).await?, &k.iv, data)?;
            }
            return Ok(without_wrapping(data));
        }
        Err(Error::Redirects)
    }
}

struct Chunk {
    track: usize,
    data: Vec<Bytes>,
}

/// What the writer has put into the files.
struct Written {
    /// Parts and bytes, by track.
    tracks: Vec<(AtomicUsize, AtomicU64)>,
    error: Mutex<Option<std::io::Error>>,
    failed: AtomicBool,
}

fn write(rx: mpsc::Receiver<Chunk>, mut files: Vec<File>, ctx: &Ctx, w: &Written, mut record: Record) -> std::io::Result<()> {
    let folder = ctx.inputs[0].file.parent().unwrap_or(Path::new("."));
    let mut last = Instant::now();
    let mut keep = |files: &[File]| {
        for (i, f) in files.iter().enumerate() {
            // Flushed first, so the record never claims bytes that a crash could lose.
            f.sync_data()?;
            let r = record.get_mut(&name(&ctx.inputs[i].file)).expect("every track has a record");
            (r.parts, r.bytes) = (w.tracks[i].0.load(Relaxed), w.tracks[i].1.load(Relaxed));
            r.missing = ctx.missing.lock().unwrap()[i].clone();
        }
        save(folder, &record)
    };
    keep(&files)?;
    for Chunk { track, data } in rx {
        for d in &data {
            files[track].write_all(d)?;
            w.tracks[track].1.fetch_add(d.len() as u64, Relaxed);
            ctx.held.fetch_sub(d.len() as u64, Relaxed);
        }
        w.tracks[track].0.fetch_add(1, Relaxed);
        if last.elapsed() > SAVE_EVERY {
            keep(&files)?;
            last = Instant::now();
        }
    }
    keep(&files)
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Opens a track's file at the point where an earlier run stopped.
fn reopen(input: &Input, record: &mut Record) -> std::io::Result<(File, Saved)> {
    let mut f = OpenOptions::new().create(true).truncate(false).write(true).open(&input.file)?;
    let identity = identity(&input.segments);
    let saved = record.remove(&name(&input.file)).unwrap_or_default();
    let usable = saved.identity == identity && saved.parts <= input.segments.len() && f.metadata()?.len() >= saved.bytes;
    let mut now = if usable { saved } else { Saved::default() };
    now.identity = identity;
    // Parts after the last written one get another chance.
    let parts = now.parts;
    now.missing.retain(|m| m.index < parts);
    f.set_len(now.bytes)?;
    std::io::Seek::seek(&mut f, std::io::SeekFrom::End(0))?;
    record.insert(name(&input.file), now.clone());
    Ok((f, now))
}

#[derive(Default)]
pub struct Fetched {
    pub received: u64,
    pub peak: usize,
    pub resumed_from: u64,
    pub missing: Vec<Missing>,
}

/// Downloads every track. All files must be in one folder. Cancelling keeps what was
/// written, so calling again continues.
pub async fn fetch(inputs: Vec<Input>, opts: Options, rules: Rules, cancel: &CancellationToken, report: impl Fn(Progress)) -> Result<Fetched> {
    let folder = inputs[0].file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut record: Record = fs::read(record_path(&folder)).ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default();
    let (mut files, mut next, mut tracks, mut missing) = (vec![], vec![], vec![], vec![]);
    for i in &inputs {
        let (f, saved) = reopen(i, &mut record)?;
        files.push(f);
        next.push(saved.parts);
        tracks.push((AtomicUsize::new(saved.parts), AtomicU64::new(saved.bytes)));
        missing.push(saved.missing);
    }
    let resumed_from = tracks.iter().map(|t| t.1.load(Relaxed)).sum();

    let mut jobs: Vec<Job> = Vec::new();
    for (track, input) in inputs.iter().enumerate() {
        jobs.extend((next[track]..input.segments.len()).map(|index| Job {
            track,
            index,
            tries: 0,
            copies: 0,
            started: Instant::now(),
            done: false,
            renewed: 0,
            failed_at: None,
            cancel: CancellationToken::new(),
        }));
    }
    // Sound and picture advance together, so neither piles up in memory.
    let whole: Vec<f64> = inputs.iter().map(|i| i.segments.iter().map(|s| s.seconds).sum()).collect();
    let place = |j: &Job| inputs[j.track].begins + whole[j.track] * j.index as f64 / inputs[j.track].segments.len() as f64;
    jobs.sort_by(|a, b| place(a).total_cmp(&place(b)));
    let left = jobs.len();

    let first = resolve(&inputs[0].site).await?;
    let mut ctl = Controller::new(Instant::now(), opts.start_connections, opts.max_connections, !opts.adaptive);
    let ctx = Arc::new(Ctx {
        queue: Mutex::new(Queue { jobs, early: inputs.iter().map(|_| BTreeMap::new()).collect(), next, ..Default::default() }),
        segments: RwLock::new(inputs.iter().map(|i| i.segments.clone()).collect()),
        inputs,
        rules,
        missing: Mutex::new(missing),
        addresses: Default::default(),
        keys: Default::default(),
        public: first.iter().all(|a| edges::is_public(a.ip())),
        stop: CancellationToken::new(),
        fatal: Mutex::new(None),
        received: AtomicU64::new(0),
        held: AtomicU64::new(0),
        reading: AtomicUsize::new(0),
        live: AtomicUsize::new(0),
        target: AtomicUsize::new(ctl.target()),
        turn: AtomicUsize::new(0),
        refused: Mutex::new(None),
        opts,
    });
    let written = Arc::new(Written { tracks, error: Mutex::new(None), failed: AtomicBool::new(false) });
    let (tx, rx) = mpsc::channel();
    let writer = {
        let (ctx, w) = (ctx.clone(), written.clone());
        tokio::task::spawn_blocking(move || {
            if let Err(e) = write(rx, files, &ctx, &w, record) {
                *w.error.lock().unwrap() = Some(e);
                w.failed.store(true, Relaxed);
            }
        })
    };

    let mut workers = JoinSet::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut peak = 0;
    let (mut turn, mut reading_again) = (0, None::<tokio::task::JoinHandle<Result<Parts>>>);
    let result = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break Err(Error::Cancelled),
            _ = ctx.stop.cancelled() => break Err(ctx.fatal.lock().unwrap().take().unwrap_or(Error::Cancelled)),
            _ = ticker.tick() => {}
        }
        if written.failed.load(Relaxed) {
            break Ok(()); // Reported below.
        }
        if let Some(r) = reading_again.take_if(|r| r.is_finished()) {
            match r.await {
                Ok(Ok(fresh)) => ctx.renew(fresh),
                Ok(Err(e)) => log::note(format!("the playlist could not be read again: {e}")),
                Err(e) => log::note(format!("reading the playlist again crashed: {e}")),
            }
            let mut q = ctx.queue.lock().unwrap();
            let stuck = std::mem::take(&mut q.stuck);
            q.again.extend(stuck.into_iter().map(|i| (Instant::now(), i)));
        } else if reading_again.is_none()
            && let Some(reload) = ctx.rules.reload.as_ref().filter(|_| !ctx.queue.lock().unwrap().stuck.is_empty())
        {
            turn += 1;
            reading_again = Some(tokio::spawn(reload(turn)));
        }
        let (now, reading, received) = (Instant::now(), ctx.reading.load(Relaxed), ctx.received.load(Relaxed));
        if let Some((healthy, wait)) = ctx.refused.lock().unwrap().take() {
            ctl.limit_hit(now, healthy, wait);
        }
        ctl.tick(now, received, reading);
        ctx.target.store(ctl.target(), Relaxed);
        peak = peak.max(reading);
        let (mut done, mut total) = (0, 0.0);
        for (i, t) in written.tracks.iter().enumerate() {
            let (parts, bytes) = (t.0.load(Relaxed), t.1.load(Relaxed));
            let segments = &ctx.inputs[i].segments;
            let seconds: f64 = segments[..parts].iter().map(|s| s.seconds).sum();
            done += bytes;
            // The size is only an estimate, from the share of the running time so far.
            total += if parts == segments.len() { bytes as f64 } else if seconds > 0.0 { bytes as f64 / seconds * whole[i] } else { f64::NAN };
        }
        let total = total.is_finite().then_some((total as u64).max(done));
        report(Progress { total, done, received, connections: reading, target: ctl.target(), ..Default::default() });
        if ctx.queue.lock().unwrap().finished as usize == left {
            break Ok(());
        }
        while ctx.live.load(Relaxed) < ctl.target().min(left) {
            ctx.live.fetch_add(1, Relaxed);
            workers.spawn(worker(ctx.clone(), tx.clone()));
        }
        while workers.try_join_next().is_some() {}
    };
    ctx.stop.cancel();
    if let Some(r) = reading_again {
        r.abort();
    }
    workers.shutdown().await;
    drop(tx); // The writer finishes what it was given, then stops.
    let _ = writer.await;
    if let Some(e) = written.error.lock().unwrap().take() {
        return Err(Error::Disk(e));
    }
    result?;
    let missing = std::mem::take(&mut *ctx.missing.lock().unwrap()).concat();
    Ok(Fetched { received: ctx.received.load(Relaxed), peak, resumed_from, missing })
}

async fn worker(ctx: Arc<Ctx>, out: mpsc::Sender<Chunk>) {
    let mut idle = None;
    loop {
        let target = ctx.target.load(Relaxed);
        if ctx.live.try_update(Relaxed, Relaxed, |n| (n > target).then(|| n - 1)).is_ok() {
            return;
        }
        let Some((i, cancel)) = ctx.take() else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        let (track, index) = {
            let q = ctx.queue.lock().unwrap();
            (q.jobs[i].track, q.jobs[i].index)
        };
        let segment = ctx.segments.read().unwrap()[track][index].clone();
        if segment.gap {
            // The broadcaster says that it has nothing for this time.
            ctx.note_missing(track, index);
            ctx.deliver(i, vec![], &out);
            continue;
        }
        let result = tokio::select! {
            r = ctx.get(&mut idle, track, &segment) => r,
            _ = cancel.cancelled() => Err(Error::Cancelled),
        };
        match result {
            Ok(data) => ctx.deliver(i, data, &out),
            Err(e) => ctx.failed(i, e, &out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use wormhole_testserver::{Server, fill, start};

    const SIZE: u64 = 300_000;

    fn input(s: &Server, dir: &TempDir, track: u64, count: u64, query: &str) -> Input {
        let url = |i| Url::parse(&format!("http://{}/p{i}.ts?size={SIZE}&data={}&{query}", s.addr, track * 1000 + i)).unwrap();
        let segments = (0..count).map(|i| Segment::new(url(i), 2.0));
        Input { file: dir.path().join(format!("t{track}")), segments: segments.collect(), headers: HeaderMap::new(), site: url(0), sound: false, begins: 0.0 }
    }

    fn check(dir: &TempDir, track: u64, count: u64) {
        let got = fs::read(dir.path().join(format!("t{track}"))).unwrap();
        assert_eq!(got.len() as u64, count * SIZE);
        let mut want = vec![0; SIZE as usize];
        for i in 0..count {
            fill(&mut want, 0, track * 1000 + i);
            assert!(got[(i * SIZE) as usize..][..SIZE as usize] == want, "part {i} of track {track} is wrong");
        }
    }

    async fn run(inputs: Vec<Input>, opts: Options, cancel: &CancellationToken) -> Result<Fetched> {
        tokio::time::timeout(Duration::from_secs(60), fetch(inputs, opts, Rules::default(), cancel, |_| {})).await.expect("hung")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn order_survives_bad_servers_and_little_memory() {
        let trouble = ["reset=200001", "maxconn=3", "latency=30", "slow=3&cap=2000000", "chunked"];
        let tests = trouble.map(|query| async move {
            let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
            let opts = Options { memory: 1 << 20, ..Default::default() };
            run(vec![input(&s, &dir, 0, 40, query), input(&s, &dir, 1, 15, query)], opts, &CancellationToken::new()).await.expect(query);
            check(&dir, 0, 40);
            check(&dir, 1, 15);
        });
        let [a, b, c, d, e] = tests;
        tokio::join!(a, b, c, d, e);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn continues_where_it_stopped() {
        let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(900)).await;
            stop.cancel();
        });
        let slow = || vec![input(&s, &dir, 0, 100, "total=15000000")];
        assert!(matches!(run(slow(), Options::default(), &cancel).await, Err(Error::Cancelled)));
        let r = run(slow(), Options::default(), &CancellationToken::new()).await.unwrap();
        assert!(r.resumed_from >= SIZE, "nothing was kept");
        check(&dir, 0, 100);
        // Another playlist must not be glued onto the old data.
        let r = run(vec![input(&s, &dir, 0, 20, "")], Options::default(), &CancellationToken::new()).await.unwrap();
        assert_eq!(r.resumed_from, 0);
        check(&dir, 0, 20);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_part_is_an_error() {
        let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
        let e = run(vec![input(&s, &dir, 0, 5, "expire=0")], Options::default(), &CancellationToken::new()).await;
        assert!(matches!(e, Err(Error::Other(_))));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cookies_stay_on_their_own_site() {
        let (s, other, dir) = (start("127.0.0.1:0").await.unwrap(), start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
        let mut i = input(&s, &dir, 0, 2, "");
        i.headers.insert(header::COOKIE, "secret=1".parse().unwrap());
        i.segments[1] = input(&other, &dir, 0, 2, "").segments[1].clone();
        run(vec![i], Options::default(), &CancellationToken::new()).await.unwrap();
        assert!(s.stats.heads.lock().unwrap()[0].contains("secret"));
        assert!(!other.stats.heads.lock().unwrap()[0].contains("secret"));
    }

    fn rules(reload: impl Fn(usize) -> Parts + Send + Sync + 'static) -> Rules {
        Rules { reload: Some(Arc::new(move |n| { let p = reload(n); Box::pin(async { Ok(p) }) })), may_miss: 0.01 }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn expired_links_are_replaced_on_the_way() {
        let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
        let mut old = input(&s, &dir, 0, 30, "");
        let fresh = old.segments.clone();
        for s in &mut old.segments[10..] {
            s.url = Url::parse(&format!("{}&expire=0", s.url)).unwrap();
        }
        let wrong = old.segments[1..].to_vec();
        // The first time the site describes something else.
        let again = rules(move |n| vec![if n == 1 { wrong.clone() } else { fresh.clone() }]);
        let f = fetch(vec![old], Options::default(), again, &CancellationToken::new(), |_| {}).await.unwrap();
        check(&dir, 0, 30);
        assert!(f.missing.is_empty());
        // The rest waited for the new links instead of trying the old ones.
        assert!(s.stats.refused.load(Relaxed) < 200, "{}", s.stats.refused.load(Relaxed));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hundredth_may_be_missing_but_no_more() {
        for (lost, fine) in [(1, true), (2, false)] {
            let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
            let mut i = input(&s, &dir, 0, 150, "");
            i.begins = 100.0;
            for p in &mut i.segments[7..7 + lost] {
                p.url = Url::parse(&format!("{}&uses=0", p.url)).unwrap();
            }
            let same = i.segments.clone();
            let r = fetch(vec![i], Options::default(), rules(move |_| vec![same.clone()]), &CancellationToken::new(), |_| {}).await;
            assert_eq!(r.is_ok(), fine);
            if let Ok(f) = r {
                assert_eq!(f.missing, [Missing { index: 7, at: 114.0, seconds: 2.0 }]);
                assert_eq!(fs::metadata(dir.path().join("t0")).unwrap().len(), 149 * SIZE);
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ranges_survive_servers_that_ignore_or_shorten_them() {
        for query in ["norange", "short=70000", "reset=90001", ""] {
            let (s, dir) = (start("127.0.0.1:0").await.unwrap(), TempDir::new().unwrap());
            let mut i = input(&s, &dir, 0, 1, query);
            i.segments = (0..6).map(|n| Segment { range: Some((n * 50_000, (n + 1) * 50_000)), ..i.segments[0].clone() }).collect();
            run(vec![i], Options::default(), &CancellationToken::new()).await.expect(query);
            check(&dir, 0, 1);
        }
    }

    #[test]
    fn disguises_and_time_stamps_are_taken_off() {
        let ts: Vec<u8> = (0..188 * 5).map(|i| if i % 188 == 0 { 0x47 } else { 1 }).collect();
        let of = |front: &[u8], rest: &[u8]| without_wrapping(vec![Bytes::from([front, rest].concat())]).concat();
        assert_eq!(of(b"\x89PNG\r\n\x1a\nGpicture", &ts), ts);
        assert_eq!(of(b"", &ts), ts);
        assert_eq!(of(b"\x89PNG but really", b" a picture"), b"\x89PNG but really a picture");
        assert_eq!(of(b"ID3\x04\0\0\0\0\0\x03abc", b"\xff\xf1sound"), b"\xff\xf1sound");
    }
}

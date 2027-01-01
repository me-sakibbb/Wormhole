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
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::{Conn, resolve, strip_credentials};
use wormhole_engine::controller::Controller;
use wormhole_engine::probe::{Tag, content_range, probe, text};
use wormhole_engine::route::{Protocol, Route, Via};
use wormhole_engine::{Error, Options, Progress, Result, edges};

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
}

/// How far a track had been written when it was last known to be safely on disk.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
struct Saved {
    /// Tells whether the playlist still describes the same parts.
    identity: String,
    parts: usize,
    bytes: u64,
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
    /// Stops the slower copy.
    cancel: CancellationToken,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    fresh: usize,
    again: VecDeque<(Instant, usize)>,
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
        let j = &mut q.jobs[i];
        j.copies -= 1;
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

    fn failed(&self, i: usize, e: Error) {
        let mut q = self.queue.lock().unwrap();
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
        let gone = matches!(e, Error::Status(400..=499)) && !e.is_transient() || matches!(e, Error::Other(_) | Error::Known(..));
        // Expired links stay expired, so do not make the user wait for long.
        let tries = if matches!(e, Error::Status(401 | 403 | 410)) { 3 } else { TRIES };
        if gone || j.tries >= tries {
            let (part, of) = (j.index + 1, self.inputs[j.track].segments.len());
            drop(q);
            return self.fail(match e {
                Error::Other(_) | Error::Known(..) => e,
                e => err(format!("Part {part} of {of} could not be downloaded: {e}")),
            });
        }
        let wait = Duration::from_millis(250 << j.tries);
        if j.copies == 0 {
            q.again.push_back((Instant::now() + wait, i));
        }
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
            match reply.status.as_u16() {
                301 | 302 | 303 | 307 | 308 => {
                    let to = text(&reply.headers, header::LOCATION).unwrap_or_default();
                    url = url.join(&to).map_err(|e| Error::Url(e.to_string()))?;
                    hops += 1;
                    continue;
                }
                200 if s.range.is_none() => kept = None, // Without range support it starts again.
                206 if wanted.is_some()
                    && content_range(&reply.headers).map(|r| (r.0, r.1)) == wanted
                    && kept.as_ref().is_none_or(|k| k.3.compatible(&Tag::of(&reply.headers))) => {}
                200 | 206 => return Err(Error::Protocol("the server sent a different part".into())),
                n => return Err(Error::Status(n)),
            }
            let _reading = Reading::new(&self.reading);
            let length = text(&reply.headers, header::CONTENT_LENGTH).and_then(|l| l.parse::<u64>().ok());
            let tag = Tag::of(&reply.headers);
            let (mut data, before) = kept.take().map_or((vec![], 0), |k| (k.0, k.1));
            let mut got = 0;
            let problem = loop {
                let part = match tokio::time::timeout(STALL, reply.body.next()).await {
                    Err(_) => break Some("the server stopped sending".to_string()),
                    Ok(None) => break length.is_some_and(|l| l != got).then(|| "the connection was cut off".into()),
                    Ok(Some(Err(e))) => break Some(e),
                    Ok(Some(Ok(part))) => part,
                };
                got += part.len() as u64;
                self.received.fetch_add(part.len() as u64, Relaxed);
                self.opts.limiter.take(part.len()).await;
                data.push(part);
            };
            if let Some(problem) = problem {
                // Going on from here only pays, and only ends, if the reply got somewhere.
                let Some(length) = length.filter(|_| got >= WORTHWHILE) else { return Err(Error::Network(problem)) };
                kept = Some((data, before + got, before + length, tag));
                continue;
            }
            *idle = Some((site(&url), conn));
            if let Some(k) = &s.key {
                return decrypt(&self.key(track, &k.url).await?, &k.iv, data);
            }
            return Ok(data);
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
fn reopen(input: &Input, record: &mut Record) -> std::io::Result<(File, usize, u64)> {
    let mut f = OpenOptions::new().create(true).truncate(false).write(true).open(&input.file)?;
    let identity = identity(&input.segments);
    let saved = record.remove(&name(&input.file)).unwrap_or_default();
    let usable = saved.identity == identity && saved.parts <= input.segments.len() && f.metadata()?.len() >= saved.bytes;
    let (parts, bytes) = if usable { (saved.parts, saved.bytes) } else { (0, 0) };
    f.set_len(bytes)?;
    std::io::Seek::seek(&mut f, std::io::SeekFrom::End(0))?;
    record.insert(name(&input.file), Saved { identity, parts, bytes });
    Ok((f, parts, bytes))
}

pub struct Fetched {
    pub received: u64,
    pub peak: usize,
    pub resumed_from: u64,
}

/// Downloads every track. All files must be in one folder. Cancelling keeps what was
/// written, so calling again continues.
pub async fn fetch(inputs: Vec<Input>, opts: Options, cancel: &CancellationToken, report: impl Fn(Progress)) -> Result<Fetched> {
    let folder = inputs[0].file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut record: Record = fs::read(record_path(&folder)).ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default();
    let (mut files, mut next, mut tracks) = (vec![], vec![], vec![]);
    for i in &inputs {
        let (f, parts, bytes) = reopen(i, &mut record)?;
        files.push(f);
        next.push(parts);
        tracks.push((AtomicUsize::new(parts), AtomicU64::new(bytes)));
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
            cancel: CancellationToken::new(),
        }));
    }
    // Sound and picture advance together, so neither piles up in memory.
    let place = |j: &Job| j.index as f64 / inputs[j.track].segments.len() as f64;
    jobs.sort_by(|a, b| place(a).total_cmp(&place(b)));
    let whole: Vec<f64> = inputs.iter().map(|i| i.segments.iter().map(|s| s.seconds).sum()).collect();
    let left = jobs.len();

    let first = resolve(&inputs[0].site).await?;
    let mut ctl = Controller::new(Instant::now(), opts.start_connections, opts.max_connections, !opts.adaptive);
    let ctx = Arc::new(Ctx {
        queue: Mutex::new(Queue { jobs, early: inputs.iter().map(|_| BTreeMap::new()).collect(), next, ..Default::default() }),
        inputs,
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
    workers.shutdown().await;
    drop(tx); // The writer finishes what it was given, then stops.
    let _ = writer.await;
    if let Some(e) = written.error.lock().unwrap().take() {
        return Err(Error::Disk(e));
    }
    result?;
    Ok(Fetched { received: ctx.received.load(Relaxed), peak, resumed_from })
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
        let result = tokio::select! {
            r = ctx.get(&mut idle, track, &ctx.inputs[track].segments[index]) => r,
            _ = cancel.cancelled() => Err(Error::Cancelled),
        };
        match result {
            Ok(data) => ctx.deliver(i, data, &out),
            Err(e) => ctx.failed(i, e),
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
        let segments = (0..count).map(|i| Segment { url: url(i), range: None, key: None, seconds: 2.0 });
        Input { file: dir.path().join(format!("t{track}")), segments: segments.collect(), headers: HeaderMap::new(), site: url(0) }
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
        tokio::time::timeout(Duration::from_secs(60), fetch(inputs, opts, cancel, |_| {})).await.expect("hung")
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
}

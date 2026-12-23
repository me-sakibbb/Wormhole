//! Runs one download from start to finish.
use crate::connection::{Addresses, Conn, header_map};
use crate::controller::Controller;
use crate::error::{Error, Result};
use crate::hasher::{Follower, hash_file};
use crate::journal::{Journal, META, PART, with_suffix};
use crate::limiter::Limiter;
use crate::platform::{self, KeepAwake};
use crate::probe::{Probe, Tag, content_range, probe};
use crate::rangeset::RangeSet;
use crate::sched::{MIN_CHUNK, Sched, Seg, Tuning};
use crate::writer::{self, BUF, Writer};
use crate::{Options, Request, filename, hosts};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

/// Stands in for the length of a file whose size the server does not reveal.
const UNKNOWN: u64 = 1 << 62;
const TICK: Duration = Duration::from_millis(100);
const SAVE_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub name: String,
    pub total: Option<u64>,
    pub mime: Option<String>,
    /// Bytes handed to the disk.
    pub done: u64,
    /// Bytes received, including any duplicated work.
    pub received: u64,
    pub connections: usize,
    pub target: usize,
    /// What each connection is working on.
    pub pieces: Vec<Piece>,
}

#[derive(Debug, Clone, Copy)]
pub struct Piece {
    pub start: u64,
    pub pos: u64,
    pub end: u64,
    pub speed: u64,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub received: u64,
    pub elapsed: Duration,
    pub resumed_from: u64,
    pub peak_connections: usize,
    pub etag: Option<String>,
    /// The file was copied from an earlier download.
    pub copied: bool,
}

/// State kept across retries of one download.
struct Job {
    req: Request,
    opts: Options,
    url: Url,
    headers: HeaderMap,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
    /// Final path, once known.
    target: Option<PathBuf>,
    resumed_from: Option<u64>,
    received: u64,
    peak: usize,
    etag: Option<String>,
    digest: Option<String>,
    copied: bool,
}

/// Downloads a file. Cancelling keeps the partial file, so calling again resumes it.
pub async fn download(
    req: Request,
    opts: Options,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
) -> Result<Outcome> {
    let url = Url::parse(&req.url).map_err(|e| Error::Url(e.to_string()))?;
    fs::create_dir_all(&req.dir)?;
    let _awake = KeepAwake::new();
    let started = Instant::now();
    let target = match &req.name {
        Some(n) => {
            let path = req.dir.join(filename::sanitise(n));
            Journal::load(&path).is_some_and(|j| j.url == req.url).then_some(path)
        }
        None => Journal::find(&req.dir, &req.url),
    };
    let headers = header_map(&req.headers);
    let mut job =
        Job { req, opts, url, headers, cancel, progress, target, resumed_from: None, received: 0, peak: 0, etag: None, digest: None, copied: false };
    let mut failures = 0u32;
    loop {
        let before = job.received;
        match job.attempt().await {
            Ok((path, bytes)) => {
                return Ok(Outcome {
                    path,
                    bytes,
                    received: job.received,
                    elapsed: started.elapsed(),
                    resumed_from: job.resumed_from.unwrap_or(0),
                    peak_connections: job.peak,
                    etag: job.etag,
                    copied: job.copied,
                });
            }
            Err(e) => {
                // Real progress earns a fresh set of retries.
                failures = if job.received > before + BUF as u64 { 1 } else { failures + 1 };
                if !e.is_transient() || failures > 5 || (job.opts.fail_fast && job.received == 0) {
                    return Err(e);
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(250 << failures)) => {}
                    _ = job.cancel.cancelled() => return Err(Error::Cancelled),
                }
            }
        }
    }
}

impl Job {
    async fn probe(&self, offset: u64) -> Result<Probe> {
        tokio::select! {
            p = probe(&self.url, &self.headers, offset) => p,
            _ = self.cancel.cancelled() => Err(Error::Cancelled),
        }
    }

    async fn attempt(&mut self) -> Result<(PathBuf, u64)> {
        let mut saved = self.target.as_deref().and_then(Journal::load);
        let gap = saved.as_ref().and_then(|j| j.done_set().missing(0, j.len).first().copied());
        // If everything arrived but the last step was interrupted, re-check one byte.
        let offset = gap.map_or(saved.as_ref().map_or(0, |j| j.len.saturating_sub(1)), |g| g.0);
        let mut p = self.probe(offset).await?;
        let same = |j: &Journal| {
            let tag = Tag { etag: j.etag.clone(), last_modified: j.last_modified.clone() };
            p.ranges && p.len == Some(j.len) && tag.compatible(&p.tag)
        };
        if saved.as_ref().is_some_and(|j| !same(j)) {
            // The file changed or can no longer be resumed: start again.
            saved = None;
        }
        let done = saved.as_ref().map(Journal::done_set).unwrap_or_default();
        if saved.is_none() && p.offset != 0 {
            p = self.probe(0).await?;
        }
        if p.offset != 0 && saved.is_none() {
            return Err(Error::Protocol("wrong range returned".into()));
        }
        self.resumed_from.get_or_insert(done.total());

        if saved.is_none()
            && let Some(old) = self.target.take()
        {
            Journal::remove(&old);
            let _ = fs::remove_file(with_suffix(&old, PART));
        }
        let target = match &self.target {
            Some(t) => t.clone(),
            None => {
                let name = self.req.name.as_deref().map_or(p.name.clone(), filename::sanitise);
                filename::unique(&self.req.dir, &name)
            }
        };
        self.target = Some(target.clone());
        self.etag = p.tag.etag.clone();

        if let (Some(old), Some(len), Some(etag)) = (&self.req.existing, p.len, &p.tag.etag)
            && !etag.starts_with("W/")
            && (old.len, &old.etag) == (len, etag)
            && fs::metadata(&old.path).is_ok_and(|m| m.is_file() && m.len() == len)
        {
            let (from, part) = (old.path.clone(), with_suffix(&target, PART));
            let (expected, folder, url) = (self.req.sha256.clone(), self.req.dir.clone(), p.url.clone());
            let copy = move || -> Result<PathBuf> {
                fs::copy(from, &part)?;
                finish(&part, &target, &folder, len, expected, None, &url)
            };
            let path = tokio::task::spawn_blocking(copy).await.map_err(|e| Error::Network(e.to_string()))??;
            self.copied = true;
            return Ok((path, len));
        }

        if let (Some(len), Some(free)) = (p.len, writer::free_space(&self.req.dir)) {
            let need = len - done.total();
            if need > free {
                return Err(Error::NoSpace { need, free });
            }
        }
        let part = with_suffix(&target, PART);
        writer::prepare(&part, p.len)?;
        let url = p.url.clone();
        let result = self.transfer(p, done, &target).await;
        let bytes = match result {
            Ok(b) => b,
            Err(e) => {
                if !with_suffix(&target, META).exists() {
                    // Nothing resumable was recorded.
                    let _ = fs::remove_file(&part);
                    self.target = None;
                }
                return Err(e);
            }
        };
        let (expected, digest) = (self.req.sha256.clone(), self.digest.take());
        let folder = self.req.dir.clone();
        let path = tokio::task::spawn_blocking(move || finish(&part, &target, &folder, bytes, expected, digest, &url))
            .await
            .map_err(|e| Error::Network(e.to_string()))??;
        Ok((path, bytes))
    }

    /// Moves all the bytes. On success every byte is in the part file.
    async fn transfer(&mut self, p: Probe, done: RangeSet, target: &Path) -> Result<u64> {
        let o = &self.opts;
        let len = p.len.unwrap_or(UNKNOWN);
        let host = p.url.host_str().unwrap_or_default().to_string();
        let resumable = p.ranges;
        let mime = p.mime.clone();
        let tuning = Tuning { steal: o.steal, hedge: o.hedge, recycle: o.recycle, max_chunk: o.max_chunk };
        let sched = Arc::new(Sched::new(len, done, tuning));
        let memory = o.memory.max(2 * o.max_connections * BUF);
        let part = with_suffix(target, PART);
        let writer = Writer::new(&part, sched.clone(), o.writer_threads, memory, o.unbuffered)?;

        let known = o.remember_hosts.then(|| hosts::recall(&host)).flatten();
        let start = if o.adaptive { known.unwrap_or(o.start_connections) } else { o.start_connections };
        let mut ctl = Controller::new(Instant::now(), start, o.max_connections, !o.adaptive);
        if !resumable {
            ctl.force_single();
        }

        let mut journal = Journal {
            version: 1,
            url: self.req.url.clone(),
            name: target.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            len,
            etag: p.tag.etag.clone(),
            last_modified: p.tag.last_modified.clone(),
            done: sched.done().to_vec(),
        };
        if resumable {
            journal.save(target)?;
        }

        let ctx = Arc::new(Ctx {
            addrs: Addresses::new(p.conn.addr, &p.addrs, o.all_addresses),
            url: p.url,
            headers: p.headers,
            tag: p.tag,
            len,
            sched: sched.clone(),
            writer,
            stop: CancellationToken::new(),
            fatal: Mutex::new(None),
            limiter: o.limiter.clone(),
            target: AtomicUsize::new(ctl.target()),
            live: AtomicUsize::new(0),
            reading: AtomicUsize::new(0),
            received: AtomicU64::new(0),
            failures: AtomicUsize::new(0),
            refused: Mutex::new(None),
            no_ranges: AtomicBool::new(false),
            first_alive: AtomicBool::new(true),
        });

        let follower = match &self.req.sha256 {
            Some(_) if len != UNKNOWN => Some(Follower::start(&part, sched.clone(), len)?),
            _ => None,
        };
        let mut workers = JoinSet::new();
        // Whole-file replies must be read in order; otherwise leave room for the others.
        let share = if resumable { (len / 4).max(MIN_CHUNK) } else { len };
        if let Some(seg) = sched.first(share) {
            ctx.live.fetch_add(1, Relaxed);
            workers.spawn(worker(ctx.clone(), Some((p.conn, p.reply.into_body(), seg))));
        }

        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_tick = Instant::now();
        let mut last_save = Instant::now();
        let mut saving: Option<tokio::task::JoinHandle<std::io::Result<()>>> = None;
        let result = loop {
            tokio::select! {
                biased;
                _ = sched.finished.cancelled() => break Ok(()),
                _ = self.cancel.cancelled() => break Err(Error::Cancelled),
                _ = ctx.stop.cancelled() => {
                    break match ctx.fatal.lock().unwrap().take() {
                        Some(e) => Err(e),
                        None => Ok(()), // A file of unknown length reached its end.
                    };
                }
                _ = ticker.tick() => {}
            }
            if let Some(e) = ctx.writer.take_error() {
                break Err(Error::Disk(e));
            }
            let now = Instant::now();
            let dt = (now - last_tick).as_secs_f64();
            if dt > 0.05 {
                sched.tick(now, dt);
                last_tick = now;
            }
            let reading = ctx.reading.load(Relaxed);
            if ctx.no_ranges.load(Relaxed) {
                ctl.force_single();
            }
            {
                // Wait a moment before judging, so slower acceptances are counted too.
                let mut refused = ctx.refused.lock().unwrap();
                if let Some((at, wait, most)) = refused.as_mut() {
                    *most = reading.max(*most);
                    if now - *at > Duration::from_millis(400) {
                        ctl.limit_hit(now, *most, *wait);
                        *refused = None;
                    }
                }
            }
            let received = ctx.received.load(Relaxed);
            ctl.tick(now, received, reading);
            ctx.target.store(ctl.target(), Relaxed);
            if resumable {
                while ctx.live.load(Relaxed) < ctl.target() {
                    ctx.live.fetch_add(1, Relaxed);
                    workers.spawn(worker(ctx.clone(), None));
                }
            }
            while workers.try_join_next().is_some() {}
            self.peak = self.peak.max(reading);
            self.progress.send_replace(Progress {
                name: journal.name.clone(),
                total: (len != UNKNOWN).then_some(len),
                mime: mime.clone(),
                done: sched.done_bytes(),
                received: self.received + received,
                connections: reading,
                target: ctl.target(),
                pieces: sched
                    .active()
                    .iter()
                    .map(|s| Piece { start: s.start, pos: s.pos(), end: s.end(), speed: s.speed() })
                    .collect(),
            });
            if resumable && last_save.elapsed() >= SAVE_EVERY && saving.as_ref().is_none_or(|s| s.is_finished()) {
                last_save = now;
                let mut j = journal.clone();
                j.done = sched.done().to_vec();
                let t = target.to_path_buf();
                saving = Some(tokio::task::spawn_blocking(move || j.save(&t)));
            }
        };

        // Let connections hand over what they hold, then empty the write queue.
        ctx.stop.cancel();
        if tokio::time::timeout(Duration::from_secs(3), async { while workers.join_next().await.is_some() {} })
            .await
            .is_err()
        {
            workers.shutdown().await;
        }
        if let Some(s) = saving {
            let _ = s.await;
        }
        let received = ctx.received.load(Relaxed);
        self.received += received;
        let ctx = Arc::into_inner(ctx).expect("all workers have stopped");
        let closed = tokio::task::spawn_blocking(move || ctx.writer.close()).await;
        let result = result.and(closed.unwrap_or(Ok(())));

        if let Some(f) = follower {
            self.digest = tokio::task::spawn_blocking(|| f.finish()).await.ok().flatten();
        }
        let done = sched.done();
        if resumable && result.is_err() {
            journal.done = done.to_vec();
            journal.save(target)?;
        }
        result?;
        if o.remember_hosts
            && o.adaptive
            && resumable
            && let Some(n) = ctl.best(known)
        {
            hosts::remember(&host, n);
        }
        self.progress.send_modify(|p| {
            p.done = done.total();
            p.received = self.received;
            p.connections = 0;
            p.pieces.clear();
        });
        let bytes = done.total();
        if len != UNKNOWN && bytes != len {
            return Err(Error::Network(format!("only {bytes} of {len} bytes arrived")));
        }
        Ok(bytes)
    }
}

/// Verifies, cleans up and renames the completed file.
fn finish(
    part: &Path,
    target: &Path,
    dir: &Path,
    bytes: u64,
    sha256: Option<String>,
    digest: Option<String>,
    url: &Url,
) -> Result<PathBuf> {
    let f = fs::OpenOptions::new().read(true).write(true).open(part)?;
    if f.metadata()?.len() != bytes {
        f.set_len(bytes)?;
    }
    if let Some(expected) = sha256 {
        let actual = digest.map_or_else(|| hash_file(part), Ok)?;
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            // Keeping it would make the next try "resume" the same bad data.
            drop(f);
            Journal::remove(target);
            let _ = fs::remove_file(part);
            return Err(Error::Checksum { expected, actual });
        }
    }
    platform::set_sparse(&f, false);
    drop(f);
    let path = if target.exists() {
        filename::unique(dir, &target.file_name().unwrap_or_default().to_string_lossy())
    } else {
        target.to_path_buf()
    };
    platform::rename(part, &path)?;
    Journal::remove(target);
    platform::mark_of_the_web(&path, url);
    Ok(path)
}

/// Shared by all connections of one transfer.
struct Ctx {
    url: Url,
    headers: HeaderMap,
    tag: Tag,
    len: u64,
    sched: Arc<Sched>,
    writer: Writer,
    addrs: Addresses,
    stop: CancellationToken,
    fatal: Mutex<Option<Error>>,
    limiter: Arc<Limiter>,
    target: AtomicUsize,
    live: AtomicUsize,
    /// Connections currently receiving data.
    reading: AtomicUsize,
    received: AtomicU64,
    /// Failures since data last arrived.
    failures: AtomicUsize,
    /// When the server first refused an extra connection, how long it asked us to
    /// wait, and the most connections seen working since.
    refused: Mutex<Option<(Instant, Duration, usize)>>,
    no_ranges: AtomicBool,
    first_alive: AtomicBool,
}

enum End {
    /// The piece is complete, or another connection took the rest.
    Done,
    /// The server closed the reply.
    Eof,
    Broken(String),
    /// Told to stop working on this piece.
    Dropped,
}

impl Ctx {
    fn fail(&self, e: Error) {
        self.fatal.lock().unwrap().get_or_insert(e);
        self.stop.cancel();
    }

    /// Lets surplus workers leave, one at a time.
    fn surplus(&self) -> bool {
        let target = self.target.load(Relaxed);
        self.live.try_update(Relaxed, Relaxed, |n| (n > target).then(|| n - 1)).is_ok()
    }

    async fn pause(&self, d: Duration) {
        tokio::select! {
            _ = tokio::time::sleep(d) => {}
            _ = self.stop.cancelled() => {}
        }
    }

    /// Handles a connection that failed before delivering data.
    async fn refused(&self, addr: SocketAddr, error: Error, wait: Option<Duration>) {
        let worked = self.addrs.failed(addr);
        let n = self.failures.fetch_add(1, Relaxed) + 1;
        let status = matches!(error, Error::Status(_));
        if self.reading.load(Relaxed) > 0 {
            // Others are fine, so this is probably a connection limit. Lost packets can
            // also break a single attempt, so those need to repeat.
            if worked && (status || n >= 3) {
                let mut r = self.refused.lock().unwrap();
                r.get_or_insert((Instant::now(), wait.unwrap_or_default(), 0));
            }
        } else if n > 6 {
            return self.fail(error);
        }
        let backoff = Duration::from_millis(200 << n.min(5));
        self.pause(wait.unwrap_or(backoff).min(Duration::from_secs(60)).max(Duration::from_millis(500))).await;
    }

    /// Copies a reply into the file.
    async fn receive(&self, seg: &Seg, body: &mut Incoming, open_ended: bool) -> End {
        self.reading.fetch_add(1, Relaxed);
        let mut at = seg.pos();
        let (mut buf, mut permit) = self.writer.buffer().await;
        let mut born = Instant::now();
        let end = 'reply: loop {
            if seg.left() == 0 {
                if open_ended && self.sched.extend(seg, self.no_ranges.load(Relaxed)) {
                    continue;
                }
                break End::Done;
            }
            let frame = tokio::select! {
                biased;
                _ = self.stop.cancelled() => break End::Dropped,
                _ = seg.cancel.cancelled() => break End::Dropped,
                f = body.frame() => f,
            };
            let data = match frame {
                None => break End::Eof,
                Some(Err(e)) => break End::Broken(e.to_string()),
                Some(Ok(f)) => match f.into_data() {
                    Ok(d) => d,
                    Err(_) => continue,
                },
            };
            self.received.fetch_add(data.len() as u64, Relaxed);
            self.failures.store(0, Relaxed);
            self.limiter.take(data.len()).await;
            let mut rest = &data[..];
            while !rest.is_empty() {
                let want = rest.len().min(seg.left().min(BUF as u64) as usize);
                if want == 0 {
                    // Extend before dropping anything. Once bytes are dropped this reply can
                    // never be used again, because everything after them would be misplaced.
                    if open_ended && self.sched.extend(seg, self.no_ranges.load(Relaxed)) {
                        continue;
                    }
                    break 'reply End::Done;
                }
                // Buffers end on 1 MiB boundaries so that later ones are aligned.
                let limit = BUF - (at % BUF as u64) as usize;
                let n = buf.push(&rest[..want], limit);
                seg.advance(n as u64);
                rest = &rest[n..];
                if buf.len() >= limit {
                    self.writer.write(at, buf, permit);
                    at = seg.pos();
                    (buf, permit) = self.writer.buffer().await;
                    born = Instant::now();
                }
            }
            // On slow links, do not hold data in memory where a crash would lose it.
            if !buf.is_empty() && born.elapsed() > Duration::from_secs(2) {
                self.writer.write(at, buf, permit);
                at = seg.pos();
                (buf, permit) = self.writer.buffer().await;
                born = Instant::now();
            }
        };
        self.writer.write(at, buf, permit);
        self.reading.fetch_sub(1, Relaxed);
        end
    }
}

/// One connection's life: take a piece, download it, repeat.
async fn worker(ctx: Arc<Ctx>, first: Option<(Conn, Incoming, Arc<Seg>)>) {
    let mut speed = 0;
    if let Some((conn, mut body, seg)) = first {
        let end = ctx.receive(&seg, &mut body, true).await;
        if ctx.len == UNKNOWN {
            // There is no length to check against, so only a clean end counts.
            match end {
                End::Eof => ctx.stop.cancel(),
                End::Broken(e) => ctx.fail(Error::Network(e)),
                _ => {}
            }
            return;
        }
        speed = seg.speed();
        ctx.addrs.sample(conn.addr, speed as f64);
        ctx.sched.release(&seg);
        ctx.first_alive.store(false, Relaxed);
        let whole_file_only = ctx.target.load(Relaxed) == 1 && ctx.no_ranges.load(Relaxed);
        if !matches!(end, End::Done) && whole_file_only {
            return ctx.fail(Error::Network("connection lost".into()));
        }
    }

    let mut conn: Option<Conn> = None;
    while !ctx.stop.is_cancelled() {
        if ctx.surplus() {
            return;
        }
        let Some(seg) = ctx.sched.next(speed, ctx.target.load(Relaxed)) else {
            ctx.pause(Duration::from_millis(40)).await;
            continue;
        };
        let reused = conn.is_some();
        let mut c = match conn.take() {
            Some(c) => c,
            None => {
                let addr = ctx.addrs.pick();
                let opened = tokio::select! {
                    r = Conn::open(&ctx.url, addr) => r,
                    _ = ctx.stop.cancelled() => return,
                };
                ctx.addrs.done(addr);
                match opened {
                    Ok(c) => c,
                    Err(e) => {
                        ctx.sched.release(&seg);
                        ctx.refused(addr, e, None).await;
                        continue;
                    }
                }
            }
        };
        let (from, to) = (seg.start, seg.end());
        let reply = tokio::select! {
            r = c.get(&ctx.url, &ctx.headers, Some((from, Some(to)))) => r,
            _ = ctx.stop.cancelled() => return,
            // The other copy of this piece finished first.
            _ = seg.cancel.cancelled() => {
                ctx.sched.release(&seg);
                continue;
            }
        };
        let reply = match reply {
            Ok(r) => r,
            Err(e) => {
                ctx.sched.release(&seg);
                // Servers may close idle connections at any time; just reconnect.
                if !reused {
                    ctx.refused(c.addr, e, None).await;
                }
                continue;
            }
        };
        let status = reply.status().as_u16();
        let same_file = Tag::of(reply.headers()).compatible(&ctx.tag);
        match status {
            206 if same_file && content_range(reply.headers()) == Some((from, to, Some(ctx.len))) => {}
            200 if same_file => {
                ctx.sched.release(&seg);
                ctx.no_ranges.store(true, Relaxed);
                if !ctx.first_alive.load(Relaxed) {
                    ctx.fail(Error::Network("server stopped supporting partial downloads".into()));
                }
                ctx.live.fetch_sub(1, Relaxed);
                return;
            }
            200 | 206 => {
                ctx.sched.release(&seg);
                if ctx.addrs.is_only() {
                    return ctx.fail(Error::Changed);
                }
                ctx.addrs.ban(c.addr);
                continue;
            }
            s => {
                ctx.sched.release(&seg);
                let wait = retry_after(reply.headers());
                ctx.refused(c.addr, Error::Status(s), wait).await;
                continue;
            }
        }
        let mut body = reply.into_body();
        let end = ctx.receive(&seg, &mut body, false).await;
        speed = seg.speed().max(speed / 2);
        if speed > 0 {
            ctx.addrs.sample(c.addr, speed as f64);
        }
        let complete = seg.pos() == to;
        ctx.sched.release(&seg);
        if matches!(end, End::Done) && complete {
            // Reading the end marker frees the connection for another request.
            let ended = tokio::time::timeout(Duration::from_millis(50), body.frame()).await;
            if matches!(ended, Ok(None)) && c.reusable().await {
                conn = Some(c);
            }
        } else if matches!(end, End::Broken(_) | End::Eof) {
            ctx.pause(Duration::from_millis(100)).await;
        }
    }
}

fn retry_after(h: &HeaderMap) -> Option<Duration> {
    let v = h.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    match v.parse() {
        Ok(s) => Some(Duration::from_secs(s)),
        Err(_) => httpdate::parse_http_date(v).ok()?.duration_since(std::time::SystemTime::now()).ok(),
    }
}

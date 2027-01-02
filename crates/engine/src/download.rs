//! Runs one download from start to finish.
use crate::connection::{Body, Conn, header_map, resolve, strip_credentials};
use crate::controller::Controller;
use crate::error::{Error, Result};
use crate::hasher::{Follower, hash_file};
use crate::journal::{Journal, META, PART, with_suffix};
use crate::limiter::Limiter;
use crate::platform::{self, KeepAwake};
use crate::probe::{Probe, Tag, content_range, probe, probe_part, retry_after, submit, text};
use crate::rangeset::RangeSet;
use crate::route::{Lease, Protocol, Route, RouteId, Routes, Via};
use crate::sched::{MIN_CHUNK, Sched, Seg, Tuning};
use crate::trace::mark;
use crate::warm::{Ahead, Spares};
use crate::writer::{self, BUF, Writer};
use crate::{Options, Request, connection, edges, filename, hosts, identify, mirrors, nic};
use hyper::header::{self, HeaderMap};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

/// Stands in for the length of a file whose size the server does not reveal.
const UNKNOWN: u64 = 1 << 62;
const TICK: Duration = Duration::from_millis(100);
/// At the start, when every connection that opens sooner counts.
const FIRST_TICKS: Duration = Duration::from_millis(10);
/// A reply that takes this much longer than the way to the server makes every step of the
/// search for the best number of connections expensive, so it begins further up.
const SLOW_REPLY: Duration = Duration::from_millis(50);
/// Bytes per second.
const SLOW_LINE: f64 = 30e6;
/// Extra routes are not worth looking for below this size.
const DISCOVER_FROM: u64 = 8 << 20;
const SAVE_EVERY: Duration = Duration::from_secs(3);
/// The most progress a crash may cost a download that is kept in the Windows cache.
const ENDING: Duration = Duration::from_secs(10);
/// The same where data arrives faster than most disks write. A record begun earlier could then
/// hold up the end for a minute.
const ENDING_FAST: Duration = Duration::from_secs(60);
const FASTER_THAN_DISK: f64 = 150e6;
/// A link refused for good within this time has run out of requests. Later on, it has
/// more likely expired, and fewer connections would not help.
const USED_UP_WITHIN: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// Everything has arrived, and the parts are being put into one file.
    pub joining: bool,
    pub name: String,
    pub total: Option<u64>,
    pub mime: Option<String>,
    /// Bytes handed to the disk.
    pub done: u64,
    /// Bytes received, including any duplicated work.
    pub received: u64,
    pub connections: usize,
    /// A broadcast that goes on until it ends or the user has enough.
    pub live: bool,
    pub target: usize,
    /// What each connection is working on.
    pub pieces: Vec<Piece>,
    /// The parts of the file already on disk, as start and end.
    pub have: Vec<(u64, u64)>,
    /// Where the data comes from.
    pub routes: Vec<RouteUse>,
}

#[derive(Debug, Clone)]
pub struct RouteUse {
    pub label: String,
    pub bytes: u64,
    /// Typical bytes per second of one connection.
    pub speed: u64,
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
    pub routes: Vec<RouteUse>,
    /// Files that belong to this one, such as subtitles.
    pub extra: Vec<PathBuf>,
    /// Something the user should know although the download succeeded.
    pub note: Option<String>,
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
    /// Expected SHA-256, from the caller or the server.
    sha: Option<String>,
    /// Further addresses of the file.
    mirrors: Vec<Url>,
    /// Off once a finished file failed its checksum, in case a mirror was at fault.
    trust_mirrors: bool,
    used_mirrors: bool,
    routes: Vec<RouteUse>,
    /// The server that stopped answering this link after several requests.
    used_up: Option<String>,
}

/// Downloads a file. Cancelling keeps the partial file, so calling again resumes it.
pub async fn download(
    req: Request,
    opts: Options,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
) -> Result<Outcome> {
    let url = Url::parse(&req.url).map_err(|e| Error::Url(e.to_string()))?;
    if crate::ftp::handles(&url) {
        return crate::ftp::download(req, opts, url, cancel, progress).await;
    }
    if opts.early_tls && url.scheme() == "https" {
        tokio::task::spawn_blocking(connection::prepare_tls);
    }
    fs::create_dir_all(&req.dir)?;
    let _awake = KeepAwake::new();
    let started = Instant::now();
    let target = match &req.name {
        Some(n) => {
            let path = req.dir.join(filename::sanitise(n));
            Journal::load(&path).is_some_and(|j| j.url == req.key()).then_some(path)
        }
        None if req.form.is_some() => None,
        None => Journal::find(&req.dir, req.key()),
    };
    let headers = header_map(&req.headers);
    let mut job = Job {
        sha: req.sha256.clone(),
        mirrors: req.mirrors.iter().filter_map(|m| Url::parse(m).ok()).collect(),
        trust_mirrors: true,
        used_mirrors: false,
        routes: vec![],
        used_up: None,
        req,
        opts,
        url,
        headers,
        cancel,
        progress,
        target,
        resumed_from: None,
        received: 0,
        peak: 0,
        etag: None,
        digest: None,
        copied: false,
    };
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
                    routes: job.routes,
                    extra: vec![],
                    note: None,
                });
            }
            // Sending a form again could order or pay for something twice.
            Err(e) if job.req.form.is_some() => return Err(e),
            Err(Error::Checksum { .. }) if job.used_mirrors && job.trust_mirrors => {
                // The bad part cannot be told apart, so fetch it all from the original.
                job.trust_mirrors = false;
                job.used_mirrors = false;
                job.target = None;
                job.digest = None;
            }
            Err(e) => {
                // Real progress earns a fresh set of retries.
                failures = if job.received > before + BUF as u64 { 1 } else { failures + 1 };
                if !e.is_transient() || failures > 5 || (job.opts.fail_fast && job.received == 0) {
                    return Err(job.explain(e));
                }
                let mut wait = Duration::from_millis(250 << failures);
                if let Error::Busy(_, asked) = &e {
                    if *asked > LONGEST_WAIT {
                        return Err(e); // The list waits without taking up a place.
                    }
                    wait = wait.max(*asked);
                }
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = job.cancel.cancelled() => return Err(Error::Cancelled),
                }
            }
        }
    }
}

impl Job {
    /// Whether to look out for sites that limit the requests per link.
    fn heeds_limits(&self) -> bool {
        self.opts.remember_hosts && self.opts.heed_limits
    }

    /// Turns the final refusal of a used-up link into advice, and remembers the site.
    fn explain(&self, e: Error) -> Error {
        if !self.heeds_limits() || !matches!(e, Error::Status(403 | 410)) {
            return e;
        }
        if let Some(host) = &self.used_up {
            hosts::remember_limit(host);
        } else if !self.url.host_str().is_some_and(hosts::limits_links) {
            return e;
        }
        Error::LinkUsedUp
    }

    fn first_part(&self) -> Option<u64> {
        self.opts.bounded_start.then_some(self.opts.max_chunk)
    }

    async fn probe(&self, offset: u64) -> Result<Probe> {
        let o = &self.opts;
        if let Some(form) = &self.req.form {
            return tokio::select! {
                p = submit(&self.url, &self.headers, form, &o.proxies) => p,
                _ = self.cancel.cancelled() => Err(Error::Cancelled),
            };
        }
        let ahead = o.preconnect.then_some(Ahead { start: o.start_connections, remember: o.remember_hosts && o.adaptive, keep: o.keep_connections });
        tokio::select! {
            p = probe_part(&self.url, &self.headers, offset, self.first_part(), &o.proxies, o.warm, ahead) => p,
            _ = self.cancel.cancelled() => Err(Error::Cancelled),
        }
    }

    /// If the address leads to a Metalink document, switches to the file it describes.
    async fn follow_metalink(&mut self, p: Probe, offset: u64) -> Result<Probe> {
        if !self.opts.mirrors || !mirrors::is_metalink(p.mime.as_deref(), &p.url) {
            return Ok(p);
        }
        let base = p.url.clone();
        let Some(found) = read_metalink(p.body).await else { return self.probe(offset).await };
        self.sha = self.sha.take().or(found.sha256);
        self.req.name = self.req.name.take().or(found.name);
        let mut last = Error::Protocol("no usable address in the Metalink file".into());
        for (i, url) in found.urls.iter().enumerate() {
            if url.origin() != base.origin() {
                strip_credentials(&mut self.headers);
            }
            self.url = url.clone();
            match self.probe(offset).await {
                Ok(p) if found.size.is_none() || p.len == found.size => {
                    self.mirrors = found.urls[i + 1..].to_vec();
                    return Ok(p);
                }
                Ok(_) => {}
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Judges by the first bytes what the address leads to, and how the file should be called.
    /// Large files with a name are spared this, as it takes time.
    async fn look(&self, p: &mut Probe) -> Result<()> {
        let mime = identify::plain(p.mime.as_deref());
        let unnamed = self.req.name.is_none() && filename::extension(&p.name).is_none();
        if !unnamed && !(self.opts.identify && identify::worth_a_look(&mime, p.len)) {
            return Ok(());
        }
        let first = tokio::select! {
            f = tokio::time::timeout(Duration::from_secs(20), p.body.next()) => f,
            _ = self.cancel.cancelled() => return Err(Error::Cancelled),
        };
        let first = match first {
            Ok(Some(Ok(b))) => b,
            Ok(Some(Err(e))) => return Err(Error::Network(e)),
            Ok(None) => return Ok(()), // An empty file.
            Err(_) => return Err(Error::Network("the server stopped sending".into())),
        };
        let offered = text(&p.about, header::CONTENT_DISPOSITION).is_some_and(|d| d.trim_start().to_ascii_lowercase().starts_with("attachment"));
        let lead = identify::lead(&mime, &p.url, &first, offered).filter(|_| self.opts.identify);
        if unnamed {
            p.name = filename::with_extension(std::mem::take(&mut p.name), identify::from_content(&first));
        }
        let rest = std::mem::replace(&mut p.body, Body::Over);
        p.body = Body::Begun(first, Box::new(rest));
        lead.map_or(Ok(()), |l| Err(Error::LeadsTo(l)))
    }

    async fn attempt(&mut self) -> Result<(PathBuf, u64)> {
        let mut saved = self.target.as_deref().and_then(Journal::load);
        let gap = saved.as_ref().and_then(|j| j.done_set().missing(0, j.len).first().copied());
        // If everything arrived but the last step was interrupted, re-check one byte.
        let offset = gap.map_or(saved.as_ref().map_or(0, |j| j.len.saturating_sub(1)), |g| g.0);
        let p = self.probe(offset).await?;
        let mut p = self.follow_metalink(p, offset).await?;
        if saved.is_none() && p.offset == 0 {
            self.look(&mut p).await?;
        }
        let same = |j: &Journal| {
            let tag = Tag { etag: j.etag.clone(), last_modified: j.last_modified.clone() };
            p.ranges && p.len == Some(j.len) && tag.compatible(&p.tag)
        };
        if let Some(j) = saved.as_ref().filter(|j| !same(j)) {
            if !replaces(j, &p) {
                return Err(Error::NotTheFile);
            }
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
        if let Some(j) = &saved {
            // Data from mirrors may be in there, so the check must survive a restart.
            self.sha = self.sha.take().or(j.sha256.clone());
            self.used_mirrors |= j.sha256.is_some();
        }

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
                filename::claim(&self.req.dir, &name)?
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
            let (expected, url) = (self.sha.clone(), p.url.clone());
            let copy = move || -> Result<PathBuf> {
                fs::copy(from, &part)?;
                platform::mark_of_the_web(&part, &url);
                finish(&part, None, &target, Some(len), expected, None, false, false)
            };
            let path = tokio::task::spawn_blocking(copy).await.map_err(|e| Error::Network(e.to_string()))??;
            self.copied = true;
            return Ok((path, len));
        }

        if let (Some(len), Some(free)) = (p.len, writer::free_space(&self.req.dir)) {
            let need = len - done.total();
            if need > free {
                if saved.is_none() {
                    let _ = fs::remove_file(with_suffix(&target, PART));
                    self.target = None;
                }
                return Err(Error::NoSpace { need, free });
            }
        }
        if let Some(len) = p.len
            && len > platform::LARGEST_ON_FAT32
            && platform::is_fat32(&self.req.dir)
        {
            if saved.is_none() {
                let _ = fs::remove_file(with_suffix(&target, PART));
                self.target = None;
            }
            return Err(Error::Disk(std::io::Error::from_raw_os_error(223)));
        }
        let part = with_suffix(&target, PART);
        let o = &self.opts;
        let free = platform::free_memory().unwrap_or(0);
        let small = p.len.is_some_and(|len| len <= o.cached_up_to && len <= free / 4);
        let mapped = o.mapped && o.cached_up_to > 0 && platform::on_fixed_drive(&part);
        let cached = small || mapped && p.len.is_some_and(|len| len as f64 <= free as f64 * o.cached_share);
        // Windows does not open sparse disc images, and removing marks waits for the disk. Mapped
        // files do almost as well without any.
        let plain = cached && mapped && platform::is_disc_image(&target);
        let sparse = !cached || o.sparse_cached && !plain;
        let temporary = small && o.write_later && !plain;
        mark(|| format!("{} the Windows cache, {:.1} GB free", if cached { "through" } else { "past" }, free as f64 / 1e9));
        writer::prepare(&part, p.len, sparse)?;
        platform::mark_of_the_web(&part, &p.url); // Renaming keeps it.
        // Of a big file, Windows may write the first part while the rest arrives. That costs no time.
        platform::set_temporary(&part, temporary);
        // Asked now, because the answers take long while the file is being written to disk.
        let marked = temporary || fs::File::open(&part).is_ok_and(|f| platform::is_sparse(&f));
        let right_length = p.len.is_some();
        let own = if o.quick_finish { platform::open_to_rename(&part).ok() } else { None };
        let result = self.transfer(p, done, &target, cached).await;
        let bytes = match result {
            Ok(b) => b,
            Err(e) => {
                drop(own);
                if !with_suffix(&target, META).exists() {
                    // Nothing resumable was recorded.
                    let _ = fs::remove_file(&part);
                    self.target = None;
                }
                return Err(e);
            }
        };
        let (expected, digest, later) = (self.sha.clone(), self.digest.take(), self.opts.unmark_later);
        let path = tokio::task::spawn_blocking(move || finish(&part, own, &target, (!right_length).then_some(bytes), expected, digest, marked, later))
            .await
            .map_err(|e| Error::Network(e.to_string()))??;
        Ok((path, bytes))
    }

    /// Moves all the bytes. On success every byte is in the part file.
    async fn transfer(&mut self, p: Probe, done: RangeSet, target: &Path, cached: bool) -> Result<u64> {
        let o = &self.opts;
        let len = p.len.unwrap_or(UNKNOWN);
        let host = p.url.host_str().unwrap_or_default().to_string();
        let resumable = p.ranges;
        let mime = p.mime.clone();
        let tuning = Tuning { steal: o.steal, hedge: o.hedge, recycle: o.recycle, thrifty: o.thrifty, request_cost: o.fine_pieces.then_some(p.cost.as_secs_f64()), max_chunk: p.most.map_or(o.max_chunk, |m| m.min(o.max_chunk)) };
        let sched = Arc::new(Sched::new(len, done, tuning));
        let memory = o.memory.max(2 * o.max_connections * BUF);
        let part = with_suffix(target, PART);
        let writer = Writer::new(&part, sched.clone(), o.writer_threads, memory, o.unbuffered && !cached, o.mapped && cached)?;

        let known = o.remember_hosts.then(|| hosts::recall(&host)).flatten();
        let start = if o.adaptive { known.unwrap_or(o.start_connections) } else { o.start_connections };
        let slow = p.cost.saturating_sub(p.conn.distance * 2) >= SLOW_REPLY;
        let bold = o.bold_start && o.adaptive && slow && known.is_none();
        // On a line known to be slow, many connections only get in each other's way.
        let slow_line = || o.remember_hosts && hosts::line_to(p.conn.route.addr).and_then(|l| hosts::recall_line(&l)).is_some_and(|l| l < SLOW_LINE);
        let start = if bold { start * if slow_line() { 4 } else { 8 } } else { start };
        let mut ctl = Controller::new(Instant::now(), start, o.max_connections, !o.adaptive);
        let single = self.heeds_limits() && hosts::limits_links(&host);
        if o.quick_climb {
            ctl.climb_quickly(p.conn.distance);
        }
        ctl.big_step = o.big_step;
        if let Some(secs) = o.crowd_from.filter(|_| p.len.is_some() && o.max_connections == crate::NORMAL_MAX) {
            ctl.crowd(len, secs);
        }
        if !resumable || single {
            ctl.force_single();
        }
        self.used_up = None;

        let mut journal = Journal {
            version: 1,
            url: self.req.key().to_string(),
            name: target.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            len,
            etag: p.tag.etag.clone(),
            last_modified: p.tag.last_modified.clone(),
            done: sched.done().to_vec(),
            mime: mime.clone(),
            sha256: None,
        };
        if resumable {
            journal.save(target, None)?;
        }
        let map = writer.map.clone();

        let first = p.conn.route.clone();
        let found = mirrors::from_headers(&p.about, &p.url);
        let ctx = Arc::new(Ctx {
            routes: Arc::new(Routes::new(first.clone())),
            sources: RwLock::new(vec![Arc::new(Source { url: p.url.clone(), headers: p.headers })]),
            sha: Mutex::new(self.sha.clone()),
            used_mirrors: AtomicBool::new(false),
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
            cut_off: Mutex::new(None),
            spares: Mutex::new(if resumable && !single { p.spares } else { Spares::default() }),
            keep: o.keep_connections,
            keep_long: o.keep_long,
            no_ranges: AtomicBool::new(false),
            first_alive: AtomicBool::new(true),
            once: self.req.form.is_some() && !resumable,
        });

        let mut workers = JoinSet::new();
        let began = Instant::now();
        if single {
            // Trying other routes would use up requests too.
        } else if resumable && len >= DISCOVER_FROM {
            let plan = Discover {
                addrs: p.addrs,
                url: p.url,
                alt_svc: text(&p.about, header::ALT_SVC),
                mirrors: self.mirrors.clone(),
                found,
                trust_mirrors: self.trust_mirrors,
                opts: o.clone(),
            };
            workers.spawn(discover(ctx.clone(), plan));
        } else if o.all_addresses && resumable {
            ctx.routes.add(p.addrs.iter().map(|&addr| Route { addr, ..first.clone() }));
        }

        let follower = match &self.sha {
            Some(_) if len != UNKNOWN => Some(Follower::start(&part, sched.clone(), len)?),
            _ => None,
        };
        // Whole-file replies must be read in order; otherwise leave room for the others.
        // With many at once and slow replies, taking a large piece apart again costs each helper
        // a second wait. The first reply goes on by itself if nobody takes what follows.
        let parts = if bold { ctl.target() as u64 } else { 4 };
        let share = if resumable { (len / parts).max(MIN_CHUNK).min(self.first_part().unwrap_or(u64::MAX)).min(p.most.unwrap_or(u64::MAX)) } else { len };
        if let Some(seg) = sched.first(share) {
            ctx.live.fetch_add(1, Relaxed);
            workers.spawn(worker(ctx.clone(), Some((p.conn, p.body, seg))));
        }

        let mut ticker = tokio::time::interval(if o.quick_climb { FIRST_TICKS } else { TICK });
        let mut hurrying = o.quick_climb;
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_tick = Instant::now();
        let mut last_save = Instant::now();
        // What earlier downloads learned about the user's line, so that short ones benefit too.
        let line = (o.remember_hosts && o.thrifty && o.adaptive && resumable && !single && o.max_connections > 1 && first.via == Via::Direct)
            .then(|| hosts::line_to(first.addr))
            .flatten();
        let mut expected = line.as_deref().and_then(hosts::recall_line);
        // When the line was first found to be full, and the bytes received by then.
        let mut filled: Option<(Instant, u64)> = None;
        // Totals of the last half second, for the current speed.
        let mut recent = std::collections::VecDeque::from([(last_tick, 0u64)]);
        let mut routes = 1;
        let mut saving: Option<tokio::task::JoinHandle<std::io::Result<()>>> = None;
        // Set once the file is complete, when no record may appear any more.
        let complete = Arc::new(Mutex::new(false));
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
            if hurrying && now - began > Duration::from_secs(1) {
                hurrying = false;
                ticker = tokio::time::interval(TICK);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            }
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
                if let Some((at, wait, most, route)) = refused.as_mut() {
                    *most = reading.max(*most);
                    if now - *at > Duration::from_millis(400) {
                        // A route proven since then can take the extra connections.
                        if !ctx.routes.divert(*route) {
                            ctl.limit_hit(now, *most, *wait);
                        }
                        *refused = None;
                    }
                }
            }
            let known_routes = ctx.routes.count();
            if resumable && known_routes > routes {
                ctl.new_routes(now, known_routes - routes);
                routes = known_routes;
            }
            let received = ctx.received.load(Relaxed);
            ctl.tick(now, received, reading);
            recent.push_back((now, received));
            while recent.len() > 2 && now - recent[1].0 >= Duration::from_millis(500) {
                recent.pop_front();
            }
            let (since, before) = recent[0];
            let rate = (received - before) as f64 / (now - since).as_secs_f64().max(0.001);
            if expected.is_some_and(|e| rate > e * 1.15) {
                expected = None; // The line has become faster, or it is another one.
            }
            match ctl.line_rate() {
                Some(full) => {
                    filled.get_or_insert((now, received));
                    sched.set_line(Some(full), rate);
                }
                None => {
                    filled = None;
                    // Once reached, it stays the measure for whether the line is still full.
                    let reached = sched.line_full() || expected.is_some_and(|e| rate > e * 0.9);
                    sched.set_line(expected.filter(|_| reached), rate);
                }
            }
            if ctx.target.swap(ctl.target(), Relaxed) != ctl.target() {
                mark(|| format!("{reading} connections busy, now aiming for {}, {:.1} MB received", ctl.target(), received as f64 / 1e6));
            }
            if resumable {
                while ctx.live.load(Relaxed) < ctl.target() {
                    ctx.live.fetch_add(1, Relaxed);
                    workers.spawn(worker(ctx.clone(), None));
                }
            }
            while workers.try_join_next().is_some() {}
            self.peak = self.peak.max(reading);
            self.progress.send_replace(Progress {
                live: false,
                joining: false,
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
                have: sched.done().to_vec(),
                routes: ctx.routes.report(),
            });
            // A record makes Windows write out everything it has cached, and the end of the download
            // waits for that. Not worth it for one that is about to end.
            let ending = cached && ((len - received.min(len)) as f64) < rate * if map.is_some() && rate > FASTER_THAN_DISK { ENDING_FAST } else { ENDING }.as_secs_f64();
            if resumable && !ending && last_save.elapsed() >= SAVE_EVERY && saving.as_ref().is_none_or(|s| s.is_finished()) {
                last_save = now;
                let mut j = journal.clone();
                j.done = sched.done().to_vec();
                j.sha256 = ctx.mirror_sha();
                let t = target.to_path_buf();
                let complete = complete.clone();
                let map = map.clone();
                saving = Some(tokio::task::spawn_blocking(move || j.save_unless(&t, map.as_deref(), &complete)));
            }
        };

        if let (Some(line), Some((since, before)), 0) = (&line, filled, o.limiter.rate())
            && since.elapsed() > Duration::from_secs(2)
        {
            hosts::remember_line(line, (ctx.received.load(Relaxed) - before) as f64 / since.elapsed().as_secs_f64());
        }

        mark(|| "every byte is written".into());
        // Let connections hand over what they hold, then empty the write queue. A slow disk can
        // need half a minute for that, which is too long for someone who pressed Pause.
        if matches!(result, Err(Error::Cancelled)) {
            ctx.writer.hurry(Duration::from_secs(1));
        }
        ctx.stop.cancel();
        if tokio::time::timeout(Duration::from_secs(3), async { while workers.join_next().await.is_some() {} })
            .await
            .is_err()
        {
            workers.shutdown().await;
        }
        if result.is_ok() {
            // A record being saved waits for the disk, and nobody needs it any more.
            *complete.lock().unwrap() = true;
        } else if let Some(s) = saving {
            let _ = s.await;
        }
        let received = ctx.received.load(Relaxed);
        self.received += received;
        self.routes = ctx.routes.report();
        self.used_mirrors |= ctx.used_mirrors.load(Relaxed);
        journal.sha256 = ctx.mirror_sha();
        if self.used_mirrors {
            self.sha = ctx.sha.lock().unwrap().clone();
        }
        let cut_off = ctx.cut_off.lock().unwrap().is_some_and(|t| t - began < USED_UP_WITHIN);
        if cut_off && self.peak > 1 && matches!(result, Err(Error::Status(403 | 410))) {
            self.used_up = Some(host.clone());
        }
        mark(|| "connections ended".into());
        let ctx = Arc::into_inner(ctx).expect("all workers have stopped");
        let closed = tokio::task::spawn_blocking(move || ctx.writer.close()).await;
        mark(|| "writers closed".into());
        let result = result.and(closed.unwrap_or(Ok(())));

        if let Some(f) = follower {
            self.digest = tokio::task::spawn_blocking(|| f.finish()).await.ok().flatten();
        }
        let done = sched.done();
        if resumable && result.is_err() {
            journal.done = done.to_vec();
            journal.save(target, map.as_deref())?;
            // The last report may be a moment old.
            self.progress.send_modify(|p| {
                p.done = done.total();
                p.received = self.received;
            });
        }
        result?;
        if o.remember_hosts
            && o.adaptive
            && resumable
            && !single
            && let Some(n) = ctl.best(known)
        {
            hosts::remember(&host, n);
        }
        self.progress.send_modify(|p| {
            p.done = done.total();
            p.received = self.received;
            p.connections = 0;
            p.routes = self.routes.clone();
            p.pieces.clear();
            p.have = done.to_vec();
        });
        let bytes = done.total();
        if len != UNKNOWN && bytes != len {
            return Err(Error::Network(format!("only {bytes} of {len} bytes arrived")));
        }
        Ok(bytes)
    }
}

/// Whether a reply that does not fit the partial file can be a new version of it. Once a link
/// or login has expired, many sites answer with a page or a short message instead of an error.
fn replaces(saved: &Journal, now: &Probe) -> bool {
    let plain = |m: &Option<String>| m.as_deref().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let (before, after) = (plain(&saved.mime), plain(&now.mime));
    let message = after.starts_with("text/") || ["application/json", "application/xml", "application/xhtml+xml"].contains(&after.as_str());
    let strong = now.tag.etag.as_ref().is_some_and(|e| !e.starts_with("W/") && saved.etag.as_ref() == Some(e));
    strong || (!message || before == after) && now.len.is_some()
}

/// Verifies, cleans up and renames the completed file. `bytes` is its length, unless it has that already.
/// `marked` as sparse or temporary.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    part: &Path,
    own: Option<fs::File>,
    target: &Path,
    bytes: Option<u64>,
    sha256: Option<String>,
    digest: Option<String>,
    marked: bool,
    later: bool,
) -> Result<PathBuf> {
    let by_handle = own.is_some();
    let f = own.map_or_else(|| fs::OpenOptions::new().read(true).write(true).open(part), Ok)?;
    mark(|| "opened".into());
    if let Some(bytes) = bytes
        && f.metadata()?.len() != bytes
    {
        // The handle from the start may not write.
        fs::OpenOptions::new().write(true).open(part)?.set_len(bytes)?;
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
    mark(|| "checked".into());
    let later = marked && later && !(platform::is_disc_image(target) && platform::is_sparse(&f));
    if marked && !later {
        platform::unmark(part);
    }
    let f = by_handle.then_some(f);
    mark(|| "no longer sparse".into());
    let path = filename::settle(part, f.as_ref(), target)?;
    mark(|| "renamed".into());
    Journal::remove(target);
    if let Some(f) = f {
        std::thread::spawn(move || drop(f));
    }
    if later {
        platform::unmark_later(&path);
    }
    Ok(path)
}

/// Shared by all connections of one transfer.
struct Ctx {
    /// The original first, then mirrors.
    sources: RwLock<Vec<Arc<Source>>>,
    routes: Arc<Routes>,
    sha: Mutex<Option<String>>,
    used_mirrors: AtomicBool,
    tag: Tag,
    len: u64,
    sched: Arc<Sched>,
    writer: Writer,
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
    /// wait, the most connections seen working since, and the route.
    refused: Mutex<Option<(Instant, Duration, usize, RouteId)>>,
    /// Since when the server has refused every request for this link.
    cut_off: Mutex<Option<Instant>>,
    /// Opened during the first request.
    spares: Mutex<Spares>,
    /// Leave free connections open at the end.
    keep: bool,
    keep_long: bool,
    no_ranges: AtomicBool,
    /// The first reply is the only one, because a form brought it.
    once: bool,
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

struct Source {
    url: Url,
    headers: HeaderMap,
}

impl Ctx {
    /// The checksum that mirror data relies on, if any mirror was used.
    fn mirror_sha(&self) -> Option<String> {
        self.used_mirrors.load(Relaxed).then(|| self.sha.lock().unwrap().clone()).flatten()
    }

    /// Whether a reply from a mirror provably belongs to the same file. The caller checks
    /// the length. Dates and weak ETags differ between servers, so they prove nothing.
    fn same_as_mirror(&self, tag: &Tag) -> bool {
        let strong = tag.etag.as_ref().is_some_and(|e| !e.starts_with("W/") && self.tag.etag.as_ref() == Some(e));
        strong || self.sha.lock().unwrap().is_some()
    }

    async fn open(&self, lease: &Lease) -> Option<Result<Conn>> {
        let source = self.sources.read().unwrap()[lease.route.source].clone();
        let spare = self.spares.lock().unwrap().take(&lease.route);
        let open = async {
            if let Some(s) = spare
                && let Some(conn) = s.ready().await
            {
                return Ok(conn);
            }
            Conn::open(&source.url, lease.route.clone()).await
        };
        tokio::select! {
            r = open => Some(r),
            _ = self.stop.cancelled() => None,
        }
    }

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
    async fn refused(&self, id: RouteId, error: Error, wait: Option<Duration>) {
        let worked = self.routes.failed(id);
        mark(|| format!("refused with {} connections busy: {error}", self.reading.load(Relaxed)));
        if !worked && !self.routes.is_primary(id) {
            return; // Only a trial of an extra route, which is now ruled out.
        }
        let n = self.failures.fetch_add(1, Relaxed) + 1;
        let status = matches!(error, Error::Status(_));
        if matches!(error, Error::Status(403 | 410)) {
            self.cut_off.lock().unwrap().get_or_insert_with(Instant::now);
        }
        if self.reading.load(Relaxed) > 0 {
            // Others are fine, so this is probably a connection limit. Lost packets can
            // also break a single attempt, so those need to repeat.
            if worked && (status || n >= 3) {
                if self.routes.divert(id) {
                    return self.pause(Duration::from_millis(50)).await;
                }
                let mut r = self.refused.lock().unwrap();
                r.get_or_insert((Instant::now(), wait.unwrap_or_default(), 0, id));
            }
        } else if n > 6 {
            return self.fail(error);
        }
        let backoff = Duration::from_millis(200 << n.min(5));
        self.pause(wait.unwrap_or(backoff).min(Duration::from_secs(60)).max(Duration::from_millis(500))).await;
    }

    /// Copies a reply into the file.
    async fn receive(&self, seg: &Seg, body: &mut Body, open_ended: bool, route: RouteId) -> End {
        self.reading.fetch_add(1, Relaxed);
        self.routes.reading(route, true);
        let mut at = seg.pos();
        let (mut buf, mut permit) = self.writer.buffer().await;
        let mut born = Instant::now();
        let (mut measured, mut fresh, mut move_on) = (Instant::now(), 0, false);
        let end = 'reply: loop {
            if seg.left() == 0 {
                if open_ended && self.sched.extend(seg, self.no_ranges.load(Relaxed)) {
                    continue;
                }
                break End::Done;
            }
            let data = tokio::select! {
                biased;
                _ = self.stop.cancelled() => break End::Dropped,
                _ = seg.cancel.cancelled() => break End::Dropped,
                f = body.next() => f,
            };
            let data = match data {
                None => break End::Eof,
                Some(Err(e)) => break End::Broken(e),
                Some(Ok(d)) => d,
            };
            fresh += data.len() as u64;
            if measured.elapsed() > Duration::from_secs(1) {
                // Report early, so that good routes gain connections during long pieces.
                self.routes.sample(route, seg.speed() as f64, std::mem::take(&mut fresh));
                measured = Instant::now();
                move_on = !open_ended && seg.left() > 2 * seg.speed() && !self.sched.line_full() && self.routes.leave_now(route);
            }
            let before = self.received.fetch_add(data.len() as u64, Relaxed);
            if before < self.len && before + data.len() as u64 >= self.len {
                mark(|| "every byte has arrived".into());
            }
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
                if buf.len() >= limit.min(self.writer.batch) {
                    self.writer.write(at, buf, permit);
                    at = seg.pos();
                    (buf, permit) = self.writer.buffer().await;
                    born = Instant::now();
                }
            }
            if move_on {
                break End::Dropped; // Another connection picks up the rest of the piece.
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
        self.routes.reading(route, false);
        self.routes.sample(route, seg.speed() as f64, fresh);
        end
    }
}

/// What is known at the start that may lead to more routes.
struct Discover {
    addrs: Vec<SocketAddr>,
    url: Url,
    alt_svc: Option<String>,
    mirrors: Vec<Url>,
    found: mirrors::Found,
    trust_mirrors: bool,
    opts: Options,
}

/// Looks for more ways to reach the file while the download is already running.
async fn discover(ctx: Arc<Ctx>, d: Discover) {
    let stop = ctx.stop.clone();
    tokio::select! {
        _ = stop.cancelled() => {}
        _ = async { tokio::join!(find_routes(&ctx, &d), find_mirrors(&ctx, &d)) } => {}
    }
}

async fn find_routes(ctx: &Ctx, d: &Discover) {
    let o = &d.opts;
    let route = |addr, via, protocol| Route { source: 0, addr, via, protocol };
    let first = ctx.routes.first();
    let mut addrs = if o.all_addresses { d.addrs.clone() } else { vec![first.addr] };
    ctx.routes.add(addrs.iter().map(|&a| route(a, Via::Direct, Protocol::H1)));
    let secure = d.url.scheme() == "https";
    if o.race_protocols && secure {
        ctx.routes.add([route(first.addr, Via::Direct, Protocol::H2)]);
        if let Some(port) = d.alt_svc.as_deref().and_then(h3_port) {
            ctx.routes.add([route(SocketAddr::new(first.addr.ip(), port), Via::Direct, Protocol::H3)]);
        }
    }
    if o.bond {
        let nics = tokio::task::spawn_blocking(nic::list).await.unwrap_or_default();
        let used = nic::local_ip(first.addr);
        for n in nics.into_iter().filter(|n| used.is_none_or(|ip| !n.has(ip))).map(Arc::new) {
            let reachable = addrs.iter().filter(|a| if a.is_ipv6() { n.v6.is_some() } else { n.v4.is_some() });
            ctx.routes.add(reachable.take(4).map(|&a| route(a, Via::Nic(n.clone()), Protocol::H1)));
        }
    }
    ctx.routes.add(o.proxies.iter().map(|p| route(([0; 4], 0).into(), Via::Proxy(p.clone()), Protocol::H1)));
    if o.edges
        && secure
        && let Some(url::Host::Domain(host)) = d.url.host()
        && edges::is_public(first.addr.ip())
    {
        let mut more = edges::find(host, d.url.port_or_known_default().unwrap_or(443)).await;
        // An address family that has not worked so far probably never will.
        more.retain(|a| a.is_ipv4() == first.addr.is_ipv4() && !addrs.contains(a));
        more.truncate(12);
        ctx.routes.add(more.iter().map(|&a| route(a, Via::Direct, Protocol::H1)));
        addrs.extend(more);
    }
}

async fn find_mirrors(ctx: &Ctx, d: &Discover) {
    if !d.opts.mirrors || !d.trust_mirrors {
        return;
    }
    let mut urls = d.mirrors.clone();
    urls.extend(d.found.urls.iter().cloned());
    if !urls.is_empty()
        && let Some(sha) = &d.found.sha256
    {
        ctx.sha.lock().unwrap().get_or_insert_with(|| sha.clone());
    }
    let headers = |to: &Url| {
        let mut h = ctx.sources.read().unwrap()[0].headers.clone();
        if to.origin() != d.url.origin() {
            strip_credentials(&mut h);
        }
        h
    };
    if let Some(doc) = &d.found.document
        && let Ok(p) = probe(doc, &headers(doc), 0, &[]).await
        && let Some(found) = read_metalink(p.body).await
        && found.size.is_none_or(|s| s == ctx.len)
    {
        if let Some(sha) = found.sha256 {
            ctx.sha.lock().unwrap().get_or_insert(sha);
        }
        urls.extend(found.urls);
    }
    let mut seen = vec![d.url.clone()];
    urls.retain(|u| !seen.contains(u) && { seen.push(u.clone()); true });
    urls.truncate(8);
    let public = edges::is_public(ctx.routes.first().addr.ip());
    let checks = urls.into_iter().map(|url| {
        let headers = headers(&url);
        async move {
            // Without a checksum, an unencrypted mirror could alter an encrypted download.
            if d.url.scheme() == "https" && url.scheme() != "https" && ctx.sha.lock().unwrap().is_none() {
                return;
            }
            // A public site must not make this PC send requests inside the home network.
            let Ok(addrs) = resolve(&url).await else { return };
            if public && !addrs.iter().all(|a| edges::is_public(a.ip())) {
                return;
            }
            let Ok(p) = probe(&url, &headers, 0, &[]).await else { return };
            if !p.ranges || p.len != Some(ctx.len) || !ctx.same_as_mirror(&p.tag) {
                return;
            }
            let source = {
                let mut s = ctx.sources.write().unwrap();
                s.push(Arc::new(Source { url: p.url, headers: p.headers }));
                s.len() - 1
            };
            let first = p.conn.route.addr;
            let addrs = std::iter::once(first).chain(p.addrs.into_iter().filter(|a| *a != first)).take(2);
            ctx.routes.add(addrs.map(|addr| Route { source, addr, via: Via::Direct, protocol: Protocol::H1 }));
        }
    });
    let mut checks: Vec<_> = checks.map(Box::pin).collect();
    std::future::poll_fn(|cx| {
        checks.retain_mut(|c| c.as_mut().poll(cx).is_pending());
        if checks.is_empty() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
}

/// The port in `h3=":443"; ma=86400`. Offers on other hosts are ignored.
fn h3_port(alt_svc: &str) -> Option<u16> {
    alt_svc.split(',').find_map(|s| s.trim().strip_prefix("h3=\":")?.split('"').next()?.parse().ok())
}

async fn read_metalink(mut body: Body) -> Option<mirrors::Found> {
    let read = async {
        let mut all = Vec::new();
        while let Some(part) = body.next().await {
            all.extend_from_slice(&part.ok()?);
            if all.len() > 4 << 20 {
                return None;
            }
        }
        mirrors::parse_metalink(&String::from_utf8(all).ok()?)
    };
    tokio::time::timeout(Duration::from_secs(20), read).await.ok()?
}

/// One connection's life: take a piece, download it, repeat.
async fn worker(ctx: Arc<Ctx>, first: Option<(Conn, Body, Arc<Seg>)>) {
    let mut speed = 0;
    if let Some((conn, mut body, seg)) = first {
        let _lease = Lease::first(&ctx.routes, conn.route.clone());
        let end = ctx.receive(&seg, &mut body, true, 0).await;
        if ctx.len == UNKNOWN {
            // There is no length to check against, so only a clean end counts.
            match end {
                End::Eof => ctx.stop.cancel(),
                End::Broken(e) => ctx.fail(Error::Network(e)),
                // Does nothing if the whole download is being stopped.
                End::Dropped | End::Done => ctx.fail(Error::Network("the server stopped sending".into())),
            }
            return;
        }
        speed = seg.speed();
        ctx.sched.release(&seg);
        ctx.first_alive.store(false, Relaxed);
        let whole_file_only = ctx.target.load(Relaxed) == 1 && ctx.no_ranges.load(Relaxed);
        if !matches!(end, End::Done) && (whole_file_only || ctx.once) {
            return ctx.fail(Error::Network("connection lost".into()));
        }
    }

    let mut idle: Option<(Conn, Lease)> = None;
    while !ctx.stop.is_cancelled() {
        if ctx.surplus() {
            return;
        }
        let reused = idle.is_some();
        let (mut conn, lease) = match idle.take() {
            Some((c, l)) => (Some(c), l),
            None => (None, Lease::pick(&ctx.routes)),
        };
        if conn.is_none() && !lease.proven {
            // This may take long or fail, so do not hold a piece meanwhile.
            match ctx.open(&lease).await {
                Some(Ok(c)) => conn = Some(c),
                Some(Err(e)) => {
                    ctx.refused(lease.id, e, None).await;
                    continue;
                }
                None => return,
            }
        }
        let Some(seg) = ctx.sched.next(speed, ctx.target.load(Relaxed)) else {
            idle = conn.map(|c| (c, lease));
            tokio::select! {
                _ = ctx.sched.returned.notified() => {}
                _ = ctx.pause(Duration::from_millis(40)) => {}
            }
            continue;
        };
        let mut c = match conn {
            Some(c) => c,
            None => match ctx.open(&lease).await {
                Some(Ok(c)) => c,
                Some(Err(e)) => {
                    ctx.sched.release(&seg);
                    ctx.refused(lease.id, e, None).await;
                    continue;
                }
                None => return,
            },
        };
        let source = ctx.sources.read().unwrap()[lease.route.source].clone();
        let (from, to) = (seg.start, seg.end());
        let reply = tokio::select! {
            r = c.get(&source.url, &source.headers, Some((from, Some(to)))) => r,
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
                    ctx.refused(lease.id, e, None).await;
                }
                continue;
            }
        };
        let status = reply.status.as_u16();
        let (tag, mirror) = (Tag::of(&reply.headers), lease.route.source > 0);
        let same_file = if mirror { ctx.same_as_mirror(&tag) } else { tag.compatible(&ctx.tag) };
        match status {
            // Less than asked for is fine, as the rest of the piece goes back to the others.
            206 if same_file && content_range(&reply.headers).is_some_and(|(a, b, all)| a == from && a < b && b <= to && all == Some(ctx.len)) => {}
            200 if same_file && ctx.routes.is_primary(lease.id) => {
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
                if ctx.routes.is_primary(lease.id) {
                    return ctx.fail(Error::Changed);
                }
                ctx.routes.ban(lease.id);
                continue;
            }
            s => {
                ctx.sched.release(&seg);
                let wait = retry_after(&reply.headers);
                ctx.refused(lease.id, Error::Status(s), wait).await;
                continue;
            }
        }
        if mirror {
            ctx.used_mirrors.store(true, Relaxed);
        }
        *ctx.cut_off.lock().unwrap() = None;
        ctx.routes.sample(lease.id, 0.0, 0); // It works, so more connections may use it.
        let mut body = reply.body;
        let end = ctx.receive(&seg, &mut body, false, lease.id).await;
        speed = seg.speed().max(speed / 2);
        let complete = seg.pos() == to;
        let short = content_range(&reply.headers).is_some_and(|(_, b, _)| b < to && seg.pos() == b);
        ctx.sched.release(&seg);
        if matches!(end, End::Done) && complete {
            // Reading the end marker frees the connection for another request.
            let ended = tokio::time::timeout(Duration::from_millis(50), body.next()).await;
            if matches!(ended, Ok(None)) && !ctx.routes.should_move(lease.id) && c.reusable().await {
                idle = Some((c, lease));
            }
        } else if short {
            if c.reusable().await {
                idle = Some((c, lease));
            }
        } else if matches!(end, End::Broken(_) | End::Eof) {
            ctx.pause(Duration::from_millis(100)).await;
        }
    }
    if let Some((conn, lease)) = idle
        && ctx.keep
        && lease.route.source == 0
    {
        crate::warm::keep(&ctx.sources.read().unwrap()[0].url, conn, ctx.keep_long);
    }
}

//! Torrents, from magnet links and .torrent files. Peers and web seeds are used together.
//!
//! Finished torrents are not shared any further; while downloading, pieces are, because
//! peers send more to those who give something back.
mod webseed;

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, Session, SessionOptions, torrent_from_bytes};
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;
use webseed::Layout;
use wormhole_engine::connection::header_map;
use wormhole_engine::probe::probe;
use wormhole_engine::work::Work;
use wormhole_engine::{Cause, Error, Options, Outcome, Progress, Result, RouteUse, filename, platform, writer};

/// Largest .torrent file accepted.
const MOST: usize = 32 << 20;
const FIND_PEERS: Duration = Duration::from_secs(180);

fn err(m: impl Into<String>) -> Error {
    Error::Other(m.into())
}

fn known(cause: Cause, m: &str) -> Error {
    Error::Known(cause, m.into())
}

fn library(e: impl std::fmt::Display) -> Error {
    err(format!("The torrent failed: {e:#}"))
}

/// Shared by all torrents. Keep it, because finding the first peers takes a while.
#[derive(Clone)]
pub struct Engine {
    session: Arc<Session>,
    local: bool,
}

pub struct Job {
    /// A magnet link, or the web address of a .torrent file.
    pub url: String,
    /// The .torrent file, if the user supplied it.
    pub torrent: Option<Vec<u8>>,
    pub headers: Vec<(String, String)>,
    pub dir: PathBuf,
    pub name: Option<String>,
    /// Use web servers that hold the same files.
    pub web_seeds: bool,
}

/// Name and magnet link of a .torrent file.
pub fn describe(torrent: &[u8]) -> Result<(String, String)> {
    let broken = |_| known(Cause::BadTorrent, "This is not a valid torrent file.");
    let t = torrent_from_bytes(torrent).map_err(broken)?;
    let hash = t.info_hash.as_string();
    let info = t.info.data.validate().map_err(|_| known(Cause::BadTorrent, "This is not a valid torrent file."))?;
    Ok((info.name().map_or_else(|| hash.clone(), |n| n.into_owned()), format!("magnet:?xt=urn:btih:{hash}")))
}

impl Engine {
    pub async fn start() -> Result<Self> {
        Self::open(true).await
    }

    /// Finds no peers by itself and accepts web seeds on this PC.
    pub async fn for_tests() -> Result<Self> {
        Self::open(false).await
    }

    async fn open(online: bool) -> Result<Self> {
        let options = SessionOptions {
            dht: online.then(|| DhtSessionConfig { persistence: None, ..Default::default() }),
            // Taking connections from outside would need a hole in the firewall.
            listen: None,
            disable_trackers: !online,
            disable_local_service_discovery: !online,
            client_name_and_version: Some(concat!("Wormhole ", env!("CARGO_PKG_VERSION")).into()),
            ..Default::default()
        };
        let session = Session::new_with_opts(std::env::temp_dir(), options).await.map_err(library)?;
        Ok(Self { session, local: !online })
    }

    /// Asks peers for the description that a magnet link leaves out.
    async fn describe_magnet(&self, url: &str) -> Result<(Vec<u8>, Vec<std::net::SocketAddr>)> {
        let options = AddTorrentOptions { list_only: true, ..Default::default() };
        let add = self.session.add_torrent(AddTorrent::from_url(url), Some(options));
        let found = tokio::time::timeout(FIND_PEERS, add).await;
        match found.map_err(|_| known(Cause::NoPeers, "Nobody is sharing this torrent right now."))?.map_err(library)? {
            AddTorrentResponse::ListOnly(l) => Ok((l.torrent_bytes.to_vec(), l.seen_peers)),
            _ => Err(err("This torrent is already being downloaded.")),
        }
    }

    pub async fn download(
        &self,
        job: Job,
        opts: Options,
        cancel: CancellationToken,
        progress: watch::Sender<Progress>,
    ) -> Result<Outcome> {
        let started = Instant::now();
        let _awake = platform::KeepAwake::new();
        let url = Url::parse(&job.url).map_err(|e| Error::Url(e.to_string()))?;
        let saved = Work::find(&job.dir, &job.url).and_then(|w| fs::read(w.folder.join("source.torrent")).ok());
        let describe = async {
            if let Some(t) = saved.or(job.torrent) {
                return Ok((t, vec![]));
            }
            if url.scheme() == "magnet" {
                return self.describe_magnet(&job.url).await;
            }
            let mut p = probe(&url, &header_map(&job.headers), 0, &opts.proxies).await?;
            let mut all = Vec::new();
            while let Some(part) = p.body.next().await {
                all.extend_from_slice(&part.map_err(Error::Network)?);
                if all.len() > MOST {
                    return Err(known(Cause::BadTorrent, "This is not a valid torrent file."));
                }
            }
            Ok((all, vec![]))
        };
        let (torrent, mut peers) = tokio::select! {
            d = describe => d?,
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        };

        let parsed = torrent_from_bytes(&torrent).map_err(|_| known(Cause::BadTorrent, "This is not a valid torrent file."))?;
        let hash = parsed.info_hash;
        let single = parsed.info.data.files.is_none();
        let info = parsed.info.data.validate().map_err(library)?;
        let name = info.name().map_or_else(|| hash.as_string(), |n| n.into_owned());
        let files = info.iter_file_details().map(|f| ((!f.attrs().padding).then(|| f.filename.to_vec()), f.len));
        let layout = Layout {
            hash: hash.0,
            name: name.clone(),
            piece: info.lengths().default_piece_length().into(),
            total: info.lengths().total_length(),
            files: files.collect(),
            single,
        };
        let total = layout.total;

        let work = Work::open(&job.dir, &job.url, job.name.as_deref().unwrap_or(&name))?;
        fs::write(work.folder.join("source.torrent"), &torrent)?;
        let data = work.folder.join("data");
        let fresh = !data.exists();
        if let Some(free) = writer::free_space(&job.dir).filter(|free| fresh && *free < total) {
            work.remove();
            return Err(Error::NoSpace { need: total, free });
        }

        let mut web = webseed::listed(&torrent);
        web.extend(url.query_pairs().filter(|(k, _)| url.scheme() == "magnet" && k == "ws").map(|(_, v)| v.into_owned()));
        web.sort();
        web.dedup();
        web.truncate(8);
        let (layout, from_web) = (Arc::new(layout), Arc::new(AtomicU64::new(0)));
        let mut servers = JoinSet::new(); // Dropping this stops them.
        for w in web.iter().filter(|_| job.web_seeds) {
            if let Ok(w) = Url::parse(w)
                && matches!(w.scheme(), "http" | "https")
            {
                peers.extend(webseed::start(&w, layout.clone(), from_web.clone(), self.local, &mut servers).await?);
            }
        }

        let options = AddTorrentOptions {
            overwrite: true, // Continue with what is there; it is checked first.
            output_folder: Some(data.to_string_lossy().into_owned()),
            initial_peers: Some(peers),
            peer_limit: Some(500),
            ..Default::default()
        };
        let added = self.session.add_torrent(AddTorrent::from_bytes(torrent), Some(options)).await.map_err(library)?;
        let AddTorrentResponse::Added(id, handle) = added else {
            return Err(err("This torrent is already being downloaded."));
        };
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        let (mut resumed_from, mut peak, mut received, mut rate) = (None, 0, 0, 0);
        let mut routes = Vec::new();
        let mut last: Option<(Instant, u64, u64)> = None;
        let result = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break Err(Error::Cancelled),
                _ = ticker.tick() => {}
            }
            if opts.limiter.rate() != rate {
                rate = opts.limiter.rate();
                let limit = NonZeroU32::new(rate.min(u32::MAX.into()) as u32);
                self.session.ratelimits.set_download_bps(limit);
            }
            let s = handle.stats();
            if let Some(e) = s.error {
                break Err(library(e));
            }
            let live = s.live.as_ref();
            if live.is_some() {
                resumed_from.get_or_insert(s.progress_bytes);
            }
            let connections = live.map_or(0, |l| l.snapshot.peer_stats.live as usize);
            peak = peak.max(connections);
            received = live.map_or(received, |l| l.snapshot.fetched_bytes);
            let served = from_web.load(Relaxed).min(received);
            let others = received - served;
            let speed = |now: u64, before: u64, at: Instant| ((now.saturating_sub(before)) as f64 / at.elapsed().as_secs_f64().max(0.1)) as u64;
            let speeds = last.map_or((0, 0), |(at, o, w)| (speed(others, o, at), speed(served, w, at)));
            last = Some((Instant::now(), others, served));
            routes = vec![RouteUse { label: "Peers".into(), bytes: others, speed: speeds.0 }];
            if !servers.is_empty() {
                routes.push(RouteUse { label: "Web servers".into(), bytes: served, speed: speeds.1 });
            }
            progress.send_replace(Progress {
                name: work.name.clone(),
                total: Some(total),
                done: s.progress_bytes,
                received,
                connections,
                routes: routes.clone(),
                ..Default::default()
            });
            if s.finished {
                break Ok(());
            }
        };
        // Also closes the files, so that they can be moved.
        let closed = self.session.delete(id.into(), false).await.map_err(library);
        drop(handle);
        result?;
        closed?;

        let from = if single { only_file(&data)? } else { data };
        let dir = job.dir.clone();
        let path = tokio::task::spawn_blocking(move || {
            let path = filename::place(&from, &dir, &work.name)?;
            mark(&path, &url);
            work.remove();
            Ok::<_, std::io::Error>(path)
        })
        .await
        .map_err(library)??;
        Ok(Outcome {
            path,
            bytes: total,
            received,
            elapsed: started.elapsed(),
            resumed_from: resumed_from.unwrap_or(0),
            peak_connections: peak,
            etag: None,
            copied: false,
            routes,
            extra: vec![],
            note: None,
        })
    }
}

fn only_file(dir: &Path) -> Result<PathBuf> {
    fs::read_dir(dir)?.flatten().map(|e| e.path()).find(|p| p.is_file()).ok_or_else(|| err("The torrent contains no file."))
}

/// Marks every file as coming from the internet.
fn mark(path: &Path, url: &Url) {
    if path.is_dir() {
        for e in fs::read_dir(path).into_iter().flatten().flatten() {
            mark(&e.path(), url);
        }
    } else {
        platform::mark_of_the_web(path, url);
    }
}

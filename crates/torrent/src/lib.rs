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
    /// How long to go on without anybody who shares the torrent.
    patience: Duration,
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

const NEW_FORMAT: &str = "It only has the new format (version 2), which Wormhole does not support yet. Many sites also offer a \"hybrid\" or \"v1\" version.";

/// Brings a magnet link into the form that the rest of Wormhole expects: the hash first, as 40
/// hexadecimal digits. Links in the wild have it anywhere, and sometimes in base 32.
pub fn normalise(magnet: &str) -> Result<String> {
    let url = Url::parse(magnet).map_err(|e| Error::Url(e.to_string()))?;
    let topics: Vec<_> = url.query_pairs().filter(|(k, _)| k == "xt" || k.starts_with("xt.")).map(|(_, v)| v.into_owned()).collect();
    let part = |kind: &str| topics.iter().find_map(|t| t.get(..kind.len()).filter(|k| k.eq_ignore_ascii_case(kind)).map(|_| &t[kind.len()..]));
    let Some(hash) = part("urn:btih:") else {
        let why = if part("urn:btmh:").is_some() { NEW_FORMAT } else { "This magnet link names no torrent." };
        return Err(known(Cause::BadTorrent, why));
    };
    let hash = match hash.len() {
        40 if hash.bytes().all(|b| b.is_ascii_hexdigit()) => hash.to_ascii_lowercase(),
        32 => base32(hash).ok_or_else(|| known(Cause::BadTorrent, "This magnet link is damaged."))?,
        _ => return Err(known(Cause::BadTorrent, "This magnet link is damaged.")),
    };
    // The rest stays exactly as it was.
    let rest = url.query().unwrap_or_default().split('&').filter(|p| !p.is_empty() && !p.starts_with("xt=") && !p.starts_with("xt."));
    Ok(rest.fold(format!("magnet:?xt=urn:btih:{hash}"), |all, p| all + "&" + p))
}

/// 32 characters with 5 bits each, as hexadecimal digits.
fn base32(text: &str) -> Option<String> {
    let bits = text.bytes().try_fold(String::new(), |all, b| {
        let n = match b.to_ascii_uppercase() {
            b @ b'A'..=b'Z' => b - b'A',
            b @ b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        Some(all + &format!("{n:05b}"))
    })?;
    bits.as_bytes().chunks(4).map(|c| u32::from_str_radix(std::str::from_utf8(c).ok()?, 2).ok().and_then(|n| char::from_digit(n, 16))).collect()
}

/// Why a file cannot be read as a torrent.
fn unusable(torrent: &[u8]) -> Error {
    let has = |what: &[u8]| torrent.windows(what.len()).any(|w| w == what);
    let new = has(b"12:meta versioni2e") && !has(b"6:pieces");
    known(Cause::BadTorrent, if new { NEW_FORMAT } else { "This is not a valid torrent file." })
}

/// Name and magnet link of a .torrent file.
pub fn describe(torrent: &[u8]) -> Result<(String, String)> {
    let t = torrent_from_bytes(torrent).map_err(|_| unusable(torrent))?;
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
        Ok(Self { session, local: !online, patience: if online { FIND_PEERS } else { Duration::from_secs(8) } })
    }

    /// Asks peers for the description that a magnet link leaves out.
    async fn describe_magnet(&self, url: &str) -> Result<(Vec<u8>, Vec<std::net::SocketAddr>)> {
        let options = AddTorrentOptions { list_only: true, ..Default::default() };
        let add = self.session.add_torrent(AddTorrent::from_url(url), Some(options));
        let found = tokio::time::timeout(self.patience, add).await;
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

        let parsed = torrent_from_bytes(&torrent).map_err(|_| unusable(&torrent))?;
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
        // When somebody was last there, or something arrived.
        let mut company = (Instant::now(), 0);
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
            if connections > 0 || s.progress_bytes != company.1 || live.is_none() {
                company = (Instant::now(), s.progress_bytes);
            } else if company.0.elapsed() > self.patience && !s.finished {
                break Err(known(Cause::NoPeers, "Nobody is sharing this torrent right now."));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_links_take_many_forms() {
        let hash = "c12fe1c06bba254a9dc9f519b335aa7c1367a88a";
        let want = format!("magnet:?xt=urn:btih:{hash}");
        assert_eq!(normalise(&want).unwrap(), want);
        assert_eq!(normalise(&format!("magnet:?dn=A+b&tr=http%3A%2F%2Ft%2Fa&xt=urn:btih:{}", hash.to_uppercase())).unwrap(), format!("{want}&dn=A+b&tr=http%3A%2F%2Ft%2Fa"));
        assert_eq!(normalise("magnet:?xt=urn:btih:YEX6DQDLXISUVHOJ6UM3GNNKPQJWPKEK").unwrap(), want);
        // Hybrid torrents have both hashes.
        assert_eq!(normalise(&format!("magnet:?xt=urn:btmh:1220{0}&xt=urn:btih:{hash}", "ab".repeat(32))).unwrap(), want);
        let why = |m: &str| normalise(m).unwrap_err().to_string();
        assert!(why(&format!("magnet:?xt=urn:btmh:1220{}", "ab".repeat(32))).contains("version 2"));
        assert!(why("magnet:?xt=urn:btih:123").contains("damaged") && why("magnet:?dn=x").contains("no torrent"));
    }

    #[test]
    fn torrents_of_the_new_format_are_told_apart() {
        assert!(unusable(b"d4:infod9:file tree0:12:meta versioni2eee").to_string().contains("version 2"));
        assert!(unusable(b"<html>").to_string().contains("not a valid"));
    }
}

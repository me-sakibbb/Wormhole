//! Wormhole's HTTP download engine.
pub mod connection;
pub mod controller;
mod download;
pub mod edges;
pub mod error;
pub mod filename;
mod ftp;
pub mod hasher;
pub mod hosts;
pub mod identify;
mod jar;
pub mod journal;
pub mod limiter;
pub mod log;
pub mod mirrors;
pub mod nic;
pub mod platform;
pub mod probe;
pub mod rangeset;
pub mod route;
pub mod sched;
mod sysproxy;
pub mod trace;
pub mod warm;
pub mod work;
pub mod writer;

pub use download::{Outcome, Piece, Progress, RouteUse, download};
pub use error::{Cause, Error, Result};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Request {
    pub url: String,
    /// Extra headers, such as cookies captured from the browser.
    pub headers: Vec<(String, String)>,
    pub dir: PathBuf,
    /// Overrides the server's file name.
    pub name: Option<String>,
    pub sha256: Option<String>,
    /// An earlier download of the same address, copied if the server's file is unchanged.
    pub existing: Option<Existing>,
    /// Other addresses of the same file. Used only if a checksum or strong ETag proves it.
    pub mirrors: Vec<String>,
    /// Recognises an unfinished download whose address changes every time. Default: the address.
    pub key: Option<String>,
    /// Ask for the file by sending this. It is sent only once, whatever happens.
    pub form: Option<Form>,
}

/// What a form on a web page sends.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Form {
    pub mime: String,
    pub data: Vec<u8>,
}

impl Request {
    pub(crate) fn key(&self) -> &str {
        self.key.as_deref().unwrap_or(&self.url)
    }
}

#[derive(Debug, Clone)]
pub struct Existing {
    pub path: PathBuf,
    pub len: u64,
    pub etag: String,
}

/// The most connections unless somebody chooses another number.
pub const NORMAL_MAX: usize = 128;

/// Each speed technique has its own switch so it can be benchmarked alone.
#[derive(Debug, Clone)]
pub struct Options {
    pub start_connections: usize,
    pub max_connections: usize,
    /// Tune the connection count while downloading.
    pub adaptive: bool,
    /// Open all connections as soon as short readings show that the site limits each of them.
    pub quick_climb: bool,
    /// Take a larger first step on a line that has already proved fast.
    pub big_step: bool,
    /// Begin with eight times the connections on servers that are near but slow to reply.
    pub bold_start: bool,
    /// Use every address the server name resolves to.
    pub all_addresses: bool,
    /// Ask public DNS services for more of the site's servers (https only).
    pub edges: bool,
    /// Use mirrors announced by the server.
    pub mirrors: bool,
    /// Try HTTP/2, and HTTP/3 where the server offers it, against HTTP/1.1.
    pub race_protocols: bool,
    /// Also send through every other connected network adapter.
    pub bond: bool,
    /// `http://` or `socks5://` proxies to use as extra routes.
    pub proxies: Vec<Arc<url::Url>>,
    pub steal: bool,
    pub hedge: bool,
    pub recycle: bool,
    /// Avoid fetching anything twice while the user's own line is the limit.
    pub thrifty: bool,
    /// Share the work in finer pieces, measured by what a request costs on this server.
    pub fine_pieces: bool,
    /// Largest single range request.
    pub max_chunk: u64,
    /// Apply `max_chunk` to the very first request too, for sites that slow down large ones.
    /// Off by default, because some servers only support open-ended ranges.
    pub bounded_start: bool,
    /// Start on a connection that `warm::warm` opened earlier, if there is one.
    pub warm: bool,
    /// Open the other starting connections while the first request waits for its answer.
    pub preconnect: bool,
    /// Leave a few connections open for the next download from the same site. Needs `preconnect`.
    pub keep_connections: bool,
    /// Leave them open for minutes instead of less than one.
    pub keep_long: bool,
    /// Go up to twice `NORMAL_MAX` where the site limits each connection, if the rest would still
    /// take this many seconds. Any other `max_connections` was chosen by somebody and is kept.
    pub crowd_from: Option<f64>,
    /// Bytes of RAM for data waiting to be written.
    pub memory: usize,
    pub writer_threads: usize,
    /// Bypass the Windows file cache.
    pub unbuffered: bool,
    /// Files up to this size use the cache all the same, if they fit in a quarter of the free
    /// memory. With 0, nothing uses it, not even through `mapped`. They are complete before a slow disk has caught up.
    pub cached_up_to: u64,
    /// Fill cached files through mapped memory. Windows slows ordinary writes down once much is
    /// waiting for the disk.
    pub mapped: bool,
    /// Files of any size that fit in this part of the free memory are mapped. Bigger ones gain
    /// nothing: once the memory is full, everything waits for the disk.
    pub cached_share: f64,
    /// Make cached files sparse too, so that Windows need not fill the gaps with zeros.
    pub sparse_cached: bool,
    /// Hand over the file before its sparse mark is removed, which waits for the disk.
    pub unmark_later: bool,
    /// Ask Windows to keep cached files in memory until they are complete. Otherwise the start of
    /// the file is being written to disk at the end, and even renaming it has to wait.
    pub write_later: bool,
    /// Rename the finished file through a handle opened at the start. While Windows writes a file
    /// to disk, opening and closing it take long. No gain once `write_later` was there.
    pub quick_finish: bool,
    /// Load the certificates while the server is being looked up.
    pub early_tls: bool,
    pub remember_hosts: bool,
    /// Give up at once if the server refuses before any data arrives.
    pub fail_fast: bool,
    /// Look out for sites that allow only a few requests per link.
    pub heed_limits: bool,
    /// Stop with `Error::LeadsTo` if the address leads to a playlist, torrent or web page.
    pub identify: bool,
    /// Shared by every download that should count towards one limit.
    pub limiter: Arc<limiter::Limiter>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            start_connections: 16,
            max_connections: NORMAL_MAX,
            adaptive: true,
            quick_climb: true,
            big_step: false,
            bold_start: true,
            all_addresses: true,
            edges: false,
            mirrors: true,
            race_protocols: false,
            bond: false,
            proxies: vec![],
            steal: true,
            hedge: true,
            recycle: true,
            thrifty: true,
            fine_pieces: true,
            max_chunk: 256 << 20,
            bounded_start: false,
            warm: true,
            preconnect: true,
            keep_connections: true,
            keep_long: true,
            crowd_from: Some(0.5),
            memory: 512 << 20,
            writer_threads: 4,
            unbuffered: true,
            cached_up_to: 4 << 30,
            mapped: true,
            cached_share: 0.75,
            sparse_cached: true,
            unmark_later: true,
            quick_finish: false,
            write_later: true,
            early_tls: true,
            remember_hosts: true,
            fail_fast: false,
            heed_limits: true,
            identify: false,
            limiter: Default::default(),
        }
    }
}

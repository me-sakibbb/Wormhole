//! Web seeds (BEP 19): ordinary web servers that hold a torrent's files.
//!
//! The torrent library cannot use them, so each one is presented to it as a few peers on
//! this PC. They speak just enough of the peer protocol to answer requests with data
//! fetched over HTTP. The library checks every piece against the torrent, as with any peer.
use bytes::Bytes;
use hyper::header::{HeaderMap, LOCATION};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OnceCell, Semaphore};
use tokio::task::JoinSet;
use url::Url;
use wormhole_engine::connection::{Conn, header_map, resolve};
use wormhole_engine::edges::is_public;
use wormhole_engine::probe::{content_range, text};
use wormhole_engine::route::{Protocol, Route, Via};

/// Peers shown to the library for each web seed. It asks each for a few pieces at a time.
const PEERS: usize = 8;
const CONNECTIONS: usize = 32;
/// Pieces remembered per peer; blocks of one piece are asked for one by one.
const PIECES: usize = 16;
const BLOCK: u32 = 128 << 10;
const STALL: Duration = Duration::from_secs(20);

/// What a web seed has to know about the torrent.
pub struct Layout {
    pub hash: [u8; 20],
    pub name: String,
    pub piece: u64,
    pub total: u64,
    /// Path and length; no path for padding, which is all zeros.
    pub files: Vec<(Option<Vec<String>>, u64)>,
    /// One file without a folder around it.
    pub single: bool,
}

struct Seed {
    layout: Arc<Layout>,
    /// The address of each file.
    urls: Vec<Option<Url>>,
    headers: HeaderMap,
    idle: Mutex<Vec<(String, Conn)>>,
    addresses: tokio::sync::Mutex<HashMap<String, Vec<SocketAddr>>>,
    limit: Semaphore,
    /// The server does not have the files.
    useless: AtomicBool,
    received: Arc<AtomicU64>,
    /// Local servers are only for tests.
    local: bool,
}

fn bad(m: impl Into<String>) -> io::Error {
    io::Error::other(m.into())
}

fn file_url(base: &Url, layout: &Layout, path: &[String]) -> Option<Url> {
    let mut url = base.clone();
    if layout.single && !base.path().ends_with('/') {
        return Some(url);
    }
    let mut parts = url.path_segments_mut().ok()?;
    parts.pop_if_empty().push(&layout.name);
    if !layout.single {
        parts.extend(path);
    }
    drop(parts);
    Some(url)
}

impl Seed {
    async fn addresses(&self, url: &Url) -> io::Result<Vec<SocketAddr>> {
        let mut known = self.addresses.lock().await;
        let site = url.origin().ascii_serialization();
        if let Some(a) = known.get(&site) {
            return Ok(a.clone());
        }
        let found = resolve(url).await.map_err(|e| bad(e.to_string()))?;
        // A torrent must not make this PC send requests inside the home network.
        if !self.local && !found.iter().all(|a| is_public(a.ip())) {
            self.useless.store(true, Relaxed);
            return Err(bad("not a public address"));
        }
        known.insert(site, found.clone());
        Ok(found)
    }

    async fn get(&self, url: &Url, from: u64, to: u64, out: &mut Vec<u8>) -> io::Result<()> {
        let fail = |e: wormhole_engine::Error| bad(e.to_string());
        let mut url = url.clone();
        for _ in 0..8 {
            let site = url.origin().ascii_serialization();
            let idle = {
                let mut all = self.idle.lock().unwrap();
                all.iter().rposition(|(s, _)| *s == site).map(|i| all.remove(i).1)
            };
            let idle = match idle {
                Some(mut c) => c.reusable().await.then_some(c),
                None => None,
            };
            let mut conn = match idle {
                Some(c) => c,
                None => {
                    let route = |addr| Route { source: 0, addr, via: Via::Direct, protocol: Protocol::H1 };
                    let routes = self.addresses(&url).await?.into_iter().map(route).collect();
                    Conn::open_any(&url, routes).await.map_err(fail)?
                }
            };
            let mut reply = conn.get(&url, &self.headers, Some((from, Some(to)))).await.map_err(fail)?;
            match reply.status.as_u16() {
                301 | 302 | 303 | 307 | 308 => {
                    url = url.join(&text(&reply.headers, LOCATION).unwrap_or_default()).map_err(|e| bad(e.to_string()))?;
                    continue;
                }
                206 if content_range(&reply.headers).is_some_and(|r| (r.0, r.1) == (from, to)) => {}
                n => {
                    if n < 500 && !matches!(n, 408 | 429) {
                        self.useless.store(true, Relaxed);
                    }
                    return Err(bad(format!("HTTP {n}")));
                }
            }
            let start = out.len();
            while let Some(part) = tokio::time::timeout(STALL, reply.body.next()).await? {
                let part = part.map_err(bad)?;
                self.received.fetch_add(part.len() as u64, Relaxed);
                out.extend_from_slice(&part);
            }
            if (out.len() - start) as u64 != to - from {
                out.truncate(start);
                return Err(bad("cut off"));
            }
            self.idle.lock().unwrap().push((site, conn));
            return Ok(());
        }
        Err(bad("too many redirects"))
    }

    async fn piece(&self, index: u32) -> io::Result<Bytes> {
        let _turn = self.limit.acquire().await.map_err(|e| bad(e.to_string()))?;
        let from = index as u64 * self.layout.piece;
        let to = (from + self.layout.piece).min(self.layout.total);
        let mut data = Vec::with_capacity(to.saturating_sub(from) as usize);
        let mut start = 0;
        for ((_, len), url) in self.layout.files.iter().zip(&self.urls) {
            let end = start + len;
            let (a, b) = (from.max(start), to.min(end));
            if a < b {
                match url {
                    None => data.resize(data.len() + (b - a) as usize, 0),
                    Some(url) => {
                        let mut tries = 0;
                        while let Err(e) = self.get(url, a - start, b - start, &mut data).await {
                            tries += 1;
                            if tries == 4 || self.useless.load(Relaxed) {
                                return Err(e);
                            }
                            tokio::time::sleep(Duration::from_millis(250 << tries)).await;
                        }
                    }
                }
            }
            start = end;
        }
        Ok(data.into())
    }
}

/// Starts the stand-in peers and returns their addresses. They stop when `tasks` is dropped.
pub async fn start(base: &Url, layout: Arc<Layout>, received: Arc<AtomicU64>, local: bool, tasks: &mut JoinSet<()>) -> io::Result<Vec<SocketAddr>> {
    let urls = layout.files.iter().map(|(path, _)| file_url(base, &layout, path.as_ref()?)).collect();
    let seed = Arc::new(Seed {
        layout,
        urls,
        headers: header_map(&[]),
        idle: Mutex::default(),
        addresses: Default::default(),
        limit: Semaphore::new(CONNECTIONS),
        useless: AtomicBool::new(false),
        received,
        local,
    });
    let mut out = Vec::new();
    for n in 0..PEERS {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        out.push(listener.local_addr()?);
        let seed = seed.clone();
        tasks.spawn(async move {
            while !seed.useless.load(Relaxed) {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let _ = serve(&seed, tcp, n as u8).await;
            }
        });
    }
    Ok(out)
}

async fn serve(seed: &Arc<Seed>, tcp: TcpStream, n: u8) -> io::Result<()> {
    tcp.set_nodelay(true)?;
    let (mut from, mut to) = tcp.into_split();
    let mut hello = [0; 68];
    from.read_exact(&mut hello).await?;
    let layout = &seed.layout;
    if &hello[..20] != b"\x13BitTorrent protocol" || hello[28..48] != layout.hash {
        return Err(bad("not our torrent"));
    }
    // No extensions, and an identity that differs between peers.
    hello[20..28].fill(0);
    hello[48..].copy_from_slice(b"-WH0100-webseed-----");
    hello[67] = b'0' + n;
    let letter = |n: usize| (n % 26) as u8 + b'a';
    let place = Arc::as_ptr(seed) as usize;
    hello[64..67].copy_from_slice(&[letter(place >> 4), letter(place >> 10), letter(place >> 16)]);
    let pieces = layout.total.div_ceil(layout.piece) as usize;
    let mut have = vec![0xff; pieces.div_ceil(8)];
    if !pieces.is_multiple_of(8) {
        *have.last_mut().unwrap() = 0xff << (8 - pieces % 8);
    }
    let mut out = hello.to_vec();
    out.extend_from_slice(&(have.len() as u32 + 1).to_be_bytes());
    out.push(5); // Which pieces we have: all of them
    out.extend_from_slice(&have);
    out.extend_from_slice(&[0, 0, 0, 1, 1]); // Unchoke
    to.write_all(&out).await?;

    let to = Arc::new(tokio::sync::Mutex::new(to));
    let mut recent: VecDeque<(u32, Arc<OnceCell<Bytes>>)> = VecDeque::new();
    let mut jobs: JoinSet<io::Result<()>> = JoinSet::new();
    loop {
        let len = tokio::select! {
            len = from.read_u32() => len?,
            Some(done) = jobs.join_next() => {
                done.map_err(|e| bad(e.to_string()))??;
                continue;
            }
        };
        if len == 0 {
            continue; // Keep-alive
        }
        if len > 1 << 20 {
            return Err(bad("message too long"));
        }
        let mut message = vec![0; len as usize];
        from.read_exact(&mut message).await?;
        if message[0] != 6 || len != 13 {
            continue; // Only requests need an answer.
        }
        let word = |i: usize| u32::from_be_bytes(message[i..i + 4].try_into().unwrap());
        let (index, begin, size) = (word(1), word(5), word(9));
        if index as usize >= pieces || size > BLOCK {
            return Err(bad("invalid request"));
        }
        let cell = match recent.iter().find(|(i, _)| *i == index) {
            Some((_, c)) => c.clone(),
            None => {
                let c = Arc::new(OnceCell::new());
                recent.push_back((index, c.clone()));
                if recent.len() > PIECES {
                    recent.pop_front();
                }
                c
            }
        };
        jobs.spawn(answer(seed.clone(), cell, to.clone(), (index, begin, size)));
    }
}

async fn answer(
    seed: Arc<Seed>,
    cell: Arc<OnceCell<Bytes>>,
    to: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    (index, begin, size): (u32, u32, u32),
) -> io::Result<()> {
    let piece = cell.get_or_try_init(|| seed.piece(index)).await?;
    let block = piece.get(begin as usize..begin as usize + size as usize).ok_or_else(|| bad("invalid request"))?;
    let mut out = Vec::with_capacity(13 + block.len());
    out.extend_from_slice(&(9 + size).to_be_bytes());
    out.push(7);
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&begin.to_be_bytes());
    out.extend_from_slice(block);
    to.lock().await.write_all(&out).await
}

/// The web seeds listed in a .torrent file (`url-list`: one address or several).
pub fn listed(torrent: &[u8]) -> Vec<String> {
    /// Returns the position after the value at `at`.
    fn skip(b: &[u8], at: usize, depth: usize) -> Option<usize> {
        match *b.get(at)? {
            b'i' => Some(at + b[at..].iter().position(|c| *c == b'e')? + 1),
            b'l' | b'd' if depth < 32 => {
                let mut at = at + 1;
                while *b.get(at)? != b'e' {
                    at = skip(b, at, depth + 1)?;
                }
                Some(at + 1)
            }
            _ => string(b, at).map(|(_, end)| end),
        }
    }
    fn string(b: &[u8], at: usize) -> Option<(&[u8], usize)> {
        let colon = at + b.get(at..)?.iter().take(12).position(|c| *c == b':')?;
        let len: usize = std::str::from_utf8(&b[at..colon]).ok()?.parse().ok()?;
        let end = colon.checked_add(1)?.checked_add(len)?;
        Some((b.get(colon + 1..end)?, end))
    }
    fn find(b: &[u8]) -> Option<Vec<String>> {
        let text = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
        let mut at = 1;
        while *b.get(at)? != b'e' {
            let (key, value) = string(b, at)?;
            if key == b"url-list" {
                if b.get(value)? != &b'l' {
                    return Some(vec![text(string(b, value)?.0)]);
                }
                let (mut out, mut at) = (vec![], value + 1);
                while *b.get(at)? != b'e' {
                    let (s, end) = string(b, at)?;
                    out.push(text(s));
                    at = end;
                }
                return Some(out);
            }
            at = skip(b, value, 0)?;
        }
        None
    }
    find(torrent).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_listed_web_seeds() {
        assert_eq!(listed(b"d4:infod5:filesld1:ai-5eeee8:url-listl3:abc2:deee"), ["abc", "de"]);
        assert_eq!(listed(b"d1:ai1e8:url-list3:abce"), ["abc"]);
        for broken in [&b""[..], b"d", b"d8:url-list", b"d8:url-list99999999999999999999:x", b"d1:a", b"dlllll"] {
            assert!(listed(broken).is_empty());
        }
    }

    #[test]
    fn builds_file_addresses() {
        let layout = |single| Layout { hash: [0; 20], name: "My film".into(), piece: 1, total: 1, files: vec![], single };
        let url = |base: &str, single| file_url(&Url::parse(base).unwrap(), &layout(single), &["a b".into(), "c.txt".into()]).unwrap().to_string();
        assert_eq!(url("http://x/f.iso", true), "http://x/f.iso");
        assert_eq!(url("http://x/dir/", true), "http://x/dir/My%20film");
        assert_eq!(url("http://x/dir", false), "http://x/dir/My%20film/a%20b/c.txt");
    }
}

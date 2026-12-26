//! An HTTP server that misbehaves on request. Every scenario is set in the query:
//!   size=N       file length            cap=N       bytes/s per connection
//!   total=N      bytes/s for everyone   latency=MS  delay before each reply
//!   maxconn=N    429 beyond N at once   reset=N     drop after about N bytes
//!   norange      ignore Range           lie         206 only for "bytes=N-"
//!   chunked      hide the length        change=N    new version after N requests
//!   slow=N       every Nth connection runs at a tenth of the cap
//!   expire=N     403 after N requests, until the path is requested via /fresh
//!   uses=N       403 for good after N requests, counted per path
//!   redirect     302 to the real file   notag       send no ETag
//!   data=N       contents of version N, without admitting it in the ETag
//!   link=PORT    announce a mirror on that port in a Link header
//! `start_dir` serves real files instead; its query applies to every request.
//! Paths ending in .meta4 return a Metalink file: ports=A,B  size=N  sha=HEX
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Default)]
pub struct Stats {
    pub requests: AtomicUsize,
    pub connections: AtomicUsize,
    pub active: AtomicUsize,
    pub peak: AtomicUsize,
    pub refused: AtomicUsize,
    pub sent: AtomicU64,
    /// Requests per path, for `uses`.
    pub uses: Mutex<HashMap<String, u64>>,
    /// Raw request heads, for checking headers.
    pub heads: Mutex<Vec<String>>,
}

pub struct Server {
    pub addr: SocketAddr,
    pub stats: Arc<Stats>,
}

/// The byte at each offset depends only on the offset and version.
pub fn fill(buf: &mut [u8], offset: u64, version: u64) {
    let word = |i: u64| {
        let mut z = i.wrapping_add(version << 48).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (z ^ (z >> 27)).to_le_bytes()
    };
    let (mut at, mut i) = (offset, 0);
    while i < buf.len() {
        let skip = (at % 8) as usize;
        let n = (8 - skip).min(buf.len() - i);
        buf[i..i + n].copy_from_slice(&word(at / 8)[skip..skip + n]);
        i += n;
        at += n as u64;
    }
}

struct Active<'a>(&'a Stats);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, SeqCst);
    }
}

/// A folder to serve, and the scenario to add to every request.
#[derive(Clone)]
struct Site(Arc<(PathBuf, String)>);

pub async fn start(addr: &str) -> std::io::Result<Server> {
    run(addr, None).await
}

pub async fn start_dir(addr: &str, dir: &Path, query: &str) -> std::io::Result<Server> {
    run(addr, Some(Site(Arc::new((dir.into(), query.into()))))).await
}

async fn run(addr: &str, site: Option<Site>) -> std::io::Result<Server> {
    let listener = TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    let stats = Arc::new(Stats::default());
    let shared = stats.clone();
    let total = Arc::new(Mutex::new((Instant::now(), 0f64)));
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (stats, total, site) = (shared.clone(), total.clone(), site.clone());
            let id = stats.connections.fetch_add(1, SeqCst) + 1;
            tokio::spawn(async move {
                let _ = serve(tcp, &stats, &total, id, site).await;
            });
        }
    });
    Ok(Server { addr, stats })
}

async fn serve(
    mut tcp: TcpStream,
    stats: &Stats,
    total: &Mutex<(Instant, f64)>,
    id: usize,
    site: Option<Site>,
) -> std::io::Result<()> {
    tcp.set_nodelay(true)?;
    let mut inbox = Vec::new();
    loop {
        let head_end = loop {
            if let Some(i) = inbox.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if tcp.read_buf(&mut inbox).await? == 0 {
                return Ok(());
            }
        };
        let head = String::from_utf8_lossy(&inbox[..head_end]).into_owned();
        inbox.drain(..head_end);
        stats.heads.lock().unwrap().push(head.clone());
        let target = head.split(' ').nth(1).unwrap_or("/").to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let joined = site.as_ref().map(|s| format!("{}&{query}", s.0.1));
        let query = joined.as_deref().unwrap_or(query);
        let file = match &site {
            Some(s) => match std::fs::read(s.0.0.join(path.trim_start_matches('/'))) {
                Ok(f) => Some(f),
                Err(_) => {
                    tcp.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await?;
                    continue;
                }
            },
            None => None,
        };
        let q: HashMap<&str, &str> = query.split('&').map(|p| p.split_once('=').unwrap_or((p, ""))).collect();
        let num = |k: &str| q.get(k).and_then(|v| v.parse::<u64>().ok());
        let count = stats.requests.fetch_add(1, SeqCst) as u64 + 1;

        if let Some(ms) = num("latency") {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if q.contains_key("redirect") {
            let query = query.replace("redirect", "x");
            // "localhost" and "127.0.0.1" are different sites to a client.
            let port = tcp.local_addr()?.port();
            let r = format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}{path}?{query}\r\nContent-Length: 0\r\n\r\n");
            tcp.write_all(r.as_bytes()).await?;
            continue;
        }
        if path.ends_with(".meta4") {
            let get = |k: &str| q.get(k).copied().unwrap_or_default();
            let urls: String = get("ports")
                .split(',')
                .map(|p| format!("<url>http://127.0.0.1:{p}/m.bin?size={}&amp;{}</url>", get("size"), get("with").replace('.', "=")))
                .collect();
            let body = format!(
                r#"<metalink xmlns="urn:ietf:params:xml:ns:metalink"><file name="meta.bin"><size>{}</size><hash type="sha-256">{}</hash>{urls}</file></metalink>"#,
                get("size"),
                get("sha")
            );
            let r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/metalink4+xml\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            tcp.write_all(r.as_bytes()).await?;
            continue;
        }
        let active = stats.active.fetch_add(1, SeqCst) + 1;
        let _guard = Active(stats);
        let used_up = num("uses").is_some_and(|n| {
            let mut uses = stats.uses.lock().unwrap();
            let used = uses.entry(path.to_string()).or_default();
            *used += 1;
            *used > n
        });
        let refusal = if num("maxconn").is_some_and(|m| active as u64 > m) {
            Some("429 Too Many Requests\r\nRetry-After: 1")
        } else if num("expire").is_some_and(|n| count % (n + 1) == n) || used_up {
            Some("403 Forbidden")
        } else {
            None
        };
        if let Some(r) = refusal {
            stats.refused.fetch_add(1, SeqCst);
            tcp.write_all(format!("HTTP/1.1 {r}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await?;
            continue;
        }
        stats.peak.fetch_max(active, SeqCst);

        let size = file.as_ref().map_or(num("size").unwrap_or(1 << 20), |f| f.len() as u64);
        let version = num("change").map_or(0, |n| (count > n) as u64);
        let range = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("range").then(|| v.trim().strip_prefix("bytes=")?.split_once('-'))?
        });
        let ignore = q.contains_key("norange")
            || q.contains_key("chunked")
            || (q.contains_key("lie") && range.is_some_and(|(_, e)| !e.is_empty()));
        let (mut from, mut to, mut status) = (0, size, "200 OK".to_string());
        if let Some((a, b)) = range.filter(|_| !ignore) {
            from = a.parse().unwrap_or(0);
            to = b.parse::<u64>().map_or(size, |e| (e + 1).min(size));
            if from >= size {
                let r = format!("HTTP/1.1 416 No\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\n\r\n");
                tcp.write_all(r.as_bytes()).await?;
                continue;
            }
            status = format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{size}", to - 1);
        }
        let chunked = q.contains_key("chunked");
        let length = if chunked { "Transfer-Encoding: chunked".into() } else { format!("Content-Length: {}", to - from) };
        let tag = if q.contains_key("notag") { String::new() } else { format!("ETag: \"v{version}\"\r\n") };
        let link = num("link").map_or(String::new(), |p| {
            format!("Link: <http://127.0.0.1:{p}/m.bin?size={size}&cap=4000000>; rel=duplicate\r\n")
        });
        let version = num("data").unwrap_or(version);
        tcp.write_all(format!("HTTP/1.1 {status}\r\n{length}\r\n{tag}{link}\r\n").as_bytes()).await?;

        let mut cap = num("cap").unwrap_or(u64::MAX);
        if num("slow").is_some_and(|n| (id as u64).is_multiple_of(n)) {
            cap /= 10;
        }
        let reset = num("reset").map(|n| from + n / 2 + (count * 7919) % n);
        let block = if cap == u64::MAX { 256 << 10 } else { (cap / 20).clamp(1024, 256 << 10) };
        let mut buf = vec![0u8; block as usize];
        let (begun, first) = (Instant::now(), from);
        while from < to {
            if reset.is_some_and(|r| from >= r) {
                return Ok(());
            }
            let n = block.min(to - from) as usize;
            match &file {
                Some(f) => buf[..n].copy_from_slice(&f[from as usize..][..n]),
                None => fill(&mut buf[..n], from, version),
            }
            if let Some(rate) = num("total") {
                let wait = {
                    let mut t = total.lock().unwrap();
                    let now = Instant::now();
                    if t.0 < now {
                        t.0 = now;
                    }
                    t.0 += Duration::from_secs_f64(n as f64 / rate as f64);
                    t.0 - now
                };
                tokio::time::sleep(wait).await;
            }
            if chunked {
                tcp.write_all(format!("{n:x}\r\n").as_bytes()).await?;
            }
            tcp.write_all(&buf[..n]).await?;
            if chunked {
                tcp.write_all(b"\r\n").await?;
            }
            from += n as u64;
            stats.sent.fetch_add(n as u64, SeqCst);
            if cap != u64::MAX {
                let due = Duration::from_secs_f64((from - first) as f64 / cap as f64);
                tokio::time::sleep(due.saturating_sub(begun.elapsed())).await;
            }
        }
        if chunked {
            tcp.write_all(b"0\r\n\r\n").await?;
        }
    }
}

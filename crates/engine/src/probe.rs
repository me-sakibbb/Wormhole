//! The first request. Its reply describes the file and is also its first data.
use crate::connection::{Body, Conn, Reply, resolve};
use crate::error::{Error, Result};
use crate::jar::Jar;
use crate::{Form, filename, sysproxy};
use crate::route::{Protocol, Route, Via};
use crate::trace::mark;
use crate::warm::{Ahead, Spares};
use hyper::header::{self, HeaderMap};
use std::net::SocketAddr;
use std::sync::Arc;
use url::Url;

pub struct Probe {
    pub conn: Conn,
    pub body: Body,
    /// Time from the request to the reply.
    pub cost: std::time::Duration,
    /// More connections to the same server.
    pub spares: Spares,
    /// Headers of the reply.
    pub about: HeaderMap,
    /// After redirects.
    pub url: Url,
    pub headers: HeaderMap,
    pub addrs: Vec<SocketAddr>,
    pub len: Option<u64>,
    pub ranges: bool,
    /// The server sends no more than this per request.
    pub most: Option<u64>,
    /// Where the body starts in the file.
    pub offset: u64,
    pub tag: Tag,
    pub name: String,
    pub mime: Option<String>,
}

/// Identifies one version of the file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tag {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Tag {
    pub fn of(h: &HeaderMap) -> Self {
        Self { etag: text(h, header::ETAG), last_modified: text(h, header::LAST_MODIFIED) }
    }

    /// Whether two replies can describe the same file. Strong ETags decide; otherwise
    /// dates do. With neither, only the length (checked by the caller) is available.
    pub fn compatible(&self, other: &Tag) -> bool {
        let strong = |t: &Option<String>| t.clone().filter(|e| !e.starts_with("W/"));
        if let (Some(a), Some(b)) = (strong(&self.etag), strong(&other.etag)) {
            return a == b;
        }
        match (&self.last_modified, &other.last_modified) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.etag.is_none() && self.last_modified.is_none()
    }
}

pub fn text(h: &HeaderMap, name: header::HeaderName) -> Option<String> {
    let v = h.get(name)?;
    // File names are often sent as raw UTF-8, which to_str() would reject.
    Some(String::from_utf8(v.as_bytes().to_vec()).unwrap_or_else(|_| filename::legacy(v.as_bytes())))
}

/// How long the server asks to be left alone.
pub fn retry_after(h: &HeaderMap) -> Option<std::time::Duration> {
    let v = h.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    match v.parse() {
        Ok(s) => Some(std::time::Duration::from_secs(s)),
        Err(_) => httpdate::parse_http_date(v).ok()?.duration_since(std::time::SystemTime::now()).ok(),
    }
}

/// Parses `bytes 0-99/1000` into (0, 100, Some(1000)).
pub fn content_range(h: &HeaderMap) -> Option<(u64, u64, Option<u64>)> {
    let v = text(h, header::CONTENT_RANGE)?;
    let (range, total) = v.trim().strip_prefix("bytes")?.trim().split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let end = b.trim().parse::<u64>().ok()?.checked_add(1)?;
    Some((a.trim().parse().ok()?, end, total.trim().parse().ok()))
}

async fn connect(url: &Url, found: Result<Vec<SocketAddr>>, proxies: &[Arc<Url>]) -> Result<Conn> {
    if proxies.is_empty()
        && sysproxy::needed()
        && let Some(conn) = through(url, &sysproxy::find(url).await).await
    {
        return Ok(conn);
    }
    let route = |addr, via| Route { source: 0, addr, via, protocol: Protocol::H1 };
    let direct = match found {
        Ok(a) => Conn::open_any(url, a.into_iter().map(|a| route(a, Via::Direct)).collect()).await,
        Err(e) => Err(e),
    };
    let Err(e) = direct else { return direct };
    let windows = if proxies.is_empty() { sysproxy::find(url).await } else { vec![] };
    match through(url, if windows.is_empty() { proxies } else { &windows }).await {
        Some(conn) => {
            sysproxy::set_needed(!windows.is_empty());
            Ok(conn)
        }
        None => Err(e),
    }
}

async fn through(url: &Url, proxies: &[Arc<Url>]) -> Option<Conn> {
    let via = proxies.iter().map(|p| Route { source: 0, addr: ([0; 4], 0).into(), via: Via::Proxy(p.clone()), protocol: Protocol::H1 });
    if proxies.is_empty() { None } else { Conn::open_any(url, via.collect()).await.ok() }
}

/// Whether a reply means that the server wants nothing to do with HTTP/1.1.
fn wants_newer(reply: &Result<(Conn, Reply, Spares)>) -> bool {
    match reply {
        Ok((_, r, _)) => matches!(r.status.as_u16(), 426 | 505),
        Err(Error::Network(e)) => !e.contains("in time") && !e.contains("timed out"),
        Err(_) => false,
    }
}

/// What the reply is compressed with. Files that are archives themselves count as they are,
/// since servers often mislabel those.
fn compression(h: &HeaderMap, url: &Url) -> Option<String> {
    let e = text(h, header::CONTENT_ENCODING)?.trim().to_ascii_lowercase();
    let kind = text(h, header::CONTENT_TYPE).unwrap_or_default();
    let name = filename::from_response(text(h, header::CONTENT_DISPOSITION).as_deref(), url, None).to_ascii_lowercase();
    let archive = ["gzip", "x-gunzip", "x-tgz", "zstd", "x-brotli"].iter().any(|t| kind.contains(t)) || [".gz", ".tgz", ".svgz", ".br", ".zst"].iter().any(|x| name.ends_with(x));
    (!e.is_empty() && e != "identity" && !archive).then_some(e)
}

/// Where a file was found.
struct Found {
    conn: Conn,
    cost: std::time::Duration,
    spares: Spares,
    url: Url,
    headers: HeaderMap,
    addrs: Vec<SocketAddr>,
}

impl Found {
    fn describe(self, reply: Reply, packed: Option<String>, mut len: Option<u64>, ranges: bool, most: Option<u64>, offset: u64) -> Result<Probe> {
        let Found { conn, cost, spares, url, headers, addrs } = self;
        let (mut body, about) = (reply.body, reply.headers);
        let mime = text(&about, header::CONTENT_TYPE);
        let name = filename::from_response(text(&about, header::CONTENT_DISPOSITION).as_deref(), &url, mime.as_deref());
        if let Some(how) = packed {
            // The length is that of the compressed data, so the real one is not known.
            body = body.unpack(&how).ok_or_else(|| Error::Protocol(format!("unknown compression: {how}")))?;
            len = None;
        }
        Ok(Probe { conn, body, cost, spares, tag: Tag::of(&about), about, url, headers, addrs, len, ranges, most, offset, name, mime })
    }
}

/// Sends a form and describes the file that comes back. Never sends it twice to one address.
pub async fn submit(start: &Url, headers: &HeaderMap, form: &Form, proxies: &[Arc<Url>]) -> Result<Probe> {
    let mut url = start.clone();
    let mut jar = Jar::new(headers, start);
    for _ in 0..20 {
        jar.take_login(&mut url);
        let headers = jar.headers(&url);
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Url(format!("unsupported address type: {}", url.scheme())));
        }
        let found = resolve(&url).await;
        let addrs = found.as_deref().unwrap_or_default().to_vec();
        let mut conn = connect(&url, found, proxies).await?;
        let asked = std::time::Instant::now();
        let reply = conn.post(&url, &headers, form).await?;
        jar.learn(&reply.headers, &url);
        match reply.status.as_u16() {
            s @ (301 | 302 | 303 | 307 | 308) => {
                let to = text(&reply.headers, header::LOCATION).ok_or_else(|| Error::Protocol("redirect without address".into()))?;
                let next = url.join(&to).map_err(|e| Error::Url(e.to_string()))?;
                // What was typed into a form goes to no other site.
                if s >= 307 && next.origin() != url.origin() {
                    return Err(Error::Protocol("the form was sent on to another site".into()));
                }
                url = next;
                if s < 307 {
                    return probe(&url, &jar.headers(&url), 0, proxies).await;
                }
            }
            200 | 203 => {
                let packed = compression(&reply.headers, &url);
                let len = reply.headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse().ok());
                let found = Found { conn, cost: asked.elapsed(), spares: Spares::default(), url, headers, addrs };
                return found.describe(reply, packed, len, false, None, 0);
            }
            s => return Err(Error::Status(s)),
        }
    }
    Err(Error::Redirects)
}

/// How long a connection that waited for minutes may take to answer before a new one is opened.
const OLD_REPLY: std::time::Duration = std::time::Duration::from_millis(1500);

/// Proxies are only used here if the site cannot be reached directly.
pub async fn probe(start: &Url, headers: &HeaderMap, offset: u64, proxies: &[Arc<Url>]) -> Result<Probe> {
    probe_part(start, headers, offset, None, proxies, false, None).await
}

/// Like `probe`, but the reply holds at most `most` bytes, if the server supports ranges.
/// `warm` allows a connection that was opened in advance.
pub async fn probe_part(
    start: &Url,
    headers: &HeaderMap,
    offset: u64,
    most: Option<u64>,
    proxies: &[Arc<Url>],
    warm: bool,
    ahead: Option<Ahead>,
) -> Result<Probe> {
    let mut url = start.clone();
    let mut jar = Jar::new(headers, start);
    // The refusal that made us ask for the whole file.
    let mut refused = None;
    let mut range = Some((offset, most.map(|m| offset + m)));
    for hop in 0..20 {
        jar.take_login(&mut url);
        let headers = jar.headers(&url);
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Url(format!("unsupported address type: {}", url.scheme())));
        }
        let mut asked = std::time::Instant::now();
        let found = resolve(&url).await;
        mark(|| format!("looked up {}", url.host_str().unwrap_or_default()));
        let addrs = found.as_deref().unwrap_or_default().to_vec();
        let waiting = crate::warm::take(&url, warm, ahead.is_some_and(|a| a.keep)).await;
        let more = |conn: &Conn| ahead.map(|a| Spares::open(&url, &conn.route, a, hop > 0)).unwrap_or_default();
        // The server may close a waiting connection just as it is used; then connect as usual.
        let early = match waiting {
            Some((mut conn, old)) => {
                let spares = more(&conn);
                let wait = if old { OLD_REPLY } else { std::time::Duration::MAX };
                let reply = tokio::time::timeout(wait, conn.get(&url, &headers, range)).await;
                reply.ok().and_then(|r| r.ok()).map(|reply| (conn, reply, spares))
            }
            None => None,
        };
        let (conn, reply, spares) = match early {
            Some(e) => e,
            None => {
                let first = async {
                    let mut conn = connect(&url, found, proxies).await?;
                    mark(|| "connected".into());
                    let spares = more(&conn);
                    asked = std::time::Instant::now();
                    let reply = conn.get(&url, &headers, range).await?;
                    mark(|| format!("first reply, {}", reply.status));
                    Ok((conn, reply, spares))
                };
                let first = first.await;
                match addrs.first() {
                    Some(&addr) if url.scheme() == "https" && wants_newer(&first) => {
                        let newer = async {
                            let mut conn = Conn::open(&url, Route { source: 0, addr, via: Via::Direct, protocol: Protocol::H2 }).await?;
                            asked = std::time::Instant::now();
                            let reply = conn.get(&url, &headers, range).await?;
                            Ok::<_, Error>((conn, reply, Spares::default()))
                        };
                        newer.await.or(first)?
                    }
                    _ => first?,
                }
            }
        };
        let cost = asked.elapsed();
        let status = reply.status.as_u16();
        let h = &reply.headers;
        jar.learn(h, &url);
        match status {
            301 | 302 | 303 | 307 | 308 => {
                let to = text(h, header::LOCATION).ok_or_else(|| Error::Protocol("redirect without address".into()))?;
                url = url.join(&to).map_err(|e| Error::Url(e.to_string()))?;
            }
            // Empty files cannot satisfy any range.
            416 if range.is_some() => range = None,
            // Some servers refuse every request for a part. When resuming, the refusal counts:
            // starting over would throw away what is there.
            400 | 403 | 405 | 406 | 500 | 501 if range.is_some() && offset == 0 && refused.is_none() => {
                refused = Some(status);
                range = None;
            }
            206 if range.is_some() && compression(h, &url).is_some() => range = None,
            // A part that does not say where it belongs is useless, so ask for the whole file.
            206 if range.is_some() && content_range(h).is_none_or(|r| r.2.is_none()) => range = None,
            200 | 203 | 206 => {
                let packed = compression(h, &url);
                let mut len = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                let (mut at, mut limit) = (0, None);
                if status == 206 {
                    let (s, e, total) = content_range(h).ok_or_else(|| Error::Protocol("bad Content-Range".into()))?;
                    if s != range.map_or(0, |r: (u64, Option<u64>)| r.0) {
                        return Err(Error::Protocol("wrong range returned".into()));
                    }
                    let Some(t) = total else { return Err(Error::Protocol("bad Content-Range".into())) };
                    let wanted = range.and_then(|r| r.1).map_or(t, |end| end.min(t));
                    if e <= s || e > wanted {
                        return Err(Error::Protocol("wrong range returned".into()));
                    }
                    limit = (e < wanted).then_some(e - s);
                    (at, len) = (s, total);
                }
                let ranges = status == 206 && len.is_some();
                let found = Found { conn, cost, spares, url, headers, addrs };
                return found.describe(reply, packed, len, ranges, limit, at);
            }
            s @ (429 | 503) => return Err(retry_after(h).map_or(Error::Status(s), |t| Error::Busy(s, t))),
            // The first answer says more than that to a request of another kind.
            s => return Err(Error::Status(refused.unwrap_or(s))),
        }
    }
    Err(Error::Redirects)
}

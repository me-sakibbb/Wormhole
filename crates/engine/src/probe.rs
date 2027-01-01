//! The first request. Its reply describes the file and is also its first data.
use crate::connection::{Body, Conn, resolve, strip_credentials};
use crate::error::{Error, Result};
use crate::filename;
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
    Some(String::from_utf8_lossy(v.as_bytes()).into_owned())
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
    let route = |addr, via| Route { source: 0, addr, via, protocol: Protocol::H1 };
    let direct = match found {
        Ok(a) => Conn::open_any(url, a.into_iter().map(|a| route(a, Via::Direct)).collect()).await,
        Err(e) => Err(e),
    };
    match direct {
        Err(_) if !proxies.is_empty() => {
            let via = proxies.iter().map(|p| route(([0; 4], 0).into(), Via::Proxy(p.clone())));
            Conn::open_any(url, via.collect()).await
        }
        other => other,
    }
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
    let mut headers = headers.clone();
    let mut range = Some((offset, most.map(|m| offset + m)));
    for hop in 0..12 {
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
                let mut conn = connect(&url, found, proxies).await?;
                mark(|| "connected".into());
                let spares = more(&conn);
                asked = std::time::Instant::now();
                let reply = conn.get(&url, &headers, range).await?;
                mark(|| format!("first reply, {}", reply.status));
                (conn, reply, spares)
            }
        };
        let cost = asked.elapsed();
        let status = reply.status.as_u16();
        let h = &reply.headers;
        match status {
            301 | 302 | 303 | 307 | 308 => {
                let to = text(h, header::LOCATION).ok_or_else(|| Error::Protocol("redirect without address".into()))?;
                let next = url.join(&to).map_err(|e| Error::Url(e.to_string()))?;
                if next.origin() != url.origin() {
                    strip_credentials(&mut headers);
                }
                url = next;
            }
            // Empty files cannot satisfy any range.
            416 if range.is_some() => range = None,
            // A part that does not say where it belongs is useless, so ask for the whole file.
            206 if range.is_some() && content_range(h).is_none_or(|r| r.2.is_none()) => range = None,
            200 | 206 => {
                let mut len = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                let mut at = 0;
                if status == 206 {
                    let (s, e, total) = content_range(h).ok_or_else(|| Error::Protocol("bad Content-Range".into()))?;
                    if s != range.map_or(0, |r: (u64, Option<u64>)| r.0) {
                        return Err(Error::Protocol("wrong range returned".into()));
                    }
                    if total.is_none_or(|t| e != range.and_then(|r| r.1).map_or(t, |end| end.min(t))) {
                        return Err(Error::Protocol("incomplete range returned".into()));
                    }
                    (at, len) = (s, total);
                }
                let tag = Tag::of(h);
                let disposition = text(h, header::CONTENT_DISPOSITION);
                let kind = text(h, header::CONTENT_TYPE);
                let name = filename::from_response(disposition.as_deref(), &url, kind.as_deref());
                let ranges = status == 206 && len.is_some();
                let (body, about) = (reply.body, reply.headers);
                return Ok(Probe { conn, body, cost, spares, about, url, headers, addrs, len, ranges, offset: at, tag, name, mime: kind });
            }
            s @ (429 | 503) => return Err(retry_after(h).map_or(Error::Status(s), |t| Error::Busy(s, t))),
            s => return Err(Error::Status(s)),
        }
    }
    Err(Error::Redirects)
}

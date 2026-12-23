//! The first request. Its reply describes the file and is also its first data.
use crate::connection::{Conn, resolve, strip_credentials};
use crate::error::{Error, Result};
use crate::filename;
use hyper::Response;
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap};
use std::net::SocketAddr;
use url::Url;

pub struct Probe {
    pub conn: Conn,
    pub reply: Response<Incoming>,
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

/// Parses `bytes 0-99/1000` into (0, 100, Some(1000)).
pub fn content_range(h: &HeaderMap) -> Option<(u64, u64, Option<u64>)> {
    let v = text(h, header::CONTENT_RANGE)?;
    let (range, total) = v.trim().strip_prefix("bytes")?.trim().split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let end = b.trim().parse::<u64>().ok()?.checked_add(1)?;
    Some((a.trim().parse().ok()?, end, total.trim().parse().ok()))
}

pub async fn probe(start: &Url, headers: &HeaderMap, offset: u64) -> Result<Probe> {
    let mut url = start.clone();
    let mut headers = headers.clone();
    let mut range = Some((offset, None));
    for _ in 0..12 {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Url(format!("unsupported address type: {}", url.scheme())));
        }
        let addrs = resolve(&url).await?;
        let mut conn = Conn::open_any(&url, &addrs).await?;
        let reply = conn.get(&url, &headers, range).await?;
        let status = reply.status().as_u16();
        let h = reply.headers();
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
            200 | 206 => {
                let mut len = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                let mut at = 0;
                if status == 206 {
                    let (s, e, total) = content_range(h).ok_or_else(|| Error::Protocol("bad Content-Range".into()))?;
                    if s != range.map_or(0, |r: (u64, Option<u64>)| r.0) {
                        return Err(Error::Protocol("wrong range returned".into()));
                    }
                    if total.is_none_or(|t| t != e) {
                        return Err(Error::Protocol("incomplete range returned".into()));
                    }
                    (at, len) = (s, total);
                }
                let tag = Tag::of(h);
                let disposition = text(h, header::CONTENT_DISPOSITION);
                let kind = text(h, header::CONTENT_TYPE);
                let name = filename::from_response(disposition.as_deref(), &url, kind.as_deref());
                let ranges = status == 206 && len.is_some();
                return Ok(Probe { conn, reply, url, headers, addrs, len, ranges, offset: at, tag, name, mime: kind });
            }
            s => return Err(Error::Status(s)),
        }
    }
    Err(Error::Redirects)
}

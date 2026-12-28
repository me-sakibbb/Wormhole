//! Connections opened before the user has confirmed a download, on which nothing is requested,
//! and a few that a finished download leaves for the next one from the same site.
use crate::connection::{Conn, resolve};
use crate::nic::local_ip;
use crate::route::{Protocol, Route, Via};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::{Origin, Url};

/// Many servers close idle connections after about a minute, some much sooner.
const KEEP: Duration = Duration::from_secs(50);
const MOST: usize = 4;
/// Connections kept per site, as many as a browser keeps, and in all.
const MOST_KEPT: usize = 6;
const MOST_IN_ALL: usize = 24;

/// How many connections to open besides the first one.
#[derive(Clone, Copy)]
pub struct Ahead {
    pub start: usize,
    /// Consult what was learned about the server.
    pub remember: bool,
    /// Use connections that an earlier download left open.
    pub keep: bool,
}

/// Connections on their way before anyone knows whether the file needs them.
#[derive(Default)]
pub struct Spares {
    route: Option<Route>,
    opening: std::collections::VecDeque<tokio::task::JoinHandle<crate::Result<Conn>>>,
}

impl Spares {
    /// `redirected`: this address came from a redirect, so it very likely serves the file itself.
    pub(crate) fn open(url: &Url, route: &Route, ahead: Ahead, redirected: bool) -> Self {
        let host = url.host_str().unwrap_or_default();
        let known = ahead.remember.then(|| crate::hosts::recall(host)).flatten();
        let n = if ahead.remember && crate::hosts::limits_links(host) {
            1
        } else if known.is_none() && !redirected {
            // Perhaps only a redirect. A browser opens this many too.
            ahead.start.min(6)
        } else {
            known.unwrap_or(ahead.start)
        };
        let one = |_| {
            let (url, route) = (url.clone(), route.clone());
            tokio::spawn(async move {
                if ahead.keep && let Some(conn) = find(&url, |p| p.used && p.conn.route == route).await {
                    return Ok(conn);
                }
                Conn::open(&url, route).await
            })
        };
        Self { route: Some(route.clone()), opening: (1..n).map(one).collect() }
    }

    pub(crate) fn take(&mut self, route: &Route) -> Option<Opening> {
        let same = self.route.as_ref() == Some(route);
        same.then(|| self.opening.pop_front().map(Opening)).flatten()
    }
}

impl Drop for Spares {
    fn drop(&mut self) {
        self.opening.iter().for_each(|h| h.abort());
    }
}

pub(crate) struct Opening(tokio::task::JoinHandle<crate::Result<Conn>>);

impl Opening {
    /// The connection, if it opened and the server has not closed it since.
    pub async fn ready(mut self) -> Option<Conn> {
        let mut conn = (&mut self.0).await.ok()?.ok()?;
        conn.reusable().await.then_some(conn)
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Parked {
    origin: Origin,
    since: Instant,
    conn: Conn,
    /// Left by a download, not opened by `warm`.
    used: bool,
    /// The PC's own address by then. With another one, the connection is dead without anyone saying so.
    from: Option<IpAddr>,
}

static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

fn has(origin: &Origin) -> bool {
    PARKED.lock().unwrap().iter().any(|p| p.origin == *origin && !p.used && p.since.elapsed() < KEEP)
}

/// Looks up the server and connects to it. Failures do not matter: the download tries again itself.
pub async fn warm(url: &Url) {
    let origin = url.origin();
    if !matches!(url.scheme(), "http" | "https") || has(&origin) {
        return;
    }
    let Ok(addrs) = resolve(url).await else { return };
    let route = |addr| Route { source: 0, addr, via: Via::Direct, protocol: Protocol::H1 };
    if let Ok(conn) = Conn::open_any(url, addrs.into_iter().map(route).collect()).await {
        let mut parked = PARKED.lock().unwrap();
        parked.retain(|p| p.since.elapsed() < KEEP);
        if parked.iter().filter(|p| !p.used).count() >= MOST {
            let oldest = parked.iter().position(|p| !p.used).unwrap();
            parked.remove(oldest);
        }
        let from = local_ip(conn.route.addr);
        parked.push(Parked { origin, since: Instant::now(), conn, used: false, from });
    }
}

/// Leaves the free connection of a finished download for the next one.
pub(crate) fn keep(url: &Url, conn: Conn) {
    if conn.route.via != Via::Direct || conn.route.protocol != Protocol::H1 {
        return;
    }
    let (origin, from) = (url.origin(), local_ip(conn.route.addr));
    let mut parked = PARKED.lock().unwrap();
    parked.retain(|p| p.since.elapsed() < KEEP);
    if parked.iter().filter(|p| p.used && p.origin == origin).count() < MOST_KEPT {
        if parked.iter().filter(|p| p.used).count() >= MOST_IN_ALL {
            let oldest = parked.iter().position(|p| p.used).unwrap();
            parked.remove(oldest);
        }
        parked.push(Parked { origin, since: Instant::now(), conn, used: true, from });
        // Servers should not have to end what nobody needs.
        tokio::spawn(async {
            tokio::time::sleep(KEEP).await;
            PARKED.lock().unwrap().retain(|p| p.since.elapsed() < KEEP);
        });
    }
}

/// A waiting connection to this very site, if the server has not closed it: one from `warm`,
/// or one from an earlier download.
pub(crate) async fn take(url: &Url, warm: bool, kept: bool) -> Option<Conn> {
    find(url, |p| if p.used { kept } else { warm }).await
}

async fn find(url: &Url, fits: impl Fn(&Parked) -> bool) -> Option<Conn> {
    let origin = url.origin();
    loop {
        let mut found = {
            let mut parked = PARKED.lock().unwrap();
            let i = parked.iter().position(|p| p.origin == origin && fits(p))?;
            parked.remove(i)
        };
        if found.since.elapsed() < KEEP && found.from == local_ip(found.conn.route.addr) && found.conn.reusable().await {
            return Some(found.conn);
        }
    }
}

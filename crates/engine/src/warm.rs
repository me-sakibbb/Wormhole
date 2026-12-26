//! Connections opened before the user has confirmed a download. Nothing is requested on them.
use crate::connection::{Conn, resolve};
use crate::route::{Protocol, Route, Via};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::{Origin, Url};

/// Many servers close idle connections after about a minute, some much sooner.
const KEEP: Duration = Duration::from_secs(50);
const MOST: usize = 4;

/// How many connections to open besides the first one.
#[derive(Clone, Copy)]
pub struct Ahead {
    pub start: usize,
    /// Consult what was learned about the server.
    pub remember: bool,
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
            tokio::spawn(async move { Conn::open(&url, route).await })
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
}

static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

fn has(origin: &Origin) -> bool {
    PARKED.lock().unwrap().iter().any(|p| p.origin == *origin && p.since.elapsed() < KEEP)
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
        if parked.len() >= MOST {
            parked.remove(0);
        }
        parked.push(Parked { origin, since: Instant::now(), conn });
    }
}

/// A waiting connection to this very site, if the server has not closed it.
pub(crate) async fn take(url: &Url) -> Option<Conn> {
    let origin = url.origin();
    loop {
        let mut found = {
            let mut parked = PARKED.lock().unwrap();
            let i = parked.iter().position(|p| p.origin == origin)?;
            parked.remove(i)
        };
        if found.since.elapsed() < KEEP && found.conn.reusable().await {
            return Some(found.conn);
        }
    }
}

//! Connections opened before the user has confirmed a download. Nothing is requested on them.
use crate::connection::{Conn, resolve};
use crate::route::{Protocol, Route, Via};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::{Origin, Url};

/// Many servers close idle connections after about a minute, some much sooner.
const KEEP: Duration = Duration::from_secs(50);
const MOST: usize = 4;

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

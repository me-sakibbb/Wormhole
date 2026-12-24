//! Ways to reach the file. Each combination of source, address, network, proxy and
//! protocol is a route; all are measured, and the fastest get most of the connections.
use crate::RouteUse;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Protocol {
    H1,
    H2,
    H3,
}

/// A network adapter to send through, bypassing Windows' own choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nic {
    pub name: String,
    pub index: u32,
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Via {
    Direct,
    Nic(Arc<Nic>),
    /// `http://` (CONNECT) or `socks5://`, optionally with user and password.
    Proxy(Arc<Url>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// 0 is the requested address; the rest are mirrors.
    pub source: usize,
    /// Unused for proxies, which look the name up themselves.
    pub addr: SocketAddr,
    pub via: Via,
    pub protocol: Protocol,
}

impl Route {
    pub fn label(&self) -> String {
        let via = match &self.via {
            Via::Direct => String::new(),
            Via::Nic(n) => format!(" over {}", n.name),
            Via::Proxy(p) => {
                let at = &p[url::Position::BeforeHost..url::Position::AfterPort];
                return format!("{:?} through {} {at}", self.protocol, p.scheme());
            },
        };
        let mirror = if self.source > 0 { format!("mirror {} ", self.source) } else { String::new() };
        format!("{mirror}{} {:?}{via}", self.addr.ip(), self.protocol)
    }
}

struct Stat {
    route: Route,
    active: usize,
    /// Connections receiving data.
    reading: usize,
    /// Most connections the server accepted here, and when to test that again.
    cap: Option<(usize, Instant)>,
    /// Typical bytes per second of one connection here; 0 until measured.
    speed: f64,
    worked: bool,
    banned_until: Option<Instant>,
    bytes: u64,
}

impl Stat {
    fn has_room(&self, now: Instant) -> bool {
        self.cap.is_none_or(|(n, until)| self.active < n || now >= until)
    }

    fn open(&self, now: Instant) -> bool {
        // An untested route gets one trial connection, not several.
        self.has_room(now) && self.banned_until.is_none_or(|t| now >= t) && (self.worked || self.active == 0)
    }

    /// Connections in proportion to the square of the speed; the lowest load is next.
    fn load(&self, best: f64) -> f64 {
        if !self.worked {
            return 0.0; // Try new routes first.
        }
        // Unmeasured routes count as a little below the best until a sample arrives.
        let rel = if self.speed > 0.0 { self.speed / best } else { 0.7 };
        (self.active + 1) as f64 / (rel * rel).max(0.001)
    }
}

fn fastest(all: &[Stat]) -> f64 {
    all.iter().map(|a| a.speed).fold(1.0, f64::max)
}

pub struct Routes(Mutex<Vec<Stat>>, Mutex<Option<Instant>>);

/// Identifies a route within one download.
pub type RouteId = usize;

impl Routes {
    /// `first` carried the opening request, so it is known to work.
    pub fn new(first: Route) -> Self {
        let s = Self(Mutex::default(), Mutex::default());
        s.add([first]);
        {
            let mut v = s.0.lock().unwrap();
            v[0].worked = true;
            v[0].active = 1;
        }
        s
    }

    /// Adds routes, ignoring ones already present. Routes can arrive while downloading.
    pub fn add(&self, routes: impl IntoIterator<Item = Route>) {
        let mut v = self.0.lock().unwrap();
        for route in routes {
            if v.len() < 32 && !v.iter().any(|s| s.route == route) {
                v.push(Stat { route, active: 0, reading: 0, cap: None, speed: 0.0, worked: false, banned_until: None, bytes: 0 });
            }
        }
    }

    /// The best route for one more connection, and whether it is already proven.
    pub fn pick(&self) -> (RouteId, Route, bool) {
        let now = Instant::now();
        let mut v = self.0.lock().unwrap();
        let best = fastest(&v);
        let at = (0..v.len())
            .filter(|&i| v[i].open(now))
            .min_by(|&a, &b| v[a].load(best).total_cmp(&v[b].load(best)))
            .unwrap_or(0);
        v[at].active += 1;
        (at, v[at].route.clone(), v[at].worked)
    }

    /// Whether a connection on this route would do clearly better on another. Reconnecting
    /// costs time, so small differences do not count.
    pub fn should_move(&self, id: RouteId) -> bool {
        let now = Instant::now();
        let v = self.0.lock().unwrap();
        let best = fastest(&v);
        let mine = v[id].load(best);
        (0..v.len()).any(|i| i != id && v[i].open(now) && v[i].load(best) * 2.0 < mine)
    }

    /// Like `should_move`, for a connection in the middle of a piece. Lets one go at a
    /// time, so that the figures can catch up before the next decides.
    pub fn leave_now(&self, id: RouteId) -> bool {
        let mut last = self.1.lock().unwrap();
        let ready = last.is_none_or(|t| t.elapsed() > Duration::from_millis(100)) && self.should_move(id);
        if ready {
            *last = Some(Instant::now());
        }
        ready
    }

    /// The connection from `pick` is gone.
    pub fn closed(&self, id: RouteId) {
        let mut v = self.0.lock().unwrap();
        v[id].active = v[id].active.saturating_sub(1);
    }

    pub fn sample(&self, id: RouteId, speed: f64, bytes: u64) {
        let mut v = self.0.lock().unwrap();
        let a = &mut v[id];
        a.worked = true;
        a.bytes += bytes;
        if speed > 0.0 {
            a.speed = if a.speed == 0.0 { speed } else { a.speed * 0.7 + speed * 0.3 };
        }
    }

    pub fn reading(&self, id: RouteId, on: bool) {
        let r = &mut self.0.lock().unwrap()[id].reading;
        *r = if on { *r + 1 } else { r.saturating_sub(1) };
    }

    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// This route refused one more connection. If another proven route has room, notes
    /// the limit so that new connections go there, and returns true.
    pub fn divert(&self, id: RouteId) -> bool {
        let now = Instant::now();
        let mut v = self.0.lock().unwrap();
        let other = (0..v.len()).any(|i| i != id && v[i].worked && v[i].banned_until.is_none_or(|t| now >= t) && v[i].has_room(now));
        if other {
            v[id].cap = Some((v[id].reading.max(1), now + Duration::from_secs(15)));
        }
        other
    }

    /// Records a failure. Returns true if this route had been working, which suggests
    /// a connection limit instead of a dead route.
    pub fn failed(&self, id: RouteId) -> bool {
        let mut v = self.0.lock().unwrap();
        if !v[id].worked {
            v[id].banned_until = Some(Instant::now() + Duration::from_secs(120));
        }
        v[id].worked
    }

    pub fn ban(&self, id: RouteId) {
        self.0.lock().unwrap()[id].banned_until = Some(Instant::now() + Duration::from_secs(86400));
    }

    /// Whether this route leads to the very server that described the file.
    pub fn is_primary(&self, id: RouteId) -> bool {
        let v = self.0.lock().unwrap();
        v[id].route.source == 0 && v[id].route.addr == v[0].route.addr
    }

    pub fn first(&self) -> Route {
        self.0.lock().unwrap()[0].route.clone()
    }

    /// Routes that delivered data.
    pub fn report(&self) -> Vec<RouteUse> {
        let v = self.0.lock().unwrap();
        v.iter().filter(|s| s.bytes > 0).map(|s| RouteUse { label: s.route.label(), bytes: s.bytes, speed: s.speed as u64 }).collect()
    }
}

/// Holds a place on a route for as long as its connection lives.
pub struct Lease {
    routes: Arc<Routes>,
    pub id: RouteId,
    pub route: Route,
    pub proven: bool,
}

impl Lease {
    pub fn first(routes: &Arc<Routes>, route: Route) -> Self {
        Self { routes: routes.clone(), id: 0, route, proven: true }
    }

    pub fn pick(routes: &Arc<Routes>) -> Self {
        let (id, route, proven) = routes.pick();
        Self { routes: routes.clone(), id, route, proven }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.routes.closed(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(n: u8) -> Route {
        Route { source: 0, addr: ([10, 0, 0, n], 80).into(), via: Via::Direct, protocol: Protocol::H1 }
    }

    #[test]
    fn favours_fast_routes_but_tries_each_once() {
        let r = Routes::new(route(1));
        r.add([route(2), route(3), route(2)]);
        let picks: Vec<_> = (0..12).map(|_| r.pick().0).collect();
        assert_eq!(picks.iter().filter(|&&i| i == 1).count(), 1);
        assert_eq!(picks.iter().filter(|&&i| i == 2).count(), 1);
        picks.iter().for_each(|&i| r.closed(i));
        r.sample(0, 1e6, 1);
        r.sample(1, 3e6, 1);
        r.sample(2, 1e5, 1);
        let picks: Vec<_> = (0..20).map(|_| r.pick().0).collect();
        assert!(picks.iter().filter(|&&i| i == 1).count() >= 16, "{picks:?}");
    }

    #[test]
    fn a_full_route_sends_the_rest_elsewhere() {
        let r = Routes::new(route(1));
        r.reading(0, true);
        assert!(!r.divert(0), "there is nowhere else to go yet");
        r.add([route(2)]);
        r.sample(1, 1.0, 1); // Slow, so normally unpopular.
        r.sample(0, 1e6, 1);
        assert!(r.divert(0));
        assert!((0..5).all(|_| r.pick().0 == 1));
    }

    #[test]
    fn connections_move_only_for_a_clear_gain() {
        let r = Routes::new(route(1));
        (0..19).for_each(|_| drop(r.pick()));
        r.sample(0, 1e6, 1);
        assert!(!r.should_move(0));
        r.add([route(2)]);
        r.sample(1, 1e6, 1);
        let mut moved = 0;
        while r.should_move(0) {
            r.closed(0);
            assert_eq!(r.pick().0, 1);
            moved += 1;
        }
        assert!((5..=10).contains(&moved) && !r.should_move(1), "{moved}");
    }

    #[test]
    fn dead_routes_are_avoided() {
        let r = Routes::new(route(1));
        r.add([route(2)]);
        assert!(!r.failed(1) && r.failed(0));
        assert!((0..5).all(|_| r.pick().0 == 0));
    }
}

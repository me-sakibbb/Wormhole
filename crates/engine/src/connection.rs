//! HTTP/1.1 connections, one TCP socket each, and the choice of server address.
use crate::error::{Error, Result};
use bytes::Bytes;
use http_body_util::Empty;
use hyper::body::Incoming;
use hyper::client::conn::http1::{Builder, SendRequest};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REPLY_TIMEOUT: Duration = Duration::from_secs(25);

/// Shared so that new connections can resume earlier TLS sessions.
fn tls() -> Result<TlsConnector> {
    static TLS: OnceLock<std::result::Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    TLS.get_or_init(|| {
        use rustls_platform_verifier::BuilderVerifierExt;
        #[allow(deprecated)] // Only lacks post-quantum key exchange; the alternative needs extra build tools.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .and_then(|b| b.with_platform_verifier())
            .map_err(|e| e.to_string())?
            .with_no_client_auth();
        // HTTP/2 would put every range on one TCP connection.
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    })
    .clone()
    .map(TlsConnector::from)
    .map_err(Error::Network)
}

pub struct Conn {
    sender: SendRequest<Empty<Bytes>>,
    pub addr: SocketAddr,
}

impl Conn {
    pub async fn open(url: &Url, addr: SocketAddr) -> Result<Self> {
        let host = url.host_str().unwrap_or_default().to_string();
        let fail = |source| Error::Connect { host: host.clone(), source };
        let timed_out = || fail(std::io::ErrorKind::TimedOut.into());
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| timed_out())?
            .map_err(fail)?;
        Self::over(url, tcp, addr).await
    }

    /// Races several addresses, starting a new attempt every 250 ms.
    pub async fn open_any(url: &Url, addrs: &[SocketAddr]) -> Result<Self> {
        let mut tries = tokio::task::JoinSet::new();
        let mut last = None;
        let mut next = addrs.iter();
        loop {
            if let Some(&addr) = next.next() {
                let url = url.clone();
                tries.spawn(async move { Self::open(&url, addr).await });
            }
            let wait = if next.len() > 0 { Duration::from_millis(250) } else { Duration::from_secs(60) };
            match tokio::time::timeout(wait, tries.join_next()).await {
                Ok(Some(Ok(Ok(conn)))) => return Ok(conn),
                Ok(Some(Ok(Err(e)))) => last = Some(e),
                Ok(None) if next.len() == 0 => {
                    return Err(last.unwrap_or_else(|| Error::Network("no server address".into())));
                }
                _ => {}
            }
        }
    }

    async fn over(url: &Url, tcp: TcpStream, addr: SocketAddr) -> Result<Self> {
        let net = |e: &dyn std::fmt::Display| Error::Network(e.to_string());
        let _ = tcp.set_nodelay(true);
        // SO_RCVBUF is deliberately untouched: setting it turns off Windows auto-tuning.
        if url.scheme() == "https" {
            let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_string();
            let name = ServerName::try_from(host).map_err(|e| net(&e))?;
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, tls()?.connect(name, tcp))
                .await
                .map_err(|_| Error::Network("TLS handshake timed out".into()))?
                .map_err(|e| net(&e))?;
            Self::handshake(TokioIo::new(stream), addr).await
        } else {
            Self::handshake(TokioIo::new(tcp), addr).await
        }
    }

    async fn handshake<S>(io: S, addr: SocketAddr) -> Result<Self>
    where
        S: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
    {
        let (sender, conn) = Builder::new()
            .max_buf_size(1 << 20)
            .handshake(io)
            .await
            .map_err(|e| Error::Network(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(Self { sender, addr })
    }

    /// Whether the connection survived the previous request.
    pub async fn reusable(&mut self) -> bool {
        matches!(tokio::time::timeout(Duration::from_millis(50), self.sender.ready()).await, Ok(Ok(())))
    }

    pub async fn get(&mut self, url: &Url, headers: &HeaderMap, range: Option<(u64, Option<u64>)>) -> Result<Response<Incoming>> {
        let mut path = url.path().to_string();
        if let Some(q) = url.query() {
            path.push('?');
            path.push_str(q);
        }
        let mut host = url.host_str().unwrap_or_default().to_string();
        if let Some(p) = url.port() {
            host.push_str(&format!(":{p}"));
        }
        let bad = |e: &dyn std::fmt::Display| Error::Url(e.to_string());
        let mut req = Request::get(path).body(Empty::new()).map_err(|e| bad(&e))?;
        let h = req.headers_mut();
        *h = headers.clone();
        h.insert(header::HOST, HeaderValue::from_str(&host).map_err(|e| bad(&e))?);
        // Compressed replies would make byte offsets meaningless.
        h.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        if let Some((from, to)) = range {
            let v = match to {
                Some(end) => format!("bytes={from}-{}", end - 1),
                None => format!("bytes={from}-"),
            };
            h.insert(header::RANGE, HeaderValue::from_str(&v).unwrap());
        }
        tokio::time::timeout(REPLY_TIMEOUT, self.sender.send_request(req))
            .await
            .map_err(|_| Error::Network("server did not reply in time".into()))?
            .map_err(|e| Error::Network(e.to_string()))
    }
}

pub async fn resolve(url: &Url) -> Result<Vec<SocketAddr>> {
    let host = url.host_str().ok_or_else(|| Error::Url("missing host".into()))?;
    let port = url.port_or_known_default().ok_or_else(|| Error::Url("unsupported address type".into()))?;
    let found = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
        .await
        .map_err(|source| Error::Connect { host: host.into(), source })?;
    // Alternate IPv6 and IPv4 so that one broken family cannot hold up the start.
    let (v6, v4): (Vec<_>, Vec<_>) = found.partition(|a| a.is_ipv6());
    let mut out = Vec::new();
    for i in 0..v6.len().max(v4.len()) {
        out.extend(v6.get(i).into_iter().chain(v4.get(i)));
    }
    out.dedup();
    Ok(out)
}

/// Caller headers, minus the ones the engine controls.
pub fn header_map(list: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    map.insert(header::USER_AGENT, HeaderValue::from_static(concat!("Wormhole/", env!("CARGO_PKG_VERSION"))));
    map.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    for (k, v) in list {
        let managed = ["host", "range", "if-range", "accept-encoding", "connection", "content-length", "transfer-encoding"];
        if managed.contains(&k.to_ascii_lowercase().as_str()) {
            continue;
        }
        if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            map.insert(k, v);
        }
    }
    map
}

/// Removes login details before a request goes to a different site.
pub fn strip_credentials(map: &mut HeaderMap) {
    for h in [header::COOKIE, header::AUTHORIZATION, header::PROXY_AUTHORIZATION] {
        map.remove(h);
    }
}

struct AddrStat {
    addr: SocketAddr,
    active: usize,
    /// Typical bytes per second of one connection here; 0 until measured.
    speed: f64,
    worked: bool,
    banned_until: Option<Instant>,
}

/// Every address the host resolves to, favouring those that prove fast.
pub struct Addresses(Mutex<Vec<AddrStat>>);

impl Addresses {
    pub fn new(primary: SocketAddr, all: &[SocketAddr], spread: bool) -> Self {
        let rest = all.iter().copied().filter(|a| spread && *a != primary).take(7);
        let stat = |addr| AddrStat { addr, active: 0, speed: 0.0, worked: addr == primary, banned_until: None };
        Self(Mutex::new(std::iter::once(primary).chain(rest).map(stat).collect()))
    }

    pub fn pick(&self) -> SocketAddr {
        let now = Instant::now();
        let mut v = self.0.lock().unwrap();
        let best = v.iter().map(|a| a.speed).fold(1.0, f64::max);
        // Load each address in proportion to the square of its speed. Unmeasured
        // addresses count as average until a sample arrives.
        let load = |a: &AddrStat| {
            let rel = if a.speed > 0.0 { a.speed / best } else { 0.7 };
            (a.active + 1) as f64 / (rel * rel).max(0.001)
        };
        let at = (0..v.len())
            .filter(|&i| v[i].banned_until.is_none_or(|t| now >= t))
            .min_by(|&a, &b| load(&v[a]).total_cmp(&load(&v[b])))
            .unwrap_or(0);
        v[at].active += 1;
        v[at].addr
    }

    pub fn done(&self, addr: SocketAddr) {
        self.with(addr, |a| a.active = a.active.saturating_sub(1));
    }

    pub fn sample(&self, addr: SocketAddr, speed: f64) {
        self.with(addr, |a| {
            a.worked = true;
            a.speed = if a.speed == 0.0 { speed } else { a.speed * 0.7 + speed * 0.3 };
        });
    }

    /// Records a failure. Returns true if this address had been working, which
    /// suggests a connection limit instead of a dead address.
    pub fn failed(&self, addr: SocketAddr) -> bool {
        let mut worked = false;
        self.with(addr, |a| {
            worked = a.worked;
            if !a.worked {
                a.banned_until = Some(Instant::now() + Duration::from_secs(120));
            }
        });
        worked
    }

    pub fn ban(&self, addr: SocketAddr) {
        self.with(addr, |a| a.banned_until = Some(Instant::now() + Duration::from_secs(3600)));
    }

    pub fn is_only(&self) -> bool {
        let now = Instant::now();
        self.0.lock().unwrap().iter().filter(|a| a.banned_until.is_none_or(|t| now >= t)).count() <= 1
    }

    fn with(&self, addr: SocketAddr, f: impl FnOnce(&mut AddrStat)) {
        if let Some(a) = self.0.lock().unwrap().iter_mut().find(|a| a.addr == addr) {
            f(a);
        }
    }
}

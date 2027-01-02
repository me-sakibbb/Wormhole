//! Connections over any route and protocol, one download piece at a time.
use crate::error::{Error, Result};
use crate::route::{Protocol, Route, Via};
use bytes::{Buf, Bytes};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::{http1, http2};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, StatusCode};
use crate::Form;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::ServerName;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::TlsConnector;
use tokio_util::io::StreamReader;
use url::Url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REPLY_TIMEOUT: Duration = Duration::from_secs(25);

/// Shared so that new connections can resume earlier TLS sessions.
fn tls(protocol: Protocol) -> Result<Arc<rustls::ClientConfig>> {
    type Shared = OnceLock<std::result::Result<Arc<rustls::ClientConfig>, String>>;
    static TLS: [Shared; 3] = [const { OnceLock::new() }; 3];
    let build = || {
        use rustls_platform_verifier::BuilderVerifierExt;
        #[allow(deprecated)] // Only lacks post-quantum key exchange; the alternative needs extra build tools.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .and_then(|b| b.with_platform_verifier())
            .map_err(|e| e.to_string())?
            .with_no_client_auth();
        config.alpn_protocols = vec![match protocol {
            Protocol::H1 => b"http/1.1".to_vec(),
            Protocol::H2 => b"h2".to_vec(),
            Protocol::H3 => b"h3".to_vec(),
        }];
        Ok(Arc::new(config))
    };
    TLS[protocol as usize].get_or_init(build).clone().map_err(Error::Network)
}

/// For FTP, which has no versions of HTTP to agree on.
pub(crate) fn plain_tls() -> Result<Arc<rustls::ClientConfig>> {
    static PLAIN: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(c) = PLAIN.get() {
        return Ok(c.clone());
    }
    let mut config = (*tls(Protocol::H1)?).clone();
    config.alpn_protocols.clear();
    Ok(PLAIN.get_or_init(|| Arc::new(config)).clone())
}

/// Loads the certificates of this PC ahead of the first secure connection.
pub fn prepare_tls() {
    let _ = tls(Protocol::H1);
}

fn net(e: impl std::fmt::Display) -> Error {
    Error::Network(e.to_string())
}

/// Tells a certificate that Windows does not accept from other trouble.
pub(crate) fn untrusted(url: &Url, e: &std::io::Error) -> Option<Error> {
    use rustls::CertificateError::*;
    let rustls::Error::InvalidCertificate(why) = e.get_ref()?.downcast_ref::<rustls::Error>()? else { return None };
    let why = match why {
        Expired | ExpiredContext { .. } => "has expired".into(),
        NotValidYet | NotValidYetContext { .. } => "is not valid yet".into(),
        NotValidForName | NotValidForNameContext { .. } => "belongs to another site".into(),
        Revoked => "has been withdrawn".into(),
        UnknownIssuer => "comes from an unknown issuer".into(),
        other => format!("was refused by Windows ({other:?})"),
    };
    Some(Error::Certificate { host: url.host_str().unwrap_or_default().into(), why })
}

enum Sender {
    H1(http1::SendRequest<Full<Bytes>>),
    H2(http2::SendRequest<Full<Bytes>>),
    H3(Box<h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>>),
}

pub enum Body {
    Hyper(Incoming),
    H3(Box<h3::client::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>>),
    /// Compressed on the way, although we ask for plain data.
    Packed(Pin<Box<dyn AsyncRead + Send>>),
    /// The first bytes have already been looked at.
    Begun(Bytes, Box<Body>),
    Over,
}

impl Body {
    /// Undoes a compression of the whole reply. None for one that we do not know.
    pub fn unpack(self, encoding: &str) -> Option<Self> {
        use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder, ZstdDecoder};
        let Body::Hyper(b) = self else { return None };
        let plain = StreamReader::new(b.map_err(std::io::Error::other).into_data_stream());
        Some(Body::Packed(match encoding {
            "gzip" | "x-gzip" => {
                let mut d = GzipDecoder::new(plain);
                d.multiple_members(true);
                Box::pin(d)
            }
            "deflate" => Box::pin(ZlibDecoder::new(plain)),
            "br" => Box::pin(BrotliDecoder::new(plain)),
            "zstd" => Box::pin(ZstdDecoder::new(plain)),
            _ => return None,
        }))
    }

    /// The next bytes, or None at a clean end.
    pub async fn next(&mut self) -> Option<std::result::Result<Bytes, String>> {
        match self {
            Body::Hyper(b) => loop {
                return match b.frame().await? {
                    Err(e) => Some(Err(e.to_string())),
                    Ok(f) => match f.into_data() {
                        Ok(d) => Some(Ok(d)),
                        Err(_) => continue, // Trailers
                    },
                };
            },
            Body::H3(s) => match s.recv_data().await {
                Ok(Some(mut d)) => Some(Ok(d.copy_to_bytes(d.remaining()))),
                Ok(None) => None,
                Err(e) => Some(Err(e.to_string())),
            },
            Body::Begun(..) => {
                let Body::Begun(first, rest) = std::mem::replace(self, Body::Over) else { unreachable!() };
                *self = *rest;
                Some(Ok(first))
            }
            Body::Over => None,
            Body::Packed(r) => {
                let mut some = bytes::BytesMut::with_capacity(256 << 10);
                match r.read_buf(&mut some).await {
                    Ok(0) => None,
                    Ok(_) => Some(Ok(some.freeze())),
                    Err(e) => Some(Err(format!("the compressed data is damaged: {e}"))),
                }
            }
        }
    }
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

pub struct Conn {
    sender: Sender,
    pub route: Route,
    /// Time the server took to accept the connection, about one round trip.
    pub distance: Duration,
}

impl Conn {
    pub async fn open(url: &Url, route: Route) -> Result<Self> {
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_string();
        let secure = url.scheme() == "https";
        let begun = std::time::Instant::now();
        if route.protocol == Protocol::H3 {
            let sender = tokio::time::timeout(CONNECT_TIMEOUT, open_h3(&host, route.addr)).await.map_err(|_| net("timed out"))??;
            return Ok(Self { sender: Sender::H3(Box::new(sender)), route, distance: begun.elapsed() });
        }
        let fail = |source| Error::Connect { host: host.clone(), source };
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, tcp(url, &host, &route))
            .await
            .map_err(|_| fail(std::io::ErrorKind::TimedOut.into()))?
            .map_err(fail)?;
        let distance = begun.elapsed();
        let _ = tcp.set_nodelay(true);
        // SO_RCVBUF is deliberately untouched: setting it turns off Windows auto-tuning.
        let sender = if secure {
            let name = ServerName::try_from(host).map_err(net)?;
            let connector = TlsConnector::from(tls(route.protocol)?);
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, tcp))
                .await
                .map_err(|_| net("TLS handshake timed out"))?
                .map_err(|e| untrusted(url, &e).unwrap_or_else(|| net(e)))?;
            if route.protocol == Protocol::H2 && stream.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err(net("server does not offer HTTP/2"));
            }
            handshake(TokioIo::new(stream), route.protocol).await?
        } else {
            handshake(TokioIo::new(tcp), route.protocol).await?
        };
        Ok(Self { sender, route, distance })
    }

    /// Races several routes, starting a new attempt every 250 ms.
    pub async fn open_any(url: &Url, routes: Vec<Route>) -> Result<Self> {
        let mut tries = tokio::task::JoinSet::new();
        let mut last = None;
        let mut next = routes.into_iter();
        loop {
            if let Some(route) = next.next() {
                let url = url.clone();
                tries.spawn(async move { Self::open(&url, route).await });
            }
            let wait = if next.len() > 0 { Duration::from_millis(250) } else { Duration::from_secs(60) };
            match tokio::time::timeout(wait, tries.join_next()).await {
                Ok(Some(Ok(Ok(conn)))) => return Ok(conn),
                Ok(Some(Ok(Err(e)))) => last = Some(e),
                Ok(None) if next.len() == 0 => return Err(last.unwrap_or_else(|| net("no server address"))),
                _ => {}
            }
        }
    }

    /// Whether the connection survived the previous request.
    pub async fn reusable(&mut self) -> bool {
        match &mut self.sender {
            Sender::H1(s) => matches!(tokio::time::timeout(Duration::from_millis(50), s.ready()).await, Ok(Ok(()))),
            Sender::H2(s) => s.is_ready(),
            Sender::H3(_) => true, // A dead one shows up as a failed request, which is retried.
        }
    }

    pub async fn get(&mut self, url: &Url, headers: &HeaderMap, range: Option<(u64, Option<u64>)>) -> Result<Reply> {
        self.ask(url, headers, range, None).await
    }

    /// Sends a form.
    pub async fn post(&mut self, url: &Url, headers: &HeaderMap, form: &Form) -> Result<Reply> {
        self.ask(url, headers, None, Some(form)).await
    }

    async fn ask(&mut self, url: &Url, headers: &HeaderMap, range: Option<(u64, Option<u64>)>, form: Option<&Form>) -> Result<Reply> {
        let bad = |e: &dyn std::fmt::Display| Error::Url(e.to_string());
        // HTTP/2 and 3 carry the site in the address itself instead of a Host header.
        let whole = !matches!(self.sender, Sender::H1(_));
        let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let target = if whole { format!("{}://{host}{path}", url.scheme()) } else { path.to_string() };
        let method = if form.is_some() { Method::POST } else { Method::GET };
        let mut req = Request::builder().method(method).uri(target).body(()).map_err(|e| bad(&e))?;
        let h = req.headers_mut();
        *h = headers.clone();
        if !whole {
            h.insert(header::HOST, HeaderValue::from_str(host).map_err(|e| bad(&e))?);
        }
        // Compressed replies would make byte offsets meaningless.
        h.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        if let Some((from, to)) = range {
            let v = match to {
                Some(end) => format!("bytes={from}-{}", end - 1),
                None => format!("bytes={from}-"),
            };
            h.insert(header::RANGE, HeaderValue::from_str(&v).unwrap());
        }
        let body = form.map_or_else(Bytes::new, |f| Bytes::copy_from_slice(&f.data));
        if let Some(f) = form {
            h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&f.mime).map_err(|e| bad(&e))?);
            h.insert(header::CONTENT_LENGTH, body.len().into());
        }
        let send = async {
            match &mut self.sender {
                Sender::H1(s) => s.send_request(req.map(|_| Full::new(body))).await.map(hyper_reply).map_err(net),
                Sender::H2(s) => s.send_request(req.map(|_| Full::new(body))).await.map(hyper_reply).map_err(net),
                Sender::H3(s) => {
                    let mut stream = s.send_request(req).await.map_err(net)?;
                    if !body.is_empty() {
                        stream.send_data(body).await.map_err(net)?;
                    }
                    stream.finish().await.map_err(net)?;
                    let (parts, ()) = stream.recv_response().await.map_err(net)?.into_parts();
                    Ok(Reply { status: parts.status, headers: parts.headers, body: Body::H3(Box::new(stream)) })
                }
            }
        };
        tokio::time::timeout(REPLY_TIMEOUT, send).await.map_err(|_| net("server did not reply in time"))?
    }
}

fn hyper_reply(r: hyper::Response<Incoming>) -> Reply {
    let (parts, body) = r.into_parts();
    Reply { status: parts.status, headers: parts.headers, body: Body::Hyper(body) }
}

async fn handshake<S>(io: S, protocol: Protocol) -> Result<Sender>
where
    S: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    if protocol == Protocol::H2 {
        let (sender, conn) = http2::Builder::new(TokioExecutor::new())
            // Each connection carries one large reply, so leave flow control to TCP.
            .initial_stream_window_size(16 << 20)
            .initial_connection_window_size(16 << 20)
            .max_frame_size(1 << 20)
            .handshake(io)
            .await
            .map_err(net)?;
        tokio::spawn(conn);
        return Ok(Sender::H2(sender));
    }
    let (sender, conn) = http1::Builder::new().max_buf_size(1 << 20).handshake(io).await.map_err(net)?;
    tokio::spawn(conn);
    Ok(Sender::H1(sender))
}

async fn open_h3(host: &str, addr: SocketAddr) -> Result<h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>> {
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls(Protocol::H3)?).map_err(net)?;
    let mut transport = quinn::TransportConfig::default();
    transport.stream_receive_window((16u32 << 20).into()).receive_window((16u32 << 20).into());
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(transport));
    let local: SocketAddr = if addr.is_ipv6() { ([0u16; 8], 0).into() } else { ([0u8; 4], 0).into() };
    // One socket per connection, so that they do not share a receive queue.
    let endpoint = quinn::Endpoint::client(local).map_err(net)?;
    let conn = endpoint.connect_with(config, addr, host).map_err(net)?.await.map_err(net)?;
    let (mut driver, sender) = h3::client::new(h3_quinn::Connection::new(conn)).await.map_err(net)?;
    tokio::spawn(async move { std::future::poll_fn(|cx| driver.poll_close(cx)).await });
    Ok(sender)
}

async fn tcp(url: &Url, host: &str, route: &Route) -> std::io::Result<TcpStream> {
    match &route.via {
        Via::Direct => TcpStream::connect(route.addr).await,
        Via::Nic(nic) => {
            let none = || std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "adapter has no matching address");
            let (socket, local): (_, SocketAddr) = match route.addr {
                SocketAddr::V4(_) => (TcpSocket::new_v4()?, (nic.v4.ok_or_else(none)?, 0).into()),
                SocketAddr::V6(_) => (TcpSocket::new_v6()?, (nic.v6.ok_or_else(none)?, 0).into()),
            };
            crate::nic::send_through(&socket, nic.index, route.addr.is_ipv6())?;
            socket.bind(local)?;
            socket.connect(route.addr).await
        }
        Via::Proxy(proxy) => {
            let port = url.port_or_known_default().unwrap_or(443);
            through_proxy(proxy, host, port).await
        }
    }
}

async fn through_proxy(proxy: &Url, host: &str, port: u16) -> std::io::Result<TcpStream> {
    let bad = |m: &str| std::io::Error::other(format!("proxy: {m}"));
    let at = proxy.host_str().ok_or_else(|| bad("missing host"))?.trim_matches(['[', ']']);
    let socks = proxy.scheme().starts_with("socks5");
    let mut s = TcpStream::connect((at, proxy.port().unwrap_or(if socks { 1080 } else { 8080 }))).await?;
    let decode = |t: &str| percent_encoding::percent_decode_str(t).collect::<Vec<u8>>();
    let (user, password) = (decode(proxy.username()), decode(proxy.password().unwrap_or("")));
    if !socks {
        let name = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
        let mut head = format!("CONNECT {name} HTTP/1.1\r\nHost: {name}\r\n");
        if !user.is_empty() {
            let both = [&user[..], b":", &password[..]].concat();
            head.push_str(&format!("Proxy-Authorization: Basic {}\r\n", base64(&both)));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).await?;
        // Byte by byte, so nothing belonging to the tunnel is swallowed.
        let mut reply = Vec::new();
        while !reply.ends_with(b"\r\n\r\n") {
            if reply.len() > 16 << 10 {
                return Err(bad("reply too long"));
            }
            reply.push(s.read_u8().await?);
        }
        let ok = reply.starts_with(b"HTTP/1.") && reply.get(9..12) == Some(b"200");
        return if ok { Ok(s) } else { Err(bad("refused the connection")) };
    }
    if [&user, &password].iter().any(|v| v.len() > 255) || host.len() > 255 {
        return Err(bad("name too long"));
    }
    let method = if user.is_empty() { 0 } else { 2 };
    s.write_all(&[5, 1, method]).await?;
    let mut two = [0; 2];
    s.read_exact(&mut two).await?;
    if two != [5, method] {
        return Err(bad("login method refused"));
    }
    if method == 2 {
        let login = [&[1, user.len() as u8][..], &user, &[password.len() as u8], &password].concat();
        s.write_all(&login).await?;
        s.read_exact(&mut two).await?;
        if two[1] != 0 {
            return Err(bad("login refused"));
        }
    }
    let ask = [&[5, 1, 0, 3, host.len() as u8][..], host.as_bytes(), &port.to_be_bytes()].concat();
    s.write_all(&ask).await?;
    let mut head = [0; 4];
    s.read_exact(&mut head).await?;
    if head[1] != 0 {
        return Err(bad("could not reach the server"));
    }
    let rest = match head[3] {
        1 => 4,
        4 => 16,
        3 => s.read_u8().await? as usize,
        _ => return Err(bad("unexpected reply")),
    };
    s.read_exact(&mut vec![0; rest + 2]).await?;
    Ok(s)
}

pub(crate) fn base64(data: &[u8]) -> String {
    const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = c.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - c.len()));
        for i in 0..4 {
            out.push(if i <= c.len() { SET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub async fn resolve(url: &Url) -> Result<Vec<SocketAddr>> {
    let host = url.host_str().ok_or_else(|| Error::Url("missing host".into()))?;
    let port = url.port_or_known_default().or((url.scheme() == "ftps").then_some(990)).ok_or_else(|| Error::Url("unsupported address type".into()))?;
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

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_known_values() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("user:pass", "dXNlcjpwYXNz")] {
            assert_eq!(super::base64(a.as_bytes()), b);
        }
    }
}

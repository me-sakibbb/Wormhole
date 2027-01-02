//! Files from FTP servers. They come over one connection, because many of these servers allow
//! each visitor only one or two.
use crate::connection::{plain_tls, resolve, untrusted};
use crate::download::finish;
use crate::journal::{Journal, META, PART, with_suffix};
use crate::{Cause, Error, Options, Outcome, Piece, Progress, Request, Result, filename, platform, writer};
use percent_encoding::percent_decode_str;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use url::Url;

const CONNECT: Duration = Duration::from_secs(10);
const STALL: Duration = Duration::from_secs(30);
/// How often the progress is saved.
const SAVE: Duration = Duration::from_secs(3);

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

pub fn handles(url: &Url) -> bool {
    matches!(url.scheme(), "ftp" | "ftps")
}

fn net(e: impl std::fmt::Display) -> Error {
    Error::Network(e.to_string())
}

async fn within<T>(time: Duration, f: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(time, f).await.unwrap_or_else(|_| Err(net("the server did not reply in time")))
}

/// Everything that goes into a command. Line ends would smuggle in further commands.
fn clean(text: &str) -> Result<String> {
    let text = String::from_utf8_lossy(&percent_decode_str(text).collect::<Vec<_>>()).into_owned();
    if text.contains(['\r', '\n', '\0']) { Err(Error::Url("it contains line breaks".into())) } else { Ok(text) }
}

/// What a refusal means.
fn refusal(code: u16, text: &str) -> Error {
    match code {
        530 | 532 | 430 => Error::Known(Cause::Login, format!("The FTP server answered: {text}. Put the name and password into the address, as in ftp://name:password@server/file.")),
        550 | 553 => Error::Status(404),
        // Too many visitors, or some other trouble that passes.
        400..=499 => Error::Busy(503, Duration::from_secs(5)),
        _ => Error::Protocol(format!("the FTP server answered: {text}")),
    }
}

struct Ftp {
    io: BufReader<Box<dyn Io>>,
    addr: SocketAddr,
    /// The name to check certificates against, if the connection is encrypted.
    secure: Option<String>,
}

impl Ftp {
    async fn open(url: &Url) -> Result<Self> {
        let host = url.host_str().ok_or_else(|| Error::Url("missing host".into()))?.trim_matches(['[', ']']).to_string();
        let mut last = None;
        for addr in resolve(url).await? {
            let tcp = match tokio::time::timeout(CONNECT, TcpStream::connect(addr)).await {
                Ok(Ok(t)) => t,
                Ok(Err(source)) => {
                    last = Some(Error::Connect { host: host.clone(), source });
                    continue;
                }
                Err(_) => {
                    last = Some(Error::Connect { host: host.clone(), source: std::io::ErrorKind::TimedOut.into() });
                    continue;
                }
            };
            let must = url.scheme() == "ftps";
            let plain = |io: Box<dyn Io>| Ftp { io: BufReader::new(io), addr, secure: None };
            // Port 990 is encrypted from the first byte.
            if must && addr.port() == 990 {
                let mut f = plain(encrypt(tcp, &host, url).await?);
                f.secure = Some(host);
                f.expect(&[220]).await?;
                return f.private().await;
            }
            let mut f = plain(Box::new(tcp));
            f.expect(&[220]).await?;
            let (code, text) = f.ask("AUTH TLS").await?;
            if code != 234 {
                return if must { Err(Error::Protocol(format!("the FTP server offers no encryption: {text}"))) } else { Ok(f) };
            }
            return match encrypt(f.io.into_inner(), &host, url).await {
                Ok(io) => Ftp { io: BufReader::new(io), addr, secure: Some(host) }.private().await,
                Err(e) if must => Err(e),
                // An ordinary FTP address promises no encryption, and many servers have made-up certificates.
                Err(_) => {
                    let again = TcpStream::connect(addr).await.map_err(|source| Error::Connect { host, source })?;
                    let mut f = plain(Box::new(again));
                    f.expect(&[220]).await?;
                    Ok(f)
                }
            };
        }
        Err(last.unwrap_or_else(|| net("the server has no address")))
    }

    /// Encrypts the data as well.
    async fn private(mut self) -> Result<Self> {
        self.ask("PBSZ 0").await?;
        let (code, text) = self.ask("PROT P").await?;
        if code == 200 { Ok(self) } else { Err(Error::Protocol(format!("the FTP server does not encrypt files: {text}"))) }
    }

    /// The reply can have several lines: "220-", then any text, then "220 ".
    async fn reply(&mut self) -> Result<(u16, String)> {
        let read = async {
            let (mut first, mut all) = (None::<u16>, 0);
            loop {
                let mut line = Vec::new();
                let n = (&mut self.io).take(8192).read_until(b'\n', &mut line).await.map_err(net)?;
                all += n;
                if n == 0 {
                    return Err(net("the FTP server hung up"));
                }
                if all > 256 << 10 {
                    return Err(Error::Protocol("the FTP server talks without end".into()));
                }
                let line = String::from_utf8_lossy(&line).trim_end().to_string();
                let code = line.get(..3).and_then(|c| c.parse::<u16>().ok());
                // Only the first line must have a number; those in between are free text.
                let code_of_all = first.or(code).ok_or_else(|| Error::Protocol("this is no FTP server".into()))?;
                first = Some(code_of_all);
                if code == Some(code_of_all) && line.as_bytes().get(3) != Some(&b'-') {
                    return Ok((code_of_all, line[3..].trim().to_string()));
                }
            }
        };
        within(STALL, read).await
    }

    async fn ask(&mut self, command: &str) -> Result<(u16, String)> {
        let line = format!("{command}\r\n");
        within(STALL, async { self.io.get_mut().write_all(line.as_bytes()).await.map_err(net)?; self.io.get_mut().flush().await.map_err(net) }).await?;
        self.reply().await
    }

    async fn expect(&mut self, good: &[u16]) -> Result<u16> {
        let (code, text) = self.reply().await?;
        if good.contains(&code) { Ok(code) } else { Err(refusal(code, &text)) }
    }

    async fn login(&mut self, url: &Url) -> Result<()> {
        let (user, password) = match url.username() {
            "" => ("anonymous".into(), "anonymous@".into()),
            u => (clean(u)?, clean(url.password().unwrap_or(""))?),
        };
        let (mut code, mut text) = self.ask(&format!("USER {user}")).await?;
        if code == 331 {
            (code, text) = self.ask(&format!("PASS {password}")).await?;
        }
        if !matches!(code, 230 | 202) {
            return Err(refusal(code, &text));
        }
        let (code, text) = self.ask("TYPE I").await?;
        if code == 200 { Ok(()) } else { Err(refusal(code, &text)) }
    }

    /// Opens the connection for the file itself.
    async fn data(&mut self) -> Result<TcpStream> {
        let (code, text) = self.ask("EPSV").await?;
        // "Entering Extended Passive Mode (|||6446|)"
        let extended = || text.split("|||").nth(1)?.split('|').next()?.parse::<u16>().ok();
        let port = match extended().filter(|_| code == 229) {
            Some(p) => p,
            None => {
                let (code, text) = self.ask("PASV").await?;
                // "(192,168,1,2,19,137)": four numbers for the address and two for the port. The
                // address is often one of the server's own network, so the known one is used.
                let numbers: Vec<u16> = text.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
                match numbers.as_slice() {
                    [.., a @ 0..=255, b @ 0..=255] if code == 227 && numbers.len() >= 6 => a << 8 | b,
                    _ => return Err(refusal(code, &text)),
                }
            }
        };
        let to = SocketAddr::new(self.addr.ip(), port);
        within(CONNECT, async { TcpStream::connect(to).await.map_err(net) }).await
    }
}

async fn encrypt(io: impl Io + 'static, host: &str, url: &Url) -> Result<Box<dyn Io>> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| Error::Url(e.to_string()))?;
    let shake = async { TlsConnector::from(plain_tls()?).connect(name, io).await.map_err(|e| untrusted(url, &e).unwrap_or_else(|| net(e))) };
    Ok(Box::new(within(CONNECT, shake).await?))
}

struct Job<'a> {
    req: &'a Request,
    opts: &'a Options,
    url: &'a Url,
    progress: &'a watch::Sender<Progress>,
    cancel: &'a CancellationToken,
    target: Option<PathBuf>,
    received: u64,
    resumed_from: Option<u64>,
}

pub async fn download(req: Request, opts: Options, url: Url, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<Outcome> {
    fs::create_dir_all(&req.dir)?;
    let _awake = platform::KeepAwake::new();
    let started = Instant::now();
    let mut job = Job { target: Journal::find(&req.dir, req.key()), req: &req, opts: &opts, url: &url, progress: &progress, cancel: &cancel, received: 0, resumed_from: None };
    let mut failures = 0u32;
    loop {
        let before = job.received;
        let e = match job.attempt().await {
            Ok((path, bytes)) => {
                return Ok(Outcome {
                    path,
                    bytes,
                    received: job.received,
                    elapsed: started.elapsed(),
                    resumed_from: job.resumed_from.unwrap_or(0),
                    peak_connections: 1,
                    etag: None,
                    copied: false,
                    routes: vec![],
                    extra: vec![],
                    note: None,
                });
            }
            Err(e) => e,
        };
        failures = if job.received > before { 1 } else { failures + 1 };
        if !e.is_transient() || failures > 5 {
            return Err(e);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(250 << failures)) => {}
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        }
    }
}

impl Job<'_> {
    async fn attempt(&mut self) -> Result<(PathBuf, u64)> {
        let (cancel, target) = (self.cancel, self.target.clone());
        let done = {
            let mut run = std::pin::pin!(self.transfer());
            tokio::select! {
                r = &mut run => r,
                // It stops by itself and saves how far it got, unless the server keeps it waiting.
                _ = cancel.cancelled() => tokio::time::timeout(Duration::from_secs(1), run).await.unwrap_or(Err(Error::Cancelled)),
            }
        };
        if let Err(e) = &done
            && let Some(t) = self.target.clone().or(target)
            && !with_suffix(&t, META).exists()
        {
            // Nothing that could be continued.
            let _ = fs::remove_file(with_suffix(&t, PART));
            self.target = None;
            crate::log::note(format!("ftp: {e}"));
        }
        done
    }

    async fn transfer(&mut self) -> Result<(PathBuf, u64)> {
        let mut ftp = Ftp::open(self.url).await?;
        ftp.login(self.url).await?;
        // Most servers take a path from the top, as it is in the address. Others want it from the
        // folder that the login leads to.
        let path = clean(self.url.path().split(";type=").next().unwrap_or_default())?;
        if path.ends_with('/') {
            return Err(Error::Known(Cause::Unreadable, "This address leads to a folder. Wormhole can only download single files from FTP servers.".into()));
        }
        let mut path = path;
        let mut size = ftp.ask(&format!("SIZE {path}")).await?;
        if size.0 == 550
            && let Some(short) = path.strip_prefix('/').map(str::to_owned)
        {
            let other = ftp.ask(&format!("SIZE {short}")).await?;
            if other.0 == 213 {
                (size, path) = (other, short);
            }
        }
        let len = size.1.parse::<u64>().ok().filter(|_| size.0 == 213);
        let (code, text) = ftp.ask(&format!("MDTM {path}")).await?;
        let date = (code == 213).then_some(text);

        let saved = self.target.as_deref().and_then(Journal::load);
        let fits = |j: &Journal| Some(j.len) == len && (j.last_modified == date || j.last_modified.is_none() || date.is_none());
        let old = saved.as_ref().filter(|j| fits(j)).map_or(0, |j| j.done.first().map_or(0, |d| d.1));
        let data = ftp.data().await?;
        // Continues where the file broke off, if the server can.
        let from = if old > 0 && ftp.ask(&format!("REST {old}")).await?.0 == 350 { old } else { 0 };
        let (code, text) = ftp.ask(&format!("RETR {path}")).await?;
        if !matches!(code, 125 | 150) {
            return Err(refusal(code, &text));
        }
        let mut data: Box<dyn Io> = match &ftp.secure {
            Some(host) => encrypt(data, host, self.url).await?,
            None => Box::new(data),
        };

        if saved.is_some()
            && from == 0
            && let Some(t) = self.target.take()
        {
            Journal::remove(&t);
            let _ = fs::remove_file(with_suffix(&t, PART));
        }
        let target = match &self.target {
            Some(t) => t.clone(),
            None => {
                let name = self.req.name.as_deref().map_or_else(|| filename::from_response(None, self.url, None), filename::sanitise);
                filename::claim(&self.req.dir, &name)?
            }
        };
        self.target = Some(target.clone());
        self.resumed_from.get_or_insert(from);
        if let (Some(len), Some(free)) = (len, writer::free_space(&self.req.dir))
            && len - from > free
        {
            return Err(Error::NoSpace { need: len - from, free });
        }
        if len.is_some_and(|l| l > platform::LARGEST_ON_FAT32) && platform::is_fat32(&self.req.dir) {
            return Err(Error::Disk(std::io::Error::from_raw_os_error(223)));
        }
        let part = with_suffix(&target, PART);
        writer::prepare(&part, len, true)?;
        platform::mark_of_the_web(&part, self.url);
        let mut file = tokio::fs::OpenOptions::new().write(true).open(&part).await?;
        file.seek(std::io::SeekFrom::Start(from)).await?;

        let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut journal = Journal { version: 1, url: self.req.key().into(), name: name.clone(), len: len.unwrap_or(0), etag: None, last_modified: date, done: vec![], mime: None, sha256: None };
        let save = async |journal: &mut Journal, at: u64| -> Result<()> {
            if len.is_none() || at == 0 {
                return Ok(()); // There would be no telling whether it is still the same file.
            }
            journal.done = vec![(0, at)];
            let (j, t) = (journal.clone(), target.clone());
            Ok(tokio::task::spawn_blocking(move || j.save(&t, None)).await.map_err(net)??)
        };
        let (mut at, mut buf) = (from, vec![0; 1 << 20]);
        let (mut saved_at, mut shown, mut before) = (Instant::now(), Instant::now(), self.received);
        let mut speed = 0;
        let problem = loop {
            let n = tokio::select! {
                r = tokio::time::timeout(STALL, data.read(&mut buf)) => match r {
                    Err(_) => break Some(net("the server stopped sending")),
                    // Encrypted connections often end without the proper goodbye.
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => 0,
                    Ok(Err(e)) => break Some(net(e)),
                    Ok(Ok(n)) => n,
                },
                _ = self.cancel.cancelled() => break Some(Error::Cancelled),
            };
            if n == 0 {
                break None;
            }
            if len.is_some_and(|l| at + n as u64 > l) {
                break Some(Error::Changed);
            }
            file.write_all(&buf[..n]).await?;
            at += n as u64;
            self.received += n as u64;
            tokio::select! {
                _ = self.opts.limiter.take(n) => {}
                _ = self.cancel.cancelled() => break Some(Error::Cancelled),
            }
            let since = shown.elapsed();
            if since > Duration::from_millis(100) || at == n as u64 {
                speed = ((self.received - before) as f64 / since.as_secs_f64().max(0.01)) as u64;
                (shown, before) = (Instant::now(), self.received);
                self.report(&name, len, at, speed);
            }
            if saved_at.elapsed() > SAVE {
                file.flush().await?;
                save(&mut journal, at).await?;
                saved_at = Instant::now();
            }
        };
        file.flush().await?;
        drop(file);
        self.report(&name, len, at, speed);
        if problem.is_none() {
            // The server says whether that was all of it.
            let (code, text) = match ftp.reply().await {
                Err(_) if len == Some(at) => (226, String::new()),
                r => r?,
            };
            if matches!(code, 226 | 250) && len.is_none_or(|l| l == at) {
                let expected = self.req.sha256.clone();
                let length = len.is_none().then_some(at);
                let path = tokio::task::spawn_blocking(move || finish(&part, None, &target, length, expected, None, true, false)).await.map_err(net)??;
                return Ok((path, at));
            }
            save(&mut journal, at).await?;
            return Err(net(format!("the transfer broke off: {text}")));
        }
        if !matches!(problem, Some(Error::Changed)) {
            save(&mut journal, at).await?;
        }
        Err(problem.expect("just checked"))
    }

    fn report(&self, name: &str, total: Option<u64>, at: u64, speed: u64) {
        self.progress.send_replace(Progress {
            name: name.into(),
            total,
            done: at,
            received: self.received,
            connections: 1,
            pieces: total.map(|end| Piece { start: 0, pos: at, end, speed }).into_iter().collect(),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_cannot_be_smuggled_in() {
        assert_eq!(clean("/a%20b").unwrap(), "/a b");
        assert!(clean("/a%0D%0ADELE%20x").is_err());
    }

    #[test]
    fn refusals_have_a_meaning() {
        assert!(matches!(refusal(530, "no"), Error::Known(Cause::Login, _)));
        assert!(matches!(refusal(550, "no"), Error::Status(404)));
        assert!(refusal(421, "full").is_transient() && !refusal(502, "what").is_transient());
    }
}

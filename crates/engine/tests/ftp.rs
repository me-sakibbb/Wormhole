//! A small FTP server with the faults that real ones have.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Cause, Error, Options, Outcome, Progress, Request, Result, download};

#[derive(Default, Clone, Copy)]
struct Faults {
    no_epsv: bool,
    no_size: bool,
    no_rest: bool,
    /// Paths only count from the login's own folder.
    relative: bool,
    /// The first transfers end after this many bytes.
    cut: Option<(usize, usize)>,
    slow: bool,
}

fn contents() -> Vec<u8> {
    (0..3_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect()
}

async fn serve(tcp: TcpStream, f: Faults, transfers: Arc<AtomicUsize>) -> std::io::Result<()> {
    let (read, mut write) = tcp.into_split();
    let mut lines = BufReader::new(read).lines();
    write.write_all(b"220-Welcome\r\n to this\r\n220 server\r\n").await?;
    let (mut data, mut rest, mut user) = (None, 0, String::new());
    while let Some(line) = lines.next_line().await? {
        let (command, arg) = line.split_once(' ').unwrap_or((&line, ""));
        let known = arg == "dir/my file.bin" || !f.relative && arg == "/dir/my file.bin";
        let reply = match command {
            "AUTH" => "502 no".to_string(),
            "USER" => { user = arg.into(); "331 password".into() }
            "PASS" if user == "me" && arg == "p@ss" || user == "anonymous" && !f.relative => "230 in".into(),
            "PASS" => "530 wrong".into(),
            "TYPE" => "200 ok".into(),
            "SIZE" if f.no_size => "502 no".into(),
            "SIZE" if known => "213 3000000".into(),
            "MDTM" if known => "213 20260101000000".into(),
            "EPSV" if f.no_epsv => "500 no".into(),
            "EPSV" | "PASV" => {
                let l = TcpListener::bind("127.0.0.1:0").await?;
                let p = l.local_addr()?.port();
                data = Some(l);
                // The wrong address, as behind a router.
                if command == "EPSV" { format!("229 Extended (|||{p}|)") } else { format!("227 Passive (10,0,0,1,{},{})", p >> 8, p & 255) }
            }
            "REST" if f.no_rest => "502 no".into(),
            "REST" => { rest = arg.parse().unwrap(); "350 ok".into() }
            "RETR" if known => {
                write.write_all(b"150 coming\r\n").await?;
                let (mut to, _) = data.take().unwrap().accept().await?;
                let all = contents();
                let n = transfers.fetch_add(1, SeqCst);
                let end = f.cut.filter(|c| n < c.0).map_or(all.len(), |c| (rest + c.1).min(all.len()));
                for c in all[rest..end].chunks(100_000) {
                    to.write_all(c).await?;
                    if f.slow { tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
                }
                rest = 0;
                drop(to);
                if end < all.len() { "426 broken".into() } else { "226 done".into() }
            }
            "RETR" | "SIZE" | "MDTM" => "550 no such file".into(),
            _ => "502 what".into(),
        };
        write.write_all(format!("{reply}\r\n").as_bytes()).await?;
    }
    Ok(())
}

async fn start(f: Faults) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (port, transfers) = (l.local_addr().unwrap().port(), Arc::new(AtomicUsize::new(0)));
    let count = transfers.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            tokio::spawn(serve(tcp, f, count.clone()));
        }
    });
    (port, transfers)
}

async fn get(url: String, dir: &TempDir, cancel: CancellationToken, tx: watch::Sender<Progress>) -> Result<Outcome> {
    let req = Request { url, headers: vec![], dir: dir.path().into(), name: None, sha256: None, existing: None, mirrors: vec![], key: None, form: None };
    download(req, Options { remember_hosts: false, ..Default::default() }, cancel, tx).await
}

#[tokio::test(flavor = "multi_thread")]
async fn files_arrive_whatever_the_server_lacks() {
    let all = [
        Faults::default(),
        Faults { no_epsv: true, ..Default::default() },
        Faults { no_size: true, ..Default::default() },
        Faults { relative: true, ..Default::default() },
        Faults { cut: Some((3, 700_000)), ..Default::default() },
        Faults { cut: Some((1, 700_000)), no_rest: true, ..Default::default() },
    ];
    for (i, f) in all.into_iter().enumerate() {
        let ((port, transfers), dir) = (start(f).await, TempDir::new().unwrap());
        let login = if f.relative { "me:p%40ss@" } else { "" };
        let o = get(format!("ftp://{login}127.0.0.1:{port}/dir/my%20file.bin"), &dir, CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap_or_else(|e| panic!("{i}: {e}"));
        assert_eq!(o.path, dir.path().join("my file.bin"));
        assert!(std::fs::read(&o.path).unwrap() == contents(), "{i}: wrong contents");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "{i}: leftovers");
        if let Some((n, _)) = f.cut {
            assert_eq!(transfers.load(SeqCst), n + 1);
            assert_eq!(o.received, if f.no_rest { 3_700_000 } else { 3_000_000 }, "{i}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_file_continues() {
    let ((port, _), dir) = (start(Faults { slow: true, ..Default::default() }).await, TempDir::new().unwrap());
    let url = format!("ftp://127.0.0.1:{port}/dir/my%20file.bin");
    let (tx, mut rx) = watch::channel(Progress::default());
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        rx.wait_for(|p| p.done > 1_000_000).await.unwrap();
        stop.cancel();
    });
    assert!(matches!(get(url.clone(), &dir, cancel, tx).await, Err(Error::Cancelled)));
    let o = get(url, &dir, CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap();
    assert!(o.resumed_from > 1_000_000 && o.received == 3_000_000 - o.resumed_from, "{} {}", o.resumed_from, o.received);
    assert!(std::fs::read(&o.path).unwrap() == contents());
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_are_explained() {
    let ((port, _), dir) = (start(Faults { relative: true, ..Default::default() }).await, TempDir::new().unwrap());
    let ask = async |address: String| get(address, &dir, CancellationToken::new(), watch::Sender::new(Progress::default())).await.unwrap_err();
    assert!(matches!(ask(format!("ftp://127.0.0.1:{port}/dir/my%20file.bin")).await, Error::Known(Cause::Login, _)));
    assert!(matches!(ask(format!("ftp://me:p%40ss@127.0.0.1:{port}/other")).await, Error::Status(404)));
    assert!(matches!(ask(format!("ftps://me:p%40ss@127.0.0.1:{port}/other")).await, Error::Protocol(_)));
    assert!(matches!(ask(format!("ftp://me:p%40ss@127.0.0.1:{port}/dir/")).await, Error::Known(Cause::Unreadable, _)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "leftovers");
}

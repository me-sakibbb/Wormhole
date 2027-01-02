use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::trace::mark;
use wormhole_engine::{Options, Progress, Request, download};
use wormhole_media::{Choice, Job, Kind, tools};

#[derive(Parser)]
#[command(name = "wormhole", version, about = "Downloads files as fast as the network allows")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download a file. Run it again to resume.
    Get(Box<Get>),
    /// List the networks that --bond can use
    Networks,
    /// Fetch or update the helper programs for video pages
    Tools,
    /// Removes the sparse mark of finished files. `get` starts this, so that it can end sooner.
    #[command(hide = true)]
    Unmark { files: Vec<PathBuf> },
}

#[derive(Args)]
struct Get {
    /// Address, or "-" to stay open and read "FOLDER<Tab>ADDRESS" from each line of the input
    url: String,
    /// Folder to save in
    #[arg(short, long, default_value = ".")]
    dir: PathBuf,
    /// File name (default: chosen by the server)
    #[arg(short, long)]
    output: Option<String>,
    /// Extra request header, "Name: value"
    #[arg(short = 'H', long = "header")]
    headers: Vec<String>,
    /// Expected SHA-256
    #[arg(long)]
    sha256: Option<String>,
    /// Highest number of connections
    #[arg(short = 'x', long, default_value_t = 128, value_parser = clap::value_parser!(u16).range(1..=256))]
    max: u16,
    /// Connections to begin with
    #[arg(short = 's', long, default_value_t = 16, value_parser = clap::value_parser!(u16).range(1..=256))]
    start: u16,
    /// Another address of the same file; needs --sha256 or matching ETags
    #[arg(short, long = "mirror")]
    mirrors: Vec<String>,
    /// Also download through this proxy, "http://..." or "socks5://..."
    #[arg(long = "proxy")]
    proxies: Vec<url::Url>,
    /// Use every connected network at once, including metered ones
    #[arg(long)]
    bond: bool,
    /// Ask public DNS services for more of the site's servers
    #[arg(long)]
    edges: bool,
    /// Try HTTP/2 and HTTP/3 as well
    #[arg(long)]
    race: bool,
    /// Treat the address as a web page with a video
    #[arg(long)]
    page: bool,
    /// Treat the address as an HLS or DASH stream
    #[arg(long, conflicts_with = "page")]
    stream: bool,
    /// Tallest video picture to choose, such as 1080
    #[arg(long, default_value_t = 0)]
    height: u32,
    /// Take only the sound of a video
    #[arg(long)]
    audio: bool,
    /// Save subtitles in this language too, such as "en", or "auto:en" for automatic ones
    #[arg(long)]
    subtitles: Vec<String>,
    /// Show how much each route contributed
    #[arg(short, long)]
    verbose: bool,
    /// Print only the result
    #[arg(short, long)]
    quiet: bool,

    // Switches for measuring one technique at a time.
    /// Keep the starting number of connections
    #[arg(long, help_heading = "Benchmarking")]
    fixed: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_quick_climb: bool,
    #[arg(long, help_heading = "Benchmarking")]
    big_step: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_bold_start: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_steal: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_hedge: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_recycle: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_thrifty: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_fine_pieces: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_preconnect: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_keep_connections: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_mirrors: bool,
    /// Take torrents from peers only
    #[arg(long, help_heading = "Benchmarking")]
    no_web_seeds: bool,
    /// Use only the first server address
    #[arg(long, help_heading = "Benchmarking")]
    one_address: bool,
    /// Ignore and do not update what was learned about servers
    #[arg(long, help_heading = "Benchmarking")]
    no_memory: bool,
    /// Write through the Windows file cache
    #[arg(long, help_heading = "Benchmarking")]
    buffered: bool,
    /// Files up to this many MiB use the Windows file cache
    #[arg(long, default_value_t = 4096, help_heading = "Benchmarking")]
    cached_up_to: u64,
    /// Files that fit in this part of the free memory are written through mapped memory
    #[arg(long, default_value_t = 0.75, help_heading = "Benchmarking")]
    cached_share: f64,
    #[arg(long, help_heading = "Benchmarking")]
    no_mapped: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_keep_long: bool,
    /// Double the connections if the rest would take this many seconds; 0 for never
    #[arg(long, default_value_t = 0.5, help_heading = "Benchmarking")]
    crowd_from: f64,
    #[arg(long, help_heading = "Benchmarking")]
    no_sparse_cached: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_unmark_later: bool,
    #[arg(long, help_heading = "Benchmarking")]
    quick_finish: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_write_later: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_early_tls: bool,
    /// Largest range request, in MiB
    #[arg(long, default_value_t = 256, help_heading = "Benchmarking")]
    max_chunk: u64,
    /// Limit the first request to --max-chunk as well
    #[arg(long, help_heading = "Benchmarking")]
    bounded_start: bool,
    /// Connect before the clock starts, as the app does while its dialog is open
    #[arg(long, help_heading = "Benchmarking")]
    warm: bool,
    #[arg(long, default_value_t = 4, help_heading = "Benchmarking")]
    writers: usize,
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}

#[tokio::main]
async fn main() {
    mark(|| "program started".into());
    let a = match Cli::parse().command {
        Command::Get(a) => a,
        Command::Unmark { files } => {
            files.iter().for_each(|f| wormhole_engine::platform::unmark(f));
            return;
        }
        Command::Networks => {
            for n in wormhole_engine::nic::list() {
                println!("{} | IPv4 {:?} | IPv6 {:?}", n.name, n.v4, n.v6);
            }
            return;
        }
        Command::Tools => {
            let (tx, rx) = watch::channel(Progress::default());
            tokio::spawn(show(rx));
            let dir = tools::default_dir();
            if let Err(e) = tools::install(&dir, true, CancellationToken::new(), tx).await {
                eprintln!("\r{e}\x1b[K");
                std::process::exit(1);
            }
            println!("\r{:#?}\x1b[K", tools::find(&dir));
            return;
        }
    };
    let kind = match url::Url::parse(&a.url) {
        _ if a.page => Kind::Video,
        _ if a.stream => Kind::Stream,
        Ok(u) => Kind::of(&u),
        Err(_) => Kind::File,
    };
    let headers = a.headers.iter().filter_map(|h| h.split_once(':')).map(|(k, v)| (k.trim().into(), v.trim().into()));
    let req = Request {
        url: if a.url.starts_with("magnet:") { wormhole_torrent::normalise(&a.url).unwrap_or(a.url.clone()) } else { a.url.clone() },
        headers: headers.collect(),
        dir: a.dir.clone(),
        name: a.output.clone(),
        sha256: a.sha256.clone(),
        existing: None,
        mirrors: a.mirrors.clone(),
        key: None,
        form: None,
    };
    let opts = Options {
        start_connections: a.start.into(),
        max_connections: a.max.max(a.start).into(),
        adaptive: !a.fixed,
        quick_climb: !a.no_quick_climb,
        big_step: a.big_step,
        bold_start: !a.no_bold_start,
        all_addresses: !a.one_address,
        edges: a.edges,
        mirrors: !a.no_mirrors,
        race_protocols: a.race,
        bond: a.bond,
        proxies: a.proxies.iter().cloned().map(Into::into).collect(),
        steal: !a.no_steal,
        hedge: !a.no_hedge,
        recycle: !a.no_recycle,
        thrifty: !a.no_thrifty,
        fine_pieces: !a.no_fine_pieces,
        max_chunk: a.max_chunk.max(1) << 20,
        bounded_start: a.bounded_start,
        warm: a.warm,
        preconnect: !a.no_preconnect,
        keep_connections: !a.no_keep_connections,
        writer_threads: a.writers,
        unbuffered: !a.buffered,
        cached_up_to: a.cached_up_to << 20,
        cached_share: a.cached_share,
        mapped: !a.no_mapped,
        keep_long: !a.no_keep_long,
        crowd_from: (a.crowd_from > 0.0).then_some(a.crowd_from),
        early_tls: !a.no_early_tls,
        sparse_cached: !a.no_sparse_cached,
        unmark_later: !a.no_unmark_later,
        quick_finish: a.quick_finish,
        write_later: !a.no_write_later,
        remember_hosts: !a.no_memory,
        ..Options::default()
    };
    wormhole_engine::platform::raise_priority();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let (tx, rx) = watch::channel(Progress::default());
    let finish = CancellationToken::new();
    tokio::spawn({
        let (finish, rx) = (finish.clone(), rx.clone());
        async move {
            let _ = tokio::signal::ctrl_c().await;
            // Recordings of broadcasts are saved; the second time, everything stops.
            if rx.borrow().live {
                finish.cancel();
                let _ = tokio::signal::ctrl_c().await;
            }
            stop.cancel();
        }
    });
    if a.url == "-" {
        return serve(req, opts, cancel).await;
    }
    if !a.quiet {
        tokio::spawn(show(rx));
    }
    wormhole_engine::platform::postpone();
    if a.warm && let Ok(url) = url::Url::parse(&req.url) {
        wormhole_engine::warm::warm(&url).await;
    }
    let job = Job {
        url: req.url.clone(),
        headers: req.headers.clone(),
        cookies: vec![],
        dir: req.dir.clone(),
        name: req.name.clone(),
        playlist: None,
        finish,
        choice: Choice { max_height: a.height, audio_only: a.audio, subtitles: a.subtitles.clone() },
        tools: tools::find(&tools::default_dir()),
    };
    let result = match kind {
        Kind::File => download(req, opts, cancel, tx).await,
        Kind::Stream => wormhole_media::stream(job, opts, cancel, tx).await,
        Kind::Video => wormhole_media::video(job, opts, cancel, tx).await,
        Kind::Torrent => {
            let job = wormhole_torrent::Job {
                url: job.url,
                torrent: None,
                headers: job.headers,
                dir: job.dir,
                name: job.name,
                web_seeds: !a.no_web_seeds,
            };
            match wormhole_torrent::Engine::start().await {
                Ok(e) => e.download(job, opts, cancel, tx).await,
                Err(e) => Err(e),
            }
        }
    };
    mark(|| "finished".into());
    match result {
        Ok(o) => {
            let secs = o.elapsed.as_secs_f64();
            if !a.quiet {
                print!("\r\x1b[K");
            }
            println!(
                "{} | {:.1} MB in {secs:.2} s = {:.1} MB/s | peak {} connections | {:.1}% repeated{}",
                o.path.display(),
                mb(o.bytes),
                mb(o.bytes - o.resumed_from.min(o.bytes)) / secs,
                o.peak_connections,
                (o.received as f64 / (o.bytes - o.resumed_from.min(o.bytes)).max(1) as f64 - 1.0).max(0.0) * 100.0,
                if o.resumed_from > 0 { format!(" | resumed from {:.1} MB", mb(o.resumed_from)) } else { String::new() },
            );
            for e in &o.extra {
                println!("{}", e.display());
            }
            if let Some(n) = &o.note {
                println!("{n}");
            }
            if a.verbose {
                for r in &o.routes {
                    println!("    {:7.1} MB, {:6.2} MB/s per connection: {}", mb(r.bytes), mb(r.speed), r.label);
                }
            }
        }
        Err(e) => {
            eprintln!("\r{e}\x1b[K");
            std::process::exit(1);
        }
    }
    finish_elsewhere();
}

/// Leaves the sparse marks to another process. Removing them waits for the disk, and the file is
/// complete without that.
fn finish_elsewhere() {
    let files = wormhole_engine::platform::postponed();
    if files.is_empty() {
        return;
    }
    #[cfg(windows)]
    wormhole_engine::platform::keep_output_to_itself();
    let Ok(me) = std::env::current_exe() else { return };
    let mut c = std::process::Command::new(me);
    c.arg("unmark").args(files).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // No window.
    let _ = c.spawn();
}

/// Downloads one file after the other, like a program that is already open.
async fn serve(like: Request, opts: Options, cancel: CancellationToken) {
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let Some((dir, url)) = line.split_once('\t') else { continue };
        mark(|| format!("asked for {url}"));
        let req = Request { url: url.into(), dir: dir.into(), ..like.clone() };
        match download(req, opts.clone(), cancel.clone(), watch::Sender::new(Progress::default())).await {
            Ok(o) => println!("{}", o.path.display()),
            Err(e) => println!("failed: {e}"),
        }
        mark(|| "handed over".into());
    }
    wormhole_engine::platform::finish_later_work();
}

async fn show(rx: watch::Receiver<Progress>) {
    use std::io::Write;
    let mut last = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let p = rx.borrow().clone();
        let speed = mb(p.received.saturating_sub(last)) * 2.0;
        last = p.received;
        let total = p.total.map_or("?".into(), |t| format!("{:.1}", mb(t)));
        print!("\r{:.1} / {total} MB | {speed:.1} MB/s | {} connections\x1b[K", mb(p.done), p.connections);
        let _ = std::io::stdout().flush();
    }
}

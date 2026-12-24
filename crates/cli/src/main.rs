use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Options, Progress, Request, download};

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
}

#[derive(Args)]
struct Get {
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
    no_steal: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_hedge: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_recycle: bool,
    #[arg(long, help_heading = "Benchmarking")]
    no_mirrors: bool,
    /// Use only the first server address
    #[arg(long, help_heading = "Benchmarking")]
    one_address: bool,
    /// Ignore and do not update what was learned about servers
    #[arg(long, help_heading = "Benchmarking")]
    no_memory: bool,
    /// Write through the Windows file cache
    #[arg(long, help_heading = "Benchmarking")]
    buffered: bool,
    /// Largest range request, in MiB
    #[arg(long, default_value_t = 256, help_heading = "Benchmarking")]
    max_chunk: u64,
    #[arg(long, default_value_t = 4, help_heading = "Benchmarking")]
    writers: usize,
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}

#[tokio::main]
async fn main() {
    let a = match Cli::parse().command {
        Command::Get(a) => a,
        Command::Networks => {
            for n in wormhole_engine::nic::list() {
                println!("{} | IPv4 {:?} | IPv6 {:?}", n.name, n.v4, n.v6);
            }
            return;
        }
    };
    let headers = a.headers.iter().filter_map(|h| h.split_once(':')).map(|(k, v)| (k.trim().into(), v.trim().into()));
    let req = Request {
        url: a.url.clone(),
        headers: headers.collect(),
        dir: a.dir.clone(),
        name: a.output.clone(),
        sha256: a.sha256.clone(),
        existing: None,
        mirrors: a.mirrors.clone(),
    };
    let opts = Options {
        start_connections: a.start.into(),
        max_connections: a.max.max(a.start).into(),
        adaptive: !a.fixed,
        all_addresses: !a.one_address,
        edges: a.edges,
        mirrors: !a.no_mirrors,
        race_protocols: a.race,
        bond: a.bond,
        proxies: a.proxies.iter().cloned().map(Into::into).collect(),
        steal: !a.no_steal,
        hedge: !a.no_hedge,
        recycle: !a.no_recycle,
        max_chunk: a.max_chunk.max(1) << 20,
        writer_threads: a.writers,
        unbuffered: !a.buffered,
        remember_hosts: !a.no_memory,
        ..Options::default()
    };
    wormhole_engine::platform::raise_priority();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop.cancel();
    });
    let (tx, rx) = watch::channel(Progress::default());
    if !a.quiet {
        tokio::spawn(show(rx));
    }
    match download(req, opts, cancel, tx).await {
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

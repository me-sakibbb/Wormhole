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
    Get(Get),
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
    let Command::Get(a) = Cli::parse().command;
    let headers = a.headers.iter().filter_map(|h| h.split_once(':')).map(|(k, v)| (k.trim().into(), v.trim().into()));
    let req = Request {
        url: a.url.clone(),
        headers: headers.collect(),
        dir: a.dir.clone(),
        name: a.output.clone(),
        sha256: a.sha256.clone(),
        existing: None,
    };
    let opts = Options {
        start_connections: a.start.into(),
        max_connections: a.max.max(a.start).into(),
        adaptive: !a.fixed,
        all_addresses: !a.one_address,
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

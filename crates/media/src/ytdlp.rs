//! Asks yt-dlp where a page's video is. Our own engine then fetches it.
use crate::{Job, Ready, Segment, Source, Track, err, mux::quiet};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::header_map;
use wormhole_engine::{Error, Options, Progress, Result};

pub struct Found {
    pub title: String,
    /// Picture and sound, or one format with both.
    formats: Vec<Value>,
}

fn command(job: &Job) -> Result<Command> {
    let program = job.tools.ytdlp.as_ref().ok_or_else(|| err("Video pages need the video tools. Install them in Settings."))?;
    let mut c = quiet(program);
    c.args(["--ignore-config", "--no-playlist", "--no-warnings", "--encoding", "utf-8"]);
    if let Some(d) = &job.tools.deno {
        let mut runtime = std::ffi::OsString::from("deno:");
        runtime.push(d);
        c.arg("--js-runtimes").arg(runtime);
    }
    if let Some(f) = &job.tools.ffmpeg {
        c.arg("--ffmpeg-location").arg(f);
    }
    let h = job.max_height;
    let format = if h == 0 { "bv*+ba/b".to_string() } else { format!("bv*[height<={h}]+ba/b[height<={h}]/wv*+ba/w") };
    c.args(["-f", &format]);
    Ok(c)
}

fn problem(stderr: &str) -> Error {
    let line = stderr.lines().rev().find(|l| l.contains("ERROR:")).or(stderr.lines().last()).unwrap_or("no reason given");
    let line = line.trim_start_matches("ERROR:").trim();
    // yt-dlp adds advice for its own command line, which does not apply here.
    let line = line.split("; please report").next().unwrap_or(line).split(" Use --").next().unwrap_or(line);
    err(format!("The video could not be read: {line}"))
}

async fn describe(job: &Job, url: &str, cancel: &CancellationToken) -> Result<Value> {
    let mut c = command(job)?;
    c.args(["-J", "--flat-playlist", "--", url]).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = tokio::select! {
        o = tokio::time::timeout(Duration::from_secs(120), c.output()) => o,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    let out = out.map_err(|_| err("The site took too long to describe the video."))?.map_err(|e| err(format!("yt-dlp could not start: {e}")))?;
    if !out.status.success() {
        return Err(problem(&String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| err("yt-dlp gave an unreadable answer."))
}

pub async fn look_up(job: &Job, cancel: &CancellationToken) -> Result<Found> {
    let mut v = describe(job, &job.url, cancel).await?;
    if v["_type"] == "playlist" {
        let entries = v["entries"].as_array().cloned().unwrap_or_default();
        let [only] = &entries[..] else {
            return Err(err(format!("This page lists {} videos. Add them one at a time.", entries.len())));
        };
        let url = only["url"].as_str().filter(|u| u.starts_with("http")).ok_or_else(|| err("No video was found on this page."))?;
        v = describe(job, url, cancel).await?;
    }
    if v["is_live"] == true {
        return Err(err("This is a live broadcast. It can be downloaded once it has ended."));
    }
    let title = v["title"].as_str().unwrap_or("video").to_string();
    let formats = match v["requested_formats"].as_array() {
        Some(f) => f.clone(),
        None => vec![v],
    };
    Ok(Found { title, formats })
}

impl Found {
    /// None if only yt-dlp itself can fetch these formats.
    pub async fn tracks(&self, opts: &Options, max_height: u32, cancel: &CancellationToken) -> Result<Option<Vec<Ready>>> {
        // Links may only start working a few seconds after they were handed out.
        let start = self.formats.iter().filter_map(|f| f["available_at"].as_f64()).fold(0.0, f64::max);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs_f64((start - now).clamp(0.0, 30.0))) => {}
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        }
        let mut out = Vec::new();
        for f in &self.formats {
            let headers = f["http_headers"].as_object().into_iter().flatten();
            let list: Vec<_> = headers.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
            let headers = header_map(&list);
            let Some(url) = f["url"].as_str().and_then(|u| Url::parse(u).ok()) else { return Ok(None) };
            let mut opts = opts.clone();
            if let Some(n) = f["downloader_options"]["http_chunk_size"].as_u64() {
                opts.max_chunk = n.max(1 << 20); // The site slows down larger requests.
                opts.bounded_start = true;
            }
            let id = f["format_id"].as_str().unwrap_or("0");
            let source = match f["protocol"].as_str().unwrap_or("") {
                // Cookies would have to go to yt-dlp's choice of sites, so leave those to it.
                _ if f["cookies"].is_string() => return Ok(None),
                "http" | "https" => Source::File(url.clone()),
                "m3u8" | "m3u8_native" => {
                    let tracks = tokio::select! {
                        t = crate::read(&url, &headers, max_height) => t,
                        _ = cancel.cancelled() => return Err(Error::Cancelled),
                    };
                    match tracks.map(|mut t| (t.len() == 1).then(|| t.remove(0).source)) {
                        Ok(Some(s)) => s,
                        _ => return Ok(None),
                    }
                }
                "http_dash_segments" => match fragments(f) {
                    Some(s) => Source::Segments(s),
                    None => return Ok(None),
                },
                _ => return Ok(None),
            };
            out.push(Ready { track: Track::new(&format!("format-{id}"), source), headers, site: url, opts });
        }
        Ok((1..=2).contains(&out.len()).then_some(out))
    }
}

fn fragments(f: &Value) -> Option<Vec<Segment>> {
    let base = f["fragment_base_url"].as_str().and_then(|b| Url::parse(b).ok());
    let one = |p: &Value| {
        let url = match (p["url"].as_str(), p["path"].as_str()) {
            (Some(u), _) => Url::parse(u).ok()?,
            (None, Some(path)) => base.as_ref()?.join(path).ok()?,
            _ => return None,
        };
        Some(Segment { url, range: None, key: None, seconds: p["duration"].as_f64().unwrap_or(0.0) })
    };
    f["fragments"].as_array().filter(|a| !a.is_empty())?.iter().map(one).collect()
}

/// Lets yt-dlp do the whole download.
pub async fn download(job: &Job, folder: &Path, name: &str, cancel: &CancellationToken, progress: &watch::Sender<Progress>) -> Result<PathBuf> {
    let mut c = command(job)?;
    c.args(["-N", "16", "--newline", "--progress", "--quiet", "--progress-template"])
        .arg("download:%(progress.downloaded_bytes)s %(progress.total_bytes,progress.total_bytes_estimate)s")
        .arg("-o")
        .arg(folder.join("direct.%(ext)s"))
        .args(["--", &job.url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| err(format!("yt-dlp could not start: {e}")))?;
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut errors = child.stderr.take().expect("piped");
    let watch = async {
        // Each track counts from zero again, so add up what came before.
        let (mut before, mut last) = (0, 0);
        while let Ok(Some(line)) = lines.next_line().await {
            let mut n = line.split_whitespace().map(|n| n.parse::<f64>().ok().map(|n| n as u64));
            let Some(Some(now)) = n.next() else { continue };
            if now < last {
                before += last;
            }
            last = now;
            let total = n.next().flatten().map(|t| before + t);
            progress.send_replace(Progress { name: name.into(), total, done: before + now, received: before + now, connections: 16, ..Default::default() });
        }
    };
    let mut text = String::new();
    let run = async { tokio::join!(watch, errors.read_to_string(&mut text), child.wait()).2 };
    let status = tokio::select! {
        s = run => s?,
        _ = cancel.cancelled() => return Err(Error::Cancelled), // Dropping the child stops it.
    };
    if !status.success() {
        return Err(problem(&text));
    }
    let done = |p: &PathBuf| p.file_stem().is_some_and(|s| s == "direct") && !p.extension().is_some_and(|e| e == "part" || e == "ytdl");
    let found = std::fs::read_dir(folder)?.flatten().map(|e| e.path()).find(done);
    found.ok_or_else(|| err("yt-dlp finished without producing a file."))
}

//! Asks yt-dlp where a page's video is. Our own engine then fetches it.
use crate::login::{Cookie, Login};
use crate::subs::{AUTO, Place, Sub};
use crate::{Choice, Entry, Job, Kind, Menu, Quality, Ready, Segment, Source, Track, err, known, mux::quiet, tools};
use hyper::header::HeaderMap;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{OnceCell, watch};
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::header_map;
use wormhole_engine::{Cause, Error, Options, Progress, Result};

pub struct Found {
    pub title: String,
    /// Picture and sound, or one format with both.
    formats: Vec<Value>,
    pub subs: Vec<Sub>,
    /// What the site expects with requests for the video.
    pub headers: HeaderMap,
    /// The site only answered with the user's login.
    pub login: bool,
    /// Still going on, so that it has to be recorded.
    pub live: bool,
}

struct Page {
    about: Value,
    login: bool,
    /// The videos, if there are several.
    entries: Vec<Entry>,
}

/// How many videos of a list are shown.
const MOST: usize = 500;

fn command(tools: &tools::Found, from: &Ask, login: Option<&Login>) -> Result<Command> {
    let program = tools.ytdlp.as_ref().ok_or_else(|| known(Cause::Tools, "Video pages need the video tools. Install them in Settings."))?;
    let mut c = quiet(program);
    c.args(["--ignore-config", "--no-playlist", "--no-warnings", "--encoding", "utf-8"]);
    if let Some(d) = &tools.deno {
        let mut runtime = std::ffi::OsString::from("deno:");
        runtime.push(d);
        c.arg("--js-runtimes").arg(runtime);
    }
    if let Some(f) = &tools.ffmpeg {
        c.arg("--ffmpeg-location").arg(f);
    }
    if let Some(l) = login {
        c.arg("--cookies").arg(l.file());
    }
    if let Some(r) = from.referer {
        c.args(["--referer", r]);
    }
    Ok(c)
}

/// Where a video is shown, and who asks for it.
struct Ask<'a> {
    url: &'a str,
    /// The page that embeds the player. Some players only work on certain sites.
    referer: Option<&'a str>,
    cookies: &'a [Cookie],
}

impl<'a> Ask<'a> {
    fn new(url: &'a str, headers: &'a [(String, String)], cookies: &'a [Cookie]) -> Self {
        let referer = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("referer")).map(|(_, v)| v.as_str());
        Self { url, referer: referer.filter(|r| r.starts_with("http")), cookies }
    }
}

const UNREADABLE: &str = "The video could not be read";

fn problem(stderr: &str) -> Error {
    let line = stderr.lines().rev().find(|l| l.contains("ERROR:")).or(stderr.lines().last()).unwrap_or("no reason given");
    let line = line.trim_start_matches("ERROR:").trim();
    // yt-dlp adds advice for its own command line, which does not apply here.
    let line = line.split("; please report").next().unwrap_or(line).split(" Use --").next().unwrap_or(line);
    let low = stderr.to_lowercase();
    let hidden = ["--cookies", "log in", "login", "logged", "sign in", "available to everyone", "private", "http error 401", "http error 403"].iter().any(|w| low.contains(w));
    let advice = if hidden { ". If you can see it in your browser, log in there and use the download button on the video" } else { "" };
    let cause = if low.contains("drm") { Cause::Protected } else if hidden { Cause::Login } else { Cause::Unreadable };
    known(cause, format!("{UNREADABLE}: {}{advice}", if hidden { line.trim_end_matches('.') } else { line }))
}

/// Some sites can only be read by running their scripts, which needs Deno.
fn explain(stderr: &str, tools: &tools::Found) -> Error {
    let low = stderr.to_lowercase();
    let scripts = ["javascript", "js runtime", "challenge", "format is not available", "only images are available", "nsig"].iter().any(|w| low.contains(w));
    if scripts && tools.deno.is_none() {
        return known(Cause::Tools, "This site can only be read with Deno, one of the video tools, and that is missing. Install the video tools in Settings.");
    }
    // The last error counts, because warnings about tries that were repeated come before it.
    let last = low.lines().rfind(|l| l.starts_with("error:")).unwrap_or_default();
    let passing = ["timed out", "connection aborted", "connection reset", "forcibly closed", "remote end closed", "getaddrinfo failed", "incompleteread", "http error 502", "http error 503", "http error 504"];
    if passing.iter().any(|w| last.contains(w)) {
        return Error::Network("the site did not answer yt-dlp".into());
    }
    problem(stderr)
}

/// Asks without the login first, so that the site only learns who is asking if it must.
/// Also tells whether the login was needed.
async fn describe(tools: &tools::Found, from: &Ask<'_>, cancel: &CancellationToken) -> Result<(Value, bool)> {
    match ask(tools, from, None, cancel).await {
        Err(Error::Known(cause, e)) if e.starts_with(UNREADABLE) && !e.contains("Unsupported URL") => {
            let Some(login) = Login::new(from.url, from.cookies)? else { return Err(Error::Known(cause, e)) };
            Ok((ask(tools, from, Some(&login), cancel).await?, true))
        }
        r => Ok((r?, false)),
    }
}

/// Once more after trouble on the way, which often passes.
async fn ask(tools: &tools::Found, from: &Ask<'_>, login: Option<&Login>, cancel: &CancellationToken) -> Result<Value> {
    match ask_once(tools, from, login, cancel).await {
        Err(Error::Network(_)) => ask_once(tools, from, login, cancel).await,
        r => r,
    }
}

async fn ask_once(tools: &tools::Found, from: &Ask<'_>, login: Option<&Login>, cancel: &CancellationToken) -> Result<Value> {
    let mut c = command(tools, from, login)?;
    c.args(["-f", "bv*+ba/b/ba", "-J", "--flat-playlist", "--playlist-end", &MOST.to_string(), "--", from.url]).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = tokio::select! {
        o = tokio::time::timeout(Duration::from_secs(120), c.output()) => o,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    let out = out.map_err(|_| err("The site took too long to describe the video."))?.map_err(|e| err(format!("yt-dlp could not start: {e}")))?;
    if !out.status.success() {
        return Err(explain(&String::from_utf8_lossy(&out.stderr), tools));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| err("yt-dlp gave an unreadable answer."))
}

/// Look-ups take seconds. One made for the menu, even one still under way, serves the download.
type Lookup = Arc<OnceCell<Arc<Page>>>;
static LOOKUPS: Mutex<Vec<(String, Instant, Lookup)>> = Mutex::new(Vec::new());
/// The addresses in a look-up expire after some hours; this stays far from that.
const FRESH: Duration = Duration::from_secs(600);

/// `keep` leaves it for the next one who asks. A download takes it away, so that a second
/// try gets fresh addresses.
fn lookup(url: &str, keep: bool) -> Lookup {
    let mut all = LOOKUPS.lock().unwrap();
    all.retain(|(_, at, _)| at.elapsed() < FRESH);
    let cell = match all.iter().position(|(u, ..)| u == url) {
        Some(i) if keep => return all[i].2.clone(),
        Some(i) => return all.remove(i).2,
        None => Lookup::default(),
    };
    if keep {
        if all.len() >= 8 {
            all.remove(0);
        }
        all.push((url.into(), Instant::now(), cell.clone()));
    }
    cell
}

async fn page(tools: &tools::Found, from: Ask<'_>, cancel: &CancellationToken) -> Result<Arc<Page>> {
    let (mut v, mut login) = describe(tools, &from, cancel).await?;
    if v["_type"] == "playlist" {
        let mut flat = Vec::new();
        flatten(&v, &mut flat);
        let entries: Vec<_> = flat.iter().filter_map(entry).collect();
        match &entries[..] {
            [] => return Err(known(Cause::Unreadable, "No video was found on this page.")),
            // The page itself says where the file is, so there is nothing to look up.
            [_] if flat[0]["formats"].is_array() => v = flat.swap_remove(0),
            [only] => {
                let url = only.url.clone();
                (v, login) = describe(tools, &Ask { url: &url, ..from }, cancel).await?;
            }
            _ => return Ok(Arc::new(Page { about: v, login, entries })),
        }
    }
    if v["live_status"] == "is_upcoming" {
        return Err(known(Cause::Live, "The broadcast has not begun yet. Start the download again once it has."));
    }
    if v["is_live"] == true
        && let Some(all) = v["formats"].as_array_mut()
    {
        // Only these can be followed.
        all.retain(|f| f["protocol"].as_str().is_some_and(|p| p.starts_with("m3u8")));
        if all.is_empty() {
            return Err(known(Cause::Live, "Wormhole cannot record live broadcasts of this kind yet. It can be downloaded once it has ended."));
        }
    }
    Ok(Arc::new(Page { about: v, login, entries: vec![] }))
}

/// The videos of a list. Channels have lists inside their list.
fn flatten(v: &Value, out: &mut Vec<Value>) {
    for e in v["entries"].as_array().into_iter().flatten() {
        if e["entries"].is_array() {
            flatten(e, out);
        } else if entry(e).is_some() {
            out.push(e.clone());
        }
    }
}

fn entry(e: &Value) -> Option<Entry> {
    let web = |v: &Value| v.as_str().filter(|u| u.starts_with("http")).map(str::to_owned);
    // Files that are on the page itself come with their formats, the best one last.
    let (url, kind) = match e["formats"].as_array().and_then(|f| f.last()) {
        Some(f) => {
            let stream = f["protocol"].as_str().is_some_and(|p| p.starts_with("m3u8") || p.contains("dash"));
            (web(&f["manifest_url"]).filter(|_| stream).or(web(&f["url"]))?, if stream { Kind::Stream } else { Kind::File })
        }
        None => (web(&e["url"]).or(web(&e["webpage_url"]))?, Kind::Video),
    };
    let title = e["title"].as_str().filter(|t| !t.is_empty()).map_or_else(|| Url::parse(&url).map_or("video".into(), |u| crate::title(&u)), str::to_owned);
    Some(Entry { url, title, seconds: e["duration"].as_f64(), kind })
}

fn title(v: &Value) -> String {
    v["title"].as_str().unwrap_or("video").to_string()
}

pub async fn look_up(job: &Job, cancel: &CancellationToken) -> Result<Found> {
    let cell = lookup(&job.url, false);
    let page = tokio::select! {
        p = cell.get_or_try_init(|| page(&job.tools, Ask::new(&job.url, &job.headers, &job.cookies), cancel)) => p?,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    if !page.entries.is_empty() {
        return Err(known(Cause::Several, format!("It lists {} videos. Choose those you want.", page.entries.len())));
    }
    let v = &page.about;
    let formats: Vec<Value> = pick(v, &job.choice).into_iter().cloned().collect();
    let headers = formats.first().map(headers).unwrap_or_default();
    Ok(Found { title: title(v), formats, subs: subtitles(v), headers, login: page.login, live: v["is_live"] == true })
}

pub async fn menu(url: &str, headers: &[(String, String)], cookies: &[Cookie], tools: &tools::Found) -> Result<Menu> {
    let cell = lookup(url, true);
    let never = CancellationToken::new();
    let page = cell.get_or_try_init(|| page(tools, Ask::new(url, headers, cookies), &never)).await?;
    let v = &page.about;
    if !page.entries.is_empty() {
        return Ok(Menu { title: title(v), more: page.entries.len() >= MOST, entries: page.entries.clone(), ..Default::default() });
    }
    let sum = |f: &[&Value]| f.iter().map(|f| f["filesize"].as_u64().or(f["filesize_approx"].as_f64().map(|n| n as u64))).sum::<Option<u64>>();
    let all = v["formats"].as_array().map_or(&[][..], |f| f);
    let qualities = all.iter().filter(|f| has(f, "vcodec")).filter_map(|f| {
        let height = f["height"].as_u64().filter(|h| *h > 0)? as u32;
        let size = sum(&pick(v, &Choice { max_height: height, ..Default::default() }));
        Some(Quality::new(f["width"].as_u64().unwrap_or(0) as u32, height, size))
    });
    let sound = pick(v, &Choice { audio_only: true, ..Default::default() });
    let sound_size = sum(&sound).filter(|_| sound.iter().all(|f| !has(f, "vcodec")));
    Ok(Menu::new(title(v), qualities.collect(), sound_size, &subtitles(v)))
}

/// yt-dlp writes "none" for what is missing for certain, and nothing if it does not know.
fn has(f: &Value, codec: &str) -> bool {
    f[codec] != "none"
}

fn headers(f: &Value) -> HeaderMap {
    let all = f["http_headers"].as_object().into_iter().flatten();
    header_map(&all.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect::<Vec<_>>())
}

/// Picture and sound, or one format with both. yt-dlp lists the formats from worst to best.
fn pick<'a>(v: &'a Value, choice: &Choice) -> Vec<&'a Value> {
    let all: Vec<_> = v["formats"].as_array().into_iter().flatten().filter(|f| f["has_drm"] != true && (has(f, "vcodec") || has(f, "acodec"))).collect();
    let height = |f: &Value| f["height"].as_u64();
    let video = |max: u32, both: bool| {
        let of: Vec<_> = all.iter().copied().filter(|f| has(f, "vcodec") && (!both || has(f, "acodec"))).collect();
        let most = if max == 0 { u64::MAX } else { max.into() };
        let fits = of.iter().rev().find(|f| max == 0 || height(f).is_some_and(|h| h <= most));
        let smallest = of.iter().rev().filter(|f| height(f).is_some()).min_by_key(|f| height(f));
        fits.or(smallest).or(of.last()).copied()
    };
    let sounds = || all.iter().copied().rev().filter(|f| !has(f, "vcodec"));
    if choice.audio_only {
        // AAC plays on more devices than the slightly better Opus.
        let best = sounds().find(|f| f["ext"] == "m4a").or(sounds().next()).or(video(480, true));
        return best.into_iter().collect();
    }
    let sound = sounds().next();
    match video(choice.max_height, false) {
        Some(p) if has(p, "acodec") => vec![p],
        Some(p) => match (sound, video(choice.max_height, true)) {
            (Some(s), _) => vec![p, s],
            (None, both) => vec![both.unwrap_or(p)],
        },
        // Nothing but sound, or a site that describes its one file directly.
        None => vec![sound.unwrap_or(v)],
    }
}

fn subtitles(v: &Value) -> Vec<Sub> {
    let read = |id: String, forms: &Value| {
        let forms = forms.as_array()?;
        let of = |ext: &str, list: bool| forms.iter().find(|f| f["ext"] == ext && f["protocol"].as_str().is_some_and(|p| p.starts_with("m3u8")) == list);
        // YouTube's automatic WebVTT repeats every line, its SRT does not.
        let (form, list) = of("srt", false).or(of("vtt", false)).map(|f| (f, false)).or(of("vtt", true).map(|f| (f, true)))?;
        let url = Url::parse(form["url"].as_str()?).ok()?;
        Some(Sub { id, name: form["name"].as_str().map(Into::into), place: if list { Place::Playlist(url) } else { Place::File(url) } })
    };
    let real = v["subtitles"].as_object().into_iter().flatten();
    // "live_chat" and the like are not subtitles, and have none of the known forms.
    let mut out: Vec<_> = real.filter_map(|(l, forms)| read(l.clone(), forms)).collect();
    // The other automatic ones are machine translations, over a hundred of them.
    let auto = &v["automatic_captions"];
    let spoken = auto.as_object().into_iter().flatten().find_map(|(l, _)| l.strip_suffix("-orig").map(str::to_owned)).or(v["language"].as_str().map(Into::into));
    if let Some(l) = spoken {
        let original = &auto[format!("{l}-orig")];
        out.extend(read(format!("{AUTO}{l}"), if original.is_null() { &auto[&l] } else { original }));
    }
    out
}

impl Found {
    /// What to follow while it is live.
    pub fn feeds(&self) -> Vec<crate::live::Feed> {
        let url = |f: &Value| Url::parse(f["url"].as_str()?).ok();
        self.formats.iter().enumerate().filter_map(|(i, f)| Some(crate::live::feed(url(f)?, i > 0, headers(f)))).collect()
    }

    /// None if only yt-dlp itself can fetch these formats.
    pub async fn tracks(&self, opts: &Options, choice: &Choice, cancel: &CancellationToken) -> Result<Option<Vec<Ready>>> {
        // Links may only start working a few seconds after they were handed out.
        let start = self.formats.iter().filter_map(|f| f["available_at"].as_f64()).fold(0.0, f64::max);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs_f64((start - now).clamp(0.0, 30.0))) => {}
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        }
        let mut out = Vec::new();
        for f in &self.formats {
            let headers = headers(f);
            let Some(url) = f["url"].as_str().and_then(|u| Url::parse(u).ok()) else { return Ok(None) };
            let mut opts = opts.clone();
            if let Some(n) = f["downloader_options"]["http_chunk_size"].as_u64() {
                opts.max_chunk = n.max(1 << 20); // The site slows down larger requests.
                opts.bounded_start = true;
            }
            let id = f["format_id"].as_str().unwrap_or("0");
            let sound = !has(f, "vcodec") && self.formats.len() > 1;
            let source = match f["protocol"].as_str().unwrap_or("") {
                // Cookies would have to go to yt-dlp's choice of sites, so leave those to it.
                _ if f["cookies"].is_string() => return Ok(None),
                "http" | "https" => Source::File(url.clone()),
                "m3u8" | "m3u8_native" => {
                    let stream = tokio::select! {
                        s = crate::read(&url, None, &headers, choice, 0) => s,
                        _ = cancel.cancelled() => return Err(Error::Cancelled),
                    };
                    let Ok(stream) = stream else { return Ok(None) };
                    if stream.live || stream.tracks.iter().any(|t| t.sound) {
                        return Ok(None);
                    }
                    for t in stream.tracks {
                        let name = if t.stretch == 0 { format!("format-{id}") } else { format!("format-{id}-{}", t.stretch) };
                        let track = Track { stretch: t.stretch, sound, ..Track::new(&name, t.source) };
                        out.push(Ready { track, headers: headers.clone(), site: url.clone(), opts: opts.clone() });
                    }
                    continue;
                }
                "http_dash_segments" => match fragments(f) {
                    Some(s) => Source::Segments(s),
                    None => return Ok(None),
                },
                _ => return Ok(None),
            };
            out.push(Ready { track: Track { sound, ..Track::new(&format!("format-{id}"), source) }, headers, site: url, opts });
        }
        Ok((!out.is_empty()).then_some(out))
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
        Some(Segment::new(url, p["duration"].as_f64().unwrap_or(0.0)))
    };
    f["fragments"].as_array().filter(|a| !a.is_empty())?.iter().map(one).collect()
}

/// Lets yt-dlp do the whole download, with the user's login if the look-up needed it.
pub async fn download(job: &Job, login: bool, folder: &Path, name: &str, cancel: &CancellationToken, progress: &watch::Sender<Progress>) -> Result<PathBuf> {
    let login = if login { Login::new(&job.url, &job.cookies)? } else { None };
    let mut c = command(&job.tools, &Ask::new(&job.url, &job.headers, &job.cookies), login.as_ref())?;
    let format = match (job.choice.audio_only, job.choice.max_height) {
        (true, _) => "ba[ext=m4a]/ba/b".to_string(),
        (_, 0) => "bv*+ba/b/ba".to_string(),
        (_, h) => format!("bv*[height<={h}]+ba/b[height<={h}]/wv*+ba/w"),
    };
    c.args(["-f", &format]);
    if job.choice.audio_only && job.tools.ffmpeg.is_some() {
        c.arg("-x"); // Takes the picture out if there was no other way.
    }
    // Otherwise it leaves out parts it cannot get, and still reports success.
    c.args(["--abort-on-unavailable-fragments", "--retries", "10", "--fragment-retries", "10", "--socket-timeout", "30"]);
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
        return Err(explain(&text, &job.tools));
    }
    let done = |p: &PathBuf| p.file_stem().is_some_and(|s| s == "direct") && !p.extension().is_some_and(|e| e == "part" || e == "ytdl");
    let found = std::fs::read_dir(folder)?.flatten().map(|e| e.path()).find(done);
    found.ok_or_else(|| err("yt-dlp finished without producing a file."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page() -> Value {
        let f = |id: &str, ext: &str, h: Option<u32>, v: &str, a: &str, size: u64| json!({ "format_id": id, "ext": ext, "height": h, "width": h.map(|h| h * 16 / 9), "vcodec": v, "acodec": a, "filesize": size });
        json!({
            "title": "Talk", "language": "en",
            "formats": [
                f("sb", "mhtml", Some(90), "none", "none", 1), f("140", "m4a", None, "none", "aac", 10), f("251", "webm", None, "none", "opus", 12),
                f("18", "mp4", Some(360), "avc", "aac", 30), f("243", "webm", Some(360), "vp9", "none", 20), f("399", "mp4", Some(1080), "av1", "none", 80),
            ],
            "subtitles": { "de": [{ "ext": "vtt", "url": "https://a.test/de", "name": "German" }], "live_chat": [{ "ext": "json", "url": "https://a.test/c" }] },
            "automatic_captions": { "bn": [{ "ext": "srt", "url": "https://a.test/bn" }], "en-orig": [{ "ext": "vtt", "url": "https://a.test/v" }, { "ext": "srt", "url": "https://a.test/s" }] },
        })
    }

    #[test]
    fn picks_what_was_chosen() {
        let v = page();
        let ids = |max_height, audio_only| pick(&v, &Choice { max_height, audio_only, ..Default::default() }).iter().map(|f| f["format_id"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids(0, false), ["399", "251"]);
        assert_eq!(ids(720, false), ["243", "251"]);
        assert_eq!(ids(144, false), ["243", "251"], "nothing that small, so the smallest");
        assert_eq!(ids(0, true), ["140"]);
        let only = json!({ "formats": [{ "format_id": "x", "url": "https://a.test/x" }] });
        assert_eq!(pick(&only, &Choice { max_height: 720, ..Default::default() })[0]["format_id"], "x");
        assert_eq!(pick(&json!({ "url": "https://a.test/x" }), &Choice::default())[0]["url"], "https://a.test/x");
    }

    #[test]
    fn lists_hold_pages_files_and_other_lists() {
        let v = json!({ "_type": "playlist", "title": "All", "entries": [
            { "_type": "url", "url": "https://a.test/watch?v=1", "title": "One", "duration": 61.5 },
            { "_type": "playlist", "entries": [{ "_type": "url", "url": "https://a.test/shorts/2", "title": null }] },
            { "title": "File", "webpage_url": "https://b.test/", "formats": [{ "url": "https://b.test/small.mp4", "protocol": "https" }, { "url": "https://b.test/big.mp4", "protocol": "https" }] },
            { "title": "Stream", "formats": [{ "url": "https://b.test/720.m3u8", "manifest_url": "https://b.test/all.m3u8", "protocol": "m3u8_native" }] },
            { "url": "javascript:alert(1)", "title": "No" },
        ] });
        let mut flat = Vec::new();
        flatten(&v, &mut flat);
        let all: Vec<_> = flat.iter().filter_map(entry).collect();
        let brief: Vec<_> = all.iter().map(|e| (e.url.as_str(), e.title.as_str(), e.kind)).collect();
        assert_eq!(brief, [
            ("https://a.test/watch?v=1", "One", Kind::Video), ("https://a.test/shorts/2", "shorts", Kind::Video),
            ("https://b.test/big.mp4", "File", Kind::File), ("https://b.test/all.m3u8", "Stream", Kind::Stream),
        ]);
        assert_eq!(all[0].seconds, Some(61.5));
    }

    #[test]
    fn a_missing_deno_is_named() {
        let e = "ERROR: [youtube] x: Requested format is not available";
        assert!(matches!(explain(e, &tools::Found::default()), Error::Known(Cause::Tools, _)));
        let all = tools::Found { deno: Some("deno".into()), ..Default::default() };
        assert!(matches!(explain(e, &all), Error::Known(Cause::Unreadable, _)));
        let slow = "WARNING: x\nERROR: [a] b: Unable to download JSON metadata: HTTPSConnectionPool(host='a.test', port=443): Read timed out. (read timeout=20.0)";
        assert!(matches!(explain(slow, &all), Error::Network(_)));
        let refused = "WARNING: Read timed out. Retrying (1/3)...\nERROR: [a] b: HTTP Error 403: Forbidden";
        assert!(!matches!(explain(refused, &all), Error::Network(_)));
    }

    /// Stands in for yt-dlp: refuses without a login, and keeps a copy of the one it gets.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_login_is_used_only_after_a_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let (program, calls, seen) = (dir.path().join("yt-dlp.cmd"), dir.path().join("calls"), dir.path().join("seen"));
        std::fs::write(dir.path().join("page.json"), page().to_string()).unwrap();
        let script = [
            "@echo off", "echo x>>\"%~dp0calls\"", ":next", "if \"%~1\"==\"\" goto refuse", "if \"%~1\"==\"--cookies\" goto answer", "shift /1", "goto next",
            ":answer", "copy \"%~2\" \"%~dp0seen\" >nul", "type \"%~dp0page.json\"", "exit /b 0",
            ":refuse", "echo ERROR: [x] 1: This content isn't available to everyone. 1>&2", "exit /b 1", "",
        ];
        std::fs::write(&program, script.join("\r\n")).unwrap();
        let tools = tools::Found { ytdlp: Some(program), ..Default::default() };
        let cookie = |domain: &str| Cookie { domain: domain.into(), name: "session".into(), value: "secret".into(), ..Default::default() };
        let never = CancellationToken::new();
        let count = || std::fs::read_to_string(&calls).unwrap().lines().count();

        for cookies in [vec![], vec![cookie(".b.test")]] {
            let e = describe(&tools, &Ask::new("https://www.a.test/1", &[], &cookies), &never).await.unwrap_err().to_string();
            assert!(e.contains("log in there"), "{e}");
        }
        assert_eq!(count(), 2, "nothing to try again with");
        let (v, login) = describe(&tools, &Ask::new("https://www.a.test/1", &[], &[cookie(".a.test"), cookie(".b.test")]), &never).await.unwrap();
        assert!(login && v["title"] == "Talk");
        assert_eq!(count(), 4);
        let seen = std::fs::read_to_string(seen).unwrap();
        assert!(seen.contains(".a.test") && !seen.contains(".b.test"), "{seen}");
    }

    #[test]
    fn advice_is_given_only_where_a_login_may_help() {
        let says = |s: &str| problem(s).to_string().contains("log in there");
        assert!(says("ERROR: [Instagram] x: This content isn't available to everyone: It can't be seen by certain audiences."));
        assert!(says("ERROR: [x] 1: Sign in to confirm your age. Use --cookies-from-browser"));
        assert!(says("ERROR: [generic] x: Unable to download webpage: HTTP Error 403: Forbidden"));
        assert!(!says("ERROR: Unsupported URL: https://a.test/"));
        assert!(!says("ERROR: [x] 1: HTTP Error 404: Not Found"));
    }

    #[tokio::test]
    async fn the_menu_is_made_from_the_look_up_and_leaves_it_for_the_download() {
        let url = "https://a.test/menu";
        lookup(url, true).set(Arc::new(Page { about: page(), login: false, entries: vec![] })).ok().unwrap();
        let m = menu(url, &[], &[], &Default::default()).await.unwrap();
        assert_eq!(m.qualities.iter().map(|q| (q.name, q.size)).collect::<Vec<_>>(), [(1080, Some(92)), (360, Some(32))]);
        assert_eq!(m.sound_size, Some(10));
        assert_eq!(m.subtitles.iter().map(|s| (s.id.as_str(), s.automatic)).collect::<Vec<_>>(), [("de", false), ("auto:en", true)]);
        assert_eq!(m.matching(&["de-AT".into(), "en".into()]), ["de"]);
        assert!(lookup(url, false).initialized(), "the download must not wait again");
        assert!(!lookup(url, false).initialized(), "a second try needs fresh addresses");
        let Place::File(u) = &subtitles(&page())[1].place else { panic!() };
        assert_eq!(u.path(), "/s");
    }
}

//! The download list: queue, history and settings.
pub mod diagnose;
pub mod problem;
mod relocate;
mod secret;
mod speeds;
mod store;
pub mod update;

use problem::Problem;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
pub use speeds::SpeedGraph;
use store::Store;
use tokio::sync::{broadcast, watch};
pub use tokio_util::sync::CancellationToken;
use wormhole_engine::limiter::Limiter;
use wormhole_engine::{Cause, Error as EngineError, Existing, Form, Options, Outcome, Progress, Request, download, filename, log, nic};
use wormhole_engine::identify::Lead;

use wormhole_media::tools;
pub use wormhole_media::{Choice, Cookie, Kind, tools::Found as Tools};

/// How long "Get a new link" waits for the user to click the download again.
const RENEW_WITHIN: Duration = Duration::from_secs(1800);

pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    /// Will be tried again by itself.
    Waiting,
    Paused,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stopping {
    Pausing,
    Removing,
    /// A recording is being put together.
    Saving,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: i64,
    pub url: String,
    pub kind: Kind,
    pub name: String,
    pub dir: PathBuf,
    /// Where the file goes once it is finished, if the user changed the folder.
    pub move_to: Option<PathBuf>,
    pub state: State,
    /// Set while a running download is coming to a stop, which can take a moment.
    pub stopping: Option<Stopping>,
    pub total: Option<u64>,
    pub done: u64,
    pub error: Option<String>,
    /// The same with what can be done about it. Missing for downloads of older versions.
    pub problem: Option<Problem>,
    /// Unix seconds; for waiting downloads, unless they wait for the internet.
    pub next_try: Option<i64>,
    /// The web page the download came from.
    pub page: Option<String>,
    /// The first address, under which the unfinished file is found.
    #[serde(skip)]
    pub key: String,
    /// False while the kind is only a guess from the address.
    #[serde(skip)]
    pub sure: bool,
    /// It came from a form, whose contents are never stored.
    #[serde(skip)]
    pub form: bool,
    pub category: String,
    /// Unix seconds.
    pub added: i64,
    pub finished: Option<i64>,
    /// Seconds of work so far, from looking the file up to joining it. Pauses are left out.
    pub took: Option<f64>,
    /// Final location, once complete.
    pub path: Option<PathBuf>,
    /// What to take from a video, settled when it was added.
    #[serde(skip)]
    pub choice: Option<Choice>,
}

/// What the user picked for one video. Whatever is missing follows the settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick {
    pub max_height: Option<u32>,
    pub audio_only: bool,
    /// Also remembered for the next videos.
    pub subtitles: Option<Vec<String>>,
}

/// What a video offers, and what it gets if the user picks nothing.
#[derive(Debug, Clone, Serialize)]
pub struct VideoMenu {
    #[serde(flatten)]
    pub menu: wormhole_media::Menu,
    pub max_height: u32,
    pub chosen: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NewDownload {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The login for a video page; dropped for everything else.
    pub cookies: Vec<Cookie>,
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub sha256: Option<String>,
    /// Other addresses of the same file.
    pub mirrors: Vec<String>,
    /// Worked out from the address if not given.
    pub kind: Option<Kind>,
    pub pick: Option<Pick>,
    /// The web page the link was on.
    pub page: Option<String>,
    /// What a form sent to get this file.
    #[serde(skip)]
    pub form: Option<Form>,
    /// The text of a stream's playlist that has no address of its own.
    pub playlist: Option<String>,
    /// Add to the list without starting.
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub sort_into_folders: bool,
    pub max_connections: usize,
    /// Downloads running at once.
    pub parallel: usize,
    /// Downloads running at once from one server.
    pub parallel_per_server: usize,
    /// Bytes per second; 0 means unlimited.
    pub speed_limit: u64,
    pub watch_clipboard: bool,
    /// Only start downloads between these local times, in minutes after midnight.
    pub schedule: Option<(u16, u16)>,
    /// Send through every connected network at once.
    pub bond: bool,
    /// Ask public DNS services for more servers.
    pub edges: bool,
    pub race_protocols: bool,
    pub proxies: Vec<String>,
    /// Tallest video picture to choose; 0 for the best there is.
    pub max_height: u32,
    /// Languages of subtitles to save with every video that has them.
    pub subtitles: Vec<String>,
    /// The setup guide was finished or skipped.
    pub toured: bool,
    /// Ask GitHub now and then whether there is a newer version.
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
        Self {
            folder: PathBuf::from(home).join("Downloads"),
            sort_into_folders: false,
            max_connections: 128,
            parallel: 4,
            // One file at a time gets the whole line and finishes sooner.
            parallel_per_server: 1,
            speed_limit: 0,
            watch_clipboard: false,
            schedule: None,
            bond: false,
            edges: false,
            race_protocols: false,
            proxies: vec![],
            max_height: 0,
            subtitles: vec![],
            toured: false,
            check_updates: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Live {
    pub id: i64,
    pub name: String,
    pub total: Option<u64>,
    pub done: u64,
    pub received: u64,
    /// Everything has arrived, and the parts are being put into one file.
    pub joining: bool,
    /// A broadcast that is being recorded until it ends.
    pub live: bool,
    pub connections: usize,
    /// start, position, end, bytes per second
    pub pieces: Vec<(u64, u64, u64, u64)>,
    /// Parts already on disk: start, end
    pub have: Vec<(u64, u64)>,
    /// Where the data comes from: description, bytes, bytes per second of one connection.
    pub routes: Vec<(String, u64, u64)>,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// The list or an item's state changed.
    Changed,
    Finished { id: i64, name: String },
    Failed { id: i64, name: String, error: String },
}

struct Running {
    host: String,
    cancel: CancellationToken,
    /// Ends a recording and keeps it.
    finish: CancellationToken,
    progress: watch::Receiver<Progress>,
    /// What to become once the engine has stopped.
    then: State,
    remove: Option<bool>,
}

struct Inner {
    store: Store,
    settings: Mutex<Settings>,
    running: Mutex<HashMap<i64, Running>>,
    /// Set by `shutdown`, or a download that has just stopped would start again from the queue.
    closing: AtomicBool,
    limiter: Arc<Limiter>,
    events: broadcast::Sender<Event>,
    /// Tries without progress, and since when.
    tries: Mutex<HashMap<i64, (u32, Instant)>>,
    patience: Mutex<Vec<Duration>>,
    /// The download that gets the next fitting link from the browser, and since when.
    renewing: Mutex<Option<(i64, Instant)>>,
    /// Something the user should be told when the window opens.
    notice: Option<String>,
    options: Options,
    tools: PathBuf,
    /// Torrent files the user added, by info hash.
    torrents: PathBuf,
    /// Playlists without an address, by the last part of the address made up for them.
    playlists: PathBuf,
    /// Forms to send, each only once. They can hold passwords, so they are kept in memory only.
    forms: Mutex<HashMap<i64, Form>>,
    torrent_engine: tokio::sync::OnceCell<wormhole_torrent::Engine>,
}

/// Cheap to clone; all clones share one list.
#[derive(Clone)]
pub struct Manager(Arc<Inner>);

pub fn category(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "m4v" | "ts" | "mts" | "m2ts" | "mpg" | "mpeg" | "3gp" | "ogv" | "vob" => "Video",
        "mka" | "mp3" | "flac" | "wav" | "m4a" | "m4b" | "ogg" | "oga" | "opus" | "aac" | "wma" | "weba" | "aiff" | "aif" | "mid" | "midi" | "ape" | "alac" | "amr" | "ac3" | "eac3" => "Music",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "epub" | "csv" | "rtf" | "odt" | "ods" | "odp" | "mobi" | "azw3" | "md" | "djvu" => "Documents",
        "exe" | "msi" | "msix" | "apk" | "iso" | "img" | "dmg" | "deb" | "rpm" | "jar" | "appx" => "Programs",
        "zip" | "rar" | "7z" | "gz" | "xz" | "tar" | "bz2" | "zst" | "tgz" | "txz" | "cab" | "lz4" => "Compressed",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" | "heic" | "bmp" | "tif" | "tiff" | "ico" | "psd" | "jxl" => "Images",
        _ => "Other",
    }
}

/// The hash in a magnet link, which also names the stored .torrent file.
fn info_hash(url: &str) -> Option<String> {
    let hash = url.strip_prefix("magnet:?xt=urn:btih:")?.split('&').next()?;
    (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
}

/// Stream names have no extension until they are finished.
fn category_of(kind: Kind, name: &str, choice: Option<&Choice>) -> &'static str {
    match category(name) {
        "Other" if choice.is_some_and(|c| c.audio_only) => "Music",
        "Other" if matches!(kind, Kind::Stream | Kind::Video) => "Video",
        c => c,
    }
}

fn host(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}

fn within(schedule: Option<(u16, u16)>, minute: u16) -> bool {
    match schedule {
        None => true,
        Some((from, to)) if from <= to => (from..to).contains(&minute),
        Some((from, to)) => minute >= from || minute < to, // Runs past midnight.
    }
}

impl Manager {
    pub fn open(data: &Path) -> Result<Self> {
        Self::with_options(data, Options::default())
    }

    pub fn with_options(data: &Path, options: Options) -> Result<Self> {
        std::fs::create_dir_all(data).map_err(|e| e.to_string())?;
        log::start(data);
        let (store, damaged) = Store::open_or_replace(&data.join("wormhole.db")).map_err(|e| format!("The download list could not be opened: {e}"))?;
        let notice = damaged.map(|old| {
            log::note(format!("the download list was damaged and is now {}", old.display()));
            format!("The download list was damaged, so Wormhole has started a new one. Downloaded files are not affected. The old list was kept as {}.", old.display())
        });
        let settings: Settings = store.settings().unwrap_or_default();
        let limiter = options.limiter.clone();
        limiter.set(settings.speed_limit);
        Ok(Self(Arc::new(Inner {
            store,
            settings: Mutex::new(settings),
            running: Mutex::default(),
            closing: AtomicBool::new(false),
            limiter,
            events: broadcast::channel(256).0,
            tries: Mutex::default(),
            patience: Mutex::new(problem::PATIENCE.to_vec()),
            renewing: Mutex::default(),
            notice,
            options,
            tools: tools::default_dir(),
            torrents: data.join("torrents"),
            playlists: data.join("playlists"),
            forms: Mutex::default(),
            torrent_engine: Default::default(),
        })))
    }

    /// Which helper programs for video pages are available.
    pub fn tools(&self) -> Tools {
        tools::find(&self.0.tools)
    }

    /// Fetches missing helper programs. Call only when the user has agreed.
    pub async fn install_tools(&self, progress: watch::Sender<Progress>) -> Result<()> {
        tools::install(&self.0.tools, false, CancellationToken::new(), progress).await.map_err(|e| e.to_string())
    }

    /// Something that went wrong while starting.
    pub fn notice(&self) -> Option<String> {
        self.0.notice.clone()
    }

    /// For tests, which cannot wait for minutes.
    pub fn set_patience(&self, steps: Vec<Duration>) {
        *self.0.patience.lock().unwrap() = steps;
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    fn emit(&self, e: Event) {
        let _ = self.0.events.send(e);
    }

    pub fn list(&self) -> Result<Vec<Item>> {
        let mut list = self.0.store.list().map_err(|e| e.to_string())?;
        let running = self.0.running.lock().unwrap();
        for i in &mut list {
            i.stopping = running.get(&i.id).and_then(|r| match (r.remove, r.then) {
                (Some(_), _) => Some(Stopping::Removing),
                (None, State::Paused) => Some(Stopping::Pausing),
                _ if r.finish.is_cancelled() => Some(Stopping::Saving),
                _ => None,
            });
        }
        Ok(list)
    }

    pub fn settings(&self) -> Settings {
        self.0.settings.lock().unwrap().clone()
    }

    pub fn set_settings(&self, mut s: Settings) -> Result<()> {
        s.max_connections = s.max_connections.clamp(1, 256);
        s.parallel = s.parallel.clamp(1, 32);
        s.parallel_per_server = s.parallel_per_server.clamp(1, 32);
        s.subtitles = s.subtitles.iter().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).take(20).collect();
        s.proxies.retain(|p| !p.trim().is_empty());
        for p in &mut s.proxies {
            *p = p.trim().to_string();
            let ok = url::Url::parse(p).is_ok_and(|u| matches!(u.scheme(), "http" | "socks5" | "socks5h") && u.has_host());
            if !ok {
                return Err("Proxy addresses must look like http://host:port or socks5://host:port.".into());
            }
        }
        self.0.store.save_settings(&s).map_err(|e| e.to_string())?;
        self.0.limiter.set(s.speed_limit);
        *self.0.settings.lock().unwrap() = s;
        self.pump();
        Ok(())
    }

    /// Adds a download and starts it when there is room.
    pub fn add(&self, new: NewDownload) -> Result<i64> {
        if let Some(subtitles) = new.pick.as_ref().and_then(|p| p.subtitles.clone())
            && subtitles != self.settings().subtitles
        {
            self.set_settings(Settings { subtitles, ..self.settings() })?;
        }
        let id = self.insert(new)?;
        self.pump();
        Ok(id)
    }

    /// Lists the qualities and subtitles of a video. None if the address is not a video.
    pub async fn video_menu(&self, url: &str, headers: &[(String, String)], cookies: &[Cookie], kind: Option<Kind>, playlist: Option<String>) -> Result<Option<VideoMenu>> {
        let parsed = url::Url::parse(url.trim()).map_err(|_| "That is not a valid address.".to_string())?;
        let kind = kind.unwrap_or_else(|| Kind::of(&parsed));
        if !matches!(kind, Kind::Stream | Kind::Video) || !matches!(parsed.scheme(), "http" | "https") {
            return Ok(None);
        }
        let menu = wormhole_media::menu(url.trim(), headers, cookies, kind, playlist, &self.tools()).await.map_err(|e| e.to_string())?;
        let s = self.settings();
        Ok(Some(VideoMenu { chosen: menu.matching(&s.subtitles), menu, max_height: s.max_height }))
    }

    /// Adds the contents of a .torrent file.
    pub fn add_torrent_file(&self, torrent: &[u8], new: NewDownload) -> Result<i64> {
        let (name, url) = wormhole_torrent::describe(torrent).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.0.torrents).map_err(|e| e.to_string())?;
        std::fs::write(self.0.torrents.join(info_hash(&url).ok_or("invalid torrent")?), torrent).map_err(|e| e.to_string())?;
        self.add(NewDownload { name: new.name.or(Some(name)), url, kind: Some(Kind::Torrent), ..new })
    }

    fn insert(&self, mut new: NewDownload) -> Result<i64> {
        new.url = new.url.trim().to_string();
        let url = url::Url::parse(&new.url).map_err(|_| "That is not a valid address.".to_string())?;
        if url.scheme() == "magnet" {
            new.url = wormhole_torrent::normalise(&new.url).map_err(|e| e.to_string())?;
        } else if !matches!(url.scheme(), "http" | "https" | "ftp" | "ftps") {
            return Err(format!("Addresses starting with \"{}:\" are not supported.", url.scheme()));
        }
        let ftp = url.scheme().starts_with("ftp");
        if ftp {
            new.kind = Some(Kind::File); // There are no pages.
        }
        let sure = new.kind.is_some();
        let kind = *new.kind.get_or_insert_with(|| Kind::of(&url));
        // Anything else may yet turn out to be a page with a video.
        if sure && kind != Kind::Video {
            new.cookies.clear();
        }
        let guess = match (&new.name, kind) {
            (Some(n), _) => filename::sanitise(&n.replace(['/', '\\'], "_")),
            (None, Kind::Stream) => wormhole_media::title(&url),
            (None, Kind::Torrent) if url.scheme() == "magnet" => {
                let name = url.query_pairs().find(|(k, _)| k == "dn").map(|(_, v)| v.replace(['/', '\\'], "_"));
                filename::sanitise(&name.unwrap_or_else(|| "torrent".into()))
            }
            (None, _) => filename::from_response(None, &url, None),
        };
        new.mirrors.retain(|m| !m.trim().is_empty());
        for m in &mut new.mirrors {
            *m = m.trim().to_string();
            if !url::Url::parse(m).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
                return Err(format!("This mirror is not a valid address: {m}"));
            }
        }
        let settings = self.settings();
        let choice = matches!(kind, Kind::Stream | Kind::Video).then(|| {
            let p = new.pick.clone().unwrap_or_default();
            Choice {
                max_height: p.max_height.unwrap_or(settings.max_height),
                audio_only: p.audio_only,
                subtitles: p.subtitles.unwrap_or_else(|| settings.subtitles.clone()),
            }
        });
        let category = category_of(kind, &guess, choice.as_ref());
        let dir = new.dir.clone().unwrap_or_else(|| {
            if settings.sort_into_folders { settings.folder.join(category) } else { settings.folder }
        });
        if let Some(text) = new.playlist.as_deref().filter(|_| kind == Kind::Stream) {
            let file = self.playlist_file(&new.url).ok_or("This playlist has no usable name.")?;
            std::fs::create_dir_all(&self.0.playlists).and_then(|()| std::fs::write(file, text)).map_err(|e| e.to_string())?;
        }
        let id = self.0.store.insert(&new, &guess, &dir, category, choice.as_ref(), sure).map_err(|e| e.to_string())?;
        if let Some(form) = new.form {
            self.0.forms.lock().unwrap().insert(id, form);
        }
        self.emit(Event::Changed);
        Ok(id)
    }

    /// Where the text of a playlist without an address is kept. The extension ends the address of
    /// its page with "#playlist-" and a number.
    fn playlist_file(&self, url: &str) -> Option<PathBuf> {
        let name = url.split_once('#')?.1;
        let number = name.strip_prefix("playlist-")?;
        (number.len() == 16 && number.bytes().all(|b| b.is_ascii_hexdigit())).then(|| self.0.playlists.join(name))
    }

    pub fn pause(&self, id: i64) -> Result<()> {
        if let Some(r) = self.0.running.lock().unwrap().get_mut(&id) {
            r.then = State::Paused;
            r.cancel.cancel();
            self.emit(Event::Changed);
            return Ok(());
        }
        if self.0.store.state(id) == Some(State::Queued) || self.0.store.state(id) == Some(State::Waiting) {
            self.set_state(id, State::Paused, None);
        }
        Ok(())
    }

    /// Stops recording a broadcast and saves what there is.
    pub fn finish(&self, id: i64) {
        if let Some(r) = self.0.running.lock().unwrap().get(&id).filter(|r| r.progress.borrow().live) {
            r.finish.cancel();
            self.emit(Event::Changed);
        }
    }

    /// Changes to the newest yt-dlp and tries again.
    pub async fn newest_tools(&self, id: i64) -> Result<()> {
        tools::newest(&self.0.tools, CancellationToken::new(), watch::Sender::new(Progress::default())).await.map_err(|e| format!("The newest yt-dlp could not be installed: {e}"))?;
        self.resume(id)
    }

    pub fn resume(&self, id: i64) -> Result<()> {
        if let Some(r) = self.0.running.lock().unwrap().get_mut(&id) {
            if r.cancel.is_cancelled() {
                r.then = State::Queued; // Pressed while still pausing.
                self.emit(Event::Changed);
            }
            return Ok(());
        }
        if matches!(self.0.store.state(id), Some(State::Paused | State::Failed | State::Waiting)) {
            self.set_state(id, State::Queued, None);
            self.pump();
        }
        Ok(())
    }

    /// Changes the folder. A running download is not disturbed: its file moves when it is finished.
    pub async fn set_folder(&self, id: i64, dir: &Path) -> Result<()> {
        if !dir.is_absolute() {
            return Err("That is not a folder.".into());
        }
        let item = self.0.store.get(id).map_err(|e| e.to_string())?.ok_or("That download is no longer listed.")?;
        if matches!(item.state, State::Failed | State::Paused | State::Queued | State::Waiting) {
            return self.move_partial(item, dir).await;
        }
        self.0.store.set_move(id, dir).map_err(|e| e.to_string())?;
        // It may have finished while the user was choosing.
        self.move_finished(id).await;
        self.emit(Event::Changed);
        Ok(())
    }

    /// Takes what has arrived so far to another folder, for when the first one is full or unusable.
    async fn move_partial(&self, item: Item, dir: &Path) -> Result<()> {
        if item.dir == dir {
            return Ok(());
        }
        let parts = self.partial(&item);
        let to = dir.to_path_buf();
        let moved = tokio::task::spawn_blocking(move || {
            if parts.iter().any(|p| p.file_name().is_some_and(|n| to.join(n).exists())) {
                return Err(std::io::Error::other("there is already an unfinished download of that name"));
            }
            parts.iter().try_for_each(|p| relocate::relocate(p, &to).map(drop))
        });
        moved.await.map_err(|e| e.to_string())?.map_err(|e| format!("The unfinished file could not be moved: {e}"))?;
        self.0.store.set_dir(item.id, dir).map_err(|e| e.to_string())?;
        self.emit(Event::Changed);
        Ok(())
    }

    async fn move_finished(&self, id: i64) {
        let Some((from, dir)) = self.0.store.take_move(id) else { return };
        if from.parent() == Some(&dir) {
            return;
        }
        let to = dir.clone();
        let moved = tokio::task::spawn_blocking(move || relocate::relocate(&from, &to)).await;
        match moved.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
            Ok(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if let Err(e) = self.0.store.moved(id, &dir, &path, &name) {
                    log::note(format!("could not save the new folder: {e}"));
                }
                self.move_extra(id, &path).await;
            }
            Err(e) => self.set_state(id, State::Done, Some(&format!("Still in the first folder, because moving failed: {e}"))),
        }
    }

    /// Subtitles follow their video, and take over its name in case that had to change.
    async fn move_extra(&self, id: i64, video: &Path) {
        let all = self.0.store.extra(id);
        if all.is_empty() {
            return;
        }
        let (video, old) = (video.to_path_buf(), all.clone());
        let moved = tokio::task::spawn_blocking(move || old.into_iter().map(|f| relocate::beside(&f, &video).unwrap_or(f)).collect::<Vec<_>>()).await;
        if let Err(e) = self.0.store.set_extra(id, &moved.unwrap_or(all)) {
            log::note(format!("could not save where the subtitles are: {e}"));
        }
    }

    /// Removes from the list. Unfinished data is always deleted; `delete_file` also
    /// deletes a completed file.
    pub fn remove(&self, id: i64, delete_file: bool) -> Result<()> {
        if let Some(r) = self.0.running.lock().unwrap().get_mut(&id) {
            r.remove = Some(delete_file);
            r.cancel.cancel();
            self.emit(Event::Changed);
            return Ok(());
        }
        self.discard(id, delete_file)
    }

    /// The files and folders that hold an unfinished download.
    fn partial(&self, item: &Item) -> Vec<PathBuf> {
        use wormhole_engine::journal::{Journal, META, PART, with_suffix};
        if item.kind == Kind::File {
            let found = Journal::find(&item.dir, &item.key);
            return found.map_or(vec![], |t| vec![with_suffix(&t, PART), with_suffix(&t, META)]);
        }
        let key = item.choice.as_ref().map_or(item.url.clone(), |c| c.work_key(&item.url));
        wormhole_engine::work::Work::find(&item.dir, &key).map_or(vec![], |w| vec![w.folder])
    }

    fn discard(&self, id: i64, delete_file: bool) -> Result<()> {
        if let Some(item) = self.0.store.get(id).map_err(|e| e.to_string())? {
            if item.state == State::Done {
                if delete_file {
                    for f in self.0.store.extra(id) {
                        let _ = std::fs::remove_file(f);
                    }
                }
                if let Some(p) = item.path.filter(|_| delete_file) {
                    // Only torrents can be folders.
                    let folder = item.kind == Kind::Torrent && p.is_dir();
                    match if folder { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) } {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                        _ => {}
                    }
                }
            } else {
                for p in self.partial(&item) {
                    let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                }
            }
        }
        self.0.tries.lock().unwrap().remove(&id);
        self.0.forms.lock().unwrap().remove(&id);
        let url = self.0.store.get(id).ok().flatten().map(|i| i.url).unwrap_or_default();
        self.0.store.delete(id).map_err(|e| e.to_string())?;
        if let Some(f) = self.playlist_file(&url)
            && !self.0.store.list().unwrap_or_default().iter().any(|i| i.url == url)
        {
            let _ = std::fs::remove_file(f);
        }
        self.emit(Event::Changed);
        Ok(())
    }

    /// Stops everything for good, keeping progress for the next start of the app.
    pub async fn shutdown(&self) {
        {
            let mut running = self.0.running.lock().unwrap();
            self.0.closing.store(true, Relaxed);
            for r in running.values_mut() {
                if r.then == State::Running {
                    r.then = State::Queued;
                }
                r.cancel.cancel();
            }
        }
        for _ in 0..100 {
            if self.0.running.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let rest = tokio::task::spawn_blocking(wormhole_engine::platform::finish_later_work);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), rest).await;
    }

    pub fn live(&self) -> Vec<Live> {
        let running = self.0.running.lock().unwrap();
        let live = running.iter().map(|(&id, r)| {
            let p = r.progress.borrow();
            Live {
                id,
                name: p.name.clone(),
                total: p.total,
                done: p.done,
                received: p.received,
                joining: p.joining,
                live: p.live,
                connections: p.connections,
                pieces: p.pieces.iter().map(|p| (p.start, p.pos, p.end, p.speed)).collect(),
                have: p.have.clone(),
                routes: p.routes.iter().map(|r| (r.label.clone(), r.bytes, r.speed)).collect(),
            }
        });
        live.collect()
    }

    /// The speed over the whole download so far, saved whenever it stops.
    pub fn speeds(&self, id: i64) -> Option<SpeedGraph> {
        self.0.store.speeds(id)?.graph()
    }

    fn set_state(&self, id: i64, s: State, error: Option<&str>) {
        if let Err(e) = self.0.store.set_state(id, s, error) {
            log::note(format!("could not save state: {e}"));
        }
        self.emit(Event::Changed);
    }

    /// Starts queued downloads while there is room. Call it after changes, and every
    /// minute so the schedule takes effect.
    pub fn pump(&self) {
        let settings = self.settings();
        if !within(settings.schedule, self.0.store.local_minute()) {
            return;
        }
        let Ok(queue) = self.0.store.queued() else { return };
        for item in queue {
            let running = self.0.running.lock().unwrap();
            // Recordings can go on for hours, and need little of the line.
            let busy = || running.values().filter(|r| !r.progress.borrow().live);
            if busy().count() >= settings.parallel {
                return;
            }
            let host = host(&item.url);
            // The state is read again under the lock, so two calls cannot start one item twice.
            // Magnet links name no server.
            if !host.is_empty() && busy().filter(|r| r.host == host).count() >= settings.parallel_per_server {
                continue;
            }
            drop(running);
            self.start(item, settings.max_connections, false);
        }
    }

    fn start(&self, item: Item, max: usize, fail_fast: bool) -> Option<watch::Receiver<Progress>> {
        let mut running = self.0.running.lock().unwrap();
        // Read again under the lock, so two calls cannot start one item twice.
        if self.0.closing.load(Relaxed) || running.contains_key(&item.id) || self.0.store.state(item.id) != Some(State::Queued) {
            return None;
        }
        let (tx, progress) = watch::channel(Progress::default());
        let (cancel, finish) = (CancellationToken::new(), CancellationToken::new());
        let r = Running {
            host: host(&item.url),
            cancel: cancel.clone(),
            finish: finish.clone(),
            progress: progress.clone(),
            then: State::Running,
            remove: None,
        };
        running.insert(item.id, r);
        self.set_state(item.id, State::Running, None);
        drop(running);
        let (me, mut watched) = (self.clone(), progress.clone());
        tokio::spawn(async move {
            // A recording gives up its place in the queue.
            if watched.wait_for(|p| p.live).await.is_ok() {
                me.pump();
            }
        });
        let me = self.clone();
        tokio::spawn(async move {
            let (id, name) = (item.id, item.name.clone());
            let work = tokio::spawn({
                let me = me.clone();
                async move { me.run(item, cancel, finish, tx, max, fail_fast).await }
            });
            if let Err(e) = work.await {
                // Otherwise it would seem to run for ever, and block the queue.
                log::note(format!("download {id} crashed: {e}"));
                me.0.running.lock().unwrap().remove(&id);
                let p = Problem::new("crash", "Something went wrong inside Wormhole", "What has arrived so far is kept. Please send a report.", &[problem::Action::Retry, problem::Action::Report]);
                me.failed(id, name, &p);
                me.pump();
            }
        });
        Some(progress)
    }

    /// Takes over a browser download. It starts at once, ahead of the queue, and counts as
    /// taken only when the same file is really arriving; otherwise the browser keeps it.
    pub async fn capture(&self, new: NewDownload, size: Option<u64>, mime: Option<String>) -> Result<i64> {
        let old = self.to_renew(&new, size);
        let id = match old {
            Some(id) => {
                self.0.store.set_link(id, &new).map_err(|e| e.to_string())?;
                if let Some(form) = new.form {
                    self.0.forms.lock().unwrap().insert(id, form);
                }
                self.set_state(id, State::Queued, None);
                id
            }
            // The browser wants this very file, whatever its address looks like.
            None => self.insert(NewDownload { kind: Some(Kind::File), ..new })?,
        };
        let item = self.0.store.get(id).map_err(|e| e.to_string())?.ok_or("removed")?;
        let mut progress = self.start(item, self.settings().max_connections, true);
        let is_html = |m: &Option<String>| m.as_deref().is_some_and(|m| m.starts_with("text/html"));
        let check = |total: Option<u64>, got: &Option<String>| {
            let wrong_size = size.is_some_and(|s| total.is_some_and(|t| t != s));
            if wrong_size || is_html(got) && !is_html(&mime) {
                return Err("the server sent something different".to_string());
            }
            Ok(id)
        };
        let arriving = async {
            while let Some(p) = progress.as_mut() {
                let ended = p.changed().await.is_err();
                let now = p.borrow_and_update().clone();
                if now.received > 0 {
                    return check(now.total, &now.mime);
                }
                if ended {
                    break;
                }
            }
            // The state is saved just after the engine lets go of its progress channel.
            for _ in 0..40 {
                match self.0.store.get(id).ok().flatten() {
                    Some(i) if i.state == State::Done => return check(i.total, &None),
                    Some(i) if i.state == State::Failed => return Err(i.error.unwrap_or_default()),
                    _ => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                }
            }
            Err("could not start".into())
        };
        let limit = std::time::Duration::from_secs(8);
        let result = tokio::time::timeout(limit, arriving).await.unwrap_or_else(|_| Err("no reply in time".into()));
        if result.is_err() && old.is_none() {
            self.remove(id, true)?;
        }
        result
    }

    /// Lets the next fitting download of the browser continue this one. Returns the page to get it from.
    pub fn renew(&self, id: i64) -> Result<String> {
        let item = self.0.store.get(id).map_err(|e| e.to_string())?.ok_or("That download is no longer listed.")?;
        let page = item.page.ok_or("The page this download came from is not known.")?;
        *self.0.renewing.lock().unwrap() = Some((id, Instant::now()));
        Ok(page)
    }

    fn to_renew(&self, new: &NewDownload, size: Option<u64>) -> Option<i64> {
        let mut renewing = self.0.renewing.lock().unwrap();
        let (id, _) = renewing.filter(|(_, since)| since.elapsed() < RENEW_WITHIN)?;
        let item = self.0.store.get(id).ok().flatten().filter(|i| matches!(i.state, State::Failed | State::Paused | State::Waiting))?;
        // Another file the user happens to download meanwhile must stay one of its own.
        let extension = |n: &str| Path::new(n).extension().map(|e| e.to_ascii_lowercase());
        let fits = match (size, item.total) {
            (Some(a), Some(b)) => a == b && new.name.as_deref().is_none_or(|n| extension(n) == extension(&item.name)),
            _ => new.name.as_deref() == Some(&item.name),
        };
        fits.then(|| renewing.take()).flatten().map(|r| r.0)
    }

    async fn run(
        &self,
        item: Item,
        cancel: CancellationToken,
        finish: CancellationToken,
        tx: watch::Sender<Progress>,
        max: usize,
        fail_fast: bool,
    ) {
        #[cfg(test)]
        assert!(!item.url.contains("crash-here"), "a test wants a crash");
        let started = std::time::Instant::now();
        let (headers, name, sha256, mirrors, cookies) = self.0.store.request(item.id).unwrap_or_default();
        if item.kind == Kind::Video && tools::stale(&self.0.tools) {
            // Video sites change often, and old versions stop working. Offline, try anyway.
            let update = tools::install(&self.0.tools, true, cancel.clone(), watch::Sender::new(Progress::default()));
            if let Err(e) = update.await {
                log::note(format!("could not update the video tools: {e}"));
            }
        }
        let existing = self.0.store.earlier(&item.url).map(|(path, len, etag)| Existing { path, len, etag });
        let s = self.settings();
        let opts = Options {
            max_connections: max,
            fail_fast,
            identify: !item.sure,
            bond: s.bond,
            edges: s.edges,
            race_protocols: s.race_protocols,
            proxies: s.proxies.iter().filter_map(|p| url::Url::parse(p).ok()).map(Arc::new).collect(),
            ..self.0.options.clone()
        };
        let (url, dir) = (item.url.clone(), item.dir.clone());
        let mut recorder = speeds::Recorder::new(self.0.store.speeds(item.id).unwrap_or_default(), tx.subscribe());
        let work = async {
            if item.kind == Kind::Torrent {
                let torrent = info_hash(&url).and_then(|h| std::fs::read(self.0.torrents.join(h)).ok());
                let job = wormhole_torrent::Job { url, torrent, headers, dir, name, web_seeds: true };
                let engine = self.0.torrent_engine.get_or_try_init(wormhole_torrent::Engine::start);
                match engine.await {
                    Ok(e) => e.download(job, opts, cancel, tx).await,
                    Err(e) => Err(e),
                }
            } else if item.kind == Kind::File {
                let form = self.0.forms.lock().unwrap().remove(&item.id);
                if item.form && form.is_none() {
                    Err(EngineError::Known(Cause::Form, String::new()))
                } else {
                    // The same address can give another file for another form.
                    let existing = existing.filter(|_| !item.form);
                    let req = Request { url, headers, dir, name, sha256, existing, mirrors, key: Some(item.key.clone()), form };
                    download(req, opts, cancel, tx).await
                }
            } else {
                let playlist = self.playlist_file(&url).and_then(|f| std::fs::read_to_string(f).ok());
                let job = wormhole_media::Job { url, headers, cookies, dir, name, playlist, choice: item.choice.clone().unwrap_or_default(), tools: self.tools(), finish };
                match item.kind {
                    Kind::Video => wormhole_media::video(job, opts, cancel, tx).await,
                    _ => wormhole_media::stream(job, opts, cancel, tx).await,
                }
            }
        };
        let result = tokio::select! { r = work => r, _ = recorder.follow() => unreachable!() };
        let speeds = recorder.finish(result.as_ref().ok().map(|o| o.received));
        if let Err(e) = self.0.store.set_speeds(item.id, &speeds) {
            log::note(format!("could not save the speed graph: {e}"));
        }
        if let Err(e) = self.0.store.add_time(item.id, started.elapsed().as_secs_f64()) {
            log::note(format!("could not save the download time: {e}"));
        }

        let last = {
            let running = self.0.running.lock().unwrap();
            running.get(&item.id).map(|r| r.progress.borrow().clone()).unwrap_or_default()
        };
        if !last.name.is_empty() {
            let _ = self.0.store.set_progress(item.id, &last.name, category_of(item.kind, &last.name, item.choice.as_ref()), last.total, last.done);
        }
        let r = self.0.running.lock().unwrap().remove(&item.id);
        let (then, remove) = r.map_or((State::Paused, None), |r| (r.then, r.remove));
        let result = match result {
            Err(EngineError::LeadsTo(lead)) if then == State::Running && remove.is_none() => {
                log::note(format!("download {} is no file but a {lead:?} ({})", item.id, item.url));
                self.change_kind(&item, lead);
                return self.pump();
            }
            // Nothing was found on the page, so it is offered as what it is.
            Err(EngineError::Known(Cause::Unreadable, why)) if item.kind == Kind::Video && !item.sure => {
                if let Err(e) = self.0.store.set_kind(item.id, Kind::File, None, false) {
                    log::note(format!("could not save state: {e}"));
                }
                Err(EngineError::Known(Cause::WebPage, format!("No video or sound was found on it. {why}")))
            }
            other => other,
        };
        match result {
            Ok(o) => self.completed(item.id, &o).await,
            // A connection that breaks while stopping is no failure.
            Err(e) if matches!(e, EngineError::Cancelled) || then != State::Running || remove.is_some() => {
                let s = if then == State::Running { State::Paused } else { then };
                self.set_state(item.id, s, None);
            }
            Err(e) => {
                log::note(format!("download {} failed: {e} ({})", item.id, item.url));
                let mut tries = self.0.tries.lock().unwrap();
                if last.received > 0 {
                    tries.remove(&item.id); // Progress earns new patience.
                }
                let (n, since) = tries.get(&item.id).copied().unwrap_or((0, Instant::now()));
                let begun = last.received > 0 || item.done > 0;
                // The browser still has its own copy of a file that never arrived.
                let hopeless = fail_fast && !begun || item.form || since.elapsed() > problem::GIVE_UP;
                let online = !nic::list().is_empty();
                let wait = problem::wait(&e, online, begun, n, &self.0.patience.lock().unwrap()).filter(|_| !hopeless);
                if let Some((after, p)) = wait {
                    tries.insert(item.id, (n + 1, since));
                    drop(tries);
                    self.wait(item.id, after, &p);
                } else {
                    tries.remove(&item.id);
                    drop(tries);
                    let name = if last.name.is_empty() { item.name } else { last.name };
                    let mut p = match e {
                        EngineError::Status(403) if !begun && item.page.is_none() => Problem::refused(),
                        _ => Problem::of(&e, item.kind, item.page.is_some()),
                    };
                    if item.kind == Kind::Video && p.code == "unreadable" && tools::can_be_newer(&self.0.tools) {
                        p.actions.insert(0, problem::Action::NewestTools);
                    }
                    if item.form {
                        p.actions.retain(|a| *a != problem::Action::Retry); // That takes the form again.
                    }
                    self.failed(item.id, name, &p);
                }
            }
        }
        if let Some(delete) = remove {
            let _ = self.discard(item.id, delete);
        }
        self.pump();
    }

    fn change_kind(&self, item: &Item, lead: Lead) {
        let kind = match lead {
            Lead::Stream => Kind::Stream,
            Lead::Torrent => Kind::Torrent,
            Lead::Page => Kind::Video,
        };
        let s = self.settings();
        let choice = (kind != Kind::Torrent).then_some(Choice { max_height: s.max_height, audio_only: false, subtitles: s.subtitles });
        if let Err(e) = self.0.store.set_kind(item.id, kind, choice.as_ref(), lead != Lead::Page) {
            log::note(format!("could not save state: {e}"));
        }
        self.set_state(item.id, State::Queued, None);
    }

    /// Saves the web page itself, if that is what the user wants.
    pub fn save_page(&self, id: i64) -> Result<()> {
        self.0.store.set_kind(id, Kind::File, None, true).map_err(|e| e.to_string())?;
        self.resume(id)
    }

    fn failed(&self, id: i64, name: String, p: &Problem) {
        if let Err(e) = self.0.store.set_problem(id, State::Failed, p, None) {
            log::note(format!("could not save state: {e}"));
        }
        self.emit(Event::Changed);
        self.emit(Event::Failed { id, name, error: p.text() });
    }

    /// Puts a download aside until `after`, or until the PC is online again if that is endless.
    fn wait(&self, id: i64, after: Duration, p: &Problem) {
        let offline = after == Duration::MAX;
        let next = (!offline).then(|| log::now() + after.as_secs() as i64);
        if let Err(e) = self.0.store.set_problem(id, State::Waiting, p, next) {
            log::note(format!("could not save state: {e}"));
        }
        self.emit(Event::Changed);
        let me = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            if offline {
                while nic::list().is_empty() {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await; // Names cannot be looked up at once.
            } else {
                tokio::time::sleep(after).await;
            }
            let Some(me) = me.upgrade().map(Manager) else { return };
            // The user may have paused it or tried again, or an even later try was agreed.
            if me.0.store.get(id).ok().flatten().is_some_and(|i| i.state == State::Waiting && i.next_try == next) {
                me.set_state(id, State::Queued, None);
                me.pump();
            }
        });
    }

    /// What a helper needs to know about one download, without anything private.
    pub fn report(&self, id: i64) -> Result<String> {
        let i = self.0.store.get(id).map_err(|e| e.to_string())?.ok_or("That download is no longer listed.")?;
        let tools = self.tools();
        let have = |t: &Option<PathBuf>| if t.is_some() { "yes" } else { "no" };
        let problem = i.problem.as_ref().map_or(String::new(), |p| format!(" ({})", p.code));
        let text = format!(
            "Wormhole {}\nDownload {}: {:?}, {:?}{problem}\nAddress: {}\nProblem: {}\nReceived: {} of {}\nVideo tools: yt-dlp {}, Deno {}, ffmpeg {}\n\n{}",
            env!("CARGO_PKG_VERSION"), i.id, i.kind, i.state, i.url, i.error.unwrap_or_default(), i.done, i.total.map_or("unknown".into(), |t| t.to_string()),
            have(&tools.ytdlp), have(&tools.deno), have(&tools.ffmpeg), log::recent(40)
        );
        Ok(log::clean(&text))
    }

    async fn completed(&self, id: i64, o: &Outcome) {
        let name = o.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Err(e) = self.0.store.complete(id, &name, category(&name), o) {
            log::note(format!("could not save history: {e}"));
        }
        self.move_finished(id).await;
        if let Some(note) = &o.note
            && self.0.store.get(id).ok().flatten().is_some_and(|i| i.error.is_none())
        {
            self.set_state(id, State::Done, Some(note));
        }
        self.emit(Event::Changed);
        self.emit(Event::Finished { id, name });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_crash_fails_only_the_one_download() {
        let d = tempfile::tempdir().unwrap();
        let m = Manager::with_options(d.path(), Options { remember_hosts: false, ..Default::default() }).unwrap();
        m.set_settings(Settings { folder: d.path().into(), parallel: 1, ..m.settings() }).unwrap();
        let id = m.add(NewDownload { url: "http://127.0.0.1:9/crash-here".into(), ..Default::default() }).unwrap();
        for _ in 0..200 {
            let i = m.0.store.get(id).unwrap().unwrap();
            if i.state == State::Failed {
                assert_eq!(i.problem.unwrap().code, "crash");
                assert!(m.live().is_empty(), "it still holds a place in the queue");
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("it seems to run for ever");
    }

    #[test]
    fn schedules_can_cross_midnight() {
        assert!(within(None, 5));
        assert!(within(Some((60, 120)), 60) && !within(Some((60, 120)), 120));
        assert!(within(Some((1380, 360)), 10) && !within(Some((1380, 360)), 700));
    }

    #[cfg(windows)]
    #[test]
    fn secrets_round_trip() {
        let sealed = secret::protect(b"session=abc").unwrap();
        assert!(!sealed.windows(3).any(|w| w == b"abc"));
        assert_eq!(secret::unprotect(&sealed).unwrap(), b"session=abc");
    }
}

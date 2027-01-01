//! The download list: queue, history and settings.
pub mod diagnose;
mod relocate;
mod secret;
mod speeds;
mod store;
pub mod update;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
pub use speeds::SpeedGraph;
use store::Store;
use tokio::sync::{broadcast, watch};
pub use tokio_util::sync::CancellationToken;
use wormhole_engine::limiter::Limiter;
use wormhole_engine::{Error as EngineError, Existing, Options, Outcome, Progress, Request, download, filename};

use wormhole_media::tools;
pub use wormhole_media::{Choice, Cookie, Kind, tools::Found as Tools};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stopping {
    Pausing,
    Removing,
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
    options: Options,
    tools: PathBuf,
    /// Torrent files the user added, by info hash.
    torrents: PathBuf,
    torrent_engine: tokio::sync::OnceCell<wormhole_torrent::Engine>,
}

/// Cheap to clone; all clones share one list.
#[derive(Clone)]
pub struct Manager(Arc<Inner>);

pub fn category(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "m4v" | "ts" => "Video",
        "mka" | "mp3" | "flac" | "wav" | "m4a" | "ogg" | "opus" | "aac" => "Music",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "epub" | "csv" => "Documents",
        "exe" | "msi" | "msix" | "apk" | "iso" | "img" => "Programs",
        "zip" | "rar" | "7z" | "gz" | "xz" | "tar" | "bz2" | "zst" | "tgz" => "Compressed",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" => "Images",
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
        let store = Store::open(&data.join("wormhole.db")).map_err(|e| e.to_string())?;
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
            options,
            tools: tools::default_dir(),
            torrents: data.join("torrents"),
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
    pub async fn video_menu(&self, url: &str, headers: &[(String, String)], cookies: &[Cookie], kind: Option<Kind>) -> Result<Option<VideoMenu>> {
        let parsed = url::Url::parse(url.trim()).map_err(|_| "That is not a valid address.".to_string())?;
        let kind = kind.unwrap_or_else(|| Kind::of(&parsed));
        if !matches!(kind, Kind::Stream | Kind::Video) || !matches!(parsed.scheme(), "http" | "https") {
            return Ok(None);
        }
        let menu = wormhole_media::menu(url.trim(), headers, cookies, kind, &self.tools()).await.map_err(|e| e.to_string())?;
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
        if !matches!(url.scheme(), "http" | "https" | "magnet") {
            return Err(format!("Addresses starting with \"{}:\" are not supported.", url.scheme()));
        }
        let kind = *new.kind.get_or_insert_with(|| Kind::of(&url));
        if kind != Kind::Video {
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
        let id = self.0.store.insert(&new, &guess, &dir, category, choice.as_ref()).map_err(|e| e.to_string())?;
        self.emit(Event::Changed);
        Ok(id)
    }

    pub fn pause(&self, id: i64) -> Result<()> {
        if let Some(r) = self.0.running.lock().unwrap().get_mut(&id) {
            r.then = State::Paused;
            r.cancel.cancel();
            self.emit(Event::Changed);
            return Ok(());
        }
        if self.0.store.state(id) == Some(State::Queued) {
            self.set_state(id, State::Paused, None);
        }
        Ok(())
    }

    pub fn resume(&self, id: i64) -> Result<()> {
        if let Some(r) = self.0.running.lock().unwrap().get_mut(&id) {
            if r.cancel.is_cancelled() {
                r.then = State::Queued; // Pressed while still pausing.
                self.emit(Event::Changed);
            }
            return Ok(());
        }
        if matches!(self.0.store.state(id), Some(State::Paused | State::Failed)) {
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
        self.0.store.set_move(id, dir).map_err(|e| e.to_string())?;
        // It may have finished while the user was choosing.
        self.move_finished(id).await;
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
                    eprintln!("could not save the new folder: {e}");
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
            eprintln!("could not save where the subtitles are: {e}");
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

    fn discard(&self, id: i64, delete_file: bool) -> Result<()> {
        use wormhole_engine::journal::{Journal, META, PART, with_suffix};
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
            } else if item.kind != Kind::File {
                let key = item.choice.as_ref().map_or(item.url.clone(), |c| c.work_key(&item.url));
                if let Some(w) = wormhole_engine::work::Work::find(&item.dir, &key) {
                    w.remove();
                }
            } else if let Some(t) = Journal::find(&item.dir, &item.url) {
                let _ = std::fs::remove_file(with_suffix(&t, PART));
                let _ = std::fs::remove_file(with_suffix(&t, META));
            }
        }
        self.0.store.delete(id).map_err(|e| e.to_string())?;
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
            eprintln!("could not save state: {e}");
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
            if running.len() >= settings.parallel {
                return;
            }
            let host = host(&item.url);
            // The state is read again under the lock, so two calls cannot start one item twice.
            // Magnet links name no server.
            if !host.is_empty() && running.values().filter(|r| r.host == host).count() >= settings.parallel_per_server {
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
        let cancel = CancellationToken::new();
        let r = Running {
            host: host(&item.url),
            cancel: cancel.clone(),
            progress: progress.clone(),
            then: State::Running,
            remove: None,
        };
        running.insert(item.id, r);
        self.set_state(item.id, State::Running, None);
        drop(running);
        let me = self.clone();
        tokio::spawn(async move { me.run(item, cancel, tx, max, fail_fast).await });
        Some(progress)
    }

    /// Takes over a browser download. It starts at once, ahead of the queue, and counts as
    /// taken only when the same file is really arriving; otherwise the browser keeps it.
    pub async fn capture(&self, new: NewDownload, size: Option<u64>, mime: Option<String>) -> Result<i64> {
        // The browser wants this very file, whatever its address looks like.
        let id = self.insert(NewDownload { kind: Some(Kind::File), ..new })?;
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
        if result.is_err() {
            self.remove(id, true)?;
        }
        result
    }

    async fn run(
        &self,
        item: Item,
        cancel: CancellationToken,
        tx: watch::Sender<Progress>,
        max: usize,
        fail_fast: bool,
    ) {
        let started = std::time::Instant::now();
        let (headers, name, sha256, mirrors, cookies) = self.0.store.request(item.id).unwrap_or_default();
        if item.kind == Kind::Video && tools::stale(&self.0.tools) {
            // Video sites change often, and old versions stop working. Offline, try anyway.
            let update = tools::install(&self.0.tools, true, cancel.clone(), watch::Sender::new(Progress::default()));
            if let Err(e) = update.await {
                eprintln!("could not update the video tools: {e}");
            }
        }
        let existing = self.0.store.earlier(&item.url).map(|(path, len, etag)| Existing { path, len, etag });
        let s = self.settings();
        let opts = Options {
            max_connections: max,
            fail_fast,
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
                let req = Request { url, headers, dir, name, sha256, existing, mirrors, key: None };
                download(req, opts, cancel, tx).await
            } else {
                let job = wormhole_media::Job { url, headers, cookies, dir, name, choice: item.choice.clone().unwrap_or_default(), tools: self.tools() };
                match item.kind {
                    Kind::Video => wormhole_media::video(job, opts, cancel, tx).await,
                    _ => wormhole_media::stream(job, opts, cancel, tx).await,
                }
            }
        };
        let result = tokio::select! { r = work => r, _ = recorder.follow() => unreachable!() };
        let speeds = recorder.finish(result.as_ref().ok().map(|o| o.received));
        if let Err(e) = self.0.store.set_speeds(item.id, &speeds) {
            eprintln!("could not save the speed graph: {e}");
        }
        if let Err(e) = self.0.store.add_time(item.id, started.elapsed().as_secs_f64()) {
            eprintln!("could not save the download time: {e}");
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
        match result {
            Ok(o) => self.completed(item.id, &o).await,
            // A connection that breaks while stopping is no failure.
            Err(e) if matches!(e, EngineError::Cancelled) || then != State::Running || remove.is_some() => {
                let s = if then == State::Running { State::Paused } else { then };
                self.set_state(item.id, s, None);
            }
            Err(e) => {
                let error = e.to_string();
                self.set_state(item.id, State::Failed, Some(&error));
                let name = if last.name.is_empty() { item.name } else { last.name };
                self.emit(Event::Failed { id: item.id, name, error });
            }
        }
        if let Some(delete) = remove {
            let _ = self.discard(item.id, delete);
        }
        self.pump();
    }

    async fn completed(&self, id: i64, o: &Outcome) {
        let name = o.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Err(e) = self.0.store.complete(id, &name, category(&name), o) {
            eprintln!("could not save history: {e}");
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

//! SQLite storage.
use crate::speeds::Speeds;
use crate::problem::Problem;
use crate::{Choice, Cookie, Item, Kind, NewDownload, Settings, State, secret};
use rusqlite::{Connection, OptionalExtension, Result, Row, params};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use wormhole_engine::Outcome;

pub struct Store(Mutex<Connection>);

/// Headers, wanted name, SHA-256, mirrors and cookies.
type RequestParts = (Vec<(String, String)>, Option<String>, Option<String>, Vec<String>, Vec<Cookie>);

const COLUMNS: &str = "id, url, name, dir, state, total, done, error, category, added, finished, path, kind, move_to, choice, took, problem, next_try, page, coalesce(key, url), coalesce(sure, 1), coalesce(form, 0)";

fn seal<T: serde::Serialize>(all: &[T]) -> Option<Vec<u8>> {
    let plain = serde_json::to_vec(all).ok().filter(|_| !all.is_empty())?;
    secret::protect(&plain)
}

fn unseal<T: serde::de::DeserializeOwned>(sealed: Option<Vec<u8>>) -> Vec<T> {
    let plain = sealed.and_then(|s| secret::unprotect(&s));
    plain.and_then(|p| serde_json::from_slice(&p).ok()).unwrap_or_default()
}

fn state_name(s: State) -> &'static str {
    match s {
        State::Queued => "queued",
        State::Running => "running",
        State::Waiting => "waiting",
        State::Paused => "paused",
        State::Done => "done",
        State::Failed => "failed",
    }
}

fn parse_state(s: &str) -> State {
    match s {
        "queued" => State::Queued,
        "running" => State::Running,
        "waiting" => State::Waiting,
        "done" => State::Done,
        "failed" => State::Failed,
        _ => State::Paused,
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::File => "file",
        Kind::Stream => "stream",
        Kind::Video => "video",
        Kind::Torrent => "torrent",
    }
}

fn parse_kind(s: Option<&str>) -> Kind {
    match s {
        Some("stream") => Kind::Stream,
        Some("video") => Kind::Video,
        Some("torrent") => Kind::Torrent,
        _ => Kind::File,
    }
}

fn item(r: &Row) -> Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        url: r.get(1)?,
        name: r.get(2)?,
        dir: PathBuf::from(r.get::<_, String>(3)?),
        state: parse_state(&r.get::<_, String>(4)?),
        stopping: None,
        total: r.get::<_, Option<i64>>(5)?.map(|n| n as u64),
        done: r.get::<_, i64>(6)? as u64,
        error: r.get(7)?,
        category: r.get(8)?,
        added: r.get(9)?,
        finished: r.get(10)?,
        path: r.get::<_, Option<String>>(11)?.map(PathBuf::from),
        kind: parse_kind(r.get::<_, Option<String>>(12)?.as_deref()),
        move_to: r.get::<_, Option<String>>(13)?.map(PathBuf::from),
        choice: r.get::<_, Option<String>>(14)?.and_then(|c| serde_json::from_str(&c).ok()),
        took: r.get(15)?,
        problem: r.get::<_, Option<String>>(16)?.and_then(|p| serde_json::from_str(&p).ok()),
        next_try: r.get(17)?,
        page: r.get(18)?,
        key: r.get(19)?,
        sure: r.get(20)?,
        form: r.get(21)?,
    })
}

/// Whether the file itself is damaged, as opposed to being locked or out of reach.
fn damaged(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::*;
    matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase))
}

impl Store {
    /// Starts with an empty list if the old one is damaged, which is then kept under the returned name.
    pub fn open_or_replace(path: &Path) -> Result<(Self, Option<PathBuf>)> {
        let sound = Self::open(path).and_then(|s| {
            let fine: String = s.db().query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            Ok((s, fine == "ok"))
        });
        match sound {
            Ok((s, true)) => return Ok((s, None)),
            Ok((_, false)) => {} // Closes it, so that it can be renamed.
            Err(e) if damaged(&e) => {}
            Err(e) => return Err(e),
        }
        let with = |p: &Path, end: &str| { let mut p = p.as_os_str().to_owned(); p.push(end); PathBuf::from(p) };
        let aside = path.with_file_name(format!("wormhole-damaged-{}.db", wormhole_engine::log::now()));
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::rename(with(path, end), with(&aside, end));
        }
        Ok((Self::open(path)?, Some(aside)))
    }

    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS downloads (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 url TEXT NOT NULL, name TEXT NOT NULL, dir TEXT NOT NULL,
                 state TEXT NOT NULL, total INTEGER, done INTEGER NOT NULL DEFAULT 0,
                 error TEXT, category TEXT NOT NULL,
                 added INTEGER NOT NULL DEFAULT (unixepoch()), finished INTEGER,
                 path TEXT, etag TEXT, wanted_name TEXT, sha256 TEXT, headers BLOB);
             CREATE INDEX IF NOT EXISTS by_url ON downloads (url);
             CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
             -- Whatever was running when the app closed carries on.
             UPDATE downloads SET state = 'queued' WHERE state IN ('running', 'waiting');",
        )?;
        // Added later; these fail harmlessly when the column is already there.
        for add in ["downloads ADD COLUMN mirrors TEXT", "downloads ADD COLUMN kind TEXT", "downloads ADD COLUMN move_to TEXT", "downloads ADD COLUMN choice TEXT", "downloads ADD COLUMN extra TEXT", "downloads ADD COLUMN speeds TEXT", "downloads ADD COLUMN cookies BLOB", "downloads ADD COLUMN took REAL", "downloads ADD COLUMN problem TEXT", "downloads ADD COLUMN next_try INTEGER", "downloads ADD COLUMN page TEXT", "downloads ADD COLUMN key TEXT", "downloads ADD COLUMN sure INTEGER", "downloads ADD COLUMN form INTEGER", "settings ADD COLUMN proxies BLOB"] {
            let _ = db.execute(&format!("ALTER TABLE {add}"), []);
        }
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap()
    }

    pub fn insert(&self, n: &NewDownload, name: &str, dir: &Path, category: &str, choice: Option<&Choice>, sure: bool) -> Result<i64> {
        let state = state_name(if n.paused { State::Paused } else { State::Queued });
        let db = self.db();
        db.execute(
            "INSERT INTO downloads (url, name, dir, state, category, wanted_name, sha256, headers, mirrors, kind, choice, cookies, page, sure, form)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                n.url,
                name,
                dir.to_string_lossy(),
                state,
                category,
                n.name,
                n.sha256,
                seal(&n.headers),
                n.mirrors.join("\n"),
                kind_name(n.kind.unwrap_or_default()),
                choice.and_then(|c| serde_json::to_string(c).ok()),
                seal(&n.cookies),
                n.page,
                sure,
                n.form.is_some()
            ],
        )?;
        Ok(db.last_insert_rowid())
    }

    pub fn list(&self) -> Result<Vec<Item>> {
        self.select("ORDER BY id DESC")
    }

    pub fn queued(&self) -> Result<Vec<Item>> {
        self.select("WHERE state = 'queued' ORDER BY id")
    }

    fn select(&self, rest: &str) -> Result<Vec<Item>> {
        let db = self.db();
        let mut q = db.prepare(&format!("SELECT {COLUMNS} FROM downloads {rest}"))?;
        q.query_map([], item)?.collect()
    }

    pub fn get(&self, id: i64) -> Result<Option<Item>> {
        self.db().query_row(&format!("SELECT {COLUMNS} FROM downloads WHERE id = ?1"), [id], item).optional()
    }

    pub fn state(&self, id: i64) -> Option<State> {
        let s: Result<String> = self.db().query_row("SELECT state FROM downloads WHERE id = ?1", [id], |r| r.get(0));
        s.ok().map(|s| parse_state(&s))
    }

    pub fn request(&self, id: i64) -> Result<RequestParts> {
        let q = "SELECT headers, wanted_name, sha256, mirrors, cookies FROM downloads WHERE id = ?1";
        self.db().query_row(q, [id], |r| {
            let mirrors: Option<String> = r.get(3)?;
            Ok((unseal(r.get(0)?), r.get(1)?, r.get(2)?, mirrors.unwrap_or_default().lines().map(String::from).collect(), unseal(r.get(4)?)))
        })
    }

    /// The latest completed download of this address: path, length and ETag.
    pub fn earlier(&self, url: &str) -> Option<(PathBuf, u64, String)> {
        let q = "SELECT path, total, etag FROM downloads
                 WHERE url = ?1 AND state = 'done' AND etag IS NOT NULL ORDER BY id DESC LIMIT 1";
        self.db()
            .query_row(q, [url], |r| Ok((r.get::<_, String>(0)?.into(), r.get::<_, i64>(1)? as u64, r.get(2)?)))
            .ok()
    }

    pub fn set_state(&self, id: i64, s: State, error: Option<&str>) -> Result<()> {
        let q = "UPDATE downloads SET state = ?2, error = ?3, problem = NULL, next_try = NULL WHERE id = ?1";
        self.db().execute(q, params![id, state_name(s), error]).map(drop)
    }

    /// Like `set_state`, with what the user can do about it, and when the next try is due.
    pub fn set_problem(&self, id: i64, s: State, p: &Problem, next_try: Option<i64>) -> Result<()> {
        let q = "UPDATE downloads SET state = ?2, error = ?3, problem = ?4, next_try = ?5 WHERE id = ?1";
        self.db().execute(q, params![id, state_name(s), p.text(), serde_json::to_string(p).ok(), next_try]).map(drop)
    }

    /// `sure` once the user or the browser has said so, and not just the address.
    pub fn set_kind(&self, id: i64, kind: Kind, choice: Option<&Choice>, sure: bool) -> Result<()> {
        let q = "UPDATE downloads SET kind = ?2, choice = ?3, sure = ?4 WHERE id = ?1";
        self.db().execute(q, params![id, kind_name(kind), choice.and_then(|c| serde_json::to_string(c).ok()), sure]).map(drop)
    }

    /// A fresh address for the same file. What has arrived is still found under the first one.
    pub fn set_link(&self, id: i64, n: &NewDownload) -> Result<()> {
        let q = "UPDATE downloads SET key = coalesce(key, url), url = ?2, headers = ?3, form = ?4 WHERE id = ?1";
        self.db().execute(q, params![id, n.url, seal(&n.headers), n.form.is_some()]).map(drop)
    }

    /// Its parts must have been moved already.
    pub fn set_dir(&self, id: i64, dir: &Path) -> Result<()> {
        let q = "UPDATE downloads SET dir = ?2, move_to = NULL WHERE id = ?1";
        self.db().execute(q, params![id, dir.to_string_lossy()]).map(drop)
    }

    pub fn set_progress(&self, id: i64, name: &str, category: &str, total: Option<u64>, done: u64) -> Result<()> {
        let q = "UPDATE downloads SET name = ?2, category = ?3, total = ?4, done = ?5 WHERE id = ?1";
        self.db().execute(q, params![id, name, category, total.map(|n| n as i64), done as i64]).map(drop)
    }

    pub fn complete(&self, id: i64, name: &str, category: &str, o: &Outcome) -> Result<()> {
        // The login details are no longer needed.
        let q = "UPDATE downloads SET state = 'done', error = NULL, problem = NULL, next_try = NULL, name = ?2, category = ?3, path = ?4,
                 total = ?5, done = ?5, etag = ?6, finished = unixepoch(), headers = NULL, cookies = NULL WHERE id = ?1";
        self.db().execute(q, params![id, name, category, o.path.to_string_lossy(), o.bytes as i64, o.etag])?;
        self.set_extra(id, &o.extra)
    }

    /// Files that belong to a finished download.
    pub fn extra(&self, id: i64) -> Vec<PathBuf> {
        let q = "SELECT extra FROM downloads WHERE id = ?1";
        let json: Option<String> = self.db().query_row(q, [id], |r| r.get(0)).ok().flatten();
        json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    pub fn set_extra(&self, id: i64, files: &[PathBuf]) -> Result<()> {
        let json = serde_json::to_string(files).ok().filter(|_| !files.is_empty());
        self.db().execute("UPDATE downloads SET extra = ?2 WHERE id = ?1", params![id, json]).map(drop)
    }

    pub fn speeds(&self, id: i64) -> Option<Speeds> {
        let q = "SELECT speeds FROM downloads WHERE id = ?1";
        let json: Option<String> = self.db().query_row(q, [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&json?).ok()
    }

    pub fn set_speeds(&self, id: i64, speeds: &Speeds) -> Result<()> {
        let json = serde_json::to_string(speeds).ok();
        self.db().execute("UPDATE downloads SET speeds = ?2 WHERE id = ?1", params![id, json]).map(drop)
    }

    /// Adds the time of one run, so that pauses and waiting do not count.
    pub fn add_time(&self, id: i64, seconds: f64) -> Result<()> {
        let q = "UPDATE downloads SET took = coalesce(took, 0) + ?2 WHERE id = ?1";
        self.db().execute(q, params![id, seconds]).map(drop)
    }

    pub fn set_move(&self, id: i64, dir: &Path) -> Result<()> {
        let q = "UPDATE downloads SET move_to = ?2 WHERE id = ?1";
        self.db().execute(q, params![id, dir.to_string_lossy()]).map(drop)
    }

    /// File and new folder of a finished download that is to be moved. Hands them out only once.
    pub fn take_move(&self, id: i64) -> Option<(PathBuf, PathBuf)> {
        let db = self.db();
        let q = "SELECT path, move_to FROM downloads WHERE id = ?1 AND state = 'done' AND move_to IS NOT NULL";
        let found: (String, String) = db.query_row(q, [id], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
        db.execute("UPDATE downloads SET move_to = NULL WHERE id = ?1", [id]).ok()?;
        Some((found.0.into(), found.1.into()))
    }

    pub fn moved(&self, id: i64, dir: &Path, path: &Path, name: &str) -> Result<()> {
        let q = "UPDATE downloads SET dir = ?2, path = ?3, name = ?4, error = NULL WHERE id = ?1";
        self.db().execute(q, params![id, dir.to_string_lossy(), path.to_string_lossy(), name]).map(drop)
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.db().execute("DELETE FROM downloads WHERE id = ?1", [id]).map(drop)
    }

    pub fn settings(&self) -> Option<Settings> {
        let q = "SELECT json, proxies FROM settings";
        let (json, sealed): (String, Option<Vec<u8>>) =
            self.db().query_row(q, [], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
        let mut s: Settings = serde_json::from_str(&json).ok()?;
        if let Some(p) = sealed.and_then(|p| secret::unprotect(&p)) {
            s.proxies = serde_json::from_slice(&p).unwrap_or_default();
        }
        Some(s)
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        // Proxy addresses can contain passwords, so they are stored encrypted.
        let proxies = serde_json::to_vec(&s.proxies).ok().and_then(|p| secret::protect(&p));
        let json = serde_json::to_string(&Settings { proxies: vec![], ..s.clone() }).expect("settings are plain data");
        let q = "INSERT INTO settings (id, json, proxies) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET json = ?1, proxies = ?2";
        self.db().execute(q, params![json, proxies]).map(drop)
    }

    /// Minutes since local midnight; SQLite already knows the time zone.
    pub fn local_minute(&self) -> u16 {
        let q = "SELECT strftime('%H', 'now', 'localtime') * 60 + strftime('%M', 'now', 'localtime')";
        self.db().query_row(q, [], |r| r.get(0)).unwrap_or(0)
    }
}

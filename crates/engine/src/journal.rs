//! Crash-safe progress record kept next to a partial download.
use crate::rangeset::RangeSet;
use crate::writer::Mapped;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const PART: &str = "whpart";
pub const META: &str = "whmeta";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Journal {
    pub version: u32,
    /// The address as requested, before redirects.
    pub url: String,
    pub name: String,
    pub len: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub done: Vec<(u64, u64)>,
    /// Tells the file from a login page that the same address may lead to later.
    #[serde(default)]
    pub mime: Option<String>,
    /// Set once mirrors have contributed, because only this can prove their data.
    #[serde(default)]
    pub sha256: Option<String>,
}

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".");
    s.push(suffix);
    s.into()
}

impl Journal {
    pub fn done_set(&self) -> RangeSet {
        RangeSet::from_ranges(&self.done)
    }

    pub fn load(target: &Path) -> Option<Self> {
        let j: Self = serde_json::from_slice(&fs::read(with_suffix(target, META)).ok()?).ok()?;
        let part = fs::metadata(with_suffix(target, PART)).ok()?;
        let sane = j.version == 1 && part.len() == j.len && j.done.iter().all(|&(s, e)| s < e && e <= j.len);
        sane.then_some(j)
    }

    /// Finds an unfinished download of `url` in `dir`.
    pub fn find(dir: &Path, url: &str) -> Option<PathBuf> {
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == META) {
                let target = path.with_extension("");
                if Self::load(&target).is_some_and(|j| j.url == url) {
                    return Some(target);
                }
            }
        }
        None
    }

    /// `self.done` must describe writes issued before this call: the data is flushed
    /// to disk first, so the record never claims bytes a power cut could lose.
    pub fn save(&self, target: &Path, map: Option<&Mapped>) -> io::Result<()> {
        self.save_unless(target, map, &Mutex::new(false))
    }

    /// Like `save`, but does nothing if `obsolete` was set while the data was being flushed.
    pub fn save_unless(&self, target: &Path, map: Option<&Mapped>, obsolete: &Mutex<bool>) -> io::Result<()> {
        if let Some(m) = map {
            m.flush()?;
        }
        OpenOptions::new().write(true).open(with_suffix(target, PART))?.sync_data()?;
        let obsolete = obsolete.lock().unwrap();
        if *obsolete {
            return Ok(());
        }
        let meta = with_suffix(target, META);
        let tmp = with_suffix(&meta, "tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, meta)
    }

    pub fn remove(target: &Path) {
        let _ = fs::remove_file(with_suffix(target, META));
    }
}

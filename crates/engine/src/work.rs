//! A folder next to the final file, for downloads that consist of several pieces.
use crate::{Result, filename};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const EXT: &str = "whwork";

#[derive(Serialize, Deserialize)]
struct About {
    url: String,
    name: String,
}

pub struct Work {
    pub folder: PathBuf,
    /// The name wanted for the result.
    pub name: String,
}

impl Work {
    /// The folder of an unfinished download of `url`.
    pub fn find(dir: &Path, url: &str) -> Option<Self> {
        fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find_map(|folder| {
            if folder.extension().is_none_or(|e| e != EXT) {
                return None;
            }
            let about: About = serde_json::from_slice(&fs::read(folder.join("about.json")).ok()?).ok()?;
            (about.url == url).then_some(Self { folder, name: about.name })
        })
    }

    /// Continues in the existing folder, or starts a new one.
    pub fn open(dir: &Path, url: &str, name: &str) -> Result<Self> {
        fs::create_dir_all(dir)?;
        if let Some(w) = Self::find(dir, url) {
            return Ok(w);
        }
        let name = filename::sanitise(&name.replace(['/', '\\'], "_"));
        let mut folder = dir.join(format!("{name}.{EXT}"));
        let mut n = 1;
        // Creating it is the check, so that two downloads cannot get the same folder.
        while let Err(e) = fs::create_dir(&folder) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            folder = dir.join(format!("{name} ({n}).{EXT}"));
            n += 1;
        }
        let about = About { url: url.into(), name: name.clone() };
        fs::write(folder.join("about.json"), serde_json::to_vec(&about).expect("plain data"))?;
        Ok(Self { folder, name })
    }

    pub fn remove(&self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

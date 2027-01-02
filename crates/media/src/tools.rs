//! The helper programs: yt-dlp, Deno (which yt-dlp needs for some sites) and ffmpeg.
//! They are fetched only when the user asks, checked against their published SHA-256, and
//! kept in the app's own folder. Each version gets a new folder, as old ones may be in use.
use crate::{err, segments::small};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::header_map;
use wormhole_engine::{Options, Progress, Request, Result};

struct Tool {
    name: &'static str,
    exe: &'static str,
    /// The folder holding the archive and its checksums.
    from: &'static str,
    archive: &'static str,
    sums: &'static str,
    /// Unpack nothing but the program.
    only_exe: bool,
}

const TOOLS: [Tool; 3] = [
    Tool {
        name: "yt-dlp",
        exe: "yt-dlp.exe",
        from: "https://github.com/yt-dlp/yt-dlp/releases/latest/download/",
        archive: "yt-dlp_win.zip", // Starts faster than the single-file version.
        sums: "SHA2-256SUMS",
        only_exe: false,
    },
    Tool {
        name: "deno",
        exe: "deno.exe",
        from: "https://github.com/denoland/deno/releases/latest/download/",
        archive: "deno-x86_64-pc-windows-msvc.zip",
        sums: "deno-x86_64-pc-windows-msvc.zip.sha256sum",
        only_exe: false,
    },
    Tool {
        name: "ffmpeg",
        exe: "ffmpeg.exe",
        from: "https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download/",
        archive: "ffmpeg-master-latest-win64-gpl.zip",
        sums: "checksums.sha256",
        only_exe: true,
    },
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct Found {
    pub ytdlp: Option<PathBuf>,
    pub deno: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Default)]
struct Installed {
    /// Tool name to SHA-256 of the archive and the program's path inside `dir`.
    tools: BTreeMap<String, (String, PathBuf)>,
}

fn load(dir: &Path) -> Installed {
    fs::read(dir.join("tools.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Our own copy, or one the user has installed.
fn locate(dir: &Path, t: &Tool) -> Option<PathBuf> {
    let ours = load(dir).tools.remove(t.name).map(|(_, p)| dir.join(p)).filter(|p| p.is_file());
    ours.or_else(|| std::env::split_paths(&std::env::var_os("PATH")?).filter(|p| p.is_absolute()).map(|p| p.join(t.exe)).find(|p| p.is_file()))
}

/// Shared by the app and the command line.
pub fn default_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    PathBuf::from(base).join("Wormhole").join("tools")
}

pub fn find(dir: &Path) -> Found {
    let [ytdlp, deno, ffmpeg] = TOOLS.each_ref().map(|t| locate(dir, t));
    Found { ytdlp, deno, ffmpeg }
}

/// The checksum for `archive`; some lists hold several files, some just one.
fn checksum(list: &str, archive: &str) -> Option<String> {
    let hash = |l: &str| l.split_whitespace().find(|w| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_ascii_lowercase);
    let named = list.lines().filter(|l| l.split_whitespace().any(|w| w.trim_start_matches('*') == archive)).find_map(hash);
    let all: Vec<_> = list.lines().filter_map(hash).collect();
    named.or_else(|| if let [one] = &all[..] { Some(one.clone()) } else { None })
}

fn unpack(archive: &Path, to: &Path, t: &Tool) -> Result<PathBuf> {
    let broken = |e: zip::result::ZipError| err(format!("The archive of {} is damaged: {e}", t.name));
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).map_err(broken)?;
    let mut program = None;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(broken)?;
        // Leaves out names that would escape the folder.
        let Some(name) = f.enclosed_name() else { continue };
        let is_program = name.file_name().is_some_and(|n| n == t.exe);
        if f.is_dir() || t.only_exe && !is_program {
            continue;
        }
        let path = to.join(&name);
        fs::create_dir_all(path.parent().unwrap_or(to))?;
        std::io::copy(&mut f, &mut fs::File::create(&path)?)?;
        if is_program {
            program = Some(name);
        }
    }
    program.ok_or_else(|| err(format!("The archive of {} does not contain the program.", t.name)))
}

/// Newer than the last release. Sites change often, and it can take weeks until the next one.
const NIGHTLY: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/latest/download/";

/// Whether the user has asked for the newest yt-dlp. After a month the normal one is as new.
fn nightly(dir: &Path) -> bool {
    let age = fs::metadata(dir.join("nightly")).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    age.is_some_and(|a| a < Duration::from_secs(30 * 86_400))
}

/// Whether trying the newest yt-dlp could help. A copy that the user installed is left alone.
pub fn can_be_newer(dir: &Path) -> bool {
    !nightly(dir) && load(dir).tools.contains_key("yt-dlp")
}

/// Changes to the newest yt-dlp, without waiting for its next release.
pub async fn newest(dir: &Path, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<()> {
    touch(&dir.join("nightly"))?;
    let done = install(dir, true, cancel, progress).await;
    if done.is_err() {
        let _ = fs::remove_file(dir.join("nightly")); // So that it can be tried again.
    }
    done
}

/// Installs what is missing, and with `update` also newer versions of our own copies.
pub async fn install(dir: &Path, update: bool, cancel: CancellationToken, progress: watch::Sender<Progress>) -> Result<()> {
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = ONE_AT_A_TIME.lock().await;
    fs::create_dir_all(dir)?;
    for t in &TOOLS {
        let ours = load(dir).tools.get(t.name).cloned();
        let present = locate(dir, t).is_some();
        if present && !(update && ours.is_some()) {
            continue;
        }
        let from = if t.name == "yt-dlp" && nightly(dir) { NIGHTLY } else { t.from };
        let url = |file: &str| format!("{from}{file}");
        let list = Url::parse(&url(t.sums)).expect("constant address");
        let (list, _) = small(&list, &header_map(&[]), 1 << 20).await?;
        let sha = checksum(&String::from_utf8_lossy(&list), t.archive)
            .ok_or_else(|| err(format!("The checksum of {} could not be found.", t.name)))?;
        if present && ours.is_some_and(|o| o.0 == sha) {
            continue;
        }
        let version = format!("{}-{}", t.name, &sha[..12]);
        let folder = dir.join(&version);
        let request = Request {
            url: url(t.archive),
            headers: vec![],
            dir: dir.into(),
            name: Some(format!("{version}.zip")),
            sha256: Some(sha.clone()),
            existing: None,
            mirrors: vec![],
            key: None,
            form: None,
        };
        let archive = wormhole_engine::download(request, Options::default(), cancel.clone(), progress.clone()).await?.path;
        let unpacked = tokio::task::spawn_blocking({
            let (archive, folder) = (archive.clone(), folder.clone());
            move || unpack(&archive, &folder, t)
        });
        let program = unpacked.await.map_err(|e| err(e.to_string()))?;
        let _ = fs::remove_file(&archive);
        let mut all = load(dir);
        let old = all.tools.insert(t.name.into(), (sha, Path::new(&version).join(program?)));
        let tmp = dir.join("tools.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&all).expect("plain data"))?;
        fs::rename(tmp, dir.join("tools.json"))?;
        if let Some(root) = old.and_then(|(_, p)| Some(dir.join(p.components().next()?))).filter(|r| *r != folder) {
            let _ = fs::remove_dir_all(root);
        }
    }
    touch(&dir.join("checked"))?;
    Ok(())
}

/// Gives a file the time of now. Writing nothing to an empty file would leave its time as it was.
fn touch(path: &Path) -> std::io::Result<()> {
    fs::File::options().create(true).truncate(true).write(true).open(path)?.set_modified(SystemTime::now())
}

/// Whether our copies were last compared with the newest versions over a day ago.
pub fn stale(dir: &Path) -> bool {
    let age = fs::metadata(dir.join("checked")).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    !load(dir).tools.is_empty() && age.is_none_or(|a| a > Duration::from_secs(86400))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_yt_dlp_is_offered_once_and_only_for_our_own_copy() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!can_be_newer(dir.path()));
        let ours = Installed { tools: BTreeMap::from([("yt-dlp".into(), ("x".into(), "y".into()))]) };
        fs::write(dir.path().join("tools.json"), serde_json::to_vec(&ours).unwrap()).unwrap();
        assert!(can_be_newer(dir.path()));
        fs::write(dir.path().join("nightly"), "").unwrap();
        assert!(!can_be_newer(dir.path()) && nightly(dir.path()));
        let old = SystemTime::now() - Duration::from_secs(31 * 86_400);
        fs::File::options().write(true).open(dir.path().join("nightly")).unwrap().set_modified(old).unwrap();
        assert!(can_be_newer(dir.path()));
    }

    #[test]
    fn checks_are_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let (mark, old) = (dir.path().join("checked"), SystemTime::now() - Duration::from_secs(90_000));
        fs::write(&mark, "").unwrap();
        fs::File::options().write(true).open(&mark).unwrap().set_modified(old).unwrap();
        touch(&mark).unwrap();
        assert!(fs::metadata(&mark).unwrap().modified().unwrap() > old + Duration::from_secs(80_000));
    }

    #[test]
    fn reads_both_kinds_of_checksum_list() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        assert_eq!(checksum(&format!("{a}  x.zip\n{b} *y.zip"), "y.zip"), Some(b.to_lowercase()));
        assert_eq!(checksum(&format!("Algorithm : SHA256\nHash : {b}\nPath : C:\\y.zip"), "y.zip"), Some(b.to_lowercase()));
        assert_eq!(checksum(&format!("{a}  x.zip\n{b}  z.zip"), "y.zip"), None);
    }
}

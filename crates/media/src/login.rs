//! Lends yt-dlp the user's login for one site.
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;
use wormhole_engine::Result;

/// As browsers describe them to extensions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Cookie {
    /// Starts with a dot if subdomains get it too.
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    /// Missing if it lasts until the browser closes.
    pub expiration_date: Option<f64>,
}

/// yt-dlp's cookie file. A file, because other programs can read command lines.
/// It lies in the user's own temporary folder and lives only as long as this value.
pub struct Login(PathBuf);

impl Login {
    /// None if there are no cookies for this site.
    pub fn new(url: &str, cookies: &[Cookie]) -> Result<Option<Self>> {
        let text = text(url, cookies);
        if text.is_empty() {
            return Ok(None);
        }
        let folder = std::env::temp_dir().join("wormhole-login");
        fs::create_dir_all(&folder)?;
        sweep(&folder);
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let login = Self(folder.join(format!("{}-{}-{now}.txt", std::process::id(), NEXT.fetch_add(1, Relaxed))));
        File::create_new(&login.0)?.write_all(format!("# Netscape HTTP Cookie File\n{text}").as_bytes())?;
        Ok(Some(login))
    }

    pub fn file(&self) -> &Path {
        &self.0
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        if fs::remove_file(&self.0).is_ok() {
            return;
        }
        // A yt-dlp that was just stopped may still have it open.
        let file = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if fs::remove_file(&file).is_ok() || !file.exists() {
                    return;
                }
            }
        });
    }
}

/// Removes what a crash left behind.
fn sweep(folder: &Path) {
    for f in fs::read_dir(folder).into_iter().flatten().flatten() {
        let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > Duration::from_secs(86_400)) {
            let _ = fs::remove_file(f.path());
        }
    }
}

/// One line for each cookie that the site of `url` may see.
fn text(url: &str, cookies: &[Cookie]) -> String {
    let Some(host) = Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)) else { return String::new() };
    let flag = |b| if b { "TRUE" } else { "FALSE" };
    let mut out = String::new();
    for c in cookies {
        let site = c.domain.trim_start_matches('.');
        let ours = !site.is_empty() && (host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.')));
        // A tab or line break would let a cookie pose as another one, for another site.
        let clean = [&c.domain, &c.path, &c.name, &c.value].iter().all(|s| !s.contains(|c: char| c.is_control()));
        if !ours || !clean || c.name.is_empty() {
            continue;
        }
        let ends = c.expiration_date.unwrap_or(0.0) as u64;
        let path = if c.path.is_empty() { "/" } else { &c.path };
        out += &format!("{}\t{}\t{path}\t{}\t{ends}\t{}\t{}\n", c.domain, flag(c.domain.starts_with('.')), flag(c.secure), c.name, c.value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sites_own_cookies_are_written() {
        let c = |domain: &str, name: &str, value: &str| Cookie { domain: domain.into(), path: "/".into(), name: name.into(), value: value.into(), secure: true, expiration_date: None };
        let all = [
            c(".a.test", "good", "1"),
            c("www.a.test", "host", "2"),
            c(".b.test", "other", "3"),
            c("a.test.evil", "other", "3"),
            c(".evila.test", "other", "3"),
            c(".test\t", "bad", "4"),
            c(".a.test", "bad", "4\n.bank.test\tTRUE\t/\tTRUE\t0\tx\ty"),
        ];
        let want = ".a.test\tTRUE\t/\tTRUE\t0\tgood\t1\nwww.a.test\tFALSE\t/\tTRUE\t0\thost\t2\n";
        assert_eq!(text("https://www.a.test/reel/1", &all), want);
        assert_eq!(text("https://xa.test/", &all), "");
    }

    #[test]
    fn the_file_disappears() {
        let c = Cookie { domain: "a.test".into(), name: "n".into(), ..Default::default() };
        let login = Login::new("https://a.test/", &[c]).unwrap().unwrap();
        let file = login.file().to_owned();
        assert!(file.exists());
        drop(login);
        assert!(!file.exists());
        assert!(Login::new("https://a.test/", &[]).unwrap().is_none());
    }
}

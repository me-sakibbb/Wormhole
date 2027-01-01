//! A small log file, so that a failure can be looked into afterwards. It never holds cookies,
//! headers, login details, or what follows the "?" of an address.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Once the file is this big, it becomes the older one of two.
const MOST: u64 = 512 << 10;
static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Without this, notes go to the console.
pub fn start(folder: &Path) {
    *FILE.lock().unwrap_or_else(PoisonError::into_inner) = Some(folder.join("wormhole.log"));
}

fn older(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

pub fn note(text: impl std::fmt::Display) {
    let text = clean(&text.to_string());
    let file = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(path) = &*file else { return eprintln!("{text}") };
    if fs::metadata(path).is_ok_and(|m| m.len() > MOST) {
        let _ = fs::rename(path, older(path));
    }
    let now = httpdate::fmt_http_date(SystemTime::now());
    let _ = OpenOptions::new().create(true).append(true).open(path).and_then(|mut f: File| writeln!(f, "{now}  {text}"));
}

/// The last lines, for a report.
pub fn recent(lines: usize) -> String {
    let file = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(path) = &*file else { return String::new() };
    let all = [older(path), path.clone()].map(|p| fs::read_to_string(p).unwrap_or_default()).concat();
    let all: Vec<&str> = all.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Takes out whatever could open someone's account or name them.
pub fn clean(text: &str) -> String {
    let home = std::env::var("USERPROFILE").ok().filter(|h| h.len() > 3);
    let text = home.map_or_else(|| text.to_string(), |h| text.replace(&h, "%USERPROFILE%"));
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(i) = ["http://", "https://", "ftp://", "ftps://", "magnet:"].iter().filter_map(|s| rest.find(s)).min() {
        out.push_str(&rest[..i]);
        let end = rest[i..].find(|c: char| c.is_whitespace() || "\"'<>()".contains(c)).map_or(rest.len(), |n| i + n);
        let url = &rest[i..end];
        let plain = &url[..url.find(['?', '#']).unwrap_or(url.len())];
        match plain.split_once("://") {
            Some((scheme, after)) => {
                let (host, path) = after.split_at(after.find('/').unwrap_or(after.len()));
                out.push_str(&format!("{scheme}://{}{path}", host.rsplit('@').next().unwrap_or(host)));
            }
            None => out.push_str(plain),
        }
        rest = &rest[end..];
    }
    out + rest
}

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_left_out() {
        assert_eq!(clean("no https://me:pw@a.test/x/f.zip?token=1#y (http://b.test?k=2) end"), "no https://a.test/x/f.zip (http://b.test) end");
        assert_eq!(clean("magnet:?xt=urn:btih:abc"), "magnet:");
        assert_eq!(clean("nothing"), "nothing");
    }
}

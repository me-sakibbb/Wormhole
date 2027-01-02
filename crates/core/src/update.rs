//! Finds newer versions of Wormhole on GitHub and fetches their installer.
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::connection::header_map;
use wormhole_engine::{Options, Progress, Request, download};

const INSTALLER: &str = "Wormhole-setup.exe";
/// The release workflow writes this between the news and the instructions for installing by hand.
const END_OF_NEWS: &str = "<!-- install -->";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct News {
    pub version: String,
    /// Simple Markdown: paragraphs, lists and bold text.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Update {
    pub version: String,
    pub size: u64,
    /// What changed in every version the user does not have yet, newest first.
    pub news: Vec<News>,
    #[serde(skip)]
    url: String,
    #[serde(skip)]
    sha256: String,
}

/// Where releases are listed, and how the address of every installer must begin.
pub struct Source {
    pub list: String,
    pub files: String,
}

impl Default for Source {
    fn default() -> Self {
        let site = env!("CARGO_PKG_REPOSITORY");
        Self {
            list: format!("{}/releases?per_page=30", site.replacen("https://github.com/", "https://api.github.com/repos/", 1)),
            files: format!("{site}/releases/download/"),
        }
    }
}

fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

/// The newest release above `current` that can be installed safely.
fn newest(releases: &Value, current: &str, files: &str) -> Option<Update> {
    let current = number(current)?;
    let mut newer: Vec<_> = releases.as_array()?.iter().filter_map(|r| {
        if r["draft"] == true || r["prerelease"] == true {
            return None;
        }
        let version = r["tag_name"].as_str()?.trim_start_matches('v').to_string();
        let number = number(&version).filter(|n| *n > current)?;
        let file = r["assets"].as_array()?.iter().find(|a| a["name"] == INSTALLER)?;
        let url = file["browser_download_url"].as_str().filter(|u| u.starts_with(files))?.to_string();
        // Without a checksum there is nothing to check the installer against.
        let sha256 = file["digest"].as_str()?.strip_prefix("sha256:").filter(|h| h.len() == 64)?.to_string();
        let text = r["body"].as_str().unwrap_or("").replace("\r\n", "\n");
        let text = text.split(END_OF_NEWS).next().unwrap_or("").trim().to_string();
        Some((number, News { version, text }, file["size"].as_u64()?, url, sha256))
    }).collect();
    newer.sort_by_key(|r| std::cmp::Reverse(r.0));
    let (_, first, size, url, sha256) = newer.first()?.clone();
    let news = newer.into_iter().map(|r| r.1).filter(|n| !n.text.is_empty()).collect();
    Some(Update { version: first.version, size, news, url, sha256 })
}

pub async fn check(source: &Source, current: &str) -> crate::Result<Option<Update>> {
    let list = Url::parse(&source.list).map_err(|e| e.to_string())?;
    let (json, _) = wormhole_media::small(&list, &header_map(&[]), 4 << 20).await.map_err(|e| e.to_string())?;
    let releases: Value = serde_json::from_slice(&json).map_err(|_| "GitHub sent an answer that Wormhole does not understand.")?;
    Ok(newest(&releases, current, &source.files))
}

/// Downloads the installer into `dir`, which is emptied first. A file with a wrong checksum is refused.
pub async fn fetch(update: &Update, dir: &Path, cancel: CancellationToken, progress: watch::Sender<Progress>) -> crate::Result<PathBuf> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let request = Request {
        url: update.url.clone(),
        headers: vec![],
        dir: dir.into(),
        name: Some(INSTALLER.into()),
        sha256: Some(update.sha256.clone()),
        existing: None,
        mirrors: vec![],
        key: None,
        form: None,
    };
    download(request, Options::default(), cancel, progress).await.map(|o| o.path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILES: &str = "https://example.com/files/";

    fn release(tag: &str, body: &str) -> Value {
        json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": [
            { "name": "SHA256SUMS.txt", "size": 85, "browser_download_url": format!("{FILES}{tag}/SHA256SUMS.txt") },
            { "name": INSTALLER, "size": 9, "digest": format!("sha256:{}", "a".repeat(64)), "browser_download_url": format!("{FILES}{tag}/{INSTALLER}") },
        ] })
    }

    #[test]
    fn offers_the_newest_version_with_all_missed_news() {
        let list = json!([release("v0.9.0", "nine"), release("v0.10.0", "ten\r\n- a\r\n\r\n<!-- install -->\r\nhow to"), release("v0.8.0", "eight")]);
        let u = newest(&list, "0.8.0", FILES).unwrap();
        assert_eq!((u.version.as_str(), u.url.as_str()), ("0.10.0", "https://example.com/files/v0.10.0/Wormhole-setup.exe"));
        let news: Vec<_> = u.news.iter().map(|n| (n.version.as_str(), n.text.as_str())).collect();
        assert_eq!(news, [("0.10.0", "ten\n- a"), ("0.9.0", "nine")]);
        assert_eq!(newest(&list, "0.10.0", FILES), None);
        assert_eq!(newest(&list, "1.0.0", FILES), None);
    }

    #[test]
    fn leaves_out_what_is_unfinished_or_cannot_be_checked() {
        let change = |f: fn(&mut Value)| {
            let mut r = release("v2.0.0", "");
            f(&mut r);
            newest(&json!([r]), "1.0.0", FILES)
        };
        assert!(change(|_| ()).is_some());
        assert_eq!(change(|r| r["draft"] = true.into()), None);
        assert_eq!(change(|r| r["prerelease"] = true.into()), None);
        assert_eq!(change(|r| r["tag_name"] = "nightly".into()), None);
        assert_eq!(change(|r| r["assets"][1]["digest"] = Value::Null), None);
        assert_eq!(change(|r| r["assets"][1]["browser_download_url"] = "https://elsewhere.com/Wormhole-setup.exe".into()), None);
        assert_eq!(newest(&json!({ "message": "rate limit" }), "1.0.0", FILES), None);
    }

    #[tokio::test]
    async fn refuses_an_installer_with_a_wrong_checksum() {
        let server = wormhole_testserver::start("127.0.0.1:0").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("update");
        let url = format!("http://{}/{INSTALLER}?size=300000", server.addr);
        let mut u = Update { version: "2.0.0".into(), size: 300_000, news: vec![], url, sha256: "a".repeat(64) };
        let get = |u: Update, to: PathBuf| async move { fetch(&u, &to, CancellationToken::new(), watch::channel(Progress::default()).0).await };
        let problem = get(u.clone(), folder.clone()).await.unwrap_err();
        assert!(!folder.join(INSTALLER).exists(), "{problem}");
        u.sha256 = problem.rsplit(' ').next().unwrap().to_string(); // The message names the real one.
        assert_eq!(get(u, folder.clone()).await.unwrap(), folder.join(INSTALLER));
    }
}

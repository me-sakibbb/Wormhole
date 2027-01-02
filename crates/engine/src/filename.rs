//! Works out a safe Windows file name for a download.
use crate::identify;
use crate::journal::{PART, with_suffix};
use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{fs, io};
use url::Url;

pub fn from_response(disposition: Option<&str>, url: &Url, content_type: Option<&str>) -> String {
    let mime = identify::plain(content_type);
    let usual = identify::extension(&mime);
    if let Some(name) = disposition.and_then(from_disposition) {
        let name = sanitise(&name);
        return if extension(&name).is_some() { name } else { with_extension(name, usual) };
    }
    let last = url.path_segments().and_then(|mut s| s.rfind(|s| !s.is_empty())).map(decode).unwrap_or_default();
    let script = extension(&last).is_some_and(|e| SCRIPTS.contains(&e.as_str()));
    if script || extension(&last).is_none() {
        // download.php?file=song.mp3
        let named = url.query_pairs().find(|(k, v)| ["filename", "file_name", "file", "fname", "fn", "name", "download"].contains(&k.to_ascii_lowercase().as_str()) && extension(v).is_some_and(|e| !SCRIPTS.contains(&e.as_str())));
        if let Some((_, v)) = named {
            return sanitise(&v);
        }
    }
    let name = sanitise(&last);
    match name.rfind('.') {
        Some(dot) if script && usual.is_some_and(|e| e != "html") => with_extension(name[..dot].to_string(), usual),
        _ if extension(&name).is_none() => with_extension(name, usual),
        _ => name,
    }
}

/// Pages that produce files; their names say nothing about the contents.
const SCRIPTS: &[&str] = &["php", "asp", "aspx", "ashx", "jsp", "cgi", "pl", "do", "cfm", "action"];

/// What follows the last dot, if that looks like a file type and not like "v1.2" or a sentence.
pub fn extension(name: &str) -> Option<String> {
    let (stem, e) = name.rsplit_once('.')?;
    let fits = !stem.is_empty() && (1..=10).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()) && !e.bytes().all(|b| b.is_ascii_digit());
    fits.then(|| e.to_ascii_lowercase())
}

pub fn with_extension(name: String, e: Option<&str>) -> String {
    match e {
        Some(e) => sanitise(&format!("{name}.{e}")),
        None => name,
    }
}

fn decode(s: &str) -> String {
    let bytes: Vec<u8> = percent_decode_str(s).collect();
    String::from_utf8(bytes).unwrap_or_else(|e| legacy(e.as_bytes()))
}

/// Text in the old encoding of this PC's language, which older servers there still send.
pub fn legacy(b: &[u8]) -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{CP_ACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar};
        let mut wide = vec![0u16; b.len() + 1];
        // SAFETY: both buffers are passed with their true sizes, and the text never becomes longer.
        let n = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, b.as_ptr(), b.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
        if n > 0 {
            return String::from_utf16_lossy(&wide[..n as usize]);
        }
    }
    String::from_utf8_lossy(b).into_owned()
}

fn from_disposition(value: &str) -> Option<String> {
    let mut plain = None;
    for part in split_params(value).into_iter().skip(1) {
        let Some((key, val)) = part.split_once('=') else { continue };
        let val = val.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            // RFC 5987: charset'language'percent-encoded
            "filename*" => {
                let mut bits = val.splitn(3, '\'');
                let charset = bits.next()?.to_ascii_lowercase();
                let raw = bits.nth(1)?;
                let bytes: Vec<u8> = percent_decode_str(raw).collect();
                return Some(match charset.as_str() {
                    "iso-8859-1" => bytes.iter().map(|&b| b as char).collect(),
                    _ => String::from_utf8_lossy(&bytes).into_owned(),
                });
            }
            "filename" => plain = Some(decode(&val.replace("\\\"", "\""))),
            _ => {}
        }
    }
    plain.filter(|s| !s.is_empty())
}

/// Splits on semicolons that are not inside quotes.
fn split_params(s: &str) -> Vec<&str> {
    let (mut out, mut quoted, mut from) = (Vec::new(), false, 0);
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[from..]);
    out
}

/// Removes anything that could escape the folder or that Windows rejects.
pub fn sanitise(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last
        .chars()
        // Direction overrides can disguise "exe.pdf" style names.
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let mut clean = clean.trim().trim_end_matches(['.', ' ']).to_string();
    if clean.is_empty() {
        return "download".into();
    }
    let stem = clean.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|r| r.len() == 1 && r.as_bytes()[0].is_ascii_digit());
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        clean.insert(0, '_');
    }
    while clean.encode_utf16().count() > 200 {
        // Shorten the stem, keep the extension.
        let cut = clean.rfind('.').filter(|&d| d > 0 && clean.len() - d <= 16).unwrap_or(clean.len());
        let at = clean[..cut].char_indices().next_back().map_or(0, |(i, _)| i);
        clean.replace_range(at..cut, "");
    }
    clean
}

/// Held from choosing a free name until something exists under it. Otherwise two downloads
/// with the same name could take it at once, and one would overwrite the other.
static NAMES: Mutex<()> = Mutex::new(());

fn names() -> MutexGuard<'static, ()> {
    NAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reserves a free name for a new download by creating its empty part file.
pub fn claim(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let _names = names();
    let path = unique(dir, name);
    fs::File::create_new(with_suffix(&path, PART))?;
    Ok(path)
}

/// Moves a finished file or folder into `dir` under a free name.
pub fn place(from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    let _names = names();
    let path = unique(dir, name);
    crate::platform::rename(from, &path)?;
    Ok(path)
}

/// Gives a finished part file the name it has claimed, or another if that was taken meanwhile.
/// `open` comes from `platform::open_to_rename`.
pub fn settle(part: &Path, open: Option<&fs::File>, target: &Path) -> io::Result<PathBuf> {
    let _names = names();
    let path = if target.exists() {
        unique(target.parent().unwrap_or(Path::new("")), &target.file_name().unwrap_or_default().to_string_lossy())
    } else {
        target.to_path_buf()
    };
    if !open.is_some_and(|f| crate::platform::rename_open(f, &path).is_ok()) {
        crate::platform::rename(part, &path)?;
    }
    Ok(path)
}

/// Adds " (1)", " (2)"... until neither the file nor a partial download exists.
fn unique(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut path = dir.join(name);
    let mut n = 1;
    while path.exists() || with_suffix(&path, PART).exists() {
        path = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headers_and_urls() {
        let u = Url::parse("https://a.test/x/my%20file.zip?q=1").unwrap();
        assert_eq!(from_response(None, &u, None), "my file.zip");
        let d = |s| from_response(Some(s), &u, None);
        assert_eq!(d("attachment; filename=\"a; b.txt\""), "a; b.txt");
        assert_eq!(d("attachment; filename=x.txt; filename*=UTF-8''%e2%82%ac.txt"), "€.txt");
        let root = Url::parse("https://a.test/").unwrap();
        assert_eq!(from_response(None, &root, Some("application/pdf")), "download.pdf");
        let n = |u: &str, t: &str| from_response(None, &Url::parse(&format!("https://a.test/{u}")).unwrap(), Some(t));
        assert_eq!(n("get.php?id=3", "video/mp4"), "get.mp4");
        assert_eq!(n("get.php?file=song%20a.mp3", "application/octet-stream"), "song a.mp3");
        assert_eq!(n("index.php", "text/html"), "index.php");
        assert_eq!(n("v1.2", "application/zip; x=y"), "v1.2.zip");
        assert_eq!(n("a.tar.gz", "application/gzip"), "a.tar.gz");
        assert_eq!(n("track", "audio/x-m4a"), "track.m4a");
        assert_eq!(d("attachment; filename=report"), "report");
        assert_eq!(from_response(Some("attachment; filename=report"), &u, Some("application/pdf")), "report.pdf");
    }

    #[test]
    fn simultaneous_downloads_never_share_a_name() {
        let d = tempfile::tempdir().unwrap();
        let (dir, start) = (d.path(), std::sync::Barrier::new(16));
        std::thread::scope(|s| {
            for i in 0..16 {
                let start = &start;
                s.spawn(move || {
                    let work = dir.join(format!("{i}.work"));
                    fs::write(&work, "x").unwrap();
                    start.wait();
                    if i % 2 == 0 {
                        place(&work, dir, "film.mp4").unwrap();
                    } else {
                        let target = claim(dir, "film.mp4").unwrap();
                        settle(&with_suffix(&target, PART), None, &target).unwrap();
                        fs::remove_file(work).unwrap();
                    }
                });
            }
        });
        assert_eq!(fs::read_dir(dir).unwrap().count(), 16);
    }

    #[test]
    fn blocks_dangerous_names() {
        assert_eq!(sanitise("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(sanitise("../.."), "download");
        assert_eq!(sanitise("con.txt"), "_con.txt");
        assert_eq!(sanitise("a:b?.txt. "), "a_b_.txt");
        assert_eq!(sanitise("x\u{202e}fdp.exe"), "xfdp.exe");
        let long = sanitise(&format!("{}.zip", "é".repeat(400)));
        assert!(long.ends_with(".zip") && long.encode_utf16().count() <= 200);
    }
}

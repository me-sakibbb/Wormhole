//! Works out what an address really leads to, from what the server says and the first bytes.
use url::Url;

/// Something that must not simply be saved, because nobody wants the list instead of the video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// An HLS or DASH playlist.
    Stream,
    Torrent,
    /// A web page, perhaps with a video.
    Page,
}

pub fn plain(mime: Option<&str>) -> String {
    mime.unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

/// Whether a file of this type can be one of them, so that its first bytes are worth a look.
pub fn worth_a_look(mime: &str, len: Option<u64>) -> bool {
    let vague = mime.is_empty() || ["text/", "xml", "mpegurl", "octet-stream", "bittorrent", "json", "force-download"].iter().any(|t| mime.contains(t));
    vague && len.is_none_or(|l| l < 16 << 20)
}

/// `offered`: the server presents it as a file to save.
pub fn lead(mime: &str, url: &Url, start: &[u8], offered: bool) -> Option<Lead> {
    let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start).trim_ascii_start();
    let text = String::from_utf8_lossy(&start[..start.len().min(4096)]);
    // Lists of ordinary music files begin in the same way.
    if text.starts_with("#EXTM3U") && (text.contains("#EXT-X-") || mime.ends_with("apple.mpegurl")) || text.starts_with('<') && text.contains("<MPD") {
        return Some(Lead::Stream);
    }
    if mime == "application/x-bittorrent" || ["d8:announce", "d13:announce-list", "d10:created by", "d13:creation date", "d7:comment", "d4:info"].iter().any(|s| text.starts_with(s)) {
        return Some(Lead::Torrent);
    }
    let html = matches!(mime, "text/html" | "application/xhtml+xml") || mime.is_empty() && is_html(start);
    let meant = [".html", ".htm", ".xhtml", ".mhtml"].iter().any(|e| url.path().to_ascii_lowercase().ends_with(e));
    (html && !offered && !meant).then_some(Lead::Page)
}

fn is_html(b: &[u8]) -> bool {
    let b = b.trim_ascii_start();
    [&b"<!doctype html"[..], b"<html"].iter().any(|s| b.get(..s.len()).is_some_and(|x| x.eq_ignore_ascii_case(s)))
}

/// The usual extension for a type. Nothing for types that say nothing.
pub fn extension(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "video/mp4" | "application/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" | "video/matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" | "video/avi" | "video/msvideo" => "avi",
        "video/x-ms-wmv" => "wmv",
        "video/x-flv" => "flv",
        "video/mp2t" => "ts",
        "video/mpeg" => "mpg",
        "video/3gpp" => "3gp",
        "video/ogg" => "ogv",
        "video/x-m4v" => "m4v",
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" | "audio/aacp" | "audio/x-aac" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "wav",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/webm" => "weba",
        "audio/midi" | "audio/x-midi" => "mid",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "audio/x-ms-wma" => "wma",
        "audio/amr" => "amr",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/tiff" => "tif",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "image/vnd.adobe.photoshop" => "psd",
        "application/pdf" | "application/x-pdf" => "pdf",
        "application/epub+zip" => "epub",
        "application/x-mobipocket-ebook" => "mobi",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "application/vnd.oasis.opendocument.presentation" => "odp",
        "application/rtf" | "text/rtf" => "rtf",
        "text/plain" => "txt",
        "text/html" | "application/xhtml+xml" => "html",
        "text/csv" => "csv",
        "text/css" => "css",
        "text/javascript" | "application/javascript" => "js",
        "text/markdown" => "md",
        "text/calendar" => "ics",
        "text/vtt" => "vtt",
        "application/x-subrip" => "srt",
        "application/json" => "json",
        "application/xml" | "text/xml" => "xml",
        "application/zip" | "application/x-zip-compressed" | "application/x-zip" => "zip",
        "application/vnd.rar" | "application/x-rar-compressed" | "application/x-rar" => "rar",
        "application/x-7z-compressed" => "7z",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-tar" => "tar",
        "application/x-bzip2" => "bz2",
        "application/x-xz" => "xz",
        "application/zstd" => "zst",
        "application/x-msdownload" | "application/x-msdos-program" | "application/vnd.microsoft.portable-executable" | "application/x-dosexec" => "exe",
        "application/x-msi" | "application/x-ms-installer" => "msi",
        "application/vnd.android.package-archive" => "apk",
        "application/x-iso9660-image" => "iso",
        "application/x-apple-diskimage" => "dmg",
        "application/vnd.debian.binary-package" | "application/x-debian-package" => "deb",
        "application/x-rpm" => "rpm",
        "application/java-archive" => "jar",
        "application/x-bittorrent" => "torrent",
        "application/vnd.sqlite3" | "application/x-sqlite3" => "sqlite",
        "font/ttf" => "ttf",
        "font/otf" => "otf",
        "font/woff" => "woff",
        "font/woff2" => "woff2",
        _ => return None,
    })
}

/// The type of a file from its first bytes, for servers that do not name one.
pub fn from_content(b: &[u8]) -> Option<&'static str> {
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    let has = |s: &[u8]| b[..b.len().min(4096)].windows(s.len()).any(|w| w == s);
    const BEGINNINGS: &[(&[u8], &str)] = &[
        (b"%PDF-", "pdf"),
        (b"Rar!\x1a\x07", "rar"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"\x1f\x8b", "gz"),
        (b"BZh", "bz2"),
        (b"\xfd7zXZ\0", "xz"),
        (b"\x28\xb5\x2f\xfd", "zst"),
        (b"\x89PNG\r\n\x1a\n", "png"),
        (b"\xff\xd8\xff", "jpg"),
        (b"GIF8", "gif"),
        (b"ID3", "mp3"),
        (b"\xff\xfb", "mp3"),
        (b"\xff\xf3", "mp3"),
        (b"\xff\xf1", "aac"),
        (b"\xff\xf9", "aac"),
        (b"fLaC", "flac"),
        (b"FLV\x01", "flv"),
        (b"\x00\x00\x01\xba", "mpg"),
        (b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "doc"),
        (b"SQLite format 3\0", "sqlite"),
        (b"\x7fELF", "elf"),
    ];
    if let Some((_, e)) = BEGINNINGS.iter().find(|(s, _)| b.starts_with(s)) {
        return Some(e);
    }
    Some(match () {
        _ if at(4, b"ftyp") => match b.get(8..12) {
            Some(b"M4A " | b"M4B ") => "m4a",
            Some(b"qt  ") => "mov",
            Some(b"avif") => "avif",
            Some(b"heic" | b"heix" | b"mif1") => "heic",
            Some(s) if s.starts_with(b"3gp") => "3gp",
            _ => "mp4",
        },
        _ if b.starts_with(b"\x1a\x45\xdf\xa3") => if has(b"webm") { "webm" } else { "mkv" },
        _ if b.starts_with(b"RIFF") && at(8, b"WEBP") => "webp",
        _ if b.starts_with(b"RIFF") && at(8, b"WAVE") => "wav",
        _ if b.starts_with(b"RIFF") && at(8, b"AVI ") => "avi",
        _ if b.starts_with(b"OggS") => if has(b"OpusHead") { "opus" } else if has(b"theora") { "ogv" } else { "ogg" },
        _ if b.starts_with(b"PK\x03\x04") => {
            if has(b"word/") { "docx" } else if has(b"xl/") { "xlsx" } else if has(b"ppt/") { "pptx" } else if has(b"application/epub+zip") { "epub" } else if has(b"AndroidManifest.xml") { "apk" } else { "zip" }
        }
        // "MZ" alone is too short to be sure.
        _ if b.starts_with(b"MZ") && (has(b"DOS mode") || has(b"PE\0\0")) => "exe",
        _ if at(0, b"\x47") && at(188, b"\x47") && at(376, b"\x47") => "ts",
        _ if at(257, b"ustar") => "tar",
        _ if is_html(b) => "html",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_torrents_and_pages_are_told_from_files() {
        let u = |s: &str| Url::parse(&format!("https://a.test/{s}")).unwrap();
        let l = |mime: &str, path: &str, start: &str| lead(mime, &u(path), start.as_bytes(), false);
        assert_eq!(l("text/plain", "x", "\u{feff}\n#EXTM3U\n#EXT-X-VERSION:3"), Some(Lead::Stream));
        assert_eq!(l("audio/x-mpegurl", "radio.m3u", "#EXTM3U\n#EXTINF:1,Song\nsong.mp3"), None);
        assert_eq!(l("application/octet-stream", "x", "<?xml version=\"1.0\"?>\n<MPD type=\"static\">"), Some(Lead::Stream));
        assert_eq!(l("application/octet-stream", "x", "d8:announce30:http"), Some(Lead::Torrent));
        assert_eq!(l("text/html", "watch?v=1", "<!DOCTYPE html>"), Some(Lead::Page));
        assert_eq!(l("", "reel/1", " <HTML><body>"), Some(Lead::Page));
        assert_eq!(l("text/html", "manual.html", "<html>"), None);
        assert_eq!(lead("text/html", &u("x"), b"<html>", true), None);
        assert_eq!(l("video/mp4", "x", "....ftyp"), None);
    }

    #[test]
    fn content_names_the_type() {
        assert_eq!(from_content(b"\0\0\0\x20ftypisom"), Some("mp4"));
        assert_eq!(from_content(b"\0\0\0\x20ftypM4A "), Some("m4a"));
        assert_eq!(from_content(b"PK\x03\x04....word/document.xml"), Some("docx"));
        assert_eq!(from_content(b" <!DOCTYPE HTML><p>"), Some("html"));
        assert_eq!(from_content(b"hello"), None);
        assert_eq!(from_content(b""), None);
    }
}

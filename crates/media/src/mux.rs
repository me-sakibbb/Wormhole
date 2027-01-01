//! Joins finished tracks into one file with ffmpeg, without re-encoding.
use crate::{err, known};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use wormhole_engine::{Cause, Error, Result};

/// Keeps console windows from flashing up.
pub fn quiet(program: &Path) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c.stdin(Stdio::null()).kill_on_drop(true);
    c
}

/// ffmpeg's name for the contents. Telling it matters: when guessing, ffmpeg may treat the
/// data as a playlist and open whatever files or addresses it names.
fn format(file: &Path) -> Result<&'static str> {
    let mut head = Vec::new();
    std::fs::File::open(file)?.take(12).read_to_end(&mut head)?;
    let boxes: [&[u8]; 6] = [b"ftyp", b"styp", b"moov", b"moof", b"sidx", b"emsg"];
    Ok(match &head[..] {
        [0x47, ..] => "mpegts",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "matroska",
        [_, _, _, _, kind @ ..] if boxes.iter().any(|b| kind.starts_with(b)) => "mov",
        [b'I', b'D', b'3', ..] | [0xff, 0xf0..=0xf1 | 0xf8..=0xf9, ..] => "aac",
        [0xff, 0xe0..=0xff, ..] => "mp3",
        _ => return Err(err("The stream uses a format that Wormhole does not know.")),
    })
}

/// Returns the finished file inside `folder`.
pub async fn join(tracks: &[PathBuf], folder: &Path, ffmpeg: Option<&Path>, audio_only: bool, cancel: &CancellationToken) -> Result<PathBuf> {
    let formats = tracks.iter().map(|t| format(t)).collect::<Result<Vec<_>>>()?;
    let Some(ffmpeg) = ffmpeg else {
        // A single track plays as it is; only the container is less common.
        let [track] = tracks else { return Err(known(Cause::Tools, "This video needs ffmpeg to join picture and sound. Install the video tools in Settings.")) };
        let ext = match formats[0] { "mpegts" => "ts", "matroska" => "webm", "mov" if audio_only => "m4a", "mov" => "mp4", other => other };
        let out = folder.join(format!("joined.{ext}"));
        std::fs::rename(track, &out)?;
        return Ok(out);
    };
    let webm = formats.iter().all(|f| *f == "matroska");
    let mut problem = String::new();
    // Matroska accepts nearly everything, so it is the fallback.
    let kinds: &[&str] = match (audio_only, webm) {
        (true, _) => &["m4a", "opus", "mka"],
        (_, true) => &["webm", "mkv"],
        _ => &["mp4", "mkv"],
    };
    for ext in kinds {
        let out = folder.join(format!("joined.{ext}"));
        let mut c = quiet(ffmpeg);
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
        for (t, f) in tracks.iter().zip(&formats) {
            c.args(["-f", f, "-i"]).arg(t);
        }
        if audio_only {
            c.args(["-map", "0:a:0"]);
        } else if tracks.len() == 1 {
            c.args(["-map", "0:v?", "-map", "0:a?"]);
        } else {
            c.args(["-map", "0:v", "-map", "1:a"]);
        }
        c.args(["-c", "copy"]).arg(&out).stdout(Stdio::null()).stderr(Stdio::piped());
        let done = tokio::select! {
            o = c.output() => o.map_err(|e| err(format!("ffmpeg could not start: {e}")))?,
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        };
        if done.status.success() {
            return Ok(out);
        }
        let text = String::from_utf8_lossy(&done.stderr);
        if audio_only && text.contains("matches no streams") {
            let _ = std::fs::remove_file(&out);
            return Err(err("This video has no sound."));
        }
        problem = text.lines().last().unwrap_or("unknown problem").to_string();
        let _ = std::fs::remove_file(&out);
    }
    Err(err(format!("Picture and sound could not be joined: {problem}")))
}

//! Joins finished tracks into one file with ffmpeg, without re-encoding.
use crate::{err, known};
use std::io::{Read, Seek, SeekFrom};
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
    let mut from = std::fs::File::open(file)?;
    let mut read = |at: u64| -> Result<Vec<u8>> {
        let mut head = Vec::new();
        from.seek(SeekFrom::Start(at))?;
        from.by_ref().take(12).read_to_end(&mut head)?;
        Ok(head)
    };
    let (mut head, mut at) = (read(0)?, 0);
    // Title and cover come before the sound, and there can be several such blocks.
    while let [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] = head[..] {
        let size = [a, b, c, d].iter().fold(0, |n, b| n << 7 | u64::from(b & 0x7f));
        at += 10 + size + if flags & 0x10 != 0 { 10 } else { 0 };
        head = read(at)?;
    }
    if head.first() == Some(&0) && at > 0 {
        return Ok("mp3"); // Filled up with zeros, as some programs do with MP3 only.
    }
    let boxes: [&[u8]; 6] = [b"ftyp", b"styp", b"moov", b"moof", b"sidx", b"emsg"];
    Ok(match &head[..] {
        [0x47, ..] => "mpegts",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "matroska",
        [_, _, _, _, kind @ ..] if boxes.iter().any(|b| kind.starts_with(b)) => "mov",
        [b'f', b'L', b'a', b'C', ..] => "flac",
        [b'O', b'g', b'g', b'S', ..] => "ogg",
        [b'R', b'I', b'F', b'F', .., b'W', b'A', b'V', b'E'] => "wav",
        [b'R', b'I', b'F', b'F', .., b'A', b'V', b'I', b' '] => "avi",
        [b'F', b'L', b'V', ..] => "flv",
        [0xff, 0xf0..=0xf1 | 0xf8..=0xf9, ..] => "aac",
        [0xff, 0xe0..=0xff, ..] => "mp3",
        // The sixth byte tells Dolby Digital from Dolby Digital Plus.
        [0x0b, 0x77, _, _, _, v, ..] => if v >> 3 > 10 { "eac3" } else { "ac3" },
        _ => return Err(err("The stream uses a format that Wormhole does not know.")),
    })
}

/// Returns the finished file inside `folder`, called `name` with the right extension.
pub async fn join(tracks: &[PathBuf], folder: &Path, name: &str, ffmpeg: Option<&Path>, audio_only: bool, cancel: &CancellationToken) -> Result<PathBuf> {
    let formats = tracks.iter().map(|t| format(t)).collect::<Result<Vec<_>>>()?;
    let Some(ffmpeg) = ffmpeg else {
        // A single track plays as it is; only the container is less common.
        let [track] = tracks else { return Err(known(Cause::Tools, "This video needs ffmpeg to join picture and sound. Install the video tools in Settings.")) };
        let ext = match formats[0] { "mpegts" => "ts", "matroska" => "webm", "mov" if audio_only => "m4a", "mov" => "mp4", other => other };
        let out = folder.join(format!("{name}.{ext}"));
        std::fs::rename(track, &out)?;
        return Ok(out);
    };
    let webm = formats.iter().all(|f| *f == "matroska");
    let mut problem = String::new();
    // Ordinary sound files stay what they are, with their cover.
    let own = Some(formats[0]).filter(|f| formats.len() == 1 && ["mp3", "flac", "ogg", "wav"].contains(f));
    let own_kinds = own.map(|f| [f, "mka"]);
    // Matroska accepts nearly everything, so it is the fallback.
    let kinds: &[&str] = match (audio_only, webm) {
        _ if own.is_some() => own_kinds.as_ref().expect("just checked"),
        (true, _) => &["m4a", "opus", "mka"],
        (_, true) => &["webm", "mkv"],
        _ => &["mp4", "mkv"],
    };
    for ext in kinds {
        let out = folder.join(format!("{name}.{ext}"));
        let mut c = quiet(ffmpeg);
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
        for (t, f) in tracks.iter().zip(&formats) {
            c.args(["-f", f, "-i"]).arg(t);
        }
        if own == Some(ext) && ["mp3", "flac"].contains(ext) {
            c.args(["-map", "0:a:0", "-map", "0:v?"]);
        } else if audio_only {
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

/// What a file holds, as far as it matters for putting it after another one.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    /// Codec and size of the picture.
    picture: Option<(String, u32, u32)>,
    /// Codec, samples per second and channels of the sound.
    sound: Option<(String, u32, String)>,
    /// What decoders read first. Two files can look alike and still differ here.
    setup: Vec<String>,
}

/// Also gives the length in seconds.
async fn look(ffmpeg: &Path, file: &Path) -> Result<(Look, f64)> {
    let mut c = quiet(ffmpeg);
    c.args(["-nostdin", "-hide_banner", "-f", format(file)?, "-i"]).arg(file);
    c.args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy", "-t", "0", "-f", "framemd5", "-"]);
    let out = c.output().await.map_err(|e| err(format!("ffmpeg could not start: {e}")))?;
    let seconds = seconds(&String::from_utf8_lossy(&out.stderr));
    Ok((describe(&String::from_utf8_lossy(&out.stdout)), seconds.unwrap_or(0.0)))
}

/// Reads "Duration: 00:01:02.50, start: ...".
fn seconds(text: &str) -> Option<f64> {
    let time = text.split_once("Duration: ")?.1.split(',').next()?;
    time.trim().split(':').try_fold(0.0, |all, n| Some(all * 60.0 + n.parse::<f64>().ok()?))
}

/// Reads the lines like `#dimensions 0: 320x240`.
fn describe(text: &str) -> Look {
    let get = |stream: &str, key: &str| text.lines().find_map(|l| l.strip_prefix(&format!("#{key} {stream}: ")).map(|v| v.trim().to_string()));
    let of = |kind: &str| ["0", "1"].into_iter().find(|s| get(s, "media_type").as_deref() == Some(kind));
    let picture = of("video").and_then(|s| {
        let size = get(s, "dimensions")?;
        let (w, h) = size.split_once('x')?;
        Some((get(s, "codec_id")?, w.parse().ok()?, h.parse().ok()?))
    });
    let sound = of("audio").and_then(|s| Some((get(s, "codec_id")?, get(s, "sample_rate")?.parse().ok()?, get(s, "channel_layout_name").unwrap_or("stereo".into()))));
    Look { picture, sound, setup: text.lines().filter(|l| l.starts_with("#extradata")).map(Into::into).collect() }
}

/// Puts finished files one after the other. Those that differ from the most common format, such as
/// adverts, are converted to it. Everything else is copied as it is.
pub async fn follow_on(files: Vec<PathBuf>, folder: &Path, ffmpeg: Option<&Path>, audio_only: bool, cancel: &CancellationToken) -> Result<PathBuf> {
    if files.len() == 1 {
        return Ok(files.into_iter().next().expect("one file"));
    }
    let Some(ffmpeg) = ffmpeg else { return Err(known(Cause::Tools, "This video changes its format on the way, for example for adverts. That needs ffmpeg. Install the video tools in Settings.")) };
    let mut looks = Vec::new();
    for f in &files {
        looks.push(look(ffmpeg, f).await?);
    }
    let alike = |a: &Look, b: &Look| a.picture == b.picture && a.sound == b.sound;
    let weight = |l: &Look| looks.iter().filter(|(o, _)| alike(o, l)).map(|(_, n)| n).sum::<f64>();
    let main = looks.iter().map(|(l, _)| l).max_by(|a, b| a.picture.is_some().cmp(&b.picture.is_some()).then(weight(a).total_cmp(&weight(b)))).expect("several files").clone();
    let codecs: Vec<&str> = [main.picture.as_ref().map(|p| &p.0), main.sound.as_ref().map(|s| &s.0)].into_iter().flatten().map(String::as_str).collect();
    // MPEG-TS repeats the setup on the way, so files that differ there can follow each other.
    let repeats = codecs.iter().all(|c| ["h264", "hevc", "aac", "mp3", "ac3", "eac3"].contains(c));
    let same = looks.iter().all(|(l, _)| *l == main);
    let mut list = String::new();
    for (i, (file, (l, _))) in files.iter().zip(&looks).enumerate() {
        if same {
            list += &format!("file '{}'\n", file.file_name().unwrap_or_default().to_string_lossy());
            continue;
        }
        let name = format!("piece-{i}.{}", if repeats { "ts" } else { "mkv" });
        let mut c = quiet(ffmpeg);
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", format(file)?, "-i"]).arg(file);
        if alike(l, &main) {
            c.args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy"]);
        } else {
            convert(&mut c, l, &main)?;
        }
        run(c.arg(folder.join(&name)), cancel).await?;
        list += &format!("file '{name}'\n");
    }
    let listed = folder.join("pieces.txt");
    std::fs::write(&listed, list)?;
    let webm = codecs.iter().all(|c| ["vp8", "vp9", "av1", "opus", "vorbis"].contains(c));
    let kinds: &[&str] = match (audio_only, webm) {
        (true, _) => &["m4a", "opus", "mka"],
        (_, true) => &["webm", "mkv"],
        _ => &["mp4", "mkv"],
    };
    let mut last = err("The pieces of this stream could not be joined.");
    for ext in kinds {
        let out = folder.join(format!("whole.{ext}"));
        let mut c = quiet(ffmpeg);
        // The list and every file in it were written by us.
        c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i"]).arg(&listed);
        c.args(["-map", "0", "-c", "copy"]).arg(&out);
        match run(&mut c, cancel).await {
            Ok(()) => return Ok(out),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => last = e,
        }
        let _ = std::fs::remove_file(&out);
    }
    Err(last)
}

async fn run(c: &mut Command, cancel: &CancellationToken) -> Result<()> {
    c.stdout(Stdio::null()).stderr(Stdio::piped());
    let done = tokio::select! {
        o = c.output() => o.map_err(|e| err(format!("ffmpeg could not start: {e}")))?,
        _ = cancel.cancelled() => return Err(Error::Cancelled),
    };
    if done.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&done.stderr);
    Err(err(format!("The pieces of this stream could not be joined: {}", text.lines().last().unwrap_or("unknown problem"))))
}

/// Asks for the picture and sound of `to`. Whatever is missing becomes black or silent.
fn convert(c: &mut Command, from: &Look, to: &Look) -> Result<()> {
    let encoder = |codec: &str| {
        let name = match codec {
            "h264" => "libx264",
            "hevc" => "libx265",
            "vp9" => "libvpx-vp9",
            "vp8" => "libvpx",
            "av1" => "libsvtav1",
            "mp3" => "libmp3lame",
            "opus" => "libopus",
            "vorbis" => "libvorbis",
            "aac" | "ac3" | "eac3" | "flac" => codec,
            _ => return Err(err(format!("This stream changes its format on the way, and Wormhole cannot convert to {codec}."))),
        };
        Ok(name.to_string())
    };
    let mut inputs = 1;
    let mut maps = Vec::new();
    let mut filled = false;
    let mut settings: Vec<String> = Vec::new();
    if let Some((codec, w, h)) = &to.picture {
        if from.picture.is_some() {
            maps.push("0:v:0".to_string());
        } else {
            c.args(["-f", "lavfi", "-i", &format!("color=c=black:s={w}x{h}:r=25")]);
            maps.push(format!("{inputs}:v:0"));
            (inputs, filled) = (inputs + 1, true);
        }
        let fit = format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p");
        settings.extend(["-vf".into(), fit, "-c:v".into(), encoder(codec)?, "-crf".into(), "20".into()]);
        if ["h264", "hevc"].contains(&codec.as_str()) {
            settings.extend(["-preset".into(), "veryfast".into()]);
        }
    }
    if let Some((codec, rate, channels)) = &to.sound {
        if from.sound.is_some() {
            maps.push("0:a:0".to_string());
        } else {
            c.args(["-f", "lavfi", "-i", &format!("anullsrc=r={rate}:cl={channels}")]);
            maps.push(format!("{inputs}:a:0"));
            filled = true;
        }
        settings.extend(["-af".into(), format!("aformat=channel_layouts={channels}"), "-ar".into(), rate.to_string(), "-c:a".into(), encoder(codec)?]);
    }
    for m in &maps {
        c.args(["-map", m]);
    }
    c.args(&settings);
    if filled {
        c.arg("-shortest");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_ffmpeg_says_about_a_file() {
        let text = "#extradata 0, 37, 320e\n#extradata 1, 5, ff45\n#tb 0: 1/12800\n#media_type 0: video\n#codec_id 0: h264\n#dimensions 0: 320x240\n#media_type 1: audio\n#codec_id 1: aac\n#sample_rate 1: 44100\n#channel_layout_name 1: mono\n";
        let l = describe(text);
        assert_eq!(l.picture, Some(("h264".into(), 320, 240)));
        assert_eq!(l.sound, Some(("aac".into(), 44100, "mono".into())));
        assert_eq!(l.setup.len(), 2);
        assert_eq!(seconds("  Duration: 01:01:02.50, start: 0.0, bitrate: 1"), Some(3662.5));
        assert_eq!(seconds("  Duration: N/A, start: 0.0"), None);
    }

    #[tokio::test]
    async fn ordinary_sound_files_stay_what_they_are() {
        let Some(ffmpeg) = crate::tools::find(Path::new("none")).ffmpeg else { return };
        let dir = tempfile::TempDir::new().unwrap();
        let sound = "-f lavfi -i sine=duration=2";
        let cover = "-f lavfi -i testsrc2=size=64x64:duration=0.04 -map 0 -map 1 -c:v mjpeg -disposition:v attached_pic";
        for (made, want, codec) in [
            (format!("{sound} {cover} -metadata title=Song a.mp3"), "mp3", "mp3"),
            (format!("{sound} -id3v2_version 0 -write_xing 0 a.mp3"), "mp3", "mp3"),
            (format!("{sound} {cover} a.flac"), "flac", "flac"),
            (format!("{sound} -c:a libopus a.ogg"), "ogg", "opus"),
            (format!("{sound} a.wav"), "wav", "pcm_s16le"),
            (format!("{sound} -write_id3v2 1 -metadata title=Song -f adts a.aac"), "m4a", "aac"),
        ] {
            let done = quiet(&ffmpeg).args(["-v", "error", "-y"]).args(made.split(' ')).current_dir(dir.path()).status().await.unwrap();
            assert!(done.success(), "{made}");
            let from = dir.path().join(made.rsplit(' ').next().unwrap());
            let track = dir.path().join("track");
            std::fs::rename(from, &track).unwrap();
            let out = join(&[track], dir.path(), "out", Some(&ffmpeg), true, &CancellationToken::new()).await.unwrap_or_else(|e| panic!("{made}: {e}"));
            assert_eq!(out.extension().unwrap(), want, "{made}");
            let told = quiet(&ffmpeg).arg("-hide_banner").arg("-i").arg(&out).output().await.unwrap();
            let told = String::from_utf8_lossy(&told.stderr).into_owned();
            assert!(told.contains(&format!("Audio: {codec}")), "{told}");
            assert_eq!(told.contains("attached pic"), made.contains("attached_pic"), "{made}: {told}");
        }
    }
}

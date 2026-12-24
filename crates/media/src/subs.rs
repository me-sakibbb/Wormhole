//! Subtitles: finds the wanted ones, fetches them and turns them into SRT, which nearly every
//! player reads.
use crate::segments::{self, Input};
use crate::{Segment, Source, err, hls, playlist};
use hyper::header::HeaderMap;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::{Options, Result};

/// Goes in front of the language when speech recognition made the subtitles.
pub const AUTO: &str = "auto:";

#[derive(Debug, Clone)]
pub enum Place {
    File(Url),
    /// An HLS playlist of parts.
    Playlist(Url),
    Segments(Vec<Segment>),
}

#[derive(Debug, Clone)]
pub struct Sub {
    /// The language, such as "en" or "pt-BR", with `AUTO` in front if it applies.
    pub id: String,
    pub name: Option<String>,
    pub place: Place,
}

/// The part of the id that goes into the file name. It comes from the site, so be strict.
pub fn language(id: &str) -> String {
    let l: String = id.trim_start_matches(AUTO).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(20).collect();
    if l.is_empty() { "subtitles".into() } else { l }
}

/// Finds each wanted language. "en" also accepts "en-GB", and "en-US" also accepts "en".
pub fn wanted<'a>(all: &'a [Sub], wishes: &[String]) -> Vec<&'a Sub> {
    let base = |id: &str| id.split('-').next().unwrap_or(id).to_ascii_lowercase();
    let mut out: Vec<&Sub> = Vec::new();
    for w in wishes {
        let same = all.iter().find(|s| s.id.eq_ignore_ascii_case(w));
        // "auto:" is part of the base, so automatic ones never replace real ones.
        if let Some(s) = same.or_else(|| all.iter().find(|s| base(&s.id) == base(w)))
            && !out.iter().any(|o| o.id == s.id)
        {
            out.push(s);
        }
    }
    out
}

/// Fetches one language as SRT. `folder` is only for this language.
pub async fn fetch(sub: &Sub, site: &Url, headers: &HeaderMap, folder: &Path, opts: &Options, cancel: &CancellationToken) -> Result<String> {
    let load = async {
        let parts = match &sub.place {
            Place::File(url) => return Ok(playlist(url, site, headers).await?.0),
            Place::Segments(s) => s.clone(),
            Place::Playlist(url) => {
                let (text, base) = playlist(url, site, headers).await?;
                match hls::parse(&text, &base, &Default::default())? {
                    hls::Playlist::Media(t) => match t.source {
                        Source::Segments(s) => s,
                        Source::File(_) => vec![],
                    },
                    _ => return Err(err("The subtitles are not in a known form.")),
                }
            }
        };
        std::fs::create_dir_all(folder)?;
        let file = folder.join("text");
        let input = Input { file: file.clone(), segments: parts, headers: headers.clone(), site: site.clone() };
        // Subtitles are tiny; the video needs the connections more.
        let opts = Options { start_connections: 4, max_connections: 8, ..opts.clone() };
        segments::fetch(vec![input], opts, cancel, |_| {}).await?;
        Ok(String::from_utf8_lossy(&std::fs::read(file)?).into_owned())
    };
    let text = tokio::time::timeout(Duration::from_secs(60), load).await.map_err(|_| err("The subtitles took too long."))??;
    let cues = parse(&text, sub.id.starts_with(AUTO));
    if cues.is_empty() { Err(err("The subtitles are empty or in an unknown form.")) } else { Ok(srt(&cues)) }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Cue {
    /// Milliseconds.
    start: i64,
    end: i64,
    text: String,
}

/// `[hh:]mm:ss.mmm`, with a comma in SRT.
fn time(s: &str) -> Option<i64> {
    let (clock, ms) = s.trim().split_once(['.', ','])?;
    let mut total = 0i64;
    for part in clock.split(':') {
        total = total.checked_mul(60)?.checked_add(part.trim().parse::<u32>().ok()?.into())?;
    }
    total.checked_mul(1000)?.checked_add(ms.get(..3)?.parse::<u32>().ok()?.into())
}

/// Keeps bold, italics and underline, which SRT also has, and drops all other markup.
fn plain(line: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(n) = rest[i..].find('>') else {
            rest = &rest[i..];
            break;
        };
        let tag = &rest[i + 1..i + n];
        let name = tag.trim_start_matches('/').split(['.', ' ']).next().unwrap_or("");
        if ["b", "i", "u"].contains(&name) {
            out.push_str(if tag.starts_with('/') { "</" } else { "<" });
            out.push_str(name);
            out.push('>');
        }
        rest = &rest[i + n + 1..];
    }
    out.push_str(rest);
    for (from, to) in [("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&lrm;", ""), ("&rlm;", ""), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")] {
        out = out.replace(from, to);
    }
    out.trim().to_string()
}

/// Reads WebVTT and SRT, also several WebVTT files one after the other, as HLS delivers them.
fn parse(text: &str, automatic: bool) -> Vec<Cue> {
    // Parts may follow each other without even a line break.
    let text = text.replace("\r\n", "\n").replace(['\r', '\u{feff}'], "\n").replace("WEBVTT", "\n\nWEBVTT");
    let mut lines = text.lines().peekable();
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let (mut origin, mut shift) = (None, 0);
    while let Some(line) = lines.next() {
        if let Some(map) = line.strip_prefix("X-TIMESTAMP-MAP=") {
            // Says how the times of this part relate to the video. Only differences between
            // the parts count, because the video starts at zero once it is joined.
            let field = |k: &str| map.split_once(k).map(|(_, v)| v.split(',').next().unwrap_or(v));
            if let (Some(ticks), Some(local)) = (field("MPEGTS:").and_then(|v| v.trim().parse::<i64>().ok()), field("LOCAL:").and_then(time)) {
                let at = ticks / 90 - local;
                shift = at - *origin.get_or_insert(at);
            }
            continue;
        }
        let Some((from, to)) = line.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (time(from), to.split_whitespace().next().and_then(time)) else { continue };
        let mut body: Vec<String> = Vec::new();
        while let Some(l) = lines.next_if(|l| !l.trim().is_empty() && !l.contains("-->")) {
            body.push(plain(l));
        }
        body.retain(|l| !l.is_empty());
        let cue = Cue { start: start + shift, end: end + shift, text: body.join("\n") };
        // Parts repeat what is still on the screen when they begin.
        if !cue.text.is_empty() && cue.end > cue.start && cue.start >= 0 && seen.insert(cue.clone()) {
            out.push(cue);
        }
    }
    out.sort_by_key(|c| (c.start, c.end));
    if automatic {
        // Each line lasts into the next one, which would pile them up on the screen.
        for i in 1..out.len() {
            let next = out[i].start;
            let before: &mut Cue = &mut out[i - 1];
            if before.start < next {
                before.end = before.end.min(next);
            }
        }
    }
    out
}

fn srt(cues: &[Cue]) -> String {
    let t = |ms: i64| format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    cues.iter().enumerate().map(|(i, c)| format!("{}\n{} --> {}\n{}\n\n", i + 1, t(c.start), t(c.end), c.text)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webvtt_becomes_srt() {
        let vtt = "\u{feff}WEBVTT\n\nNOTE hi\n\nSTYLE\n::cue{}\n\nid\n00:01.000 --> 00:02.500 line:0%\n<v Bob><i>Tom</i> &amp; <c.red>me</c>\n<00:01.200>x < y\n\n\
                   01:00:00.000 --> 01:00:01.000\n<b>end";
        assert_eq!(srt(&parse(vtt, false)), "1\n00:00:01,000 --> 00:00:02,500\n<i>Tom</i> & me\nx < y\n\n2\n01:00:00,000 --> 01:00:01,000\n<b>end\n\n");
        assert!(parse("<html>no</html>", false).is_empty());
        assert!(parse("99999999999999:00.000 --> x\n1:2.é --> 3", false).is_empty());
    }

    #[test]
    fn parts_are_put_in_place_and_repeats_dropped() {
        let part = |ticks: u64, cue: &str| format!("WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:{ticks},LOCAL:00:00:00.000\n\n{cue}\n\n");
        // The same clock in every part.
        let all = part(900000, "00:01.000 --> 00:03.000\na") + &part(900000, "00:01.000 --> 00:03.000\na\n\n00:04.000 --> 00:05.000\nb");
        assert_eq!(parse(&all, false).iter().map(|c| c.start).collect::<Vec<_>>(), [1000, 4000]);
        // A clock that starts again in every part.
        let all = part(900000, "00:01.000 --> 00:02.000\na") + &part(900000 + 540000, "00:01.000 --> 00:02.000\nb");
        assert_eq!(parse(&all, false).iter().map(|c| c.start).collect::<Vec<_>>(), [1000, 7000]);
    }

    #[test]
    fn automatic_lines_do_not_pile_up() {
        let cues = parse("1\n00:00:01,000 --> 00:00:05,000\na\n\n2\n00:00:03,000 --> 00:00:06,000\nb\n", true);
        assert_eq!(cues.iter().map(|c| c.end).collect::<Vec<_>>(), [3000, 6000]);
    }

    #[test]
    fn languages_match_loosely_but_never_automatic_ones_by_accident() {
        let sub = |id: &str| Sub { id: id.into(), name: None, place: Place::Segments(vec![]) };
        let all = [sub("en-GB"), sub("pt-BR"), sub("pt"), sub("auto:de")];
        let pick = |w: &[&str]| wanted(&all, &w.iter().map(|s| s.to_string()).collect::<Vec<_>>()).iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(pick(&["en", "EN-us", "pt"]), ["en-GB", "pt"]);
        assert_eq!(pick(&["de", "fr"]), [""; 0]);
        assert_eq!(pick(&["auto:de"]), ["auto:de"]);
        assert_eq!(language("auto:../../x"), "x");
    }
}

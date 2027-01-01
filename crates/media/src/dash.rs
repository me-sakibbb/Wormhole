//! DASH manifests (ISO/IEC 23009-1), for finished recordings.
use crate::subs::{Place, Sub};
use crate::{Choice, Quality, Segment, Source, Track, choose, err, known};
use roxmltree::{Document, Node};
use url::Url;
use wormhole_engine::{Cause, Result};

/// A hostile manifest could otherwise describe billions of parts.
const MOST: usize = 200_000;

#[derive(PartialEq, Clone, Copy)]
enum Media {
    Video,
    Audio,
    Text,
}

struct Representation {
    media: Media,
    width: u32,
    height: u32,
    bandwidth: u64,
    language: String,
    protected: bool,
    track: Track,
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.tag_name().name() == name)
}

fn children<'a>(n: Node<'a, 'a>, name: &'static str) -> impl Iterator<Item = Node<'a, 'a>> {
    n.children().filter(move |c| c.tag_name().name() == name)
}

/// `P1DT2H3M4.5S` in seconds.
fn seconds(s: &str) -> Option<f64> {
    let (mut total, mut number, mut time) = (0.0, String::new(), false);
    for c in s.strip_prefix('P')?.chars() {
        let unit = match c {
            'T' => { time = true; continue }
            '0'..='9' | '.' => { number.push(c); continue }
            'D' => 86400.0,
            'H' => 3600.0,
            'M' if time => 60.0,
            'S' => 1.0,
            _ => return None,
        };
        total += number.parse::<f64>().ok()? * unit;
        number.clear();
    }
    Some(total)
}

fn base_url(parent: &Url, n: Node) -> Url {
    child(n, "BaseURL").and_then(|b| parent.join(b.text()?.trim()).ok()).unwrap_or_else(|| parent.clone())
}

/// Fills in `$Number%05d$` and friends.
fn expand(template: &str, id: &str, bandwidth: u64, number: u64, time: u64) -> Option<String> {
    let mut out = String::new();
    for (i, part) in template.split('$').enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
            continue;
        }
        let (name, width) = match part.split_once("%0") {
            Some((n, w)) => (n, w.trim_end_matches('d').parse::<usize>().ok().filter(|w| *w <= 32)?),
            None => (part, 1),
        };
        match name {
            "" => out.push('$'),
            "RepresentationID" => out.push_str(id),
            "Bandwidth" => out.push_str(&format!("{bandwidth:0width$}")),
            "Number" => out.push_str(&format!("{number:0width$}")),
            "Time" => out.push_str(&format!("{time:0width$}")),
            _ => return None,
        }
    }
    Some(out)
}

/// Start time and length of each part, in units of the timescale.
fn timeline(node: Node, end: u64) -> Option<Vec<(u64, u64)>> {
    let mut out = Vec::new();
    let mut at = 0u64;
    let entries: Vec<_> = children(node, "S").collect();
    for (i, s) in entries.iter().enumerate() {
        let number = |k| s.attribute(k).and_then(|v: &str| v.parse::<u64>().ok());
        at = number("t").unwrap_or(at);
        let d = number("d").filter(|d| *d > 0)?;
        let repeat = s.attribute("r").and_then(|r| r.parse::<i64>().ok()).unwrap_or(0);
        let count = if repeat >= 0 {
            repeat as u64 + 1
        } else {
            let until = entries.get(i + 1).and_then(|n| n.attribute("t")?.parse().ok()).unwrap_or(end);
            until.saturating_sub(at).div_ceil(d)
        };
        if out.len() as u64 + count > MOST as u64 {
            return None;
        }
        for _ in 0..count {
            out.push((at, d));
            at = at.checked_add(d)?;
        }
    }
    Some(out)
}

fn plain(url: Url, seconds: f64) -> Segment {
    Segment { url, range: None, key: None, seconds }
}

fn range(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once('-')?;
    let (a, b) = (a.parse().ok()?, b.parse::<u64>().ok()?.checked_add(1)?);
    (a < b).then_some((a, b))
}

/// `nodes` runs from the period to the representation, so the last match wins.
fn source(nodes: &[Node], base: &Url, id: &str, bandwidth: u64, length: f64) -> Option<Source> {
    let inherited = |name: &str| -> Vec<Node> { nodes.iter().rev().filter_map(|n| child(*n, name)).collect() };
    let templates = inherited("SegmentTemplate");
    let lists = inherited("SegmentList");
    let from = if templates.is_empty() { &lists } else { &templates };
    let attribute = |k: &str| from.iter().find_map(|n| n.attribute(k));
    let number = |k: &str| attribute(k).and_then(|v| v.parse::<u64>().ok());
    let scale = number("timescale").filter(|t| *t > 0).unwrap_or(1);
    let first = number("startNumber").unwrap_or(1);
    let mut out = Vec::new();
    if !templates.is_empty() {
        let media = attribute("media")?;
        let url = |t: &str, n, time| base.join(&expand(t, id, bandwidth, n, time)?).ok();
        if let Some(init) = attribute("initialization") {
            out.push(plain(url(init, 0, 0)?, 0.0));
        }
        let parts = match templates.iter().find_map(|t| child(*t, "SegmentTimeline")) {
            Some(t) => timeline(t, (length * scale as f64) as u64)?,
            None => {
                let d = number("duration").filter(|d| *d > 0)?;
                // A hair less, so rounding cannot invent a part after the last one.
                let count = (length * scale as f64 / d as f64 - 1e-6).ceil().max(0.0) as usize;
                if count > MOST {
                    return None;
                }
                (0..count as u64).map(|i| (i * d, d)).collect()
            }
        };
        for (i, (time, d)) in parts.into_iter().enumerate() {
            out.push(plain(url(media, first + i as u64, time)?, d as f64 / scale as f64));
        }
        return (!out.is_empty()).then_some(Source::Segments(out));
    }
    if let Some(list) = lists.first() {
        let d = number("duration").unwrap_or(1) as f64 / scale as f64;
        if let Some(init) = lists.iter().find_map(|l| child(*l, "Initialization")) {
            let url = init.attribute("sourceURL").map_or(Some(base.clone()), |u| base.join(u).ok())?;
            out.push(Segment { range: init.attribute("range").and_then(range), ..plain(url, 0.0) });
        }
        for s in children(*list, "SegmentURL") {
            let url = s.attribute("media").map_or(Some(base.clone()), |u| base.join(u).ok())?;
            out.push(Segment { range: s.attribute("mediaRange").and_then(range), ..plain(url, d) });
        }
        return (!out.is_empty()).then_some(Source::Segments(out));
    }
    // One file holds everything, which the normal engine downloads best.
    nodes.last().filter(|r| child(**r, "BaseURL").is_some()).map(|_| Source::File(base.clone()))
}

fn representations(text: &str, url: &Url) -> Result<Vec<Representation>> {
    let doc = Document::parse(text).map_err(|e| err(format!("The stream description is damaged: {e}")))?;
    let mpd = doc.root_element();
    if mpd.attribute("type") == Some("dynamic") {
        return Err(known(Cause::Live, "This is a live broadcast. It can be downloaded once it has ended."));
    }
    let periods: Vec<_> = children(mpd, "Period").collect();
    let [period] = periods[..] else {
        return Err(if periods.is_empty() { err("The stream is empty.") } else { crate::changes_format() });
    };
    let length = period.attribute("duration").or(mpd.attribute("mediaPresentationDuration")).and_then(seconds).unwrap_or(0.0);
    let period_base = base_url(&base_url(url, mpd), period);
    let mut found = Vec::new();
    for set in children(period, "AdaptationSet") {
        let trick = |n: Node| n.attribute("schemeIdUri").is_some_and(|s| s.contains("trickmode"));
        if set.children().any(trick) {
            continue; // Thumbnails for seeking
        }
        let set_base = base_url(&period_base, set);
        for r in children(set, "Representation") {
            let either = |k| r.attribute(k).or(set.attribute(k));
            let codecs = either("codecs").unwrap_or("");
            let kind = either("contentType").or(either("mimeType")).unwrap_or("");
            let media = match kind {
                k if k.starts_with("video") => Media::Video,
                k if k.starts_with("audio") => Media::Audio,
                // Subtitles inside MP4 files are left out.
                k if k.starts_with("text") && either("mimeType").is_none_or(|m| m == "text/vtt") => Media::Text,
                _ => continue,
            };
            let id = r.attribute("id").unwrap_or("0");
            let bandwidth = r.attribute("bandwidth").and_then(|b| b.parse().ok()).unwrap_or(0);
            let Some(source) = source(&[period, set, r], &base_url(&set_base, r), id, bandwidth, length) else { continue };
            // Formats that only some players can decode come last among the audio.
            let bandwidth = if media == Media::Audio && (codecs.starts_with("ec-") || codecs.starts_with("ac-")) { 0 } else { bandwidth };
            found.push(Representation {
                media,
                width: either("width").and_then(|w| w.parse().ok()).unwrap_or(0),
                height: either("height").and_then(|h| h.parse().ok()).unwrap_or(0),
                bandwidth,
                language: set.attribute("lang").unwrap_or("").into(),
                protected: [set, r].iter().any(|n| child(*n, "ContentProtection").is_some()),
                track: Track::new(&format!("{}-{id}", if media == Media::Video { "video" } else { "audio" }), source),
            });
        }
    }
    Ok(found)
}

/// The picture sizes and subtitles that a manifest offers.
pub fn menu(text: &str, url: &Url) -> Result<(Vec<Quality>, Vec<Sub>)> {
    let (mut qualities, mut subs) = (Vec::new(), Vec::<Sub>::new());
    for r in representations(text, url)? {
        if r.media == Media::Video && r.height > 0 {
            qualities.push(Quality::new(r.width, r.height, None));
        } else if r.media == Media::Text && !r.language.is_empty() && !subs.iter().any(|s| s.id == r.language) {
            let place = match r.track.source {
                Source::File(u) => Place::File(u),
                Source::Segments(s) => Place::Segments(s),
            };
            subs.push(Sub { id: r.language, name: None, place });
        }
    }
    Ok((qualities, subs))
}

pub fn parse(text: &str, url: &Url, choice: &Choice) -> Result<Vec<Track>> {
    let (mut video, mut audio) = (Vec::new(), Vec::new());
    for r in representations(text, url)? {
        match r.media {
            Media::Video => video.push(r),
            Media::Audio => audio.push(r),
            Media::Text => {}
        }
    }
    let language = audio.first().map(|a| a.language.clone());
    audio.retain(|a| Some(&a.language) == language.as_ref());
    if choice.audio_only && !audio.is_empty() {
        video.clear();
    }
    let picks = [choose(&video, choice.max_height, |r| (r.height, r.bandwidth)), choose(&audio, 0, |r| (0, r.bandwidth))];
    let picks: Vec<_> = picks.into_iter().flatten().collect();
    if picks.iter().any(|r| r.protected) {
        return Err(crate::protected());
    }
    if picks.is_empty() {
        return Err(err("The stream lists no videos in a supported form."));
    }
    Ok(picks.into_iter().map(|r| r.track.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(period: &str) -> Result<Vec<Track>> {
        let xml = format!(r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT10S">{period}</MPD>"#);
        parse(&xml, &Url::parse("https://a.test/v/m.mpd").unwrap(), &Choice::default())
    }

    fn paths(t: &Track) -> Vec<String> {
        match &t.source {
            Source::Segments(s) => s.iter().map(|s| s.url.path().to_string()).collect(),
            Source::File(u) => vec![format!("file {}", u.path())],
        }
    }

    #[test]
    fn reads_templates_timelines_and_single_files() {
        let t = tracks(
            r#"<Period><AdaptationSet mimeType="video/mp4">
                 <SegmentTemplate timescale="10" duration="40" startNumber="0" media="$RepresentationID$/$Number%03d$.m4s" initialization="$RepresentationID$/i.mp4"/>
                 <Representation id="lo" height="360" bandwidth="1"/><Representation id="hi" height="720" bandwidth="2"/></AdaptationSet>
               <AdaptationSet mimeType="audio/mp4"><Representation id="a" bandwidth="5">
                 <SegmentTemplate media="a$Time$.m4s"><SegmentTimeline><S t="5" d="4" r="1"/><S d="2" r="-1"/></SegmentTimeline></SegmentTemplate>
               </Representation></AdaptationSet></Period>"#,
        )
        .unwrap();
        assert_eq!(paths(&t[0]), ["/v/hi/i.mp4", "/v/hi/000.m4s", "/v/hi/001.m4s", "/v/hi/002.m4s"]);
        assert_eq!(paths(&t[1]), ["/v/a5.m4s", "/v/a9.m4s"]);
        let t = tracks(r#"<Period><AdaptationSet mimeType="video/webm"><Representation><BaseURL>x.webm</BaseURL></Representation></AdaptationSet></Period>"#);
        assert_eq!(paths(&t.unwrap()[0]), ["file /v/x.webm"]);
    }

    #[test]
    fn lists_qualities_and_subtitles_and_can_leave_the_picture_out() {
        let xml = r#"<MPD mediaPresentationDuration="PT10S"><Period>
            <AdaptationSet mimeType="video/mp4"><Representation id="1" width="640" height="360"><BaseURL>v</BaseURL></Representation></AdaptationSet>
            <AdaptationSet mimeType="audio/mp4"><Representation id="2"><BaseURL>a</BaseURL></Representation></AdaptationSet>
            <AdaptationSet mimeType="text/vtt" lang="en"><Representation id="3"><BaseURL>en.vtt</BaseURL></Representation></AdaptationSet>
            <AdaptationSet contentType="text" mimeType="application/mp4" lang="de"><Representation id="4"><BaseURL>de.mp4</BaseURL></Representation></AdaptationSet>
            </Period></MPD>"#;
        let url = Url::parse("https://a.test/v/m.mpd").unwrap();
        let (q, s) = menu(xml, &url).unwrap();
        assert_eq!((q[0].name, s.len(), s[0].id.as_str()), (360, 1, "en"));
        assert_eq!(parse(xml, &url, &Choice::default()).unwrap().len(), 2);
        let sound = parse(xml, &url, &Choice { audio_only: true, ..Default::default() }).unwrap();
        assert_eq!(sound.iter().flat_map(paths).collect::<Vec<_>>(), ["file /v/a"]);
    }

    #[test]
    fn refuses_protected_and_endless_manifests() {
        let set = |inner: &str| format!(r#"<Period><AdaptationSet mimeType="video/mp4">{inner}</AdaptationSet></Period>"#);
        assert!(tracks(&set("<ContentProtection/><Representation><BaseURL>x</BaseURL></Representation>")).is_err());
        assert!(tracks(&set(r#"<Representation><SegmentTemplate media="$Number$"><SegmentTimeline><S d="1" r="99999999999"/></SegmentTimeline></SegmentTemplate></Representation>"#)).is_err());
        assert_eq!(seconds("P1DT1H1M1.5S"), Some(90061.5));
    }
}

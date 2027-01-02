//! DASH manifests (ISO/IEC 23009-1), for finished recordings.
use crate::subs::{Place, Sub};
use crate::{Choice, Quality, Segment, Source, Track, choose, err, known};
use std::cell::Cell;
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
    /// Which period it belongs to.
    period: usize,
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

/// Several addresses at one level are the same files on other servers. Each `turn` takes the next.
fn base_url(parent: &Url, n: Node, turn: usize, chosen: &Cell<bool>) -> Url {
    let all: Vec<_> = children(n, "BaseURL").filter_map(|b| parent.join(b.text()?.trim()).ok()).collect();
    chosen.set(chosen.get() || !all.is_empty());
    if all.is_empty() { parent.clone() } else { all[turn % all.len()].clone() }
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
    Segment::new(url, seconds)
}

fn range(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once('-')?;
    let (a, b) = (a.parse().ok()?, b.parse::<u64>().ok()?.checked_add(1)?);
    (a < b).then_some((a, b))
}

/// `nodes` runs from the period to the representation, so the last match wins. `based` tells
/// whether the manifest gives an address other than its own.
fn source(nodes: &[Node], base: &Url, based: bool, id: &str, bandwidth: u64, length: f64) -> Option<Source> {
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
    based.then(|| Source::File(base.clone()))
}

/// Start and length of each period, in seconds.
fn times(mpd: Node, periods: &[Node]) -> Vec<(f64, f64)> {
    let time = |n: Node, k| n.attribute(k).and_then(seconds);
    let end = time(mpd, "mediaPresentationDuration");
    let mut starts = Vec::new();
    let mut at = 0.0;
    for p in periods {
        at = time(*p, "start").unwrap_or(at);
        starts.push(at);
        at += time(*p, "duration").unwrap_or(0.0);
    }
    let length = |i: usize| time(periods[i], "duration").or(starts.get(i + 1).copied().or(end).map(|e| (e - starts[i]).max(0.0)));
    (0..periods.len()).map(|i| (starts[i], length(i).unwrap_or(0.0))).collect()
}

fn representations(text: &str, url: &Url, turn: usize) -> Result<Vec<Representation>> {
    let doc = Document::parse(text).map_err(|e| err(format!("The stream description is damaged: {e}")))?;
    let mpd = doc.root_element();
    // Some finished recordings are still called dynamic, but say how long they are.
    if mpd.attribute("type") == Some("dynamic") && (mpd.attribute("minimumUpdatePeriod").is_some() || mpd.attribute("mediaPresentationDuration").is_none()) {
        return Err(known(Cause::Live, "Wormhole cannot record live broadcasts of this kind (DASH) yet. It can be downloaded once it has ended."));
    }
    let periods: Vec<_> = children(mpd, "Period").collect();
    if periods.is_empty() {
        return Err(err("The stream is empty."));
    }
    let chosen = Cell::new(false);
    let top = base_url(url, mpd, turn, &chosen);
    let mut found = Vec::new();
    for (i, (_, length)) in times(mpd, &periods).into_iter().enumerate() {
        add_period(&mut found, i, periods[i], &top, chosen.get(), length, turn);
    }
    Ok(found)
}

fn add_period<'a>(found: &mut Vec<Representation>, number: usize, period: Node<'a, 'a>, top: &Url, based: bool, length: f64, turn: usize) {
    let in_period = Cell::new(based);
    let period_base = base_url(top, period, turn, &in_period);
    for set in children(period, "AdaptationSet") {
        let trick = |n: Node| n.attribute("schemeIdUri").is_some_and(|s| s.contains("trickmode"));
        if set.children().any(trick) {
            continue; // Thumbnails for seeking
        }
        let in_set = Cell::new(in_period.get());
        let set_base = base_url(&period_base, set, turn, &in_set);
        for r in children(set, "Representation") {
            let either = |k| r.attribute(k).or(set.attribute(k));
            let codecs = either("codecs").unwrap_or("");
            let kind = either("contentType").or(either("mimeType")).unwrap_or("");
            let media = match kind {
                k if k.starts_with("video") => Media::Video,
                k if k.starts_with("audio") => Media::Audio,
                // Subtitles inside MP4 files are left out.
                _ if codecs.starts_with("stpp") || codecs.starts_with("wvtt") => continue,
                k if k.starts_with("text") && either("mimeType").is_none_or(|m| m == "text/vtt") => Media::Text,
                _ => continue,
            };
            let id = r.attribute("id").unwrap_or("0");
            let bandwidth = r.attribute("bandwidth").and_then(|b| b.parse().ok()).unwrap_or(0);
            let in_one = Cell::new(in_set.get());
            let base = base_url(&set_base, r, turn, &in_one);
            let Some(source) = source(&[period, set, r], &base, in_one.get(), id, bandwidth, length) else { continue };
            // Formats that only some players can decode come last among the audio.
            let bandwidth = if media == Media::Audio && (codecs.starts_with("ec-") || codecs.starts_with("ac-")) { 0 } else { bandwidth };
            let name = format!("{}-{id}{}", if media == Media::Video { "video" } else { "audio" }, if number > 0 { format!(" {number}") } else { String::new() });
            found.push(Representation {
                period: number,
                media,
                width: either("width").and_then(|w| w.parse().ok()).unwrap_or(0),
                height: either("height").and_then(|h| h.parse().ok()).unwrap_or(0),
                bandwidth,
                language: set.attribute("lang").unwrap_or("").into(),
                protected: [set, r].iter().any(|n| child(*n, "ContentProtection").is_some()),
                track: Track { stretch: number, sound: media == Media::Audio, ..Track::new(&name, source) },
            });
        }
    }
}

/// The picture sizes and subtitles that a manifest offers.
pub fn menu(text: &str, url: &Url) -> Result<(Vec<Quality>, Vec<Sub>)> {
    let (mut qualities, mut subs) = (Vec::new(), Vec::<Sub>::new());
    // Subtitles of later periods would begin again at zero.
    for r in representations(text, url, 0)?.into_iter().filter(|r| r.period == 0 || r.media == Media::Video) {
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

/// The chosen tracks of every period. Each `turn` uses other servers, if there are any.
pub fn parse(text: &str, url: &Url, choice: &Choice, turn: usize) -> Result<Vec<Track>> {
    let all = representations(text, url, turn)?;
    let mut out = Vec::new();
    for period in 0..all.last().map_or(0, |r| r.period + 1) {
        let of = |media| all.iter().filter(move |r| r.period == period && r.media == media).collect::<Vec<_>>();
        let (mut video, mut audio) = (of(Media::Video), of(Media::Audio));
        let language = audio.first().map(|a| a.language.clone());
        audio.retain(|a| Some(&a.language) == language.as_ref());
        if choice.audio_only && !audio.is_empty() {
            video.clear();
        }
        let picks = [choose(&video, choice.max_height, |r| (r.height, r.bandwidth)), choose(&audio, 0, |r| (0, r.bandwidth))];
        for r in picks.into_iter().flatten() {
            if r.protected {
                return Err(crate::protected());
            }
            out.push(r.track.clone());
        }
    }
    if out.is_empty() {
        return Err(err("The stream lists no videos in a supported form."));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(period: &str) -> Result<Vec<Track>> {
        let xml = format!(r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT10S">{period}</MPD>"#);
        parse(&xml, &Url::parse("https://a.test/v/m.mpd").unwrap(), &Choice::default(), 0)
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
        assert_eq!(parse(xml, &url, &Choice::default(), 0).unwrap().len(), 2);
        let sound = parse(xml, &url, &Choice { audio_only: true, ..Default::default() }, 0).unwrap();
        assert_eq!(sound.iter().flat_map(paths).collect::<Vec<_>>(), ["file /v/a"]);
    }

    #[test]
    fn periods_and_servers_are_kept_apart() {
        let xml = r#"<MPD type="dynamic" mediaPresentationDuration="PT10S"><BaseURL>https://x.test/</BaseURL><BaseURL>https://y.test/</BaseURL>
            <Period><BaseURL>main/</BaseURL><AdaptationSet mimeType="video/mp4"><SegmentTemplate duration="2" media="$Number$"/><Representation id="v"/></AdaptationSet></Period>
            <Period start="PT4S"><AdaptationSet mimeType="video/mp4"><BaseURL>ad.mp4</BaseURL><Representation id="v"><SegmentBase indexRange="0-9"/></Representation></AdaptationSet></Period></MPD>"#;
        let url = Url::parse("https://a.test/v/m.mpd").unwrap();
        let t = parse(xml, &url, &Choice::default(), 0).unwrap();
        assert_eq!(t.iter().map(paths).collect::<Vec<_>>(), [vec!["/main/1", "/main/2"], vec!["file /ad.mp4"]]);
        assert_eq!((t[0].stretch, t[1].stretch), (0, 1));
        assert_ne!(t[0].id, t[1].id);
        let Source::File(u) = &parse(xml, &url, &Choice::default(), 1).unwrap()[1].source else { panic!() };
        assert_eq!(u.as_str(), "https://y.test/ad.mp4");
    }

    #[test]
    fn refuses_protected_and_endless_manifests() {
        let set = |inner: &str| format!(r#"<Period><AdaptationSet mimeType="video/mp4">{inner}</AdaptationSet></Period>"#);
        assert!(tracks(&set("<ContentProtection/><Representation><BaseURL>x</BaseURL></Representation>")).is_err());
        assert!(tracks(&set(r#"<Representation><SegmentTemplate media="$Number$"><SegmentTimeline><S d="1" r="99999999999"/></SegmentTimeline></SegmentTemplate></Representation>"#)).is_err());
        assert_eq!(seconds("P1DT1H1M1.5S"), Some(90061.5));
    }
}

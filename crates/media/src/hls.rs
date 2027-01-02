//! HLS playlists (RFC 8216 and its successor, rfc8216bis).
use crate::subs::{Place, Sub};
use crate::{Choice, Key, Quality, Segment, err};
use std::collections::HashMap;
use url::Url;
use wormhole_engine::Result;

/// Neighbouring byte ranges of one file are fetched together up to this size.
const JOIN: u64 = 8 << 20;

/// Values that a playlist defines, by name.
pub type Names = HashMap<String, String>;

pub enum Playlist {
    /// The chosen video, and separate audio if there is any. At least one is set. Each comes with
    /// its stand-ins on other servers.
    Master { video: Vec<Url>, audio: Vec<Url>, names: Names },
    Media(Media),
}

#[derive(Debug, Clone)]
pub struct Part {
    pub segment: Segment,
    /// Counts the parts of a broadcast.
    pub sequence: u64,
    /// Goes up where the format may change, for example around adverts.
    pub stretch: u64,
    /// What a player has to read before this part.
    pub map: Option<Segment>,
}

#[derive(Debug, Clone)]
pub struct Media {
    pub parts: Vec<Part>,
    /// Nothing more will be added.
    pub ended: bool,
    /// The usual length of a part, in seconds.
    pub target: f64,
}

/// Neighbours in one file are worth a single request. The first `fixed` stay as they are.
fn append(all: &mut Vec<Segment>, fixed: usize, next: Segment) {
    if all.len() > fixed
        && let (Some(s), Some((from, to))) = (all.last_mut(), next.range)
        && let Some((start, end)) = s.range
        && s.key.is_none()
        && next.key.is_none()
        && !s.gap
        && !next.gap
        && (s.url == next.url && end == from && to - start <= JOIN)
    {
        s.range = Some((start, to));
        s.seconds += next.seconds;
        return;
    }
    all.push(next);
}

impl Media {
    /// The parts of each stretch that has one format, starting with what players need first.
    pub fn stretches(self) -> Vec<Vec<Segment>> {
        let mut out: Vec<Vec<Segment>> = Vec::new();
        let mut last = None;
        for p in self.parts {
            let now = (p.stretch, p.map.as_ref().map(|m| (m.url.clone(), m.range)));
            if last.as_ref() != Some(&now) {
                out.push(p.map.iter().cloned().collect());
                last = Some(now);
            }
            append(out.last_mut().expect("just added"), p.map.is_some().into(), p.segment);
        }
        out
    }
}

/// Splits `A=1,B="x,y"`.
fn attributes(s: &str) -> HashMap<&str, &str> {
    let mut map = HashMap::new();
    let mut rest = s;
    while let Some((key, after)) = rest.split_once('=') {
        let (value, next) = match after.strip_prefix('"') {
            Some(q) => {
                let (v, n) = q.split_once('"').unwrap_or((q, ""));
                (v, n.trim_start_matches(','))
            }
            None => after.split_once(',').unwrap_or((after, "")),
        };
        map.insert(key.trim(), value.trim());
        rest = next;
    }
    map
}

fn join(base: &Url, to: &str) -> Result<Url> {
    base.join(to).map_err(|e| err(format!("The stream contains a bad address: {e}")))
}

/// Fills in the values that `EXT-X-DEFINE` names. `given` comes from the main playlist.
fn define(text: &str, base: &Url, given: &Names) -> Result<(String, Names)> {
    let mut names = Names::new();
    if !text.contains("#EXT-X-DEFINE:") {
        return Ok((text.into(), names));
    }
    let fill = |line: &str, names: &Names| -> Result<String> {
        let (mut out, mut rest) = (String::new(), line);
        while let Some((before, after)) = rest.split_once("{$") {
            out.push_str(before);
            let Some((name, after)) = after.split_once('}') else {
                out.push_str("{$");
                rest = after;
                break;
            };
            out.push_str(names.get(name).ok_or_else(|| err(format!("The stream uses an unknown value ({name}).")))?);
            rest = after;
        }
        Ok(out + rest)
    };
    let mut out = String::new();
    for line in text.lines() {
        let line = fill(line, &names)?;
        if let Some(a) = line.trim().strip_prefix("#EXT-X-DEFINE:").map(attributes) {
            let missing = |n: &str| err(format!("The stream needs a value that is missing ({n})."));
            let (name, value) = if let Some(n) = a.get("IMPORT") {
                (*n, given.get(*n).cloned().ok_or_else(|| missing(n))?)
            } else if let Some(n) = a.get("QUERYPARAM") {
                (*n, base.query_pairs().find(|(k, _)| k == n).map(|(_, v)| v.into_owned()).ok_or_else(|| missing(n))?)
            } else {
                (a.get("NAME").copied().unwrap_or(""), a.get("VALUE").copied().unwrap_or("").to_string())
            };
            names.insert(name.into(), value);
        }
        out.push_str(&line);
        out.push('\n');
    }
    Ok((out, names))
}

pub fn parse(text: &str, base: &Url, choice: &Choice, given: &Names) -> Result<Playlist> {
    let (text, names) = define(text, base, given)?;
    if text.lines().any(|l| l.starts_with("#EXT-X-STREAM-INF:")) { master(&text, base, choice, names) } else { media(&text, base).map(Playlist::Media) }
}

struct Variant<'a> {
    width: u32,
    height: u32,
    bandwidth: u64,
    uri: &'a str,
    audio: Option<&'a str>,
    codecs: &'a str,
}

impl Variant<'_> {
    /// Dolby sound comes last among equals, because many programs on Windows cannot play it.
    fn rank(&self) -> (u32, u64) {
        let dolby = self.codecs.contains("ec-3") || self.codecs.contains("ac-3");
        (self.height, if dolby { self.bandwidth / 1000 } else { self.bandwidth })
    }
}

fn variants(text: &str) -> Vec<Variant<'_>> {
    let mut variants = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:").map(attributes) else { continue };
        let Some(uri) = lines.find(|l| !l.is_empty() && !l.starts_with('#')) else { break };
        let (width, height) = a.get("RESOLUTION").and_then(|r| r.split_once('x')).map_or((0, 0), |(w, h)| (w.parse().unwrap_or(0), h.parse().unwrap_or(0)));
        let bandwidth = a.get("BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0u64);
        variants.push(Variant { width, height, bandwidth, uri, audio: a.get("AUDIO").copied(), codecs: a.get("CODECS").copied().unwrap_or("") });
    }
    variants
}

/// The picture sizes that a playlist offers.
pub fn qualities(text: &str) -> Vec<Quality> {
    variants(text).iter().filter(|v| v.height > 0).map(|v| Quality::new(v.width, v.height, None)).collect()
}

pub fn subtitles(text: &str, base: &Url) -> Vec<Sub> {
    let mut out: Vec<Sub> = Vec::new();
    for a in text.lines().filter_map(|l| l.trim().strip_prefix("#EXT-X-MEDIA:").map(attributes)) {
        // Forced ones only translate signs and the like.
        if a.get("TYPE") != Some(&"SUBTITLES") || a.get("FORCED") == Some(&"YES") {
            continue;
        }
        let name = a.get("NAME").copied();
        let (Some(id), Some(Ok(url))) = (a.get("LANGUAGE").copied().or(name), a.get("URI").map(|u| base.join(u))) else { continue };
        if !out.iter().any(|s| s.id == id) {
            out.push(Sub { id: id.into(), name: name.map(Into::into), place: Place::Playlist(url) });
        }
    }
    out
}

fn master(text: &str, base: &Url, choice: &Choice, names: Names) -> Result<Playlist> {
    let variants = variants(text);
    let pick = |most| crate::choose(&variants, most, Variant::rank).ok_or_else(|| err("The stream lists no videos."));
    let sound = |v: &Variant| v.audio.and_then(|group| {
        let mut options: Vec<_> = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("#EXT-X-MEDIA:").map(attributes))
            .filter(|a| a.get("TYPE") == Some(&"AUDIO") && a.get("GROUP-ID") == Some(&group))
            .collect();
        options.sort_by_key(|a| a.get("DEFAULT") != Some(&"YES"));
        // Without an address of its own, the sound is part of the video.
        options.first()?.get("URI").copied()
    });
    // The same version may be listed again with another server, for when the first one fails.
    let same = |v: &Variant| variants.iter().filter(|o| (o.width, o.height, o.bandwidth, o.codecs) == (v.width, v.height, v.bandwidth, v.codecs)).collect::<Vec<_>>();
    let places = |uris: Vec<&str>| {
        let mut out = Vec::new();
        for u in uris {
            let u = join(base, u)?;
            if !out.contains(&u) {
                out.push(u);
            }
        }
        Ok::<_, wormhole_engine::Error>(out)
    };
    let best = pick(choice.max_height)?;
    // The chosen one comes first, whatever the order in the list.
    let mut all = same(best);
    all.sort_by_key(|v| v.uri != best.uri);
    let audio = places(all.iter().filter_map(|v| sound(v)).collect())?;
    let video = match (audio.is_empty(), choice.audio_only) {
        (false, true) => vec![],
        // The sound is inside the picture's file, so take a small one and drop the picture.
        (true, true) => places(vec![pick(480)?.uri])?,
        (_, false) => places(all.iter().map(|v| v.uri).collect())?,
    };
    Ok(Playlist::Master { video, audio, names })
}

/// `length[@offset]`; without an offset it follows the previous range.
fn byte_range(s: &str, after: u64) -> Option<(u64, u64)> {
    let (len, at) = match s.split_once('@') {
        Some((l, o)) => (l.trim().parse::<u64>().ok()?, o.trim().parse().ok()?),
        None => (s.trim().parse().ok()?, after),
    };
    Some((at, at.checked_add(len).filter(|_| len > 0)?))
}

fn hex_iv(s: &str) -> Option<[u8; 16]> {
    let digits = s.strip_prefix("0x").or(s.strip_prefix("0X"))?;
    Some(u128::from_str_radix(digits, 16).ok()?.to_be_bytes())
}

/// A key and, if the playlist gives one, the value to start with.
type Plain = (Url, Option<[u8; 16]>);

fn media(text: &str, base: &Url) -> Result<Media> {
    let bad = |what: &str| err(format!("The stream has an invalid {what}."));
    let mut out = Media { parts: vec![], ended: false, target: 0.0 };
    // Several keys in a row are offers for different players. One that we can use is enough.
    let (mut key, mut locked, mut choosing) = (None::<Plain>, false, false);
    let mut map: Option<Segment> = None;
    let (mut sequence, mut stretch, mut seconds, mut range, mut gap) = (0u64, 0u64, 0.0, None, false);
    let mut last_end: (Option<Url>, u64) = (None, 0);
    // Without a value of its own, each part is decrypted with its number.
    let keyed = |key: &Option<Plain>, sequence: u64| key.clone().map(|(url, iv)| Key { url, iv: iv.unwrap_or(u128::from(sequence).to_be_bytes()) });
    for line in text.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            sequence = n.trim().parse().map_err(|_| bad("sequence number"))?;
        } else if let Some(n) = line.strip_prefix("#EXT-X-DISCONTINUITY-SEQUENCE:") {
            stretch = n.trim().parse().unwrap_or(0);
        } else if line == "#EXT-X-DISCONTINUITY" {
            stretch += 1;
        } else if line == "#EXT-X-ENDLIST" || line.starts_with("#EXT-X-PLAYLIST-TYPE:VOD") {
            out.ended = true;
        } else if let Some(t) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            out.target = t.trim().parse().unwrap_or(0.0);
        } else if line == "#EXT-X-GAP" {
            gap = true;
        } else if let Some(d) = line.strip_prefix("#EXTINF:") {
            seconds = d.split(',').next().and_then(|d| d.trim().parse().ok()).filter(|d: &f64| d.is_finite() && *d >= 0.0).unwrap_or(0.0);
        } else if let Some(r) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = Some(r);
        } else if let Some(k) = line.strip_prefix("#EXT-X-KEY:") {
            if !choosing {
                (key, locked, choosing) = (None, false, true);
            }
            let a = attributes(k);
            match a.get("METHOD").copied() {
                Some("NONE") => (key, locked) = (None, false),
                Some("AES-128") if a.get("KEYFORMAT").is_none_or(|f| *f == "identity") => {
                    let iv = a.get("IV").map(|v| hex_iv(v).ok_or_else(|| bad("decryption value"))).transpose()?;
                    key = Some((join(base, a.get("URI").ok_or_else(|| bad("key"))?)?, iv));
                }
                _ => locked = true,
            }
        } else if let Some(m) = line.strip_prefix("#EXT-X-MAP:") {
            let a = attributes(m);
            let url = join(base, a.get("URI").ok_or_else(|| bad("address"))?)?;
            let range = a.get("BYTERANGE").map(|r| byte_range(r, 0).ok_or_else(|| bad("range"))).transpose()?;
            if locked && key.is_none() {
                return Err(crate::protected());
            }
            map = Some(Segment { range, key: keyed(&key, sequence), ..Segment::new(url, 0.0) });
        } else if !line.is_empty() && !line.starts_with('#') {
            if locked && key.is_none() {
                return Err(crate::protected());
            }
            choosing = false;
            let url = join(base, line)?;
            let after = if last_end.0.as_ref() == Some(&url) { last_end.1 } else { 0 };
            let range = range.take().map(|r| byte_range(r, after).ok_or_else(|| bad("range"))).transpose()?;
            if let Some((_, end)) = range {
                last_end = (Some(url.clone()), end);
            }
            let segment = Segment { range, key: keyed(&key, sequence), gap: std::mem::take(&mut gap), ..Segment::new(url, std::mem::take(&mut seconds)) };
            out.parts.push(Part { segment, sequence, stretch, map: map.clone() });
            sequence += 1;
        }
    }
    if out.parts.is_empty() && locked && key.is_none() {
        return Err(crate::protected());
    }
    if out.parts.is_empty() && out.ended {
        return Err(err("The stream is empty."));
    }
    if out.target <= 0.0 {
        out.target = out.parts.iter().map(|p| p.segment.seconds).fold(0.0, f64::max).clamp(1.0, 30.0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://a.test/v/index.m3u8?t=1").unwrap()
    }

    fn media_of(text: &str) -> Result<Media> {
        match parse(text, &base(), &Choice::default(), &Names::new())? {
            Playlist::Media(m) => Ok(m),
            _ => panic!("expected segments"),
        }
    }

    fn segments(text: &str) -> Result<Vec<Segment>> {
        media_of(text).map(|m| m.stretches().concat())
    }

    #[test]
    fn picks_a_variant_and_its_audio() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Other, one\",URI=\"b.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",DEFAULT=YES,URI=\"a.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=100,RESOLUTION=640x360,CODECS=\"x,y\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900,RESOLUTION=1920x1080,AUDIO=\"a\"\n/hi.m3u8\n";
        let pick = |max_height, audio_only| match parse(text, &base(), &Choice { max_height, audio_only, ..Default::default() }, &Names::new()).unwrap() {
            Playlist::Master { video, audio, .. } => [video, audio].map(|u| u.first().map_or(String::new(), |u| u.path().to_string())),
            _ => panic!(),
        };
        assert_eq!(pick(0, false), ["/hi.m3u8", "/v/a.m3u8"]);
        assert_eq!(pick(720, false), ["/v/low.m3u8", ""]);
        assert_eq!(pick(100, false), ["/v/low.m3u8", ""], "nothing that small, so the smallest");
        assert_eq!(pick(0, true), ["", "/v/a.m3u8"]);
        assert_eq!(pick(720, true), ["/v/low.m3u8", ""], "the sound is only in there");
        assert_eq!(qualities(text).iter().map(|q| q.name).collect::<Vec<_>>(), [360, 1080]);
    }

    #[test]
    fn lists_subtitles() {
        let text = "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"English\",LANGUAGE=\"en\",URI=\"en.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"Signs\",LANGUAGE=\"fr\",FORCED=YES,URI=\"fr.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"t\",NAME=\"English\",LANGUAGE=\"en\",URI=\"en2.m3u8\"\n";
        let s = subtitles(text, &base());
        assert_eq!(s.iter().map(|s| (s.id.as_str(), s.name.as_deref())).collect::<Vec<_>>(), [("en", Some("English"))]);
    }

    #[test]
    fn reads_keys_and_counts_from_the_first_sequence_number() {
        let s = segments(
            "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\na.ts\n#EXTINF:4,\nb.ts\n\
             #EXT-X-KEY:METHOD=NONE\n#EXTINF:2.5,\nc.ts\n#EXT-X-ENDLIST",
        )
        .unwrap();
        assert_eq!(s[1].key.as_ref().unwrap().iv[15], 8);
        assert!(s[2].key.is_none() && s[2].seconds == 2.5);
    }

    #[test]
    fn joins_neighbouring_ranges() {
        let s = segments(
            "#EXTM3U\n#EXT-X-MAP:URI=\"f\",BYTERANGE=\"100@0\"\n#EXT-X-BYTERANGE:50@200\nf\n#EXT-X-BYTERANGE:50\nf\n\
             #EXT-X-BYTERANGE:9000000\nf\n#EXT-X-ENDLIST",
        )
        .unwrap();
        let ranges: Vec<_> = s.iter().map(|s| s.range.unwrap()).collect();
        assert_eq!(ranges, [(0, 100), (200, 300), (300, 9000300)]);
    }

    #[test]
    fn refuses_protected_streams_unless_a_plain_key_is_offered_too() {
        for method in ["SAMPLE-AES", "AES-128,KEYFORMAT=\"com.apple.streamingkeydelivery\""] {
            assert!(segments(&format!("#EXT-X-KEY:METHOD={method},URI=\"k\"\na.ts\n#EXT-X-ENDLIST")).is_err());
        }
        let both = "#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"s\",KEYFORMAT=\"x\"\na.ts\n#EXT-X-ENDLIST";
        assert!(segments(both).unwrap()[0].key.is_some());
        let later = "#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\na.ts\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"s\"\nb.ts\n#EXT-X-ENDLIST";
        assert!(segments(later).is_err(), "the old key does not count for what comes later");
    }

    #[test]
    fn adverts_start_stretches_of_their_own() {
        let m = media_of(
            "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MAP:URI=\"i\"\n#EXTINF:4,\n1\n#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"ad\"\n#EXTINF:4,\n2\n#EXT-X-GAP\n#EXTINF:3,\n3\n\
             #EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"i\"\n#EXTINF:4,\n4\n#EXT-X-MAP:URI=\"i\"\n#EXTINF:4,\n5\n",
        )
        .unwrap();
        assert!(!m.ended);
        let s = m.stretches();
        let names: Vec<Vec<_>> = s.iter().map(|s| s.iter().map(|s| s.url.path().trim_start_matches("/v/")).collect()).collect();
        assert_eq!(names, [vec!["i", "1"], vec!["ad", "2", "3"], vec!["i", "4", "5"]]);
        assert!(s[1][2].gap && !s[2][1].gap);
    }

    #[test]
    fn defined_values_are_filled_in() {
        let given = Names::from([("host".to_string(), "b.test".to_string())]);
        let text = "#EXTM3U\n#EXT-X-DEFINE:IMPORT=\"host\"\n#EXT-X-DEFINE:QUERYPARAM=\"t\"\n#EXT-X-DEFINE:NAME=\"p\",VALUE=\"{$t}x\"\n#EXTINF:1,\nhttps://{$host}/{$p}.ts\n#EXT-X-ENDLIST";
        let of = |given: &Names| parse(text, &base(), &Choice::default(), given).map(|p| match p {
            Playlist::Media(m) => m.parts[0].segment.url.to_string(),
            _ => panic!(),
        });
        assert_eq!(of(&given).unwrap(), "https://b.test/1x.ts");
        assert!(of(&Names::new()).is_err());
    }

    #[test]
    fn the_same_version_on_another_server_is_a_stand_in() {
        let text = "#EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=640x360\nhttps://x.test/a\n#EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=640x360\nhttps://y.test/a\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5,RESOLUTION=320x180\nlow\n#EXT-X-STREAM-INF:BANDWIDTH=99,RESOLUTION=640x360,CODECS=\"avc1,ec-3\"\ndolby\n";
        let Playlist::Master { video, .. } = parse(text, &base(), &Choice::default(), &Names::new()).unwrap() else { panic!() };
        let mut hosts: Vec<_> = video.iter().map(|u| u.host_str().unwrap()).collect();
        hosts.sort();
        assert_eq!(hosts, ["x.test", "y.test"]);
    }
}

//! HLS playlists (RFC 8216).
use crate::{Key, Segment, Source, Track, err};
use std::collections::HashMap;
use url::Url;
use wormhole_engine::Result;

/// Neighbouring byte ranges of one file are fetched together up to this size.
const JOIN: u64 = 8 << 20;

pub enum Playlist {
    /// The chosen video, and separate audio if there is any.
    Master { video: Url, audio: Option<Url> },
    Media(Track),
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

pub fn parse(text: &str, base: &Url, max_height: u32) -> Result<Playlist> {
    if text.lines().any(|l| l.starts_with("#EXT-X-STREAM-INF:")) { master(text, base, max_height) } else { media(text, base) }
}

fn master(text: &str, base: &Url, max_height: u32) -> Result<Playlist> {
    let mut variants = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:").map(attributes) else { continue };
        let Some(uri) = lines.find(|l| !l.is_empty() && !l.starts_with('#')) else { break };
        let height = a.get("RESOLUTION").and_then(|r| r.split_once('x')?.1.parse().ok()).unwrap_or(0u32);
        let bandwidth = a.get("BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0u64);
        variants.push((height, bandwidth, uri, a.get("AUDIO").copied()));
    }
    let best = crate::choose(&variants, max_height, |v| (v.0, v.1)).ok_or_else(|| err("The stream lists no videos."))?;
    let audio = best.3.and_then(|group| {
        let mut options: Vec<_> = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("#EXT-X-MEDIA:").map(attributes))
            .filter(|a| a.get("TYPE") == Some(&"AUDIO") && a.get("GROUP-ID") == Some(&group))
            .collect();
        options.sort_by_key(|a| a.get("DEFAULT") != Some(&"YES"));
        // Without an address of its own, the sound is part of the video.
        options.first()?.get("URI").copied()
    });
    Ok(Playlist::Master { video: join(base, best.2)?, audio: audio.map(|a| join(base, a)).transpose()? })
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

fn media(text: &str, base: &Url) -> Result<Playlist> {
    if !text.lines().any(|l| l.trim() == "#EXT-X-ENDLIST") && !text.contains("#EXT-X-PLAYLIST-TYPE:VOD") {
        return Err(err("This is a live broadcast. It can be downloaded once it has ended."));
    }
    let bad = |what: &str| err(format!("The stream has an invalid {what}."));
    let mut segments: Vec<Segment> = Vec::new();
    let mut key: Option<(Url, Option<[u8; 16]>)> = None;
    let mut map: Option<String> = None;
    let (mut sequence, mut seconds, mut range) = (0u128, 0.0, None);
    let mut last_end: (Option<Url>, u64) = (None, 0);
    for line in text.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            sequence = n.trim().parse().map_err(|_| bad("sequence number"))?;
        } else if let Some(d) = line.strip_prefix("#EXTINF:") {
            seconds = d.split(',').next().and_then(|d| d.trim().parse().ok()).unwrap_or(0.0);
        } else if let Some(r) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = Some(r);
        } else if let Some(k) = line.strip_prefix("#EXT-X-KEY:") {
            let a = attributes(k);
            key = match a.get("METHOD").copied() {
                Some("NONE") => None,
                Some("AES-128") if a.get("KEYFORMAT").is_none_or(|f| *f == "identity") => {
                    let iv = a.get("IV").map(|v| hex_iv(v).ok_or_else(|| bad("decryption value"))).transpose()?;
                    Some((join(base, a.get("URI").ok_or_else(|| bad("key"))?)?, iv))
                }
                _ => return Err(crate::protected()),
            };
        } else if let Some(m) = line.strip_prefix("#EXT-X-MAP:") {
            if map.as_deref() == Some(m) {
                continue; // Often repeated after an interruption.
            }
            if map.is_some() {
                return Err(crate::changes_format());
            }
            map = Some(m.into());
            let a = attributes(m);
            let url = join(base, a.get("URI").ok_or_else(|| bad("address"))?)?;
            let range = a.get("BYTERANGE").map(|r| byte_range(r, 0).ok_or_else(|| bad("range"))).transpose()?;
            let key = key.clone().map(|(url, iv)| Key { url, iv: iv.unwrap_or(sequence.to_be_bytes()) });
            segments.push(Segment { url, range, key, seconds: 0.0 });
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = join(base, line)?;
            let after = if last_end.0.as_ref() == Some(&url) { last_end.1 } else { 0 };
            let range = range.take().map(|r| byte_range(r, after).ok_or_else(|| bad("range"))).transpose()?;
            if let Some((_, end)) = range {
                last_end = (Some(url.clone()), end);
            }
            let key = key.clone().map(|(url, iv)| Key { url, iv: iv.unwrap_or(sequence.to_be_bytes()) });
            sequence += 1;
            if let (Some(s), Some((from, to))) = (segments.last_mut(), range)
                && let Some((start, end)) = s.range
                && s.key.is_none()
                && key.is_none()
                && (s.url == url && end == from && to - start <= JOIN)
            {
                s.range = Some((start, to));
                s.seconds += seconds;
                continue;
            }
            segments.push(Segment { url, range, key, seconds });
        }
    }
    if segments.is_empty() {
        return Err(err("The stream is empty."));
    }
    Ok(Playlist::Media(Track::new("video", Source::Segments(segments))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://a.test/v/index.m3u8?t=1").unwrap()
    }

    fn segments(text: &str) -> Result<Vec<Segment>> {
        match parse(text, &base(), 0)? {
            Playlist::Media(Track { source: Source::Segments(s), .. }) => Ok(s),
            _ => panic!("expected segments"),
        }
    }

    #[test]
    fn picks_a_variant_and_its_audio() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Other, one\",URI=\"b.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",DEFAULT=YES,URI=\"a.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=100,RESOLUTION=640x360,CODECS=\"x,y\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900,RESOLUTION=1920x1080,AUDIO=\"a\"\n/hi.m3u8\n";
        let pick = |h| match parse(text, &base(), h).unwrap() {
            Playlist::Master { video, audio } => (video.path().to_string(), audio.map(|a| a.path().to_string())),
            _ => panic!(),
        };
        assert_eq!(pick(0), ("/hi.m3u8".into(), Some("/v/a.m3u8".into())));
        assert_eq!(pick(720), ("/v/low.m3u8".into(), None));
        assert_eq!(pick(100), ("/v/low.m3u8".into(), None), "nothing that small, so the smallest");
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
    fn refuses_protected_and_live_streams() {
        for method in ["SAMPLE-AES", "AES-128,KEYFORMAT=\"com.apple.streamingkeydelivery\""] {
            assert!(segments(&format!("#EXT-X-KEY:METHOD={method},URI=\"k\"\na.ts\n#EXT-X-ENDLIST")).is_err());
        }
        assert!(segments("#EXTM3U\n#EXTINF:4,\na.ts\n").is_err());
    }
}

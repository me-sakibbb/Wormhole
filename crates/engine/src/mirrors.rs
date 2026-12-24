//! Other places that hold the same file, from Metalink (RFC 5854) and link headers (RFC 6249).
use hyper::header::{self, HeaderMap};
use url::Url;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Found {
    pub urls: Vec<Url>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub name: Option<String>,
    /// A Metalink document that describes the file.
    pub document: Option<Url>,
}

pub fn from_headers(h: &HeaderMap, base: &Url) -> Found {
    let mut out = Found::default();
    for value in h.get_all(header::LINK).iter().filter_map(|v| v.to_str().ok()) {
        for (target, params) in links(value) {
            let Ok(url) = base.join(target) else { continue };
            let has = |k: &str, want: &str| {
                params.iter().any(|(n, v)| n.eq_ignore_ascii_case(k) && v.split_whitespace().any(|w| w.eq_ignore_ascii_case(want)))
            };
            if has("rel", "duplicate") {
                out.urls.push(url);
            } else if has("rel", "describedby") && has("type", "application/metalink4+xml") {
                out.document = Some(url);
            }
        }
    }
    // RFC 3230 "Digest: SHA-256=..." and its successor "Repr-Digest: sha-256=:...:".
    for name in ["digest", "repr-digest"] {
        for part in h.get_all(name).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')) {
            if let Some((k, v)) = part.trim().split_once('=')
                && k.eq_ignore_ascii_case("sha-256")
                && let Some(hash) = decode_base64(v.trim_matches(':')).filter(|b| b.len() == 32)
            {
                out.sha256 = Some(crate::hasher::hex(&hash));
            }
        }
    }
    out
}

type Params<'a> = Vec<(&'a str, &'a str)>;

/// Splits a Link header into targets and their parameters.
fn links(mut s: &str) -> Vec<(&str, Params<'_>)> {
    let mut out = Vec::new();
    while let Some((target, mut rest)) = s.find('<').and_then(|i| s[i + 1..].split_once('>')) {
        let mut params = Vec::new();
        while let Some(p) = rest.trim_start().strip_prefix(';') {
            let Some((name, after)) = p.split_once('=') else { break };
            let after = after.trim_start();
            let (value, next) = match after.strip_prefix('"') {
                Some(q) => q.split_once('"').unwrap_or((q, "")),
                None => after.split_at(after.find([';', ',']).unwrap_or(after.len())),
            };
            params.push((name.trim(), value.trim()));
            rest = next;
        }
        out.push((target, params));
        s = rest;
    }
    out
}

pub fn is_metalink(mime: Option<&str>, url: &Url) -> bool {
    mime.is_some_and(|m| m.starts_with("application/metalink")) || url.path().ends_with(".meta4")
}

/// Reads the first file described by a Metalink 4 document.
pub fn parse_metalink(xml: &str) -> Option<Found> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let file = doc.descendants().find(|n| n.has_tag_name(("urn:ietf:params:xml:ns:metalink", "file")))?;
    let child = |tag: &str| file.children().find(|n| n.tag_name().name() == tag);
    let mut urls: Vec<(u32, Url)> = file
        .children()
        .filter(|n| n.tag_name().name() == "url")
        .filter_map(|n| {
            let priority = n.attribute("priority").and_then(|p| p.parse().ok()).unwrap_or(999_999);
            Some((priority, Url::parse(n.text()?.trim()).ok()?))
        })
        .filter(|(_, u)| matches!(u.scheme(), "http" | "https"))
        .collect();
    urls.sort_by_key(|(p, _)| *p);
    let hash = file.children().find(|n| n.tag_name().name() == "hash" && n.attribute("type") == Some("sha-256"));
    let found = Found {
        urls: urls.into_iter().map(|(_, u)| u).collect(),
        sha256: hash.and_then(|h| h.text()).map(|t| t.trim().to_ascii_lowercase()).filter(|t| t.len() == 64),
        size: child("size").and_then(|n| n.text()?.trim().parse().ok()),
        name: file.attribute("name").map(crate::filename::sanitise),
        document: None,
    };
    (!found.urls.is_empty()).then_some(found)
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut n) = (Vec::new(), 0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_link_and_digest_headers() {
        let mut h = HeaderMap::new();
        h.append("link", "<http://m1.test/f>; rel=duplicate; pri=1, </f.meta4>; rel=describedby; type=\"application/metalink4+xml\"".parse().unwrap());
        h.append("link", "<https://m2.test/a,b;c>; rel=\"duplicate\"".parse().unwrap());
        h.append("link", "<https://x.test/>; rel=next".parse().unwrap());
        h.append("digest", "MD5=abc, SHA-256=ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=".parse().unwrap());
        let f = from_headers(&h, &Url::parse("https://a.test/f").unwrap());
        let urls: Vec<_> = f.urls.iter().map(Url::as_str).collect();
        assert_eq!(urls, ["http://m1.test/f", "https://m2.test/a,b;c"]);
        assert_eq!(f.document.unwrap().as_str(), "https://a.test/f.meta4");
        assert_eq!(f.sha256.unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn reads_metalink_documents() {
        let hash = "ab".repeat(32);
        let xml = format!(
            r#"<metalink xmlns="urn:ietf:params:xml:ns:metalink"><file name="../x.iso"><size>9</size>
            <hash type="sha-256">{hash}</hash><url priority="2">https://b.test/x</url><url priority="1">https://a.test/x</url>
            <url>ftp://c.test/x</url></file></metalink>"#
        );
        let f = parse_metalink(&xml).unwrap();
        assert_eq!(f.urls.iter().map(|u| u.host_str().unwrap()).collect::<Vec<_>>(), ["a.test", "b.test"]);
        assert_eq!((f.size, f.name.as_deref(), f.sha256), (Some(9), Some("x.iso"), Some(hash)));
        assert!(parse_metalink("<html>").is_none());
    }
}

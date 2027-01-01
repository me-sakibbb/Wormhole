//! Cookies and logins for one request and its redirects. Some sites hand out a cookie on the
//! way and send everyone without it round in circles.
use crate::connection::{base64, strip_credentials};
use hyper::header::{self, HeaderMap, HeaderValue};
use url::{Origin, Url};

struct Cookie {
    domain: String,
    /// Also for the names below `domain`.
    below: bool,
    secure: bool,
    name: String,
    value: String,
}

pub struct Jar {
    /// What the caller sends, login details included, and the only site those may go to.
    own: HeaderMap,
    home: Origin,
    cookies: Vec<Cookie>,
    /// From addresses like https://name:password@site/.
    logins: Vec<(Origin, HeaderValue)>,
}

impl Jar {
    pub fn new(headers: &HeaderMap, start: &Url) -> Self {
        Self { own: headers.clone(), home: start.origin(), cookies: vec![], logins: vec![] }
    }

    /// Moves name and password out of the address.
    pub fn take_login(&mut self, url: &mut Url) {
        if url.username().is_empty() && url.password().is_none() {
            return;
        }
        let plain = |s: &str| percent_encoding::percent_decode_str(s).collect::<Vec<u8>>();
        let both = [&plain(url.username())[..], b":", &plain(url.password().unwrap_or(""))].concat();
        if let Ok(mut v) = HeaderValue::from_str(&format!("Basic {}", base64(&both))) {
            v.set_sensitive(true);
            self.logins.push((url.origin(), v));
        }
        let _ = (url.set_username(""), url.set_password(None));
    }

    pub fn learn(&mut self, reply: &HeaderMap, url: &Url) {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        for line in reply.get_all(header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).take(50) {
            let mut parts = line.split(';').map(str::trim);
            let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { continue };
            let mut c = Cookie { domain: host.clone(), below: false, secure: false, name: name.trim().into(), value: value.trim().into() };
            let (mut gone, mut foreign) = (false, false);
            for p in parts {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                match k.to_ascii_lowercase().as_str() {
                    "domain" if !v.is_empty() => {
                        let d = v.trim_start_matches('.').to_ascii_lowercase();
                        // No site may set cookies for others, or for everything under ".com".
                        foreign = !(host == d || d.contains('.') && host.ends_with(&format!(".{d}")));
                        (c.domain, c.below) = (d, true);
                    }
                    "secure" => c.secure = true,
                    "max-age" => gone = v.parse::<i64>().is_ok_and(|n| n <= 0),
                    "expires" => gone |= httpdate::parse_http_date(v).is_ok_and(|t| t < std::time::SystemTime::now()),
                    _ => {}
                }
            }
            if foreign || c.name.is_empty() {
                continue;
            }
            self.cookies.retain(|o| (&o.name, &o.domain) != (&c.name, &c.domain));
            if !gone {
                self.cookies.push(c);
            }
        }
    }

    /// The headers for a request to this address.
    pub fn headers(&self, url: &Url) -> HeaderMap {
        let (mut h, origin) = (self.own.clone(), url.origin());
        if origin != self.home {
            strip_credentials(&mut h);
        }
        if let Some((_, login)) = self.logins.iter().rev().find(|l| l.0 == origin)
            && !h.contains_key(header::AUTHORIZATION)
        {
            h.insert(header::AUTHORIZATION, login.clone());
        }
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let fits = |c: &&Cookie| (c.domain == host || c.below && host.ends_with(&format!(".{}", c.domain))) && (!c.secure || url.scheme() == "https");
        let new: Vec<&Cookie> = self.cookies.iter().filter(fits).collect();
        if !new.is_empty() {
            let old = h.get(header::COOKIE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let kept = old.split(';').map(str::trim).filter(|p| !p.is_empty() && !new.iter().any(|c| p.split('=').next() == Some(&c.name))).map(String::from);
            let all: Vec<String> = kept.chain(new.iter().map(|c| format!("{}={}", c.name, c.value))).collect();
            if let Ok(v) = HeaderValue::from_str(&all.join("; ")) {
                h.insert(header::COOKIE, v);
            }
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_and_cookies_stay_where_they_belong() {
        let u = |s: &str| Url::parse(s).unwrap();
        let mut own = HeaderMap::new();
        own.insert(header::COOKIE, HeaderValue::from_static("me=1; a=old"));
        let mut start = u("https://x%40y:p%3Aw@dl.site.test/f");
        let mut jar = Jar::new(&own, &start);
        jar.take_login(&mut start);
        assert_eq!(start.as_str(), "https://dl.site.test/f");
        let mut reply = HeaderMap::new();
        for c in ["a=new; Path=/", "wide=2; Domain=.site.test; Secure", "evil=3; Domain=test", "evil=4; Domain=other.test", "gone=5; Max-Age=0"] {
            reply.append(header::SET_COOKIE, HeaderValue::from_static(c));
        }
        jar.learn(&reply, &start);
        let sent = |to: &str, h: header::HeaderName| jar.headers(&u(to)).get(h).map(|v| v.to_str().unwrap().to_string());
        assert_eq!(sent("https://dl.site.test/g", header::COOKIE).unwrap(), "me=1; a=new; wide=2");
        assert_eq!(sent("https://dl.site.test/g", header::AUTHORIZATION).unwrap(), format!("Basic {}", base64(b"x@y:p:w")));
        assert_eq!(sent("https://cdn.site.test/", header::COOKIE).unwrap(), "wide=2");
        assert_eq!(sent("http://cdn.site.test/", header::COOKIE), None);
        for h in [header::COOKIE, header::AUTHORIZATION] {
            assert_eq!(sent("https://other.test/", h), None);
        }
    }
}

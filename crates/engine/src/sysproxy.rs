//! The proxy that Windows is set to use. Only consulted when a site cannot be reached directly.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use url::Url;

/// Once only the proxy has worked, trying the direct way first would cost seconds each time.
static NEEDED: AtomicBool = AtomicBool::new(false);

pub fn needed() -> bool {
    NEEDED.load(Relaxed)
}

pub fn set_needed(yes: bool) {
    NEEDED.store(yes, Relaxed);
}

pub async fn find(url: &Url) -> Vec<Arc<Url>> {
    let own = match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => true,
    };
    if own {
        return vec![];
    }
    let (address, scheme) = (url.to_string(), url.scheme().to_string());
    // Automatic configuration can take long to find out that there is none.
    let look = tokio::task::spawn_blocking(move || lookup(&address));
    let list = tokio::time::timeout(Duration::from_secs(10), look).await.ok().and_then(|l| l.ok()).flatten();
    list.map_or(vec![], |l| parse(&l, &scheme).into_iter().map(Arc::new).collect())
}

/// Reads lists such as "http=a:80;https=b:81;socks=c:1080" or "a:8080".
fn parse(list: &str, scheme: &str) -> Vec<Url> {
    let mut out = Vec::new();
    for entry in list.split([';', ' ']).filter(|e| !e.is_empty()) {
        let (kind, at) = entry.split_once('=').unwrap_or(("", entry));
        let at = at.trim_start_matches("http://");
        let address = match kind {
            "socks" => format!("socks5://{at}"),
            k if k.is_empty() || k == scheme => format!("http://{at}"),
            _ => continue,
        };
        out.extend(Url::parse(&address).ok().filter(|u| u.host_str().is_some()));
    }
    out
}

#[cfg(not(windows))]
fn lookup(_: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn lookup(url: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::Networking::WinHttp::*;
    /// Copies a text that Windows allocated, and frees it.
    unsafe fn take(p: *mut u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: the caller passes a text from WinHTTP, which ends with a zero.
        unsafe {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            GlobalFree(p.cast());
            Some(s).filter(|s| !s.is_empty())
        }
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: all structures are plain data for which zeros are valid, and every text passed in
    // ends with a zero and outlives the call.
    unsafe {
        let mut user: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = std::mem::zeroed();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut user) == 0 {
            return None;
        }
        let (script, fixed) = (take(user.lpszAutoConfigUrl), take(user.lpszProxy));
        take(user.lpszProxyBypass);
        if script.is_some() || user.fAutoDetect != 0 {
            let session = WinHttpOpen(std::ptr::null(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0);
            if !session.is_null() {
                let (script, url) = (script.map(|s| wide(&s)), wide(url));
                let mut how: WINHTTP_AUTOPROXY_OPTIONS = std::mem::zeroed();
                match &script {
                    Some(s) => (how.dwFlags, how.lpszAutoConfigUrl) = (WINHTTP_AUTOPROXY_CONFIG_URL, s.as_ptr()),
                    None => (how.dwFlags, how.dwAutoDetectFlags) = (WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A),
                }
                how.fAutoLogonIfChallenged = 1;
                let mut found: WINHTTP_PROXY_INFO = std::mem::zeroed();
                let ok = WinHttpGetProxyForUrl(session, url.as_ptr(), &mut how, &mut found) != 0;
                WinHttpCloseHandle(session);
                if ok {
                    take(found.lpszProxyBypass);
                    if let Some(p) = take(found.lpszProxy) {
                        return Some(p);
                    }
                }
            }
        }
        fixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_forms_windows_uses() {
        let p = |l, s| parse(l, s).iter().map(Url::to_string).collect::<Vec<_>>();
        assert_eq!(p("proxy.test:8080", "https"), ["http://proxy.test:8080/"]);
        assert_eq!(p("http=a.test:80;https=b.test:81;ftp=c.test:82", "https"), ["http://b.test:81/"]);
        assert_eq!(p("socks=127.0.0.1:1080", "http"), ["socks5://127.0.0.1:1080"]);
        assert_eq!(p("a.test:1 b.test:2", "http").len(), 2);
        assert!(p("", "http").is_empty());
        // Must work on every PC, whatever its settings are.
        let _ = lookup("https://example.com/");
    }
}

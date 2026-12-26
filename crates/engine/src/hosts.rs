//! Remembers how many connections worked best for each server, and which sites refuse a
//! link after a few requests.
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOCK: Mutex<()> = Mutex::new(());

/// A wrong guess about a site should not slow it down for ever.
const FORGET_AFTER: u64 = 30 * 86400;

/// Domains where unrelated sites share one parent, so only the full name counts.
const SHARED: &[&str] = &[
    "akamaihd.net", "akamaized.net", "amazonaws.com", "azureedge.net", "azurefd.net", "b-cdn.net", "backblazeb2.com",
    "cloudflarestorage.com", "cloudfront.net", "digitaloceanspaces.com", "fastly.net", "github.io", "githubusercontent.com",
    "googleapis.com", "googleusercontent.com", "googlevideo.com", "hwcdn.net", "llnwd.net", "netlify.app", "pages.dev",
    "r2.dev", "vercel.app", "wasabisys.com", "windows.net", "workers.dev",
];

fn file(name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_DATA_HOME"))?;
    Some(PathBuf::from(base).join("Wormhole").join(name))
}

fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    file(name).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write<T: serde::Serialize>(name: &str, all: &T) {
    let Some(path) = file(name) else { return };
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let tmp = path.with_extension("tmp");
    if serde_json::to_vec_pretty(all).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
        let _ = std::fs::rename(tmp, path);
    }
}

pub fn recall(host: &str) -> Option<usize> {
    let _guard = LOCK.lock().unwrap();
    read::<BTreeMap<String, usize>>("servers.json").get(host).copied()
}

pub fn remember(host: &str, connections: usize) {
    let _guard = LOCK.lock().unwrap();
    let mut all: BTreeMap<String, usize> = read("servers.json");
    if all.insert(host.into(), connections) != Some(connections) {
        write("servers.json", &all);
    }
}

/// Identifies the user's own line on the way to a server. Servers at home are apart, because
/// the internet connection does not limit them.
pub fn line_to(addr: SocketAddr) -> Option<String> {
    let place = if crate::edges::is_public(addr.ip()) { String::new() } else { format!(" to {}", addr.ip()) };
    Some(match crate::nic::local_ip(addr)? {
        IpAddr::V4(a) => format!("{a}{place}"),
        // The second half changes daily for privacy.
        IpAddr::V6(a) => format!("{:x?}{place}", &a.segments()[..4]),
    })
}

/// The speed of this line in bytes per second, and when it was measured.
type Lines = BTreeMap<String, (u64, u64)>;

pub fn recall_line(line: &str) -> Option<f64> {
    let _guard = LOCK.lock().unwrap();
    read::<Lines>("lines.json").get(line).map(|l| l.0 as f64)
}

/// A slow server can look like a slow line, so the best figure of a day counts.
pub fn remember_line(line: &str, rate: f64) {
    let _guard = LOCK.lock().unwrap();
    let mut all: Lines = read("lines.json");
    if all.get(line).is_none_or(|&(best, at)| rate > best as f64 || now().saturating_sub(at) > 86400) {
        all.insert(line.into(), (rate as u64, now()));
        write("lines.json", &all);
    }
}

/// The part of a host name that all servers of one site share. Converters and file hosts
/// give every file another server, such as `s76-ious.example.com`.
fn site(host: &str) -> &str {
    let shared = SHARED.iter().any(|s| host.strip_suffix(s).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')));
    if shared || host.contains(':') || host.parse::<std::net::Ipv4Addr>().is_ok() {
        return host;
    }
    let dots: Vec<usize> = host.rmatch_indices('.').map(|(i, _)| i).collect();
    // Names such as example.co.uk need three parts.
    let short = dots.len() >= 2 && host.len() - dots[0] == 3 && dots[0] - dots[1] <= 4;
    dots.get(if short { 2 } else { 1 }).map_or(host, |&i| &host[i + 1..])
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether this site refused a link after a few requests, not long ago.
pub fn limits_links(host: &str) -> bool {
    let _guard = LOCK.lock().unwrap();
    let all: BTreeMap<String, u64> = read("limited.json");
    all.get(site(host)).is_some_and(|t| now().saturating_sub(*t) < FORGET_AFTER)
}

pub fn remember_limit(host: &str) {
    let _guard = LOCK.lock().unwrap();
    let mut all: BTreeMap<String, u64> = read("limited.json");
    all.retain(|_, t| now().saturating_sub(*t) < FORGET_AFTER);
    all.insert(site(host).into(), now());
    write("limited.json", &all);
}

#[cfg(test)]
mod tests {
    use super::site;

    #[test]
    fn servers_of_one_site_count_together_but_shared_hosts_do_not() {
        for (host, want) in [
            ("s76-ious.freeconvert.com", "freeconvert.com"),
            ("freeconvert.com", "freeconvert.com"),
            ("a.b.example.co.uk", "example.co.uk"),
            ("example.co.uk", "example.co.uk"),
            ("bucket.s3.amazonaws.com", "bucket.s3.amazonaws.com"),
            ("rr1---sn-x.googlevideo.com", "rr1---sn-x.googlevideo.com"),
            ("notamazonaws.com", "notamazonaws.com"),
            ("127.0.0.1", "127.0.0.1"),
            ("[::1]", "[::1]"),
            ("localhost", "localhost"),
        ] {
            assert_eq!(site(host), want);
        }
    }
}

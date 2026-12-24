//! Asks several public DNS services for the same name. Content networks answer each one
//! differently, which reveals more of their servers. Certificates are still checked, so
//! this is only used for https.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

const SERVICES: [Ipv4Addr; 4] =
    [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(9, 9, 9, 9), Ipv4Addr::new(208, 67, 222, 222)];

pub async fn find(host: &str, port: u16) -> Vec<SocketAddr> {
    let mut asks = tokio::task::JoinSet::new();
    for service in SERVICES {
        for kind in [1u16, 28] {
            let host = host.to_string();
            asks.spawn(async move { ask(service, &host, kind).await.unwrap_or_default() });
        }
    }
    let mut out: Vec<SocketAddr> = Vec::new();
    while let Some(r) = asks.join_next().await {
        for ip in r.unwrap_or_default() {
            let a = SocketAddr::new(ip, port);
            if is_public(ip) && !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

async fn ask(service: Ipv4Addr, host: &str, kind: u16) -> Option<Vec<IpAddr>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    socket.connect((service, 53)).await.ok()?;
    let id = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.subsec_nanos() >> 4) as u16;
    let mut q = Vec::from(id.to_be_bytes());
    q.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in host.trim_end_matches('.').split('.') {
        q.push(u8::try_from(label.len()).ok().filter(|n| (1..64).contains(n))?);
        q.extend(label.as_bytes());
    }
    q.push(0);
    q.extend(kind.to_be_bytes());
    q.extend([0, 1]);
    socket.send(&q).await.ok()?;
    let mut buf = [0; 1500];
    let n = tokio::time::timeout(Duration::from_secs(2), socket.recv(&mut buf)).await.ok()?.ok()?;
    parse(&buf[..n], id, q.len())
}

/// Reads the addresses out of a reply whose question section ends at `at`.
fn parse(r: &[u8], id: u16, mut at: usize) -> Option<Vec<IpAddr>> {
    let word = |i: usize| Some(u16::from_be_bytes([*r.get(i)?, *r.get(i + 1)?]));
    if word(0)? != id || word(2)? & 0x800f != 0x8000 {
        return None;
    }
    let mut out = Vec::new();
    for _ in 0..word(6)? {
        // Skip the name: labels, or a two-byte pointer that ends it.
        loop {
            match *r.get(at)? {
                0 => break at += 1,
                n if n >= 0xc0 => break at += 2,
                n => at += n as usize + 1,
            }
        }
        let (kind, len) = (word(at)?, word(at + 8)? as usize);
        let data = r.get(at + 10..at + 10 + len)?;
        match kind {
            1 => out.push(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?).into()),
            28 => out.push(Ipv6Addr::from(<[u8; 16]>::try_from(data).ok()?).into()),
            _ => {}
        }
        at += 10 + len;
    }
    Some(out)
}

/// False for home networks, this PC and other addresses a public site has no business naming.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            let shared = x == 100 && (64..128).contains(&y);
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_multicast() || a.is_broadcast() || shared || x == 0)
        }
        IpAddr::V6(a) => a.to_ipv4_mapped().map_or(a.segments()[0] & 0xe000 == 0x2000, |v4| is_public(v4.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dns_replies() {
        // Header, question "a.b", then a CNAME and an A record that use name pointers.
        let mut r = vec![0, 7, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0, 1, b'a', 1, b'b', 0, 0, 1, 0, 1];
        let end = r.len();
        r.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 2, 0xc0, 14]);
        r.extend([0xc0, 14, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 93, 184, 1, 2]);
        assert_eq!(parse(&r, 7, end), Some(vec![Ipv4Addr::new(93, 184, 1, 2).into()]));
        assert_eq!(parse(&r, 8, end), None);
        for cut in 0..r.len() {
            let _ = parse(&r[..cut], 7, end); // Truncated replies must not panic.
        }
    }

    #[test]
    fn private_addresses_are_not_public() {
        for ip in ["10.0.0.1", "192.168.1.1", "127.0.0.1", "169.254.1.1", "100.64.0.1", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_public("8.8.8.8".parse().unwrap()) && is_public("2606:4700::1111".parse().unwrap()));
    }
}

//! Network adapters, for downloading over several internet connections at once.
use crate::route::Nic;
use std::io;
use std::net::{IpAddr, SocketAddr};
use tokio::net::TcpSocket;

/// Makes a socket leave through one adapter whatever the routing table prefers.
#[cfg(windows)]
pub fn send_through(tcp: &TcpSocket, index: u32, v6: bool) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::*;
    // Documented quirk: the IPv4 option wants network byte order, the IPv6 one does not.
    let (level, option, value) =
        if v6 { (IPPROTO_IPV6, IPV6_UNICAST_IF, index) } else { (IPPROTO_IP, IP_UNICAST_IF, index.to_be()) };
    // SAFETY: valid socket; the value is a DWORD and its size is passed.
    let r = unsafe { setsockopt(tcp.as_raw_socket() as _, level, option, (&raw const value).cast(), 4) };
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() })) }
}

#[cfg(not(windows))]
pub fn send_through(_: &TcpSocket, _: u32, _: bool) -> io::Result<()> {
    Ok(())
}

/// Adapters that are connected and have a gateway, so they probably reach the internet.
#[cfg(windows)]
pub fn list() -> Vec<Nic> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::*;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 32u32 << 10;
    let mut out = Vec::new();
    // SAFETY: the buffer is 8-byte aligned and `size` is its true length. On success the
    // API fills it with linked structures that stay inside it while `buf` is alive.
    unsafe {
        let mut buf: Vec<u64>;
        loop {
            buf = vec![0; (size as usize).div_ceil(8)];
            let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            match GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), first, &mut size) {
                0 => break,
                111 if size < 1 << 24 => continue, // ERROR_BUFFER_OVERFLOW: `size` was raised.
                _ => return out,
            }
        }
        let mut at = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(a) = at.as_ref() {
            at = a.Next;
            if a.OperStatus != IfOperStatusUp || a.FirstGatewayAddress.is_null() {
                continue;
            }
            let len = (0..).take_while(|&i| *a.FriendlyName.add(i) != 0).count();
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, len));
            let mut nic = Nic { name, index: a.Ipv6IfIndex, v4: None, v6: None };
            if nic.index == 0 {
                nic.index = a.Anonymous1.Anonymous.IfIndex;
            }
            let mut u = a.FirstUnicastAddress;
            while let Some(entry) = u.as_ref() {
                u = entry.Next;
                let Some(sa) = entry.Address.lpSockaddr.as_ref() else { continue };
                if sa.sa_family == AF_INET {
                    let v4 = &*(entry.Address.lpSockaddr.cast::<SOCKADDR_IN>());
                    nic.v4 = nic.v4.or(Some(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr))));
                } else if sa.sa_family == AF_INET6 {
                    let v6 = Ipv6Addr::from((*(entry.Address.lpSockaddr.cast::<SOCKADDR_IN6>())).sin6_addr.u.Byte);
                    // Only globally routable addresses can reach a server.
                    if v6.segments()[0] & 0xe000 == 0x2000 {
                        nic.v6 = nic.v6.or(Some(v6));
                    }
                }
            }
            if nic.v4.is_some() || nic.v6.is_some() {
                out.push(nic);
            }
        }
    }
    out
}

#[cfg(not(windows))]
pub fn list() -> Vec<Nic> {
    Vec::new()
}

impl Nic {
    pub fn has(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(a) => self.v4 == Some(a),
            IpAddr::V6(a) => self.v6 == Some(a),
        }
    }
}

/// The local address Windows would use to reach `to`. Nothing is sent.
pub fn local_ip(to: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = if to.is_ipv6() { ([0u16; 8], 0).into() } else { ([0u8; 4], 0).into() };
    let s = std::net::UdpSocket::bind(any).ok()?;
    s.connect(to).ok()?;
    Some(s.local_addr().ok()?.ip())
}

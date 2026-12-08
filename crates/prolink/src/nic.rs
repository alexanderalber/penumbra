//! This machine's side of the DJ network: the address that reaches a device, and that
//! interface's MAC address and broadcast address, which a keep-alive carries and is sent to.

use std::net::{Ipv4Addr, UdpSocket};

/// This machine's interface towards `device`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
    /// Where a broadcast on that network goes.
    pub broadcast: Ipv4Addr,
}

/// The interface the system routes to `device` by, with its MAC address and broadcast address;
/// `None` when there is no route. Where the MAC address cannot be read, a locally administered
/// one made from the address stands in.
pub fn towards(device: Ipv4Addr) -> Option<Local> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((device, crate::packet::ANNOUNCE_PORT)).ok()?;
    let std::net::SocketAddr::V4(local) = s.local_addr().ok()? else { return None };
    let ip = *local.ip();
    if ip.is_unspecified() {
        return None;
    }
    let (mac, prefix) = adapter(ip).unwrap_or_else(|| (stand_in_mac(ip), guess_prefix(ip)));
    Some(Local { ip, mac, broadcast: broadcast(ip, prefix) })
}

/// A locally administered MAC address for `ip`, for systems where the real one is not read.
fn stand_in_mac(ip: Ipv4Addr) -> [u8; 6] {
    let o = ip.octets();
    [0x02, 0x70, o[0], o[1], o[2], o[3]]
}

/// Players without DHCP take a link-local address (169.254/16); other DJ networks are mostly
/// a /24.
fn guess_prefix(ip: Ipv4Addr) -> u8 {
    if ip.is_link_local() { 16 } else { 24 }
}

fn broadcast(ip: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let host_bits = 32u32.saturating_sub(u32::from(prefix.min(32)));
    let mask = if host_bits >= 32 { 0 } else { u32::MAX << host_bits };
    Ipv4Addr::from(u32::from(ip) | !mask)
}

#[cfg(not(windows))]
fn adapter(_ip: Ipv4Addr) -> Option<([u8; 6], u8)> {
    None
}

#[cfg(windows)]
fn adapter(ip: Ipv4Addr) -> Option<([u8; 6], u8)> {
    win::adapter(ip)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    //! The adapters of this machine through `GetAdaptersAddresses`: the MAC address and the
    //! prefix length of the one holding an IPv4 address.

    use std::net::Ipv4Addr;

    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    /// Adapters listed at most; a machine has a handful.
    const MAX_ADAPTERS: usize = 256;

    pub fn adapter(ip: Ipv4Addr) -> Option<([u8; 6], u8)> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        for _ in 0..4 {
            // u64 elements keep the buffer aligned for the structures written into it.
            let mut buf = vec![0u64; usize::try_from(size).ok()?.div_ceil(8)];
            let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: `buf` holds `size` writable bytes, aligned for the structure; the call
            // writes at most that many and says so through `size`.
            let r = unsafe {
                GetAdaptersAddresses(u32::from(AF_INET), flags, std::ptr::null(), first, &mut size)
            };
            if r == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if r != NO_ERROR {
                return None;
            }
            let mut adapter = first.cast_const();
            let mut seen = 0;
            while !adapter.is_null() && seen < MAX_ADAPTERS {
                seen += 1;
                // SAFETY: a non-null entry of the list the call wrote into `buf`, which lives
                // until this function returns.
                let a = unsafe { &*adapter };
                let mut unicast = a.FirstUnicastAddress.cast_const();
                let mut addresses = 0;
                while !unicast.is_null() && addresses < MAX_ADAPTERS {
                    addresses += 1;
                    // SAFETY: as above, an entry of the same list.
                    let u = unsafe { &*unicast };
                    let sa = u.Address.lpSockaddr.cast_const();
                    if !sa.is_null() {
                        // SAFETY: a socket address of the list; the family is read before the
                        // rest is taken as IPv4.
                        let family = unsafe { (*sa).sa_family };
                        if family == AF_INET {
                            // SAFETY: an AF_INET address is a SOCKADDR_IN.
                            let v4 = unsafe { &*sa.cast::<SOCKADDR_IN>() };
                            // SAFETY: every view of the union is four bytes of the address.
                            let raw = unsafe { v4.sin_addr.S_un.S_addr };
                            if Ipv4Addr::from(u32::from_be(raw)) == ip {
                                let len = usize::try_from(a.PhysicalAddressLength).unwrap_or(0);
                                let mut mac = [0u8; 6];
                                if len == 6 {
                                    for (d, s) in mac.iter_mut().zip(a.PhysicalAddress.iter()) {
                                        *d = *s;
                                    }
                                }
                                let prefix = u.OnLinkPrefixLength.min(32);
                                return (len == 6).then_some((mac, prefix));
                            }
                        }
                    }
                    unicast = u.Next.cast_const();
                }
                adapter = a.Next.cast_const();
            }
            return None;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_addresses() {
        assert_eq!(broadcast(Ipv4Addr::new(169, 254, 3, 4), 16), Ipv4Addr::new(169, 254, 255, 255));
        assert_eq!(broadcast(Ipv4Addr::new(192, 168, 1, 20), 24), Ipv4Addr::new(192, 168, 1, 255));
        assert_eq!(broadcast(Ipv4Addr::new(10, 0, 0, 1), 0), Ipv4Addr::BROADCAST);
        assert_eq!(broadcast(Ipv4Addr::new(10, 0, 0, 1), 40), Ipv4Addr::new(10, 0, 0, 1));
        assert_eq!(guess_prefix(Ipv4Addr::new(169, 254, 1, 1)), 16);
    }
}

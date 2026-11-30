// SPDX-License-Identifier: GPL-3.0-or-later
//! The IPv6 group membership `std` does not offer (MP-01-23): one `setsockopt`, the constant
//! that differs between Winsock and Linux, and nothing else. A socket bound to `[::]:port`
//! receives a datagram addressed to a multicast group only after it has **joined** the group
//! on the interface; `UdpSocket` has no method for that, so the LAN probe's sending half needs
//! no join and a host's receiving half does.
//!
//! Implemented for Windows (Winsock `IPV6_ADD_MEMBERSHIP`) and Linux (the same level and
//! option number); elsewhere [`join`] returns `Unsupported` and the IPv4 broadcast keeps LAN
//! discovery working.

use std::net::{Ipv6Addr, UdpSocket};

/// The link-local group LAN discovery asks: OpenForce's own - the "OF" of its name, `0x4F46` -
/// so a probe wakes no other program and uses no group the OS reserves. RFC 4291 2.7: the
/// second byte's `0x02` is the link-local scope. MP-01-23.
pub const GROUP: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0x4f46);

/// The 20-byte `ipv6_mreq` (`in6_addr` then the interface index), which Winsock and Linux
/// define with the same layout.
fn request(group: Ipv6Addr, ifindex: u32) -> [u8; 20] {
    let mut out = [0u8; 20];
    if let Some(head) = out.get_mut(..16) {
        head.copy_from_slice(&group.octets());
    }
    if let Some(tail) = out.get_mut(16..) {
        tail.copy_from_slice(&ifindex.to_ne_bytes());
    }
    out
}

/// Join `group` on the interface `ifindex` (the scope id a link-local address carries).
/// `Err` when the OS refuses: an index with no interface, a machine without IPv6, or a
/// platform where the call is not implemented.
pub fn join(socket: &UdpSocket, group: Ipv6Addr, ifindex: u32) -> std::io::Result<()> {
    let request = request(group, ifindex);
    setsockopt(socket, &request)
}

#[cfg(windows)]
fn setsockopt(socket: &UdpSocket, request: &[u8; 20]) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    const IPPROTO_IPV6: i32 = 41;
    /// Winsock's `IPV6_ADD_MEMBERSHIP` (`ws2ipdef.h`; 12, as on the BSDs - Linux uses 20).
    const IPV6_ADD_MEMBERSHIP: i32 = 12;
    #[link(name = "ws2_32")]
    extern "system" {
        fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
    }
    // SAFETY: the handle is this live `UdpSocket`'s own, and `request` is the 20-byte
    // `ipv6_mreq` the call reads for exactly the length given.
    let rc = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            IPPROTO_IPV6,
            IPV6_ADD_MEMBERSHIP,
            request.as_ptr(),
            20,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn setsockopt(socket: &UdpSocket, request: &[u8; 20]) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    const IPPROTO_IPV6: i32 = 41;
    /// Linux's `IPV6_ADD_MEMBERSHIP` (`linux/in6.h`; 20, where Winsock and the BSDs use 12).
    const IPV6_ADD_MEMBERSHIP: i32 = 20;
    extern "C" {
        fn setsockopt(socket: i32, level: i32, optname: i32, optval: *const u8, optlen: u32)
            -> i32;
    }
    // SAFETY: the descriptor is this live `UdpSocket`'s own, and `request` is the 20-byte
    // `ipv6_mreq` the call reads for exactly the length given.
    let rc = unsafe {
        setsockopt(
            socket.as_raw_fd(),
            IPPROTO_IPV6,
            IPV6_ADD_MEMBERSHIP,
            request.as_ptr(),
            20,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn setsockopt(_socket: &UdpSocket, _request: &[u8; 20]) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the IPv6 group join is implemented on Windows and Linux",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request is the group's 16 bytes and the interface index in the host's order
    /// (MP-01-23): both kernels read the same layout.
    #[test]
    fn the_membership_request_names_the_group_and_the_interface() {
        let request = request(GROUP, 7);
        assert_eq!(request.get(..16), Some(GROUP.octets().as_slice()));
        assert_eq!(request.get(16..), Some(7u32.to_ne_bytes().as_slice()));
        // The group is link-local multicast: the flag byte and the scope.
        let octets = GROUP.octets();
        assert_eq!(octets.first(), Some(&0xff), "a multicast address");
        assert_eq!(octets.get(1).map(|b| b & 0x0f), Some(0x02), "link-local");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The host/join address set (MP-01-23): the addresses a host listens on, the order a join
//! tries the addresses a typed target resolves to, and the typable form the free-game screen
//! shows. Ours, not the original's: the engine's LAN path is DirectPlay 8 (MP-01-16 - not
//! reused), so no engine rule is the source here.
//!
//! Two rules are the reason this module exists:
//!
//! * a **link-local IPv6 address always carries its scope** (`fe80::1%3`). `std` cannot list
//!   interfaces, so the scope ids come from probing the all-nodes group on each interface index
//!   ([`MAX_SCOPE_ID`]); an address without a scope names no interface and is not typable.
//! * a **typed address** is `1.2.3.4`, `1.2.3.4:25000`, `::1`, `[::1]`, `[::1]:25000`,
//!   `fe80::1%3`, `[fe80::1%3]:25000`, `games.example.org` or `games.example.org:25000`; a
//!   name resolves to every address of both families, IPv6 first then IPv4
//!   ([`parse_target`] / [`sort_candidates`]).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};

use sf_core::error::{Error, ErrorKind, R};

/// The interface indexes a link-local probe tries. `send_to` names the outgoing interface
/// through the scope id, and `std` lists no interfaces; indexes are assigned from 1 and stay
/// small (the loopback and the first adapters), and an index without an interface fails at
/// once, so the sweep costs a few failed calls. A link whose index is above this is not
/// probed; that limit is recorded in MP-01-23.
pub const MAX_SCOPE_ID: u32 = 64;

/// The most addresses one typed target tries. A name with a long answer is tried in order and
/// a wrongly typed name fails quickly; two families and a handful of addresses is the case a
/// player has.
pub const MAX_CANDIDATES: usize = 8;

/// The port a route probe asks for: any port on a `connect` that sends nothing.
const ROUTE_PORT: u16 = 9;

/// The typable form of one address (MP-01-23): `1.2.3.4:25000` for IPv4, `[::1]:25000` and
/// `[fe80::1%3]:25000` for IPv6 - exactly what [`parse_target`] accepts.
pub fn typable(addr: SocketAddr) -> String {
    addr.to_string()
}

/// The typable form of an IPv6 address, or `None` when it is link-local and names no interface
/// (a scope of 0): a joiner could not type such an address into a working target.
pub fn typable_v6(addr: SocketAddrV6) -> Option<String> {
    if addr.ip().is_unicast_link_local() && addr.scope_id() == 0 {
        return None;
    }
    Some(SocketAddr::V6(addr).to_string())
}

/// Every address a joiner on this LAN can type for a listener on `port`: the routed address of
/// each family, then every interface's link-local IPv6 address with its scope (the lowest
/// interface index first, so a machine's primary adapter leads). IPv4 comes first, IPv6 next,
/// both when both exist; a family the machine has no route or address for contributes nothing.
pub fn host_addresses(port: u16) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(v4) = routed_v4() {
        if !v4.is_unspecified() && !v4.is_loopback() {
            out.push(typable(SocketAddr::new(IpAddr::V4(v4), port)));
        }
    }
    if let Some(v6) = routed_v6() {
        if !v6.is_loopback() {
            if let Some(line) = typable_v6(SocketAddrV6::new(v6, port, 0, 0)) {
                out.push(line);
            }
        }
    }
    for addr in link_local_v6() {
        let with_port = SocketAddrV6::new(*addr.ip(), port, addr.flowinfo(), addr.scope_id());
        if let Some(line) = typable_v6(with_port) {
            out.push(line);
        }
    }
    out
}

/// The local IPv4 address the OS routes with (`None` when the machine has no IPv4 route).
pub fn routed_v4() -> Option<Ipv4Addr> {
    match routed(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)))? {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

/// The local IPv6 address the OS routes with (`None` when the machine has no IPv6 route).
pub fn routed_v6() -> Option<Ipv6Addr> {
    match routed(IpAddr::V6(Ipv6Addr::new(
        0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888,
    )))? {
        IpAddr::V6(ip) => Some(ip),
        IpAddr::V4(_) => None,
    }
}

/// The local address the route to `target` uses: a `connect` on a UDP socket only fixes the
/// local endpoint (nothing is sent). The real address is returned - an IPv6 route is not
/// reported as `0.0.0.0` (MP-01-23).
pub fn routed(target: IpAddr) -> Option<IpAddr> {
    let any = if target.is_ipv4() {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).ok()?;
    socket.connect(SocketAddr::new(target, ROUTE_PORT)).ok()?;
    socket.local_addr().ok().map(|addr| addr.ip())
}

/// This machine's link-local IPv6 addresses, one per interface that has one, each with the
/// scope id a joiner needs: the source address the all-nodes group is reached with on that
/// interface. Linux and Windows both report an empty `local_addr` scope, so the probed scope is
/// kept when the socket names none.
pub fn link_local_v6() -> Vec<SocketAddrV6> {
    let mut out: Vec<SocketAddrV6> = Vec::new();
    for scope in 1..=MAX_SCOPE_ID {
        let Ok(socket) = UdpSocket::bind(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0))
        else {
            continue;
        };
        let group = SocketAddr::V6(SocketAddrV6::new(crate::mcast::GROUP, ROUTE_PORT, 0, scope));
        if socket.connect(group).is_err() {
            continue;
        }
        let Ok(local) = socket.local_addr() else {
            continue;
        };
        let SocketAddr::V6(mut addr) = local else {
            continue;
        };
        if !addr.ip().is_unicast_link_local() {
            continue;
        }
        if addr.scope_id() == 0 {
            addr.set_scope_id(scope);
        }
        if !out.iter().any(|known| known == &addr) {
            out.push(addr);
        }
    }
    out.sort_by_key(|addr| (addr.scope_id(), *addr.ip()));
    out
}

/// Parse what a player typed into the Join field into the addresses a join tries, in order
/// (MP-01-23). `default_port` is the lobby's port for a target that names none.
pub fn parse_target(text: &str, default_port: u16) -> R<Vec<SocketAddr>> {
    let text = text.trim();
    if text.is_empty() {
        return Err(schema(
            "an empty address: type 1.2.3.4, [::1]:25000 or a host name",
        ));
    }
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        // A bracketed IPv6 address, with an optional scope and an optional port.
        let Some((inner, tail)) = rest.split_once(']') else {
            return Err(schema(format!("'{text}': the '[' has no ']'")));
        };
        let port = if tail.is_empty() {
            default_port
        } else {
            let Some(number) = tail.strip_prefix(':') else {
                return Err(schema(format!("'{text}': ']' is followed by '{tail}'")));
            };
            parse_port(text, number)?
        };
        (inner, port)
    } else if text.matches(':').count() == 1 {
        // `host:port` (a name or an IPv4 address); a bare IPv6 address has more colons.
        let Some((host, number)) = text.rsplit_once(':') else {
            return Err(schema(format!("'{text}': no port after ':'")));
        };
        (host, parse_port(text, number)?)
    } else {
        // No colon (a name or an IPv4 address) or several (a bare IPv6 address): the
        // listener's default port.
        (text, default_port)
    };
    let addrs = match resolve_host(host, port) {
        Ok(addrs) => addrs,
        // A bare run of colons that is no IPv6 address reads as "address and port" to a
        // player: say how to write it (MP-01-23).
        Err(e) if text.matches(':').count() > 1 => {
            return Err(schema(format!(
                "{e} (an IPv6 address with a port goes in brackets, [addr]:port)"
            )))
        }
        Err(e) => return Err(e),
    };
    if addrs.is_empty() {
        return Err(schema(format!("'{host}' names no address")));
    }
    Ok(addrs)
}

/// The join's order (MP-01-23): IPv6 addresses first, then IPv4, each family in its own
/// address order - the resolver's answer order cannot decide which address a join tries
/// first. Duplicates go and the list is bounded by [`MAX_CANDIDATES`].
pub fn sort_candidates(addrs: &mut Vec<SocketAddr>) {
    addrs.sort_by_key(|addr| (addr.is_ipv4(), *addr));
    addrs.dedup();
    addrs.truncate(MAX_CANDIDATES);
}

fn parse_port(text: &str, number: &str) -> R<u16> {
    number
        .parse::<u16>()
        .map_err(|_| schema(format!("'{text}': '{number}' is not a port (0 to 65535)")))
}

fn resolve_host(host: &str, port: u16) -> R<Vec<SocketAddr>> {
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return Ok(vec![SocketAddr::new(IpAddr::V4(v4), port)]);
    }
    if let Some(v6) = parse_v6(host, port)? {
        return Ok(vec![v6]);
    }
    let mut addrs: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
        .map_err(|e| schema(format!("'{host}' names no address ({e})")))?
        .collect();
    sort_candidates(&mut addrs);
    Ok(addrs)
}

fn parse_v6(host: &str, port: u16) -> R<Option<SocketAddr>> {
    let (addr, scope) = match host.split_once('%') {
        Some((addr, scope)) => match scope.parse::<u32>() {
            Ok(scope) => (addr, Some(scope)),
            Err(_) => {
                return Err(schema(format!(
                    "'{scope}' is not an interface index (the part after '%')"
                )))
            }
        },
        None => (host, None),
    };
    let Ok(ip) = addr.parse::<Ipv6Addr>() else {
        return Ok(None);
    };
    let scope = scope.unwrap_or(0);
    if ip.is_unicast_link_local() && scope == 0 {
        return Err(schema(format!(
            "'{host}' is a link-local address: type its interface scope too, e.g. [fe80::1%3]:{port}"
        )));
    }
    Ok(Some(SocketAddr::V6(SocketAddrV6::new(ip, port, 0, scope))))
}

fn schema(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Option<SocketAddr> {
        parse_target(text, 25_000)
            .ok()
            .and_then(|list| list.first().copied())
    }

    /// Every form a player types lands on the address it names (MP-01-23).
    #[test]
    fn a_typed_target_takes_both_families_and_their_ports() {
        assert_eq!(one("1.2.3.4"), "1.2.3.4:25000".parse().ok());
        assert_eq!(one("1.2.3.4:25001"), "1.2.3.4:25001".parse().ok());
        assert_eq!(one("::1"), "[::1]:25000".parse().ok());
        assert_eq!(one("[::1]"), "[::1]:25000".parse().ok());
        assert_eq!(one("[::1]:25002"), "[::1]:25002".parse().ok());
        // A bare address with several colons is an address, never a port: `::1:2500` is a
        // valid IPv6 address and takes the lobby's port; the port goes in brackets.
        assert_eq!(one(" ::1:2500 ").map(|addr| addr.port()), Some(25_000));
        assert_eq!(one("[fe80::1%3]:25003"), "[fe80::1%3]:25003".parse().ok());
        assert_eq!(one("fe80::1%3"), "[fe80::1%3]:25000".parse().ok());
        // Wrong text is refused with a reason, never a panic.
        assert!(parse_target("", 25_000).is_err());
        assert!(parse_target("[::1", 25_000).is_err());
        assert!(parse_target("[::1]x", 25_000).is_err());
        assert!(parse_target("1.2.3.4:notaport", 25_000).is_err());
        assert!(parse_target("1.2.3.4:70000", 25_000).is_err());
        // A port stuck onto a bare IPv6 address that is no address: the message says to
        // bracket the address.
        assert!(parse_target("::1:25002", 25_000)
            .map_err(|e| e.to_string())
            .is_err_and(|text| text.contains("brackets")));
        // A link-local IPv6 address without its scope names no interface.
        assert!(parse_target("fe80::1", 25_000).is_err());
        assert!(parse_target("fe80::1%eth0", 25_000).is_err());
    }

    /// A name resolves to both families, IPv6 first, and the join's order is the same every
    /// time whatever order the resolver answered in.
    #[test]
    fn a_name_tries_ipv6_first_then_ipv4_in_address_order() {
        let Ok(list) = parse_target("localhost", 25_000) else {
            return; // a machine with no hosts entry at all
        };
        assert!(
            !list.is_empty(),
            "localhost resolves to at least one address"
        );
        assert!(
            list.iter().all(|addr| addr.port() == 25_000),
            "the default port is the lobby's"
        );
        let first_v4 = list.iter().position(SocketAddr::is_ipv4);
        let last_v6 = list.iter().rposition(SocketAddr::is_ipv6);
        if let (Some(v4), Some(v6)) = (first_v4, last_v6) {
            assert!(v6 < v4, "every IPv6 address is tried before IPv4: {list:?}");
        }
        // Sorting the same set in any order gives the same list.
        let mut shuffled = list.clone();
        shuffled.reverse();
        sort_candidates(&mut shuffled);
        assert_eq!(shuffled, list);
    }

    /// The typable form round-trips through the parser, bracketed IPv6 included (MP-01-23).
    #[test]
    fn a_typed_address_round_trips_through_its_printed_form() {
        for text in [
            "192.168.178.20:25000",
            "[::1]:25000",
            "[fe80::c9cb:7e94:9a10:f8b%2]:25000",
        ] {
            let Some(addr) = text.parse::<SocketAddr>().ok() else {
                continue;
            };
            let printed = typable(addr);
            assert_eq!(printed, text, "the printed form is the typed form");
            assert_eq!(one(&printed), Some(addr), "and it parses back");
        }
    }

    /// A link-local address without a scope is not shown: no joiner could type it (MP-01-23).
    #[test]
    fn a_link_local_address_without_a_scope_is_not_typable() {
        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1);
        let without = SocketAddrV6::new(link_local, 25000, 0, 0);
        assert_eq!(typable_v6(without), None);
        let with = SocketAddrV6::new(link_local, 25000, 0, 2);
        assert_eq!(typable_v6(with).as_deref(), Some("[fe80::1%2]:25000"));
    }

    /// A host with both families shows both, each in the form a joiner types (MP-01-23).
    #[test]
    fn the_host_shows_both_families_in_a_typable_form() {
        let lines = host_addresses(25_000);
        for line in &lines {
            let parsed = parse_target(line, 25_000);
            assert!(parsed.is_ok(), "a shown address is a typable one: {line}");
            assert!(
                line.ends_with(":25000"),
                "the shown address carries the lobby's port: {line}"
            );
            if line.starts_with('[') {
                assert!(line.contains("]:25000"), "IPv6 is bracketed: {line}");
            }
        }
        // The sweep finds the machine's own interfaces when it has IPv6 at all; a machine
        // with IPv4 shows at least its routed address unless it is loopback-only.
        if routed_v4().is_some_and(|ip| !ip.is_loopback()) {
            assert!(lines.iter().any(|l| !l.starts_with('[')), "{lines:?}");
        }
    }
}

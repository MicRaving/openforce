// SPDX-License-Identifier: GPL-3.0-or-later
//! NAT-PMP and PCP (RFC 6886, RFC 6887): the second rung of internet play's port ladder
//! (`docs/spec/MP-01.md`, MP-01-18). The owner's router is a case in point (lane upnp19,
//! measured 2026-11-24): it answers UPnP's SSDP and `GetExternalIPAddress`, but refuses
//! `AddPortMapping`; the same box answers PCP on the same port (5351) and refuses *that* with
//! `NOT_AUTHORIZED` too - two protocols, one switch, and the slow UPnP discovery can be
//! replaced by two datagrams where a gateway speaks these.
//!
//! What each protocol gives:
//!
//! * **NAT-PMP** (RFC 6886, version 0): `0.0.0.0:5351`-style UDP requests to the gateway's
//!   port 5351 - opcode 0 asks the public address, opcode 1 maps a UDP port with a lease.
//!   Two-byte requests and 8/12/16-byte answers; no HTTP, no XML, no SSDP.
//! * **PCP** (RFC 6887, version 2): the same port, a fixed 24-byte header plus the MAP
//!   opcode's 16 bytes, a 96-bit mapping nonce and a lease the client renews. A gateway that
//!   speaks PCP answers the NAT-PMP requests too (the owner's FRITZ!Box does, in PCP's own
//!   format), so the two are read by one decoder.
//!
//! Both are read by bounded byte parsing (no allocation from a count in the datagram) and
//! proven against recorded answers in `sf-net/tests/nat.rs`.

use std::io::ErrorKind as IoErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use sf_core::error::{Error, ErrorKind, R};

/// The port both protocols answer on.
pub const PORT: u16 = 5351;

/// The most bytes an answer may carry.
pub const MAX_REPLY: usize = 128;

/// The longest lease a caller should ask for (RFC 6886's guidance; PCP is the same).
pub const DEFAULT_LIFETIME: u32 = 7_200;

/// The protocol number of UDP in PCP's MAP opcode (IANA).
pub const PROTO_UDP: u8 = 17;

/// A refusal or a malformed answer, with the protocol's own result code when it gave one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The version byte of the answer (0 NAT-PMP, 2 PCP).
    pub version: u8,
    /// The result code (0 is success; the RFC's table in [`result_text`]).
    pub code: u8,
}

impl Refusal {
    /// The line a player reads.
    pub fn text(self) -> String {
        let known = result_text(self.code);
        if known.is_empty() {
            format!("the router answered result code {}", self.code)
        } else {
            format!("{known} ({})", self.code)
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

impl From<Refusal> for Error {
    fn from(r: Refusal) -> Error {
        Error::new(ErrorKind::Io).context(r.text())
    }
}

/// The RFC's result codes (NAT-PMP's are the first five; PCP's table is the longer one), in
/// a player's words.
pub fn result_text(code: u8) -> &'static str {
    match code {
        0 => "success",
        1 => "the router does not know this protocol version",
        2 => {
            "the router does not allow applications to open ports - its port sharing is off \
             (the router's UPnP/PCP setting)"
        }
        3 => "the router rejected the request as malformed",
        4 => "the router does not support this request",
        5 => "the router does not support this option",
        6 => "the router rejected the request's option",
        7 => "the router could not reach its own network",
        8 => "the router is out of resources",
        9 => "the router does not support this protocol",
        10 => "the router's per-user limit is used up",
        11 => "the router cannot provide a mapping for this port",
        12 => "the router and this machine disagree about the address",
        13 => "the router has too many remote peers",
        _ => "",
    }
}

/// A NAT-PMP public-address request (version 0, opcode 0).
pub fn public_request() -> [u8; 2] {
    [0, 0]
}

/// A NAT-PMP UDP map request (version 0, opcode 1): internal port, suggested external port,
/// lease in seconds.
pub fn map_request(internal: u16, suggested: u16, lifetime: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[1] = 1;
    out[4..6].copy_from_slice(&internal.to_be_bytes());
    out[6..8].copy_from_slice(&suggested.to_be_bytes());
    out[8..12].copy_from_slice(&lifetime.to_be_bytes());
    out
}

/// A PCP MAP request (version 2, R=0, opcode 1): a 120 s lease, the client address left to
/// the server (0.0.0.0), the 96-bit mapping nonce, UDP, internal port, suggested port.
pub fn pcp_map_request(nonce: &[u8; 12], internal: u16, suggested: u16, lifetime: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.push(2);
    out.push(1);
    out.push(0); // reserved
    out.push(0); // result code (a request asks; only answers name one)
    out.extend_from_slice(&lifetime.to_be_bytes());
    // The client IP: all zeroes asks the server to use the request's source address.
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(nonce);
    out.push(PROTO_UDP);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&internal.to_be_bytes());
    out.extend_from_slice(&suggested.to_be_bytes());
    out
}

/// What a public-address answer says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Public {
    /// The router's internet address.
    pub address: Ipv4Addr,
    /// The router's seconds-since-boot (the epoch a lease is counted from).
    pub epoch: u32,
}

/// What a map answer says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapped {
    /// The internal port the router forwards to.
    pub internal: u16,
    /// The external port the router forwards (it may differ from the suggested one).
    pub external: u16,
    /// The lease granted, in seconds.
    pub lifetime: u32,
}

/// Read a NAT-PMP/PCP public-address answer. Accepts the NAT-PMP layout (12 bytes: version,
/// opcode, result, epoch, address) and a PCP refusal (the result code in byte 3).
pub fn parse_public(reply: &[u8]) -> Result<Public, Refusal> {
    let version = reply.first().copied().unwrap_or(0);
    if reply.len() >= 8 && reply.get(1).copied().unwrap_or(0) & 0x80 != 0 {
        let code = if version == 2 {
            reply.get(3).copied().unwrap_or(0)
        } else {
            u16::from_be_bytes(
                reply
                    .get(2..4)
                    .and_then(|s| s.try_into().ok())
                    .unwrap_or([0, 0]),
            ) as u8
        };
        if code != 0 {
            return Err(Refusal { version, code });
        }
    }
    // The NAT-PMP layout puts the epoch at 4..8 and the address at 8..12; a PCP gateway
    // answers in PCP's own format (24-byte header, 12 reserved, then the 16-byte address),
    // where the address's IPv4-mapped tail is at 36..40.
    let (epoch_at, addr_at) = if version == 2 { (8, 36) } else { (4, 8) };
    let (Some(epoch), Some(addr)) = (
        reply
            .get(epoch_at..epoch_at + 4)
            .and_then(|s| s.try_into().ok()),
        reply
            .get(addr_at..addr_at + 4)
            .and_then(|s| s.try_into().ok()),
    ) else {
        return Err(Refusal { version, code: 3 });
    };
    Ok(Public {
        address: Ipv4Addr::from(u32::from_be_bytes(addr)),
        epoch: u32::from_be_bytes(epoch),
    })
}

/// Read a NAT-PMP map answer (12 bytes: version, opcode, result, epoch, internal port,
/// external port).
pub fn parse_map(reply: &[u8]) -> Result<Mapped, Refusal> {
    let version = reply.first().copied().unwrap_or(0);
    let code = u16::from_be_bytes(
        reply
            .get(2..4)
            .and_then(|s| s.try_into().ok())
            .unwrap_or([0, 0]),
    ) as u8;
    if code != 0 {
        return Err(Refusal { version, code });
    }
    let (Some(internal), Some(external)) = (
        reply.get(8..10).and_then(|s| s.try_into().ok()),
        reply.get(10..12).and_then(|s| s.try_into().ok()),
    ) else {
        return Err(Refusal { version, code: 3 });
    };
    Ok(Mapped {
        internal: u16::from_be_bytes(internal),
        external: u16::from_be_bytes(external),
        lifetime: 0,
    })
}

/// Read a PCP MAP answer: version, R+opcode, reserved, result, lifetime, epoch, 12 reserved
/// bytes, then the MAP body (nonce, protocol, reserved, internal port, external port). The
/// nonce must be the one asked with.
pub fn parse_pcp_map(reply: &[u8], nonce: &[u8; 12]) -> Result<Mapped, Refusal> {
    let version = reply.first().copied().unwrap_or(0);
    let opcode = reply.get(1).copied().unwrap_or(0);
    if version != 2 || opcode != 0x81 {
        return Err(Refusal { version, code: 3 });
    }
    let code = reply.get(3).copied().unwrap_or(0);
    if code != 0 {
        return Err(Refusal { version, code });
    }
    let Some(lifetime) = reply.get(4..8).and_then(|s| s.try_into().ok()) else {
        return Err(Refusal { version, code: 3 });
    };
    let body = reply.get(24..);
    let Some(body) = body.filter(|b| b.len() >= 16) else {
        return Err(Refusal { version, code: 3 });
    };
    if body.get(0..12) != Some(nonce.as_slice()) {
        return Err(Refusal { version, code: 3 });
    }
    // After the nonce: the protocol byte, three reserved, then the two ports.
    let (Some(internal), Some(external)) = (
        body.get(16..18).and_then(|s| s.try_into().ok()),
        body.get(18..20).and_then(|s| s.try_into().ok()),
    ) else {
        return Err(Refusal { version, code: 3 });
    };
    Ok(Mapped {
        internal: u16::from_be_bytes(internal),
        external: u16::from_be_bytes(external),
        lifetime: u32::from_be_bytes(lifetime),
    })
}

/// Send `request` to the gateway's protocol port and read one answer, up to `ms`.
fn exchange(gateway: Ipv4Addr, port: u16, request: &[u8], ms: u64) -> R<Vec<u8>> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the PCP socket: {e}")))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(ms.max(100))))
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the PCP timeout: {e}")))?;
    let target = SocketAddr::new(std::net::IpAddr::V4(gateway), port);
    socket
        .send_to(request, target)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the request to {target}: {e}")))?;
    let deadline = Instant::now() + Duration::from_millis(ms.max(100));
    let mut buf = [0u8; MAX_REPLY];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, from)) => {
                if from.ip() != std::net::IpAddr::V4(gateway) {
                    continue;
                }
                return Ok(buf.get(..len).unwrap_or(&[]).to_vec());
            }
            Err(ref e)
                if e.kind() == IoErrorKind::WouldBlock
                    || e.kind() == IoErrorKind::TimedOut
                    || e.kind() == IoErrorKind::ConnectionReset => {}
            Err(e) => return Err(Error::new(ErrorKind::Io).context(format!("the PCP read: {e}"))),
        }
    }
    Err(Error::new(ErrorKind::Io).context(format!(
        "the router at {gateway} did not answer on UDP {port}"
    )))
}

/// Ask the gateway what the internet sees as this machine's address (NAT-PMP opcode 0).
pub fn gateway_public(gateway: Ipv4Addr, ms: u64) -> R<Result<Public, Refusal>> {
    gateway_public_on(gateway, PORT, ms)
}

/// [`gateway_public`] against an explicit protocol port (the harness's loopback gateway).
pub fn gateway_public_on(gateway: Ipv4Addr, port: u16, ms: u64) -> R<Result<Public, Refusal>> {
    let reply = exchange(gateway, port, &public_request(), ms)?;
    Ok(parse_public(&reply))
}

/// Ask the gateway for a UDP mapping (NAT-PMP opcode 1).
pub fn map_udp(
    gateway: Ipv4Addr,
    internal: u16,
    ms: u64,
    lifetime: u32,
) -> R<Result<Mapped, Refusal>> {
    map_udp_on(gateway, PORT, internal, ms, lifetime)
}

/// [`map_udp`] against an explicit protocol port (the harness's loopback gateway).
pub fn map_udp_on(
    gateway: Ipv4Addr,
    port: u16,
    internal: u16,
    ms: u64,
    lifetime: u32,
) -> R<Result<Mapped, Refusal>> {
    let reply = exchange(
        gateway,
        port,
        &map_request(internal, internal, lifetime),
        ms,
    )?;
    Ok(parse_map(&reply))
}

/// Ask the gateway for a UDP mapping with PCP's MAP opcode.
pub fn map_udp_pcp(
    gateway: Ipv4Addr,
    internal: u16,
    ms: u64,
    lifetime: u32,
    nonce: &[u8; 12],
) -> R<Result<Mapped, Refusal>> {
    map_udp_pcp_on(gateway, PORT, internal, ms, lifetime, nonce)
}

/// [`map_udp_pcp`] against an explicit protocol port (the harness's loopback gateway).
pub fn map_udp_pcp_on(
    gateway: Ipv4Addr,
    port: u16,
    internal: u16,
    ms: u64,
    lifetime: u32,
    nonce: &[u8; 12],
) -> R<Result<Mapped, Refusal>> {
    let reply = exchange(
        gateway,
        port,
        &pcp_map_request(nonce, internal, internal, lifetime),
        ms,
    )?;
    Ok(parse_pcp_map(&reply, nonce))
}

/// A mapping nonce for PCP (RFC 6887: unique per mapping; ours is derived from the port and
/// the clock so a second run never reuses one).
pub fn mapping_nonce(port: u16, seed: u64) -> [u8; 12] {
    let mut state = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(u64::from(port))
        .max(1);
    let mut out = [0u8; 12];
    for (i, slot) in out.iter_mut().enumerate() {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        *slot = if i == 0 { b'O' } else { (state >> 33) as u8 };
    }
    out
}

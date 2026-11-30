// SPDX-License-Identifier: GPL-3.0-or-later
//! STUN (RFC 5389, brief phase P3, owner decision: internet play in v1): the Binding
//! request/response against a public STUN server, whose XOR-MAPPED-ADDRESS tells a peer
//! what the internet sees as its address - the number the join code carries. The engine's
//! own LAN NAT traversal was DirectPlay's NAT resolver (A.1 of the assessment:
//! `CLSID_DirectPlay8NATResolver`); ours speaks the RFC instead, to the same purpose.
//!
//! std only: one UDP socket, one request, the attributes read by bounds-checked slices. The
//! public servers need no account (the defaults are Google's public STUN endpoints; the
//! owner may name others in `Net.StunServers`). A symmetric NAT's binding differs per
//! destination, so a mapped address taken against the STUN server is not the address a peer
//! would see - `punch` says so when its probes come back from nowhere.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use sf_core::error::{Error, ErrorKind, R};

/// The RFC 5389 magic cookie every transaction carries.
pub const MAGIC_COOKIE: u32 = 0x2112_A442;

/// The message types this module speaks.
pub const BINDING_REQUEST: u16 = 0x0001;
pub const BINDING_RESPONSE: u16 = 0x0101;

/// The attributes read.
pub const ATTR_XOR_MAPPED: u16 = 0x0020;
pub const ATTR_MAPPED: u16 = 0x0001;

/// The most bytes one response may carry (a Binding response is a few hundred).
pub const MAX_RESPONSE: usize = 2048;

/// What the server answered, or why it did not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StunError {
    /// Fewer bytes than the 20-byte header, or a payload cut short.
    TooShort,
    /// Not a Binding response (the type or the cookie differ).
    NotABindingResponse,
    /// The transaction id is not the one we sent.
    WrongTransaction,
    /// No XOR-MAPPED-ADDRESS and no MAPPED-ADDRESS in the response.
    NoAddress,
}

impl std::fmt::Display for StunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StunError::TooShort => f.write_str("the STUN response is shorter than its header"),
            StunError::NotABindingResponse => f.write_str("not a STUN binding response"),
            StunError::WrongTransaction => f.write_str("a STUN response for another transaction"),
            StunError::NoAddress => f.write_str("the STUN response names no address"),
        }
    }
}

impl From<StunError> for Error {
    fn from(e: StunError) -> Error {
        Error::new(ErrorKind::Parse).context(e.to_string())
    }
}

/// Whether a datagram is a STUN message (RFC 5389 section 6: the two top bits zero and the
/// magic cookie at bytes 4..8). Our own frames start with a kind byte and a length, never
/// with the cookie at that offset, so the session socket tells the two apart.
pub fn is_stun(bytes: &[u8]) -> bool {
    let (Some(first), Some(cookie)) = (bytes.first(), bytes.get(4..8)) else {
        return false;
    };
    bytes.len() >= 20 && first & 0xC0 == 0 && cookie == MAGIC_COOKIE.to_be_bytes()
}

/// A fresh 12-byte transaction id (RFC 5389 section 6: cryptographically random; the
/// harness's xorshift is enough to make two requests differ).
pub fn transaction_id(seed: u64) -> [u8; 12] {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).max(1);
    let mut out = [0u8; 12];
    for slot in out.iter_mut() {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        *slot = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u8;
    }
    out
}

/// The Binding request's 20 bytes: type, zero length, the cookie, the id.
pub fn binding_request(tid: &[u8; 12]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    out.extend_from_slice(tid);
    out
}

/// Parse a Binding response: the XOR-MAPPED-ADDRESS first, the plain MAPPED-ADDRESS when the
/// server sent only that. Everything else in the response is skipped by its own length.
/// Both families are read (MP-01-23): family 1 is a 4-byte address, family 2 a 16-byte one
/// whose XOR mask is the magic cookie followed by the transaction id (RFC 5389 section 15.2).
pub fn parse_binding_response(bytes: &[u8], tid: &[u8; 12]) -> Result<SocketAddr, StunError> {
    if bytes.len() < 20 {
        return Err(StunError::TooShort);
    }
    let kind = u16::from_be_bytes(
        bytes
            .get(0..2)
            .and_then(|s| s.try_into().ok())
            .ok_or(StunError::TooShort)?,
    );
    let cookie = u32::from_be_bytes(
        bytes
            .get(4..8)
            .and_then(|s| s.try_into().ok())
            .ok_or(StunError::TooShort)?,
    );
    if kind != BINDING_RESPONSE || cookie != MAGIC_COOKIE {
        return Err(StunError::NotABindingResponse);
    }
    let Some(echo) = bytes.get(8..20) else {
        return Err(StunError::TooShort);
    };
    if echo != tid {
        return Err(StunError::WrongTransaction);
    }
    let len = usize::from(u16::from_be_bytes(
        bytes
            .get(2..4)
            .and_then(|s| s.try_into().ok())
            .ok_or(StunError::TooShort)?,
    ));
    if len > bytes.len() - 20 {
        return Err(StunError::TooShort);
    }
    let mut at = 20usize;
    let mut found = None;
    while at + 4 <= 20 + len {
        let attr = u16::from_be_bytes(
            bytes
                .get(at..at + 2)
                .and_then(|s| s.try_into().ok())
                .ok_or(StunError::TooShort)?,
        );
        let size = usize::from(u16::from_be_bytes(
            bytes
                .get(at + 2..at + 4)
                .and_then(|s| s.try_into().ok())
                .ok_or(StunError::TooShort)?,
        ));
        let body = bytes
            .get(at + 4..at + 4 + size)
            .ok_or(StunError::TooShort)?;
        if attr == ATTR_XOR_MAPPED {
            if let Some(addr) = attribute_address(body, tid, true) {
                found = Some(addr);
            }
        } else if attr == ATTR_MAPPED {
            if let Some(addr) = attribute_address(body, tid, false) {
                found = Some(addr);
            }
        }
        // Attributes pad to 4 bytes.
        at += 4 + size.div_ceil(4) * 4;
    }
    found.ok_or(StunError::NoAddress)
}

/// One MAPPED-ADDRESS / XOR-MAPPED-ADDRESS body: reserved byte, family, port, address. The
/// port is XORed with the cookie's high half and the address with the cookie (IPv4) or with
/// the cookie followed by the transaction id (IPv6) when `xor` is set.
fn attribute_address(body: &[u8], tid: &[u8; 12], xor: bool) -> Option<SocketAddr> {
    let family = body.get(1).copied()?;
    let raw_port = u16::from_be_bytes(body.get(2..4)?.try_into().ok()?);
    let port = if xor {
        raw_port ^ u16::try_from(MAGIC_COOKIE >> 16).ok()?
    } else {
        raw_port
    };
    let cookie = MAGIC_COOKIE.to_be_bytes();
    match family {
        0x01 => {
            let raw = u32::from_be_bytes(body.get(4..8)?.try_into().ok()?);
            let ip = if xor { raw ^ MAGIC_COOKIE } else { raw };
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port))
        }
        0x02 => {
            let raw = body.get(4..20)?;
            let mut octets = [0u8; 16];
            for (i, slot) in octets.iter_mut().enumerate() {
                let mask = if i < 4 {
                    cookie.get(i).copied()?
                } else {
                    tid.get(i - 4).copied()?
                };
                *slot = *raw.get(i)? ^ mask;
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

/// Ask `server` (host:port) what the internet sees: one Binding request, up to `ms`
/// milliseconds for the answer. The socket is ephemeral; the mapped port a peer must send to
/// is the answer's port, not this socket's own. A name with both families is asked IPv6 first,
/// then IPv4 (MP-01-23); each attempt gets its own socket, because a v4 socket cannot send to
/// a v6 address.
pub fn mapped_address(server: &str, ms: u64, seed: u64) -> R<SocketAddr> {
    let tid = transaction_id(seed);
    let request = binding_request(&tid);
    let mut targets: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(server)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the STUN server {server}: {e}")))?
        .collect();
    crate::addrs::sort_candidates(&mut targets);
    if targets.is_empty() {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!("the STUN server {server} names no address")));
    }
    let mut last = None;
    for target in targets {
        let bind = if target.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = match UdpSocket::bind(bind) {
            Ok(socket) => socket,
            Err(e) => {
                last = Some(format!("the STUN socket: {e}"));
                continue;
            }
        };
        if let Err(e) = socket.set_read_timeout(Some(Duration::from_millis(200.min(ms.max(1))))) {
            last = Some(format!("the STUN timeout: {e}"));
            continue;
        }
        if let Err(e) = socket.send_to(&request, target) {
            last = Some(format!("the STUN request: {e}"));
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut buf = vec![0u8; MAX_RESPONSE];
        while Instant::now() < deadline {
            match socket.recv_from(&mut buf) {
                Ok((len, _)) => {
                    let Some(bytes) = buf.get(..len) else {
                        continue;
                    };
                    if let Ok(addr) = parse_binding_response(bytes, &tid) {
                        return Ok(addr);
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => {
                    last = Some(format!("the STUN read: {e}"));
                    break;
                }
            }
        }
    }
    Err(Error::new(ErrorKind::Io).context(format!(
        "the STUN server {server} did not answer within {ms} ms ({})",
        last.unwrap_or_else(|| "no address answered".to_string())
    )))
}

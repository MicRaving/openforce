// SPDX-License-Identifier: GPL-3.0-or-later
//! UDP hole punching without a rendezvous server (brief phase P3, owner decision: internet
//! play in v1): the host's public endpoint travels to the joiner as a short **join code**
//! the players copy between them (a chat message does it), and the joiner's answer code goes
//! back. Both then send probes at each other's mapped endpoints; the first datagrams open
//! the NATs' pinholes and the session runs over them.
//!
//! What this cannot pass: a **symmetric NAT** keeps a different mapping per destination, so
//! the endpoint the STUN server saw is not the endpoint the peer would reach. The punch
//! detects that (its probes come back from nowhere) and says so in its report - the UI's
//! line is "your router keeps a separate mapping for every destination (symmetric NAT); use
//! LAN play, or forward the port by hand and join by direct IP".

use std::net::SocketAddr;

use sf_core::error::{Error, ErrorKind, R};

/// The code's magic byte, so a mistyped string refuses with a reason instead of parsing
/// nonsense.
pub const CODE_MAGIC: u8 = 0x4F; // 'O'
/// The code's version (a changed layout bumps it).
pub const CODE_VERSION: u8 = 1;

/// The endpoints one side of the session carries: what the internet sees (STUN's
/// XOR-MAPPED-ADDRESS) and the LAN address and port the session socket is bound on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoints {
    /// The internet-side address (0.0.0.0 when STUN was not asked: LAN-only codes).
    pub external: [u8; 4],
    /// The internet-side port (0 when STUN was not asked).
    pub external_port: u16,
    /// The LAN address the session socket is bound on.
    pub local: [u8; 4],
    /// The LAN port the session socket is bound on.
    pub local_port: u16,
    /// The session's nonce (the host rolled it; the joiner echoes it back so a code from
    /// another session is refused).
    pub nonce: u32,
}

impl Endpoints {
    /// The 20-byte payload the code encodes: magic, version, the session's nonce, the
    /// internet endpoint and the LAN endpoint, both with their ports.
    fn to_bytes(self) -> [u8; 20] {
        let mut out = [0u8; 20];
        out[0] = CODE_MAGIC;
        out[1] = CODE_VERSION;
        out[2..6].copy_from_slice(&self.nonce.to_be_bytes());
        out[6..10].copy_from_slice(&self.external);
        out[10..12].copy_from_slice(&self.external_port.to_be_bytes());
        out[12..16].copy_from_slice(&self.local);
        out[16..18].copy_from_slice(&self.local_port.to_be_bytes());
        out
    }

    fn from_bytes(bytes: &[u8; 20]) -> Option<Self> {
        if bytes[0] != CODE_MAGIC || bytes[1] != CODE_VERSION {
            return None;
        }
        let nonce = u32::from_be_bytes(bytes[2..6].try_into().ok()?);
        let external = bytes[6..10].try_into().ok()?;
        let external_port = u16::from_be_bytes(bytes[10..12].try_into().ok()?);
        let local = bytes[12..16].try_into().ok()?;
        let local_port = u16::from_be_bytes(bytes[16..18].try_into().ok()?);
        Some(Endpoints {
            external,
            external_port,
            local,
            local_port,
            nonce,
        })
    }
}

/// Encode one side's endpoints as the join code the players copy (32 characters of
/// base32, no padding).
pub fn encode_code(endpoints: &Endpoints) -> String {
    let bytes = endpoints.to_bytes();
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let mut buffer = 0u64;
    let mut bits = 0u32;
    for byte in bytes {
        buffer = (buffer << 8) | u64::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let index = ((buffer >> bits) & 0x1F) as usize;
            if let Some(letter) = ALPHABET.get(index) {
                out.push(*letter as char);
            }
        }
    }
    if bits > 0 {
        let index = ((buffer << (5 - bits)) & 0x1F) as usize;
        if let Some(letter) = ALPHABET.get(index) {
            out.push(*letter as char);
        }
    }
    out
}

/// Decode a join code. A wrong length, a wrong alphabet or a wrong magic is a readable
/// error, not a parse.
pub fn decode_code(code: &str) -> R<Endpoints> {
    let code = code.trim().replace(' ', "").to_uppercase();
    if code.len() != 32 {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "a join code is 32 characters, this one is {}",
            code.len()
        )));
    }
    let mut bytes = [0u8; 20];
    let mut buffer = 0u64;
    let mut bits = 0u32;
    let mut written = 0usize;
    for c in code.chars() {
        let value = match c {
            'A'..='Z' => c as u8 - b'A',
            '2'..='7' => c as u8 - b'2' + 26,
            _ => {
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!("'{c}' is not a join-code character")))
            }
        };
        buffer = (buffer << 5) | u64::from(value);
        bits += 5;
        if bits >= 8 && written < 20 {
            bits -= 8;
            if let Some(slot) = bytes.get_mut(written) {
                *slot = ((buffer >> bits) & 0xFF) as u8;
            }
            written += 1;
        }
    }
    Endpoints::from_bytes(&bytes).ok_or_else(|| {
        Error::new(ErrorKind::Schema)
            .context("that join code is not one of ours (the magic or the version differs)")
    })
}

/// What the punch did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PunchReport {
    /// The peer's endpoint the probes went to (the internet one, then the LAN one).
    pub probes_sent: u32,
    /// Whether any probe came back (the pinhole opened).
    pub answered: bool,
}

/// The nonce a punch probe carries: the session's nonce in the high half, the probe's
/// number in the low half, so a `Pong` names the session and the probe it answers.
pub fn probe_nonce(session: u32, probe: u32) -> u64 {
    (u64::from(session) << 32) | u64::from(probe)
}

/// Whether a `Ping`/`Pong` nonce belongs to this session's punch.
pub fn is_probe_of(nonce: u64, session: u32) -> bool {
    (nonce >> 32) as u32 == session
}

/// The punch's probes: `count` datagrams to each of the peer's endpoints (the internet one
/// first, then the LAN one), so both sides' pinholes are open before the session's first
/// tick. Every datagram is a framed `Ping` of the session's own protocol (MP-01-18), so the
/// other side's decoder takes it like any other message and answers with a `Pong` - the
/// answer's sender address is the endpoint that works.
pub fn probes(endpoints: &Endpoints, count: u32) -> Vec<(std::net::SocketAddr, Vec<u8>)> {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    let mut targets = Vec::new();
    if endpoints.external_port != 0 && endpoints.external != [0, 0, 0, 0] {
        targets.push(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::from(endpoints.external)),
            endpoints.external_port,
        ));
    }
    if endpoints.local != [0, 0, 0, 0] && endpoints.local_port != 0 {
        targets.push(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::from(endpoints.local)),
            endpoints.local_port,
        ));
    }
    let mut out = Vec::new();
    for target in targets {
        for i in 0..count {
            let ping = crate::proto::Message::Ping {
                nonce: probe_nonce(endpoints.nonce, i),
            };
            if let Ok(frame) = crate::proto::encode_message(&ping) {
                out.push((target, frame));
            }
        }
    }
    out
}

/// What the two STUN answers say about the router (MP-01-18): the same mapped endpoint
/// against two servers is a cone NAT (or none), which the punch passes; two different
/// mapped ports are a **symmetric NAT**, which no punch passes without a relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NatKind {
    /// No STUN server answered: no internet path is known (LAN and direct IP still work).
    Unknown,
    /// One endpoint for every destination: the join code's address works.
    Cone,
    /// A different mapping per destination: the punch cannot pass it.
    Symmetric,
}

impl NatKind {
    /// Judge the router from the mapped endpoints two different STUN servers saw for one
    /// socket (`None` where a server did not answer).
    pub fn judge(first: Option<SocketAddr>, second: Option<SocketAddr>) -> NatKind {
        match (first, second) {
            (Some(a), Some(b)) if a == b => NatKind::Cone,
            (Some(_), Some(_)) => NatKind::Symmetric,
            // One answer is enough for a code; the kind stays unproven, and the punch's own
            // report then says whether a probe came back.
            (Some(_), None) | (None, Some(_)) => NatKind::Cone,
            (None, None) => NatKind::Unknown,
        }
    }

    /// The line the lobby shows.
    pub fn notice(self) -> &'static str {
        match self {
            NatKind::Unknown => {
                "no STUN server answered: internet play is unavailable; LAN and direct IP work"
            }
            NatKind::Cone => "your router passes the join code's hole punch",
            NatKind::Symmetric => {
                "your router keeps a separate mapping for every destination (symmetric NAT); \
                 use LAN play, or forward the port by hand and join by direct IP"
            }
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-net — the multiplayer protocol (brief phases P2-P3, assessment C.3, MULTIPLAYER.md):
//! deterministic lockstep over an own protocol. One small datagram format (`u8 kind, u16
//! len_le, payload`, little-endian), a per-player command reliability window, a session state
//! machine with the tick window and the periodic world hash, and the lobby's host/join
//! exchange - all over a [`link::Link`] (bytes in, bytes out), so the fake link of the
//! in-memory tests and the UDP socket of phase P3 are the same code path.
//!
//! The original's design is the shape, not the wire (A.6 of the assessment: wire compatibility
//! is worthless without a bit-identical sim): commands per tick, hashes every `N` ticks,
//! connect-time identity checks, the lobby's seat table. What the sim needs to agree on is in
//! `docs/spec/MP-01.md` (the world hash); what the session needs to agree on is here.
//!
//! No panics on input (`AGENTS.md` hard rule 4): every length and count is bounded before an
//! allocation, unknown bytes are refused with a reason, and the decoder is proven by a fuzz
//! test over random bytes.

pub mod addrs;
pub mod discover;
pub mod hero;
pub mod link;
pub mod lobby;
pub mod log;
pub mod mcast;
pub mod natpmp;
pub mod portmap;
pub mod proto;
pub mod punch;
pub mod rejoin;
pub mod session;
pub mod stun;
pub mod testkit;
pub mod transfer;
pub mod udp;
pub mod upnp;

pub use link::{Link, Loopback, PeerId};
pub use lobby::{Client, ClientState, Host, Setup};
pub use log::{RecvLog, SendLog};
pub use proto::{DecodeError, Message};
pub use session::{Desync, Session, HASH_EVERY, INPUT_DELAY, WINDOW};
pub use testkit::{BusLink, FakeBus, Lossy};
pub use udp::UdpLink;

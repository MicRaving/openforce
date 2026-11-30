// SPDX-License-Identifier: GPL-3.0-or-later
//! The [`Link`] trait: what a session sends datagrams through and receives them from.
//!
//! A session speaks to *players* (the peers of its seat table), not to addresses; the link
//! maps a [`PeerId`] onto whatever the transport knows - a loopback slot in the fake link of
//! the in-memory tests, a `SocketAddr` on UDP (phase P3). Every datagram is the complete
//! frame (`proto::encode`'s bytes): the link adds nothing and strips nothing, so the chaos
//! shim of `testkit` and the socket of `udp` corrupt, delay or lose whole datagrams and
//! nothing else.

/// One peer of a session. The session's own player number and every other player's are
/// `PeerId`s; the lobby assigns them (owners 1..n to the open seats in seat order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId(pub u16);

/// The transport a session pumps datagrams through. `send` is fire and forget (the
/// reliability lives in the command log, `log.rs`); `recv` hands back what arrived, oldest
/// first, as whole datagrams with the peer they came from.
pub trait Link {
    /// Send one datagram to `to`.
    fn send(&mut self, to: PeerId, datagram: &[u8]);

    /// The next datagram that has arrived, if one has. A link that cannot read without
    /// blocking returns `None`.
    fn recv(&mut self) -> Option<(PeerId, Vec<u8>)>;

    /// How many datagrams went out (the report's counters; a default of none).
    fn sent(&self) -> u64 {
        0
    }

    /// How many datagrams arrived (the report's counters; a default of none).
    fn delivered(&self) -> u64 {
        0
    }
}

/// A link that swallows nothing and delivers everything in send order: the harness's
/// baseline and the unit tests' loopback.
#[derive(Default)]
pub struct Loopback {
    pub inflight: std::collections::VecDeque<(PeerId, Vec<u8>)>,
    pub sent: u64,
}

impl Loopback {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Link for Loopback {
    fn send(&mut self, to: PeerId, datagram: &[u8]) {
        self.sent += 1;
        self.inflight.push_back((to, datagram.to_vec()));
    }

    fn recv(&mut self) -> Option<(PeerId, Vec<u8>)> {
        self.inflight.pop_front()
    }

    fn sent(&self) -> u64 {
        self.sent
    }

    fn delivered(&self) -> u64 {
        self.sent - u64::try_from(self.inflight.len()).unwrap_or(u64::MAX)
    }
}

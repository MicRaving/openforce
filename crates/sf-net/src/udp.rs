// SPDX-License-Identifier: GPL-3.0-or-later
//! The UDP transport (brief phase P3, assessment C.3/C.5 L4): the session's datagrams straight
//! onto the wire. The socket is non-blocking (a pump reads what has arrived and returns);
//! peers are registered by [`PeerId`] -> `SocketAddr`, and a datagram from an address no peer
//! holds is *kept*, not dropped - that is how a `Discover` of the lobby reaches the host's
//! answer path ([`UdpLink::take_visitors`]) without any session knowing the visitor yet.
//!
//! MP-01-23, the address family: a listener is opened on IPv6 first ([`UdpLink::listen`]). On
//! Windows the IPv6 socket is v6-only, so a second socket on the same port carries IPv4; where
//! the OS binds IPv4 on the IPv6 socket (Linux), that one socket serves both and a v4 peer
//! arrives in its v4-mapped form. Either way a peer of either family reaches the same link, and
//! a send picks the socket the peer's family needs ([`UdpLink::route_target`]). The plain
//! [`UdpLink::bind`] keeps one socket of the family the address names (tests, a direct bind).
//!
//! The first bind prompts Windows' firewall; the notice a lobby shows names the port and the
//! rule ([`UdpLink::bind_notice`]), so a refused prompt reads as "no games found", not as
//! "the game is broken" (assessment C.6, "Windows firewall").

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};

use sf_core::error::{Error, ErrorKind, R};

use crate::link::{Link, PeerId};
use crate::proto::MAX_PAYLOAD;

/// One session's UDP endpoint.
pub struct UdpLink {
    /// The listener's sockets, IPv6 first: two on a platform whose IPv6 socket is v6-only
    /// (Windows), one dual-stack socket where the OS serves IPv4 through it (Linux), one when
    /// the machine has a single family (MP-01-23). [`UdpLink::bind`] makes a one-socket link.
    sockets: Vec<UdpSocket>,
    /// Each socket's bound address, in `sockets` order (the port is the session's).
    addrs: Vec<SocketAddr>,
    /// The interface indexes the discovery group was joined on (empty when the machine has no
    /// IPv6 or the platform refuses the call); the host's half of IPv6 LAN discovery.
    multicast: Vec<u32>,
    /// The peers this session sends to, by player number.
    peers: BTreeMap<u16, SocketAddr>,
    /// The player number each known address belongs to (the reverse of `peers`; a datagram
    /// from an unknown address goes to [`UdpLink::take_visitors`]).
    by_addr: BTreeMap<SocketAddr, u16>,
    /// Whole datagrams from addresses no peer holds (the lobby's discovery visitors), at
    /// most [`MAX_VISITORS`] - a flood of strangers drops the newest, never grows memory.
    visitors: Vec<(SocketAddr, Vec<u8>)>,
    /// Peers' datagrams read while waiting for a STUN answer on the session socket; `recv`
    /// hands them out first, so a STUN query never loses a session message.
    pending: std::collections::VecDeque<(PeerId, Vec<u8>)>,
    /// The relay (MP-01-22): this player's own number, the peer a datagram for an unknown
    /// peer goes through, and whether this link forwards other peers' relayed datagrams.
    me: Option<u16>,
    via: Option<u16>,
    forwards: bool,
    relayed: u64,
    sent: u64,
    delivered: u64,
    refused: u64,
}

impl UdpLink {
    /// Bind `addr` on one socket of the family it names (a UDP socket per session; port 0 asks
    /// the OS for a free one - the lobby's own socket binds `Net.Port`, the discovery probe's
    /// is ephemeral).
    pub fn bind(addr: SocketAddr) -> R<Self> {
        let (socket, _port) = Self::bind_one(addr)?;
        let local = socket.local_addr().map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("bind {addr}: the local address: {e}"))
        })?;
        Self::from_sockets(vec![(socket, local)])
    }

    /// The lane's listener (MP-01-23): IPv6 and IPv4 from the same port. On Windows the two
    /// families are two sockets on one port (its IPv6 socket is v6-only); where the OS binds
    /// IPv4 through the IPv6 socket the second bind says the port is taken and the one socket
    /// serves both. A machine without IPv6 gets the IPv4 socket alone; one without IPv4 (rare)
    /// gets the IPv6 socket alone.
    pub fn listen(port: u16) -> R<Self> {
        if let Ok((v6, local)) =
            Self::bind_one(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port))
        {
            // The host's half of IPv6 LAN discovery (MP-01-23): a socket bound to `[::]` sees a
            // datagram addressed to the group only after joining it on the interface, which
            // `std` does not offer (`mcast::join` is the one setsockopt). An index with no
            // interface fails and is skipped; the IPv4 broadcast does not need this.
            let mut scopes = Vec::new();
            for ifindex in 1..=crate::addrs::MAX_SCOPE_ID {
                if crate::mcast::join(&v6, crate::mcast::GROUP, ifindex).is_ok() {
                    scopes.push(ifindex);
                }
            }
            let mut sockets = vec![(v6, local)];
            if let Ok((v4, v4_local)) = Self::bind_one(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                local.port(),
            )) {
                sockets.push((v4, v4_local));
            }
            let mut link = Self::from_sockets(sockets)?;
            link.multicast = scopes;
            return Ok(link);
        }
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
        let (v4, local) = Self::bind_one(addr).map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("bind UDP {port} on IPv4 and IPv6: {e}"))
        })?;
        Self::from_sockets(vec![(v4, local)])
    }

    fn bind_one(addr: SocketAddr) -> R<(UdpSocket, SocketAddr)> {
        let socket = UdpSocket::bind(addr)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("bind {addr}: {e}")))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("non-blocking: {e}")))?;
        let local = socket
            .local_addr()
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("bind {addr}: {e}")))?;
        Ok((socket, local))
    }

    fn from_sockets(sockets: Vec<(UdpSocket, SocketAddr)>) -> R<Self> {
        let (sockets, addrs) = sockets.into_iter().unzip();
        Ok(UdpLink {
            sockets,
            addrs,
            multicast: Vec::new(),
            peers: BTreeMap::new(),
            by_addr: BTreeMap::new(),
            visitors: Vec::new(),
            pending: std::collections::VecDeque::new(),
            me: None,
            via: None,
            forwards: false,
            relayed: 0,
            sent: 0,
            delivered: 0,
            refused: 0,
        })
    }

    /// This link is player `me`'s. A host forwards the datagrams its peers address to each other
    /// (`forward`); a joiner names the host as the peer it reaches the others through (`via`):
    /// a datagram to a player with no address of its own goes to `via` as a `Relay`, which
    /// forwards it (MP-01-22). The lobby registers only the host's address with a joiner, so
    /// without it a game of three humans has no path between the joiners.
    pub fn set_relay(&mut self, me: PeerId, via: Option<PeerId>, forward: bool) {
        self.me = Some(me.0);
        self.via = via.map(|p| p.0);
        self.forwards = forward;
    }

    /// How many datagrams this link forwarded for others.
    pub fn relayed(&self) -> u64 {
        self.relayed
    }

    /// One registered peer's datagram, with the relay applied: a `Relay` for a peer this link
    /// forwards to goes on (naming the sender this link knows, never the one the datagram
    /// claims); a `Relay` for this player from the relay peer comes out as its inner frame
    /// from the named sender; anything else is returned as is.
    fn route(&mut self, peer: u16, bytes: Vec<u8>) -> Option<(PeerId, Vec<u8>)> {
        if bytes.first().copied() != Some(crate::proto::KIND_RELAY) {
            return Some((PeerId(peer), bytes));
        }
        let Ok(crate::proto::Message::Relay { to, from, frame }) = crate::proto::decode(&bytes)
        else {
            self.refused += 1;
            return None;
        };
        // Never a relay inside a relay (no loops), never an empty frame.
        if frame
            .first()
            .copied()
            .is_none_or(|k| k == crate::proto::KIND_RELAY)
        {
            self.refused += 1;
            return None;
        }
        let to = u16::from(to);
        if Some(to) == self.me {
            // For this player: the relay peer vouches for `from`.
            if self.via == Some(peer) || self.forwards {
                let sender = if self.forwards { peer } else { u16::from(from) };
                return Some((PeerId(sender), frame));
            }
            self.refused += 1;
            return None;
        }
        if self.forwards {
            if let Some(addr) = self.peers.get(&to).copied() {
                let wrapped = crate::proto::encode_message(&crate::proto::Message::Relay {
                    to: u8::try_from(to).unwrap_or(0),
                    from: u8::try_from(peer).unwrap_or(0),
                    frame,
                });
                if let Ok(wrapped) = wrapped {
                    if self.send_to_addr(addr, &wrapped) {
                        self.relayed += 1;
                        return None;
                    }
                }
            }
        }
        self.refused += 1;
        None
    }

    /// The bound address (what a direct-IP join names): the first socket's - the IPv6 one when
    /// the listener has both, and both are on the same port (MP-01-23).
    pub fn local_addr(&self) -> SocketAddr {
        // Kept from bind(); a socket that lost it would have failed there.
        self.addrs
            .first()
            .copied()
            .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
    }

    /// Every address the listener is bound on (IPv6 first when both families are up), for the
    /// screen's typable host line and for the log (MP-01-23).
    pub fn local_addrs(&self) -> &[SocketAddr] {
        &self.addrs
    }

    /// The interface indexes a host's listener joined the discovery group on (MP-01-23): empty
    /// on a machine without IPv6, whose peers find it through the IPv4 broadcast. The lobby
    /// logs it, and a test reads it as the proof that the group's datagrams can arrive.
    pub fn multicast_scopes(&self) -> &[u32] {
        &self.multicast
    }

    /// Register `peer` at `addr`: what `send` uses, and where `recv` maps arrivals from.
    pub fn set_peer(&mut self, peer: PeerId, addr: SocketAddr) {
        self.peers.insert(peer.0, addr);
        self.by_addr.insert(addr, peer.0);
    }

    /// A peer's address, if registered.
    pub fn peer_addr(&self, peer: PeerId) -> Option<SocketAddr> {
        self.peers.get(&peer.0).copied()
    }

    /// Drop a peer's registration (NET-01-10: a player whose lobby seat was freed). A datagram
    /// from that address is a visitor again, as it was before the join.
    pub fn forget(&mut self, peer: PeerId) {
        if let Some(addr) = self.peers.remove(&peer.0) {
            self.by_addr.remove(&addr);
        }
    }

    /// The datagrams that arrived from addresses no peer holds: the lobby's discovery
    /// visitors. The host answers them directly ([`UdpLink::reply`]) without registering
    /// anything.
    pub fn take_visitors(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        std::mem::take(&mut self.visitors)
    }

    /// Send one datagram to an unregistered address (the Announce a visitor asked for).
    pub fn reply(&mut self, addr: SocketAddr, datagram: &[u8]) {
        self.send_to_addr(addr, datagram);
    }

    /// The notice the lobby shows when the session binds: the port and the firewall rule to
    /// allow, so a refused prompt is diagnosable (assessment C.6).
    pub fn bind_notice(&self) -> String {
        format!(
            "LAN session bound on UDP port {} (first run: allow OpenForce in Windows \
             Firewall's inbound UDP rules for this port, or discovery finds no games)",
            self.local_addr().port()
        )
    }

    /// Which socket sends to `addr`, and the address on the wire (MP-01-23): the target's own
    /// family when the listener has a socket of it; for IPv4 on a listener that has only an
    /// IPv6 socket, the v4-mapped form (the one dual-stack socket of Linux reaches it). `None`
    /// when no socket can reach the target.
    fn route_target(&self, addr: SocketAddr) -> Option<(usize, SocketAddr)> {
        if let Some(i) = self
            .addrs
            .iter()
            .position(|own| own.is_ipv4() == addr.is_ipv4())
        {
            return Some((i, addr));
        }
        if addr.is_ipv4() {
            if let Some(i) = self.addrs.iter().position(SocketAddr::is_ipv6) {
                return Some((i, mapped_v4(addr)));
            }
        }
        None
    }

    /// Send one datagram to `addr` through the socket its family needs; `false` when no socket
    /// reaches it or the send failed.
    fn send_to_addr(&mut self, addr: SocketAddr, datagram: &[u8]) -> bool {
        if datagram.len() > MAX_PAYLOAD {
            self.refused += 1;
            return false;
        }
        let Some((index, wire)) = self.route_target(addr) else {
            self.refused += 1;
            return false;
        };
        let sent = self
            .sockets
            .get(index)
            .is_some_and(|socket| socket.send_to(datagram, wire).is_ok());
        if sent {
            self.sent += 1;
        } else {
            self.refused += 1;
        }
        sent
    }

    /// Ask a STUN server what the internet sees as **this session socket's** address
    /// (MP-01-18): the join code must carry the mapping of the socket the session talks on,
    /// not of a throwaway socket (a NAT maps every socket on its own). Waits up to `ms`; the
    /// query goes to every address the name resolves to - IPv6 first, then IPv4 (MP-01-23) -
    /// so a server reachable on one family answers on that family, and the first answer wins.
    /// Session datagrams that arrive meanwhile are kept for `recv`.
    pub fn stun_mapped(&mut self, server: &str, ms: u64, seed: u64) -> R<SocketAddr> {
        let mut targets: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(server)
            .map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("the STUN server {server}: {e}"))
            })?
            .collect();
        targets.retain(|addr| self.route_target(*addr).is_some());
        crate::addrs::sort_candidates(&mut targets);
        if targets.is_empty() {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "the STUN server {server} names no address this session can reach (IPv4 and IPv6 are both tried)"
            )));
        }
        let tid = crate::stun::transaction_id(seed);
        let request = crate::stun::binding_request(&tid);
        for target in &targets {
            self.send_to_addr(*target, &request);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let mut buf = vec![0u8; crate::stun::MAX_RESPONSE.max(MAX_PAYLOAD + 3)];
        while std::time::Instant::now() < deadline {
            let mut quiet = true;
            for index in 0..self.sockets.len() {
                let received = match self.sockets.get(index) {
                    Some(socket) => socket.recv_from(&mut buf),
                    None => continue,
                };
                let Ok((len, from)) = received else {
                    continue;
                };
                quiet = false;
                let Some(bytes) = buf.get(..len).map(<[u8]>::to_vec) else {
                    continue;
                };
                if crate::stun::is_stun(&bytes) {
                    if let Ok(addr) = crate::stun::parse_binding_response(&bytes, &tid) {
                        return Ok(addr);
                    }
                    continue;
                }
                self.delivered += 1;
                self.sort_arrival(plain_addr(from), bytes);
            }
            if quiet {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        Err(Error::new(ErrorKind::Io).context(format!(
            "the STUN server {server} did not answer within {ms} ms"
        )))
    }

    /// Ask the first two answering servers of `servers` and judge the router
    /// ([`crate::punch::NatKind::judge`]); the first mapped endpoint is the one the join code
    /// carries.
    pub fn stun_survey(
        &mut self,
        servers: &[String],
        ms: u64,
        seed: u64,
    ) -> (Option<SocketAddr>, crate::punch::NatKind) {
        let mut answers = Vec::new();
        for (i, server) in servers.iter().enumerate() {
            if answers.len() == 2 {
                break;
            }
            if let Ok(addr) = self.stun_mapped(server, ms, seed.wrapping_add(i as u64)) {
                answers.push(addr);
            }
        }
        let first = answers.first().copied();
        let kind = crate::punch::NatKind::judge(first, answers.get(1).copied());
        (first, kind)
    }

    /// Send the punch's probes ([`crate::punch::probes`]) to the other side's endpoints from
    /// the session socket; answers arrive as visitors' `Pong`s.
    pub fn punch(&mut self, endpoints: &crate::punch::Endpoints, count: u32) -> u32 {
        let mut sent = 0;
        for (addr, frame) in crate::punch::probes(endpoints, count) {
            if self.send_to_addr(addr, &frame) {
                sent += 1;
            }
        }
        sent
    }

    /// File one arrival: a registered peer's datagram is kept for `recv`, a stranger's as a
    /// visitor (bounded).
    fn sort_arrival(&mut self, from: SocketAddr, bytes: Vec<u8>) {
        if let Some(peer) = self.by_addr.get(&from).copied() {
            if self.pending.len() < MAX_PENDING {
                self.pending.push_back((PeerId(peer), bytes));
            }
        } else if self.visitors.len() < MAX_VISITORS {
            self.visitors.push((from, bytes));
        }
    }
}

/// A v4 peer of a dual-stack IPv6 socket: its address in the v4-mapped form (`::ffff:a.b.c.d`),
/// which is what that one socket sends to.
fn mapped_v4(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V4(v4) => {
            let ip = v4.ip().to_ipv6_mapped();
            SocketAddr::V6(SocketAddrV6::new(ip, v4.port(), 0, 0))
        }
        SocketAddr::V6(_) => addr,
    }
}

/// The reverse of [`mapped_v4`]: a datagram that arrived on a dual-stack socket from an IPv4
/// peer is filed under its plain IPv4 address, so the peer registry is the same on every OS.
/// Public within the crate because the discovery probe reads its own sockets.
pub(crate) fn plain_addr(from: SocketAddr) -> SocketAddr {
    match from {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(ip) => SocketAddr::new(IpAddr::V4(ip), v6.port()),
            None => from,
        },
        SocketAddr::V4(_) => from,
    }
}

/// The most connection resets one [`Link::recv`] reads past before it lets the frame go on.
const MAX_RESETS_PER_RECV: usize = 4096;

/// The most stranger datagrams kept between two lobby pumps (discovery probes, punch
/// probes); more are dropped (UDP is lossy anyway, and the senders repeat).
pub const MAX_VISITORS: usize = 64;

/// The most peer datagrams held while a STUN query waits.
pub const MAX_PENDING: usize = 1024;

impl Link for UdpLink {
    fn send(&mut self, to: PeerId, datagram: &[u8]) {
        if datagram.len() > MAX_PAYLOAD {
            self.refused += 1;
            return;
        }
        if let Some(addr) = self.peers.get(&to.0).copied() {
            self.send_to_addr(addr, datagram);
            return;
        }
        // No address of its own: through the relay peer, when this link has one.
        let (Some(me), Some(via)) = (self.me, self.via) else {
            self.refused += 1;
            return;
        };
        let (Some(addr), Ok(to), Ok(me)) = (
            self.peers.get(&via).copied(),
            u8::try_from(to.0),
            u8::try_from(me),
        ) else {
            self.refused += 1;
            return;
        };
        let wrapped = crate::proto::encode_message(&crate::proto::Message::Relay {
            to,
            from: me,
            frame: datagram.to_vec(),
        });
        match wrapped {
            Ok(frame) => {
                self.send_to_addr(addr, &frame);
            }
            Err(_) => self.refused += 1,
        }
    }

    fn recv(&mut self) -> Option<(PeerId, Vec<u8>)> {
        // Read everything that has arrived (the sockets are non-blocking): registered peers'
        // datagrams come back as (peer, bytes); strangers are kept as visitors.
        while let Some((peer, bytes)) = self.pending.pop_front() {
            if let Some(routed) = self.route(peer.0, bytes) {
                return Some(routed);
            }
        }
        let mut buf = vec![0u8; MAX_PAYLOAD + 3];
        let mut resets = 0usize;
        loop {
            let mut any = false;
            for index in 0..self.sockets.len() {
                let received = match self.sockets.get(index) {
                    Some(socket) => socket.recv_from(&mut buf),
                    None => continue,
                };
                match received {
                    Ok((len, from)) => {
                        any = true;
                        self.delivered += 1;
                        let Some(bytes) = buf.get(..len).map(<[u8]>::to_vec) else {
                            continue;
                        };
                        let from = plain_addr(from);
                        if let Some(peer) = self.by_addr.get(&from).copied() {
                            if let Some(routed) = self.route(peer, bytes) {
                                return Some(routed);
                            }
                            continue;
                        }
                        if self.visitors.len() < MAX_VISITORS {
                            self.visitors.push((from, bytes));
                        }
                    }
                    // Windows reports an earlier send's ICMP "port unreachable" on the next
                    // read (WSAECONNRESET); the socket is fine - a peer that left must not stop
                    // this pump from reading the others. Each one is taken off the queue, so it
                    // counts as something read, up to a bound per call.
                    Err(ref e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                        self.refused += 1;
                        resets += 1;
                        any |= resets < MAX_RESETS_PER_RECV;
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => {
                        self.refused += 1;
                    }
                }
            }
            if !any {
                return None;
            }
        }
    }

    fn sent(&self) -> u64 {
        self.sent
    }

    fn delivered(&self) -> u64 {
        self.delivered
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! LAN discovery (brief phase P3, assessment C.3, MP-01-16): a client's `Discover` and the
//! host's direct `Announce` reply. The client's probe socket is ephemeral; the host answers
//! through its own session socket ([`crate::udp::UdpLink::reply`]) straight to the visitor's
//! source address - ask broadly to find, answer unicast. The lobby's hosts answer only when
//! `Net.Discovery` is on (off: direct IP joins only).
//!
//! MP-01-23, both families: [`Discovery::probe_lan`] asks the IPv4 limited broadcast
//! (`255.255.255.255`) **and** OpenForce's own IPv6 link-local group (`ff02::4f46`,
//! [`crate::mcast::GROUP`]) on every interface index up to [`crate::addrs::MAX_SCOPE_ID`],
//! plus `127.0.0.1` and `::1` for a host on this machine (a broadcast or a multicast is not
//! delivered back to the sender's own host on every OS). A host receives the group's datagrams
//! because its listener joined the group ([`crate::mcast::join`], called by
//! `UdpLink::listen`); a peer with only one family still finds a host of the other through the
//! family it has, and a machine without IPv6 just skips the group.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::time::{Duration, Instant};

use sf_core::error::{Error, ErrorKind, R};

use crate::addrs::MAX_SCOPE_ID;
use crate::mcast::GROUP;
use crate::proto::{self, Message, MAGIC, PROTOCOL_VERSION};
use crate::udp::UdpLink;

/// What a probe found: the host's address and the lobby's summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The host's session socket (what a direct-IP join uses).
    pub addr: SocketAddr,
    /// The host's name (`Net.Name`).
    pub name: String,
    /// The map the lobby runs (its stem, under `map\LanFreeGame\`).
    pub map_stem: String,
    /// Human seats used and total.
    pub seats_used: u8,
    pub seats_total: u8,
    /// The players already in the lobby.
    pub players: Vec<String>,
    /// Whether the lobby wants a password (v1.1 checks it; the flag shows).
    pub password: bool,
    /// The host's difficulty index (0 less, 1 normal, 2 more, 3 extreme; UI-01-292).
    pub difficulty: u8,
    /// The protocol version the host speaks. A browser marks a game of another version instead
    /// of offering it (the engine's Status mark is the version check, UI-01-292).
    pub version: u16,
    /// The round trip of the probe this answer came to, in milliseconds: what the browser's
    /// Ping column shows. A first answer only; a repeat from the same host is dropped.
    pub ping_ms: u32,
}

impl Found {
    /// Whether this host speaks this build's protocol (the browser's Status column).
    pub fn compatible(&self) -> bool {
        self.version == PROTOCOL_VERSION
    }
}

/// One discovery probe: an ephemeral socket per family, one `Discover`, the `Announce`s that
/// come back within `ms` milliseconds.
pub struct Discovery {
    /// The IPv4 probe socket (broadcast enabled), `None` when the machine has no IPv4 stack.
    v4: Option<UdpSocket>,
    /// The IPv6 probe socket (link-local multicast), `None` without an IPv6 stack.
    v6: Option<UdpSocket>,
}

impl Discovery {
    /// Bind the probe sockets: an ephemeral IPv4 one with broadcast enabled and an ephemeral
    /// IPv6 one, both non-blocking. A family the machine does not have is left out; only a
    /// machine with neither is an error.
    pub fn new() -> R<Self> {
        let v4 = bind_v4().ok();
        let v6 = bind_v6().ok();
        if v4.is_none() && v6.is_none() {
            return Err(Error::new(ErrorKind::Io)
                .context("the discovery probe: neither an IPv4 nor an IPv6 socket"));
        }
        Ok(Discovery { v4, v6 })
    }

    /// Ask `to` (a broadcast or multicast address, or a host's address for a direct probe) who
    /// hosts, and collect the answers for `ms` milliseconds. Answers from a different
    /// protocol version are kept (the lobby can show "an incompatible game was seen");
    /// answers that are not `Announce`s are ignored.
    pub fn probe(&mut self, to: IpAddr, port: u16, ms: u64, my_name: &str) -> R<Vec<Found>> {
        let frame = self.discover_frame(my_name)?;
        let started = Instant::now();
        self.send_to(to, port, &frame)?;
        Ok(self.collect(ms, started))
    }

    /// The lobby's LAN search (MP-01-23): the IPv4 limited broadcast, the IPv6 all-nodes
    /// link-local group on every interface the scope sweep reaches, and this machine's own
    /// loopback of both families. Answers are deduplicated by the host's address, so a host
    /// that answers on both families appears once per address it is reachable at.
    pub fn probe_lan(&mut self, port: u16, ms: u64, my_name: &str) -> R<Vec<Found>> {
        let frame = self.discover_frame(my_name)?;
        let started = Instant::now();
        let mut sent = 0u32;
        for to in [Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST] {
            if self.send_to(IpAddr::V4(to), port, &frame).is_ok() {
                sent += 1;
            }
        }
        if self.v6.is_some() {
            for scope in 1..=MAX_SCOPE_ID {
                let group = SocketAddrV6::new(GROUP, port, 0, scope);
                if self.send_addr(SocketAddr::V6(group), &frame) {
                    sent += 1;
                }
            }
            if self
                .send_to(IpAddr::V6(Ipv6Addr::LOCALHOST), port, &frame)
                .is_ok()
            {
                sent += 1;
            }
        }
        if sent == 0 {
            return Err(Error::new(ErrorKind::Io)
                .context("the discovery probe: no broadcast or multicast went out"));
        }
        let mut found = self.collect(ms, started);
        found.sort_by_key(|entry| entry.addr);
        found.dedup_by_key(|entry| entry.addr);
        Ok(found)
    }

    fn discover_frame(&self, my_name: &str) -> R<Vec<u8>> {
        let discover = Message::Discover {
            magic: MAGIC,
            version: PROTOCOL_VERSION,
            name: my_name.chars().take(64).collect(),
        };
        proto::encode_message(&discover)
    }

    fn send_to(&self, to: IpAddr, port: u16, frame: &[u8]) -> R<()> {
        let socket = if to.is_ipv4() { &self.v4 } else { &self.v6 };
        let Some(socket) = socket else {
            return Err(Error::new(ErrorKind::Io).context(format!(
                "the discovery probe: this machine has no {} socket",
                if to.is_ipv4() { "IPv4" } else { "IPv6" }
            )));
        };
        socket
            .send_to(frame, SocketAddr::new(to, port))
            .map(|_| ())
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("send the probe: {e}")))
    }

    fn send_addr(&self, to: SocketAddr, frame: &[u8]) -> bool {
        let socket = if to.is_ipv4() { &self.v4 } else { &self.v6 };
        socket
            .as_ref()
            .is_some_and(|socket| socket.send_to(frame, to).is_ok())
    }

    /// Read the answers from both sockets until `ms` elapsed; a datagram that is not an
    /// `Announce` of our magic is ignored (a stray one costs one read). Each answer's round trip
    /// is measured from the probe's send (`started`), so a host that answers twice keeps the
    /// first, lowest value.
    fn collect(&mut self, ms: u64, started: Instant) -> Vec<Found> {
        // The collection window starts here, after all probes went out (a slow send on a loaded
        // machine must not eat the time meant for answers), and every pass drains the sockets
        // before asking whether the window ended: a thread scheduled out for longer than `ms`
        // still reads the answers that arrived while it waited.
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut found = Vec::new();
        let mut buf = vec![0u8; 4096];
        loop {
            let mut quiet = true;
            for socket in [&self.v4, &self.v6].into_iter().flatten() {
                loop {
                    let (len, from) = match socket.recv_from(&mut buf) {
                        Ok(arrival) => arrival,
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => break,
                    };
                    quiet = false;
                    let Some(bytes) = buf.get(..len) else {
                        continue;
                    };
                    let Ok(Message::Announce {
                        magic,
                        version,
                        name,
                        map_stem,
                        seats_used,
                        seats_total,
                        players,
                        password,
                        difficulty,
                    }) = proto::decode(bytes)
                    else {
                        continue;
                    };
                    if magic != MAGIC {
                        continue;
                    }
                    let addr = crate::udp::plain_addr(from);
                    if found.iter().any(|f: &Found| f.addr == addr) {
                        continue;
                    }
                    found.push(Found {
                        addr,
                        name,
                        map_stem,
                        seats_used,
                        seats_total,
                        players,
                        password,
                        difficulty,
                        version,
                        ping_ms: u32::try_from(
                            Instant::now()
                                .saturating_duration_since(started)
                                .as_millis(),
                        )
                        .unwrap_or(u32::MAX),
                    });
                }
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            if quiet {
                let left = deadline.saturating_duration_since(now);
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
        }
        found
    }
}

fn bind_v4() -> R<UdpSocket> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("bind the discovery probe: {e}")))?;
    socket
        .set_broadcast(true)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("broadcast: {e}")))?;
    socket
        .set_nonblocking(true)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("non-blocking: {e}")))?;
    Ok(socket)
}

fn bind_v6() -> R<UdpSocket> {
    let socket = UdpSocket::bind("[::]:0").map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("bind the IPv6 discovery probe: {e}"))
    })?;
    socket
        .set_nonblocking(true)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("non-blocking: {e}")))?;
    Ok(socket)
}

/// The host's half: answer the `Discover`s that arrived on the session socket from
/// unregistered addresses. `announce` is the lobby's summary (an `Announce` message the
/// caller builds); a datagram that is not a `Discover` of ours stays unanswered. Returns how
/// many answers went out (for the log).
pub fn answer_visitors(link: &mut UdpLink, announce: &Message) -> R<usize> {
    let visitors = link.take_visitors();
    let frame = proto::encode_message(announce)?;
    let mut answers = 0;
    for (addr, bytes) in visitors {
        let matches = matches!(
            proto::decode(&bytes),
            Ok(Message::Discover { magic, version, .. })
            if magic == MAGIC && version == PROTOCOL_VERSION
        );
        if matches {
            link.reply(addr, &frame);
            answers += 1;
        }
    }
    Ok(answers)
}

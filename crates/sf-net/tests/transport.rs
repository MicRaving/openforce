// SPDX-License-Identifier: GPL-3.0-or-later
//! The UDP transport proofs (brief phase P3): two loopback sockets complete a handshake; the
//! loss shim sits above a real socket and drops deterministically; **two processes** find
//! each other on loopback (the test re-executes itself as the host process - the owner
//! checks a real LAN himself, as the brief says).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sf_game::Command as GameCommand;
use sf_net::discover::{answer_visitors, Discovery};
use sf_net::link::{Link, PeerId};
use sf_net::lobby::{Client, Host, Setup};
use sf_net::proto::{
    decode, encode_message, Message, SeatByte, MAGIC, PROTOCOL_VERSION, SYNC_CHECK, SYNC_STEPS,
};
use sf_net::testkit::Lossy;
use sf_net::udp::UdpLink;

/// The child-process switch: when set, the test process runs as the discovered host.
const CHILD_ENV: &str = "OPENFORCE_MP_DISCOVERY_CHILD";

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

/// The two-family proof (MP-01-23): a listener on `::` is joined by a v4 peer through
/// `127.0.0.1` and by a v6 peer through `::1` on the same port - the real lobby handshake
/// (Hello/Welcome) over the socket, not a bare datagram - and a discovery probe on `::1` gets
/// the host's `Announce`. Skipped with a printed line on a machine without IPv6.
#[test]
fn a_dual_stack_listener_takes_a_v4_and_a_v6_joiner_on_one_port() {
    let Ok(mut host) = UdpLink::listen(0) else {
        eprintln!("skipped: no listener binds on this machine");
        return;
    };
    let port = host.local_addr().port();
    if !host.local_addrs().iter().any(SocketAddr::is_ipv6) {
        eprintln!("skipped: this machine has no IPv6");
        return;
    }
    if cfg!(target_os = "linux") {
        // Linux's `[::]` socket takes IPv4 too (`bindv6only = 0`), so the second bind is
        // refused (`UdpLink::listen`); the IPv4 join below proves that family.
        assert!(
            matches!(host.local_addrs(), [only] if only.is_ipv6()),
            "one dual-stack socket serves both families: {:?}",
            host.local_addrs()
        );
    } else {
        assert!(
            host.local_addrs().iter().any(SocketAddr::is_ipv4),
            "an IPv4 listener shares the port: {:?}",
            host.local_addrs()
        );
    }
    let mut state = two_open_seats();
    state.auto_start = false;
    let v4_target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let v6_target = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port);
    let (v4_player, v4_from) = join_one(&mut host, &mut state, "joiner v4", v4_target, 3)
        .expect("the IPv4 joiner gets through the listener");
    assert_eq!(v4_player, 2, "the first joiner takes the first open seat");
    assert!(v4_from.is_ipv4(), "a v4 peer is seen as IPv4: {v4_from}");
    if std::net::UdpSocket::bind("[::1]:0").is_err() {
        eprintln!("skipped: this machine cannot bind the IPv6 loopback");
        return;
    }
    let (v6_player, v6_from) = join_one(&mut host, &mut state, "joiner v6", v6_target, 3)
        .expect("the IPv6 joiner gets through the listener");
    assert_eq!(v6_player, 3, "the second joiner takes the next open seat");
    assert!(v6_from.is_ipv6(), "a v6 peer is seen as IPv6: {v6_from}");
    // Discovery reaches the same host over IPv6: a Discover on ::1 is answered with the
    // Announce (MP-01-16/MP-01-23).
    let announce = Message::Announce {
        magic: MAGIC,
        version: PROTOCOL_VERSION,
        name: "host".into(),
        map_stem: "lan/high_frontier".into(),
        seats_used: u8::try_from(state.players.len()).unwrap_or(1),
        seats_total: 3,
        players: Vec::new(),
        password: false,
        difficulty: 1,
    };
    // The probe is asked again until it is answered (a loaded machine may take a while to
    // schedule either process): a one-shot 500 ms window was the flaky part, the answer is
    // not. The host's side runs until the probe has its answer.
    let stop = std::sync::atomic::AtomicBool::new(false);
    let found = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                while host.recv().is_some() {}
                let _ = answer_visitors(&mut host, &announce);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let Ok(mut probe) = Discovery::new() else {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return Vec::new();
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut found = Vec::new();
        while Instant::now() < deadline {
            found = probe
                .probe(IpAddr::V6(Ipv6Addr::LOCALHOST), port, 500, "prober")
                .unwrap_or_default();
            if !found.is_empty() {
                break;
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        found
    });
    assert!(
        found.iter().any(|entry| entry.addr == v6_target),
        "the IPv6 discovery answer names the host: {found:?}"
    );
}

fn two_open_seats() -> Host {
    let seats = (1..=3)
        .map(|team| SeatByte {
            kind: 0,
            owner: 0,
            race: 1,
            team,
        })
        .collect();
    Host::new(
        Setup {
            levels: Vec::new(),
            map_stem: "lan/high_frontier".into(),
            slots: seats,
            difficulty: 1,
            team_limit: 2,
            template: String::new(),
            players: Vec::new(),
            password: false,
            order_stagger: false,
            formation_fight: false,
        },
        "host".into(),
        identity(0xAA, 0xBB),
        7,
    )
}

/// The identity a transport test hands the host and its joiner (NET-01-01): rules 0xAA, map
/// 0xBB (the joiner answers the host's real map hash), three file hashes both sides share.
fn identity(rules: u64, map: u64) -> sf_net::lobby::Identity {
    sf_net::lobby::Identity {
        rules,
        map,
        exe: 0xE1,
        gamedata: 0xDA7A,
        jobdata: 0x10B,
        mods: 0,
    }
}

/// MP-01-23: a host's listener receives a `Discover` addressed to the IPv6 discovery group,
/// not only to its unicast address - the host's half of LAN discovery over IPv6, which needs
/// the group membership `std` does not offer. Skipped, with a printed line, on a machine with
/// no link-local IPv6 interface.
#[test]
fn a_host_receives_a_probe_addressed_to_the_ipv6_discovery_group() {
    let Ok(mut host) = UdpLink::listen(0) else {
        eprintln!("skipped: no listener binds on this machine");
        return;
    };
    if host.multicast_scopes().is_empty() || sf_net::addrs::link_local_v6().is_empty() {
        eprintln!("skipped: no link-local IPv6 interface on this machine");
        return;
    }
    let port = host.local_addr().port();
    let Ok(mut probe) = Discovery::new() else {
        eprintln!("skipped: no discovery probe on this machine");
        return;
    };
    let announce = Message::Announce {
        magic: MAGIC,
        version: PROTOCOL_VERSION,
        name: "host".into(),
        map_stem: "lan/high_frontier".into(),
        seats_used: 1,
        seats_total: 4,
        players: Vec::new(),
        password: false,
        difficulty: 1,
    };
    let found = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                while host.recv().is_some() {}
                let _ = answer_visitors(&mut host, &announce);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        probe.probe_lan(port, 800, "prober").unwrap_or_default()
    });
    // The loopback probes of `probe_lan` answer from 127.0.0.1 and ::1; only the group's
    // datagram reaches the host over its link-local IPv6 address.
    assert!(
        found.iter().any(|entry| matches!(
            entry.addr,
            SocketAddr::V6(v6) if v6.ip().is_unicast_link_local()
        )),
        "the group's probe reached the host: {found:?}"
    );
}

/// One joiner of `target`'s family: it says Hello, the host answers Welcome, and the player
/// number comes back with the address the host saw it at.
fn join_one(
    host: &mut UdpLink,
    state: &mut Host,
    name: &str,
    target: SocketAddr,
    seats: u8,
) -> Option<(u8, SocketAddr)> {
    let bind = if target.is_ipv4() {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
    } else {
        SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 0)
    };
    let mut link = UdpLink::bind(bind).ok()?;
    let mut client = Client::new();
    let hello = client.hello(identity(0xAA, 0xBB), seats, name)?;
    // The joiner registers the host first, exactly as `say_hello` does: a Welcome from an
    // unregistered address would be a visitor, not the session's datagram.
    link.set_peer(PeerId(1), target);
    link.reply(target, &hello);
    // A loaded machine can take seconds to schedule either side, so the wait is 30 s and the
    // Hello is repeated (the same nonce: the host answers the same player again, never a new
    // seat) instead of one datagram racing a 2 s window.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last_send = Instant::now();
    let mut seen = None;
    while Instant::now() < deadline {
        if last_send.elapsed() >= Duration::from_millis(250) {
            last_send = Instant::now();
            link.reply(target, &hello);
        }
        while host.recv().is_some() {}
        for (addr, bytes) in host.take_visitors() {
            let Ok(message) = decode(&bytes) else {
                continue;
            };
            for (to, frame) in state.handle(PeerId(0xFFFF), &message) {
                if to == PeerId(0xFFFF) {
                    host.reply(addr, &frame);
                    if matches!(decode(&frame), Ok(Message::Welcome { .. })) {
                        seen = Some(addr);
                    }
                } else {
                    host.send(to, &frame);
                }
            }
        }
        while let Some((_, bytes)) = link.recv() {
            if let Ok(message) = decode(&bytes) {
                client.handle(&message);
            }
        }
        if let Some(player) = client.player() {
            return Some((player, seen.unwrap_or(target)));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

#[test]
fn two_loopback_sockets_complete_a_handshake() {
    let mut a = UdpLink::bind(loopback(0)).expect("a binds");
    let mut b = UdpLink::bind(loopback(0)).expect("b binds");
    a.set_peer(PeerId(2), b.local_addr());
    b.set_peer(PeerId(1), a.local_addr());
    // The firewall notice names the port.
    assert!(a.bind_notice().contains("UDP port"));
    // A Hello from a (player 1) reaches b as player 1's datagram.
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        rules_hash: 0xAA,
        map_hash: 0xBB,
        seat_count: 3,
        name: "joiner".into(),
        nonce: 9,
        password: 0,
        exe_hash: 0xE1,
        gamedata_hash: 0xDA7A,
        jobdata_hash: 0x10B,
        sync_check: SYNC_CHECK,
        sync_steps: SYNC_STEPS,
        mods_hash: 0,
        mods_override: false,
    };
    a.send(PeerId(2), &encode_message(&hello).expect("encodes"));
    let (from, bytes) = b.recv().expect("b reads the hello");
    assert_eq!(from, PeerId(1));
    assert_eq!(decode(&bytes).expect("decodes"), hello);
    // And b's Welcome reaches a.
    let welcome = Message::Welcome {
        player: 2,
        seats: vec![],
        difficulty: 1,
        seed: 7,
        start_tick: 0,
        session: 1,
    };
    b.send(PeerId(1), &encode_message(&welcome).expect("encodes"));
    let (from, bytes) = a.recv().expect("a reads the welcome");
    assert_eq!(from, PeerId(2));
    assert_eq!(decode(&bytes).expect("decodes"), welcome);
}

#[test]
fn a_strangers_datagram_is_a_visitor_the_host_answers() {
    let mut host = UdpLink::bind(loopback(0)).expect("the host binds");
    let mut guest = UdpLink::bind(loopback(0)).expect("the guest binds");
    // The guest is not registered on the host: its Discover is kept as a visitor.
    let discover = Message::Discover {
        magic: MAGIC,
        version: PROTOCOL_VERSION,
        name: "guest".into(),
    };
    guest.reply(
        host.local_addr(),
        &encode_message(&discover).expect("encodes"),
    );
    // The host's pump reads what arrived (registered peers first, strangers as visitors
    // kept for the discovery answer path).
    while host.recv().is_some() {}
    // The host answers directly to the visitor's address.
    let announce = Message::Announce {
        magic: MAGIC,
        version: PROTOCOL_VERSION,
        name: "host".into(),
        map_stem: "Coop_02_light".into(),
        seats_used: 1,
        seats_total: 4,
        players: vec!["host".into()],
        password: false,
        difficulty: 1,
    };
    let answered = answer_visitors(&mut host, &announce).expect("the answers go out");
    assert_eq!(answered, 1);
    // The guest has no registered peers either: the announce is its first visitor, exactly
    // the discovery client's path (it learns the host's address from it).
    while guest.recv().is_some() {}
    let found = guest.take_visitors();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, host.local_addr());
    assert_eq!(decode(&found[0].1).expect("decodes"), announce);
    // A stranger of another protocol is not answered.
    let wrong = Message::Discover {
        magic: MAGIC,
        version: PROTOCOL_VERSION + 1,
        name: "x".into(),
    };
    guest.reply(host.local_addr(), &encode_message(&wrong).expect("encodes"));
    let answered = answer_visitors(&mut host, &announce).expect("the answers go out");
    assert_eq!(answered, 0);
}

#[test]
fn the_lossy_shim_sits_above_the_socket_and_drops_deterministically() {
    let inner_a = UdpLink::bind(loopback(0)).expect("a binds");
    let inner_b = UdpLink::bind(loopback(0)).expect("b binds");
    let b_addr = inner_b.local_addr();
    let mut a = Lossy::new(inner_a, 7, 500, 200, 0);
    let mut b = inner_b;
    // The shim forwards to the real socket: the peer registration lives in the inner link.
    a.inner.set_peer(PeerId(2), b_addr);
    b.set_peer(PeerId(1), a.inner.local_addr());
    // 40 pings, half of which the shim drops: deterministic under the seed.
    let ping = encode_message(&Message::Ping { nonce: 1 }).expect("encodes");
    for _ in 0..40 {
        a.send(PeerId(2), &ping);
    }
    let mut received = 0;
    while b.recv().is_some() {
        received += 1;
    }
    assert!(a.dropped() > 0, "the shim dropped some of the 40");
    assert_eq!(
        u64::try_from(received).unwrap_or(0) + a.dropped() - a.duplicated(),
        40,
        "every packet was either delivered or dropped"
    );
}

/// The two-process discovery proof. With `OPENFORCE_MP_DISCOVERY_CHILD` set this process is
/// the host: it binds a session socket, prints its port, and answers discovery for a few
/// seconds. Without it, this process is the parent: it spawns itself as the child and
/// discovers it.
#[test]
fn two_processes_find_each_other_on_loopback() {
    let Ok(child_port) = std::env::var(CHILD_ENV) else {
        run_parent();
        return;
    };
    run_child(
        child_port.parse::<u16>().unwrap_or(0),
        "the child host",
        "Coop_02_light",
    );
}

fn run_parent() {
    let exe = std::env::current_exe().expect("the test binary");
    let mut child = Command::new(exe)
        .args([
            "--exact",
            // The test binary is the package's `all` target (round 23), so a test's name starts
            // with its file's module (`docs/TESTING.md`, "One test binary per package").
            "transport::two_processes_find_each_other_on_loopback",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(CHILD_ENV, "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the child process starts");
    // The child prints `port <N>` first.
    let mut port = 0u16;
    let stdout = child.stdout.take().expect("the child's stdout");
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        line.clear();
        match std::io::BufRead::read_line(&mut reader, &mut line) {
            Ok(0) => break,
            Ok(_) => {
                // The harness prefixes the test's output (`test NAME ... port N`), so the
                // port is the number after a `port` word anywhere in the line.
                let mut words = line.split_whitespace();
                while let Some(word) = words.next() {
                    if word == "port" {
                        if let Some(number) = words.next() {
                            port = number.parse().unwrap_or(0);
                        }
                        break;
                    }
                }
                if port != 0 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    assert!(port != 0, "the child named its port");
    let mut probe = Discovery::new().expect("the probe socket");
    let found = probe
        .probe(IpAddr::V4(Ipv4Addr::LOCALHOST), port, 2_000, "the parent")
        .expect("the probe runs");
    assert_eq!(found.len(), 1, "two processes found each other on loopback");
    let host = found.first().expect("the child answered the probe");
    assert_eq!(host.addr, loopback(port));
    assert_eq!(host.name, "the child host");
    assert_eq!(host.map_stem, "Coop_02_light");
    assert_eq!((host.seats_used, host.seats_total), (1, 4));
    assert_eq!(host.players, ["the child host"]);
    assert!(!host.password);
    assert_eq!(host.difficulty, 1);
    assert_eq!(host.version, PROTOCOL_VERSION);
    assert!(host.compatible());
    assert!(host.ping_ms < 2_000, "the ping is the probe's round trip");
    let _ = child.kill();
    let _ = child.wait();
}

/// The child: bind a session socket, print the port, answer discovery until told to stop
/// (or for a few seconds, when the parent died).
fn run_child(port: u16, name: &str, map_stem: &str) {
    let mut link = UdpLink::bind(loopback(port)).expect("the child binds its socket");
    println!("port {}", link.local_addr().port());
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let announce = Message::Announce {
        magic: MAGIC,
        version: PROTOCOL_VERSION,
        name: name.to_string(),
        map_stem: map_stem.to_string(),
        seats_used: 1,
        seats_total: 4,
        players: vec![name.to_string()],
        password: false,
        difficulty: 1,
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        // The pump reads the socket and keeps strangers as visitors.
        while link.recv().is_some() {}
        let _ = answer_visitors(&mut link, &announce);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The session rides the UDP link: two sessions on loopback sockets run a few ticks of
/// command exchange (the same session code the in-memory proof exercised, now over a real
/// socket), with the loss shim above the socket.
#[test]
fn two_sessions_exchange_commands_over_a_lossy_socket() {
    let players: Vec<PeerId> = vec![PeerId(1), PeerId(2)];
    let mut link_a = Lossy::new(UdpLink::bind(loopback(0)).expect("a binds"), 9, 200, 100, 0);
    let mut link_b = Lossy::new(
        UdpLink::bind(loopback(0)).expect("b binds"),
        17,
        200,
        100,
        0,
    );
    link_a.inner.set_peer(PeerId(2), link_b.inner.local_addr());
    link_b.inner.set_peer(PeerId(1), link_a.inner.local_addr());
    let mut a = sf_net::Session::new(PeerId(1), players.clone(), 0);
    let mut b = sf_net::Session::new(PeerId(2), players, 0);
    let mut a_applied = 0u64;
    let mut b_applied = 0u64;
    for step in 1..60u64 {
        link_a.set_step(step);
        link_b.set_step(step);
        a.pump(&mut link_a, step);
        b.pump(&mut link_b, step);
        for (session, applied) in [(&mut a, &mut a_applied), (&mut b, &mut b_applied)] {
            let next = session.next_tick();
            if session.can_run(next) && next <= 20 {
                session.queue_local(next, vec![GameCommand::Stop { figure: 1 }]);
                if session.run(next).is_some() {
                    *applied = next;
                }
            }
        }
    }
    assert!(
        a_applied > 0 && b_applied > 0,
        "both sessions ran over the wire"
    );
    assert!(
        link_a.dropped() > 0 || link_b.dropped() > 0,
        "the shim dropped"
    );
    // The resends recovered the drops: both sessions saw both streams through tick 20.
    assert!(a.can_run(21) || a_applied >= 20, "a kept in step");
    assert!(b.can_run(21) || b_applied >= 20, "b kept in step");
}

/// A player whose game is gone must not hold up the others: on Windows every datagram sent to the
/// closed port comes back as one connection reset on a later read, and those resets queue in front
/// of the living peer's datagrams. One `recv` reads past them.
#[test]
fn a_dead_peers_resets_do_not_hold_up_a_living_peer() {
    let mut host = UdpLink::bind(loopback(0)).expect("the host binds");
    let mut alive = UdpLink::bind(loopback(0)).expect("the living peer binds");
    let gone = UdpLink::bind(loopback(0)).expect("the leaving peer binds");
    let (host_id, alive_id, gone_id) = (PeerId(1), PeerId(2), PeerId(3));
    host.set_peer(alive_id, alive.local_addr());
    host.set_peer(gone_id, gone.local_addr());
    alive.set_peer(host_id, host.local_addr());
    drop(gone);
    for _ in 0..200 {
        host.send(gone_id, b"to nobody");
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    alive.send(host_id, b"still here");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(host.recv(), Some((alive_id, b"still here".to_vec())));
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The multiplayer lobby's shell side (MP-01-19, brief phase P6): the host's and the joiner's
//! network state, pumped per frame beside the free-game screen. The host owns the seat table
//! (`sf_net::lobby::Host`), answers LAN discovery and the punch's probes, and hands every
//! change to the joined players as a `Lobby` datagram; the joiner holds
//! `sf_net::lobby::Client`, sends its hero, team and ready flag, and applies the newest setup
//! it was sent. The seat -> owner rule is the lobby's (brief section 4): owners 1..n to the
//! open seats in seat order, identically on every peer.
//!
//! Two ways in: the screen's own controls (network mode, Create game / Join / Refresh, the
//! address and password fields, the stage's seat, team and Ready controls, the chat line,
//! Copy code), and a scenario's `set mp_*` lines, which walk the same paths unattended.
//!
//! The screen only draws what this module hands it (`sf_ui::freegame::LobbyView`); the `mp.*`
//! probes read the same state, so a scenario can assert what both windows show.

use super::*;
use sf_net::discover::{Discovery, Found};
use sf_net::lobby::{Client, Host, Setup};
use sf_net::proto::{Message, SeatByte, MAGIC, PROTOCOL_VERSION};
use sf_net::punch::Endpoints;
use sf_net::transfer::Receiver;
use sf_net::udp::UdpLink;

use crate::play::mp::{HostInfo, MpParts};
use sf_net::Link;
use sf_net::PeerId;
use sf_ui::freegame::{FreeGameEvent, NetMode};
use sf_ui::netbox::{self, NetBox};
use sf_ui::own_text::tr;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The host's id for a datagram from an address no player holds yet (a `Hello`).
const VISITOR: PeerId = PeerId(0xFFFF);
/// The joiner's id for the host.
const HOST: PeerId = PeerId(1);
/// Frames between two resends of a join step that the host has not confirmed yet.
const RESEND_FRAMES: u64 = 30;
/// The join setting's keywords: the hosting run's spawned child, and LAN discovery.
const JOIN_AUTO: &str = "auto";
const JOIN_DISCOVER: &str = "lan";
/// How long the Refresh scan's worker listens for a host's answer: a loaded machine's host can
/// take a slow frame to answer, and the scan no longer blocks the window thread for it.
const LAN_REFRESH_MS: u64 = 2000;
/// The channel of the setup page's LAN Refresh worker: the port asked and the answers.
pub(crate) type LanRefresh =
    std::sync::mpsc::Receiver<(u16, Result<Vec<sf_net::discover::Found>, String>)>;
/// Frames between two LAN discovery probes of a joiner that has no host address yet.
const PROBE_FRAMES: u64 = 60;
/// Frames one resolved join target gets before the next is tried: a name that answers with
/// both families finds a host listening on only one of them (MP-01-23, a quarter second at the
/// screen's frame rate).
const CANDIDATE_FRAMES: u64 = 15;
/// How many punch rounds (one every `RESEND_FRAMES`) a join code starts, and the probes a
/// round sends to each endpoint.
const PUNCH_ROUNDS: u32 = 12;
const PUNCH_PROBES: u32 = 2;
/// Frames a joiner waits for any answer before it says the host is not reachable.
const NO_ANSWER_FRAMES: u64 = 600;
/// Datagrams one [`LobbyNet::pump`] drains from the peer sockets (auditshell76,
/// REPORT.md:363): a flooding peer must not hold the window thread past one frame's
/// budget. What the budget leaves waits in the socket for the next pump; the visitors
/// are already bounded by the link (`sf_net::udp::MAX_VISITORS`).
const PUMP_BUDGET: usize = 256;
/// Chat log notes one pump formats before summarizing the rest into one line.
const PUMP_CHAT_NOTES: usize = 32;
/// Frames a joined player may be silent before the host frees its seat (NET-01-10). Ten
/// seconds at the screen's frame rate - the threshold MP-01-22's session notice uses for "lost
/// the connection" (the engine's own LAN host drops a client DirectPlay reported as gone).
const DROP_SILENT_FRAMES: u64 = 600;
/// Frames between two of a joined player's lobby heartbeats (a `Ping`, answered by nothing the
/// joiner needs): a player with nothing left to say still says it is alive, so the host's
/// ten-second silence rule (NET-01-10) means a closed process and not a quiet one.
const LOBBY_HEARTBEAT_FRAMES: u64 = 30;
/// How long a STUN server or the router may take to answer, ms.
const NET_WAIT_MS: u64 = 1200;
/// The recorded network of a forced router refusal (`set mp_router_refuses`): this PC, the
/// endpoint the internet sees (documentation addresses, RFC 5737) and the session's nonce, so
/// the join code is the same on every run and no router or STUN server is asked.
const FORCED_LOCAL: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const FORCED_MAPPED: (Ipv4Addr, u16) = (Ipv4Addr::new(203, 0, 113, 9), 40_000);
const FORCED_NONCE: u32 = 0x4F46_2929;

/// The lobby's options: the scenario's `set mp_*` lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MpOptions {
    /// Host the free game's lobby.
    pub host: bool,
    /// Join a host: `host:port`, `lan` (broadcast discovery) or `auto` (the address the
    /// hosting run handed its spawned child in `OPENFORCE_MP_JOIN_ADDR`).
    pub join: Option<String>,
    /// The two-window proof: the hosting run spawns its own hidden joiner.
    pub joiner: bool,
    /// The scenario that joiner runs (absent: `mp_lobby_join`).
    pub joiner_scenario: Option<String>,
    /// The scenario of a second joiner, started once the first one's process ended: it rejoins
    /// the running game (MP-01-21). One-shot.
    pub rejoiner_scenario: Option<String>,
    /// The joiner child's window is shown (a review: `mp_prev`) and placed `N` desktop pixels to
    /// the right of this one (`OPENFORCE_WINDOW_AT` of the child); absent: hidden.
    pub joiner_visible_at: Option<i32>,
    /// Seconds between the first joiner's exit and the rejoiner's start (a review wants the
    /// "waiting for" and "lost the connection" lines on screen first).
    pub rejoiner_delay_s: u64,
    /// When the first joiner's exit was seen (the delay counts from it).
    pub rejoiner_seen: Option<std::time::Instant>,
    /// The scenario drives the screen's own controls: the walk to the free-game screen
    /// happens, the lobby opens only when the scenario clicks Create game or Join, and the
    /// joiner's Ready is its button (`mp_controls`).
    pub controls: bool,
    /// The UDP port the host binds (0: `Net.Port`).
    pub port: u16,
    /// The map the host picks (a file stem of `map\lanfreegame` or `map\lan`).
    pub map: Option<String>,
    /// The host's seat kinds, one letter per map seat: `h` open for a player, `c` a computer
    /// seat, `x` closed (absent: every seat open).
    pub seats: Option<String>,
    /// The host's team per seat (0 = none), in seat order.
    pub teams: Vec<u8>,
    /// A joiner's team for its own seat (0 = leave it).
    pub team: u8,
    /// The lobby's password (the host asks for it, a joiner gives it).
    pub password: String,
    /// One chat line this side says once a second player is in.
    pub chat: Option<String>,
    /// The shown player name (absent: `OPENFORCE_MP_NAME`, else the machine's user name).
    pub name: Option<String>,
    /// Stand in for another install's file in the join handshake (NET-01-01): `exe`,
    /// `gamedata` or `jobdata`. The engine's four checksum pairs are only failing when two
    /// machines run different files, which this machine has only one of; the tilt is the
    /// second install the way `mp.udp`'s tilt is the second build.
    pub alter: Option<String>,
    /// Stand in for a router that refuses the port (`set mp_router_refuses 403|606`): the
    /// internet step takes the recorded refusal and a recorded symmetric NAT instead of asking
    /// the router and the STUN servers.
    pub router_refuses: Option<u16>,
    /// A scenario's free game takes its character from the import folders too
    /// (`set freegame_saves sources`; a run without it reads its own save root alone).
    pub character_sources: bool,
    /// The placement fixture (NET-01-34): this many workers per human seat, added by
    /// every peer to its own world before the first tick.
    pub workers: u8,
    /// The same fixture's wood and stone per human seat, in both banks.
    pub stock: u32,
}

/// The placement fixture of a two-peer scenario (NET-01-34): every peer calls it on the
/// world it built, before the first tick, with the same `humans` (ascending) and seat table, so
/// both worlds take the same workers and goods. Returns the workers added.
fn seat_fixture(
    world: &mut sf_game::World,
    humans: &[u16],
    seats: &[SeatByte],
    workers: u8,
    stock: u32,
) -> usize {
    let mut added = 0;
    for &owner in humans {
        let Some(race) = seats
            .iter()
            .find(|s| s.kind == 0 && u16::from(s.owner) == owner)
            .map(|s| s.race)
        else {
            continue;
        };
        if stock > 0 {
            for bank in 0..2 {
                for good in [sf_game::rts::good::WOOD, sf_game::rts::good::STONE] {
                    world.rts.stocks.get_mut(owner).add(bank, good, stock);
                }
            }
        }
        let Some(cell) = world
            .avatar_of(owner)
            .and_then(|slot| world.figure(slot))
            .map(|f| f.cell)
        else {
            continue;
        };
        for _ in 0..workers {
            if world.place_free_worker(owner, race, cell).is_some() {
                added += 1;
            }
        }
    }
    added
}

/// What the internet step found about the way in, kept apart from the screen's words (the
/// network box composes them, [`LobbyNet::net_box`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct NetFacts {
    /// The addresses a joiner can type, as the box shows them.
    pub shown: Vec<String>,
    /// No port was opened: whether the player had switched the asking off, and the address the
    /// manual forward names (`None`: this PC has no IPv4 address to name).
    refused: Option<(bool, Option<String>)>,
    /// A port was opened: the protocol, the external port, the router's internet address.
    mapped: Option<(&'static str, u16, Option<Ipv4Addr>)>,
    /// The router has no IPv4 address of its own; this PC's route is IPv6.
    no_wan: bool,
    ipv6_only: bool,
    nat: Option<sf_net::punch::NatKind>,
    /// A joiner's target address.
    target: Option<String>,
    /// The long technical reason, the router hint and the ladder's stages.
    details: Vec<String>,
}

/// The router's kind in the player's language.
fn nat_text(kind: sf_net::punch::NatKind) -> String {
    tr(match kind {
        sf_net::punch::NatKind::Unknown => netbox::NAT_UNKNOWN,
        sf_net::punch::NatKind::Cone => netbox::NAT_CONE,
        sf_net::punch::NatKind::Symmetric => netbox::NAT_SYMMETRIC,
    })
}

/// Which side of the lobby this shell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The screen hosts the lobby for its chosen map.
    Host,
    /// The screen joined a host (by address, by join code or by LAN discovery).
    Join,
}

/// What the internet step still has to do on a later pump (after the screen drew the
/// "asking the router" line): the host maps its port and asks STUN; the joiner asks STUN and
/// punches toward the host's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InternetStep {
    Host,
    Join(Endpoints),
}

/// The hash of this install's copy of a map, by stem (0: no such file).
type MapHasher = Box<dyn Fn(&str) -> u64>;

/// A checkpoint the shell loads as a multiplayer session (MP-01-21): the session's socket and
/// roster, the epoch the loaded world starts, and the file the bytes were written to.
pub(crate) struct MpAttach {
    pub parts: MpParts,
    pub epoch: u8,
    pub file: PathBuf,
}

/// The shell's lobby.
pub(crate) struct LobbyNet {
    pub role: Role,
    /// The session socket (the host binds `Net.Port`; the joiner a free one), on every
    /// interface so a LAN peer reaches it.
    pub link: UdpLink,
    /// The host's state machine (`None` on the joiner).
    pub host: Option<Host>,
    /// The joiner's state machine (idle on the host).
    pub client: Client,
    /// This player's shown name.
    pub name: String,
    /// The chat lines this side shows (the owner number and the text), oldest first.
    pub chat: Vec<(u8, String)>,
    /// The `waiting for <name>` line, refreshed every pump.
    pub waiting: Option<String>,
    /// The handshake's identity (MP-01-13, NET-01-01): the rules hash, the map file's hash
    /// (the host's; the joiner's own copy of the announced map once the `Announce` named it)
    /// and the install's three file hashes - the executable, `gamedata.cff`, `jobdata.des`.
    pub identity: sf_net::lobby::Identity,
    /// When each joined player was last heard (a pump frame), for the lobby's removal of a
    /// player who left (NET-01-10).
    pub last_heard: std::collections::BTreeMap<u8, u64>,
    /// The joiner's target: the host's address, or `None` until LAN discovery named one.
    pub join_addr: Option<SocketAddr>,
    /// The UDP port this lobby's discovery search asks: the host's bound port, or the joiner's
    /// configured `Net.Port` (0 before it is set: `DEFAULT_MP_PORT`).
    pub lobby_port: u16,
    /// Every address a typed target resolved to, in the order a join tries them (IPv6 first,
    /// then IPv4; MP-01-23). `join_addr` is the one the current Hello and unicast Discover go
    /// to; an empty list means the target was a join code or a LAN search.
    pub join_targets: Vec<SocketAddr>,
    /// Which of `join_targets` is current, and the pump frame it was taken on.
    join_try: usize,
    candidate_since: u64,
    /// The current target already had its unicast `Discover` (a new target asks again at once).
    target_probed: bool,
    /// The addresses a joiner can type for this host (`sf_net::addrs::host_addresses`, both
    /// families in their typable form), shown in the lobby's notice and read by `lobby.addresses`.
    pub host_addrs: Vec<String>,
    /// The map the lobby runs (the host's choice; the joiner's copy of it).
    pub map_stem: String,
    /// The password a joiner gives.
    pub password: String,
    /// The joiner's refusal, readable (the host's reason and text).
    pub refusal: Option<String>,
    /// The original's own sentence for the refusal, a UI string (UI-01-368): shown before ours.
    refusal_text: Option<u16>,
    /// The host's display name as its `Announce` gave it (for the handover file; MODREPO-01-143).
    pub host_name: String,
    /// The joiner chose "Join anyway" on the mod warning: further Hellos carry the override
    /// (owner 2026-12-20).
    pub mods_override: bool,
    /// A passing line about the network (a step in progress, an answer to what the player did).
    pub notice: Option<String>,
    /// What the internet step found.
    pub facts: NetFacts,
    /// The scenario's stand-in for a refusing router ([`MpOptions::router_refuses`]).
    pub router_refuses: Option<u16>,
    /// The first-run firewall line (shown under the notice until the lobby closes).
    pub firewall: Option<String>,
    /// This player's hero blob (`sf_net::hero`).
    pub hero: Vec<u8>,
    /// What this side still has to say once joined.
    pub team_wish: u8,
    /// The joiner's own race pick (0 = none made, FACTION-02-4).
    pub race_wish: u8,
    /// The start the joiner picked (FACTION-02-6), until another player turns out to hold it.
    pub start_wish: Option<u8>,
    pub chat_wish: Option<String>,
    /// The joiner's own Ready (its button, or the unattended path's).
    pub ready_wish: bool,
    /// Whether the game was started (the seed the host rolled).
    pub started: Option<u64>,
    /// This side has started its game from the lobby (MP-01-20b).
    pub launched: bool,
    /// The "waiting for the hero" line was told once.
    hero_wait_told: bool,
    /// The scenario's joiner child has been spawned; its process and, once it ended, its
    /// exit code (the two-window proof waits for it: `mp.joiner_exit`).
    pub spawn_done: bool,
    pub joiner: Option<std::process::Child>,
    pub joiner_exit: Option<i32>,
    /// The pump counter (resends and probes are paced by it).
    pub frames: u64,
    /// The host's UPnP mapping, removed when the lobby is dropped (`PortGuard`'s drop).
    pub port_guard: Option<sf_net::portmap::PortGuard>,
    /// The joiner's hash of its own copy of a map (`None`: the map hash stays as set).
    map_hasher: Option<MapHasher>,
    /// The joiner learned the host's map (its `Announce`) and said Hello.
    announced: bool,
    /// The join code's session nonce (the host's roll; the joiner echoes the host's).
    nonce: u32,
    /// The code this side hands the other player (the host's join code, the joiner's
    /// answer code).
    pub code: Option<String>,
    /// The other side's endpoints the punch probes, and the rounds left.
    punch: Option<(Endpoints, u32)>,
    /// The internet step and the pump frame it runs on.
    internet: Option<(InternetStep, u64)>,
    /// The STUN servers (`Net.StunServers`) and whether the host asks the router (`Net.Upnp`).
    stun_servers: Vec<String>,
    upnp: bool,
    /// A gateway the port ladder must use instead of searching (the tests' loopback PCP
    /// server; `None` searches, as a player's machine does).
    portmap_gateway: Option<Ipv4Addr>,
    /// The pump frame the join started on (the "no answer" line is timed from it).
    join_started: u64,
    /// This joiner rejoins a running game (the host's `Welcome` named a start tick, MP-01-21):
    /// it takes the world by transfer instead of building it from the lobby.
    pub rejoin: bool,
    receiver: Receiver,
    /// The host's checkpoint, whole and committed: `(epoch, tick, bytes)`.
    pub resume: Option<(u8, u64, Vec<u8>)>,
    /// The checkpoint's progress in percent while it arrives.
    pub transfer_percent: Option<u32>,
    /// Datagrams received while rejoining, by kind (the log's line says what the host sent).
    rx_kinds: std::collections::BTreeMap<u8, u32>,
}

/// The files the join handshake hashes beside the map (NET-01-01): the executable and the
/// install's two data files, in the order `set mp_alter` names them.
const IDENTITY_FILES: [&str; 3] = ["exe", "gamedata", "jobdata"];

/// The scenario's stand-in for another install (`set mp_alter <file>`, NET-01-01): the named
/// file's hash is tilted by one bit, so the host's check sees a peer whose file differs - the
/// second install this machine does not have, as `mp.udp`'s tilt is the second build. A name that
/// is no file of the handshake changes nothing (the caller says so in the log).
fn alter_identity(identity: &mut sf_net::lobby::Identity, which: &str) -> bool {
    let Some(file) = IDENTITY_FILES.iter().position(|f| *f == which) else {
        return false;
    };
    let hash = match file {
        0 => &mut identity.exe,
        1 => &mut identity.gamedata,
        _ => &mut identity.jobdata,
    };
    *hash ^= 1;
    true
}

fn bind_any(port: u16) -> R<UdpLink> {
    // MP-01-23: the listener takes both families from the same port, so a joiner of either
    // family reaches the same lobby (a Windows host is two sockets, a Linux one dual-stack).
    UdpLink::listen(port).map_err(|e| {
        err(
            ErrorKind::Io,
            format!("the lobby's socket (UDP {port}): {e}"),
        )
    })
}

impl LobbyNet {
    fn new(role: Role, link: UdpLink, name: &str) -> Self {
        LobbyNet {
            role,
            link,
            host: None,
            client: Client::new(),
            name: name.to_string(),
            chat: Vec::new(),
            waiting: None,
            identity: sf_net::lobby::Identity::default(),
            last_heard: std::collections::BTreeMap::new(),
            join_addr: None,
            join_targets: Vec::new(),
            lobby_port: 0,
            join_try: 0,
            candidate_since: 0,
            target_probed: false,
            host_addrs: Vec::new(),
            map_stem: String::new(),
            password: String::new(),
            refusal: None,
            refusal_text: None,
            host_name: String::new(),
            mods_override: false,
            notice: None,
            facts: NetFacts::default(),
            router_refuses: None,
            firewall: None,
            hero: Vec::new(),
            team_wish: 0,
            race_wish: 0,
            start_wish: None,
            chat_wish: None,
            ready_wish: false,
            started: None,
            launched: false,
            hero_wait_told: false,
            spawn_done: false,
            joiner: None,
            joiner_exit: None,
            frames: 0,
            port_guard: None,
            map_hasher: None,
            announced: false,
            nonce: 0,
            code: None,
            punch: None,
            internet: None,
            stun_servers: Vec::new(),
            upnp: false,
            portmap_gateway: None,
            join_started: 0,
            rejoin: false,
            receiver: Receiver::default(),
            resume: None,
            transfer_percent: None,
            rx_kinds: std::collections::BTreeMap::new(),
        }
    }

    /// The host's lobby: bind the session port and build the state machine over the setup
    /// the free-game screen chose.
    pub fn host(
        setup: Setup,
        name: &str,
        port: u16,
        identity: sf_net::lobby::Identity,
        seed: u64,
    ) -> R<Self> {
        let link = bind_any(port)?;
        let mut host = Host::new(setup, name.to_string(), identity, seed);
        host.auto_start = false;
        let mut net = LobbyNet::new(Role::Host, link, name);
        net.lobby_port = net.link.local_addr().port();
        net.map_stem = host.setup.map_stem.clone();
        net.host = Some(host);
        net.identity = identity;
        net.nonce = u32::try_from(seed & 0xFFFF_FFFF).unwrap_or(1).max(1);
        Ok(net)
    }

    /// The joiner's lobby: a free socket; the host's address comes from the setting, the
    /// join code or the discovery probe.
    pub fn join(name: &str) -> R<Self> {
        Ok(LobbyNet::new(Role::Join, bind_any(0)?, name))
    }

    /// The host asks the router for the port and the internet for its address on a later
    /// pump (MP-01-18): only when the player chose internet play - a LAN lobby never
    /// touches the network beyond its own segment.
    pub fn want_internet(&mut self, stun_servers: Vec<String>, upnp: bool) {
        self.stun_servers = stun_servers;
        self.upnp = upnp;
        self.notice = Some(tr(netbox::ASKING_ROUTER));
        let step = match self.role {
            Role::Host => InternetStep::Host,
            Role::Join => return,
        };
        self.internet = Some((step, self.frames + 2));
    }

    /// Point the port ladder at a gateway the tests stand up on loopback, instead of the
    /// machine's own router (a test never touches the owner's router settings).
    #[cfg(test)]
    pub fn force_gateway(&mut self, gateway: Ipv4Addr) {
        self.portmap_gateway = Some(gateway);
    }

    /// The joiner's internet join from the host's code: STUN for its own answer code, then
    /// the punch toward the host's endpoints and the join itself (on a later pump).
    pub fn join_code(&mut self, endpoints: Endpoints, stun_servers: Vec<String>) {
        self.stun_servers = stun_servers;
        self.nonce = endpoints.nonce;
        self.notice = Some(tr(netbox::ASKING_STUN));
        self.internet = Some((InternetStep::Join(endpoints), self.frames + 2));
    }

    /// The host's internet step: the port ladder (UPnP, then PCP/NAT-PMP, then the manual
    /// forward), the STUN survey on the session socket, and the join code the players copy.
    /// What it found goes into [`NetFacts`] (the lobby's network box); every stage, the advice
    /// and the code go to the log (lane upnp19: the owner's report was a silent failure at the
    /// first stage; netui29: the advice and the code were cut off the screen).
    fn open_internet(&mut self, seed: u64) -> Vec<String> {
        let port = self.link.local_addr().port();
        let mut log = Vec::new();
        let forced = self
            .router_refuses
            .and_then(|code| sf_net::portmap::recorded_refusal(code, port, FORCED_LOCAL));
        if forced.is_some() {
            self.nonce = FORCED_NONCE;
        }
        let is_forced = forced.is_some();
        let report = forced.or_else(|| {
            self.upnp.then(|| {
                sf_net::portmap::map_udp(
                    port,
                    &sf_net::portmap::Config {
                        upnp: true,
                        pcp: true,
                        gateway: self.portmap_gateway,
                        ms: NET_WAIT_MS * 2,
                    },
                )
            })
        });
        let internal = match &report {
            Some(report) => report.internal,
            None => sf_net::upnp::local_ipv4().ok(),
        };
        // A scenario's capture holds nothing of this machine (`screenpin`).
        let pinned = crate::scenario::screenpin::pinned();
        let shown = internal.map(|ip| if pinned { FORCED_LOCAL } else { ip }.to_string());
        let hide = |line: String| match (internal, &shown) {
            (Some(ip), Some(shown)) => line.replace(&ip.to_string(), shown),
            _ => line,
        };
        self.facts.refused = None;
        self.facts.mapped = None;
        self.facts.details.clear();
        match &report {
            Some(report) => {
                // Every stage of the ladder, with its result: a player reads why it stopped.
                for line in report.lines() {
                    log.push(format!("port map: {line}"));
                }
                match report.mapping.clone() {
                    Some(mapping) => {
                        self.facts.mapped =
                            Some((mapping.rung(), mapping.external, mapping.address));
                        self.port_guard = Some(sf_net::portmap::PortGuard::new(mapping));
                    }
                    None => {
                        self.facts.refused = Some((false, shown.clone()));
                        if let Some(why) = report.failure() {
                            self.facts.details.push(hide(format!("router: {why}")));
                        }
                        self.facts.details.push(tr(netbox::FRITZ_HINT));
                    }
                }
                self.facts
                    .details
                    .extend(report.lines().into_iter().map(hide));
            }
            None => {
                log.push("port map: skipped (Net.Upnp is off)".to_string());
                self.facts.refused = Some((true, shown.clone()));
            }
        }
        if self.facts.refused.is_some() {
            log.push(format!(
                "port map: advice: {}",
                sf_net::portmap::manual_forward(port, internal)
            ));
            log.push(format!("port map: hint: {}", sf_net::portmap::FRITZ_HINT));
        }
        // A machine whose only route is IPv6 (MP-01-23): UPnP, PCP and the join code carry
        // IPv4 endpoints, so no join code can name a reachable one; the LAN address still
        // works and IPv6 needs no forwarded port.
        if !is_forced && sf_net::upnp::local_ipv4().is_err() {
            if let Ok(addr) = sf_net::upnp::local_address() {
                self.facts.ipv6_only = true;
                log.push(format!(
                    "port map: this machine's route is {addr}, an IPv6 address: UPnP, PCP and \
                     the join code are IPv4"
                ));
            }
        }
        let (mapped, kind) = if is_forced {
            (
                Some(SocketAddr::new(
                    IpAddr::V4(FORCED_MAPPED.0),
                    FORCED_MAPPED.1,
                )),
                sf_net::punch::NatKind::Symmetric,
            )
        } else {
            let servers = self.stun_servers.clone();
            self.link.stun_survey(&servers, NET_WAIT_MS, seed)
        };
        self.facts.nat = Some(kind);
        log.push(format!(
            "STUN: {} ({kind:?}): {}",
            mapped.map_or_else(|| "no server answered".to_string(), |a| a.to_string()),
            kind.notice()
        ));
        // A mapping on a line without an IPv4 address of its own (DS-Lite / carrier NAT)
        // forwards to the carrier's CGNAT, which the internet cannot reach: say so instead of
        // letting the player wonder why the code times out.
        self.facts.no_wan = self
            .port_guard
            .as_ref()
            .and_then(sf_net::portmap::PortGuard::mapping)
            .is_some_and(|m| m.address.is_none());
        let code = self.make_code(mapped);
        log.push(format!("join code: {code}"));
        self.code = Some(code);
        self.notice = None;
        log
    }

    /// The joiner's internet step: STUN on its own socket (its answer code), the target the
    /// code names (the LAN endpoint when both sit behind the same router), the punch, and
    /// the join.
    fn join_internet(&mut self, host: Endpoints, seed: u64) {
        let servers = self.stun_servers.clone();
        let (mapped, kind) = self.link.stun_survey(&servers, NET_WAIT_MS, seed);
        let same_router =
            matches!(mapped, Some(SocketAddr::V4(v4)) if v4.ip().octets() == host.external);
        let internet = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::from(host.external)),
            host.external_port,
        );
        let lan = SocketAddr::new(IpAddr::V4(Ipv4Addr::from(host.local)), host.local_port);
        let no_internet = host.external_port == 0 || host.external == [0; 4];
        let no_lan = host.local_port == 0 || host.local == [0; 4];
        let target = if no_lan || (!no_internet && !same_router) {
            internet
        } else {
            lan
        };
        let code = self.make_code(mapped);
        self.code = Some(code.clone());
        self.punch = Some((host, PUNCH_ROUNDS));
        self.link.punch(&host, PUNCH_PROBES);
        self.facts.nat = Some(kind);
        self.facts.target = Some(target.to_string());
        self.notice = None;
        self.join_addr = Some(target);
        self.join_targets.clear();
        self.join_try = 0;
        self.candidate_since = self.frames;
        self.target_probed = false;
        self.join_started = self.frames;
    }

    /// This side's code: what STUN saw (or nothing) and the session socket's LAN address.
    fn make_code(&self, mapped: Option<SocketAddr>) -> String {
        let port = self.link.local_addr().port();
        let local = if self.router_refuses.is_some() {
            FORCED_LOCAL.octets()
        } else {
            sf_net::upnp::local_ipv4()
                .map(|ip| ip.octets())
                .unwrap_or([0; 4])
        };
        let (external, external_port) = match mapped {
            Some(SocketAddr::V4(v4)) => (v4.ip().octets(), v4.port()),
            _ => ([0; 4], 0),
        };
        sf_net::punch::encode_code(&Endpoints {
            external,
            external_port,
            local,
            local_port: port,
            nonce: self.nonce,
        })
    }

    /// The join request (resent until the host answers; the nonce makes a resend the same
    /// request). It carries this side's hash of its own copy of the announced map.
    pub fn say_hello(&mut self) {
        let Some(addr) = self.join_addr else {
            return;
        };
        self.link.set_peer(HOST, addr);
        if let Some(frame) = self.client.hello_with_override(
            self.identity,
            1,
            &self.name,
            &self.password,
            self.mods_override,
        ) {
            self.link.send(HOST, &frame);
        }
    }

    /// The host's map, learned from its `Announce`: the joiner hashes its own copy and says
    /// Hello with it (the host refuses a missing or different file, MP-01-19).
    fn learn_map(&mut self, stem: &str) {
        self.map_stem = stem.to_string();
        if let Some(hasher) = &self.map_hasher {
            self.identity.map = hasher(stem);
        }
        self.announced = true;
        self.say_hello();
    }

    /// Pump the network: what arrived this frame, answered; the lines it made for the log.
    pub fn pump(&mut self) -> Vec<String> {
        self.frames += 1;
        let mut notes = Vec::new();
        if let Some((step, at)) = self.internet {
            if self.frames >= at {
                self.internet = None;
                let seed = u64::from(self.nonce) ^ self.frames;
                match step {
                    InternetStep::Host => notes.extend(self.open_internet(seed)),
                    InternetStep::Join(endpoints) => self.join_internet(endpoints, seed),
                }
            }
        }
        // The punch: a round of probes now and then until the peer answers or the rounds
        // run out.
        if self.frames.is_multiple_of(RESEND_FRAMES) {
            if let Some((endpoints, rounds)) = self.punch.as_mut() {
                let endpoints = *endpoints;
                *rounds = rounds.saturating_sub(1);
                if *rounds == 0 {
                    self.punch = None;
                }
                self.link.punch(&endpoints, PUNCH_PROBES);
            }
        }
        notes.extend(match self.role {
            Role::Host => self.pump_host(),
            Role::Join => self.pump_join(),
        });
        self.waiting = match self.role {
            Role::Host => self.host.as_ref().and_then(Host::waiting),
            Role::Join => self.setup().and_then(|s| waiting_of(&s)),
        };
        notes
    }

    fn pump_host(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let Some(mut host) = self.host.take() else {
            return notes;
        };
        // The players' datagrams first (they are registered by owner number), at most
        // PUMP_BUDGET of them: the rest wait in the socket for the next frame.
        let mut budget = PUMP_BUDGET;
        let mut chat_notes = 0usize;
        let mut chat_suppressed = 0usize;
        while budget > 0 {
            let Some((from, bytes)) = self.link.recv() else {
                break;
            };
            budget -= 1;
            let Ok(message) = sf_net::proto::decode(&bytes) else {
                continue;
            };
            if let Message::Chat { text, .. } = &message {
                if chat_notes < PUMP_CHAT_NOTES {
                    notes.push(format!("LAN: {}: {text}", from.0));
                    chat_notes += 1;
                } else {
                    chat_suppressed += 1;
                }
            }
            // Any word from a joined player keeps its seat (NET-01-10).
            if let Ok(player) = u8::try_from(from.0) {
                if host.players.iter().any(|p| p.player == player) {
                    self.last_heard.insert(player, self.frames);
                }
            }
            for (to, frame) in host.handle(from, &message) {
                self.link.send(to, &frame);
            }
        }
        if chat_suppressed > 0 {
            notes.push(format!(
                "LAN: {chat_suppressed} more chat lines this frame (not shown)"
            ));
        }
        // The strangers: discovery, the punch's probes, the join requests.
        let announce = self.announce(&host);
        for (addr, bytes) in self.link.take_visitors() {
            let Ok(message) = sf_net::proto::decode(&bytes) else {
                continue;
            };
            match &message {
                Message::Discover { magic, version, .. } => {
                    if *magic == MAGIC && *version == PROTOCOL_VERSION {
                        if let Ok(frame) = sf_net::proto::encode_message(&announce) {
                            self.link.reply(addr, &frame);
                        }
                    }
                }
                Message::Ping { nonce } => {
                    if let Ok(frame) =
                        sf_net::proto::encode_message(&Message::Pong { nonce: *nonce })
                    {
                        self.link.reply(addr, &frame);
                    }
                }
                Message::Hello { name, .. } => {
                    let out = host.handle(VISITOR, &message);
                    if let Some(player) = host.admitted {
                        self.link.set_peer(PeerId(u16::from(player)), addr);
                        self.last_heard.insert(player, self.frames);
                        notes.push(format!("LAN: {name} joined as player {player}"));
                    } else {
                        notes.push(format!("LAN: {name} was refused"));
                    }
                    for (to, frame) in out {
                        if to == VISITOR {
                            self.link.reply(addr, &frame);
                        } else {
                            self.link.send(to, &frame);
                        }
                    }
                }
                _ => {}
            }
        }
        // A joined player who fell silent loses its seat (NET-01-10): the engine's host drops
        // a client that left from its list; here the silence is what tells the host, since a
        // closed process sends nothing (MP-01-22's 10 s is the threshold the session uses).
        let gone: Vec<(u8, String)> = host
            .players
            .iter()
            .filter(|p| p.player != host.me)
            .filter(|p| {
                self.frames
                    .saturating_sub(self.last_heard.get(&p.player).copied().unwrap_or(0))
                    >= DROP_SILENT_FRAMES
            })
            .map(|p| (p.player, p.name.clone()))
            .collect();
        for (player, name) in gone {
            for (to, frame) in host.leave(player) {
                self.link.send(to, &frame);
            }
            self.last_heard.remove(&player);
            self.link.forget(PeerId(u16::from(player)));
            notes.push(format!(
                "LAN: {name} left (no word for {} s): the seat is open again",
                DROP_SILENT_FRAMES / 60
            ));
        }
        // The host's own chat line, once a second player is in.
        if host.players.len() >= 2 {
            if let Some(text) = self.chat_wish.take() {
                for (to, frame) in host.say(&text) {
                    self.link.send(to, &frame);
                }
            }
        }
        self.chat = host.chat.clone();
        self.host = Some(host);
        notes
    }

    fn pump_join(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let due = self.frames.is_multiple_of(RESEND_FRAMES);
        // MP-01-23: a target that resolved to several addresses gets each one for
        // CANDIDATE_FRAMES before the next is tried (IPv6 first, then IPv4), so a host that
        // listens on only one family is found without waiting out the join's timeout. Once
        // the host announced itself, its address stays.
        if !self.announced && self.client.player().is_none() && self.join_targets.len() > 1 {
            while self.join_try + 1 < self.join_targets.len()
                && self.frames.saturating_sub(self.candidate_since) >= CANDIDATE_FRAMES
            {
                self.join_try += 1;
                self.join_addr = self.join_targets.get(self.join_try).copied();
                self.candidate_since = self.frames;
                self.target_probed = false;
                if let Some(addr) = self.join_addr {
                    notes.push(format!("LAN: trying {addr}"));
                }
            }
        }
        if self.internet.is_none() && self.join_addr.is_none() && self.frames % PROBE_FRAMES == 1 {
            if let Ok(mut probe) = Discovery::new() {
                let port = if self.lobby_port != 0 {
                    self.lobby_port
                } else {
                    crate::shell::DEFAULT_MP_PORT
                };
                if let Ok(found) = probe.probe_lan(port, 150, &self.name) {
                    if let Some(f) = found.first() {
                        notes.push(format!("LAN: found {} at {}", f.name, f.addr));
                        self.join_addr = Some(f.addr);
                        self.learn_map(&f.map_stem);
                    }
                }
            }
        }
        // Before the Hello: ask the host itself what it runs (a unicast `Discover`), so the
        // Hello carries this side's hash of that map.
        if let (Some(addr), false) = (self.join_addr, self.announced) {
            if due || self.frames == self.join_started + 1 || !self.target_probed {
                self.target_probed = true;
                let ask = Message::Discover {
                    magic: MAGIC,
                    version: PROTOCOL_VERSION,
                    name: self.name.clone(),
                };
                if let Ok(frame) = sf_net::proto::encode_message(&ask) {
                    self.link.reply(addr, &frame);
                }
            }
        }
        for (addr, bytes) in self.link.take_visitors() {
            let Ok(message) = sf_net::proto::decode(&bytes) else {
                continue;
            };
            match message {
                Message::Announce {
                    magic,
                    version,
                    map_stem,
                    name,
                    ..
                } if magic == MAGIC && !self.announced && Some(addr) == self.join_addr => {
                    if version == PROTOCOL_VERSION {
                        self.host_name = name;
                        self.learn_map(&map_stem);
                    } else {
                        self.refusal_text = Some(0x1BA8);
                        self.refusal = Some(format!(
                            "the host speaks protocol {version}, this game {PROTOCOL_VERSION}: a different version"
                        ));
                    }
                }
                Message::Ping { nonce } => {
                    if let Ok(frame) = sf_net::proto::encode_message(&Message::Pong { nonce }) {
                        self.link.reply(addr, &frame);
                    }
                }
                _ => {}
            }
        }
        // At most PUMP_BUDGET datagrams this pump (see `pump_host`); the rest wait in
        // the socket for the next frame.
        let mut budget = PUMP_BUDGET;
        while budget > 0 {
            let Some((_, bytes)) = self.link.recv() else {
                break;
            };
            budget -= 1;
            let Ok(message) = sf_net::proto::decode(&bytes) else {
                continue;
            };
            if self.rejoin {
                *self.rx_kinds.entry(message.kind()).or_default() += 1;
            }
            match &message {
                Message::Welcome {
                    player, start_tick, ..
                } => {
                    if self.client.player().is_none() {
                        self.punch = None;
                        // A start tick says the game already runs: this is a return to it
                        // (MP-01-21), the world comes by transfer.
                        if *start_tick > 0 {
                            self.rejoin = true;
                            self.notice = Some(
                                "The game is running: taking your seat back, receiving the world ..."
                                    .to_string(),
                            );
                            notes.push(format!("LAN: rejoining as player {player}"));
                        } else {
                            notes.push(format!("LAN: joined as player {player}"));
                        }
                    }
                }
                Message::Refused { reason, text } => {
                    let line = format!("the host refused: {text} ({reason:?})");
                    notes.push(format!("LAN: {line}"));
                    self.refusal = Some(line);
                    self.refusal_text = refusal_string(*reason, self.identity.map == 0);
                    // The host sends its ModList with the mod warning; ask when it was lost.
                    if *reason == sf_net::proto::Refusal::Mods && self.client.mod_list.is_none() {
                        if let Some(frame) = self.client.request_mod_list() {
                            self.link.send(HOST, &frame);
                        }
                    }
                }
                Message::Start { seed, .. } => self.started = Some(*seed),
                Message::SaveOffer { .. } | Message::SaveChunk { .. } if self.rejoin => {
                    for ack in self.receiver.handle(&message) {
                        self.send(&ack);
                    }
                    self.transfer_percent = self.receiver.incoming().map(|c| {
                        let (have, total) = c.progress();
                        u32::try_from(have * 100 / total.max(1)).unwrap_or(100)
                    });
                    if let Some(percent) = self.transfer_percent {
                        self.notice = Some(format!(
                            "The game is running: receiving the world from the host, {percent} %"
                        ));
                    }
                }
                // The heartbeat of a session that already runs (the host's): answered, so the
                // host sees this peer alive while it takes the world in.
                Message::Ping { nonce } if self.rejoin => {
                    self.send(&Message::Pong { nonce: *nonce });
                }
                Message::Resume { epoch, go } if self.rejoin => {
                    if *go && self.resume.is_some() {
                        // The go is sent three times at once and then until this side speaks:
                        // the world is committed already.
                    } else if *go {
                        match self.receiver.commit(*epoch) {
                            Ok((tick, blob)) => {
                                notes.push(format!(
                                    "LAN: the host's world arrived (epoch {epoch}, tick {tick}, {} bytes)",
                                    blob.len()
                                ));
                                self.resume = Some((*epoch, tick, blob));
                            }
                            Err(e) => notes.push(format!(
                                "LAN: the host said go for epoch {epoch}, but the world is not whole here: {e}"
                            )),
                        }
                    } else {
                        self.receiver.abort(*epoch);
                        self.transfer_percent = None;
                        self.refusal =
                            Some("The host gave up sending the game; try Join again.".to_string());
                    }
                }
                _ => {}
            }
            self.client.handle(&message);
        }
        // A rejoin that waits for the host's go says what it has heard, now and then (the log).
        if self.rejoin && self.frames.is_multiple_of(2000) {
            notes.push(format!(
                "LAN: rejoining - datagrams by kind so far {:?}, world {}",
                self.rx_kinds,
                self.transfer_percent
                    .map_or("not started".to_string(), |p| format!("{p} %"))
            ));
        }
        self.chat = self.client.chat.clone();
        if let Some((_, setup)) = self.client.setup.as_ref() {
            self.map_stem = setup.map_stem.clone();
        }
        match self.client.player() {
            None if self.refusal.is_none() && self.announced && due => self.say_hello(),
            None => {
                let silent = self.frames.saturating_sub(self.join_started) > NO_ANSWER_FRAMES;
                if silent
                    && self.refusal.is_none()
                    && self.join_addr.is_some()
                    && self.internet.is_none()
                {
                    let addr = self.join_addr.map(|a| a.to_string()).unwrap_or_default();
                    self.refusal_text = Some(0x1B7F);
                    self.refusal = Some(format!(
                        "no answer from {addr}: the host is not running, a firewall drops UDP, or the routers do not pass the punch (a symmetric NAT); try LAN play or direct IP with a forwarded port"
                    ));
                }
            }
            // A rejoin has no lobby left to answer: the hero, the team and the ready flag are in
            // the world the host sends.
            Some(_) if self.rejoin => {}
            Some(me) => {
                // A start another player holds is refused for good: the wish does not wait for it.
                if let (Some(start), Some(setup)) = (self.start_wish, self.setup()) {
                    let held = setup.slots.get(usize::from(start)).is_none_or(|s| {
                        s.kind == 0
                            && s.owner != me
                            && setup.players.iter().any(|p| p.player == s.owner)
                    });
                    if held {
                        self.start_wish = None;
                        notes.push("LAN: another player holds that start".to_string());
                    }
                }
                // What the host has not confirmed yet is said again (UDP is lossy).
                let (hero_known, ready_known, team_known, race_known, start_known) = self
                    .setup()
                    .map(|s| {
                        let entry = s.players.iter().find(|p| p.player == me);
                        let seat = s.slots.iter().find(|x| x.kind == 0 && x.owner == me);
                        (
                            entry.is_some_and(|p| p.hero_len != 0),
                            entry.is_some_and(|p| p.ready) == self.ready_wish,
                            self.team_wish == 0 || seat.map(|x| x.team) == Some(self.team_wish),
                            self.race_wish == 0 || seat.map(|x| x.race) == Some(self.race_wish),
                            self.start_wish.is_none_or(|to| {
                                s.slots
                                    .get(usize::from(to))
                                    .is_some_and(|x| x.kind == 0 && x.owner == me)
                            }),
                        )
                    })
                    .unwrap_or((false, false, false, false, false));
                let first = self.frames % RESEND_FRAMES == 1 || due;
                if !hero_known && first {
                    let mut out = Vec::new();
                    sf_net::lobby::hero_frames(me, &self.hero, HOST, &mut out);
                    for (to, frame) in out {
                        self.link.send(to, &frame);
                    }
                }
                if !team_known && first {
                    self.send(&Message::Team {
                        player: me,
                        team: self.team_wish,
                    });
                }
                if !race_known && first {
                    self.send(&Message::Race {
                        player: me,
                        race: self.race_wish,
                    });
                }
                if let (false, true, Some(start)) = (start_known, first, self.start_wish) {
                    self.send(&Message::StartPoint { player: me, start });
                }
                // Say it every resend tick until the host's setup lists it: a single lost
                // datagram or a missed setup broadcast must not leave the joiner thinking the
                // host already knows (the host waits for it, the joiner waits for the broadcast).
                // The host's own start check still waits for every hero (Host::maybe_auto_start).
                if !ready_known && first {
                    self.send(&Message::Ready {
                        player: me,
                        ready: self.ready_wish,
                    });
                }
                if self.setup().is_some_and(|s| s.players.len() >= 2) {
                    if let Some(text) = self.chat_wish.take() {
                        self.send(&Message::Chat {
                            player: me,
                            to: sf_net::proto::CHAT_ALL,
                            text,
                        });
                    }
                }
                // The lobby heartbeat (NET-01-10): a player with nothing left to say keeps its
                // seat by being heard, so the host's silence rule only catches a closed process.
                if self.frames.is_multiple_of(LOBBY_HEARTBEAT_FRAMES) {
                    self.send(&Message::Ping { nonce: self.frames });
                }
            }
        }
        notes
    }

    fn send(&mut self, message: &Message) {
        if let Ok(frame) = sf_net::proto::encode_message(message) {
            self.link.send(HOST, &frame);
        }
    }

    /// Send what a host-side call returned.
    fn send_all(&mut self, out: Vec<(PeerId, Vec<u8>)>) {
        for (to, frame) in out {
            self.link.send(to, &frame);
        }
    }

    /// Say a chat line. On the host a pasted answer code is not said: it starts the punch
    /// toward the joiner (MP-01-18; a code of another lobby is refused readably).
    pub fn say(&mut self, text: &str) {
        if self.role == Role::Host {
            if let Ok(endpoints) = sf_net::punch::decode_code(text) {
                if endpoints.nonce == self.nonce {
                    self.punch = Some((endpoints, PUNCH_ROUNDS));
                    self.link.punch(&endpoints, PUNCH_PROBES);
                    self.notice = Some(tr(netbox::PUNCHING));
                } else {
                    self.notice = Some(tr(netbox::OTHER_LOBBY));
                }
                return;
            }
            let said = self
                .host
                .as_mut()
                .map(|host| (host.say(text), host.chat.clone()));
            if let Some((out, chat)) = said {
                self.send_all(out);
                self.chat = chat;
            }
        } else if let Some(me) = self.client.player() {
            self.send(&Message::Chat {
                player: me,
                to: sf_net::proto::CHAT_ALL,
                text: text.chars().take(sf_net::proto::MAX_TEXT).collect(),
            });
        }
    }

    /// A seat's team from the screen: the host sets its own seat's and the computer seats';
    /// a joiner asks for its own.
    pub fn set_team(&mut self, seat: usize, team: u8) {
        match self.role {
            Role::Host => {
                if let Some(host) = self.host.as_mut() {
                    let out = host.set_team(seat, team);
                    self.send_all(out);
                }
            }
            Role::Join => {
                self.team_wish = team;
                if let Some(me) = self.client.player() {
                    self.send(&Message::Team { player: me, team });
                }
            }
        }
    }

    /// The host's team limit from the stage's box (MAP-01-15, `0x00994120` case 1): the host's
    /// state machine rebuilds the seats from the map's section for the new limit and broadcasts
    /// the setup. A limit the map has no section for, or whose section cannot seat every player
    /// and computer now in the lobby, is refused with a notice (nothing is lost).
    pub fn set_team_limit(&mut self, limit: u8) {
        let Some(host) = self.host.as_mut() else {
            return;
        };
        let before = host.setup.team_limit;
        let out = host.set_team_limit(limit);
        if host.setup.team_limit == before && limit.min(sf_net::lobby::MAX_TEAMS) != before {
            self.notice = Some(format!(
                "team limit {limit} not taken: this map has no section for it that seats every player"
            ));
        }
        self.send_all(out);
    }

    /// The host's player limit (`0x19C1`): the joiner has no copy of it.
    pub fn player_limit(&self) -> u8 {
        self.host
            .as_ref()
            .and_then(|h| h.player_limit())
            .unwrap_or(0)
    }

    /// A computer seat's difficulty from the host's screen.
    pub fn set_level(&mut self, seat: usize, level: u8) {
        if let Some(host) = self.host.as_mut() {
            let out = host.set_seat_level(seat, level);
            self.send_all(out);
        }
    }

    /// A seat's race from the screen (FACTION-02-4): the host sets it, a joiner asks for its own
    /// seat's; the setup's seat byte carries it to every peer.
    pub fn set_race(&mut self, seat: usize, race: u8) {
        match self.role {
            Role::Host => {
                if let Some(host) = self.host.as_mut() {
                    let out = host.set_seat_race(seat, race);
                    self.send_all(out);
                }
            }
            Role::Join => {
                self.race_wish = race;
                if let Some(me) = self.client.player() {
                    self.send(&Message::Race { player: me, race });
                }
            }
        }
    }

    /// A start from the screen (FACTION-02-6): the host moves its own or a computer's seat, a
    /// joiner asks for its own. The reason when it cannot.
    pub fn set_start(&mut self, seat: usize, to: usize) -> Result<(), String> {
        match self.role {
            Role::Host => {
                let host = self.host.as_mut().ok_or("no lobby")?;
                let out = host.set_seat_start(seat, to)?;
                self.send_all(out);
            }
            Role::Join => {
                let start = u8::try_from(to).map_err(|e| e.to_string())?;
                self.start_wish = Some(start);
                if let Some(me) = self.client.player() {
                    self.send(&Message::StartPoint { player: me, start });
                }
            }
        }
        Ok(())
    }

    /// The host's seat kind from the screen (the reason when it cannot change).
    pub fn set_seat_kind(&mut self, seat: usize, kind: u8) -> Result<(), String> {
        let host = self.host.as_mut().ok_or("only the host sets the seats")?;
        let out = host.set_seat_kind(seat, kind)?;
        self.send_all(out);
        Ok(())
    }

    /// The joiner's Ready button: the wish flips and the pump says it until the host's
    /// setup shows it.
    pub fn toggle_ready(&mut self) {
        self.ready_wish = !self.ready_wish;
        if let Some(me) = self.client.player() {
            self.send(&Message::Ready {
                player: me,
                ready: self.ready_wish,
            });
        }
    }

    /// The host's `Announce`: the lobby's summary for the discovery answer.
    fn announce(&self, host: &Host) -> Message {
        Message::Announce {
            magic: MAGIC,
            version: PROTOCOL_VERSION,
            name: self.name.clone(),
            map_stem: self.map_stem.clone(),
            seats_used: u8::try_from(host.players.len()).unwrap_or(u8::MAX),
            seats_total: u8::try_from(host.setup.slots.iter().filter(|s| s.kind == 0).count())
                .unwrap_or(u8::MAX),
            players: host.players.iter().map(|p| p.name.clone()).collect(),
            password: host.password.is_some(),
            difficulty: host.setup.difficulty,
        }
    }

    /// The setup this lobby runs (the host's own; the joiner's newest copy).
    pub fn setup(&self) -> Option<Setup> {
        match self.role {
            Role::Host => self.host.as_ref().map(|h| h.setup.clone()),
            Role::Join => self.client.setup.as_ref().map(|(_, s)| s.clone()),
        }
    }

    /// The seat table as the lobby has it (the `mp.seats` probe's rows).
    pub fn seat_table(&self) -> Vec<SeatByte> {
        self.setup().map(|s| s.slots).unwrap_or_default()
    }

    /// This player's owner number (0 before the lobby assigned one).
    pub fn me(&self) -> u8 {
        match self.role {
            Role::Host => 1,
            Role::Join => self.client.player().unwrap_or(0),
        }
    }

    /// Every human player's hero card by owner (MP-01-20b): the blobs the lobby relayed plus
    /// this player's own. A blob that does not decode is left out (that seat then has no
    /// avatar; the lobby's CRC check makes it rare).
    pub fn hero_cards(&self) -> std::collections::BTreeMap<u16, sf_net::hero::HeroCard> {
        let mut blobs: std::collections::BTreeMap<u8, Vec<u8>> = std::collections::BTreeMap::new();
        if let Some(host) = self.host.as_ref() {
            for p in &host.players {
                if let Some(hero) = p.hero.as_ref() {
                    blobs.insert(p.player, hero.clone());
                }
            }
        }
        for (owner, blob) in &self.client.heroes {
            blobs.insert(*owner, blob.clone());
        }
        if self.me() != 0 {
            blobs.insert(self.me(), self.hero.clone());
        }
        blobs
            .into_iter()
            .filter_map(|(owner, blob)| {
                sf_net::hero::HeroCard::decode(&blob)
                    .ok()
                    .map(|card| (u16::from(owner), card))
            })
            .collect()
    }

    /// How many players are in.
    pub fn joined(&self) -> usize {
        self.setup().map_or(0, |s| s.players.len())
    }

    /// What the lobby's network box shows, in the player's language: the addresses, a refusal
    /// with what to do about it, the router's kind, then every other line. The code is the
    /// view's own ([`LobbyNet::code`]).
    pub(crate) fn net_box(&self) -> NetBox {
        let facts = &self.facts;
        let host = self.role == Role::Host;
        let port = self.link.local_addr().port();
        let mut net = NetBox {
            code_label: tr(if host {
                netbox::JOIN_CODE
            } else {
                netbox::ANSWER_CODE
            }),
            addresses: facts.shown.clone(),
            warning: self.refusal.clone(),
            nat: facts.nat.map(nat_text),
            details: facts.details.clone(),
            ..NetBox::default()
        };
        if let Some((off, internal)) = &facts.refused {
            if net.warning.is_none() {
                net.warning = Some(tr(if *off {
                    netbox::UPNP_OFF
                } else {
                    netbox::REFUSED
                }));
            }
            let to = internal.clone().unwrap_or_else(|| tr(netbox::THIS_PC));
            net.advice = Some(
                tr(netbox::MANUAL_FORWARD)
                    .replace("{port}", &port.to_string())
                    .replace("{ip}", &to),
            );
        }
        if facts.mapped.is_some()
            && !facts.no_wan
            && facts.nat == Some(sf_net::punch::NatKind::Symmetric)
        {
            if let Some(nat) = net.nat.as_mut() {
                nat.push(' ');
                nat.push_str(&tr(netbox::PORT_STILL_WORKS));
            }
        }
        net.notes.extend(self.notice.clone());
        if facts.no_wan {
            net.notes.push(tr(netbox::NO_WAN));
        }
        if facts.ipv6_only {
            net.notes.push(tr(netbox::IPV6_ONLY));
        }
        if let Some((rung, external, address)) = facts.mapped {
            net.notes.push(
                tr(netbox::MAPPED)
                    .replace("{port}", &external.to_string())
                    .replace("{rung}", rung),
            );
            if let Some(ip) = address {
                net.notes
                    .push(tr(netbox::INTERNET_ADDRESS).replace("{ip}", &ip.to_string()));
            }
        }
        if let (false, Some(target)) = (host, &facts.target) {
            net.notes
                .push(tr(netbox::JOINING).replace("{target}", target));
        }
        if self.code.is_some() {
            if host {
                net.notes.push(tr(netbox::SEND_CODE));
                net.notes.push(tr(netbox::HOST_HANGS));
            } else if self.client.player().is_none() {
                net.notes.push(tr(netbox::JOINER_HANGS));
            }
        }
        net.notes.extend(self.firewall.clone());
        net
    }
}

impl LobbyNet {
    /// Join anyway (owner 2026-12-20): the player saw the mod warning and accepts that the game
    /// may go out of sync. Sends a Hello with the override; the host admits it.
    pub fn join_anyway(&mut self) {
        self.mods_override = true;
        self.refusal = None;
        self.refusal_text = None;
        self.notice = None;
        self.say_hello();
    }
}

/// The join addresses the lobby screen shows: the first two that a joiner can type as they
/// are. An IPv6 link-local address (`fe80::`, with an interface scope that means something on
/// this machine only) is left to the log, unless nothing else exists.
fn screen_addresses(all: &[String]) -> Vec<String> {
    let typable: Vec<&str> = all
        .iter()
        .map(String::as_str)
        .filter(|a| !a.to_ascii_lowercase().starts_with("[fe80:"))
        .collect();
    let shown = if typable.is_empty() {
        all.iter().map(String::as_str).collect()
    } else {
        typable
    };
    shown.into_iter().take(2).map(str::to_string).collect()
}

/// The original's sentence for a refused join (0x00A173F0's table from the session's error codes
/// to UI strings; a map this side does not have is answered before the join, 0x00993460). `None`:
/// a check of ours the original has no words for.
fn refusal_string(reason: sf_net::proto::Refusal, no_map: bool) -> Option<u16> {
    use sf_net::proto::Refusal as R;
    match reason {
        R::Version => Some(0x1BA8),
        R::Map if no_map => Some(0x1BB7),
        R::Map => Some(0x1B7B),
        R::Full => Some(0x1B74),
        R::Password => Some(0x1B2F),
        R::Exe => Some(0x1BB2),
        R::Gamedata => Some(0x1BB3),
        R::Jobdata => Some(0x1BB4),
        R::SyncCheck | R::SyncCheckSteps => Some(0x1B8D),
        R::Rules | R::Seats | R::Other | R::Mods => None,
    }
}

/// Why the game cannot start yet, in the original's words (0x0098EC60, its table 0x00BFD978):
/// too few players, no avatar chosen on this side, someone not ready. The original's other
/// reasons cannot arise here: a seat always has its start, a start is never held twice, and a
/// team has no limit of its own.
fn waiting_string(setup: &Setup, me: u8) -> Option<u16> {
    let open = setup.slots.iter().filter(|s| s.kind == 0).count();
    if setup.players.len() < open {
        return Some(0x19D0);
    }
    if setup
        .players
        .iter()
        .any(|p| p.player == me && p.hero_len == 0)
    {
        return Some(0x19CA);
    }
    setup
        .players
        .iter()
        .any(|p| !p.ready || p.hero_len == 0)
        .then_some(0x19CD)
}

/// The original's sentence `id` with our own detail behind it; ours alone without one.
fn original_first(strings: Option<&sf_ui::UiStrings>, id: Option<u16>, ours: &str) -> String {
    match id.zip(strings).and_then(|(id, s)| s.resolve(id)) {
        Some(text) if !text.trim().is_empty() => format!("{} ({ours})", text.trim()),
        _ => ours.to_string(),
    }
}

/// The waiting line (English: [`waiting_of`], `Host::waiting`) in the player's language.
fn waiting_text(line: &str) -> String {
    use sf_ui::freegame::{WAIT_FOR, WAIT_SEAT};
    match line.strip_prefix("waiting for ") {
        Some(name) if line != WAIT_SEAT => sf_ui::own_text::tr_with(WAIT_FOR, name),
        _ => tr(line),
    }
}

/// The `waiting for` line from a setup (the joiner's view of the host's rule,
/// `Host::waiting`): an empty open seat, else the first player not ready or without a hero.
fn waiting_of(setup: &Setup) -> Option<String> {
    let open = setup.slots.iter().filter(|s| s.kind == 0).count();
    if setup.players.len() < open {
        return Some("waiting for a player to take the open seat".to_string());
    }
    setup
        .players
        .iter()
        .find(|p| !p.ready || p.hero_len == 0)
        .map(|p| format!("waiting for {}", p.name))
}

/// The lobby's seats -> the free-game screen's slot kinds: this player's seat is the human's
/// (the screen's controller), the other taken open seats are remote players, an open seat
/// nobody took is shown closed, and the computer and closed seats keep their kinds.
pub(crate) fn seats_to_slots(setup: &Setup, me: u8) -> Vec<sf_ui::SlotKind> {
    setup
        .slots
        .iter()
        .map(|s| match s.kind {
            0 if s.owner == me && me != 0 => sf_ui::SlotKind::Human,
            0 if setup.players.iter().any(|p| p.player == s.owner) => {
                sf_ui::SlotKind::Remote { player: s.owner }
            }
            0 => sf_ui::SlotKind::Closed,
            1 => sf_ui::SlotKind::Computer,
            _ => sf_ui::SlotKind::Closed,
        })
        .collect()
}

/// This player's hero as the lobby carries it (`sf_net::hero`): the creation screen's choice,
/// the predefined template when the hero is one, and the character save it was imported
/// from, byte for byte, when there is one.
pub(crate) fn hero_blob(
    avatar: Option<&sf_game::avatar::AvatarChoice>,
    template: Option<&str>,
    save: Option<&std::path::Path>,
) -> Vec<u8> {
    let choice = avatar.cloned().unwrap_or_default();
    let archetype = sf_game::avatar::Archetype::ALL
        .iter()
        .position(|a| *a == choice.archetype)
        .and_then(|i| u8::try_from(i).ok())
        .unwrap_or(0);
    let save_bytes = save
        .and_then(|p| std::fs::read(p).ok())
        .filter(|b| b.len() < sf_net::hero::MAX_BLOB - 512)
        .unwrap_or_default();
    let card = sf_net::hero::HeroCard {
        name: choice.name.chars().take(32).collect(),
        female: choice.female,
        head: choice.head,
        archetype,
        spec: choice.spec,
        stats: choice.stats,
        level: choice.level,
        template: template.unwrap_or_default().chars().take(32).collect(),
        save: save_bytes,
    };
    card.encode().unwrap_or_default()
}

/// The creation screen's choice a hero card carries (the inverse of [`hero_blob`]'s card).
pub(crate) fn choice_of_card(card: &sf_net::hero::HeroCard) -> sf_game::avatar::AvatarChoice {
    let base = sf_game::avatar::AvatarChoice::default();
    sf_game::avatar::AvatarChoice {
        name: if card.name.is_empty() {
            base.name.clone()
        } else {
            card.name.clone()
        },
        female: card.female,
        head: card.head,
        archetype: sf_game::avatar::Archetype::ALL
            .get(usize::from(card.archetype))
            .copied()
            .unwrap_or(base.archetype),
        spec: card.spec,
        stats: card.stats,
        level: card.level,
    }
}

/// The STUN servers of `Net.StunServers` (comma-separated).
fn stun_servers() -> Vec<String> {
    sf_config::text(sf_config::keys::net::STUN_SERVERS)
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Run `program` with `text` on its standard input (`clip`, `wl-copy`, `xclip`, `xsel` all read
/// the selection from stdin). A program that is not installed is the error's reason.
fn pipe_into(program: &str, args: &[&str], text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("{program}: {e}"))?;
    }
    drop(child.stdin.take());
    child
        .wait()
        .map_err(|e| format!("{program}: {e}"))?
        .success()
        .then_some(())
        .ok_or_else(|| format!("{program} exited with an error"))
}

/// The clipboard writers of this platform, in order: a Wayland or X11 session's own tool
/// (`wl-copy`, `xclip`, `xsel`) or Windows' `clip`.
#[cfg(windows)]
const COPY_TOOLS: [(&str, &[&str]); 1] = [("clip", &[])];
#[cfg(not(windows))]
const COPY_TOOLS: [(&str, &[&str]); 3] = [
    ("wl-copy", &[]),
    ("xclip", &["-selection", "clipboard"]),
    ("xsel", &["--clipboard", "--input"]),
];

/// The clipboard readers of this platform, in the same order.
#[cfg(windows)]
const PASTE_TOOLS: [(&str, &[&str]); 1] = [(
    "powershell",
    &[
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-Clipboard -Raw",
    ],
)];
#[cfg(not(windows))]
const PASTE_TOOLS: [(&str, &[&str]); 3] = [
    ("wl-paste", &[]),
    ("xclip", &["-selection", "clipboard", "-o"]),
    ("xsel", &["--clipboard", "--output"]),
];

/// Put `text` on the clipboard with the first tool that takes it.
fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let mut reason = "no clipboard tool is installed".to_string();
    for (program, args) in COPY_TOOLS {
        match pipe_into(program, args, text) {
            Ok(()) => return Ok(()),
            Err(e) => reason = e,
        }
    }
    Err(format!("the clipboard: {reason}"))
}

/// The most clipboard bytes a paste reads (auditshell76, REPORT.md:378): the consumer
/// keeps only the first line, so a huge clipboard is cut at the cap (or the first
/// newline) instead of being read whole on the UI thread.
const PASTE_MAX_BYTES: usize = 64 * 1024;
/// How long one clipboard tool may take before it is killed: a hung tool must not
/// freeze the lobby screen.
const PASTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// The clipboard's text from the first tool that answers (empty when there is none, or no tool
/// is installed to read it).
fn paste_from_clipboard() -> String {
    paste_from_tools(&PASTE_TOOLS, PASTE_TIMEOUT)
}

fn paste_from_tools(tools: &[(&str, &[&str])], timeout: std::time::Duration) -> String {
    for &(program, args) in tools {
        if let Some(text) = paste_with_tool(program, args, timeout) {
            return text;
        }
    }
    String::new()
}

/// One clipboard tool's text: read on a side thread up to the first newline or
/// [`PASTE_MAX_BYTES`], waited on only `timeout`. `None` when the tool is
/// missing, fails, or overruns (it is killed then).
fn paste_with_tool(program: &str, args: &[&str], timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Whether the reader stopped at the newline/cap (`true`: the bytes are the
    // clipboard's first line already) or at the tool's end of output.
    std::thread::spawn(move || {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut early = false;
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let Some(piece) = chunk.get(..n) else {
                        break;
                    };
                    if let Some(at) = piece.iter().position(|b| *b == b'\n') {
                        if let Some(line) = piece.get(..at) {
                            buf.extend_from_slice(line);
                        }
                        early = true;
                        break;
                    }
                    buf.extend_from_slice(piece);
                    if buf.len() >= PASTE_MAX_BYTES {
                        buf.truncate(PASTE_MAX_BYTES);
                        early = true;
                        break;
                    }
                }
            }
        }
        let _ = tx.send((early, buf));
    });
    let (early, bytes) = match rx.recv_timeout(timeout) {
        Ok(got) => got,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };
    if early {
        // The first line (or the cap) is in hand; the tool has nothing more we want.
        let _ = child.kill();
        let _ = child.wait();
        return Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    // End of output: the tool is exiting; give its exit a short grace, then judge it
    // by the status the old `.output()` call judged by.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            _ => break None,
        }
    };
    match status {
        Some(status) if status.success() => Some(String::from_utf8_lossy(&bytes).into_owned()),
        other => {
            // A tool that closed its output but will not exit is killed, not waited on.
            if other.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            None
        }
    }
}

impl Shell {
    /// The host's Start with every seat in (MP-01-20b): the `Start` goes to every peer and this
    /// side starts the game. A refusal (the team limit, a missing player) is told instead.
    pub(crate) fn lobby_start(&mut self) {
        let Some(lobby) = self.lobby.as_mut() else {
            return;
        };
        let Some(host) = lobby.host.as_mut() else {
            return;
        };
        match host.start() {
            Ok(out) => {
                let seed = host.seed;
                lobby.send_all(out);
                lobby.started = Some(seed);
                self.start_mp_game();
            }
            Err(reason) => self.note(format!("LAN: {reason}")),
        }
    }

    /// Start the multiplayer free game from the lobby's setup (MP-01-20b): the same map, seats,
    /// owners, teams, difficulty and hero cards on every peer; the window controls its own
    /// owner. The lobby (and its socket) stays until the game takes it over
    /// ([`Shell::attach_mp_session`]).
    pub(crate) fn start_mp_game(&mut self) {
        let Some(lobby) = self.lobby.as_mut() else {
            return;
        };
        let Some(setup) = lobby.setup() else {
            self.note("LAN: the start came before the lobby's setup");
            return;
        };
        let me = lobby.me();
        let heroes = lobby.hero_cards();
        // Every peer builds every human's avatar from that player's card: the game starts only
        // with all of them here (a joiner keeps pumping the lobby until the relay is whole).
        let missing: Vec<u8> = setup
            .players
            .iter()
            .map(|p| p.player)
            .filter(|p| !heroes.contains_key(&u16::from(*p)))
            .collect();
        if !missing.is_empty() {
            let line = format!("waiting for the hero of player(s) {missing:?}");
            lobby.waiting = Some(line.clone());
            if !lobby.hero_wait_told {
                lobby.hero_wait_told = true;
                self.note(format!("LAN: {line}"));
            }
            return;
        }
        lobby.started.get_or_insert(0);
        lobby.launched = true;
        let owners: Vec<u16> = setup.slots.iter().map(|s| u16::from(s.owner)).collect();
        let clans = sf_net::lobby::team_bytes(&setup.slots);
        let template = heroes
            .get(&1)
            .map(|card| card.template.clone())
            .unwrap_or_default();
        let free = sf_ui::FreeGameSetup {
            map_stem: setup.map_stem.clone(),
            slots: seats_to_slots(&setup, me),
            difficulty: setup.difficulty,
            levels: setup.levels.clone(),
            races: setup.slots.iter().map(|s| s.race).collect(),
            template,
        };
        self.note(format!(
            "LAN: the game starts - {} as player {me}, {} human(s)",
            setup.map_stem,
            heroes.len()
        ));
        let mp = super::freegame::MpStart {
            me: u16::from(me),
            owners,
            clans,
            heroes,
            order_stagger: setup.order_stagger,
            formation_fight: setup.formation_fight,
            team_limit: setup.team_limit,
        };
        self.start_free_game_with(free, Some(mp));
    }

    /// Hand the lobby's socket to the built game's lockstep session (MP-01-20b; the shell's
    /// `install_game`). The session starts after the world's first tick, the same on every peer.
    pub(super) fn attach_mp_session(&mut self, game: &mut crate::play::Game) {
        // A checkpoint loaded as a multiplayer session (MP-01-21): the socket and roster of the
        // session before, a new epoch, fresh streams from the loaded world's tick.
        if let Some(attach) = self.mp_attach.take() {
            let start_tick = game.world_ref().tick;
            let _ = std::fs::remove_file(&attach.file);
            if self.options.load.as_deref() == Some(attach.file.as_path()) {
                self.options.load = None;
            }
            self.mp_resume_me = None;
            self.note(format!(
                "LAN: resumed from a checkpoint - player {} of {:?}, epoch {}, from tick {start_tick}",
                attach.parts.me, attach.parts.players, attach.epoch
            ));
            game.set_mp(crate::play::mp::MpPlay::from_parts(
                attach.parts,
                attach.epoch,
                start_tick,
            ));
            return;
        }
        let Some(mp) = self.free_start.as_ref().and_then(|s| s.mp.as_ref()) else {
            return;
        };
        let (me, players) = (mp.me, mp.humans());
        let Some(lobby) = self.lobby.take() else {
            self.note("LAN: the game has no lobby socket; it runs alone");
            return;
        };
        let start_tick = game.world_ref().tick;
        // The roster a returning player is judged against (host only: the lobby's names, the
        // handshake it checked, the seat table and setup it answers with).
        let setup = lobby.setup();
        let names: std::collections::BTreeMap<u16, String> = setup
            .as_ref()
            .map(|s| {
                s.players
                    .iter()
                    .map(|p| (u16::from(p.player), p.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let host_info = lobby.host.as_ref().and_then(|host| {
            let setup = host.setup.clone();
            Some(HostInfo {
                expect: sf_net::rejoin::Expect {
                    rules_hash: host.identity.rules,
                    map_hash: host.identity.map,
                    exe_hash: host.identity.exe,
                    gamedata_hash: host.identity.gamedata,
                    jobdata_hash: host.identity.jobdata,
                    password: host.password.unwrap_or(0),
                },
                name: host.name.clone(),
                map_stem: setup.map_stem.clone(),
                seats: host.seat_table(),
                difficulty: setup.difficulty,
                seed: host.seed,
                setup: setup.encode().ok()?,
                password: host.password.is_some(),
            })
        });
        let cards = lobby.hero_cards();
        let (workers, stock) = (self.options.mp.workers, self.options.mp.stock);
        if workers > 0 || stock > 0 {
            let seats = setup.as_ref().map(|s| s.slots.clone()).unwrap_or_default();
            let added = seat_fixture(game.world_for_script(), &players, &seats, workers, stock);
            self.note(format!(
                "LAN: the scenario's seat fixture added {added} workers and {stock} wood and stone per seat"
            ));
        }
        let mut session = crate::play::mp::MpPlay::new(lobby.link, me, &players, start_tick);
        session.set_roster(names, cards, host_info);
        // The team channel's addresses: the lobby's teams as the engine's alliance bytes.
        session.set_alliances(
            setup
                .as_ref()
                .map(|s| sf_net::lobby::team_bytes(&s.slots).into_iter().collect())
                .unwrap_or_default(),
        );
        session.keep_guard(lobby.port_guard);
        if let Some(child) = lobby.joiner {
            session.keep_child(child);
        }
        game.set_mp(session);
        self.note(format!(
            "LAN: the session runs - player {me} of {:?}, from tick {start_tick}",
            players
        ));
    }

    /// What the running session asks of the shell (MP-01-21): the host's checkpoint to save, or
    /// the world every peer now holds to load. Called every in-game frame.
    pub(crate) fn mp_events(&mut self) {
        let Some(event) = self.game.as_deref_mut().and_then(|g| g.mp_take_event()) else {
            return;
        };
        match event {
            crate::play::mp::MpEvent::NeedCheckpoint { epoch } => {
                let saved = self.game.as_deref().map(|game| {
                    let packed = self
                        .save_bytes(game, "MPCHECKPOINT")
                        .map(|(bytes, warnings)| {
                            let cards = game.mp().map(|mp| mp.cards().clone()).unwrap_or_default();
                            (crate::play::mp::pack_checkpoint(&bytes, &cards), warnings)
                        });
                    (game.tick(), packed)
                });
                let Some(game) = self.game.as_deref_mut() else {
                    return;
                };
                let Some(session) = game.mp_mut() else {
                    return;
                };
                match saved {
                    Some((tick, Ok((bytes, warnings)))) => {
                        let size = bytes.len();
                        match session.provide_checkpoint(epoch, tick, bytes) {
                            Ok(()) => {
                                let line = format!(
                                    "LAN: the game is saved for the returning player: epoch {epoch}, tick {tick}, {size} bytes{}",
                                    warnings
                                        .first()
                                        .map(|w| format!(" ({w})"))
                                        .unwrap_or_default()
                                );
                                self.note(line);
                            }
                            Err(e) => self.note(format!("LAN: the checkpoint was refused: {e}")),
                        }
                    }
                    Some((_, Err(e))) => {
                        session.checkpoint_failed(&format!("the game could not be saved: {e}"));
                    }
                    None => {}
                }
            }
            crate::play::mp::MpEvent::Resume { epoch, tick, blob } => {
                let Some(session) = self.game.as_deref_mut().and_then(|g| g.take_mp()) else {
                    return;
                };
                self.begin_mp_resume(session.into_parts(), epoch, tick, blob);
            }
        }
    }

    /// Load the checkpoint every peer holds as this window's game and carry the session over
    /// (MP-01-21): the bytes go to a file the loader reads (the loading screen shows while the
    /// world is built), the window controls its own owner in it, and the loaded game attaches a
    /// fresh session at the new epoch ([`Shell::attach_mp_session`]).
    pub(crate) fn begin_mp_resume(
        &mut self,
        mut parts: MpParts,
        epoch: u8,
        tick: u64,
        container: Vec<u8>,
    ) {
        // The container holds the save and the hero cards (`pack_checkpoint`); bytes that are
        // not one are taken as the save alone.
        let blob = match crate::play::mp::unpack_checkpoint(&container) {
            Some((save, cards)) => {
                // The cards name the players of the world in the checkpoint: one that had left it
                // before (MP-01-34) is not waited for, whatever the lobby's setup says.
                if cards.contains_key(&parts.me) {
                    parts.players = cards.keys().copied().collect();
                }
                parts.cards = cards;
                save.to_vec()
            }
            None => container,
        };
        self.mp_cards = parts.cards.clone();
        let name = format!("{}~MPRESUME.sav", self.player);
        let written = self
            .save_dir()
            .and_then(|dir| saves::write_save(&dir, &name, &blob));
        let file = match written {
            Ok(file) => file,
            Err(e) => {
                self.note(format!(
                    "LAN: the checkpoint could not be written for loading: {e}; the game leaves"
                ));
                if let Some(game) = self.game.as_deref_mut() {
                    game.notice("The game could not be resumed (no room for the save).");
                }
                return;
            }
        };
        self.note(format!(
            "LAN: loading the checkpoint (epoch {epoch}, tick {tick}, {} bytes) as player {}",
            blob.len(),
            parts.me
        ));
        self.mp_resume_me = Some(parts.me);
        self.mp_attach = Some(MpAttach {
            parts,
            epoch,
            file: file.clone(),
        });
        self.options.load = Some(file);
        self.lobby = None;
        self.start_loading();
    }

    /// Forget a checkpoint load that did not happen (mpresume26). A resume's state lives from
    /// `begin_mp_resume` until `attach_mp_session` takes it; a load that fails in between must
    /// drop all of it, or the next load - a single game's save or a new free game - takes the
    /// session's hero and camera path (`mp_resume_me`), rebuilds the session's human records from
    /// stale cards (`mp_cards`) and attaches the old session's socket (`mp_attach`). The bytes
    /// written for the loader go with it (`options.load`), or the shell would try them again.
    pub(crate) fn abandon_mp_resume(&mut self) {
        if let Some(attach) = self.mp_attach.take() {
            let _ = std::fs::remove_file(&attach.file);
            if self.options.load.as_deref() == Some(attach.file.as_path()) {
                self.options.load = None;
            }
            self.note("LAN: the checkpoint did not load; the session's resume is dropped");
        }
        self.mp_resume_me = None;
        self.mp_cards.clear();
    }

    /// Whether the running game is one peer of a multiplayer session.
    pub(crate) fn mp_session_running(&self) -> bool {
        self.game.as_deref().is_some_and(|g| g.mp().is_some())
    }

    /// The file beside a save that says it was made in a multiplayer session (MP-01-21): the
    /// hero cards of its players (`pack_checkpoint` with no save), so the save can be loaded
    /// as a session again.
    pub(crate) fn mp_sidecar_path(save: &Path) -> PathBuf {
        let mut name = save.as_os_str().to_os_string();
        name.push(".mp");
        PathBuf::from(name)
    }

    /// A save of a multiplayer session was written: its sidecar goes beside it. A failure is
    /// told (the save itself stands as a single-game save).
    pub(crate) fn write_mp_sidecar(&mut self, save: &Path) {
        let Some(cards) = self
            .game
            .as_deref()
            .and_then(|g| g.mp())
            .map(|mp| mp.cards().clone())
        else {
            return;
        };
        let bytes = crate::play::mp::pack_checkpoint(&[], &cards);
        if let Err(e) = std::fs::write(Self::mp_sidecar_path(save), bytes) {
            self.note(format!(
                "LAN: the save's multiplayer file was not written: {e}"
            ));
        }
    }

    /// The host loads a save in a running session (MP-01-21): it must be a save of a multiplayer
    /// session of as many players as are here; the file goes to every peer as a checkpoint and
    /// loads on every side at once. A reason it cannot is a line on the screen, never a half
    /// loaded game.
    pub(crate) fn mp_load_save(&mut self, path: &Path) {
        let say = |shell: &mut Shell, text: &str| {
            shell.note(format!("LAN: {text}"));
            if let Some(game) = shell.game.as_deref_mut() {
                game.notice(text);
            }
        };
        let Some((me, players)) = self
            .game
            .as_deref()
            .and_then(|g| g.mp())
            .map(|mp| (mp.me(), mp.players().to_vec()))
        else {
            return;
        };
        if me != crate::play::mp::HOST_OWNER {
            say(
                self,
                "Only the host can load a saved game in a multiplayer session.",
            );
            return;
        }
        let side = std::fs::read(Self::mp_sidecar_path(path)).ok();
        let cards = side
            .as_deref()
            .and_then(crate::play::mp::unpack_checkpoint)
            .map(|(_, cards)| cards);
        let Some(cards) = cards else {
            say(
                self,
                "That save was not made in a multiplayer session; it cannot be loaded here.",
            );
            return;
        };
        if cards.keys().copied().collect::<Vec<u16>>() != players {
            say(
                self,
                &format!(
                    "That save was made by {} players; this session has {}.",
                    cards.len(),
                    players.len()
                ),
            );
            return;
        }
        let save = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => {
                say(self, &format!("The save could not be read: {e}"));
                return;
            }
        };
        let container = crate::play::mp::pack_checkpoint(&save, &cards);
        let tick = self.game.as_deref().map_or(0, |g| g.tick());
        let result = self
            .game
            .as_deref_mut()
            .and_then(|g| g.mp_mut())
            .map(|mp| mp.begin_reload(container, tick));
        match result {
            Some(Ok(())) => say(self, "Loading the saved game on every player's side ..."),
            Some(Err(e)) => say(self, &format!("The saved game cannot be loaded now: {e}.")),
            None => {}
        }
    }

    /// This player's hero blob, from the hero step's choice.
    fn own_hero_blob(&self) -> Vec<u8> {
        hero_blob(
            self.avatar.as_ref(),
            self.start_template.as_deref(),
            self.import_carry.as_ref().map(|c| c.source.as_path()),
        )
    }

    /// The UDP port the lobby uses: the scenario's `mp_port`, else `Net.Port`.
    pub(crate) fn mp_port(&self) -> u16 {
        if self.options.mp.port != 0 {
            return self.options.mp.port;
        }
        u16::try_from(sf_config::int(sf_config::keys::net::PORT))
            .ok()
            .filter(|p| *p != 0)
            .unwrap_or(DEFAULT_MP_PORT)
    }

    /// The hash of this install's copy of a free-game map (0: no such file), by stem.
    fn map_hasher(&self) -> MapHasher {
        let dirs = self.free_map_dirs.clone();
        let dir = self.free_dir.clone();
        Box::new(move |stem: &str| {
            dirs.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(stem))
                .map(|(_, d)| d.clone())
                .or_else(|| dir.clone())
                .map(|d| d.join(format!("{stem}.map")))
                .and_then(|p| std::fs::read(p).ok())
                .map(|bytes| sf_net::proto::file_hash(&bytes))
                .unwrap_or(0)
        })
    }

    /// This install's identity for the join handshake (NET-01-01): the tuning rules' hash, the
    /// running executable's hash and the install's `data/gamedata.cff` and `data/jobdata.des`,
    /// hashed whole out of the same mount the game loads them from. The map's hash is filled in
    /// by the caller (a host hashes the map it chose, a joiner the map the host announced).
    ///
    /// The engine reads the three files whole at the handshake (`CNetMain::ExeCrcCalc`,
    /// `0x005F89E0`, and its two siblings) and the host compares them before the join
    /// (`0x00612250`); a value of 0 means the file could not be read and refuses readably. The
    /// two data hashes are computed once per lobby and the executable's once per process.
    fn install_identity(&mut self) -> sf_net::lobby::Identity {
        static EXE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let exe = *EXE.get_or_init(|| {
            std::env::current_exe()
                .ok()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| sf_net::proto::file_hash(&bytes))
                .unwrap_or(0)
        });
        let data = match self.data_identity {
            Some(data) => data,
            None => {
                let install = self.options.install.clone();
                let hashed = crate::play::install_file_hashes(&install);
                self.data_identity = Some(hashed);
                hashed
            }
        };
        sf_net::lobby::Identity {
            rules: self.tuning_rules.hash(),
            map: 0,
            exe,
            gamedata: data.0,
            jobdata: data.1,
            // MODREPO-01-138, -160: only the mods that change gameplay.
            mods: self.mods_gameplay_identity(),
        }
    }

    /// The first-run firewall line (MP-01-18, assessment C.6): the first socket a lobby or
    /// a search binds makes Windows ask about the firewall; the line names the port and the
    /// rule. Shown once per install (a marker beside the user's tuning file); a scenario run
    /// always shows it and writes no marker.
    fn firewall_notice(&self, port: u16) -> Option<String> {
        let line = tr(netbox::FIREWALL).replace("{port}", &port.to_string());
        if self.options.run_dir.is_some() {
            return Some(line);
        }
        let marker = sf_config::user_path()
            .and_then(|p| p.parent().map(|d| d.join("multiplayer-firewall-notice")))?;
        if marker.exists() {
            return None;
        }
        let _ = marker.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(&marker, "shown\n");
        Some(line)
    }

    /// Open the lobby over the free-game screen from the scenario's settings: the host's
    /// side (MP-01-19). The lobby takes the chosen map (the scenario's `mp_map`, else the
    /// screen's), its seats with the scenario's kinds and teams.
    pub(crate) fn open_host_lobby(&mut self) {
        let mp = self.options.mp.clone();
        let kinds: Vec<u8> = mp
            .seats
            .as_deref()
            .map(|s| {
                s.chars()
                    .map(|c| match c {
                        'c' | 'C' => 1,
                        'x' | 'X' => 2,
                        _ => 0,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let (Some(stem), Some(ui)) = (&mp.map, self.free_ui.as_mut()) {
            if !ui.panel.select_stem(stem) {
                self.note(format!("LAN: no map {stem} in the list"));
                return;
            }
        }
        self.host_lobby(kinds, mp.teams.clone(), mp.password.clone(), false);
    }

    /// The host's lobby over the screen's selected map: `kinds` per seat (absent: every seat
    /// open), `teams` per seat, the password, and whether the internet step runs.
    fn host_lobby(&mut self, kinds: Vec<u8>, teams: Vec<u8>, password: String, internet: bool) {
        if self.lobby.is_some() {
            return;
        }
        // The name this host announces (and is listed under). 0x00994C60 cases 5 and 6 refuse
        // a game whose name is already in the list they show (box 0x1B78 "A game with this name
        // already exists"): no lobby opens and the screen says so. Our list is the LAN search's
        // answer, so a game over the internet, which nobody lists, is not compared.
        // The name the lobby announces (UI-01-374, UI-01-375): the name field's text when not
        // blank (stored as `Net.PlayerName`), else the stored setting, `OPENFORCE_MP_NAME` or
        // the machine's user name; the scenario's `mp_name` override still wins.
        let (name, remember) = self.lobby_announced_name();
        if let Some(remember) = remember {
            self.settings.set_str("Net", "PlayerName", &remember);
        }
        let duplicate = !internet
            && self
                .free_ui
                .as_mut()
                .is_some_and(|ui| ui.panel.refuse_duplicate_name(&name));
        if duplicate {
            self.note(format!("LAN: a game named '{name}' is already in the list"));
            return;
        }
        let Some(ui) = self.free_ui.as_mut() else {
            self.note("LAN: the lobby opens on the free-game screen");
            return;
        };
        // The host page's limits (0x19C1 / 0x19C2) before the page turns to the stage.
        let panel_limit = ui.panel.team_limit();
        let panel_players = ui.panel.player_limit();
        let _ = ui.panel.act(sf_ui::FreeGameAction::Accept);
        let Some(setup) = ui.panel.setup() else {
            self.note("LAN: no map to host");
            return;
        };
        // The host's team limit: the host page's box (default two teams, 0x00994120), raised by
        // a scenario's team list to its highest team; the engine's four at most (0x00994C60).
        // The map's section for that limit seats the lobby (MAP-01-15, 0x0098FD20): every start
        // point of the section, team after team.
        let want_limit = panel_limit
            .max(teams.iter().copied().max().unwrap_or(0))
            .clamp(2, sf_net::lobby::MAX_TEAMS);
        let map = ui.panel.maps().get(ui.panel.selected()).cloned();
        let (team_limit, lobby_seats) = match map.as_ref() {
            Some(m) => {
                let limit = m
                    .lobby_team_limit(want_limit)
                    .clamp(2, sf_net::lobby::MAX_TEAMS);
                let seats = m.seats_for(limit).unwrap_or_else(|| m.seats.clone());
                (limit, seats)
            }
            None => (2, Vec::new()),
        };
        // The map's versus sections (MAP-01-15): a team-limit change in the running lobby
        // rebuilds the seats from the section of the new limit (`Host::set_team_limit`).
        let sections: [Vec<sf_net::lobby::StartSeat>; 3] = match map.as_ref() {
            Some(m) => std::array::from_fn(|i| {
                m.teams
                    .get(i)
                    .map(|teams| {
                        teams
                            .iter()
                            .flatten()
                            .map(|s| sf_net::lobby::StartSeat {
                                team: s.team,
                                race: s.race,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }),
            None => Default::default(),
        };
        // Each seat's race as the stage chose it (FACTION-02-4; the seat's own by default).
        let own_races: Vec<u8> = lobby_seats.iter().map(|s| s.race).collect();
        let races: Vec<u8> = if own_races.len() == setup.races.len() {
            setup.races.clone()
        } else {
            own_races.clone()
        };
        let seats: Vec<SeatByte> = (0..lobby_seats.len())
            .map(|i| {
                let kind = kinds.get(i).copied().unwrap_or(0);
                // A versus section's seat plays in its start's team (the engine's cbTeamColor
                // lists that team; MAP-01-15); a free game map keeps the scenario's teams.
                let team = match lobby_seats.get(i).filter(|s| s.team >= 1) {
                    Some(seat) => {
                        if kind == 2 {
                            0
                        } else {
                            seat.team
                        }
                    }
                    None => teams.get(i).copied().unwrap_or(0),
                };
                SeatByte {
                    kind,
                    owner: 0,
                    race: races.get(i).copied().unwrap_or(1),
                    team,
                }
            })
            .collect();
        let wire_setup = Setup {
            map_stem: setup.map_stem.clone(),
            levels: setup.levels.clone(),
            slots: seats,
            difficulty: setup.difficulty,
            team_limit,
            template: setup.template.clone(),
            players: Vec::new(),
            password: false,
            // The host's order-stagger switch (ours, PERF-01-STAGGER-18, owner 11-24): every
            // peer builds its world with the host's value.
            order_stagger: self.settings.int("Game", "OrderStagger", 0) != 0,
            formation_fight: self.settings.int("Game", "FormationFight", 0) != 0,
        };
        let port = self.mp_port();
        // The handshake's identity (NET-01-01): the rules, this install's executable and data
        // files, and the host's own hash of the map it chose. A scenario can stand in for
        // another install's file (`set mp_alter`, as `mp.udp`'s tilt stands in for a build).
        let mut identity = self.install_identity();
        identity.map = self.map_hasher()(&setup.map_stem);
        if let Some(which) = self.options.mp.alter.clone() {
            if !alter_identity(&mut identity, &which) {
                self.note(format!("LAN: no file '{which}' to alter"));
            }
        }
        let seed = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
        )
        .unwrap_or(1)
        .max(1);
        let hero = self.own_hero_blob();
        match LobbyNet::host(wire_setup, &name, port, identity, seed) {
            Ok(mut net) => {
                let mod_list = self.mod_list_data();
                if let Some(host) = net.host.as_mut() {
                    if lobby_seats.iter().any(|s| s.team >= 1) {
                        host.set_seat_teams(lobby_seats.iter().map(|s| s.team).collect());
                    }
                    host.set_seat_sections(sections);
                    host.set_player_limit(Some(panel_players));
                    if !password.is_empty() {
                        host.set_password(&password);
                    }
                    let _ = host.set_own_hero(hero.clone());
                    host.set_mod_list(Some(mod_list));
                    host.set_own_races(&own_races);
                }
                net.hero = hero;
                net.chat_wish = self.options.mp.chat.clone();
                let bound = net.link.local_addr().port();
                self.note(format!("LAN: hosting {} on UDP port {bound}", net.map_stem));
                self.note(net.link.bind_notice());
                net.firewall = self.firewall_notice(bound);
                // The typable host address line and the interfaces the IPv6 discovery group is
                // joined on (MP-01-23): the second is the diagnostic for a LAN search that finds
                // only IPv4 hosts.
                let scopes = net.link.multicast_scopes();
                if !scopes.is_empty() {
                    let list = scopes
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.note(format!(
                        "LAN: IPv6 discovery group joined on interface(s) {list}"
                    ));
                }
                // The address a joiner types (MP-01-23): IPv4 plain, IPv6 bracketed with its
                // scope, both when the machine has both. Worked out once, not per frame.
                net.host_addrs = sf_net::addrs::host_addresses(bound);
                if !net.host_addrs.is_empty() {
                    // The network box names the first two ([`screen_addresses`]); all of them
                    // are in the log and in `lobby.addresses` (MP-01-23).
                    let shown = crate::scenario::screenpin::shown_addresses(
                        crate::scenario::screenpin::pinned(),
                        &net.host_addrs,
                        bound,
                    );
                    net.facts.shown = screen_addresses(&shown);
                    self.note(format!(
                        "LAN: a joiner types {} into Join at",
                        net.host_addrs.join(" or ")
                    ));
                }
                net.router_refuses = self.options.mp.router_refuses;
                if internet {
                    net.want_internet(stun_servers(), sf_config::bool(sf_config::keys::net::UPNP));
                }
                self.lobby = Some(net);
                if self.options.mp.joiner {
                    self.spawn_joiner(bound);
                }
            }
            Err(e) => {
                let line = format!("the lobby's socket failed: {e}");
                self.note(format!("LAN: {line}"));
                if let Some(ui) = self.free_ui.as_mut() {
                    let _ = ui.panel.act(sf_ui::FreeGameAction::Cancel);
                    ui.panel.set_net_notice(Some(line));
                }
            }
        }
    }

    /// Open the lobby as the joiner. `target` is `host:port`, a join code (internet play),
    /// `lan` (a broadcast probe) or `auto` (the `OPENFORCE_MP_JOIN_ADDR` the hosting run set
    /// for its spawned child).
    pub(crate) fn open_join_lobby(&mut self, target: &str) {
        let password = self.options.mp.password.clone();
        self.join_lobby(target, &password);
    }

    fn join_lobby(&mut self, target: &str, password: &str) {
        if self.lobby.is_some() {
            return;
        }
        let code = sf_net::punch::decode_code(target).ok();
        // The setting's two keywords (`MpOptions::join`): the spawned child's address, or the
        // broadcast probe; a join code; anything else is an address.
        let addr = if code.is_some() {
            None
        } else if target == JOIN_AUTO {
            std::env::var("OPENFORCE_MP_JOIN_ADDR").ok()
        } else if target == JOIN_DISCOVER {
            None
        } else {
            Some(target.to_string())
        };
        let parsed = match addr.as_deref() {
            Some(text) => {
                // A mistyped join code is not a host name: the code's shape answers with the
                // code's own message instead of a name lookup (MP-01-23).
                if text.len() == 32 && text.chars().all(|c| c.is_ascii_alphanumeric()) {
                    let line = format!(
                        "'{target}' is neither host:port nor a join code (32 letters and digits)"
                    );
                    self.note(format!("LAN: {line}"));
                    if let Some(ui) = self.free_ui.as_mut() {
                        ui.panel.set_net_notice(Some(line));
                    }
                    return;
                }
                match sf_net::addrs::parse_target(text, self.mp_port()) {
                    Ok(list) => Some(list),
                    Err(e) => {
                        let line = format!("'{target}': {e}");
                        self.note(format!("LAN: {line}"));
                        if let Some(ui) = self.free_ui.as_mut() {
                            ui.panel.set_net_notice(Some(line));
                        }
                        return;
                    }
                }
            }
            None => None,
        };
        let (name, remember) = self.lobby_announced_name();
        if let Some(remember) = remember {
            self.settings.set_str("Net", "PlayerName", &remember);
        }
        let hero = self.own_hero_blob();
        // The handshake's identity (NET-01-01): the rules, this install's executable and data
        // files; the map's hash is filled in once the host's `Announce` names it.
        let mut identity = self.install_identity();
        if let Some(which) = self.options.mp.alter.clone() {
            if !alter_identity(&mut identity, &which) {
                self.note(format!("LAN: no file '{which}' to alter"));
            }
        }
        match LobbyNet::join(&name) {
            Ok(mut net) => {
                net.identity = identity;
                net.password = password.to_string();
                net.team_wish = self.options.mp.team;
                net.chat_wish = self.options.mp.chat.clone();
                // The unattended path readies by itself; the screen's Ready is a button.
                net.ready_wish = !self.options.mp.controls && self.options.mp.join.is_some();
                net.hero = hero;
                net.map_hasher = Some(self.map_hasher());
                net.lobby_port = self.mp_port();
                net.firewall = self.firewall_notice(self.mp_port());
                if let Some(endpoints) = code {
                    net.join_code(endpoints, stun_servers());
                } else if let Some(list) = parsed {
                    // MP-01-23: the target's addresses in the join's order (IPv6 first), each
                    // tried for CANDIDATE_FRAMES until one answers.
                    net.join_addr = list.first().copied();
                    net.join_try = 0;
                    net.join_targets = list;
                    net.candidate_since = 0;
                    net.target_probed = false;
                }
                self.note("LAN: looking for the host");
                self.lobby = Some(net);
                // The stage shows the lobby while it joins.
                if let Some(ui) = self.free_ui.as_mut() {
                    let _ = ui.panel.act(sf_ui::FreeGameAction::Accept);
                }
            }
            Err(e) => self.note(format!("LAN: the lobby's socket failed: {e}")),
        }
    }

    /// The setup page's Refresh: a LAN search over IPv4 broadcast and IPv6 link-local
    /// multicast (MP-01-23) on a worker thread, so a loaded machine never freezes the window and
    /// a host that takes more than a couple of frames to answer is still listed.
    fn lobby_refresh(&mut self) {
        let port = self.mp_port();
        let name = self.lobby_announced_name().0;
        let (tx, rx) = std::sync::mpsc::channel();
        // A click while a scan runs starts the newer scan; the old thread's send finds its
        // receiver gone and ends quietly.
        self.lan_refresh = Some(rx);
        std::thread::spawn(move || {
            let result = match Discovery::new() {
                Ok(mut probe) => probe
                    .probe_lan(port, LAN_REFRESH_MS, &name)
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send((port, result));
        });
    }

    /// Take a finished LAN refresh scan, if its worker has answered.
    pub(super) fn poll_lan_refresh(&mut self) {
        let Some(rx) = self.lan_refresh.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok((port, result)) => {
                self.lan_refresh = None;
                self.lan_refresh_finished(port, result);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.lan_refresh = None,
        }
    }

    fn lan_refresh_finished(&mut self, port: u16, result: Result<Vec<Found>, String>) {
        let failure = result.as_ref().err().cloned();
        let found = result.unwrap_or_default();
        // A host that answers on both families is one game in the list: the first address (the
        // IPv4 one, or the only one) is kept, so a click on row 0 joins the same game it names.
        // The free-game browser lists a host only below Extreme difficulty (UI-01-292: the
        // engine's free-game browser keeps difficulty < 3).
        let mut games: Vec<sf_ui::freegame::FoundGame> = Vec::new();
        for f in &found {
            if f.difficulty > 2 {
                continue;
            }
            let same_game = games.iter().any(|g| {
                g.name == f.name
                    && g.map_stem == f.map_stem
                    && g.seats_used == f.seats_used
                    && g.seats_total == f.seats_total
            });
            if !same_game {
                games.push(sf_ui::freegame::FoundGame {
                    name: f.name.clone(),
                    map_stem: f.map_stem.clone(),
                    seats_used: f.seats_used,
                    seats_total: f.seats_total,
                    password: f.password,
                    difficulty: f.difficulty,
                    ping_ms: f.ping_ms,
                    compatible: f.compatible(),
                    addr: f.addr.to_string(),
                });
            }
        }
        let mut line = match (games.len(), failure) {
            (0, Some(e)) => format!("the search failed: {e}"),
            (0, None) => {
                format!("no games found on UDP {port} over IPv4 broadcast or IPv6 multicast")
            }
            (n, _) => format!("{n} game(s) found: click one, then Join"),
        };
        if let Some(fw) = self.firewall_notice(port) {
            line = format!("{line}\n{fw}");
        }
        self.note(format!("LAN: {line}"));
        if let Some(ui) = self.free_ui.as_mut() {
            ui.panel.set_found(games);
            ui.panel.set_net_notice(Some(line));
        }
    }

    /// `setup lan_games <n>`: a search's answer of `n` made-up games, in no order; every third
    /// has a password, every fifth speaks another version, every seventh is full.
    pub(crate) fn lan_games_fixture(&mut self, n: usize) -> Result<String, String> {
        const HOSTS: [&str; 6] = ["Rohen", "brannigan", "Lea", "Craig", "darius", "Sartarius"];
        const MAPS: [&str; 4] = ["The_Pit", "Greyfell", "Frostmarsh", "Eloni"];
        let ui = self
            .free_ui
            .as_mut()
            .ok_or("the free-game screen is shut")?;
        let games = (0..n.min(200))
            .map(|i| {
                let low = u8::try_from(i % 3).unwrap_or(0);
                let total = 2 + low;
                sf_ui::freegame::FoundGame {
                    name: format!(
                        "{} {:02}",
                        HOSTS.get(i % HOSTS.len()).copied().unwrap_or_default(),
                        i + 1
                    ),
                    map_stem: MAPS.get(i % MAPS.len()).copied().unwrap_or_default().into(),
                    seats_used: if i % 7 == 6 { total } else { 1 },
                    seats_total: total,
                    password: i % 3 == 1,
                    difficulty: low,
                    ping_ms: u32::try_from(3 + i * 11 % 140).unwrap_or(0),
                    compatible: i % 5 != 4,
                    addr: format!("10.0.0.{}:25442", i + 1),
                }
            })
            .collect();
        ui.panel.set_found(games);
        Ok(format!("{n} made-up LAN games"))
    }

    /// The screen's lobby events (MP-01-19); `false` for an event that is not the lobby's.
    pub(crate) fn lobby_event(&mut self, event: &FreeGameEvent) -> bool {
        match event {
            FreeGameEvent::Host { password } => {
                let internet = self
                    .free_ui
                    .as_ref()
                    .is_some_and(|ui| ui.panel.net_mode() == NetMode::Internet);
                // The screen's seats: the host's, one open seat for a player, the rest as the
                // stage had them; the stage's controls change them until someone joins.
                let kinds: Vec<u8> = self
                    .free_ui
                    .as_ref()
                    .map(|ui| {
                        ui.panel
                            .slots()
                            .iter()
                            .enumerate()
                            .map(|(i, k)| match k {
                                sf_ui::SlotKind::Human | sf_ui::SlotKind::Remote { .. } => 0,
                                sf_ui::SlotKind::Computer => 1,
                                sf_ui::SlotKind::Closed if i == 1 => 0,
                                sf_ui::SlotKind::Closed => 2,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.host_lobby(kinds, Vec::new(), password.clone(), internet);
            }
            FreeGameEvent::Join { target, password } => self.join_lobby(target, password),
            FreeGameEvent::Refresh => self.lobby_refresh(),
            FreeGameEvent::Network(mode) => self.free_game_network(*mode),
            FreeGameEvent::PlayerLimit(_) => {}
            FreeGameEvent::TeamLimit(limit) => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.set_team_limit(*limit);
                }
            }
            FreeGameEvent::Team { seat, team } => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.set_team(*seat, *team);
                }
            }
            FreeGameEvent::SeatLevel { seat, level } => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.set_level(*seat, *level);
                }
            }
            FreeGameEvent::SeatRace { seat, race } => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.set_race(*seat, *race);
                }
            }
            FreeGameEvent::SeatStart { seat, to } => {
                let refused = self
                    .lobby
                    .as_mut()
                    .and_then(|l| l.set_start(*seat, *to).err());
                if let Some(reason) = refused {
                    self.note(format!("LAN: {reason}"));
                }
            }
            FreeGameEvent::SeatKind { seat, kind } => {
                let refused = self
                    .lobby
                    .as_mut()
                    .and_then(|l| l.set_seat_kind(*seat, *kind).err());
                if let (Some(reason), Some(lobby)) = (refused, self.lobby.as_mut()) {
                    lobby.notice = Some(reason);
                }
            }
            FreeGameEvent::Ready => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.toggle_ready();
                }
            }
            FreeGameEvent::Chat(text) => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.say(text);
                }
            }
            FreeGameEvent::CopyCode => {
                let code = self.lobby.as_ref().and_then(|l| l.code.clone());
                if let Some(code) = code {
                    let line = match copy_to_clipboard(&code) {
                        Ok(()) => tr(netbox::ON_CLIPBOARD),
                        Err(e) => e,
                    };
                    self.note(format!("LAN: {line}"));
                }
            }
            FreeGameEvent::LeaveLobby => {
                if self.lobby.take().is_some() {
                    self.note("LAN: left the lobby");
                }
                if let Some(ui) = self.free_ui.as_mut() {
                    ui.panel.clear_lobby();
                }
            }
            FreeGameEvent::Back | FreeGameEvent::Start(_) | FreeGameEvent::CreateHero => {
                return false
            }
        }
        self.sync_lobby_view();
        true
    }

    /// Ctrl+V into the focused field.
    pub(crate) fn lobby_paste(&mut self) {
        let text = paste_from_clipboard();
        if let Some(ui) = self.free_ui.as_mut() {
            ui.panel.paste(&text);
        }
    }

    /// The joiner child (the two-window proof): the same exe, the join scenario, hidden.
    fn spawn_joiner(&mut self, port: u16) {
        let Some(lobby) = self.lobby.as_mut() else {
            return;
        };
        lobby.spawn_done = true;
        let scenario = self
            .options
            .mp
            .joiner_scenario
            .clone()
            .unwrap_or_else(|| "mp_lobby_join".to_string());
        if let Some(child) = self.spawn_scenario_child(&scenario, port) {
            if let Some(lobby) = self.lobby.as_mut() {
                lobby.joiner = Some(child);
            }
        }
    }

    /// The scenario's second joiner (MP-01-21's proof): once the first joiner's process ended,
    /// a new one starts under the same name and rejoins the running game from the screen's own
    /// controls. One-shot.
    pub(crate) fn spawn_rejoiner(&mut self) {
        if self.options.mp.rejoiner_scenario.is_none() {
            return;
        }
        let Some(port) = self
            .game
            .as_deref()
            .and_then(|g| g.mp())
            .filter(|mp| mp.child_exit().is_some())
            .map(|mp| mp.local_port())
        else {
            return;
        };
        let seen = *self
            .options
            .mp
            .rejoiner_seen
            .get_or_insert_with(std::time::Instant::now);
        if seen.elapsed().as_secs() < self.options.mp.rejoiner_delay_s {
            return;
        }
        let Some(scenario) = self.options.mp.rejoiner_scenario.take() else {
            return;
        };
        if let Some(child) = self.spawn_scenario_child(&scenario, port) {
            if let Some(mp) = self.game.as_deref_mut().and_then(|g| g.mp_mut()) {
                mp.keep_child(child);
            }
        }
    }

    /// A hidden child of this exe that runs `scenario` with the joiner's name and this host's
    /// address (the same recipe the lobby's joiner uses).
    fn spawn_scenario_child(&mut self, scenario: &str, port: u16) -> Option<std::process::Child> {
        let Ok(exe) = std::env::current_exe() else {
            return None;
        };
        let run_dir = self
            .options
            .run_dir
            .clone()
            .unwrap_or_else(|| ".".to_string());
        let run_dir = format!("{run_dir}/{scenario}");
        let _ = std::fs::create_dir_all(&run_dir);
        let stderr = std::fs::File::create(format!("{run_dir}/stderr.txt"))
            .map(std::process::Stdio::from)
            .unwrap_or_else(|_| std::process::Stdio::null());
        let mut command = std::process::Command::new(exe);
        command
            .args([
                "run",
                "--scenario",
                scenario,
                "--input",
                "inject",
                "--no-audio",
                "--run-dir",
                &run_dir,
                "--save-dir",
                &format!("{run_dir}/save"),
            ])
            .env("OPENFORCE_MP_JOIN_ADDR", format!("127.0.0.1:{port}"))
            .env("OPENFORCE_MP_NAME", "joiner")
            .stdout(std::process::Stdio::null())
            .stderr(stderr);
        // Hidden unless a review asks to see it (`set mp_joiner_visible N`: N pixels to the right).
        match self.options.mp.joiner_visible_at {
            Some(dx) => {
                command.env_remove("OPENFORCE_HIDDEN");
                command.env("OPENFORCE_WINDOW_AT", format!("{dx},0"));
            }
            None => {
                command.env("OPENFORCE_HIDDEN", "1");
            }
        }
        let child = command.spawn();
        match child {
            Ok(child) => {
                self.note(format!(
                    "LAN: the window of scenario {scenario} is up (pid {})",
                    child.id()
                ));
                Some(child)
            }
            Err(e) => {
                self.note(format!(
                    "LAN: the window of scenario {scenario} did not start: {e}"
                ));
                None
            }
        }
    }

    /// Pump the lobby per frame and feed the screen what it shows (MP-01-19).
    pub(crate) fn lobby_pump(&mut self) {
        let Some(lobby) = self.lobby.as_mut() else {
            return;
        };
        let notes = lobby.pump();
        if let Some(child) = lobby.joiner.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                lobby.joiner_exit = Some(status.code().unwrap_or(-1));
                lobby.joiner = None;
            }
        }
        for note in notes {
            self.note(note);
        }
        // A returning player's world arrived whole: load it and take the seat (MP-01-21).
        if let Some((epoch, tick, blob)) = self.lobby.as_mut().and_then(|l| l.resume.take()) {
            let Some(lobby) = self.lobby.take() else {
                return;
            };
            let setup = lobby.setup();
            let me = u16::from(lobby.me());
            let players: Vec<u16> = setup
                .as_ref()
                .map(|s| s.players.iter().map(|p| u16::from(p.player)).collect())
                .unwrap_or_default();
            let names = setup
                .as_ref()
                .map(|s| {
                    s.players
                        .iter()
                        .map(|p| (u16::from(p.player), p.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let alliances = setup
                .as_ref()
                .map(|s| sf_net::lobby::team_bytes(&s.slots).into_iter().collect())
                .unwrap_or_default();
            let parts = MpParts {
                link: lobby.link,
                me,
                players,
                names,
                alliances,
                cards: std::collections::BTreeMap::new(),
                host: None,
                guard: None,
                child: None,
                child_exit: None,
                go_pending: std::collections::BTreeSet::new(),
                rejoins: 0,
                leaving: std::collections::BTreeSet::new(),
            };
            self.begin_mp_resume(parts, epoch, tick, blob);
            return;
        }
        // The joiner starts when the host's `Start` arrived (MP-01-20b).
        let start = self
            .lobby
            .as_ref()
            .is_some_and(|l| l.role == Role::Join && l.started.is_some() && !l.launched);
        if start {
            self.start_mp_game();
            return;
        }
        self.sync_lobby_view();
    }

    /// Hand the screen the lobby's view (the seat rows, the teams, the chat, the waiting
    /// line); the joiner's screen follows the host's map.
    fn sync_lobby_view(&mut self) {
        let Some(lobby) = self.lobby.as_ref() else {
            return;
        };
        let setup = lobby.setup().unwrap_or_else(|| Setup {
            map_stem: lobby.map_stem.clone(),
            slots: Vec::new(),
            levels: Vec::new(),
            difficulty: 1,
            team_limit: 0,
            template: String::new(),
            players: Vec::new(),
            password: false,
            order_stagger: false,
            formation_fight: false,
        });
        let me = lobby.me();
        let strings = self.boot.as_ref().map(|b| &b.strings);
        let mut net = lobby.net_box();
        if lobby.refusal.is_some() {
            net.warning = net
                .warning
                .map(|ours| original_first(strings, lobby.refusal_text, &ours));
        }
        let name_of = |owner: u8| {
            setup
                .players
                .iter()
                .find(|p| p.player == owner)
                .map(|p| p.name.clone())
                .unwrap_or_default()
        };
        let view = sf_ui::freegame::LobbyView {
            hosting: lobby.role == Role::Host,
            me,
            names: setup
                .slots
                .iter()
                .map(|s| {
                    if s.kind == 0 {
                        name_of(s.owner)
                    } else {
                        String::new()
                    }
                })
                .collect(),
            ready: setup
                .slots
                .iter()
                .map(|s| setup.players.iter().any(|p| p.player == s.owner && p.ready))
                .collect(),
            teams: setup.slots.iter().map(|s| s.team).collect(),
            team_limit: setup.team_limit,
            player_limit: lobby.player_limit(),
            net,
            chat: lobby
                .chat
                .iter()
                .map(|(p, t)| format!("{}: {t}", name_of(*p)))
                .collect(),
            waiting: if setup.slots.is_empty() {
                Some(
                    strings
                        .and_then(|s| s.resolve(0x1B1D))
                        .unwrap_or("joining ...")
                        .to_string(),
                )
            } else {
                lobby.waiting.as_deref().map(|ours| {
                    original_first(strings, waiting_string(&setup, me), &waiting_text(ours))
                })
            },
            map_stem: Some(setup.map_stem.clone()).filter(|s| !s.is_empty()),
            kinds: setup.slots.iter().map(|s| s.kind).collect(),
            levels: setup.levels.clone(),
            races: setup.slots.iter().map(|s| s.race).collect(),
            code: lobby.code.clone(),
            ready_me: lobby.ready_wish,
        };
        let slots = seats_to_slots(&setup, me);
        let joiner = lobby.role == Role::Join;
        let Some(ui) = self.free_ui.as_mut() else {
            return;
        };
        if ui.panel.lobby() == Some(&view) {
            return;
        }
        if joiner
            && !setup.map_stem.is_empty()
            && ui
                .panel
                .maps()
                .get(ui.panel.selected())
                .is_none_or(|m| !m.stem.eq_ignore_ascii_case(&setup.map_stem))
            && ui.panel.select_stem(&setup.map_stem)
        {
            let _ = ui.panel.act(sf_ui::FreeGameAction::Accept);
        }
        ui.panel.set_lobby(view);
        if ui.panel.slots().len() == slots.len() {
            ui.panel.set_slots(slots);
        }
    }
}

/// The `mp.*` probes (MP-01-19): the lobby's role, seat table, chat and waiting line, and
/// before a lobby exists the screen's network mode and the LAN search's games.
pub(crate) fn probe<'a>(
    shell: &Shell,
    mut parts: impl Iterator<Item = &'a str>,
) -> Option<serde_json::Value> {
    use serde_json::json;
    let key = parts.next();
    let panel = shell.free_ui.as_ref().map(|ui| &ui.panel);
    match key {
        Some("found") => return Some(json!(panel.map_or(0, |p| p.found().len()))),
        // The LAN browser (UI-01-292): whether its page is shown and which row is picked.
        Some("browsing") => return Some(json!(panel.is_some_and(|p| p.browsing()))),
        Some("picked") => {
            return Some(json!(panel
                .and_then(|p| p.picked())
                .map_or(-1, |n| i64::try_from(n).unwrap_or(-1))))
        }
        // The browser's first shown row, and the names in the list's order.
        Some("first") => return Some(json!(panel.map_or(0, |p| p.browse_first()))),
        Some("names") => {
            let names: Vec<&str> = panel
                .map(|p| p.found().iter().map(|g| g.name.as_str()).collect())
                .unwrap_or_default();
            return match parts.next() {
                Some(n) => names.get(n.parse::<usize>().ok()?).map(|s| json!(s)),
                None => Some(json!(names)),
            };
        }
        Some("net") => {
            return Some(json!(match panel.map(|p| p.net_mode()) {
                Some(NetMode::Lan) => "lan",
                Some(NetMode::Internet) => "internet",
                _ => "single",
            }))
        }
        Some("notice") => {
            return Some(json!(panel
                .and_then(|p| p
                    .lobby()
                    .map(|l| l.net.flat(l.code.as_deref()))
                    .or(p.net_notice().map(str::to_string)))
                .unwrap_or_default()))
        }
        // The game's session (MP-01-20b), once the lobby handed its socket over.
        Some("session") => {
            let what = parts.next();
            return session_probe(shell, what, parts);
        }
        _ => {}
    }
    let lobby = shell.lobby.as_ref()?;
    match key {
        Some("role") => Some(json!(if lobby.role == Role::Host {
            "host"
        } else {
            "join"
        })),
        Some("me") => Some(json!(lobby.me())),
        Some("joined") => Some(json!(lobby.joined())),
        Some("seats") => Some(json!(lobby
            .seat_table()
            .iter()
            .map(|s| json!({"kind": s.kind, "owner": s.owner, "race": s.race, "team": s.team}))
            .collect::<Vec<_>>())),
        Some("chat") => Some(json!(lobby
            .chat
            .iter()
            .map(|(p, t)| format!("{p}: {t}"))
            .collect::<Vec<_>>())),
        Some("waiting") => Some(json!(lobby.waiting.clone().unwrap_or_default())),
        // `rejoin`: this joiner takes its seat back in a running game (MP-01-21).
        Some("rejoin") => Some(json!(lobby.rejoin)),
        Some("percent") => Some(json!(lobby.transfer_percent.unwrap_or(0))),
        Some("players") => Some(json!(lobby
            .setup()
            .map(|s| s.players)
            .unwrap_or_default()
            .iter()
            .map(|p| json!({"player": p.player, "name": p.name, "ready": p.ready, "hero_crc": p.hero_crc}))
            .collect::<Vec<_>>())),
        // The seat table as one string, `kind/owner/race/team` per seat: what both windows
        // of the two-window proof must print alike.
        Some("table") => Some(json!(lobby
            .seat_table()
            .iter()
            .map(|s| format!("{}/{}/{}/{}", s.kind, s.owner, s.race, s.team))
            .collect::<Vec<_>>()
            .join(" "))),
        Some("joiner_exit") => Some(json!(lobby.joiner_exit.unwrap_or(-99))),
        Some("team_limit") => Some(json!(lobby.setup().map_or(0, |s| s.team_limit))),
        Some("refusal") => Some(json!(lobby.refusal.clone().unwrap_or_default())),
        Some("map_stem") => Some(json!(lobby.map_stem)),
        Some("map_hash") => Some(json!(format!("{:016x}", lobby.identity.map))),
        // The install's identity (NET-01-01): the executable and the two data files, as this
        // side reports them, so a scenario can prove the two windows agree (or differ).
        Some("identity") => Some(json!(format!(
            "exe {:016x} gamedata {:016x} jobdata {:016x}",
            lobby.identity.exe, lobby.identity.gamedata, lobby.identity.jobdata
        ))),
        // MODREPO-01-138: the gameplay mod-set identity the handshake carries, and the host's
        // ModList once it arrived (count).
        Some("mods_identity") => Some(json!(format!("{:016x}", lobby.identity.mods))),
        Some("mod_list") => Some(json!(lobby.client.mod_list.as_ref().map_or(0, |l| l.entries.len()))),
        Some("mod_warning") => Some(json!(matches!(
            lobby.client.refusal,
            Some((sf_net::proto::Refusal::Mods, _))
        ))),
        Some("host_name") => Some(json!(lobby.host_name)),
        Some("started") => Some(json!(lobby.started)),
        Some("port") => Some(json!(lobby.link.local_addr().port())),
        // The typable host address(es), IPv4 plain and IPv6 bracketed with its scope
        // (MP-01-23): what the scenario and the screen show a joiner.
        Some("addresses") => Some(json!(lobby.host_addrs)),
        Some("code") => Some(json!(lobby.code.clone().unwrap_or_default())),
        _ => None,
    }
}

/// The `mp.session.*` probes (MP-01-20b): `on`, `me` (this window's owner), `tick`, `hero_owner`
/// (the owner of the figure this window controls), `hashed` (hashed ticks so far),
/// `digest.<tick>` (a fold of the hashes up to that tick), `desync` (the tick, 0 for none), `waited`, `figures` (live figures per owner),
/// `joiner_exit` (-99 while it runs or without one).
fn session_probe<'a>(
    shell: &Shell,
    key: Option<&str>,
    mut rest: impl Iterator<Item = &'a str>,
) -> Option<serde_json::Value> {
    use serde_json::json;
    let tail: Option<String> = rest.next().map(str::to_string);
    let parts_limit: Option<u64> = tail.as_deref().and_then(|s| s.parse().ok());
    let Some(game) = shell.game.as_ref() else {
        return (key == Some("on")).then_some(json!(false));
    };
    let Some(mp) = game.mp() else {
        return (key == Some("on")).then_some(json!(false));
    };
    let world = game.world_ref();
    match key {
        Some("on") => Some(json!(true)),
        Some("me") => Some(json!(mp.me())),
        // The checkpoint and the rejoin (MP-01-21): the session's epoch, the players that came
        // back, what the checkpoint is doing, how far a transfer is, the ticks the session
        // held back for a silent peer, and the datagrams of another epoch it ignored.
        Some("epoch") => Some(json!(mp.epoch())),
        Some("rejoins") => Some(json!(mp.rejoins())),
        Some("resync") => Some(json!(mp.resync_state())),
        Some("percent") => Some(json!(mp.transfer_percent().unwrap_or(0))),
        Some("stale") => Some(json!(mp.stale())),
        // `told`: how far a silent peer was told to the player (0 nothing, 1 waiting, 2 lost).
        Some("told") => Some(json!(mp.told_level())),
        Some("tick") => Some(json!(world.tick)),
        Some("hero_owner") => Some(json!(world.figure(game.hero()).map_or(0, |f| f.owner))),
        Some("hashed") => Some(json!(mp.hashes().len())),
        // `digest.<tick>`: the count and an FNV-1a fold of this peer's hashes up to that tick
        // (the two windows print it alike when their worlds agreed at every hashed tick).
        Some("digest") => {
            let limit: u64 = parts_limit?;
            let mut fold: u64 = 0xcbf2_9ce4_8422_2325;
            let mut count = 0u32;
            for (t, h) in mp.hashes().range(..=limit) {
                for b in t.to_le_bytes().iter().chain(h.to_le_bytes().iter()) {
                    fold = (fold ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
                }
                count += 1;
            }
            Some(json!(format!("{count}:{fold:016x}")))
        }
        Some("desync") => Some(json!(mp.desync().map_or(0, |d| d.tick))),
        Some("waited") => Some(json!(mp.waited())),
        Some("state") => Some(json!(mp.state())),
        Some("stats") => {
            let (sent, received, refused) = mp.stats();
            Some(json!(format!(
                "sent {sent} received {received} refused {refused}"
            )))
        }
        Some("figures") => {
            let mut per: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
            for (_, f) in world.figures() {
                if !f.is_free() && f.flags & sf_game::figure::figure_flags::DEAD == 0 {
                    *per.entry(f.owner).or_default() += 1;
                }
            }
            Some(json!(per
                .iter()
                .map(|(o, n)| format!("{o}:{n}"))
                .collect::<Vec<_>>()
                .join(" ")))
        }
        Some("joiner_exit") => Some(json!(mp.child_exit().unwrap_or(-99))),
        // The session players' own buildings and workers (NET-01-34): both windows
        // print these alike when a placement crossed the session. `owner:kind:x,y` per building
        // in index order, `owner:count` per player's live workers.
        Some("buildings") => Some(json!(world
            .rts
            .records
            .values()
            .filter(|r| mp.players().contains(&r.owner))
            .map(|r| format!("{}:{}:{},{}", r.owner, r.kind, r.cell.x, r.cell.y))
            .collect::<Vec<_>>()
            .join(" "))),
        Some("workers") => Some(json!(mp
            .players()
            .iter()
            .map(|owner| {
                let count = world
                    .figures()
                    .filter(|(slot, f)| f.owner == *owner && world.is_worker(*slot))
                    .count();
                format!("{owner}:{count}")
            })
            .collect::<Vec<_>>()
            .join(" "))),
        // The in-game chat and player list (NET-02): what this peer holds and what the HUD draws.
        Some("chat") => {
            let lines: Vec<String> = mp
                .chat()
                .iter()
                .map(|(owner, text)| format!("{owner}: {text}"))
                .collect();
            match tail.as_deref() {
                Some("len") => Some(json!(lines.len())),
                Some(_) => None,
                None => Some(json!(lines)),
            }
        }
        Some("players") => Some(json!(mp
            .roster()
            .iter()
            .map(|(owner, name, silent)| json!({
                "player": owner,
                "name": name,
                "silent_ms": silent.unwrap_or(0),
                "me": *owner == mp.me(),
            }))
            .collect::<Vec<_>>())),
        // The world's hash at the session's first tick (NET-01's start proof): both windows
        // print it alike when their worlds were built alike.
        Some("start") => Some(json!(mp
            .start_hash()
            .map(|h| format!("{h:016x}"))
            .unwrap_or_default())),
        // What the HUD's chat block holds (the drawn lines and the open input), for the
        // two-window proof.
        Some("hud_chat") => Some(json!(game
            .ui()
            .map(|ui| ui.chat_lines().to_vec())
            .unwrap_or_default())),
        Some("hud_players") => {
            let rows: Vec<String> = game
                .ui()
                .and_then(|ui| ui.player_rows())
                .unwrap_or_default()
                .iter()
                .map(|row| format!("{}{}", row.name, row.tail("Defeated")))
                .collect();
            match tail.as_deref() {
                Some("len") => Some(json!(rows.len())),
                Some(_) => None,
                None => Some(json!(rows)),
            }
        }
        // The colour each drawn row's name takes (`RRGGBB`, `-` for the list's own ink).
        Some("hud_player_inks") => Some(json!(game
            .ui()
            .and_then(|ui| ui.player_rows())
            .unwrap_or_default()
            .iter()
            .map(|row| sf_ui::alliance_colour(row.alliance).map_or_else(
                || "-".to_string(),
                |[r, g, b]| format!("{r:02X}{g:02X}{b:02X}")
            ))
            .collect::<Vec<_>>())),
        _ => None,
    }
}

impl Shell {
    /// The text of the LAN lobby's name field, trimmed (empty when the screen is not built).
    fn lobby_name_field(&self) -> String {
        self.free_ui
            .as_ref()
            .map(|ui| {
                ui.panel
                    .field(sf_ui::freegame::Field::Name)
                    .trim()
                    .to_string()
            })
            .unwrap_or_default()
    }

    /// The name this side announces in a lobby and, when the name field holds one, the value to
    /// store as `Net.PlayerName`: the scenario's `mp_name` override, else the field's text when
    /// not blank, else [`lobby_player_name`] (the stored setting, `OPENFORCE_MP_NAME`, the
    /// machine's user name). Cut to the lobby wire's 64 bytes.
    fn lobby_announced_name(&self) -> (String, Option<String>) {
        if let Some(over) = self.options.mp.name.as_deref() {
            return (clip_lobby_name(over), None);
        }
        let field = self.lobby_name_field();
        if !field.is_empty() {
            return (clip_lobby_name(&field), Some(field));
        }
        (lobby_player_name(&self.settings), None)
    }

    /// The name a freshly opened free-game screen shows in its name field: the scenario's
    /// `mp_name` override, else [`lobby_player_name`] - the stored `Net.PlayerName`, else
    /// `OPENFORCE_MP_NAME`, else the machine's user name (`player` under a scenario pin).
    pub(crate) fn lobby_default_name(&self) -> String {
        if let Some(over) = self.options.mp.name.as_deref() {
            return clip_lobby_name(over);
        }
        lobby_player_name(&self.settings)
    }
}

/// Cuts `name` to the lobby wire's player-name bound (`sf_net::lobby::MAX_NAME`, 64 bytes) on a
/// character boundary - the same clip the lobby setup uses (`clip_name`).
fn clip_lobby_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if out.len() + c.len_utf8() > sf_net::lobby::MAX_NAME {
            break;
        }
        out.push(c);
    }
    out
}

/// The name a lobby announces from its inputs, cut to the wire's 64 bytes: the configured name
/// (the name field's text or the stored setting) when not blank, else `OPENFORCE_MP_NAME`, else
/// the machine's user name (`player` when nothing names the machine).
fn resolve_lobby_name(
    configured: Option<&str>,
    env: Option<&str>,
    machine: Option<&str>,
) -> String {
    fn nonblank(s: &str) -> Option<&str> {
        let t = s.trim();
        (!t.is_empty()).then_some(t)
    }
    let chosen = configured
        .and_then(nonblank)
        .or_else(|| env.and_then(nonblank))
        .unwrap_or_else(|| machine.and_then(nonblank).unwrap_or("player"));
    clip_lobby_name(chosen)
}

/// The machine's user name the lobby announces when nothing is configured (`player` under a
/// scenario run's pin, docs/TESTING.md).
fn lobby_machine_user() -> Option<String> {
    crate::scenario::screenpin::machine_user(
        crate::scenario::screenpin::pinned(),
        std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .ok(),
    )
    .into()
}

/// The shown player name: the stored `Net.PlayerName` (the LAN lobby's name field) when not
/// blank, else `OPENFORCE_MP_NAME`, else the machine's user name; cut to the wire's 64 bytes.
fn lobby_player_name(settings: &sf_ui::Settings) -> String {
    let env = std::env::var("OPENFORCE_MP_NAME").ok();
    let machine = lobby_machine_user();
    resolve_lobby_name(
        settings.get_str("Net", "PlayerName"),
        env.as_deref(),
        machine.as_deref(),
    )
}

#[cfg(test)]
#[path = "mp_play_tests.rs"]
mod mp_play_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn pit_setup() -> Setup {
        let seat = |kind, team| SeatByte {
            kind,
            owner: 0,
            race: 1,
            team,
        };
        Setup {
            map_stem: "The_Pit".into(),
            levels: vec![1; 4],
            slots: vec![seat(0, 1), seat(0, 0), seat(1, 2), seat(1, 2)],
            difficulty: 1,
            team_limit: 2,
            template: String::new(),
            players: Vec::new(),
            password: false,
            order_stagger: false,
            formation_fight: false,
        }
    }

    /// UI-01-375: with no name configured the lobby announces the machine's user
    /// name (OPENFORCE_MP_NAME first, `player` under a scenario pin); the stored
    /// Net.PlayerName - what the name field sets - wins over both.
    #[test]
    fn the_lobby_name_defaults_to_the_machine_user_when_no_name_is_set() {
        let settings = sf_ui::Settings::default();
        let machine = crate::scenario::screenpin::machine_user(
            crate::scenario::screenpin::pinned(),
            std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .ok(),
        );
        let from_env = std::env::var("OPENFORCE_MP_NAME")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let want = clip_lobby_name(from_env.as_deref().unwrap_or(machine.as_str()));
        assert_eq!(
            lobby_player_name(&settings),
            want,
            "empty setting: OPENFORCE_MP_NAME, else the machine's user name"
        );
        let mut stored = sf_ui::Settings::default();
        stored.set_str("Net", "PlayerName", "Alicia");
        assert_eq!(
            lobby_player_name(&stored),
            "Alicia",
            "the field's setting wins"
        );
        stored.set_str("Net", "PlayerName", "  ");
        assert_eq!(
            lobby_player_name(&stored),
            want,
            "a blank setting is no name"
        );
    }

    /// UI-01-375: the name's sources in order and the wire's 64-byte bound.
    #[test]
    fn the_lobby_name_resolution_order_and_the_wire_bound() {
        assert_eq!(
            resolve_lobby_name(Some(" Alicia "), Some("env"), Some("pc")),
            "Alicia"
        );
        assert_eq!(resolve_lobby_name(None, Some(" env "), Some("pc")), "env");
        assert_eq!(resolve_lobby_name(Some("  "), Some(""), Some("pc")), "pc");
        assert_eq!(resolve_lobby_name(None, None, None), "player");
        let long = "abcdefghij".repeat(8);
        assert_eq!(
            resolve_lobby_name(Some(&long), None, None).len(),
            sf_net::lobby::MAX_NAME
        );
        let wide = "\u{e9}".repeat(40);
        assert_eq!(
            resolve_lobby_name(Some(&wide), None, None),
            "\u{e9}".repeat(32),
            "64 bytes, never half a character"
        );
    }

    /// NET-01-34: two peers that apply the seat fixture to the same world get the same
    /// world - the same workers, idle and counted as workers, and the goods in both banks.
    #[test]
    fn the_seat_fixture_builds_the_same_world_on_both_peers() {
        let seats: Vec<SeatByte> = [(1u8, 6u8), (2, 5)]
            .into_iter()
            .map(|(owner, race)| SeatByte {
                kind: 0,
                owner,
                race,
                team: 0,
            })
            .collect();
        let build = || {
            let mut world = sf_game::World::new(
                sf_game::MapGrid::flat(64),
                sf_game::JobTable::from_millis(&[]),
            );
            for (slot, owner, x) in [(1u16, 1u16, 10u16), (2, 2, 40)] {
                world.insert(
                    slot,
                    sf_game::Figure {
                        owner,
                        cell: sf_game::Cell::new(x, 20),
                        ..Default::default()
                    },
                );
            }
            assert_eq!(seat_fixture(&mut world, &[1, 2], &seats, 2, 500), 4);
            world
        };
        let (a, b) = (build(), build());
        assert_eq!(a.sync_hash(), b.sync_hash());
        for owner in [1u16, 2] {
            let workers = a
                .figures()
                .filter(|(slot, f)| f.owner == owner && a.is_worker(*slot))
                .count();
            assert_eq!(workers, 2, "owner {owner}");
            for bank in 0..2 {
                for good in [sf_game::rts::good::WOOD, sf_game::rts::good::STONE] {
                    let stock = a.rts.stocks.get(owner);
                    assert_eq!(stock.amount(bank, good), 500);
                }
            }
        }
    }

    /// The identity the tests hand both sides: rules 7, map 9 (the joiner hashes the announced
    /// map to it), and three file hashes both sides agree on.
    fn test_identity() -> sf_net::lobby::Identity {
        sf_net::lobby::Identity {
            rules: 7,
            map: 9,
            exe: 0xE1,
            gamedata: 0xDA7A,
            jobdata: 0x10B,
            mods: 0,
        }
    }

    /// Two lobbies over real loopback UDP sockets, no window: the joiner asks the host what
    /// it runs, hashes its own copy, gets in, sends its hero and team, readies, and both sides
    /// hold the same seat table, teams included.
    #[test]
    fn a_host_and_a_joiner_agree_on_the_seat_table_over_loopback() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return; // no sockets on this machine
        };
        if let Some(h) = host.host.as_mut() {
            h.set_password("pw");
            let _ = h.set_own_hero(hero_blob(None, None, None));
        }
        host.chat_wish = Some("hello".into());
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.identity.map = 0;
        joiner.password = "pw".into();
        joiner.team_wish = 1;
        joiner.race_wish = 7;
        joiner.start_wish = Some(3);
        joiner.ready_wish = true;
        joiner.map_hasher = Some(Box::new(|stem: &str| if stem == "The_Pit" { 9 } else { 0 }));
        joiner.hero = hero_blob(None, None, None);
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.waiting.is_none() && host.waiting.is_none() && !joiner.chat.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            joiner.identity.map, 9,
            "the joiner hashed the announced map"
        );
        assert_eq!(joiner.me(), 2, "the joiner took the second seat");
        assert_eq!(host.waiting, None, "everyone ready with a hero");
        assert_eq!(
            joiner.seat_table(),
            host.seat_table(),
            "the same seat table"
        );
        assert_eq!(
            joiner
                .seat_table()
                .iter()
                .map(|s| s.team)
                .collect::<Vec<_>>(),
            vec![1, 2, 2, 1],
            "the joiner's own team pick is in both tables, on the start it picked (FACTION-02-6)"
        );
        assert_eq!(
            host.seat_table().get(3).map(|s| (s.kind, s.owner, s.race)),
            Some((0, 2, 7)),
            "the joiner's own race pick is in both tables (FACTION-02-4)"
        );
        assert_eq!(
            joiner.setup().map(|s| s.players),
            host.setup().map(|s| s.players)
        );
        assert_eq!(
            joiner.chat,
            vec![(1, "hello".to_string())],
            "the host's chat reached it"
        );
        assert!(host
            .host
            .as_ref()
            .is_some_and(|h| h.start_refusal().is_none()));
    }

    /// The multiplayer start without windows (MP-01-20b): the lobbies of the test above reach
    /// the host's Start, the joiner sees it, both hold every human's hero card, and the two
    /// lobby sockets - handed to the game's session as `attach_mp_session` hands them - run
    /// the lockstep past its first ticks (the window runs of `mp_play` stalled at tick 2).
    #[test]
    fn the_lobbys_start_hands_both_sockets_to_a_running_session() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        host.hero = hero_blob(None, None, None);
        if let Some(h) = host.host.as_mut() {
            let _ = h.set_own_hero(host.hero.clone());
        }
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.identity.map = 0;
        joiner.team_wish = 1;
        joiner.ready_wish = true;
        joiner.map_hasher = Some(Box::new(|stem: &str| if stem == "The_Pit" { 9 } else { 0 }));
        joiner.hero = hero_blob(None, None, None);
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.waiting.is_none() && host.waiting.is_none() && joiner.me() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(host.waiting, None);
        let out = host
            .host
            .as_mut()
            .unwrap()
            .start()
            .expect("the host starts");
        host.send_all(out);
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.started.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(joiner.started.is_some(), "the joiner saw the Start");
        let keys = |l: &LobbyNet| l.hero_cards().keys().copied().collect::<Vec<u16>>();
        assert_eq!(keys(&host), [1, 2], "the host holds both cards");
        assert_eq!(keys(&joiner), [1, 2], "the joiner holds both cards");
        // The two loads take their own time: the host's session runs first.
        let mut a = crate::play::mp::MpPlay::new(host.link, 1, &[1, 2], 0);
        for _ in 0..50 {
            a.pump();
        }
        let mut b = crate::play::mp::MpPlay::new(joiner.link, 2, &[1, 2], 0);
        let (mut ta, mut tb) = (1u64, 1u64);
        let began = std::time::Instant::now();
        while (ta <= 64 || tb <= 64) && began.elapsed() < std::time::Duration::from_secs(20) {
            if ta <= 64 && a.begin_tick(ta).is_some() {
                ta += 1;
            }
            if tb <= 64 && b.begin_tick(tb).is_some() {
                tb += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            ta > 64 && tb > 64,
            "stalled: host at {ta} ({}), joiner at {tb} ({})",
            a.state(),
            b.state()
        );
    }

    /// A STUN server on loopback for the tests (no network): it answers every Binding
    /// request with the sender's address as XOR-MAPPED-ADDRESS, its port moved by `shift`
    /// (a nonzero shift plays a symmetric NAT's per-destination mapping). It stops after
    /// three quiet seconds.
    fn fake_stun(shift: u16) -> Option<String> {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").ok()?;
        let addr = socket.local_addr().ok()?;
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .ok()?;
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            while let Ok((len, from)) = socket.recv_from(&mut buf) {
                let (Some(tid), SocketAddr::V4(v4)) = (buf.get(8..20), from) else {
                    continue;
                };
                if len < 20 {
                    continue;
                }
                let mut out = Vec::new();
                out.extend_from_slice(&0x0101u16.to_be_bytes());
                out.extend_from_slice(&12u16.to_be_bytes());
                out.extend_from_slice(&sf_net::stun::MAGIC_COOKIE.to_be_bytes());
                out.extend_from_slice(tid);
                out.extend_from_slice(&sf_net::stun::ATTR_XOR_MAPPED.to_be_bytes());
                out.extend_from_slice(&8u16.to_be_bytes());
                out.extend_from_slice(&[0, 1]);
                let port = v4.port().wrapping_add(shift) ^ 0x2112;
                out.extend_from_slice(&port.to_be_bytes());
                let ip = u32::from(*v4.ip()) ^ sf_net::stun::MAGIC_COOKIE;
                out.extend_from_slice(&ip.to_be_bytes());
                let _ = socket.send_to(&out, from);
            }
        });
        Some(addr.to_string())
    }

    /// The port ladder's log (lane upnp19, the owner's report "UPnP always fails"): every
    /// stage of the internet step reaches the game's log with its result, and a router that
    /// refuses names the cause and the manual forward a player can act on. The gateway is the
    /// tests' own PCP server on loopback, never the owner's router.
    #[test]
    fn the_internet_step_logs_every_stage_and_says_what_to_do() {
        use std::net::UdpSocket;
        // PCP's port: if another process of this machine holds it, the test has no gateway to
        // ask (a skip, not a failure).
        let Ok(server) = UdpSocket::bind(("127.0.0.1", sf_net::natpmp::PORT)) else {
            return;
        };
        server
            .set_read_timeout(Some(std::time::Duration::from_millis(150)))
            .expect("the timeout");
        let responder = std::thread::spawn(move || {
            let mut seen = 0u32;
            let mut buf = [0u8; 128];
            for _ in 0..40 {
                let Ok((len, from)) = server.recv_from(&mut buf) else {
                    continue;
                };
                seen += 1;
                let Some(request) = buf.get(..len) else {
                    continue;
                };
                // The recorded refusal of the owner's router: result 2, NOT_AUTHORIZED.
                let mut out = vec![2, 0x81, 0, 2];
                out.extend_from_slice(&[0u8; 8]);
                out.extend_from_slice(&[0u8; 12]);
                match request.get(24..36) {
                    Some(nonce) => out.extend_from_slice(nonce),
                    None => out.extend_from_slice(&[0u8; 12]),
                }
                out.push(17);
                out.extend_from_slice(&[0u8; 6]);
                out.extend_from_slice(&[0x61, 0xa8, 0x61, 0xa8]);
                let _ = server.send_to(&out, from);
            }
            seen
        });
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 0x1234_5678)
        else {
            return;
        };
        host.upnp = true;
        host.force_gateway(std::net::Ipv4Addr::LOCALHOST);
        host.want_internet(Vec::new(), true);
        let mut log = Vec::new();
        for _ in 0..5 {
            log.extend(host.pump());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let net = host.net_box();
        let notice = net.flat(host.code.as_deref());
        // The refusal and what to do about it are on the screen; the router's own reason and
        // the hint are behind Details and in the log.
        assert_eq!(net.warning.as_deref(), Some(netbox::REFUSED), "{notice}");
        assert!(notice.contains("Forward UDP"), "{notice}");
        assert!(!notice.contains("TCP"), "{notice}");
        let details = net.details.join("\n");
        // The router's own reason is the ladder's, not a copy of it (PCP's result 2,
        // NOT_AUTHORIZED: the code the recorded refusal answers with).
        let reason = sf_net::natpmp::result_text(2);
        assert!(details.contains(reason), "{details}");
        assert!(details.contains("port sharing"), "{details}");
        for want in [
            "port map: advice: Forward UDP",
            "port map: hint: FRITZ!Box",
            "join code: ",
        ] {
            assert!(
                log.iter().any(|l| l.starts_with(want)),
                "{want} is in the log: {log:?}"
            );
        }
        assert!(
            log.iter()
                .any(|l| l.contains("PCP map") && l.contains("failed")),
            "the ladder's stage is in the log: {log:?}"
        );
        assert!(
            log.iter().any(|l| l.contains("this PC's address")),
            "the ladder's first stage is in the log: {log:?}"
        );
        // Nothing is held: a refused ladder leaves no guard behind.
        assert!(host.port_guard.is_none());
        // A join code still exists (the STUN servers did not answer: the code carries the LAN
        // endpoint only), so the lobby is not a dead end.
        assert!(host.code.is_some(), "{notice}");
        drop(host);
        let seen = responder.join().unwrap_or(0);
        assert!(seen > 0, "the ladder asked the fake gateway");
    }

    /// The internet path over loopback (MP-01-18): the host asks two STUN servers (UPnP
    /// off), shows its join code; the joiner takes the code, asks STUN for its answer code,
    /// punches, and joins through the same Announce / Hello path as on the LAN.
    #[test]
    fn a_join_code_joins_through_stun_and_the_punch() {
        let (Some(a), Some(b)) = (fake_stun(0), fake_stun(0)) else {
            return;
        };
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 0x1234_5678)
        else {
            return;
        };
        host.want_internet(vec![a.clone(), b.clone()], false);
        for _ in 0..5 {
            host.pump();
        }
        let notice = host.net_box().flat(host.code.as_deref());
        assert!(notice.contains(netbox::UPNP_OFF), "{notice}");
        assert!(notice.contains("Forward UDP"), "{notice}");
        assert!(notice.contains("passes the join code"), "{notice}");
        let code = host.code.clone().unwrap_or_default();
        assert!(!code.is_empty(), "the host's join code");
        let decoded = sf_net::punch::decode_code(&code);
        assert!(decoded.is_ok(), "our own code decodes");
        let Ok(endpoints) = decoded else {
            return;
        };
        assert_eq!(endpoints.nonce, 0x1234_5678);
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.ready_wish = true;
        joiner.map_hasher = Some(Box::new(|_: &str| 9));
        joiner.hero = hero_blob(None, None, None);
        joiner.join_code(endpoints, vec![a, b]);
        for _ in 0..600 {
            host.pump();
            joiner.pump();
            if joiner.waiting.is_none() && joiner.me() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(joiner.me(), 2, "joined by the code: {:?}", joiner.refusal);
        let answer = joiner.code.clone().unwrap_or_default();
        assert!(!answer.is_empty(), "the joiner's answer code");
        assert_eq!(
            sf_net::punch::decode_code(&answer).map(|e| e.nonce).ok(),
            Some(0x1234_5678),
            "the answer code echoes the host's session"
        );
        assert_eq!(joiner.seat_table(), host.seat_table());
        // The host takes the answer code from its chat line as a punch, not as a chat line.
        host.say(&answer);
        assert!(host.chat.is_empty());
        assert_eq!(host.notice.as_deref(), Some(netbox::PUNCHING));
        assert!(
            host.net_box().flat(host.code.as_deref()).contains(&code),
            "the join code stays on the screen"
        );
    }

    /// The network box's keys are sf-net's own sentences (the log's), so a changed sentence
    /// cannot leave the translated one behind.
    #[test]
    fn the_network_texts_are_sf_nets_own() {
        use sf_net::punch::NatKind;
        assert_eq!(NatKind::Unknown.notice(), netbox::NAT_UNKNOWN);
        assert_eq!(NatKind::Cone.notice(), netbox::NAT_CONE);
        assert_eq!(NatKind::Symmetric.notice(), netbox::NAT_SYMMETRIC);
        assert_eq!(sf_net::portmap::MANUAL_FORWARD, netbox::MANUAL_FORWARD);
        assert_eq!(sf_net::portmap::THIS_PC, netbox::THIS_PC);
        assert_eq!(sf_net::portmap::FRITZ_HINT, netbox::FRITZ_HINT);
    }

    /// Two STUN servers that see different ports (a symmetric NAT): the host's notice says
    /// in plain words that the punch cannot pass and what to do instead.
    #[test]
    fn a_symmetric_nat_is_named_with_what_to_do_instead() {
        let (Some(a), Some(b)) = (fake_stun(0), fake_stun(1)) else {
            return;
        };
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 3) else {
            return;
        };
        host.want_internet(vec![a, b], false);
        for _ in 0..5 {
            host.pump();
        }
        let notice = host.net_box().flat(host.code.as_deref());
        assert!(notice.contains("symmetric NAT"), "{notice}");
        assert!(notice.contains("use LAN play"), "{notice}");
    }

    /// A joiner whose copy of the map differs (or that has none) is refused with the map's
    /// name in the reason, over the same loopback path.
    #[test]
    fn a_joiner_with_another_map_file_is_refused_readably() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.map_hasher = Some(Box::new(|_: &str| 0));
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.refusal.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let refusal = joiner.refusal.clone().unwrap_or_default();
        assert!(refusal.contains("do not have the map The_Pit"), "{refusal}");
        assert_eq!(host.joined(), 1, "nobody got in");
    }

    /// NET-01-01: a joiner whose executable, `gamedata.cff` or `jobdata.des` differs is refused
    /// at the door, with the file named - the engine's four checksum pairs, then the password
    /// (UI-01-218, `0x00612250`). One loopback round per file; the identity is the only thing
    /// that differs, so the reason is exactly the file's.
    #[test]
    fn a_joiner_with_another_file_is_refused_per_file() {
        for (which, want) in [
            ("exe", "different game executable"),
            ("gamedata", "different data/gamedata.cff"),
            ("jobdata", "different data/jobdata.des"),
        ] {
            let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
                return;
            };
            let port = host.link.local_addr().port();
            let Ok(mut joiner) = LobbyNet::join("joiner") else {
                return;
            };
            let mut identity = test_identity();
            assert!(alter_identity(&mut identity, which), "unknown file {which}");
            joiner.identity = identity;
            joiner.map_hasher = Some(Box::new(|_: &str| 9));
            joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
            for _ in 0..400 {
                host.pump();
                joiner.pump();
                if joiner.refusal.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let refusal = joiner.refusal.clone().unwrap_or_default();
            assert!(refusal.contains(want), "{which}: {refusal}");
            assert_eq!(host.joined(), 1, "{which}: nobody got in");
        }
    }

    /// NET-01-01: the password is asked *after* the files (UI-01-218), and a file neither side
    /// could read (hash 0) is refused readably instead of joining.
    #[test]
    fn the_file_check_runs_before_the_password_and_a_zero_file_is_refused() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        host.host.as_mut().unwrap().set_password("pw");
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        let mut identity = test_identity();
        identity.gamedata ^= 1;
        joiner.identity = identity;
        joiner.password = String::new();
        joiner.map_hasher = Some(Box::new(|_: &str| 9));
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.refusal.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let refusal = joiner.refusal.clone().unwrap_or_default();
        assert!(
            refusal.contains("data/gamedata.cff"),
            "the file is checked before the password: {refusal}"
        );
        // The other way round: the files match, the password is missing -> the password's line.
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        host.host.as_mut().unwrap().set_password("pw");
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.map_hasher = Some(Box::new(|_: &str| 9));
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if joiner.refusal.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let refusal = joiner.refusal.clone().unwrap_or_default();
        assert!(refusal.contains("wants a password"), "{refusal}");
    }

    /// NET-01-10: a joiner that goes silent loses its seat - the host drops it from its player
    /// list (the engine's `0x0060B800`), the seat is open again and the `waiting for` line names
    /// the open seat instead of the player who will never answer.
    #[test]
    fn a_joiner_that_falls_silent_is_removed_from_its_seat() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        let port = host.link.local_addr().port();
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        joiner.identity = test_identity();
        joiner.map_hasher = Some(Box::new(|_: &str| 9));
        joiner.hero = hero_blob(None, None, None);
        joiner.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            joiner.pump();
            if host.joined() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(host.joined(), 2, "the joiner got in");
        assert_ne!(host.waiting, None, "it has not readied: the host waits");
        // The joiner's process ends: nothing arrives from it any more.
        drop(joiner);
        let mut gone = false;
        for _ in 0..(DROP_SILENT_FRAMES + 120) {
            host.pump();
            if host.joined() == 1 {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(gone, "the silent player was dropped from the lobby");
        assert_eq!(
            host.waiting.as_deref(),
            Some("waiting for a player to take the open seat")
        );
        // The seat it held is free: the next player takes it.
        let Ok(mut other) = LobbyNet::join("other") else {
            return;
        };
        other.identity = test_identity();
        other.map_hasher = Some(Box::new(|_: &str| 9));
        other.join_addr = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        for _ in 0..400 {
            host.pump();
            other.pump();
            if other.me() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(other.me(), 2, "the freed seat is the one taken");
    }

    /// `LobbyNet` is not `Send` (its map hasher is a plain `Fn` trait object); these
    /// tests only move it to the pump thread and never share it, and leave the hasher
    /// unset, so the move is sound here.
    struct PumpOnThread(LobbyNet);
    unsafe impl Send for PumpOnThread {}
    impl PumpOnThread {
        fn pump(&mut self) -> Vec<String> {
            self.0.pump()
        }
    }

    /// auditshell76 (REPORT.md:363): a peer flooding the host socket must not hold one
    /// `pump` (hence the window thread) past a fixed per-frame budget. The flood runs on
    /// its own thread until the test stops it; one pump on another thread must return
    /// while the flood is still running.
    #[test]
    #[allow(clippy::panic)]
    fn a_flooding_peer_does_not_hold_the_hosts_pump() {
        let Ok(mut host) = LobbyNet::host(pit_setup(), "host", 0, test_identity(), 5) else {
            return;
        };
        let Ok(raw) = std::net::UdpSocket::bind("127.0.0.1:0") else {
            return;
        };
        let Ok(raw_addr) = raw.local_addr() else {
            return;
        };
        host.link.set_peer(PeerId(2), raw_addr);
        let target = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            host.link.local_addr().port(),
        );
        let Ok(frame) = sf_net::proto::encode_message(&Message::Chat {
            player: 2,
            to: 0,
            text: "flood".into(),
        }) else {
            return;
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flood_stop = stop.clone();
        let flooder = std::thread::spawn(move || {
            while !flood_stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = raw.send_to(&frame, target);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut host = PumpOnThread(host);
        std::thread::spawn(move || {
            let notes = host.pump();
            let _ = tx.send(notes.len());
        });
        let done = rx.recv_timeout(std::time::Duration::from_millis(1500));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = flooder.join();
        match done {
            Ok(count) => assert!(
                count <= 300,
                "one pump made {count} notes: the flood was drained without a per-frame bound"
            ),
            Err(e) => {
                let drained = rx.recv_timeout(std::time::Duration::from_secs(10));
                panic!(
                    "one pump did not return under the flood ({e}); after it stopped: {drained:?}"
                );
            }
        }
    }

    /// auditshell76 (REPORT.md:363): the same bound on the joiner's pump.
    #[test]
    #[allow(clippy::panic)]
    fn a_flooding_peer_does_not_hold_the_joiners_pump() {
        let Ok(mut joiner) = LobbyNet::join("joiner") else {
            return;
        };
        let Ok(raw) = std::net::UdpSocket::bind("127.0.0.1:0") else {
            return;
        };
        let Ok(raw_addr) = raw.local_addr() else {
            return;
        };
        joiner.link.set_peer(HOST, raw_addr);
        let target = SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            joiner.link.local_addr().port(),
        );
        let Ok(frame) = sf_net::proto::encode_message(&Message::Ping { nonce: 7 }) else {
            return;
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flood_stop = stop.clone();
        let flooder = std::thread::spawn(move || {
            while !flood_stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = raw.send_to(&frame, target);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut joiner = PumpOnThread(joiner);
        std::thread::spawn(move || {
            let notes = joiner.pump();
            let _ = tx.send(notes.len());
        });
        let done = rx.recv_timeout(std::time::Duration::from_millis(1500));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = flooder.join();
        match done {
            Ok(count) => assert!(count <= 300, "one pump made {count} notes under the flood"),
            Err(e) => {
                let drained = rx.recv_timeout(std::time::Duration::from_secs(10));
                panic!(
                    "one pump did not return under the flood ({e}); after it stopped: {drained:?}"
                );
            }
        }
    }

    /// auditshell76 (REPORT.md:378): a clipboard tool that never answers is killed at
    /// the timeout instead of freezing the UI thread. The stub is a real PowerShell
    /// sleeping past any bound (Windows ships it; the tool list above names it too).
    #[cfg(windows)]
    #[test]
    fn a_hung_clipboard_tool_is_killed_at_the_timeout() {
        let tools: [(&str, &[&str]); 1] = [(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ],
        )];
        let started = std::time::Instant::now();
        let text = paste_from_tools(&tools, PASTE_TIMEOUT);
        assert_eq!(text, "", "a hung tool pastes nothing");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "the paste waited {:?} for a hung tool",
            started.elapsed()
        );
    }

    /// auditshell76 (REPORT.md:378): a huge clipboard yields at most the byte cap (the
    /// consumer keeps the first line; a first line past the cap is cut there), and a
    /// small two-line clipboard yields its first line.
    #[cfg(windows)]
    #[test]
    fn a_huge_clipboard_is_capped_at_the_first_line() {
        let huge: [(&str, &[&str]); 1] = [(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::Out.Write(('x' * 1000000) + \"`nsecond\")",
            ],
        )];
        // Not the game's bound: PowerShell alone took 11 s to start on a fully loaded machine.
        let patient = std::time::Duration::from_secs(120);
        let text = paste_from_tools(&huge, patient);
        assert!(
            !text.is_empty() && text.len() <= PASTE_MAX_BYTES && text.bytes().all(|b| b == b'x'),
            "the paste read {} bytes of a 1 MB first line",
            text.len()
        );
        let small: [(&str, &[&str]); 1] = [(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::Out.Write(\"first line`nsecond line\")",
            ],
        )];
        assert_eq!(paste_from_tools(&small, patient), "first line");
    }
}

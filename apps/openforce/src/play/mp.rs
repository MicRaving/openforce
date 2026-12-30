// SPDX-License-Identifier: GPL-3.0-or-later
//! The lockstep session inside the game (brief phase P7 part B, MP-01-20b).
//!
//! A multiplayer free game runs the same world on every peer. The window never applies its own
//! player's commands at once: [`crate::play::Game::queue`] and the UI's drained writes go to
//! [`MpPlay::push`], and each tick asks the session first ([`MpPlay::begin_tick`]): the outbox is
//! queued for `tick + INPUT_DELAY` and the tick runs only when every player's commands for it are
//! in, applied at its start in the session's order (`sf_net::Session`, MP-01-14). Every 16th
//! tick the world hash and the computer seats' digest go to the session, which compares them
//! with the peers' ([`MpPlay::end_tick`]); a mismatch stops the game on every peer with a notice
//! naming the tick. A lockstep peer cannot stop alone, so the menu and the pause key do not hold
//! the world in a session (`Game::frame`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::SocketAddr;
use std::time::Instant;

use sf_game::sync::SyncHasher;
use sf_game::Command;
use sf_net::proto::{self, Message, Refusal, SeatByte, CHAT_ALL, MAGIC, PROTOCOL_VERSION};
use sf_net::rejoin::{self, Expect, Verdict};
use sf_net::transfer::{Checkpoint, Receiver};
use sf_net::{Desync, Link, PeerId, Session, UdpLink, HASH_EVERY};

/// Silence after which a returning player's `Hello` may take its seat back (MP-01-21): the
/// heartbeat pings every second, so three seconds of nothing is a process that is gone.
pub const REJOIN_AFTER_MS: u64 = 3_000;
/// Silence after which the player is told the game waits for a peer (MP-01-22).
pub const SLOW_NOTICE_MS: u64 = 3_000;
/// How many copies of a goodbye go out: the datagram is not acknowledged, and who sends it is gone
/// before anyone could ask again.
const LEAVE_COPIES: usize = 3;
/// Silence after which the peer counts as lost and the notice says how it can come back.
pub const LOST_NOTICE_MS: u64 = 10_000;
/// How long the host waits for the shell to hand it the checkpoint's bytes.
const CHECKPOINT_ASK_MS: u64 = 30_000;
/// A checkpoint transfer that makes no progress for this long is abandoned.
const CHECKPOINT_STALL_MS: u64 = 20_000;
/// The longest a checkpoint transfer may take in all.
const CHECKPOINT_TOTAL_MS: u64 = 240_000;
/// How long the host keeps telling a target to go before it gives up on hearing it resume.
const GO_GIVE_UP_MS: u64 = 60_000;

/// What the host needs to let a dropped player back in (MP-01-21): the handshake it checks, the
/// seat table and the lobby's setup it answers with. `None` on a joiner.
#[derive(Clone)]
pub struct HostInfo {
    pub expect: Expect,
    pub name: String,
    pub map_stem: String,
    pub seats: Vec<SeatByte>,
    pub difficulty: u8,
    pub seed: u64,
    /// The lobby's setup, encoded (the `Lobby` frame's payload).
    pub setup: Vec<u8>,
    pub password: bool,
}

/// The checkpoint's progress on the host.
enum Resync {
    Idle,
    /// A returning player was admitted; the shell is asked for the world's bytes.
    Asked {
        owner: u16,
        addr: SocketAddr,
        since: u64,
    },
    /// The bytes are being sent to every target; committed once all hold them.
    Sending {
        /// The returning player and its address; `None` for the host's own load of a saved game.
        rejoiner: Option<(u16, SocketAddr)>,
        epoch: u8,
        tick: u64,
        cp: Box<Checkpoint>,
        host_blob: Vec<u8>,
        since: u64,
        progress: (u32, u64),
    },
}

/// What the shell must do for the session.
pub enum MpEvent {
    /// The host: save the world as it stands and hand the bytes to
    /// [`MpPlay::provide_checkpoint`] (a returning player is waiting).
    NeedCheckpoint { epoch: u8 },
    /// Every peer holds the same checkpoint and the host said go: replace the world with it and
    /// carry the session over ([`MpPlay::into_parts`], [`MpPlay::from_parts`]).
    Resume { epoch: u8, tick: u64, blob: Vec<u8> },
}

/// Whom a chat line is for: the engine's channel 2 "all" and channel 1 "team"
/// (MP-01-30).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatChannel {
    #[default]
    All,
    Team,
}

/// What a session hands over when the world is replaced by a checkpoint.
pub struct MpParts {
    pub link: UdpLink,
    pub me: u16,
    pub players: Vec<u16>,
    pub names: BTreeMap<u16, String>,
    /// The human players' alliance bytes, by owner (a player without a team has none).
    pub alliances: BTreeMap<u16, u8>,
    /// The human players' hero cards (a checkpoint carries them, [`pack_checkpoint`]).
    pub cards: BTreeMap<u16, sf_net::hero::HeroCard>,
    pub host: Option<HostInfo>,
    pub guard: Option<sf_net::portmap::PortGuard>,
    pub child: Option<std::process::Child>,
    pub child_exit: Option<i32>,
    /// The targets the host still tells to go (until they speak in the new epoch).
    pub go_pending: BTreeSet<u16>,
    pub rejoins: u32,
    /// The players that said goodbye and are still in the world (MP-01-34).
    pub leaving: BTreeSet<u16>,
}

/// The lobby's host owner (the host takes the first open seat, MP-01-15).
pub const HOST_OWNER: u16 = 1;

/// The checkpoint container's magic.
const PACK_MAGIC: [u8; 4] = *b"OFMK";

/// The checkpoint every peer loads (MP-01-21): the host's save of the world and the human players'
/// hero cards. The retail savegame holds one player database (owner 1's, `sf-gamesave`), so the
/// cards are what rebuilds the other humans' own records after the load
/// (`Shell::restore_human_records`).
pub fn pack_checkpoint(save: &[u8], cards: &BTreeMap<u16, sf_net::hero::HeroCard>) -> Vec<u8> {
    let mut out = Vec::with_capacity(save.len() + 64);
    out.extend_from_slice(&PACK_MAGIC);
    out.extend_from_slice(&u32::try_from(save.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(save);
    let encoded: Vec<(u16, Vec<u8>)> = cards
        .iter()
        .filter_map(|(owner, card)| Some((*owner, card.encode().ok()?)))
        .collect();
    out.push(u8::try_from(encoded.len()).unwrap_or(0));
    for (owner, blob) in encoded {
        out.extend_from_slice(&owner.to_le_bytes());
        out.extend_from_slice(&u32::try_from(blob.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&blob);
    }
    out
}

/// A checkpoint's save bytes and cards; `None` for bytes that are not a checkpoint.
pub fn unpack_checkpoint(bytes: &[u8]) -> Option<(&[u8], BTreeMap<u16, sf_net::hero::HeroCard>)> {
    let rest = bytes.strip_prefix(&PACK_MAGIC)?;
    let len = usize::try_from(u32::from_le_bytes(rest.get(..4)?.try_into().ok()?)).ok()?;
    let rest = rest.get(4..)?;
    let save = rest.get(..len)?;
    let mut rest = rest.get(len..)?;
    let count = usize::from(*rest.first()?);
    rest = rest.get(1..)?;
    let mut cards = BTreeMap::new();
    for _ in 0..count {
        let owner = u16::from_le_bytes(rest.get(..2)?.try_into().ok()?);
        let n = usize::try_from(u32::from_le_bytes(rest.get(2..6)?.try_into().ok()?)).ok()?;
        let blob = rest.get(6..6 + n)?;
        rest = rest.get(6 + n..)?;
        if let Ok(card) = sf_net::hero::HeroCard::decode(blob) {
            cards.insert(owner, card);
        }
    }
    Some((save, cards))
}

/// One peer's session in the game.
pub struct MpPlay {
    session: Session,
    link: UdpLink,
    /// This window's own owner (the lobby's player number).
    me: u16,
    players: Vec<u16>,
    /// The human players' lobby names, by owner.
    names: BTreeMap<u16, String>,
    /// The human players' alliance bytes, by owner (MP-01-30).
    alliances: BTreeMap<u16, u8>,
    cards: BTreeMap<u16, sf_net::hero::HeroCard>,
    /// The host's rejoin material (`None` on a joiner).
    host: Option<HostInfo>,
    /// The commands this window's player gave since the last queued tick.
    outbox: Vec<Command>,
    /// The pump counter (the session's resend pacing).
    step: u64,
    /// The hashes this peer observed, by tick (the probe and the proof read them).
    hashes: BTreeMap<u64, u64>,
    /// Ticks the session held back (waiting for a peer).
    waited: u64,
    /// The desync was told to the player.
    desync_told: bool,
    /// The host's router mapping (UPnP), held while the session runs.
    guard: Option<sf_net::portmap::PortGuard>,
    /// The scenario's joiner process, if this window spawned one.
    child: Option<std::process::Child>,
    child_exit: Option<i32>,
    /// The session's clock.
    started: Instant,
    /// The host's checkpoint, and a peer's receiving half of it.
    resync: Resync,
    receiver: Receiver,
    /// What the shell must act on, oldest first.
    events: VecDeque<MpEvent>,
    /// The world is being replaced: no tick runs until the new session starts.
    frozen: bool,
    /// Lines for the player (what the game waits for, who is gone, who is back).
    notices: Vec<String>,
    /// The peers that said goodbye or whose silence reached [`LOST_NOTICE_MS`], until the shell
    /// takes them (its 0x1B90 "Player has left the game").
    parted: Vec<u16>,
    /// The peers that said goodbye. The silence watch has nothing more to tell of them, and their
    /// seats are not given back: they leave the world a few ticks later (MP-01-34).
    left: BTreeSet<u16>,
    /// The players the tick being started is the first one without: the game takes them off the
    /// world before the tick's commands ([`MpPlay::take_departures`], MP-01-34).
    departures: Vec<u16>,
    /// How far each peer's silence was told: 1 waiting, 2 lost.
    told: BTreeMap<u16, u8>,
    last_watch_ms: u64,
    /// The targets still told to go after a resume, and since when.
    go_pending: BTreeSet<u16>,
    go_since: u64,
    /// How many players rejoined during this run.
    rejoins: u32,
    /// The checkpoint's progress as a player reads it (percent), while one is sent or received.
    transfer_percent: Option<u32>,
    /// The chat lines this peer has, oldest first: received ones and its own (NET-02: the
    /// engine's chat window `CUiChat` `0x009CD320`, on the session's channel).
    chat: Vec<(u16, String)>,
    /// The world's hash when the session's first tick ran (`mp.session.start`): two windows
    /// print it alike when their worlds were built alike, before any command moved them.
    start_hash: Option<u64>,
}

impl MpPlay {
    /// A session for `me` among `players` (owners, this one included) over the lobby's socket,
    /// starting after `start_tick` (the world's tick when the game was built).
    pub fn new(link: UdpLink, me: u16, players: &[u16], start_tick: u64) -> Self {
        Self::build(
            MpParts {
                link,
                me,
                players: players.to_vec(),
                names: BTreeMap::new(),
                alliances: BTreeMap::new(),
                cards: BTreeMap::new(),
                host: None,
                guard: None,
                child: None,
                child_exit: None,
                go_pending: BTreeSet::new(),
                rejoins: 0,
                leaving: BTreeSet::new(),
            },
            0,
            start_tick,
        )
    }

    /// The session after a checkpoint was loaded (MP-01-21): the same socket and roster, a new
    /// epoch, fresh streams from the checkpoint's tick.
    pub fn from_parts(parts: MpParts, epoch: u8, start_tick: u64) -> Self {
        Self::build(parts, epoch, start_tick)
    }

    fn build(mut parts: MpParts, epoch: u8, start_tick: u64) -> Self {
        let me = parts.me;
        // The relay (MP-01-22): the lobby registers only the host's address with a joiner, so a
        // joiner reaches the other joiners through the host, and the host forwards.
        let via = (me != HOST_OWNER).then_some(PeerId(HOST_OWNER));
        parts.link.set_relay(PeerId(me), via, me == HOST_OWNER);
        let peers: Vec<PeerId> = parts.players.iter().map(|p| PeerId(*p)).collect();
        let mut session = Session::resume(PeerId(me), peers, start_tick, epoch);
        // A goodbye the session before had not finished with (MP-01-34).
        let left: BTreeSet<u16> = parts
            .leaving
            .iter()
            .copied()
            .filter(|p| parts.players.contains(p))
            .collect();
        if me == HOST_OWNER {
            for player in &left {
                session.close(PeerId(*player));
            }
        }
        let told = left.iter().map(|p| (*p, 2)).collect();
        MpPlay {
            session,
            link: parts.link,
            me,
            players: parts.players,
            names: parts.names,
            alliances: parts.alliances,
            cards: parts.cards,
            host: parts.host,
            outbox: Vec::new(),
            step: 0,
            hashes: BTreeMap::new(),
            waited: 0,
            desync_told: false,
            guard: parts.guard,
            child: parts.child,
            child_exit: parts.child_exit,
            started: Instant::now(),
            resync: Resync::Idle,
            receiver: Receiver::default(),
            events: VecDeque::new(),
            frozen: false,
            notices: Vec::new(),
            parted: Vec::new(),
            left,
            departures: Vec::new(),
            told,
            last_watch_ms: 0,
            go_pending: parts.go_pending,
            go_since: 0,
            rejoins: parts.rejoins,
            transfer_percent: None,
            chat: Vec::new(),
            start_hash: None,
        }
    }

    /// Take the session apart to carry its socket and roster into the next one.
    pub fn into_parts(mut self) -> MpParts {
        MpParts {
            link: self.link,
            me: self.me,
            players: self.players,
            names: self.names,
            alliances: self.alliances,
            cards: self.cards,
            host: self.host,
            guard: self.guard.take(),
            child: self.child.take(),
            child_exit: self.child_exit,
            go_pending: std::mem::take(&mut self.go_pending),
            rejoins: self.rejoins,
            leaving: self.left,
        }
    }

    /// The lobby's names of the human players, by owner (the host judges a returning player by
    /// them), and what the host needs to answer one.
    pub fn set_roster(
        &mut self,
        names: BTreeMap<u16, String>,
        cards: BTreeMap<u16, sf_net::hero::HeroCard>,
        host: Option<HostInfo>,
    ) {
        self.names = names;
        self.cards = cards;
        self.host = host;
    }

    /// The players' alliance bytes, by owner, from the lobby's seat table
    /// ([`sf_net::lobby::team_bytes`]); a player that is not named has none.
    pub fn set_alliances(&mut self, alliances: BTreeMap<u16, u8>) {
        self.alliances = alliances;
    }

    /// A player's alliance byte, [`CHAT_ALL`] (0xFF, the engine's default) for none.
    pub fn alliance(&self, owner: u16) -> u8 {
        self.alliances.get(&owner).copied().unwrap_or(CHAT_ALL)
    }

    /// Whether a line addressed to `to` reaches `owner`.
    fn chat_reaches(&self, to: u8, owner: u16) -> bool {
        to == CHAT_ALL || self.alliance(owner) == to
    }

    /// The human players' hero cards (the checkpoint carries them).
    pub fn cards(&self) -> &BTreeMap<u16, sf_net::hero::HeroCard> {
        &self.cards
    }

    /// The session's epoch (0 until the first resume).
    pub fn epoch(&self) -> u8 {
        self.session.epoch()
    }

    /// How many players rejoined during this run.
    pub fn rejoins(&self) -> u32 {
        self.rejoins
    }

    /// How far the silence of any peer has been told: 0 nothing, 1 "waiting for", 2 "lost the
    /// connection" (the probe and the proof read it).
    pub fn told_level(&self) -> u8 {
        self.told.values().copied().max().unwrap_or(0)
    }

    /// Datagrams of another epoch the session ignored.
    pub fn stale(&self) -> u64 {
        self.session.stale()
    }

    /// The checkpoint state for the probe: `idle`, `asked`, `sending`, `receiving`.
    pub fn resync_state(&self) -> &'static str {
        match self.resync {
            Resync::Idle => {
                if self.receiver.incoming().is_some() {
                    "receiving"
                } else {
                    "idle"
                }
            }
            Resync::Asked { .. } => "asked",
            Resync::Sending { .. } => "sending",
        }
    }

    /// The milliseconds the session has run.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The name the notices use for a player.
    fn name_of(&self, owner: u16) -> String {
        match self.names.get(&owner) {
            Some(name) if !name.is_empty() => name.clone(),
            _ => format!("player {owner}"),
        }
    }

    /// The next thing the shell must do, if any.
    pub fn take_event(&mut self) -> Option<MpEvent> {
        self.events.pop_front()
    }

    /// The lines the player should read (drained).
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// The peers whose silence became a loss since the last call (the shell posts the engine's
    /// `0x1B90` "Player has left the game" for each; MP-01-22's lost watch has no other gone
    /// event).
    pub fn take_parted(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.parted)
    }

    /// The peers that said goodbye in this session: they do not come back (MP-01-34).
    pub fn goodbyes(&self) -> impl Iterator<Item = u16> + '_ {
        self.left.iter().copied()
    }

    /// Say goodbye to every peer before the game is dropped (orders26), so a peer posts the
    /// engine's `0x1B90` at once instead of waiting out the ten-second silence watch (MP-01-22).
    /// The datagrams go out on the session socket the lobby handed over; a joiner's goodbye to
    /// another joiner goes through the host (the link's relay), which names its sender.
    pub fn leave(&mut self) {
        let Ok(frame) = proto::encode_message(&Message::Leave) else {
            return;
        };
        for _ in 0..LEAVE_COPIES {
            for player in &self.players {
                if *player != self.me {
                    self.link.send(PeerId(*player), &frame);
                }
            }
        }
    }

    /// The transfer's progress in percent, while a checkpoint is sent or received.
    pub fn transfer_percent(&self) -> Option<u32> {
        self.transfer_percent
    }

    /// The host: the shell's save of the world as it stands (`tick` is the world's tick), to be
    /// sent to every peer that is still here and to the returning player. `Err` tells the
    /// returning player the world could not be saved.
    pub fn provide_checkpoint(
        &mut self,
        epoch: u8,
        tick: u64,
        blob: Vec<u8>,
    ) -> Result<(), String> {
        let Resync::Asked { owner, addr, .. } = self.resync else {
            return Err("no player is waiting for a checkpoint".to_string());
        };
        let now = self.now_ms();
        let silent: Vec<u16> = self
            .session
            .silent_peers(REJOIN_AFTER_MS)
            .into_iter()
            .map(|(p, _)| p.0)
            .collect();
        // Everyone still talking gets the world, and the returning player; another dropped peer
        // is not waited for (the game waits for it afterwards, by the lockstep itself).
        let targets: Vec<u16> = self
            .players
            .iter()
            .copied()
            .filter(|p| *p != self.me && !self.left.contains(p))
            .filter(|p| *p == owner || !silent.contains(p))
            .collect();
        match Checkpoint::new(epoch, tick, blob.clone(), &targets) {
            Ok(cp) => {
                self.resync = Resync::Sending {
                    rejoiner: Some((owner, addr)),
                    epoch,
                    tick,
                    cp: Box::new(cp),
                    host_blob: blob,
                    since: now,
                    progress: (0, now),
                };
                Ok(())
            }
            Err(e) => {
                self.refuse_rejoiner(addr, &format!("the host could not save the game: {e}"));
                self.resync = Resync::Idle;
                Err(e.to_string())
            }
        }
    }

    /// The host loads a saved game of this session's players (MP-01-21): `container` is
    /// [`pack_checkpoint`] of the file and its cards. It is sent to every peer still here and,
    /// once all hold it, loaded on every side at a new epoch, exactly as a returning player's
    /// checkpoint is. A single-human session loads it at once.
    pub fn begin_reload(&mut self, container: Vec<u8>, tick: u64) -> Result<(), String> {
        if self.me != HOST_OWNER {
            return Err("only the host can load a saved game in a session".to_string());
        }
        if !matches!(self.resync, Resync::Idle) {
            return Err("a checkpoint is being sent already".to_string());
        }
        if let Some(leaver) = self.session.leaving().first() {
            return Err(format!(
                "{} is just leaving; try again in a moment",
                self.name_of(leaver.0)
            ));
        }
        let now = self.now_ms();
        let epoch = self.session.epoch().wrapping_add(1);
        let silent: Vec<u16> = self
            .session
            .silent_peers(REJOIN_AFTER_MS)
            .into_iter()
            .map(|(p, _)| p.0)
            .collect();
        if let Some(gone) = self.players.iter().find(|p| silent.contains(p)) {
            return Err(format!(
                "{} is not connected; the saved game waits until they are back",
                self.name_of(*gone)
            ));
        }
        let targets: Vec<u16> = self
            .players
            .iter()
            .copied()
            .filter(|p| *p != self.me)
            .collect();
        match Checkpoint::new(epoch, tick, container.clone(), &targets) {
            Ok(cp) => {
                self.resync = Resync::Sending {
                    rejoiner: None,
                    epoch,
                    tick,
                    cp: Box::new(cp),
                    host_blob: container,
                    since: now,
                    progress: (0, now),
                };
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// The shell could not save: tell the returning player and let the game go on.
    pub fn checkpoint_failed(&mut self, why: &str) {
        match self.resync {
            Resync::Asked { addr, .. }
            | Resync::Sending {
                rejoiner: Some((_, addr)),
                ..
            } => self.refuse_rejoiner(addr, why),
            _ => {}
        }
        self.resync = Resync::Idle;
        self.notices
            .push(format!("A player could not rejoin: {why}"));
    }

    fn refuse_rejoiner(&mut self, addr: SocketAddr, text: &str) {
        let refusal = Message::Refused {
            reason: Refusal::Other,
            text: text.chars().take(proto::MAX_TEXT).collect(),
        };
        if let Ok(frame) = proto::encode_message(&refusal) {
            self.link.reply(addr, &frame);
        }
    }

    /// The line a desync is told with, once: the tick and both values. The game holds from the
    /// desync on (no tick runs: [`MpPlay::begin_tick`]).
    pub fn take_desync_notice(&mut self) -> Option<String> {
        let d = self.session.desync().filter(|_| !self.desync_told)?;
        self.desync_told = true;
        Some(format!(
            "The game is out of step with player {} at tick {} ({:016x} here, {:016x} there); it is held.",
            d.from.0, d.tick, d.expected, d.actual
        ))
    }

    /// Keep the host's router mapping for the session's life (it is removed when dropped).
    pub fn keep_guard(&mut self, guard: Option<sf_net::portmap::PortGuard>) {
        self.guard = guard;
    }

    /// Keep the scenario's joiner process (the two-window proof waits for its exit). A new one
    /// forgets the exit of the one before.
    pub fn keep_child(&mut self, child: std::process::Child) {
        self.child = Some(child);
        self.child_exit = None;
    }

    /// The UDP port this session's socket is bound to.
    pub fn local_port(&self) -> u16 {
        self.link.local_addr().port()
    }

    /// The joiner child's exit code once it ended (the two-window proof's probe).
    pub fn child_exit(&self) -> Option<i32> {
        self.child_exit
    }

    /// This window's owner.
    pub fn me(&self) -> u16 {
        self.me
    }

    /// The human players' owners, ascending.
    pub fn players(&self) -> &[u16] {
        &self.players
    }

    /// Say a chat line (NET-02). The line joins this peer's own log at once - the sender sees
    /// what it said, as the engine's chat does. A team line is addressed to the sender's own
    /// alliance, so a player without one says it to everyone (MP-01-30). A joiner sends
    /// one copy to the host, which delivers and forwards it by the recipient byte; the host sends
    /// it to the players it is for. Bounded to the protocol's chat length.
    pub fn say(&mut self, text: &str, channel: ChatChannel) {
        let text: String = text.chars().take(sf_net::proto::MAX_TEXT).collect();
        if text.is_empty() {
            return;
        }
        self.chat.push((self.me, text.clone()));
        let to = match channel {
            ChatChannel::All => CHAT_ALL,
            ChatChannel::Team => self.alliance(self.me),
        };
        if self.me == HOST_OWNER {
            self.forward_chat(self.me, to, text);
        } else {
            self.send_chat(HOST_OWNER, self.me, to, text);
        }
    }

    /// The host's half: `sender`'s line to every other player it is for.
    fn forward_chat(&mut self, sender: u16, to: u8, text: String) {
        let others: Vec<u16> = self
            .players
            .iter()
            .copied()
            .filter(|p| *p != sender && *p != self.me && self.chat_reaches(to, *p))
            .collect();
        for player in others {
            self.send_chat(player, sender, to, text.clone());
        }
    }

    fn send_chat(&mut self, peer: u16, sender: u16, to: u8, text: String) {
        let line = Message::Chat {
            player: u8::try_from(sender).unwrap_or(0),
            to,
            text,
        };
        if let Ok(frame) = proto::encode_message(&line) {
            self.link.send(PeerId(peer), &frame);
        }
    }

    /// A chat line that arrived from the peer `from`. The host takes the sender from the link,
    /// keeps the line when it is for itself and forwards it; a joiner takes lines from the host
    /// only, which names the sender.
    fn take_chat(&mut self, from: u16, player: u8, to: u8, text: &str) {
        let sender = if self.me == HOST_OWNER {
            from
        } else if from == HOST_OWNER {
            u16::from(player)
        } else {
            return;
        };
        if sender == self.me || !self.players.contains(&sender) {
            return;
        }
        let text: String = text.chars().take(sf_net::proto::MAX_TEXT).collect();
        if self.chat_reaches(to, self.me) {
            self.chat.push((sender, text.clone()));
        }
        if self.me == HOST_OWNER {
            self.forward_chat(sender, to, text);
        }
    }

    /// The chat lines this peer has, oldest first (the HUD draws the last few).
    pub fn chat(&self) -> &[(u16, String)] {
        &self.chat
    }

    /// The round trip to a player in ms, when the session's heartbeat has measured one (the
    /// player list's " (x ms)", `0x00A54E80`).
    pub fn rtt(&self, owner: u16) -> Option<u64> {
        self.session.rtt_ms(PeerId(owner))
    }

    /// The player list's rows (NET-02, the engine's `CUiPlayerList` `0x00A54C20` refreshed by
    /// `0x00A54E80`): owner, lobby name, and how long the peer has been silent in ms (`None`
    /// while it is heard). The local player's row is the caller's own.
    pub fn roster(&self) -> Vec<(u16, String, Option<u64>)> {
        self.players
            .iter()
            .map(|owner| {
                let silent = if *owner == self.me {
                    None
                } else {
                    self.session.silence(PeerId(*owner))
                };
                (*owner, self.name_of(*owner), silent)
            })
            .collect()
    }

    /// Record the world's hash at the session's first tick (the start proof) and hand it to the
    /// session as the tick's observation, so the two peers compare it like every 16th tick's:
    /// a start the peers built differently is a desync at the start tick, not only at tick 16.
    pub fn observe_start(&mut self, hash: u64, beside: u64) {
        self.start_hash.get_or_insert(hash);
        let tick = self.session.start_tick();
        self.hashes.insert(tick, hash);
        self.session.observe(tick, hash, beside);
    }

    /// The world's hash at the session's start (`mp.session.start`).
    pub fn start_hash(&self) -> Option<u64> {
        self.start_hash
    }

    /// A command of this window's player: it reaches the world through the session.
    pub fn push(&mut self, command: Command) {
        self.outbox.push(command);
    }

    /// Exchange datagrams (every frame, also while the world waits): the session's, the
    /// checkpoint's, the returning players', and the silence watch.
    pub fn pump(&mut self) {
        self.step += 1;
        let now = self.now_ms();
        self.session.set_clock(now);
        self.session.pump(&mut self.link, self.step);
        if let Some(child) = self.child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                self.child_exit = Some(status.code().unwrap_or(-1));
                self.child = None;
            }
        }
        self.take_transfer_messages();
        if self.me == HOST_OWNER {
            self.answer_visitors(now);
        }
        self.drive_resync(now);
        self.tell_go(now);
        self.watch(now);
    }

    /// The checkpoint traffic the session set aside: offers and chunks from the host (a peer
    /// holds them until the go), the targets' acks (the host), the go itself.
    fn take_transfer_messages(&mut self) {
        let host = PeerId(HOST_OWNER);
        for (from, message) in self.session.take_peer_extras() {
            match message {
                Message::SaveOffer { .. } | Message::SaveChunk { .. } if from == host => {
                    for ack in self.receiver.handle(&message) {
                        if let Ok(frame) = proto::encode_message(&ack) {
                            self.link.send(from, &frame);
                        }
                    }
                    self.transfer_percent = self.receiver.incoming().map(|c| {
                        let (have, total) = c.progress();
                        u32::try_from(have * 100 / total.max(1)).unwrap_or(100)
                    });
                }
                Message::SaveAck { epoch, index } => {
                    if let Resync::Sending { cp, .. } = &mut self.resync {
                        cp.ack(from.0, epoch, index);
                    }
                }
                Message::Resume { epoch, go } if from == host => {
                    if go {
                        // A go the peer holds no whole world for (a repeat after it committed)
                        // is ignored.
                        if let Ok((tick, blob)) = self.receiver.commit(epoch) {
                            self.transfer_percent = None;
                            self.frozen = true;
                            self.events.push_back(MpEvent::Resume { epoch, tick, blob });
                        }
                    } else {
                        self.receiver.abort(epoch);
                        self.transfer_percent = None;
                        self.notices
                            .push("The host gave up sending the game; play goes on.".to_string());
                    }
                }
                // In-game chat (NET-02, MP-01-30).
                Message::Chat { player, to, text } => self.take_chat(from.0, player, to, &text),
                // A deliberate leave (orders26): the engine's `0x1B90` is posted at once, not
                // after the ten-second silence watch.
                Message::Leave => {
                    self.tell_goodbye(from.0);
                    // The others play on without the leaver (0x006284B0; MP-01-34).
                    if self.me == HOST_OWNER {
                        self.session.close(from);
                    }
                }
                _ => {}
            }
        }
    }

    /// A player has left on purpose: told once.
    fn tell_goodbye(&mut self, player: u16) {
        if !self.left.insert(player) {
            return;
        }
        // A peer the watch had already given up on is not told a second time.
        if self.told.insert(player, 2) != Some(2) {
            self.parted.push(player);
        }
        let name = self.name_of(player);
        self.notices.push(if player == HOST_OWNER {
            format!("The host ({name}) has left. Leave the game from the menu.")
        } else {
            format!("{name} has left the game.")
        });
    }

    /// The host: strangers' datagrams while the game runs - `Discover` (the game is listed as
    /// running), and a `Hello`, which is a dropped player asking for its seat back (MP-01-21).
    fn answer_visitors(&mut self, now: u64) {
        let visitors = self.link.take_visitors();
        if visitors.is_empty() {
            return;
        }
        let Some(info) = self.host.clone() else {
            // Nobody to answer for: the visitors are dropped (the buffer stays bounded).
            return;
        };
        for (addr, bytes) in visitors {
            let Ok(message) = proto::decode(&bytes) else {
                continue;
            };
            match &message {
                Message::Discover { magic, version, .. } => {
                    if *magic == MAGIC && *version == PROTOCOL_VERSION {
                        let players: Vec<String> = self
                            .players
                            .iter()
                            .map(|owner| self.name_of(*owner))
                            .collect();
                        let announce = Message::Announce {
                            magic: MAGIC,
                            version: PROTOCOL_VERSION,
                            name: info.name.clone(),
                            map_stem: info.map_stem.clone(),
                            seats_used: u8::try_from(self.players.len()).unwrap_or(u8::MAX),
                            seats_total: u8::try_from(self.players.len()).unwrap_or(u8::MAX),
                            players,
                            password: info.password,
                            difficulty: info.difficulty,
                        };
                        if let Ok(frame) = proto::encode_message(&announce) {
                            self.link.reply(addr, &frame);
                        }
                    }
                }
                Message::Ping { nonce } => {
                    if let Ok(frame) = proto::encode_message(&Message::Pong { nonce: *nonce }) {
                        self.link.reply(addr, &frame);
                    }
                }
                Message::Hello { .. } => self.on_hello(addr, &message, &info, now),
                _ => {}
            }
        }
    }

    fn on_hello(&mut self, addr: SocketAddr, hello: &Message, info: &HostInfo, now: u64) {
        let humans: Vec<(u16, String)> = self
            .players
            .iter()
            .filter(|owner| !self.left.contains(owner))
            .map(|owner| (*owner, self.name_of(*owner)))
            .collect();
        let silent: Vec<u16> = self
            .session
            .silent_peers(REJOIN_AFTER_MS)
            .into_iter()
            .map(|(p, _)| p.0)
            .collect();
        match rejoin::judge(hello, &info.expect, &humans, &silent, HOST_OWNER) {
            Verdict::Refuse { reason, text } => {
                let refusal = Message::Refused { reason, text };
                if let Ok(frame) = proto::encode_message(&refusal) {
                    self.link.reply(addr, &frame);
                }
            }
            Verdict::Accept { owner } => {
                let current = match &self.resync {
                    Resync::Idle => None,
                    Resync::Asked { owner, addr, .. }
                    | Resync::Sending {
                        rejoiner: Some((owner, addr)),
                        ..
                    } => Some((*owner, *addr)),
                    // The host's own load of a saved game is under way: nobody else joins now.
                    Resync::Sending { rejoiner: None, .. } => Some((0, addr)),
                };
                match current {
                    // The same player asking again (its Welcome was lost): answer again.
                    Some((o, a)) if o == owner && a == addr => self.welcome(owner, info),
                    Some(_) => self.refuse_rejoiner(
                        addr,
                        "another player is rejoining right now; try again in a moment",
                    ),
                    None => {
                        self.link.set_peer(PeerId(owner), addr);
                        self.welcome(owner, info);
                        self.resync = Resync::Asked {
                            owner,
                            addr,
                            since: now,
                        };
                        self.notices.push(format!(
                            "{} is rejoining: the game is saved and sent to them.",
                            self.name_of(owner)
                        ));
                        self.events.push_back(MpEvent::NeedCheckpoint {
                            epoch: self.session.epoch().wrapping_add(1),
                        });
                    }
                }
            }
        }
    }

    /// The `Welcome` and the lobby's setup to a returning player. Its `start_tick` is non-zero:
    /// that is how the joiner's lobby knows it is rejoining a running game, not joining one.
    fn welcome(&mut self, owner: u16, info: &HostInfo) {
        let welcome = Message::Welcome {
            player: u8::try_from(owner).unwrap_or(0),
            seats: info.seats.clone(),
            difficulty: info.difficulty,
            seed: info.seed,
            start_tick: self.session.applied_tick().max(1),
            session: 1_000_000,
        };
        let lobby = Message::Lobby {
            version: 1_000_000,
            setup: info.setup.clone(),
        };
        for message in [welcome, lobby] {
            if let Ok(frame) = proto::encode_message(&message) {
                self.link.send(PeerId(owner), &frame);
            }
        }
    }

    /// The host's checkpoint: send, commit once every target holds the blob, or give up.
    fn drive_resync(&mut self, now: u64) {
        match std::mem::replace(&mut self.resync, Resync::Idle) {
            Resync::Idle => {}
            Resync::Asked { owner, addr, since } => {
                if now.saturating_sub(since) > CHECKPOINT_ASK_MS {
                    self.refuse_rejoiner(addr, "the host could not save the game in time");
                    self.notices
                        .push("A player could not rejoin: the save took too long.".to_string());
                } else {
                    self.resync = Resync::Asked { owner, addr, since };
                }
            }
            Resync::Sending {
                rejoiner,
                epoch,
                tick,
                mut cp,
                host_blob,
                since,
                mut progress,
            } => {
                for (target, message) in cp.pump(self.step) {
                    if let Ok(frame) = proto::encode_message(&message) {
                        self.link.send(PeerId(target), &frame);
                    }
                }
                let percent = cp.percent();
                self.transfer_percent = Some(percent);
                if percent != progress.0 {
                    progress = (percent, now);
                }
                if cp.all_done() {
                    // Everyone holds the world: commit. The targets are told to go until each
                    // speaks in the new epoch; the host loads the same bytes itself.
                    self.go_pending = cp.targets().into_iter().collect();
                    self.go_since = now;
                    self.transfer_percent = None;
                    self.frozen = true;
                    // The go goes out at once (the targets load while the host does), and again
                    // from the new session until each speaks in the new epoch.
                    if let Ok(frame) = proto::encode_message(&Message::Resume { epoch, go: true }) {
                        for target in cp.targets() {
                            for _ in 0..3 {
                                self.link.send(PeerId(target), &frame);
                            }
                        }
                    }
                    self.events.push_back(MpEvent::Resume {
                        epoch,
                        tick,
                        blob: host_blob,
                    });
                    match rejoiner {
                        Some((owner, _)) => {
                            self.rejoins += 1;
                            self.notices
                                .push(format!("{} is back in the game.", self.name_of(owner)));
                        }
                        None => self
                            .notices
                            .push("The saved game is loaded on every player's side.".to_string()),
                    }
                } else if now.saturating_sub(progress.1) > CHECKPOINT_STALL_MS
                    || now.saturating_sub(since) > CHECKPOINT_TOTAL_MS
                {
                    // Abort: nobody loaded anything, so nothing changed for anyone.
                    for target in cp.targets() {
                        if let Ok(frame) =
                            proto::encode_message(&Message::Resume { epoch, go: false })
                        {
                            self.link.send(PeerId(target), &frame);
                        }
                    }
                    self.transfer_percent = None;
                    match rejoiner {
                        Some((owner, addr)) => {
                            self.refuse_rejoiner(addr, "the game could not be sent in time");
                            self.notices.push(format!(
                                "{} could not rejoin: the game did not reach everyone.",
                                self.name_of(owner)
                            ));
                        }
                        None => self.notices.push(
                            "The saved game did not reach everyone in time; it is not loaded."
                                .to_string(),
                        ),
                    }
                } else {
                    self.resync = Resync::Sending {
                        rejoiner,
                        epoch,
                        tick,
                        cp,
                        host_blob,
                        since,
                        progress,
                    };
                }
            }
        }
    }

    /// After a resume the host keeps telling its targets to go until each speaks in the new
    /// epoch (a lost go would leave a peer in the old one).
    fn tell_go(&mut self, now: u64) {
        // The session that committed is about to be replaced: its targets are the next one's to
        // tell (this session heard them in its own epoch, which proves nothing about the next).
        if self.go_pending.is_empty() || self.frozen {
            return;
        }
        let epoch = self.session.epoch();
        self.go_pending
            .retain(|p| !self.session.heard_in_epoch(PeerId(*p)));
        if self.go_since == 0 {
            self.go_since = now.max(1);
            eprintln!(
                "spellforce: LAN: telling {:?} to go (epoch {epoch}) until they speak",
                self.go_pending
            );
        }
        if now.saturating_sub(self.go_since) > GO_GIVE_UP_MS {
            self.go_pending.clear();
            return;
        }
        if self.step.is_multiple_of(2000) {
            eprintln!(
                "spellforce: LAN: still telling {:?} to go (epoch {epoch}); {} datagrams sent by the link",
                self.go_pending,
                Link::sent(&self.link)
            );
        }
        if let Ok(frame) = proto::encode_message(&Message::Resume { epoch, go: true }) {
            for p in &self.go_pending {
                self.link.send(PeerId(*p), &frame);
            }
        }
    }

    /// The silence watch (MP-01-22): who the game waits for, who is gone, who came back.
    fn watch(&mut self, now: u64) {
        if now.saturating_sub(self.last_watch_ms) < 500 {
            return;
        }
        self.last_watch_ms = now;
        let silent: BTreeMap<u16, u64> = self
            .session
            .silent_peers(SLOW_NOTICE_MS)
            .into_iter()
            .map(|(p, ms)| (p.0, ms))
            .filter(|(p, _)| !self.left.contains(p))
            .collect();
        for (peer, ms) in &silent {
            let level = self.told.get(peer).copied().unwrap_or(0);
            let name = self.name_of(*peer);
            if *ms >= LOST_NOTICE_MS && level < 2 {
                self.told.insert(*peer, 2);
                // The shell's 0x1B90 "Player has left the game": a peer that is gone without a
                // goodbye.
                self.parted.push(*peer);
                let line = if *peer == HOST_OWNER {
                    format!("The host ({name}) has left. Leave the game from the menu.")
                } else if self.me == HOST_OWNER {
                    format!("{name} lost the connection. Game held; they can rejoin.")
                } else {
                    format!("{name} lost the connection. Game held until they rejoin.")
                };
                self.notices.push(line);
            } else if *ms >= SLOW_NOTICE_MS && level < 1 {
                self.told.insert(*peer, 1);
                self.notices
                    .push(format!("Waiting for {name}: no word for {} s.", ms / 1000));
            }
        }
        let back: Vec<u16> = self
            .told
            .keys()
            .copied()
            .filter(|p| !silent.contains_key(p) && !self.left.contains(p))
            .collect();
        for peer in back {
            self.told.remove(&peer);
            let name = self.name_of(peer);
            self.notices.push(format!("{name} is back."));
        }
    }

    /// The commands of `tick` when the session may run it: the outbox is queued first (stamped
    /// `tick + INPUT_DELAY`). `None`: the world waits for a peer (or the session saw a desync,
    /// or a checkpoint is being made or loaded).
    pub fn begin_tick(&mut self, tick: u64) -> Option<Vec<Command>> {
        self.pump();
        if self.frozen
            || !matches!(self.resync, Resync::Idle)
            || self.session.desync().is_some()
            || !self.session.can_run(tick)
        {
            self.waited += 1;
            return None;
        }
        let plan = std::mem::take(&mut self.outbox);
        self.session.queue_local(tick, plan);
        let commands = self.session.run(tick)?;
        for PeerId(player) in self.session.take_departed() {
            // Its goodbye may have been lost on the way here.
            self.tell_goodbye(player);
            self.players.retain(|p| *p != player);
            // The cards are the roster of a save and of a checkpoint.
            self.cards.remove(&player);
            self.departures.push(player);
        }
        Some(commands)
    }

    /// The players that are no longer in the tick just begun, ascending: the caller takes them off
    /// the world ([`sf_game::World::remove_player`]) before it applies the tick's commands. Every
    /// peer gets them at the same tick (MP-01-34).
    pub fn take_departures(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.departures)
    }

    /// After the tick ran: every 16th tick the world hash and the beside-the-world digest go
    /// to the session, which broadcasts and compares them.
    pub fn end_tick(
        &mut self,
        tick: u64,
        world: &sf_game::World,
        computer: Option<&sf_ai::Skirmish>,
    ) {
        if !tick.is_multiple_of(HASH_EVERY) {
            return;
        }
        let hash = world.sync_hash();
        self.hashes.insert(tick, hash);
        self.session.observe(tick, hash, beside(computer));
    }

    /// The first desync the session saw.
    pub fn desync(&self) -> Option<Desync> {
        self.session.desync()
    }

    /// The hashes this peer observed, by tick.
    pub fn hashes(&self) -> &BTreeMap<u64, u64> {
        &self.hashes
    }

    /// The session's state for the probe: its next tick, whether every stream passed it, and
    /// whether it may run it (the window's peer bound too).
    pub fn state(&self) -> String {
        let next = self.session.next_tick();
        format!(
            "next {next} complete {} can_run {} outbox {}",
            self.session.complete(next),
            self.session.can_run(next),
            self.outbox.len()
        )
    }

    /// The ticks the session held back so far.
    pub fn waited(&self) -> u64 {
        self.waited
    }

    /// The session's datagram counters `(sent, received, refused)`.
    pub fn stats(&self) -> (u64, u64, u64) {
        let (sent, received, refused, _) = self.session.stats();
        (sent, received, refused)
    }
}

/// The digest of the state beside the world (the computer seats' own tables, MP-01-04), the
/// same fields the P1 harness and `mp.udp` compare as subsystem `ai`.
pub fn beside(computer: Option<&sf_ai::Skirmish>) -> u64 {
    let mut h = SyncHasher::new();
    for seat in computer.map(|c| c.seats.as_slice()).unwrap_or_default() {
        h.debug(&(
            &seat.setup,
            &seat.brain,
            &seat.memory,
            &seat.sight,
            &seat.stats,
        ));
    }
    h.finish()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    fn link() -> UdpLink {
        UdpLink::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).expect("bind")
    }

    /// The session that committed must not clear its own targets before it is replaced: it heard
    /// them in the old epoch, which says nothing about the new one (the first build of the rejoin
    /// lost the host's go to exactly this: the new session started with nobody to tell).
    #[test]
    fn a_committed_session_hands_its_targets_to_the_next_one() {
        let (mut a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let mut host = MpPlay::new(a, 1, &[1, 2], 0);
        let mut other = MpPlay::new(b, 2, &[1, 2], 0);
        // Both speak in epoch 0, so each heard the other.
        let began = std::time::Instant::now();
        let (mut t1, mut t2) = (1u64, 1u64);
        while (t1 <= 8 || t2 <= 8) && began.elapsed() < std::time::Duration::from_secs(10) {
            if t1 <= 8 && host.begin_tick(t1).is_some() {
                t1 += 1;
            }
            if t2 <= 8 && other.begin_tick(t2).is_some() {
                t2 += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            host.session.heard_in_epoch(PeerId(2)),
            "the host heard peer 2"
        );
        // The commit: the target is pending and the session is frozen, waiting to be replaced.
        host.go_pending = BTreeSet::from([2]);
        host.frozen = true;
        for _ in 0..5 {
            host.pump();
        }
        let parts = host.into_parts();
        assert_eq!(parts.go_pending, BTreeSet::from([2]));
    }

    /// After a resume the host keeps telling the target to go until it speaks in the new epoch:
    /// the go reaches a peer that missed the first ones (MP-01-21).
    #[test]
    fn the_host_tells_a_target_to_go_until_it_speaks_in_the_new_epoch() {
        use sf_net::proto::{decode, encode_message, Message};
        let (a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        let mut a = a;
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let parts = MpParts {
            link: a,
            me: 1,
            players: vec![1, 2],
            names: BTreeMap::new(),
            alliances: BTreeMap::new(),
            cards: BTreeMap::new(),
            host: None,
            guard: None,
            child: None,
            child_exit: None,
            go_pending: BTreeSet::from([2]),
            rejoins: 1,
            leaving: BTreeSet::new(),
        };
        let mut host = MpPlay::from_parts(parts, 1, 164);
        let mut goes = 0;
        for _ in 0..50 {
            host.pump();
            while let Some((_, bytes)) = Link::recv(&mut b) {
                if let Ok(Message::Resume { epoch: 1, go: true }) = decode(&bytes) {
                    goes += 1;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(goes >= 10, "the go reached the target {goes} times");
        // The target speaks in the new epoch (an ack): the host stops telling it.
        let ack = encode_message(&Message::Ack {
            epoch: 1,
            player: 1,
            seq: 1,
            applied: 164,
        })
        .expect("encodes");
        Link::send(&mut b, PeerId(1), &ack);
        for _ in 0..20 {
            host.pump();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        while Link::recv(&mut b).is_some() {}
        for _ in 0..20 {
            host.pump();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let mut after = 0;
        while let Some((_, bytes)) = Link::recv(&mut b) {
            if matches!(decode(&bytes), Ok(Message::Resume { .. })) {
                after += 1;
            }
        }
        assert_eq!(after, 0, "the host kept telling a peer that had spoken");
    }

    /// After a goodbye the players that stay run on, and each learns of the departure at the same
    /// tick; the leaver is out of the roster and out of the cards a save or a checkpoint carries
    /// (MP-01-34).
    #[test]
    // Three peers, built here: the indices are 0..3.
    #[allow(clippy::indexing_slicing)]
    fn the_players_that_stay_play_on_after_a_goodbye() {
        let (mut a, mut b, mut c) = (link(), link(), link());
        let (addr_a, addr_b, addr_c) = (a.local_addr(), b.local_addr(), c.local_addr());
        a.set_peer(PeerId(2), addr_b);
        a.set_peer(PeerId(3), addr_c);
        b.set_peer(PeerId(1), addr_a);
        c.set_peer(PeerId(1), addr_a);
        let mut peers: Vec<MpPlay> = [(a, 1u16), (b, 2), (c, 3)]
            .into_iter()
            .map(|(link, me)| MpPlay::new(link, me, &[1, 2, 3], 0))
            .collect();
        let mut ticks = [1u64; 3];
        let mut left_at = [0u64; 3];
        let mut run = |peers: &mut Vec<MpPlay>, goal: u64| {
            let began = std::time::Instant::now();
            while ticks.iter().take(peers.len()).any(|t| *t <= goal) {
                for (i, peer) in peers.iter_mut().enumerate() {
                    if ticks[i] <= goal && peer.begin_tick(ticks[i]).is_some() {
                        if peer.take_departures() == [3] {
                            left_at[i] = ticks[i];
                        }
                        ticks[i] += 1;
                    } else {
                        peer.pump();
                    }
                }
                assert!(
                    began.elapsed() < std::time::Duration::from_secs(20),
                    "the game stands still at {ticks:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            left_at
        };
        assert_eq!(run(&mut peers, 20), [0; 3], "nobody has left yet");
        peers[2].leave();
        peers.truncate(2);
        let at = run(&mut peers, 80);
        assert!(at[0] > 20 && at[0] == at[1], "{at:?}");
        for peer in &peers {
            assert_eq!(peer.players(), [1, 2]);
        }
    }

    /// NET-02: a chat line said on one session reaches the other (and is kept on both), and the
    /// roster names both players with the local row marked.
    #[test]
    fn a_chat_line_from_one_peer_reaches_the_other() {
        let (mut a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let mut names = BTreeMap::new();
        names.insert(1u16, "host".to_string());
        names.insert(2u16, "joiner".to_string());
        let mut host = MpPlay::new(a, 1, &[1, 2], 0);
        host.set_roster(names.clone(), BTreeMap::new(), None);
        let mut joiner = MpPlay::new(b, 2, &[1, 2], 0);
        joiner.set_roster(names, BTreeMap::new(), None);
        host.say("hello from the host", ChatChannel::All);
        for _ in 0..50 {
            host.pump();
            joiner.pump();
            if !joiner.chat().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            joiner.chat(),
            [(1, "hello from the host".to_string())],
            "the joiner read the host's line"
        );
        // The other way: the joiner's line reaches the host.
        joiner.say("hello back", ChatChannel::All);
        for _ in 0..50 {
            host.pump();
            joiner.pump();
            if host.chat().len() > 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            host.chat().last().map(|(o, t)| (*o, t.as_str())),
            Some((2, "hello back"))
        );
        // The roster: both players, the local one's row first through `me`.
        let rows = host.roster();
        let names: Vec<(&str, bool)> = rows.iter().map(|(o, n, _)| (n.as_str(), *o == 1)).collect();
        assert_eq!(names, [("host", true), ("joiner", false)]);
    }

    /// A deliberate leave is heard at once (orders26): `MpPlay::leave` sends one `Leave` per
    /// peer and the receiver posts the engine's `0x1B90` (its `take_parted`) without waiting out
    /// the ten-second silence watch (MP-01-22).
    #[test]
    fn a_deliberate_leave_is_heard_at_once() {
        let (mut a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let mut host = MpPlay::new(a, 1, &[1, 2], 0);
        let mut joiner = MpPlay::new(b, 2, &[1, 2], 0);
        joiner.leave();
        let mut parted = Vec::new();
        for _ in 0..50 {
            host.pump();
            joiner.pump();
            parted.extend(host.take_parted());
            if !parted.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(parted, [2], "the host heard the joiner's leave at once");
    }

    /// Three sessions over loopback UDP, set up as the lobby leaves them (a joiner knows only the
    /// host's address): a joiner's goodbye reaches the host **and** the other joiner, once each
    /// though three copies go out, and nobody hears that it is back while its last datagrams are
    /// still fresh. The host's own goodbye reaches the rest and says what it means for them.
    #[test]
    // Three peers, built here: the indices are 0..3.
    #[allow(clippy::indexing_slicing)]
    fn a_joiners_goodbye_reaches_every_player_once() {
        let (mut a, mut b, mut c) = (link(), link(), link());
        let (addr_a, addr_b, addr_c) = (a.local_addr(), b.local_addr(), c.local_addr());
        a.set_peer(PeerId(2), addr_b);
        a.set_peer(PeerId(3), addr_c);
        b.set_peer(PeerId(1), addr_a);
        c.set_peer(PeerId(1), addr_a);
        let mut peers: Vec<MpPlay> = [(a, 1u16), (b, 2), (c, 3)]
            .into_iter()
            .map(|(link, me)| MpPlay::new(link, me, &[1, 2, 3], 0))
            .collect();
        // Longer than the watch's half second, shorter than its first notice.
        let settle = |peers: &mut Vec<MpPlay>| {
            for _ in 0..60 {
                peers.iter_mut().for_each(MpPlay::pump);
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        };
        settle(&mut peers);
        // Player 3 closes its window: the goodbye, and then nothing more of it.
        peers[2].leave();
        peers.truncate(2);
        settle(&mut peers);
        for peer in &mut peers {
            assert_eq!(peer.take_parted(), [3], "peer {}", peer.me());
            let lines = peer.take_notices();
            assert_eq!(lines.len(), 1, "peer {}: {lines:?}", peer.me());
            assert!(lines[0].ends_with("has left the game."), "{lines:?}");
        }
        // The host goes too.
        peers[0].leave();
        let mut last = peers.pop().expect("player 2");
        drop(peers);
        let mut rest = vec![last];
        settle(&mut rest);
        last = rest.pop().expect("player 2");
        assert_eq!(last.take_parted(), [1]);
        let lines = last.take_notices();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("The host ("), "{lines:?}");
    }

    /// Three sessions over loopback UDP, set up as the lobby leaves them (a joiner knows only the
    /// host's address): a team line reaches the sender's alliance and nobody else, whether the
    /// host or a joiner says it; a line for all reaches each player once, under the sender's name
    /// (MP-01-30).
    #[test]
    // Three peers, built here: the indices are 0..3.
    #[allow(clippy::indexing_slicing)]
    fn a_team_line_reaches_the_senders_alliance_only() {
        let (mut a, mut b, mut c) = (link(), link(), link());
        let (addr_a, addr_b, addr_c) = (a.local_addr(), b.local_addr(), c.local_addr());
        a.set_peer(PeerId(2), addr_b);
        a.set_peer(PeerId(3), addr_c);
        b.set_peer(PeerId(1), addr_a);
        c.set_peer(PeerId(1), addr_a);
        // The host and player 3 share alliance 0, player 2 is in alliance 1.
        let alliances = BTreeMap::from([(1u16, 0u8), (2, 1), (3, 0)]);
        let mut peers: Vec<MpPlay> = [(a, 1u16), (b, 2), (c, 3)]
            .into_iter()
            .map(|(link, me)| {
                let mut peer = MpPlay::new(link, me, &[1, 2, 3], 0);
                peer.set_alliances(alliances.clone());
                peer
            })
            .collect();
        let settle = |peers: &mut Vec<MpPlay>| {
            for _ in 0..60 {
                peers.iter_mut().for_each(MpPlay::pump);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let lines = |peer: &MpPlay| -> Vec<(u16, String)> { peer.chat().to_vec() };
        let line = |owner: u16, text: &str| (owner, text.to_string());

        // Player 3 (a joiner) to its team: the host reads it, player 2 does not.
        peers[2].say("three to team", ChatChannel::Team);
        settle(&mut peers);
        assert_eq!(lines(&peers[0]), [line(3, "three to team")]);
        assert_eq!(lines(&peers[1]), []);
        assert_eq!(lines(&peers[2]), [line(3, "three to team")]);

        // The host to its team: player 3 reads it, player 2 does not.
        peers[0].say("host to team", ChatChannel::Team);
        settle(&mut peers);
        assert_eq!(lines(&peers[1]), []);
        assert_eq!(lines(&peers[2]).last(), Some(&line(1, "host to team")));

        // Player 2 is alone in its alliance: nobody else reads its team line.
        peers[1].say("two to team", ChatChannel::Team);
        settle(&mut peers);
        assert_eq!(lines(&peers[0]).len(), 2);
        assert_eq!(lines(&peers[2]).len(), 2);
        assert_eq!(lines(&peers[1]), [line(2, "two to team")]);

        // For all, from a joiner: everyone reads it once, under the joiner's number.
        peers[1].say("two to all", ChatChannel::All);
        settle(&mut peers);
        for peer in [&peers[0], &peers[2]] {
            let got: Vec<_> = peer
                .chat()
                .iter()
                .filter(|(_, t)| t == "two to all")
                .collect();
            assert_eq!(got, [&line(2, "two to all")]);
        }
    }

    /// A player without a team says a team line to everyone: its alliance byte is 0xFF, the
    /// byte that addresses all (MP-01-30).
    #[test]
    fn a_team_line_without_a_team_goes_to_everyone() {
        let (mut a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let mut host = MpPlay::new(a, 1, &[1, 2], 0);
        let mut joiner = MpPlay::new(b, 2, &[1, 2], 0);
        joiner.set_alliances(BTreeMap::from([(1u16, 0u8)]));
        host.set_alliances(BTreeMap::from([(1u16, 0u8)]));
        joiner.say("anyone", ChatChannel::Team);
        for _ in 0..100 {
            host.pump();
            joiner.pump();
            if !host.chat().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(host.chat(), [(2, "anyone".to_string())]);
    }

    /// Two sessions over loopback UDP: a command pushed on one side arrives on both at the
    /// same tick, and neither runs a tick before the other's stream has passed it.
    #[test]
    fn two_peers_run_the_same_commands_at_the_same_tick() {
        let (mut a, mut b) = (link(), link());
        let (addr_a, addr_b) = (a.local_addr(), b.local_addr());
        a.set_peer(PeerId(2), addr_b);
        b.set_peer(PeerId(1), addr_a);
        let mut pa = MpPlay::new(a, 1, &[1, 2], 0);
        let mut pb = MpPlay::new(b, 2, &[1, 2], 0);
        let order = Command::Teleport {
            player: 2,
            to: sf_game::Cell::new(5, 6),
        };
        pb.push(order.clone());
        let mut got_a = BTreeMap::new();
        let mut got_b = BTreeMap::new();
        let (mut ta, mut tb) = (1u64, 1u64);
        let began = std::time::Instant::now();
        while (ta <= 12 || tb <= 12) && began.elapsed() < std::time::Duration::from_secs(10) {
            if ta <= 12 {
                if let Some(c) = pa.begin_tick(ta) {
                    got_a.insert(ta, c);
                    ta += 1;
                }
            }
            if tb <= 12 {
                if let Some(c) = pb.begin_tick(tb) {
                    got_b.insert(tb, c);
                    tb += 1;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(got_a, got_b);
        let at: Vec<u64> = got_a
            .iter()
            .filter(|(_, c)| c.contains(&order))
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(at, [1 + sf_net::INPUT_DELAY]);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The lobby's state machine (assessment C.3, brief phases P2 and P6, MP-01-15 / MP-01-19):
//! the host's seat table and player list, the clients' join/ready/started progression, over
//! the protocol's `Hello`/`Welcome`/`Refused`/`Lobby`/`Chat`/`Ready`/`Team`/`Hero`/`Start`
//! messages. The seat -> owner rule is the lobby's (brief section 4): owners 1..n to the open
//! seats in seat order, the computer seats after them, identical on every peer. The transport
//! is the caller's: a host and its clients pump their own datagrams through one link, and
//! this module only decides what to answer with.
//!
//! What the host decides (MP-01-19): who sits where (the seat order), each seat's team (a
//! player picks its own, the host the computer seats'; at most the team limit), whether a
//! joiner may enter (version, rules hash, map hash, password, a free seat - each refusal with
//! a readable reason), when the game starts (every seat filled, every player ready with its
//! hero, the team limit valid), and the `waiting for <name>` line until then.
//!
//! sf-net carries its own seat types (sf-ui is a higher layer, `xtask/src/layers.rs`); the
//! app converts between [`Setup`] and the screen's `FreeGameSetup`.

use std::collections::BTreeMap;

use crate::hero::Assembly;
use crate::link::PeerId;
use crate::proto::{DecodeError, Message, Refusal, SeatByte, MAX_SEATS, MAX_TEXT};
use crate::proto::{CHAT_ALL, PROTOCOL_VERSION};

/// The most bytes of the map stem, the hero template's name or a player's name.
pub const MAX_NAME: usize = 64;

/// The most teams a lobby may have: the host start (0x00994C60) refuses a team limit byte of
/// 6 or more and reports it as `limit - 2` against `maxTeams` 4 - four teams at most.
pub const MAX_TEAMS: u8 = 4;

/// A joined player as every peer sees it (the `Lobby` setup carries the list).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LobbyPlayer {
    /// The owner number the lobby assigned.
    pub player: u8,
    pub name: String,
    pub ready: bool,
    /// The hero blob's CRC-32 and length once it arrived at the host (0, 0 before).
    pub hero_crc: u32,
    pub hero_len: u32,
}

/// The lobby's setup: what a game needs before the first tick, from the host's screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    /// The map's file stem (`Coop_17_light`, `lan/The_Pit` for a versus map).
    pub map_stem: String,
    /// The seat table in seat order: kind (0 human/remote, 1 computer, 2 closed), the owner
    /// the lobby assigned (0 for a closed seat), the race, and the seat's team (0 = no team,
    /// the seat is its own clan; `1..=team_limit` otherwise).
    pub slots: Vec<SeatByte>,
    /// Each seat's computer difficulty, in seat order (0 Easy ..= 3 Extreme): what a computer
    /// seat plays at. Version 11 of the protocol.
    pub levels: Vec<u8>,
    /// The host's difficulty index (0 less, 1 normal, 2 more, 3 extreme - the screen's).
    pub difficulty: u8,
    /// The host's team limit (the engine's `cbTeamLimit_LANHost`, at most [`MAX_TEAMS`]).
    pub team_limit: u8,
    /// The host's predefined hero stem (`pdm_01`), empty when the players bring their own.
    pub template: String,
    /// The joined players, in owner order.
    pub players: Vec<LobbyPlayer>,
    /// Whether the lobby wants a password.
    pub password: bool,
    /// Whether the host plays with group orders spread over ticks (`Game.OrderStagger`, ours,
    /// PERF-01-STAGGER-18; owner 11-24): every peer builds its world with the host's value, so a
    /// joiner's own row never desyncs a session. Version 5 of the protocol.
    pub order_stagger: bool,
}

impl Setup {
    /// Encode the setup into a `Lobby` payload (bounded: a stem or name over [`MAX_NAME`]
    /// is an error, a seat table or player list over [`MAX_SEATS`] too).
    pub fn encode(&self) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::new();
        put_name(&mut out, &self.map_stem)?;
        let count = u8::try_from(self.slots.len())
            .ok()
            .filter(|_| self.slots.len() <= MAX_SEATS);
        out.push(count.ok_or(bad("seat count"))?);
        for (i, seat) in self.slots.iter().enumerate() {
            if seat.kind > 2 {
                return Err(bad("seat kind"));
            }
            out.push(seat.kind);
            out.push(seat.owner);
            out.push(seat.race);
            out.push(seat.team);
            let level = self
                .levels
                .get(i)
                .copied()
                .unwrap_or(self.difficulty.min(3));
            if level > 3 {
                return Err(bad("seat difficulty"));
            }
            out.push(level);
        }
        out.push(self.difficulty);
        out.push(self.team_limit);
        put_name(&mut out, &self.template)?;
        let count = u8::try_from(self.players.len())
            .ok()
            .filter(|_| self.players.len() <= MAX_SEATS);
        out.push(count.ok_or(bad("player count"))?);
        for p in &self.players {
            out.push(p.player);
            put_name(&mut out, &p.name)?;
            out.push(u8::from(p.ready));
            out.extend_from_slice(&p.hero_crc.to_le_bytes());
            out.extend_from_slice(&p.hero_len.to_le_bytes());
        }
        out.push(u8::from(self.password));
        // The host's order-stagger switch (version 5, PERF-01-STAGGER-18): every peer builds its
        // world with this value.
        out.push(u8::from(self.order_stagger));
        Ok(out)
    }

    /// Decode a `Lobby` payload. Everything unknown or over-bound is refused with a reason.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut cur = Cursor { bytes, pos: 0 };
        let map_stem = cur.name()?;
        let count = cur.u8()? as usize;
        if count > MAX_SEATS {
            return Err(bad("seat count"));
        }
        let mut slots = Vec::with_capacity(count.min(MAX_SEATS));
        let mut levels = Vec::with_capacity(count.min(MAX_SEATS));
        for _ in 0..count {
            let kind = cur.u8()?;
            if kind > 2 {
                return Err(bad("seat kind"));
            }
            slots.push(SeatByte {
                kind,
                owner: cur.u8()?,
                race: cur.u8()?,
                team: cur.u8()?,
            });
            let level = cur.u8()?;
            if level > 3 {
                return Err(bad("seat difficulty"));
            }
            levels.push(level);
        }
        let difficulty = cur.u8()?;
        let team_limit = cur.u8()?;
        let template = cur.name()?;
        let count = cur.u8()? as usize;
        if count > MAX_SEATS {
            return Err(bad("player count"));
        }
        let mut players = Vec::with_capacity(count.min(MAX_SEATS));
        for _ in 0..count {
            let player = cur.u8()?;
            let name = cur.name()?;
            let ready = cur.flag()?;
            let hero_crc = cur.u32()?;
            let hero_len = cur.u32()?;
            players.push(LobbyPlayer {
                player,
                name,
                ready,
                hero_crc,
                hero_len,
            });
        }
        let password = cur.flag()?;
        // The host's order-stagger switch (version 5, PERF-01-STAGGER-18).
        let order_stagger = cur.flag()?;
        if cur.pos != bytes.len() {
            return Err(bad("trailing bytes"));
        }
        Ok(Setup {
            map_stem,
            slots,
            levels,
            difficulty,
            team_limit,
            template,
            players,
            password,
            order_stagger,
        })
    }
}

fn bad(what: &'static str) -> DecodeError {
    DecodeError::BadField {
        kind: crate::proto::KIND_LOBBY,
        what,
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn u8(&mut self) -> Result<u8, DecodeError> {
        let b = self
            .bytes
            .get(self.pos)
            .copied()
            .ok_or(DecodeError::TooShort)?;
        self.pos += 1;
        Ok(b)
    }

    fn flag(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(bad("flag")),
        }
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let raw = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or(DecodeError::TooShort)?;
        self.pos += 4;
        Ok(u32::from_le_bytes(
            raw.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    fn name(&mut self) -> Result<String, DecodeError> {
        let len = self.u8()? as usize;
        if len > MAX_NAME {
            return Err(bad("name length"));
        }
        let raw = self
            .bytes
            .get(self.pos..self.pos + len)
            .ok_or(DecodeError::TooShort)?;
        self.pos += len;
        String::from_utf8(raw.to_vec()).map_err(|_| DecodeError::Text {
            kind: crate::proto::KIND_LOBBY,
        })
    }
}

fn put_name(out: &mut Vec<u8>, name: &str) -> Result<(), DecodeError> {
    let len = u8::try_from(name.len())
        .ok()
        .filter(|_| name.len() <= MAX_NAME);
    out.push(len.ok_or(bad("name length"))?);
    out.extend_from_slice(name.as_bytes());
    Ok(())
}

/// A name cut to [`MAX_NAME`] bytes on a character boundary.
fn clip_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if out.len() + c.len_utf8() > MAX_NAME {
            break;
        }
        out.push(c);
    }
    out
}

/// What a joined player is, on the host's list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerEntry {
    pub name: String,
    /// The player number the lobby assigned (the owner in the game).
    pub player: u8,
    pub ready: bool,
    /// The join request's nonce: a repeated `Hello` (the answer was lost) is the same player.
    pub nonce: u64,
    /// The hero blob, once whole.
    pub hero: Option<Vec<u8>>,
    assembly: Assembly,
}

/// What a peer is: the handshake's identity hashes, computed from the peer's own copy of the
/// game - the rules (ours), the map file and, since NET-01-01, the running executable and the
/// install's `data/gamedata.cff` and `data/jobdata.des` (the engine's three file CRCs beside the
/// map's: `0x005F89E0`/`0x005F8BF0`/`0x005F9720`, compared by `0x00612250`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub rules: u64,
    pub map: u64,
    /// The running executable's hash ([`crate::proto::file_hash`] of the module file).
    pub exe: u64,
    /// The install's `data/gamedata.cff`, hashed whole.
    pub gamedata: u64,
    /// The install's `data/jobdata.des`, hashed whole.
    pub jobdata: u64,
}

/// Which of the identity's files a refusal names, in the engine's check order (NET-01-14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileCheck {
    Exe,
    Gamedata,
    Jobdata,
}

impl FileCheck {
    /// The refusal and the line a mismatch posts: the file, and what the player can do.
    fn refusal(self) -> (Refusal, &'static str) {
        match self {
            FileCheck::Exe => (
                Refusal::Exe,
                "a different game executable: the same version of OpenForce must run on both sides",
            ),
            FileCheck::Gamedata => (
                Refusal::Gamedata,
                "a different data/gamedata.cff: another install or a modified data file (both players need the same one)",
            ),
            FileCheck::Jobdata => (
                Refusal::Jobdata,
                "a different data/jobdata.des: another install or a modified data file (both players need the same one)",
            ),
        }
    }

    fn value(self, id: &Identity) -> u64 {
        match self {
            FileCheck::Exe => id.exe,
            FileCheck::Gamedata => id.gamedata,
            FileCheck::Jobdata => id.jobdata,
        }
    }

    /// The name the log and the notice use.
    fn name(self) -> &'static str {
        match self {
            FileCheck::Exe => "the executable",
            FileCheck::Gamedata => "gamedata.cff",
            FileCheck::Jobdata => "jobdata.des",
        }
    }
}

/// The host's lobby: the setup, the joined players, the chat. `handle` answers one message
/// and returns the datagrams to send (all already framed), including the `Lobby` broadcast
/// after a change.
pub struct Host {
    pub setup: Setup,
    pub name: String,
    pub players: Vec<PlayerEntry>,
    /// The host's own player number (1: the host takes the first open seat).
    pub me: u8,
    /// The identity hashes the handshake checks (MP-01-13, NET-01-01).
    pub identity: Identity,
    /// The map hash alone, kept for the callers that read it (`HostInfo::expect`).
    pub map_hash: u64,
    /// The rules hash alone (the same, MP-01-13's older name).
    pub rules_hash: u64,
    /// The password's hash ([`crate::proto::password_hash`]), `None` for an open lobby.
    pub password: Option<u64>,
    pub seed: u64,
    version: u32,
    pub chat: Vec<(u8, String)>,
    pub started: bool,
    /// Start as soon as every seat's player is ready (the P2 behaviour); the app's lobby
    /// turns it off and starts with [`Host::start`] when the host presses Start.
    pub auto_start: bool,
    /// The player the last `Hello` admitted (the app maps the sender's address to it).
    pub admitted: Option<u8>,
}

impl Host {
    /// A host for `setup`. The host takes the first open seat; owners 1..n go to the open
    /// seats in seat order (the assignment below, applied once, is what every peer shows).
    pub fn new(setup: Setup, name: String, identity: Identity, seed: u64) -> Self {
        let mut slots = setup.slots.clone();
        assign_owners(&mut slots);
        let team_limit = setup.team_limit.min(MAX_TEAMS);
        for slot in slots.iter_mut() {
            if slot.team > team_limit {
                slot.team = 0;
            }
        }
        let mut levels = setup.levels.clone();
        levels.resize(slots.len(), setup.difficulty.min(3));
        let setup = Setup {
            slots,
            levels,
            ..setup
        };
        let mut host = Host {
            players: vec![PlayerEntry {
                name: clip_name(&name),
                player: 1,
                ready: true,
                ..PlayerEntry::default()
            }],
            setup,
            name,
            me: 1,
            identity,
            map_hash: identity.map,
            rules_hash: identity.rules,
            password: None,
            seed,
            version: 1,
            chat: Vec::new(),
            started: false,
            auto_start: true,
            admitted: None,
        };
        host.publish();
        host
    }

    /// Ask joiners for a password (an empty one opens the lobby again).
    pub fn set_password(&mut self, password: &str) {
        let hash = crate::proto::password_hash(password);
        self.password = (hash != 0).then_some(hash);
        self.publish();
    }

    /// The seat table with the owners assigned (the lobby's rule: the open seats in seat
    /// order take owners 1..n, the computer and closed seats keep 0 on the wire - the game's
    /// owners for them are assigned at the load, after the humans).
    pub fn seat_table(&self) -> Vec<SeatByte> {
        self.setup.slots.clone()
    }

    /// Mirror the player list into the setup (what the `Lobby` broadcast carries).
    fn publish(&mut self) {
        self.setup.players = self
            .players
            .iter()
            .map(|p| LobbyPlayer {
                player: p.player,
                name: clip_name(&p.name),
                ready: p.ready,
                hero_crc: p.hero.as_deref().map_or(0, crate::hero::crc32),
                hero_len: p
                    .hero
                    .as_ref()
                    .map_or(0, |h| u32::try_from(h.len()).unwrap_or(u32::MAX)),
            })
            .collect();
        self.setup.password = self.password.is_some();
    }

    /// The lobby's setup with its version: what a `Lobby` datagram carries.
    pub fn lobby_frame(&self) -> Option<Vec<u8>> {
        let setup = self.setup.encode().ok()?;
        let message = Message::Lobby {
            version: self.version,
            setup,
        };
        crate::proto::encode_message(&message).ok()
    }

    /// Whether every joined human seat's player is ready.
    pub fn all_ready(&self) -> bool {
        self.players.iter().all(|p| p.ready)
    }

    /// The `waiting for <name>` line (MP-01-19): an empty human seat first, then the first
    /// player (in owner order) who is not ready or whose hero has not arrived; `None` when the
    /// game can start.
    pub fn waiting(&self) -> Option<String> {
        let open = self.setup.slots.iter().filter(|s| s.kind == 0).count();
        if self.players.len() < open {
            return Some("waiting for a player to take the open seat".to_string());
        }
        self.players
            .iter()
            .find(|p| !p.ready || p.hero.is_none())
            .map(|p| format!("waiting for {}", p.name))
    }

    /// Why the host's Start is refused, if it is (MP-01-19): the team limit over the engine's
    /// four (0x00994C60's assert), a team over the limit, an empty seat, a player not ready.
    pub fn start_refusal(&self) -> Option<String> {
        if self.setup.team_limit > MAX_TEAMS {
            return Some(format!(
                "Teamlimit ({}) exceeds maxTeams ({MAX_TEAMS})",
                self.setup.team_limit
            ));
        }
        if let Some(seat) = self
            .setup
            .slots
            .iter()
            .find(|s| s.team > self.setup.team_limit)
        {
            return Some(format!(
                "seat {} is in team {} over the team limit {}",
                seat.owner, seat.team, self.setup.team_limit
            ));
        }
        self.waiting()
    }

    /// The host presses Start: the `Start` to every peer, or the readable reason it cannot.
    pub fn start(&mut self) -> Result<Vec<(PeerId, Vec<u8>)>, String> {
        if let Some(reason) = self.start_refusal() {
            return Err(reason);
        }
        let mut out = Vec::new();
        self.started = true;
        let start = Message::Start {
            seed: self.seed,
            start_tick: 0,
        };
        if let Ok(frame) = crate::proto::encode_message(&start) {
            for player in self.players.iter().skip(1) {
                out.push((PeerId(u16::from(player.player)), frame.clone()));
            }
        }
        Ok(out)
    }

    /// Set a seat's team (the host's own seat, or a computer seat; `seat` is the seat index).
    /// A team over the limit is refused.
    pub fn set_team(&mut self, seat: usize, team: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        if team > self.setup.team_limit {
            return out;
        }
        if let Some(slot) = self.setup.slots.get_mut(seat) {
            slot.team = team;
            self.version += 1;
            self.publish();
            self.broadcast(&mut out);
        }
        out
    }

    /// The host sets a seat's computer difficulty (0 ..= 3).
    pub fn set_seat_level(&mut self, seat: usize, level: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        if level > 3 {
            return out;
        }
        let fill = self.setup.difficulty.min(3);
        self.setup.levels.resize(self.setup.slots.len(), fill);
        if let Some(slot) = self.setup.levels.get_mut(seat) {
            *slot = level;
            self.version += 1;
            self.publish();
            self.broadcast(&mut out);
        }
        out
    }

    /// The host changes a seat's kind on its screen (0 open for a player, 1 computer, 2
    /// closed; MP-01-19). Allowed only while the host is alone: the owners are the open
    /// seats' order (brief section 4), so a change after a join would move a joined player's
    /// number. The host's own seat stays the first open one.
    pub fn set_seat_kind(
        &mut self,
        seat: usize,
        kind: u8,
    ) -> Result<Vec<(PeerId, Vec<u8>)>, String> {
        if kind > 2 {
            return Err(format!("no seat kind {kind}"));
        }
        if self.players.len() > 1 {
            return Err("the seats are fixed once a player has joined".to_string());
        }
        let own = self
            .setup
            .slots
            .iter()
            .position(|s| s.kind == 0 && s.owner == self.me)
            .unwrap_or(0);
        if seat == own {
            return Err("the host's own seat stays the host's".to_string());
        }
        if seat < own && kind == 0 {
            return Err("a player seat goes after the host's own seat".to_string());
        }
        let Some(slot) = self.setup.slots.get_mut(seat) else {
            return Err(format!("no seat {seat}"));
        };
        slot.kind = kind;
        assign_owners(&mut self.setup.slots);
        self.version += 1;
        self.publish();
        let mut out = Vec::new();
        self.broadcast(&mut out);
        Ok(out)
    }

    /// Change the team limit (`2..=MAX_TEAMS`; teams over a lowered limit fall back to none).
    pub fn set_team_limit(&mut self, limit: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        self.setup.team_limit = limit.min(MAX_TEAMS);
        for slot in self.setup.slots.iter_mut() {
            if slot.team > self.setup.team_limit {
                slot.team = 0;
            }
        }
        self.version += 1;
        self.publish();
        self.broadcast(&mut out);
        out
    }

    /// The host's own hero blob: kept and relayed to every joined peer (and to later joiners
    /// on their arrival).
    pub fn set_own_hero(&mut self, blob: Vec<u8>) -> Vec<(PeerId, Vec<u8>)> {
        let me = self.me;
        let mut out = Vec::new();
        if let Some(entry) = self.players.iter_mut().find(|p| p.player == me) {
            entry.hero = Some(blob.clone());
        }
        let peers: Vec<PeerId> = self
            .players
            .iter()
            .filter(|p| p.player != me)
            .map(|p| PeerId(u16::from(p.player)))
            .collect();
        for peer in peers {
            hero_frames(me, &blob, peer, &mut out);
        }
        self.version += 1;
        self.publish();
        self.broadcast(&mut out);
        out
    }

    /// A joined player left: the host's lobby drops it (NET-01-10, `0x0060B800`: the host's
    /// client vector drops the id by value, the tail shifts down and the count falls). Its seat
    /// is open again, so a later joiner can take it and the `waiting for <name>` line stops
    /// naming a player who will never answer. The host's own entry is never removed.
    pub fn leave(&mut self, player: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        if player == self.me || !self.players.iter().any(|p| p.player == player) {
            return out;
        }
        self.players.retain(|p| p.player != player);
        self.version += 1;
        self.publish();
        self.broadcast(&mut out);
        out
    }

    /// The host's own chat line: kept and sent to every joined player.
    pub fn say(&mut self, text: &str) -> Vec<(PeerId, Vec<u8>)> {
        let text: String = text.chars().take(MAX_TEXT).collect();
        self.chat.push((self.me, text.clone()));
        let mut out = Vec::new();
        let line = Message::Chat {
            player: self.me,
            to: CHAT_ALL,
            text,
        };
        if let Ok(frame) = crate::proto::encode_message(&line) {
            for player in self.players.iter().skip(1) {
                out.push((PeerId(u16::from(player.player)), frame.clone()));
            }
        }
        out
    }

    /// Handle one message from `from` (for a `Hello`, the sender's temporary id; afterwards
    /// the player's own number); the return is what to send (framed datagrams, each with its
    /// destination), and the lobby's own state may have moved.
    pub fn handle(&mut self, from: PeerId, message: &Message) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        self.admitted = None;
        match message {
            Message::Hello {
                version,
                rules_hash,
                map_hash,
                seat_count,
                name,
                nonce,
                password,
                exe_hash,
                gamedata_hash,
                jobdata_hash,
            } => {
                // A repeated Hello (the Welcome was lost): the same player, answered again.
                if *nonce != 0 {
                    if let Some(player) = self
                        .players
                        .iter()
                        .skip(1)
                        .find(|p| p.nonce == *nonce)
                        .map(|p| p.player)
                    {
                        self.welcome(from, player, &mut out);
                        self.admitted = Some(player);
                        return out;
                    }
                }
                let mut refused = None;
                if *version != PROTOCOL_VERSION {
                    refused = Some((
                        Refusal::Version,
                        format!(
                            "a different game version (protocol {version}, the host speaks {PROTOCOL_VERSION})"
                        ),
                    ));
                } else if *rules_hash != self.rules_hash {
                    refused = Some((
                        Refusal::Rules,
                        "different game rules (another build or tuning file than the host's)"
                            .to_string(),
                    ));
                } else if *map_hash != self.map_hash {
                    // The joiner hashes its own file of the map the host's `Announce` named
                    // (MP-01-19); zero means it has no such file, anything else that differs
                    // is another copy (a mod's, an older install's).
                    refused = Some((
                        Refusal::Map,
                        if *map_hash == 0 {
                            format!(
                                "you do not have the map {} (install it or ask the host for another)",
                                self.setup.map_stem
                            )
                        } else {
                            format!(
                                "your copy of the map {} differs from the host's",
                                self.setup.map_stem
                            )
                        },
                    ));
                } else {
                    // The engine's three file checks beside the map's, in its order
                    // (0x00612250): the executable, `gamedata.cff`, `jobdata.des`. A value of 0
                    // on either side is a file neither peer could read, and the engine refuses
                    // a 0 checksum row too (UI-01-218).
                    let theirs = Identity {
                        rules: *rules_hash,
                        map: *map_hash,
                        exe: *exe_hash,
                        gamedata: *gamedata_hash,
                        jobdata: *jobdata_hash,
                    };
                    for check in [FileCheck::Exe, FileCheck::Gamedata, FileCheck::Jobdata] {
                        let (mine, yours) = (check.value(&self.identity), check.value(&theirs));
                        if mine != yours || mine == 0 || yours == 0 {
                            let (reason, text) = check.refusal();
                            let text = if mine == 0 {
                                format!(
                                    "the host could not read its own {} ({})",
                                    check.name(),
                                    reason.reason()
                                )
                            } else if yours == 0 {
                                format!(
                                    "your {} could not be read, so the host cannot prove you run the same game",
                                    check.name()
                                )
                            } else {
                                text.to_string()
                            };
                            refused = Some((reason, text));
                            break;
                        }
                    }
                    if refused.is_none() && self.password.is_some_and(|p| p != *password) {
                        refused = Some((
                            Refusal::Password,
                            if *password == 0 {
                                "this lobby wants a password".to_string()
                            } else {
                                "wrong password".to_string()
                            },
                        ));
                    }
                }
                if refused.is_none() && usize::from(*seat_count) > self.setup.slots.len() {
                    refused = Some((
                        Refusal::Seats,
                        "the lobby does not have that many seats".to_string(),
                    ));
                }
                if refused.is_none() && self.started {
                    refused = Some((Refusal::Other, "the game has already started".to_string()));
                }
                // The lowest open seat's owner that no player holds yet.
                let free = self
                    .setup
                    .slots
                    .iter()
                    .filter(|s| s.kind == 0)
                    .map(|s| s.owner)
                    .find(|owner| !self.players.iter().any(|p| p.player == *owner));
                if refused.is_none() && free.is_none() {
                    refused = Some((
                        Refusal::Full,
                        "the lobby is full: all human seats are taken".to_string(),
                    ));
                }
                match (refused, free) {
                    (Some((reason, text)), _) => {
                        let message = Message::Refused { reason, text };
                        if let Ok(frame) = crate::proto::encode_message(&message) {
                            out.push((from, frame));
                        }
                    }
                    (None, Some(player)) => {
                        self.players.push(PlayerEntry {
                            name: clip_name(name),
                            player,
                            ready: false,
                            nonce: *nonce,
                            ..PlayerEntry::default()
                        });
                        self.players.sort_by_key(|p| p.player);
                        self.version += 1;
                        self.publish();
                        self.admitted = Some(player);
                        self.welcome(from, player, &mut out);
                        // The heroes already in the lobby reach the newcomer.
                        let known: Vec<(u8, Vec<u8>)> = self
                            .players
                            .iter()
                            .filter(|p| p.player != player)
                            .filter_map(|p| p.hero.clone().map(|h| (p.player, h)))
                            .collect();
                        for (owner, blob) in known {
                            hero_frames(owner, &blob, from, &mut out);
                        }
                        self.broadcast(&mut out);
                    }
                    (None, None) => {}
                }
            }
            Message::Chat { text, .. } => {
                // The host relays chat to everyone (the sender sees it again: the lobby's
                // log is the same on every peer); the sender is the link's, not the payload's.
                let sender = u8::try_from(from.0).unwrap_or(0);
                if !self.is_player(sender) {
                    return out;
                }
                let text: String = text.chars().take(MAX_TEXT).collect();
                self.chat.push((sender, text.clone()));
                // The lobby has no team channel: its lines are for everyone.
                let relay = Message::Chat {
                    player: sender,
                    to: CHAT_ALL,
                    text,
                };
                if let Ok(frame) = crate::proto::encode_message(&relay) {
                    for player in self.players.iter().skip(1) {
                        out.push((PeerId(u16::from(player.player)), frame.clone()));
                    }
                }
            }
            Message::Ready { ready, .. } => {
                let sender = u8::try_from(from.0).unwrap_or(0);
                if self.is_player(sender) && sender != self.me {
                    out.extend(self.ready(sender, *ready));
                }
            }
            Message::Team { team, .. } => {
                let sender = u8::try_from(from.0).unwrap_or(0);
                if !self.is_player(sender) || *team > self.setup.team_limit {
                    return out;
                }
                if let Some(seat) = self
                    .setup
                    .slots
                    .iter()
                    .position(|s| s.kind == 0 && s.owner == sender)
                {
                    out.extend(self.set_team(seat, *team));
                }
            }
            Message::Hero {
                index, total, data, ..
            } => {
                let sender = u8::try_from(from.0).unwrap_or(0);
                if !self.is_player(sender) || sender == self.me {
                    return out;
                }
                // Relay the chunk as the sender's to every other joined peer.
                if let Ok(frame) = crate::proto::encode_message(&Message::Hero {
                    player: sender,
                    index: *index,
                    total: *total,
                    data: data.clone(),
                }) {
                    for p in self.players.iter().skip(1) {
                        if p.player != sender {
                            out.push((PeerId(u16::from(p.player)), frame.clone()));
                        }
                    }
                }
                let whole = self
                    .players
                    .iter_mut()
                    .find(|p| p.player == sender)
                    .and_then(|p| {
                        let blob = p.assembly.offer(*index, *total, data)?;
                        p.hero = Some(blob);
                        Some(())
                    });
                if whole.is_some() {
                    self.version += 1;
                    self.publish();
                    self.broadcast(&mut out);
                }
            }
            _ => {}
        }
        out
    }

    fn is_player(&self, player: u8) -> bool {
        player != 0 && self.players.iter().any(|p| p.player == player)
    }

    fn welcome(&self, to: PeerId, player: u8, out: &mut Vec<(PeerId, Vec<u8>)>) {
        let message = Message::Welcome {
            player,
            seats: self.seat_table(),
            difficulty: self.setup.difficulty,
            seed: self.seed,
            start_tick: 0,
            session: u64::from(self.version),
        };
        if let Ok(frame) = crate::proto::encode_message(&message) {
            out.push((to, frame));
        }
        if let Some(frame) = self.lobby_frame() {
            out.push((to, frame));
        }
    }

    /// Mark a player ready (or not); with [`Host::auto_start`] the host sends `Start` once
    /// every human seat's player is ready.
    pub fn ready(&mut self, player: u8, ready: bool) -> Vec<(PeerId, Vec<u8>)> {
        if let Some(entry) = self.players.iter_mut().find(|p| p.player == player) {
            entry.ready = ready;
        }
        self.version += 1;
        self.publish();
        let mut out = Vec::new();
        self.broadcast(&mut out);
        let humans: Vec<u8> = self
            .setup
            .slots
            .iter()
            .filter(|s| s.kind == 0)
            .map(|s| s.owner)
            .collect();
        let all_ready = humans
            .iter()
            .all(|owner| self.players.iter().any(|p| p.player == *owner && p.ready));
        if self.auto_start && all_ready && !self.started {
            self.started = true;
            let start = Message::Start {
                seed: self.seed,
                start_tick: 0,
            };
            if let Ok(frame) = crate::proto::encode_message(&start) {
                for player in self.players.iter().skip(1) {
                    out.push((PeerId(u16::from(player.player)), frame.clone()));
                }
            }
        }
        out
    }

    /// The `Lobby` broadcast to every joined player (a change of the setup, a join).
    fn broadcast(&self, out: &mut Vec<(PeerId, Vec<u8>)>) {
        let Some(frame) = self.lobby_frame() else {
            return;
        };
        for player in self.players.iter().skip(1) {
            out.push((PeerId(u16::from(player.player)), frame.clone()));
        }
    }
}

/// A hero blob's `Hero` frames, addressed to `to`, as `owner`'s.
pub fn hero_frames(owner: u8, blob: &[u8], to: PeerId, out: &mut Vec<(PeerId, Vec<u8>)>) {
    let Some(parts) = crate::hero::chunks(blob) else {
        return;
    };
    for (index, total, data) in parts {
        if let Ok(frame) = crate::proto::encode_message(&Message::Hero {
            player: owner,
            index,
            total,
            data,
        }) {
            out.push((to, frame));
        }
    }
}

/// The client's lobby: the join progression and the newest setup it has seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientState {
    /// Not joining yet.
    Idle,
    /// A `Hello` is out; waiting for the answer.
    Joining,
    /// The `Welcome` arrived: the player number is ours.
    Joined { player: u8 },
    /// The player marked itself ready.
    Ready { player: u8 },
    /// The `Start` arrived: the game begins.
    Started {
        player: u8,
        seed: u64,
        start_tick: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub state: ClientState,
    /// The newest lobby setup, with its monotonic version.
    pub setup: Option<(u32, Setup)>,
    pub chat: Vec<(u8, String)>,
    /// The refusal, when the host sent one.
    pub refusal: Option<(Refusal, String)>,
    /// The other players' heroes, whole, by owner.
    pub heroes: BTreeMap<u8, Vec<u8>>,
    assemblies: BTreeMap<u8, Assembly>,
    /// The join request's nonce (a repeated Hello names the same request).
    pub nonce: u64,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        Client {
            state: ClientState::Idle,
            setup: None,
            chat: Vec::new(),
            refusal: None,
            heroes: BTreeMap::new(),
            assemblies: BTreeMap::new(),
            nonce: 0,
        }
    }

    /// The `Hello` a join sends (no password).
    pub fn hello(&mut self, identity: Identity, seat_count: u8, name: &str) -> Option<Vec<u8>> {
        self.hello_with(identity, seat_count, name, "")
    }

    /// The `Hello` with the lobby's password. The first call rolls the request's nonce from
    /// the name and the hashes (stable across resends, so a resend is the same join).
    pub fn hello_with(
        &mut self,
        identity: Identity,
        seat_count: u8,
        name: &str,
        password: &str,
    ) -> Option<Vec<u8>> {
        if !matches!(self.state, ClientState::Joining) {
            self.refusal = None;
        }
        self.state = ClientState::Joining;
        if self.nonce == 0 {
            self.nonce = fresh_nonce(name);
        }
        let message = Message::Hello {
            version: PROTOCOL_VERSION,
            rules_hash: identity.rules,
            map_hash: identity.map,
            seat_count,
            name: name.chars().take(crate::proto::MAX_TEXT).collect(),
            nonce: self.nonce,
            password: crate::proto::password_hash(password),
            exe_hash: identity.exe,
            gamedata_hash: identity.gamedata,
            jobdata_hash: identity.jobdata,
        };
        crate::proto::encode_message(&message).ok()
    }

    /// This player's number, once joined.
    pub fn player(&self) -> Option<u8> {
        match self.state {
            ClientState::Joined { player }
            | ClientState::Ready { player }
            | ClientState::Started { player, .. } => Some(player),
            ClientState::Idle | ClientState::Joining => None,
        }
    }

    /// Handle one message from the host.
    pub fn handle(&mut self, message: &Message) {
        match message {
            Message::Welcome { player, .. } => {
                if matches!(self.state, ClientState::Joining | ClientState::Idle) {
                    self.state = ClientState::Joined { player: *player };
                }
            }
            Message::Lobby { version, setup } => {
                let newer = self.setup.as_ref().is_none_or(|(v, _)| *version > *v);
                if newer {
                    if let Ok(decoded) = Setup::decode(setup) {
                        self.setup = Some((*version, decoded));
                    }
                }
            }
            Message::Chat { player, text, .. } => {
                self.chat.push((*player, text.clone()));
            }
            Message::Refused { reason, text } => {
                self.refusal = Some((*reason, text.clone()));
                self.state = ClientState::Idle;
            }
            Message::Hero {
                player,
                index,
                total,
                data,
            } => {
                let whole = self
                    .assemblies
                    .entry(*player)
                    .or_default()
                    .offer(*index, *total, data);
                if let Some(blob) = whole {
                    self.heroes.insert(*player, blob);
                }
            }
            Message::Start { seed, start_tick } => {
                if let Some(player) = self.player() {
                    self.state = ClientState::Started {
                        player,
                        seed: *seed,
                        start_tick: *start_tick,
                    };
                }
            }
            _ => {}
        }
    }

    /// Whether the client has the lobby's setup (the seat table to show).
    pub fn seat_table(&self) -> Option<&Vec<SeatByte>> {
        self.setup.as_ref().map(|(_, s)| &s.slots)
    }
}

/// The lobby's seat -> owner rule (brief section 4): owners `1..n` to the open seats in seat
/// order. The computer and closed seats keep owner 0 here; the game's owners for them are
/// assigned at the load, after the humans.
pub fn assign_owners(slots: &mut [SeatByte]) {
    let mut owner: u8 = 1;
    for slot in slots.iter_mut() {
        if slot.kind == 0 {
            slot.owner = owner;
            owner = owner.saturating_add(1);
        } else {
            slot.owner = 0;
        }
    }
}

/// The game's team byte per owner from a seat table (MP-02-01 / MP-02-07): a seat in team
/// `t >= 1` gets byte `t - 1` (team 1 is the engine's team 0, the one `Player` = 28 names);
/// a seat with no team (0) is left out (its own clan). A computer seat's owner is the one it
/// gets at the load: the humans' count plus its rank among the computer seats.
pub fn team_bytes(slots: &[SeatByte]) -> Vec<(u16, u8)> {
    let humans = slots.iter().filter(|s| s.kind == 0).count();
    let mut out = Vec::new();
    let mut computer = 0usize;
    for slot in slots {
        let owner = match slot.kind {
            0 => u16::from(slot.owner),
            1 => {
                computer += 1;
                u16::try_from(humans + computer).unwrap_or(u16::MAX)
            }
            _ => continue,
        };
        if slot.team >= 1 && owner != 0 {
            out.push((owner, slot.team - 1));
        }
    }
    out
}

/// A join request's nonce: distinct per client (the clock, a process-wide counter and the
/// name mixed), never 0. The lobby is outside the sim, so this needs no seeded stream.
fn fresh_nonce(name: &str) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mixed =
        (clock ^ count.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ crate::proto::password_hash(name))
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed.max(1)
}

/// The most text one chat line keeps (the protocol's own bound, [`MAX_TEXT`]).
pub fn chat_limit() -> usize {
    MAX_TEXT
}

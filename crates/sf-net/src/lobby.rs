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
    /// Whether the host plays "Formations fight on the way" (`Game.FormationFight`, ours,
    /// FORMATION-01-11): every peer builds its world with the host's value. Version 17.
    pub formation_fight: bool,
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
        out.push(u8::from(self.formation_fight));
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
        let formation_fight = cur.flag()?;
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
            formation_fight,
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
    /// The mod-set identity: `ModSet::hash()`'s 16 lower-case hex digits parsed as a big-endian
    /// u64, 0 for the plain game (MODREPO-01-138). Compared after the three file checks and
    /// before the password: a mismatch refuses with [`Refusal::Mods`].
    pub mods: u64,
}

/// Fold a `ModSet::hash()` spelling (16 lower-case hex digits, or empty for the empty set) to
/// the u64 the handshake and `ModList` carry (MODREPO-01-138, -139). A bad spelling folds to 0.
pub fn fold_mod_hash(hash: &str) -> u64 {
    if hash.is_empty() || hash.len() > 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return 0;
    }
    u64::from_str_radix(hash, 16).unwrap_or(0)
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

/// One start of a map's versus section (MAP-01-15): the lobby team of its start group (1-based,
/// the section's team) and the start's own race (the map's marker). A host stores the map's
/// three sections so a team-limit change can rebuild the seat table from the section of the
/// new limit (`Host::set_team_limit`, `0x0098FD20`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartSeat {
    /// The section group's team, 1-based (the engine's alliance byte + 1).
    pub team: u8,
    /// The start's own race (engine race 1..=6, or a mod race; 0 = unknown).
    pub race: u8,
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
    /// The host's mod list sent with a `Mods` refusal and on request (MODREPO-01-139). `None`
    /// sends only the refusal.
    pub mod_list: Option<crate::proto::ModListData>,
    /// Each start's own race (its label's), in seat order: what a seat plays whose race nobody
    /// chose (FACTION-02-6).
    own_races: Vec<u8>,
    /// Which seats' races were chosen: a chosen race goes with its player to another start, an
    /// unchosen one is the start's.
    race_chosen: Vec<bool>,
    /// The player the last `Hello` admitted (the app maps the sender's address to it).
    pub admitted: Option<u8>,
    /// A versus map's team per start (MAP-01-15): `seat_teams[i]` is the team (1-based) of the
    /// start at seat `i`; empty for a free game map, where teams are chosen freely. The app sets
    /// it right after creation from the map's `0x35` section; it is never on the wire (every
    /// peer reads the same map file).
    seat_teams: Vec<u8>,
    /// The map's versus sections by team limit 2, 3, 4 (MAP-01-15), each in seat order (team
    /// after team). Empty when the map has no versus section (a free game map). Never on the
    /// wire.
    seat_sections: [Vec<StartSeat>; 3],
    /// The host page's player limit (`0x19C1`, 2..=8), a cap on joined players: the host
    /// refuses a further joiner with `Refusal::Full` once the players reach it. `None` keeps
    /// only the open-seat cap. Never on the wire (the joiner only sees the refusal).
    player_limit: Option<u8>,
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
        let own_races: Vec<u8> = setup.slots.iter().map(|s| s.race).collect();
        let mut host = Host {
            race_chosen: vec![false; own_races.len()],
            own_races,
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
            mod_list: None,
            admitted: None,
            seat_teams: Vec::new(),
            seat_sections: Default::default(),
            player_limit: None,
        };
        host.publish();
        host
    }

    /// Seat the lobby by the map's versus section (MAP-01-15): `teams[i]` is the team (1-based,
    /// the group of the section) of start `i`. Every playing seat takes its start's team, a
    /// closed seat none; picking a team then moves the occupant to a free start of that team
    /// (`set_team`). Empty or another length: the map has no teams per start.
    pub fn set_seat_teams(&mut self, teams: Vec<u8>) {
        if teams.len() != self.setup.slots.len() {
            self.seat_teams.clear();
            return;
        }
        self.seat_teams = teams;
        self.apply_seat_teams();
        self.version += 1;
        self.publish();
    }

    /// Whether this lobby seats its players by the map's section teams.
    pub fn has_seat_teams(&self) -> bool {
        self.seat_teams.len() == self.setup.slots.len() && !self.seat_teams.is_empty()
    }

    /// The map's versus sections by team limit 2, 3, 4 (MAP-01-15, `0x0098FD20`), each in
    /// seat order. The app sets them right after creation from the map's `0x35` sections; a
    /// team-limit change (`set_team_limit`) rebuilds the seat table from the section of the
    /// new limit.
    pub fn set_seat_sections(&mut self, sections: [Vec<StartSeat>; 3]) {
        self.seat_sections = sections;
    }

    /// The host page's player limit (2..=8, `0x19C1`): the most players who may join. `None`
    /// removes the cap (the open seats alone bound the lobby).
    pub fn set_player_limit(&mut self, limit: Option<u8>) {
        self.player_limit = limit.map(|l| l.max(1));
    }

    /// The player limit that applies, if one was set.
    pub fn player_limit(&self) -> Option<u8> {
        self.player_limit
    }

    /// Give every playing seat its start's team (a closed seat none).
    fn apply_seat_teams(&mut self) {
        if !self.has_seat_teams() {
            return;
        }
        for (slot, team) in self.setup.slots.iter_mut().zip(&self.seat_teams) {
            slot.team = if slot.kind == 2 { 0 } else { *team };
        }
    }

    /// The first start of `team` an occupant of `besides` can take: not `besides` itself, and not
    /// held by another joined player.
    fn team_free_start(&self, team: u8, besides: usize) -> Option<usize> {
        self.seat_teams
            .iter()
            .enumerate()
            .filter(|(i, t)| **t == team && *i != besides)
            .map(|(i, _)| i)
            .find(|i| {
                self.setup.slots.get(*i).is_some_and(|s| {
                    !(s.kind == 0 && self.players.iter().any(|p| p.player == s.owner))
                })
            })
    }

    /// Each start's own race, in seat order (FACTION-02-6): a seat of the setup that plays another
    /// one had it chosen on the host's stage. Without this call the setup's races are the starts'.
    pub fn set_own_races(&mut self, own: &[u8]) {
        for (i, slot) in self.setup.slots.iter().enumerate() {
            let (Some(mine), Some(chosen), Some(race)) = (
                self.own_races.get_mut(i),
                self.race_chosen.get_mut(i),
                own.get(i),
            ) else {
                continue;
            };
            *mine = *race;
            *chosen = slot.race != *race;
        }
    }

    /// Set the host's mod list the `Mods` refusal and a request carry (MODREPO-01-139).
    pub fn set_mod_list(&mut self, list: Option<crate::proto::ModListData>) {
        self.mod_list = list;
    }

    /// Whether a joiner's gameplay mod set differs from this host's (MODREPO-01-138, -160).
    fn mods_differ_from(&self, theirs: u64) -> bool {
        self.identity.mods != theirs
    }

    /// Send the stored mod list to `to` (as one frame or its chunks, MODREPO-01-140).
    fn send_mod_list(&self, to: PeerId, out: &mut Vec<(PeerId, Vec<u8>)>) {
        let Some(list) = self.mod_list.as_ref() else {
            return;
        };
        let Ok(frames) = crate::proto::encode_modlist_frames(list) else {
            return;
        };
        for frame in frames {
            out.push((to, frame));
        }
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
    /// A team over the limit is refused. On a versus map seated by its section (MAP-01-15) the
    /// team is the one of the seat's start: another team moves the occupant to the first free
    /// start of that team (the original refills the start list with the team's starts,
    /// `0x0098FD20`); team 0 keeps the seat's own team.
    pub fn set_team(&mut self, seat: usize, team: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        if self.started || team > self.setup.team_limit {
            return out;
        }
        if self.has_seat_teams() {
            let want = if team == 0 {
                self.seat_teams.get(seat).copied().unwrap_or(0)
            } else {
                team
            };
            if want == 0 || want > self.setup.team_limit {
                return out;
            }
            if self.seat_teams.get(seat) == Some(&want) {
                if let Some(slot) = self.setup.slots.get_mut(seat) {
                    if slot.team != want {
                        slot.team = want;
                        self.version += 1;
                        self.publish();
                        self.broadcast(&mut out);
                    }
                }
                return out;
            }
            let Some(to) = self.team_free_start(want, seat) else {
                return out;
            };
            return self.move_seat(seat, to).unwrap_or(out);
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

    /// Set a seat's race (FACTION-02-4, ours; the host's pick, or a joiner's `Race` for its own
    /// seat): a shipped race or a mod race the
    /// peers' identical mod set holds. Every peer re-kinds that seat's monument from the setup's
    /// race byte at load. Race 0 is refused (the byte names a race).
    pub fn set_seat_race(&mut self, seat: usize, race: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        if race == 0 {
            return out;
        }
        if let Some(chosen) = self.race_chosen.get_mut(seat) {
            *chosen = true;
        }
        if let Some(slot) = self.setup.slots.get_mut(seat) {
            if slot.race != race {
                slot.race = race;
                self.version += 1;
                self.publish();
                self.broadcast(&mut out);
            }
        }
        out
    }

    /// The host's pick of a start (FACTION-02-6): its own seat's or a computer seat's.
    pub fn set_seat_start(
        &mut self,
        seat: usize,
        to: usize,
    ) -> Result<Vec<(PeerId, Vec<u8>)>, String> {
        match self.setup.slots.get(seat) {
            Some(s) if s.kind == 1 || (s.kind == 0 && s.owner == self.me) => {}
            Some(_) => return Err("a player picks its own start".to_string()),
            None => return Err(format!("no seat {seat}")),
        }
        self.move_seat(seat, to)
    }

    /// Player `player` takes start `to` (FACTION-02-6): the seat is found by the owner number.
    fn take_start(&mut self, player: u8, to: usize) -> Result<Vec<(PeerId, Vec<u8>)>, String> {
        let seat = self
            .setup
            .slots
            .iter()
            .position(|s| s.kind == 0 && s.owner == player)
            .ok_or("the player has no seat")?;
        self.move_seat(seat, to)
    }

    /// Seat `from`'s occupant moves to start `to` and whoever was there - a computer, a closed
    /// seat, an open one nobody took - takes the start it leaves (FACTION-02-6). The owner
    /// number, the kind, the team, the computer difficulty and a chosen race go along; a race
    /// nobody chose is the start's own. A start another joined player holds is refused, and
    /// nothing moves after Start (every peer loads the map from this table).
    fn move_seat(&mut self, from: usize, to: usize) -> Result<Vec<(PeerId, Vec<u8>)>, String> {
        if self.started {
            return Err("the game has already started".to_string());
        }
        let Some(target) = self.setup.slots.get(to) else {
            return Err(format!("no start {to}"));
        };
        if from == to {
            return Ok(Vec::new());
        }
        if target.kind == 0 && self.players.iter().any(|p| p.player == target.owner) {
            return Err("another player holds that start".to_string());
        }
        let fill = self.setup.difficulty.min(3);
        self.setup.levels.resize(self.setup.slots.len(), fill);
        self.setup.slots.swap(from, to);
        self.setup.levels.swap(from, to);
        self.race_chosen.swap(from, to);
        for seat in [from, to] {
            if self.race_chosen.get(seat) == Some(&false) {
                if let (Some(slot), Some(own)) =
                    (self.setup.slots.get_mut(seat), self.own_races.get(seat))
                {
                    slot.race = *own;
                }
            }
        }
        // A versus map's team is the team of the start the occupant now sits at (MAP-01-15).
        if self.has_seat_teams() {
            for i in [from, to] {
                let team = self.seat_teams.get(i).copied().unwrap_or(0);
                if let Some(slot) = self.setup.slots.get_mut(i) {
                    slot.team = if slot.kind == 2 { 0 } else { team };
                }
            }
        }
        self.version += 1;
        self.publish();
        let mut out = Vec::new();
        self.broadcast(&mut out);
        Ok(out)
    }

    /// The host changes a seat's kind on its screen (0 open for a player, 1 computer, 2
    /// closed; MP-01-19). Allowed only while the host is alone: the owners are the open
    /// seats' order after the host's 1 (brief section 4), so a change after a join would move a
    /// joined player's number.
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
        let teamed = self.has_seat_teams();
        let team = self.seat_teams.get(seat).copied().unwrap_or(0);
        let Some(slot) = self.setup.slots.get_mut(seat) else {
            return Err(format!("no seat {seat}"));
        };
        slot.kind = kind;
        if teamed {
            slot.team = if kind == 2 { 0 } else { team };
        }
        // The host keeps its number wherever its start is (FACTION-02-6); the other open seats
        // take the next ones in seat order.
        let mut owner = self.me;
        for (i, slot) in self.setup.slots.iter_mut().enumerate() {
            if i == own {
                slot.owner = self.me;
            } else if slot.kind == 0 {
                owner = owner.saturating_add(1);
                slot.owner = owner;
            } else {
                slot.owner = 0;
            }
        }
        self.version += 1;
        self.publish();
        let mut out = Vec::new();
        self.broadcast(&mut out);
        Ok(out)
    }

    /// Change the team limit (`2..=MAX_TEAMS`, MAP-01-15, `0x00994120` case 1).
    ///
    /// On a **free game map** (no versus sections) the teams are free choices and the old
    /// rule holds: the limit is capped at four and teams over a lowered limit fall back to
    /// none.
    ///
    /// On a **versus map** (seated by its sections, `0x0098FD20`) the seat table is rebuilt
    /// from the map's section for the new limit, as the original's readers switch to the
    /// other section:
    /// - Every seated player (host, joined players) and every computer stays where it is in
    ///   the lobby: same owner number, kind, chosen race and computer difficulty, in old seat
    ///   order. A player's ready mark lives on the player, not the seat, and is untouched.
    /// - Each occupant takes a start of its **own team** when the new section has a free one
    ///   (the original keeps the player's alliance byte and re-resolves its start against the
    ///   new section's group of that team, `0x00991220`), else the first free start. A race
    ///   nobody chose becomes the new start's own race; a chosen race goes with the occupant.
    /// - New starts nobody takes become open seats with fresh owner numbers; a closed seat is
    ///   not an occupant and is not carried over.
    /// - A limit the map has no section for, or whose section has fewer starts than the
    ///   seated players and computers, is refused: nothing changes and nothing is sent (the
    ///   original drops the map from the host page's list for a missing section - see the
    ///   filter `0x0099D3E0` - and refuses Start; no player record is ever dropped).
    ///
    /// Returns the datagrams to send (the `Lobby` broadcast), empty when nothing changed.
    pub fn set_team_limit(&mut self, limit: u8) -> Vec<(PeerId, Vec<u8>)> {
        let mut out = Vec::new();
        let limit = limit.min(MAX_TEAMS);
        let sectioned = self.seat_sections.iter().any(|s| !s.is_empty());
        if !sectioned {
            self.setup.team_limit = limit;
            for slot in self.setup.slots.iter_mut() {
                if slot.team > self.setup.team_limit {
                    slot.team = 0;
                }
            }
            self.version += 1;
            self.publish();
            self.broadcast(&mut out);
            return out;
        }
        if !(2..=MAX_TEAMS).contains(&limit) {
            return out;
        }
        if self.setup.team_limit == limit && self.has_seat_teams() {
            return out;
        }
        let Some(section) = self
            .seat_sections
            .get(usize::from(limit - 2))
            .filter(|s| !s.is_empty())
            .cloned()
        else {
            return out;
        };
        if !self.rebuild_seats_for_section(&section, limit) {
            return out;
        }
        self.broadcast(&mut out);
        out
    }

    /// Rebuild the seat table from `section` (seat order, team after team) for `limit`
    /// (`set_team_limit`'s rule). `false`: the section cannot seat every player and computer
    /// now in the lobby; nothing is changed.
    fn rebuild_seats_for_section(&mut self, section: &[StartSeat], limit: u8) -> bool {
        #[derive(Clone, Copy)]
        struct Occ {
            kind: u8,
            owner: u8,
            race: u8,
            chosen: bool,
            level: u8,
            team: u8,
        }
        let joined: Vec<u8> = self.players.iter().map(|p| p.player).collect();
        let mut occs: Vec<Occ> = Vec::new();
        for (i, slot) in self.setup.slots.iter().enumerate() {
            let human = slot.kind == 0 && slot.owner != 0 && joined.contains(&slot.owner);
            let computer = slot.kind == 1;
            if human || computer {
                occs.push(Occ {
                    kind: slot.kind,
                    owner: slot.owner,
                    race: slot.race,
                    chosen: self.race_chosen.get(i).copied().unwrap_or(false),
                    level: self
                        .setup
                        .levels
                        .get(i)
                        .copied()
                        .unwrap_or_else(|| self.setup.difficulty.min(3)),
                    team: slot.team,
                });
            }
        }
        if occs.len() > section.len() {
            return false;
        }
        let n = section.len();
        let mut slots: Vec<SeatByte> = section
            .iter()
            .map(|s| SeatByte {
                kind: 0,
                owner: 0,
                race: s.race,
                team: if s.team > limit { 0 } else { s.team },
            })
            .collect();
        let mut levels = vec![self.setup.difficulty.min(3); n];
        let mut race_chosen = vec![false; n];
        let mut taken = vec![false; n];
        let mut placed = vec![false; occs.len()];
        let mut put = |occ: &Occ, j: usize, race_chosen: &mut [bool], levels: &mut [u8]| {
            let chosen = occ.chosen && occ.race != 0;
            if let (Some(slot), Some(seat)) = (slots.get_mut(j), section.get(j)) {
                *slot = SeatByte {
                    kind: occ.kind,
                    owner: if occ.kind == 0 { occ.owner } else { 0 },
                    race: if chosen { occ.race } else { seat.race },
                    team: seat.team,
                };
            }
            if let Some(level) = levels.get_mut(j) {
                *level = occ.level;
            }
            if let Some(flag) = race_chosen.get_mut(j) {
                *flag = chosen;
            }
        };
        // First pass: keep each occupant in its own team when the new section has a free start
        // there.
        for (k, occ) in occs.iter().enumerate() {
            if occ.team == 0 || occ.team > limit {
                continue;
            }
            if let Some(j) = (0..n).find(|j| {
                !taken.get(*j).copied().unwrap_or(true)
                    && section.get(*j).is_some_and(|s| s.team == occ.team)
            }) {
                put(occ, j, &mut race_chosen, &mut levels);
                if let Some(t) = taken.get_mut(j) {
                    *t = true;
                }
                if let Some(p) = placed.get_mut(k) {
                    *p = true;
                }
            }
        }
        // Second pass: an occupant whose team is gone or whose starts are full takes the first
        // free start (its team becomes that start's team).
        for (k, occ) in occs.iter().enumerate() {
            if placed.get(k).copied().unwrap_or(true) {
                continue;
            }
            let Some(j) = (0..n).find(|j| !taken.get(*j).copied().unwrap_or(true)) else {
                return false;
            };
            put(occ, j, &mut race_chosen, &mut levels);
            if let Some(t) = taken.get_mut(j) {
                *t = true;
            }
            if let Some(p) = placed.get_mut(k) {
                *p = true;
            }
        }
        // The remaining open seats take the owner numbers no player holds, ascending.
        let mut held = [false; 256];
        for slot in &slots {
            if slot.kind == 0 && slot.owner != 0 {
                if let Some(h) = held.get_mut(usize::from(slot.owner)) {
                    *h = true;
                }
            }
        }
        let mut next = 1usize;
        for slot in slots.iter_mut() {
            if slot.kind == 0 && slot.owner == 0 {
                while next < held.len() && held.get(next).copied().unwrap_or(true) {
                    next += 1;
                }
                if next < held.len() {
                    slot.owner = next as u8;
                    if let Some(h) = held.get_mut(next) {
                        *h = true;
                    }
                    next += 1;
                }
            }
        }
        self.setup.slots = slots;
        self.setup.levels = levels;
        self.setup.team_limit = limit;
        self.own_races = section.iter().map(|s| s.race).collect();
        self.race_chosen = race_chosen;
        self.seat_teams = section.iter().map(|s| s.team).collect();
        true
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
        self.maybe_auto_start(&mut out);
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
                sync_check,
                sync_steps,
                mods_hash,
                mods_override,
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
                } else if *sync_check != crate::proto::SYNC_CHECK {
                    // The original's connect compares the sync-check setting and its steps
                    // (MP-01-15, the strings at 0x00BBAE00).
                    refused = Some((
                        Refusal::SyncCheck,
                        format!(
                            "a different sync-check setting ({sync_check}, the host's {})",
                            crate::proto::SYNC_CHECK
                        ),
                    ));
                } else if *sync_steps != crate::proto::SYNC_STEPS {
                    refused = Some((
                        Refusal::SyncCheckSteps,
                        format!(
                            "a different sync-check interval ({sync_steps} ticks, the host's {})",
                            crate::proto::SYNC_STEPS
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
                        mods: *mods_hash,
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
                    // MODREPO-01-138 + owner 2026-12-20: the gameplay mod-set identity is
                    // compared after the original's three file checks (NET-01-14) and before
                    // the password. A difference is a WARNING the player may override ("Join
                    // anyway"), not a hard refusal; it is raised once every hard check passed.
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
                if refused.is_none()
                    && self
                        .player_limit
                        .is_some_and(|p| self.players.len() >= usize::from(p))
                {
                    refused = Some((
                        Refusal::Full,
                        format!(
                            "the lobby is full: the player limit is {}",
                            self.player_limit.unwrap_or_default()
                        ),
                    ));
                }
                if refused.is_none() && self.mods_differ_from(*mods_hash) && !*mods_override {
                    refused = Some((
                        Refusal::Mods,
                        format!(
                            "the host plays with other mods (the host's mod set is {:016x}, yours is {:016x}); the game may go out of sync",
                            self.identity.mods, mods_hash
                        ),
                    ));
                }
                match (refused, free) {
                    (Some((reason, text)), _) => {
                        let message = Message::Refused { reason, text };
                        if let Ok(frame) = crate::proto::encode_message(&message) {
                            out.push((from, frame));
                        }
                        if reason == Refusal::Mods {
                            self.send_mod_list(from, &mut out);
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
            Message::ModListRequest => {
                self.send_mod_list(from, &mut out);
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
            Message::Race { race, .. } => {
                let sender = u8::try_from(from.0).unwrap_or(0);
                // The race byte decides the map every peer loads: nothing changes it after Start.
                if self.started || !self.is_player(sender) {
                    return out;
                }
                if let Some(seat) = self
                    .setup
                    .slots
                    .iter()
                    .position(|s| s.kind == 0 && s.owner == sender)
                {
                    out.extend(self.set_seat_race(seat, *race));
                }
            }
            Message::StartPoint { start, .. } => {
                let sender = u8::try_from(from.0).unwrap_or(0);
                if self.is_player(sender) {
                    // A refusal needs no answer: the setup every peer holds shows who has it.
                    out.extend(
                        self.take_start(sender, usize::from(*start))
                            .unwrap_or_default(),
                    );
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
                    self.maybe_auto_start(&mut out);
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
        self.maybe_auto_start(&mut out);
        out
    }

    /// With [`Host::auto_start`], send `Start` once the lobby can start: every human seat filled
    /// and every player ready with its hero in (the same condition as [`Host::waiting`] and
    /// [`Host::start_refusal`]). A joiner may say Ready before its hero has arrived, so this is
    /// checked again when a hero completes.
    fn maybe_auto_start(&mut self, out: &mut Vec<(PeerId, Vec<u8>)>) {
        if !self.auto_start || self.started || self.waiting().is_some() {
            return;
        }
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
    /// The host's mod list, received with a `Mods` refusal or on request (MODREPO-01-139).
    pub mod_list: Option<crate::proto::ModListData>,
    /// The other players' heroes, whole, by owner.
    pub heroes: BTreeMap<u8, Vec<u8>>,
    assemblies: BTreeMap<u8, Assembly>,
    modlist: crate::proto::ModListAssembly,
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
            mod_list: None,
            heroes: BTreeMap::new(),
            assemblies: BTreeMap::new(),
            modlist: crate::proto::ModListAssembly::new(),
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
        self.hello_with_override(identity, seat_count, name, password, false)
    }

    /// The `Hello` with the lobby's password and the "Join anyway" choice of the mod warning
    /// (owner 2026-12-20): `mods_override` tells the host to admit this joiner despite a
    /// differing gameplay mod set (it then accepts that the game may go out of sync).
    pub fn hello_with_override(
        &mut self,
        identity: Identity,
        seat_count: u8,
        name: &str,
        password: &str,
        mods_override: bool,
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
            // The session's sync-check setting and interval (MP-01-15).
            sync_check: crate::proto::SYNC_CHECK,
            sync_steps: crate::proto::SYNC_STEPS,
            // The mod-set identity (MODREPO-01-138) and the join-anyway choice.
            mods_hash: identity.mods,
            mods_override,
        };
        crate::proto::encode_message(&message).ok()
    }

    /// Ask the host for its `ModList` (MODREPO-01-139: "on request"); sent when a `Mods`
    /// refusal arrived without one.
    pub fn request_mod_list(&mut self) -> Option<Vec<u8>> {
        crate::proto::encode_message(&Message::ModListRequest).ok()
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
            Message::ModList { .. } | Message::ModListChunk { .. } => {
                if let Ok(Some(list)) = self.modlist.push(message) {
                    self.mod_list = Some(list);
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

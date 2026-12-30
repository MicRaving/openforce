// SPDX-License-Identifier: GPL-3.0-or-later
//! The datagram format and the typed messages (assessment C.3). One frame:
//!
//! ```text
//! u8 kind | u16 len_le | payload (len bytes, little-endian fields)
//! ```
//!
//! A datagram is exactly one frame; trailing bytes are refused. Every count and length in a
//! payload is bounded (`seats <= 16`, a group's figures `<= 64`, a chat line `<= 256`, a
//! datagram's payload `<= MAX_PAYLOAD`) and every read is bounds-checked, so malformed input
//! is an error with a reason, never a panic (`AGENTS.md`, "No panics on input"). Kinds 15-17
//! (the save transfer) are reserved for v1.1: they decode, their payloads are preserved, and
//! nothing sends them yet. An unknown kind is refused with its number.

use sf_core::error::{Error, ErrorKind};
use sf_game::orders::{CastTarget, Order, OrderMode};
use sf_game::rts::ProductionItem;
use sf_game::rts::Resource;
use sf_game::stance::FollowerRole;
use sf_game::Command;

/// The session magic a `Discover`/`Announce` carries, so a probe of another UDP service sees
/// a wrong magic and stays silent.
pub const MAGIC: u64 = 0x4F46_4D50_3136_3631; // "OFMP1661"

/// The protocol version a `Hello` checks (MP-01-13: the handshake refuses a mismatch).
/// Version 5 adds the lobby setup's order-stagger switch (PERF-01-STAGGER-18, owner 11-24).
/// Version 6 makes the `Hello` carry the install's own file hashes - the executable and the
/// install's `data/gamedata.cff` and `data/jobdata.des` (NET-01-01, the engine's three checks
/// beside the map's at `0x00612250` / `0x005F9FD0`).
/// Version 7 adds the attack order's two modifier bytes (INPUT-01-39).
/// Version 8 adds the monument order's attack-anything byte (RTS-01-122's script arm) and the chat
/// line's recipient byte (MP-01-30).
/// Version 9 adds the capacity-free monument-place unbind command (0xFBF, RTS-01-44).
/// Version 10 adds the lobby's difficulty to the `Announce`, so a browser can show a game's
/// level of difficulty and apply the engine's "Extreme is not listed" rule (UI-01-292).
/// Version 11 gives every seat of the lobby's setup its own computer difficulty
/// (UI-01-327, owner 2026-12-02).
/// Version 12 makes the `Hello` carry the sync-check setting and its steps, which the host
/// compares like the original's LAN connect does (MP-01-15, `0x00BBAE00`).
/// Version 13 adds the mod-set hash to the `Hello` (MODREPO-01-138; ours after NET-01-14), the
/// `Mods` refusal and the `ModList` message with its chunks (MODREPO-01-139, -140).
/// Version 14 adds the joiner's race request (`Race`, FACTION-02-4).
/// Version 15 adds the joiner's start request (`StartPoint`, FACTION-02-6).
/// Version 16 adds the `Leave` message: a player that leaves on purpose says so once, so its
/// peers need not wait out the ten-second silence watch (orders26, the engine's still-in map
/// at `0x009698B1` behind `0x1B90`).
/// Version 17 adds the commands that dissolve a formation, order a group's attack-move and switch
/// "Formations fight on the way", and that option's value in the lobby's setup (FORMATION-01-10,
/// -11).
/// Version 18 adds each mod's gameplay options and its inert mark to the `ModList`
/// (MODREPO-01-162); it also changes a rule of the game: a weapon hit can stop a cast
/// (FIG-JOB-31), one more draw of the shared RNG, so an older peer would run out of step.
/// Version 19 adds the three messages with which the players that stay agree on a leaver's last
/// tick and play on without it (`PartAsk`, `PartHave`, `Part`, MP-01-34), and the Bind of a
/// bindstone (`BindStone`, the engine's `0x1F95`, command tag 75, CAMPAIGN-01-13). Batch 29 and
/// batch 30 also change shared play: shots create their flight record before the hit roll, the
/// damage phase is one slot-order walk, and AI Attack groups draw their target every pass, so
/// version-18 peers would run out of step.
pub const PROTOCOL_VERSION: u16 = 19;

/// A chat line's recipient byte for every player (the engine's 0xFF, NET-01-20). Any other value
/// is an alliance: the players whose alliance byte equals it.
pub const CHAT_ALL: u8 = 0xFF;

/// The most bytes one datagram's payload may carry (the save transfer's chunks stay well
/// under it in v1.1; a command datagram holds a tick's commands of one player).
pub const MAX_PAYLOAD: usize = 64 * 1024;

/// The sync-check setting a LAN session runs: on (1), comparing every [`HASH_EVERY`] ticks.
/// The original's connect compares this value and its steps and refuses a peer that differs
/// (MP-01-15; the strings at `0x00BBAE00`, the interval byte `CGdMain+0xC496` set by
/// `0x00678664`, default 0x20).
///
/// [`HASH_EVERY`]: crate::HASH_EVERY
pub const SYNC_CHECK: u8 = 1;
/// The interval the setting names: the session's hash cadence, in ticks.
pub const SYNC_STEPS: u8 = crate::HASH_EVERY as u8;

// The datagram kinds (assessment C.3's table, numbered in its order).
pub const KIND_DISCOVER: u8 = 1;
pub const KIND_ANNOUNCE: u8 = 2;
pub const KIND_HELLO: u8 = 3;
pub const KIND_WELCOME: u8 = 4;
pub const KIND_REFUSED: u8 = 5;
pub const KIND_LOBBY: u8 = 6;
pub const KIND_CHAT: u8 = 7;
pub const KIND_START: u8 = 8;
pub const KIND_CMD: u8 = 9;
pub const KIND_ACK: u8 = 10;
pub const KIND_HASH: u8 = 11;
pub const KIND_DESYNC: u8 = 12;
pub const KIND_PING: u8 = 13;
pub const KIND_PONG: u8 = 14;
/// The checkpoint transfer (MP-01-21): offer, chunks, acks, then the host's go or abort.
pub const KIND_SAVE_OFFER: u8 = 15;
pub const KIND_SAVE_CHUNK: u8 = 16;
pub const KIND_SAVE_ACK: u8 = 17;
pub const KIND_READY: u8 = 18;
pub const KIND_TEAM: u8 = 19;
pub const KIND_HERO: u8 = 20;
pub const KIND_RESUME: u8 = 21;
pub const KIND_RELAY: u8 = 22;
/// The host's mod list (MODREPO-01-139): the `ModList` message and its 1024-byte chunks
/// (MODREPO-01-140), plus the joiner's request for it.
pub const KIND_MODLIST: u8 = 23;
pub const KIND_MODLIST_CHUNK: u8 = 24;
pub const KIND_MODLIST_REQUEST: u8 = 25;
/// A joiner's race for its own seat (FACTION-02-4, ours).
pub const KIND_RACE: u8 = 26;
/// A joiner's start location (FACTION-02-6, ours).
pub const KIND_START_POINT: u8 = 27;
/// A player's deliberate leave (orders26, ours): no payload.
pub const KIND_LEAVE: u8 = 28;
/// A leaver's stream being closed (MP-01-34, ours): the host's question, a peer's answer, the end.
pub const KIND_PART_ASK: u8 = 29;
pub const KIND_PART_HAVE: u8 = 30;
pub const KIND_PART: u8 = 31;

/// The most bytes one checkpoint chunk carries (under a 1500-byte MTU with the frame header and
/// the chunk's own fields, so a datagram is never fragmented on a LAN).
pub const MAX_SAVE_CHUNK: usize = 1024;

/// Why a handshake or a join was refused. The numbers are the frame's; the reasons mirror the
/// original's connect checks (A.4: version, sync setting, map version, map CRC, exe CRC,
/// GameData CRC, JobData CRC - ours are the ones a cross-install session can actually have).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A different `PROTOCOL_VERSION`.
    Version = 1,
    /// A different rules hash (the sim's own rules, MP-01).
    Rules = 2,
    /// The map file's hash differs: a peer without the map.
    Map = 3,
    /// The seat table differs (a different seat count or assignment).
    Seats = 4,
    /// The lobby is full.
    Full = 5,
    /// The lobby wants a password and this one did not give it (v1.1 carries the check).
    Password = 6,
    /// Anything else; the text says what.
    Other = 7,
    /// The running executable differs: another build of OpenForce (NET-01-01, the engine's
    /// `CNetMain::ExeCrcCalc` pair at `0x005F89E0`, checked by `0x00612250`).
    Exe = 8,
    /// The install's `data/gamedata.cff` differs (NET-01-01).
    Gamedata = 9,
    /// The install's `data/jobdata.des` differs (NET-01-01).
    Jobdata = 10,
    /// The sync-check setting differs (MP-01-15: the original's connect compares it and its
    /// steps, the strings at `0x00BBAE00`).
    SyncCheck = 11,
    /// The sync-check interval differs (MP-01-15).
    SyncCheckSteps = 12,
    /// The mod set differs: the fifth check after the original's file checks (MODREPO-01-138).
    Mods = 13,
}

impl Refusal {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Refusal::Version),
            2 => Some(Refusal::Rules),
            3 => Some(Refusal::Map),
            4 => Some(Refusal::Seats),
            5 => Some(Refusal::Full),
            6 => Some(Refusal::Password),
            7 => Some(Refusal::Other),
            8 => Some(Refusal::Exe),
            9 => Some(Refusal::Gamedata),
            10 => Some(Refusal::Jobdata),
            11 => Some(Refusal::SyncCheck),
            12 => Some(Refusal::SyncCheckSteps),
            13 => Some(Refusal::Mods),
            _ => None,
        }
    }

    /// The refusal a peer can act on without reading the text.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::Version => "protocol version",
            Refusal::Rules => "rules hash",
            Refusal::Map => "map hash",
            Refusal::Seats => "seat table",
            Refusal::Full => "the lobby is full",
            Refusal::Password => "password",
            Refusal::Other => "refused",
            Refusal::Exe => "the executable",
            Refusal::Gamedata => "gamedata.cff",
            Refusal::Jobdata => "jobdata.des",
            Refusal::SyncCheck => "the sync-check setting",
            Refusal::SyncCheckSteps => "the sync-check steps",
            Refusal::Mods => "the mod set",
        }
    }
}

/// One seat of a `Welcome`'s (and the lobby's) seat table: what it is, whose it is, its race.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeatByte {
    /// 0 a human (remote or local), 1 a computer seat, 2 closed.
    pub kind: u8,
    /// The owner the lobby assigned (0 for a closed seat).
    pub owner: u8,
    /// The engine race (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf).
    pub race: u8,
    /// The seat's team byte (the lobby's `cbTeamColor`; 0 = its own clan, the default).
    pub team: u8,
}

/// The most seats one table may carry (the maps' own seat markers; the free game's largest
/// list is far under this).
pub const MAX_SEATS: usize = 16;
/// The most figures one command's group may name.
pub const MAX_GROUP: usize = 64;
/// The most bytes of one chat line (UTF-8).
pub const MAX_TEXT: usize = 256;
/// The most commands one `Cmd` payload may carry (a player issues a handful per second).
pub const MAX_COMMANDS: usize = 64;

/// One typed message: what the payload means. `encode` writes the frame, `decode` reads one.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// LAN discovery's question (broadcast): who hosts?
    Discover {
        magic: u64,
        version: u16,
        name: String,
    },
    /// The host's answer (and its periodic broadcast): the lobby's summary.
    Announce {
        magic: u64,
        version: u16,
        name: String,
        map_stem: String,
        seats_used: u8,
        seats_total: u8,
        players: Vec<String>,
        password: bool,
        /// The host's difficulty index (0 less, 1 normal, 2 more, 3 extreme), version 10.
        difficulty: u8,
    },
    /// A client's join request: its identity checks and the shown name (`Net.Name`).
    Hello {
        version: u16,
        rules_hash: u64,
        map_hash: u64,
        seat_count: u8,
        name: String,
        nonce: u64,
        /// The lobby password's hash ([`password_hash`]; 0 = none given). Version 2.
        password: u64,
        /// The running executable's hash (`file_hash` of the module file; 0 when it could not
        /// be read). Version 6 (NET-01-01).
        exe_hash: u64,
        /// The install's `data/gamedata.cff` hashed whole (0 when absent). Version 6.
        gamedata_hash: u64,
        /// The install's `data/jobdata.des` hashed whole (0 when absent). Version 6.
        jobdata_hash: u64,
        /// The session's sync-check setting (0 off, 1 on) and its interval in ticks. The
        /// original's connect compares both and refuses a mismatch (MP-01-15, `0x00BBAE00`);
        /// ours are [`SYNC_CHECK`] and [`SYNC_STEPS`]. Version 12.
        sync_check: u8,
        sync_steps: u8,
        /// The mod-set identity: `ModSet::hash` folded to u64 (0 for the plain game), compared
        /// after the original's three file checks and before the password (MODREPO-01-138).
        /// Version 13.
        mods_hash: u64,
        /// The joiner saw the mod warning and chose "Join anyway" (owner 2026-12-20): the host
        /// admits it despite a mod-set difference. Version 13.
        mods_override: bool,
    },
    /// The host's answer: the peer's player number, the seat table, the settings, the seed,
    /// the start tick and the session id.
    Welcome {
        player: u8,
        seats: Vec<SeatByte>,
        difficulty: u8,
        seed: u64,
        start_tick: u64,
        session: u64,
    },
    /// The host's refusal, with a readable reason (`Refusal::reason` plus the text).
    Refused {
        reason: Refusal,
        text: String,
    },
    /// The lobby's setup with a monotonic version; the setup's bytes are `lobby::Setup`'s
    /// encoding. A peer applies the newest version it has seen.
    Lobby {
        version: u32,
        setup: Vec<u8>,
    },
    /// One player's chat line (the lobby and the game): who said it, whom it is for
    /// ([`CHAT_ALL`] or an alliance byte) and the line.
    Chat {
        player: u8,
        to: u8,
        text: String,
    },
    /// The host starts the game: the seed and the tick the session begins at (0 for a fresh
    /// start).
    Start {
        seed: u64,
        start_tick: u64,
    },
    /// One player's commands for one tick, in stream order (possibly none): the reliability
    /// window's unit (`log.rs`).
    Cmd {
        /// The session's epoch (MP-01-21: a resume from a checkpoint starts a new one; a
        /// datagram of another epoch is stale and ignored).
        epoch: u8,
        tick: u64,
        player: u8,
        seq: u16,
        commands: Vec<Command>,
    },
    /// A receiver's progress on one player's stream: the highest in-order seq it holds and
    /// the highest tick it has applied (the tick window's floor, C.3).
    Ack {
        epoch: u8,
        player: u8,
        seq: u16,
        applied: u64,
    },
    /// One peer's world hash at one tick (the total, MP-01-01; the beside-the-world digest
    /// rides along as a second word so the computer seats' agreement is checked too).
    Hash {
        epoch: u8,
        tick: u64,
        world: u64,
        beside: u64,
    },
    /// A desync: the tick, the subsystem (`sf_game::sync::Subsystem`'s index, or 255 for the
    /// beside digest), and the two values that differ.
    Desync {
        epoch: u8,
        tick: u64,
        subsystem: u8,
        expected: u64,
        actual: u64,
    },
    /// The RTT probe and its answer (also the liveness heartbeat, MP-01-22).
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    /// A checkpoint transfer's offer (MP-01-21): the epoch it starts, the tick of the world it
    /// holds, the chunk count, the byte count and the CRC32 of the whole blob.
    SaveOffer {
        epoch: u8,
        tick: u64,
        chunks: u32,
        size: u32,
        crc: u32,
    },
    /// One chunk of the offered blob, with its CRC32 (`index < chunks`; every chunk but the
    /// last is [`MAX_SAVE_CHUNK`] bytes).
    SaveChunk {
        epoch: u8,
        index: u32,
        crc: u32,
        data: Vec<u8>,
    },
    /// The receiver has chunk `index` (selective, so the sender's window slides).
    SaveAck {
        epoch: u8,
        index: u32,
    },
    /// The host's two-phase end of a checkpoint transfer: `go` commits (every peer loads the
    /// blob and starts the session at `epoch`), else the transfer is dropped and the old session
    /// goes on (MP-01-21).
    Resume {
        epoch: u8,
        go: bool,
    },
    /// A datagram a peer without an address for `to` sends through the host (MP-01-22): the
    /// host forwards the inner frame, naming the sender it knows. The inner frame is a whole
    /// frame (never another `Relay`).
    Relay {
        to: u8,
        from: u8,
        frame: Vec<u8>,
    },
    /// A joined player's ready flag (client -> host; the host takes the sender's player
    /// number from the link, never from the payload, MP-01-19).
    Ready {
        player: u8,
        ready: bool,
    },
    /// A player's team choice for its own seat (client -> host), 0 = no team (its own clan),
    /// else `1..=team_limit` (MP-01-19).
    Team {
        player: u8,
        team: u8,
    },
    /// A player's race choice for its own seat (client -> host, FACTION-02-4): a shipped race
    /// `1..=6` or a mod race above it; 0 is refused.
    Race {
        player: u8,
        race: u8,
    },
    /// The start a player asks for (client -> host, FACTION-02-6): the map's seat index. The host
    /// refuses a start another player holds.
    StartPoint {
        player: u8,
        start: u8,
    },
    /// One chunk of a player's hero blob (`crate::hero`, the character save it brings):
    /// client -> host, then host -> every other peer. `index < total <= MAX_HERO_CHUNKS`.
    Hero {
        player: u8,
        index: u16,
        total: u16,
        data: Vec<u8>,
    },
    /// The host's mod list (MODREPO-01-139, -140): sent with the `Mods` refusal and on request.
    /// A list whose payload fits one datagram rides whole; a larger one is split into
    /// [`Message::ModListChunk`] frames (1024-byte chunks, index, crc32, last flag).
    ModList {
        set_hash: u64,
        entries: Vec<ModListEntry>,
    },
    /// One chunk of a chunked mod list (MODREPO-01-140).
    ModListChunk {
        index: u16,
        last: bool,
        crc: u32,
        data: Vec<u8>,
    },
    /// A joiner's request for the host's mod list (MODREPO-01-139: "on request").
    ModListRequest,
    /// A player leaves the game on purpose (orders26, ours; the sender is the frame's address,
    /// never a payload field): its peers post the engine's `0x1B90` at once instead of waiting
    /// out the ten-second silence watch. No payload.
    Leave,
    /// The host asks a peer how far it holds the command stream of `player`, who left; `seq` is the
    /// last message the host holds itself, so the peer hands on what comes after it (MP-01-34).
    PartAsk {
        epoch: u8,
        player: u8,
        seq: u16,
    },
    /// A peer's answer: the last message it holds without a gap, and whether it knows the stream's
    /// end.
    PartHave {
        epoch: u8,
        player: u8,
        seq: u16,
        closed: bool,
    },
    /// The end of `player`'s stream: its last message and the last tick that has the player in it.
    Part {
        epoch: u8,
        player: u8,
        seq: u16,
        tick: u64,
    },
}

/// The most entries a `ModList` carries (MODREPO-01-140).
pub const MAX_MODLIST_ENTRIES: usize = 256;
/// The most bytes one chunked mod list has before its frame header (MODREPO-01-140).
pub const MAX_MODLIST_BYTES: usize = 1024 * 1024;
/// The most chunks a chunked mod list may have (1 MiB / 1024-byte chunks).
pub const MAX_MODLIST_CHUNKS: usize = MAX_MODLIST_BYTES / MAX_SAVE_CHUNK;
/// Bounds of the `ModList` fields (MODREPO-01-140).
pub const MAX_MOD_ID: usize = 64;
pub const MAX_MOD_VERSION: usize = 32;
/// The longest id of a session layer on the wire: `campaign:` + a folder and a file name (each
/// a filesystem component of at most 255 UTF-16 units) + `#` fits with room to spare, so one
/// long or non-ASCII folder name never keeps the whole list from being sent (MODREPO-01-140).
pub const MAX_SESSION_ID: usize = 2048;
/// The most options one entry carries (a manifest lists 32 at most).
pub const MAX_MODLIST_OPTIONS: usize = 32;
pub const MAX_REPO_ID: usize = 64;
pub const MAX_REPO_FINGERPRINT: usize = 64;
pub const MAX_REPO_URL: usize = 2048;

/// The repository a host's mod came from, as `ModList` carries it (MODREPO-01-139): the static
/// index URL, never a download URL. All three fields are untrusted text of a remote peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModListRepo {
    pub id: String,
    pub root_fingerprint: String,
    pub url: String,
}

/// One mod of the host's set (MODREPO-01-139). `sha256` and `repo` come from the host's
/// `.repo/state.json` for a repository-installed mod; a folder or hand-installed mod carries
/// `mod_hash` only (both `None`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModListEntry {
    pub id: String,
    /// `ModVersion` text.
    pub version: String,
    /// The 16-hex `ModSet` per-mod hash folded to u64.
    pub mod_hash: u64,
    pub sha256: Option<[u8; 32]>,
    pub repo: Option<ModListRepo>,
    /// Enabled, but as its options stand it changes nothing: no part of `set_hash`
    /// (MODREPO-01-162).
    pub inert: bool,
    /// The options that change the game, by key in ascending order, with their values.
    pub options: Vec<(String, i32)>,
}

/// The host's `ModList` message body (MODREPO-01-139).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModListData {
    pub set_hash: u64,
    pub entries: Vec<ModListEntry>,
}

/// The most bytes one hero chunk carries.
pub const MAX_HERO_CHUNK: usize = 8 * 1024;
/// The most chunks one hero blob has (so a blob is at most 1 MiB).
pub const MAX_HERO_CHUNKS: usize = 128;

/// The lobby password's hash on the wire (FNV-1a 64 over the UTF-8 bytes; 0 for no
/// password). LAN play trusts its peers (MP-01): this keeps strangers out of a lobby, it is
/// not a secret against a capture.
pub fn password_hash(password: &str) -> u64 {
    if password.is_empty() {
        return 0;
    }
    fnv1a(password.as_bytes()).max(1)
}

/// A file's identity for the join handshake, FNV-1a 64 over its bytes, never 0 (0 is the "not
/// read" value both sides refuse: the engine's row check, UI-01-218). The handshake hashes the
/// map file, the running executable and the install's `data/gamedata.cff` and `data/jobdata.des`
/// with it (NET-01-01); one changed byte changes the value.
pub fn file_hash(bytes: &[u8]) -> u64 {
    fnv1a(bytes).max(1)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

impl Message {
    /// The datagram kind this message rides in.
    pub fn kind(&self) -> u8 {
        match self {
            Message::Discover { .. } => KIND_DISCOVER,
            Message::Announce { .. } => KIND_ANNOUNCE,
            Message::Hello { .. } => KIND_HELLO,
            Message::Welcome { .. } => KIND_WELCOME,
            Message::Refused { .. } => KIND_REFUSED,
            Message::Lobby { .. } => KIND_LOBBY,
            Message::Chat { .. } => KIND_CHAT,
            Message::Start { .. } => KIND_START,
            Message::Cmd { .. } => KIND_CMD,
            Message::Ack { .. } => KIND_ACK,
            Message::Hash { .. } => KIND_HASH,
            Message::Desync { .. } => KIND_DESYNC,
            Message::Ping { .. } => KIND_PING,
            Message::Pong { .. } => KIND_PONG,
            Message::SaveOffer { .. } => KIND_SAVE_OFFER,
            Message::SaveChunk { .. } => KIND_SAVE_CHUNK,
            Message::SaveAck { .. } => KIND_SAVE_ACK,
            Message::Resume { .. } => KIND_RESUME,
            Message::Relay { .. } => KIND_RELAY,
            Message::Ready { .. } => KIND_READY,
            Message::Team { .. } => KIND_TEAM,
            Message::Race { .. } => KIND_RACE,
            Message::StartPoint { .. } => KIND_START_POINT,
            Message::Hero { .. } => KIND_HERO,
            Message::ModList { .. } => KIND_MODLIST,
            Message::ModListChunk { .. } => KIND_MODLIST_CHUNK,
            Message::ModListRequest => KIND_MODLIST_REQUEST,
            Message::Leave => KIND_LEAVE,
            Message::PartAsk { .. } => KIND_PART_ASK,
            Message::PartHave { .. } => KIND_PART_HAVE,
            Message::Part { .. } => KIND_PART,
        }
    }
}

/// Why a frame or a payload was refused. `Display` renders the reason (`sf_core::error::Error`
/// carries it up to the caller).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Fewer bytes than the 3-byte header needs, or a payload shorter than its fields.
    TooShort,
    /// The declared length does not match the bytes at hand.
    LengthMismatch,
    /// The declared length is over [`MAX_PAYLOAD`].
    TooLong,
    /// The kind is not one of ours; the number names it.
    UnknownKind(u8),
    /// The kind is ours but a field is out of range (a refusal code, a seat kind, a command
    /// variant, an over-bound count); the kind and the field name it.
    BadField { kind: u8, what: &'static str },
    /// Text that is not UTF-8.
    Text { kind: u8 },
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::TooShort => f.write_str("datagram shorter than its header"),
            DecodeError::LengthMismatch => f.write_str("declared length does not match the bytes"),
            DecodeError::TooLong => f.write_str("payload over the size bound"),
            DecodeError::UnknownKind(k) => write!(f, "unknown datagram kind {k}"),
            DecodeError::BadField { kind, what } => {
                write!(f, "datagram kind {kind}: bad field {what}")
            }
            DecodeError::Text { kind } => write!(f, "datagram kind {kind}: text is not UTF-8"),
        }
    }
}

impl From<DecodeError> for Error {
    fn from(e: DecodeError) -> Error {
        Error::new(ErrorKind::Parse).context(e.to_string())
    }
}

// ---------------------------------------------------------------- the frame

/// Encode one frame: kind, payload length, payload. A payload over [`MAX_PAYLOAD`] is an
/// error (the caller's bug, not input): the encoder never writes an unbounded frame.
pub fn encode(kind: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let len = u16::try_from(payload.len())
        .ok()
        .filter(|len| usize::from(*len) <= MAX_PAYLOAD)
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit).context(format!(
                "payload of {} bytes is over the {}-byte datagram bound",
                payload.len(),
                MAX_PAYLOAD
            ))
        })?;
    let mut out = Vec::with_capacity(3 + payload.len());
    out.push(kind);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Encode one typed message as a whole frame.
pub fn encode_message(message: &Message) -> Result<Vec<u8>, Error> {
    let mut payload = Vec::new();
    match message {
        Message::Discover {
            magic,
            version,
            name,
        } => {
            put_u64(&mut payload, *magic);
            put_u16(&mut payload, *version);
            put_text(&mut payload, name)?;
        }
        Message::Announce {
            magic,
            version,
            name,
            map_stem,
            seats_used,
            seats_total,
            players,
            password,
            difficulty,
        } => {
            put_u64(&mut payload, *magic);
            put_u16(&mut payload, *version);
            put_text(&mut payload, name)?;
            put_text(&mut payload, map_stem)?;
            payload.push(*seats_used);
            payload.push(*seats_total);
            payload.push(u8::try_from(players.len()).map_err(|_| limit("player list"))?);
            for player in players {
                put_text(&mut payload, player)?;
            }
            payload.push(u8::from(*password));
            // Version 10 (UI-01-292): the level of difficulty (0..=3, the screen's four).
            if *difficulty > 3 {
                return Err(limit("difficulty"));
            }
            payload.push(*difficulty);
        }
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
            put_u16(&mut payload, *version);
            put_u64(&mut payload, *rules_hash);
            put_u64(&mut payload, *map_hash);
            payload.push(*seat_count);
            put_text(&mut payload, name)?;
            put_u64(&mut payload, *nonce);
            put_u64(&mut payload, *password);
            // Version 6 (NET-01-01): the install's own file hashes.
            put_u64(&mut payload, *exe_hash);
            put_u64(&mut payload, *gamedata_hash);
            put_u64(&mut payload, *jobdata_hash);
            // Version 12 (MP-01-15): the sync-check setting and its steps.
            payload.push(*sync_check);
            payload.push(*sync_steps);
            // Version 13 (MODREPO-01-138): the mod-set identity and the join-anyway choice.
            put_u64(&mut payload, *mods_hash);
            payload.push(u8::from(*mods_override));
        }
        Message::Welcome {
            player,
            seats,
            difficulty,
            seed,
            start_tick,
            session,
        } => {
            payload.push(*player);
            payload.push(u8::try_from(seats.len()).map_err(|_| limit("seat table"))?);
            for seat in seats {
                payload.push(seat.kind);
                payload.push(seat.owner);
                payload.push(seat.race);
                payload.push(seat.team);
            }
            payload.push(*difficulty);
            put_u64(&mut payload, *seed);
            put_u64(&mut payload, *start_tick);
            put_u64(&mut payload, *session);
        }
        Message::Refused { reason, text } => {
            payload.push(*reason as u8);
            put_text(&mut payload, text)?;
        }
        Message::Lobby { version, setup } => {
            put_u32(&mut payload, *version);
            payload.extend_from_slice(setup.as_slice());
        }
        Message::Chat { player, to, text } => {
            payload.push(*player);
            payload.push(*to);
            put_text(&mut payload, text)?;
        }
        Message::Start { seed, start_tick } => {
            put_u64(&mut payload, *seed);
            put_u64(&mut payload, *start_tick);
        }
        Message::Cmd {
            epoch,
            tick,
            player,
            seq,
            commands,
        } => {
            payload.push(*epoch);
            put_u64(&mut payload, *tick);
            payload.push(*player);
            put_u16(&mut payload, *seq);
            // The same bound the decoder holds: a longer list would be a frame no peer accepts.
            if commands.len() > MAX_COMMANDS {
                return Err(limit("command list"));
            }
            payload.push(u8::try_from(commands.len()).map_err(|_| limit("command list"))?);
            for command in commands {
                encode_command(command, &mut payload);
            }
        }
        Message::Ack {
            epoch,
            player,
            seq,
            applied,
        } => {
            payload.push(*epoch);
            payload.push(*player);
            put_u16(&mut payload, *seq);
            put_u64(&mut payload, *applied);
        }
        Message::Hash {
            epoch,
            tick,
            world,
            beside,
        } => {
            payload.push(*epoch);
            put_u64(&mut payload, *tick);
            put_u64(&mut payload, *world);
            put_u64(&mut payload, *beside);
        }
        Message::Desync {
            epoch,
            tick,
            subsystem,
            expected,
            actual,
        } => {
            payload.push(*epoch);
            put_u64(&mut payload, *tick);
            payload.push(*subsystem);
            put_u64(&mut payload, *expected);
            put_u64(&mut payload, *actual);
        }
        Message::Ping { nonce } | Message::Pong { nonce } => {
            put_u64(&mut payload, *nonce);
        }
        Message::SaveOffer {
            epoch,
            tick,
            chunks,
            size,
            crc,
        } => {
            payload.push(*epoch);
            put_u64(&mut payload, *tick);
            put_u32(&mut payload, *chunks);
            put_u32(&mut payload, *size);
            put_u32(&mut payload, *crc);
        }
        Message::SaveChunk {
            epoch,
            index,
            crc,
            data,
        } => {
            if data.len() > MAX_SAVE_CHUNK {
                return Err(limit("save chunk"));
            }
            payload.push(*epoch);
            put_u32(&mut payload, *index);
            put_u32(&mut payload, *crc);
            put_u16(
                &mut payload,
                u16::try_from(data.len()).map_err(|_| limit("save chunk"))?,
            );
            payload.extend_from_slice(data.as_slice());
        }
        Message::SaveAck { epoch, index } => {
            payload.push(*epoch);
            put_u32(&mut payload, *index);
        }
        Message::Resume { epoch, go } => {
            payload.push(*epoch);
            payload.push(u8::from(*go));
        }
        Message::Relay { to, from, frame } => {
            payload.push(*to);
            payload.push(*from);
            payload.extend_from_slice(frame.as_slice());
        }
        Message::Ready { player, ready } => {
            payload.push(*player);
            payload.push(u8::from(*ready));
        }
        Message::Team { player, team } => {
            payload.push(*player);
            payload.push(*team);
        }
        Message::Race { player, race } => {
            payload.push(*player);
            payload.push(*race);
        }
        Message::StartPoint { player, start } => {
            payload.push(*player);
            payload.push(*start);
        }
        Message::Hero {
            player,
            index,
            total,
            data,
        } => {
            if data.len() > MAX_HERO_CHUNK
                || usize::from(*total) > MAX_HERO_CHUNKS
                || index >= total
            {
                return Err(limit("hero chunk"));
            }
            payload.push(*player);
            put_u16(&mut payload, *index);
            put_u16(&mut payload, *total);
            put_u16(
                &mut payload,
                u16::try_from(data.len()).map_err(|_| limit("hero chunk"))?,
            );
            payload.extend_from_slice(data.as_slice());
        }
        Message::ModList { set_hash, entries } => {
            encode_modlist_body(&mut payload, *set_hash, entries)?;
        }
        Message::ModListChunk {
            index,
            last,
            crc,
            data,
        } => {
            if data.len() > MAX_SAVE_CHUNK {
                return Err(limit("mod list chunk"));
            }
            put_u16(&mut payload, *index);
            payload.push(u8::from(*last));
            put_u32(&mut payload, *crc);
            put_u16(
                &mut payload,
                u16::try_from(data.len()).map_err(|_| limit("mod list chunk"))?,
            );
            payload.extend_from_slice(data.as_slice());
        }
        Message::ModListRequest => {}
        Message::Leave => {}
        Message::PartAsk { epoch, player, seq } => {
            payload.push(*epoch);
            payload.push(*player);
            put_u16(&mut payload, *seq);
        }
        Message::PartHave {
            epoch,
            player,
            seq,
            closed,
        } => {
            payload.push(*epoch);
            payload.push(*player);
            put_u16(&mut payload, *seq);
            payload.push(u8::from(*closed));
        }
        Message::Part {
            epoch,
            player,
            seq,
            tick,
        } => {
            payload.push(*epoch);
            payload.push(*player);
            put_u16(&mut payload, *seq);
            put_u64(&mut payload, *tick);
        }
    }
    encode(message.kind(), &payload)
}

/// Decode one frame into its typed message. `Ok` only for a whole, well-formed frame of a
/// known kind; the reserved save-transfer kinds decode too (nothing sends them in v1).
pub fn decode(bytes: &[u8]) -> Result<Message, DecodeError> {
    if bytes.len() < 3 {
        return Err(DecodeError::TooShort);
    }
    let kind = bytes.first().copied().ok_or(DecodeError::TooShort)?;
    let len_field = bytes.get(1..3).ok_or(DecodeError::TooShort)?;
    let declared = usize::from(u16::from_le_bytes(
        len_field.try_into().map_err(|_| DecodeError::TooShort)?,
    ));
    if declared > MAX_PAYLOAD {
        return Err(DecodeError::TooLong);
    }
    if bytes.len() != 3 + declared {
        return Err(DecodeError::LengthMismatch);
    }
    let payload = bytes
        .get(3..3 + declared)
        .ok_or(DecodeError::LengthMismatch)?;
    let mut cur = Cursor {
        bytes: payload,
        pos: 0,
    };
    let message = match kind {
        KIND_DISCOVER => Message::Discover {
            magic: cur.u64()?,
            version: cur.u16()?,
            name: cur.text(KIND_DISCOVER, MAX_TEXT)?,
        },
        KIND_ANNOUNCE => {
            let magic = cur.u64()?;
            let version = cur.u16()?;
            let name = cur.text(KIND_ANNOUNCE, MAX_TEXT)?;
            let map_stem = cur.text(KIND_ANNOUNCE, MAX_TEXT)?;
            let seats_used = cur.u8()?;
            let seats_total = cur.u8()?;
            let count = cur.u8()? as usize;
            if count > MAX_SEATS {
                return Err(bad(kind, "player count"));
            }
            let mut players = Vec::with_capacity(count.min(MAX_SEATS));
            for _ in 0..count {
                players.push(cur.text(KIND_ANNOUNCE, MAX_TEXT)?);
            }
            let password = cur.u8()?;
            if password > 1 {
                return Err(bad(kind, "password flag"));
            }
            // Version 10's difficulty. A version-9 host's answer has no byte behind the password
            // flag; it is read as the engine's default (1, "normal"), so an older game on the LAN
            // is still listed rather than refused as a short datagram.
            let difficulty = if cur.rest().is_empty() {
                1
            } else {
                let d = cur.u8()?;
                if d > 3 {
                    return Err(bad(kind, "difficulty"));
                }
                d
            };
            Message::Announce {
                magic,
                version,
                name,
                map_stem,
                seats_used,
                seats_total,
                players,
                password: password == 1,
                difficulty,
            }
        }
        KIND_HELLO => Message::Hello {
            version: cur.u16()?,
            rules_hash: cur.u64()?,
            map_hash: cur.u64()?,
            seat_count: cur.u8()?,
            name: cur.text(kind, MAX_TEXT)?,
            nonce: cur.u64()?,
            password: cur.u64()?,
            // Version 6 (NET-01-01): the install's own file hashes.
            exe_hash: cur.u64()?,
            gamedata_hash: cur.u64()?,
            jobdata_hash: cur.u64()?,
            // Version 12 (MP-01-15): the sync-check setting and its steps.
            sync_check: cur.u8()?,
            sync_steps: cur.u8()?,
            // Version 13 (MODREPO-01-138): the mod-set identity and the join-anyway choice.
            mods_hash: cur.u64()?,
            mods_override: match cur.u8()? {
                0 => false,
                1 => true,
                _ => return Err(bad(kind, "mods override flag")),
            },
        },
        KIND_WELCOME => {
            let player = cur.u8()?;
            let count = cur.u8()? as usize;
            if count > MAX_SEATS {
                return Err(bad(kind, "seat count"));
            }
            let mut seats = Vec::with_capacity(count.min(MAX_SEATS));
            for _ in 0..count {
                let seat = SeatByte {
                    kind: cur.u8()?,
                    owner: cur.u8()?,
                    race: cur.u8()?,
                    team: cur.u8()?,
                };
                if seat.kind > 2 {
                    return Err(bad(kind, "seat kind"));
                }
                seats.push(seat);
            }
            Message::Welcome {
                player,
                seats,
                difficulty: cur.u8()?,
                seed: cur.u64()?,
                start_tick: cur.u64()?,
                session: cur.u64()?,
            }
        }
        KIND_REFUSED => {
            let reason = Refusal::from_u8(cur.u8()?).ok_or_else(|| bad(kind, "refusal code"))?;
            Message::Refused {
                reason,
                text: cur.text(kind, MAX_TEXT)?,
            }
        }
        KIND_LOBBY => Message::Lobby {
            version: cur.u32()?,
            setup: cur.rest().to_vec(),
        },
        KIND_CHAT => Message::Chat {
            player: cur.u8()?,
            to: cur.u8()?,
            text: cur.text(kind, MAX_TEXT)?,
        },
        KIND_START => Message::Start {
            seed: cur.u64()?,
            start_tick: cur.u64()?,
        },
        KIND_CMD => {
            let epoch = cur.u8()?;
            let tick = cur.u64()?;
            let player = cur.u8()?;
            let seq = cur.u16()?;
            let count = cur.u8()? as usize;
            if count > MAX_COMMANDS {
                return Err(bad(kind, "command count"));
            }
            let mut commands = Vec::with_capacity(count.min(MAX_COMMANDS));
            for _ in 0..count {
                commands.push(decode_command(&mut cur, kind)?);
            }
            Message::Cmd {
                epoch,
                tick,
                player,
                seq,
                commands,
            }
        }
        KIND_ACK => Message::Ack {
            epoch: cur.u8()?,
            player: cur.u8()?,
            seq: cur.u16()?,
            applied: cur.u64()?,
        },
        KIND_HASH => Message::Hash {
            epoch: cur.u8()?,
            tick: cur.u64()?,
            world: cur.u64()?,
            beside: cur.u64()?,
        },
        KIND_DESYNC => Message::Desync {
            epoch: cur.u8()?,
            tick: cur.u64()?,
            subsystem: cur.u8()?,
            expected: cur.u64()?,
            actual: cur.u64()?,
        },
        KIND_PING => Message::Ping { nonce: cur.u64()? },
        KIND_PONG => Message::Pong { nonce: cur.u64()? },
        KIND_SAVE_OFFER => {
            let epoch = cur.u8()?;
            let tick = cur.u64()?;
            let chunks = cur.u32()?;
            let size = cur.u32()?;
            let crc = cur.u32()?;
            Message::SaveOffer {
                epoch,
                tick,
                chunks,
                size,
                crc,
            }
        }
        KIND_SAVE_CHUNK => {
            let epoch = cur.u8()?;
            let index = cur.u32()?;
            let crc = cur.u32()?;
            let len = usize::from(cur.u16()?);
            if len > MAX_SAVE_CHUNK {
                return Err(bad(kind, "save chunk length"));
            }
            Message::SaveChunk {
                epoch,
                index,
                crc,
                data: cur.bytes(len)?.to_vec(),
            }
        }
        KIND_SAVE_ACK => Message::SaveAck {
            epoch: cur.u8()?,
            index: cur.u32()?,
        },
        KIND_RESUME => {
            let epoch = cur.u8()?;
            let go = cur.u8()?;
            if go > 1 {
                return Err(bad(kind, "resume flag"));
            }
            Message::Resume { epoch, go: go == 1 }
        }
        KIND_RELAY => {
            let to = cur.u8()?;
            let from = cur.u8()?;
            Message::Relay {
                to,
                from,
                frame: cur.rest().to_vec(),
            }
        }
        KIND_READY => {
            let player = cur.u8()?;
            let ready = cur.u8()?;
            if ready > 1 {
                return Err(bad(kind, "ready flag"));
            }
            Message::Ready {
                player,
                ready: ready == 1,
            }
        }
        KIND_TEAM => Message::Team {
            player: cur.u8()?,
            team: cur.u8()?,
        },
        KIND_RACE => Message::Race {
            player: cur.u8()?,
            race: cur.u8()?,
        },
        KIND_START_POINT => Message::StartPoint {
            player: cur.u8()?,
            start: cur.u8()?,
        },
        KIND_HERO => {
            let player = cur.u8()?;
            let index = cur.u16()?;
            let total = cur.u16()?;
            if usize::from(total) > MAX_HERO_CHUNKS || index >= total {
                return Err(bad(kind, "hero chunk index"));
            }
            let len = usize::from(cur.u16()?);
            if len > MAX_HERO_CHUNK {
                return Err(bad(kind, "hero chunk length"));
            }
            Message::Hero {
                player,
                index,
                total,
                data: cur.bytes(len)?.to_vec(),
            }
        }
        KIND_MODLIST => {
            let list = decode_modlist_body(&mut cur, kind)?;
            if !cur.rest().is_empty() {
                return Err(DecodeError::LengthMismatch);
            }
            Message::ModList {
                set_hash: list.set_hash,
                entries: list.entries,
            }
        }
        KIND_MODLIST_CHUNK => {
            let index = cur.u16()?;
            let last = cur.u8()?;
            if last > 1 {
                return Err(bad(kind, "mod list last flag"));
            }
            let crc = cur.u32()?;
            let len = usize::from(cur.u16()?);
            if len > MAX_SAVE_CHUNK {
                return Err(bad(kind, "mod list chunk length"));
            }
            let data = cur.bytes(len)?.to_vec();
            if !cur.rest().is_empty() {
                return Err(DecodeError::LengthMismatch);
            }
            Message::ModListChunk {
                index,
                last: last == 1,
                crc,
                data,
            }
        }
        KIND_MODLIST_REQUEST => {
            if !cur.rest().is_empty() {
                return Err(DecodeError::LengthMismatch);
            }
            Message::ModListRequest
        }
        KIND_LEAVE => {
            if !cur.rest().is_empty() {
                return Err(DecodeError::LengthMismatch);
            }
            Message::Leave
        }
        KIND_PART_ASK => Message::PartAsk {
            epoch: cur.u8()?,
            player: cur.u8()?,
            seq: cur.u16()?,
        },
        KIND_PART_HAVE => {
            let (epoch, player, seq) = (cur.u8()?, cur.u8()?, cur.u16()?);
            let closed = cur.u8()?;
            if closed > 1 {
                return Err(bad(kind, "closed flag"));
            }
            Message::PartHave {
                epoch,
                player,
                seq,
                closed: closed == 1,
            }
        }
        KIND_PART => Message::Part {
            epoch: cur.u8()?,
            player: cur.u8()?,
            seq: cur.u16()?,
            tick: cur.u64()?,
        },
        other => return Err(DecodeError::UnknownKind(other)),
    };
    Ok(message)
}

fn limit(what: &str) -> Error {
    Error::new(ErrorKind::Limit).context(format!("{what} is over the datagram's bounds"))
}

// ---------------------------------------------------------------- the mod list codec

fn put_text16(out: &mut Vec<u8>, text: &str, max: usize, what: &str) -> Result<(), Error> {
    let len = text.len();
    let len16 = u16::try_from(len)
        .ok()
        .filter(|_| len >= 1 && len <= max)
        .ok_or_else(|| limit(what))?;
    out.extend_from_slice(&len16.to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

/// A plain id as MODREPO-01-35 defines it (here without the sf-mod dependency: 1..=64 bytes of
/// ASCII letters, digits, `_`, `-`, `.`, not starting with a dot).
fn plain_id_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_MOD_ID
        && !text.starts_with('.')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn plain_repo_id_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_REPO_ID
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// A `ModVersion`: 1..=4 dot-separated decimal parts, each a u32, the whole 1..=32 bytes.
fn version_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_MOD_VERSION {
        return false;
    }
    let parts: Vec<&str> = text.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return false;
    }
    parts
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u32>().is_ok())
}

fn lower_hex_ok(text: &str, max: usize) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= max
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn https_url_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_REPO_URL {
        return false;
    }
    let Some(rest) = text.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
        && !host.contains('@')
        && !text.contains('#')
        && !bytes.iter().any(|b| *b <= 0x20 || *b == 0x7f)
}

/// A session layer's file or folder name as the filesystem gives it: any printable UTF-8 text
/// (blanks, umlauts, `#` too), no control characters, at most [`MAX_SESSION_ID`] bytes.
fn session_name_ok(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// A mod list id: a plain id, or a session layer's (`overhaul:<id>#<pak>`,
/// `campaign:<folder>#<name>`). The prefix and an overhaul's manifest id are plain; the file and
/// folder names after them are whatever the filesystem holds, in [`MAX_SESSION_ID`] bytes.
fn modlist_id_ok(text: &str) -> bool {
    if text.len() > MAX_SESSION_ID {
        return false;
    }
    if let Some(rest) = text.strip_prefix("overhaul:") {
        return match rest.split_once('#') {
            Some((id, pak)) => plain_id_ok(id) && session_name_ok(pak),
            None => plain_id_ok(rest),
        };
    }
    match text.strip_prefix("campaign:") {
        Some(rest) => session_name_ok(rest),
        None => plain_id_ok(text),
    }
}

/// The option keys are plain and ascending, so none is listed twice and one set has one form.
fn modlist_options_ok(options: &[(String, i32)]) -> bool {
    options.len() <= MAX_MODLIST_OPTIONS
        && options.iter().all(|(key, _)| plain_id_ok(key))
        && options
            .iter()
            .zip(options.iter().skip(1))
            .all(|(a, b)| a.0 < b.0)
}

fn check_modlist_entry(entry: &ModListEntry) -> Result<(), String> {
    if !modlist_options_ok(&entry.options) {
        return Err(format!("mod list options of {:?} are not valid", entry.id));
    }
    if !modlist_id_ok(&entry.id) {
        return Err(format!("mod list id {:?} is not a plain id", entry.id));
    }
    if !version_ok(&entry.version) {
        return Err(format!(
            "mod list version {:?} does not parse",
            entry.version
        ));
    }
    if let Some(repo) = &entry.repo {
        if !plain_repo_id_ok(&repo.id) {
            return Err(format!("mod list repo id {:?} is not plain", repo.id));
        }
        if !lower_hex_ok(&repo.root_fingerprint, MAX_REPO_FINGERPRINT) {
            return Err("mod list repo fingerprint is not lower-case hex".to_string());
        }
        if !https_url_ok(&repo.url) {
            return Err("mod list repo url is not an https URL".to_string());
        }
    }
    Ok(())
}

fn encode_modlist_body(
    out: &mut Vec<u8>,
    set_hash: u64,
    entries: &[ModListEntry],
) -> Result<(), Error> {
    if entries.len() > MAX_MODLIST_ENTRIES {
        return Err(limit("mod list entry count"));
    }
    put_u64(out, set_hash);
    put_u16(
        out,
        u16::try_from(entries.len()).map_err(|_| limit("mod list entry count"))?,
    );
    for entry in entries {
        check_modlist_entry(entry).map_err(|e| Error::new(ErrorKind::Limit).context(e))?;
        put_text16(out, &entry.id, MAX_SESSION_ID, "mod list id")?;
        put_text16(out, &entry.version, MAX_MOD_VERSION, "mod list version")?;
        put_u64(out, entry.mod_hash);
        match entry.sha256 {
            Some(sha) => {
                out.push(1);
                out.extend_from_slice(&sha);
            }
            None => out.push(0),
        }
        match &entry.repo {
            Some(repo) => {
                out.push(1);
                put_text16(out, &repo.id, MAX_REPO_ID, "mod list repo id")?;
                put_text16(
                    out,
                    &repo.root_fingerprint,
                    MAX_REPO_FINGERPRINT,
                    "mod list repo fingerprint",
                )?;
                put_text16(out, &repo.url, MAX_REPO_URL, "mod list repo url")?;
            }
            None => out.push(0),
        }
        out.push(u8::from(entry.inert));
        out.push(u8::try_from(entry.options.len()).map_err(|_| limit("mod list options"))?);
        for (key, value) in &entry.options {
            put_text16(out, key, MAX_MOD_ID, "mod list option")?;
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    Ok(())
}

fn text16(
    cur: &mut Cursor<'_>,
    kind: u8,
    max: usize,
    what: &'static str,
) -> Result<String, DecodeError> {
    let len = usize::from(cur.u16()?);
    if len == 0 || len > max {
        return Err(bad(kind, what));
    }
    let raw = cur.bytes(len)?;
    String::from_utf8(raw.to_vec()).map_err(|_| DecodeError::Text { kind })
}

fn decode_modlist_body(cur: &mut Cursor<'_>, kind: u8) -> Result<ModListData, DecodeError> {
    let set_hash = cur.u64()?;
    let count = usize::from(cur.u16()?);
    if count > MAX_MODLIST_ENTRIES {
        return Err(bad(kind, "mod list entry count"));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let id = text16(cur, kind, MAX_SESSION_ID, "mod list id")?;
        if !modlist_id_ok(&id) {
            return Err(bad(kind, "mod list id"));
        }
        let version = text16(cur, kind, MAX_MOD_VERSION, "mod list version")?;
        if !version_ok(&version) {
            return Err(bad(kind, "mod list version"));
        }
        let mod_hash = cur.u64()?;
        let has_sha = cur.u8()?;
        let sha256 = match has_sha {
            0 => None,
            1 => {
                let raw = cur.bytes(32)?;
                let mut sha = [0u8; 32];
                if raw.len() != 32 {
                    return Err(bad(kind, "mod list sha256"));
                }
                sha.copy_from_slice(raw);
                Some(sha)
            }
            _ => return Err(bad(kind, "mod list sha256 flag")),
        };
        let has_repo = cur.u8()?;
        let repo = match has_repo {
            0 => None,
            1 => {
                let rid = text16(cur, kind, MAX_REPO_ID, "mod list repo id")?;
                if !plain_repo_id_ok(&rid) {
                    return Err(bad(kind, "mod list repo id"));
                }
                let fp = text16(cur, kind, MAX_REPO_FINGERPRINT, "mod list repo fingerprint")?;
                if !lower_hex_ok(&fp, MAX_REPO_FINGERPRINT) {
                    return Err(bad(kind, "mod list repo fingerprint"));
                }
                let url = text16(cur, kind, MAX_REPO_URL, "mod list repo url")?;
                if !https_url_ok(&url) {
                    return Err(bad(kind, "mod list repo url"));
                }
                Some(ModListRepo {
                    id: rid,
                    root_fingerprint: fp,
                    url,
                })
            }
            _ => return Err(bad(kind, "mod list repo flag")),
        };
        let inert = match cur.u8()? {
            0 => false,
            1 => true,
            _ => return Err(bad(kind, "mod list inert flag")),
        };
        let listed = usize::from(cur.u8()?);
        if listed > MAX_MODLIST_OPTIONS {
            return Err(bad(kind, "mod list option count"));
        }
        let mut options = Vec::with_capacity(listed);
        for _ in 0..listed {
            let key = text16(cur, kind, MAX_MOD_ID, "mod list option")?;
            options.push((key, i32::from_le_bytes(cur.u32()?.to_le_bytes())));
        }
        if !modlist_options_ok(&options) {
            return Err(bad(kind, "mod list option"));
        }
        entries.push(ModListEntry {
            id,
            version,
            mod_hash,
            sha256,
            repo,
            inert,
            options,
        });
    }
    Ok(ModListData { set_hash, entries })
}

/// Decode a mod list body (the payload of a whole `ModList` or the concatenated chunks).
/// Public so the chunk assembler and tests decode both paths through one bounded reader.
pub fn decode_modlist_payload(bytes: &[u8]) -> Result<ModListData, DecodeError> {
    if bytes.len() > MAX_MODLIST_BYTES {
        return Err(DecodeError::TooLong);
    }
    let mut cur = Cursor { bytes, pos: 0 };
    let list = decode_modlist_body(&mut cur, KIND_MODLIST)?;
    if !cur.rest().is_empty() {
        return Err(DecodeError::LengthMismatch);
    }
    Ok(list)
}

/// Whether `list` obeys the `ModList` bounds (MODREPO-01-140); shared by the client and tests.
pub fn validate_modlist(list: &ModListData) -> Result<(), String> {
    if list.entries.len() > MAX_MODLIST_ENTRIES {
        return Err(format!(
            "the mod list has {} entries; the maximum is {MAX_MODLIST_ENTRIES}",
            list.entries.len()
        ));
    }
    for entry in &list.entries {
        check_modlist_entry(entry)?;
    }
    Ok(())
}

/// Encode a mod list as frames: one whole `ModList` frame when its payload fits a datagram,
/// else [`Message::ModListChunk`] frames of at most [`MAX_SAVE_CHUNK`] bytes (MODREPO-01-140).
pub fn encode_modlist_frames(list: &ModListData) -> Result<Vec<Vec<u8>>, Error> {
    let mut body = Vec::new();
    encode_modlist_body(&mut body, list.set_hash, &list.entries)?;
    if body.len() > MAX_MODLIST_BYTES {
        return Err(limit("mod list size"));
    }
    if body.len() <= MAX_PAYLOAD {
        return Ok(vec![encode(KIND_MODLIST, &body)?]);
    }
    let n = body.len().div_ceil(MAX_SAVE_CHUNK);
    if n > MAX_MODLIST_CHUNKS || n > usize::from(u16::MAX) {
        return Err(limit("mod list chunks"));
    }
    let mut frames = Vec::with_capacity(n);
    for (i, data) in body.chunks(MAX_SAVE_CHUNK).enumerate() {
        let message = Message::ModListChunk {
            index: u16::try_from(i).map_err(|_| limit("mod list chunk index"))?,
            last: i + 1 == n,
            crc: crate::hero::crc32(data),
            data: data.to_vec(),
        };
        frames.push(encode_message(&message)?);
    }
    Ok(frames)
}

/// Reassembles the host's `ModList` from a whole message or its chunks under the bounds of
/// MODREPO-01-140. A bad chunk or list is refused without panicking or allocating by a count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModListAssembly {
    chunks: std::collections::BTreeMap<u16, Vec<u8>>,
    last_index: Option<u16>,
    bytes: usize,
}

impl ModListAssembly {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.chunks.clear();
        self.last_index = None;
        self.bytes = 0;
    }

    /// Feed one message; the whole list once every chunk arrived (`Ok(None)` while more wait).
    pub fn push(&mut self, message: &Message) -> Result<Option<ModListData>, String> {
        match message {
            Message::ModList { set_hash, entries } => {
                self.reset();
                let list = ModListData {
                    set_hash: *set_hash,
                    entries: entries.clone(),
                };
                validate_modlist(&list)?;
                Ok(Some(list))
            }
            Message::ModListChunk {
                index,
                last,
                crc,
                data,
            } => {
                let idx = usize::from(*index);
                if idx >= MAX_MODLIST_CHUNKS {
                    return Err("the mod list chunk index is out of range".to_string());
                }
                if data.len() > MAX_SAVE_CHUNK {
                    return Err("the mod list chunk is over 1024 bytes".to_string());
                }
                if !data.is_empty() && crate::hero::crc32(data) != *crc {
                    return Err("the mod list chunk failed its CRC".to_string());
                }
                if *last {
                    match self.last_index {
                        Some(prev) if prev != *index => {
                            return Err("two mod list chunks claim to be the last".to_string());
                        }
                        Some(_) => {}
                        None => self.last_index = Some(*index),
                    }
                }
                if let Some(last) = self.last_index {
                    if *index > last {
                        return Err("a mod list chunk is past the last chunk".to_string());
                    }
                }
                if let Some(prev) = self.chunks.get(index) {
                    if prev.as_slice() != data.as_slice() {
                        return Err("two different mod list chunks share an index".to_string());
                    }
                } else {
                    self.bytes = self.bytes.saturating_add(data.len());
                    if self.bytes > MAX_MODLIST_BYTES {
                        return Err("the mod list is over the 1 MiB bound".to_string());
                    }
                    self.chunks.insert(*index, data.clone());
                }
                let Some(last_index) = self.last_index else {
                    return Ok(None);
                };
                let needed = usize::from(last_index) + 1;
                if self.chunks.len() != needed {
                    return Ok(None);
                }
                let mut whole = Vec::with_capacity(self.bytes);
                for i in 0..needed {
                    let Some(chunk) = self
                        .chunks
                        .get(&u16::try_from(i).map_err(|_| "mod list chunk index".to_string())?)
                    else {
                        return Ok(None);
                    };
                    whole.extend_from_slice(chunk);
                }
                let list = decode_modlist_payload(&whole).map_err(|e| e.to_string())?;
                self.reset();
                Ok(Some(list))
            }
            _ => Ok(None),
        }
    }
}

fn bad(kind: u8, what: &'static str) -> DecodeError {
    DecodeError::BadField { kind, what }
}

// ---------------------------------------------------------------- the cursor

/// A bounds-checked reader over one payload. Every read is a `get` on the slice, so a short
/// payload is an error, never a panic or an allocation on a false length.
pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn u8(&mut self) -> Result<u8, DecodeError> {
        let b = self
            .bytes
            .get(self.pos)
            .copied()
            .ok_or(DecodeError::TooShort)?;
        self.pos += 1;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        let b = self
            .bytes
            .get(self.pos..self.pos + 2)
            .ok_or(DecodeError::TooShort)?;
        self.pos += 2;
        Ok(u16::from_le_bytes(
            b.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let b = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or(DecodeError::TooShort)?;
        self.pos += 4;
        Ok(u32::from_le_bytes(
            b.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let b = self
            .bytes
            .get(self.pos..self.pos + 8)
            .ok_or(DecodeError::TooShort)?;
        self.pos += 8;
        Ok(u64::from_le_bytes(
            b.try_into().map_err(|_| DecodeError::TooShort)?,
        ))
    }

    /// A byte string of `len` bytes, bounds-checked.
    fn bytes(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        let b = self
            .bytes
            .get(self.pos..self.pos + len)
            .ok_or(DecodeError::TooShort)?;
        self.pos += len;
        Ok(b)
    }

    /// A bounded UTF-8 text: `u8` length, then the bytes.
    fn text(&mut self, kind: u8, max: usize) -> Result<String, DecodeError> {
        let len = self.u8()? as usize;
        if len > max {
            return Err(bad(kind, "text length"));
        }
        let raw = self.bytes(len)?;
        String::from_utf8(raw.to_vec()).map_err(|_| DecodeError::Text { kind })
    }

    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.pos..).unwrap_or(&[])
    }
}

// (`text16` and the mod list codec live above the cursor's own helpers.)

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, text: &str) -> Result<(), Error> {
    let len = text.len();
    let byte = u8::try_from(len)
        .ok()
        .filter(|_| len <= MAX_TEXT)
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit).context(format!(
                "text of {len} bytes is over the {MAX_TEXT}-byte field bound"
            ))
        })?;
    out.push(byte);
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

// ---------------------------------------------------------------- the command codec

/// One `Command` as wire bytes: `u16` variant tag, then the variant's fields, each bounded.
/// The tags are declaration order, and both directions match exhaustively, so a new variant
/// is a compile error until its wire form exists.
pub fn encode_command(command: &Command, out: &mut Vec<u8>) {
    match command {
        Command::Issue {
            figure,
            order,
            mode,
        } => {
            put_u16(out, 1);
            put_u16(out, *figure);
            encode_order(order, out);
            out.push(*mode as u8 + 1);
        }
        Command::Walk { figure, to, run } => {
            put_u16(out, 2);
            put_u16(out, *figure);
            put_cell(out, to);
            out.push(u8::from(*run));
        }
        Command::GroupWalk { group, to, run } => {
            put_u16(out, 3);
            put_group(out, group);
            put_cell(out, to);
            out.push(u8::from(*run));
        }
        Command::QueueGroupWalk { group, to, run } => {
            put_u16(out, 4);
            put_group(out, group);
            put_cell(out, to);
            out.push(u8::from(*run));
        }
        Command::Stop { figure } => {
            put_u16(out, 5);
            put_u16(out, *figure);
        }
        Command::Follow { figure, master } => {
            put_u16(out, 6);
            put_u16(out, *figure);
            put_maybe_u16(out, *master);
        }
        Command::Hold { figure, hold } => {
            put_u16(out, 7);
            put_u16(out, *figure);
            out.push(u8::from(*hold));
        }
        Command::FollowerRole { figure, role } => {
            put_u16(out, 8);
            put_u16(out, *figure);
            out.push(match role {
                FollowerRole::Auto => 1,
                FollowerRole::Aggressive => 2,
                FollowerRole::Defensive => 3,
            });
        }
        Command::Formation { group, kind } => {
            put_u16(out, 9);
            put_group(out, group);
            out.push(*kind);
        }
        Command::Cast {
            caster,
            spell,
            target,
            queued,
        } => {
            put_u16(out, 10);
            put_u16(out, *caster);
            put_u16(out, *spell);
            encode_cast_target(target, out);
            out.push(u8::from(*queued));
        }
        Command::UsePortal { figure, portal } => {
            put_u16(out, 11);
            put_u16(out, *figure);
            put_u32(out, u32::try_from(*portal).unwrap_or(u32::MAX));
        }
        Command::Loot { figure, corpse } => {
            put_u16(out, 12);
            put_u16(out, *figure);
            put_u16(out, *corpse);
        }
        Command::LootNow { figure, corpse } => {
            put_u16(out, 13);
            put_u16(out, *figure);
            put_u16(out, *corpse);
        }
        Command::TalkObject { figure, object } => {
            put_u16(out, 14);
            put_u16(out, *figure);
            put_u16(out, *object);
        }
        Command::AttackMonument {
            figure,
            object,
            all,
        } => {
            put_u16(out, 15);
            put_u16(out, *figure);
            put_u16(out, *object);
            // Version 8: the monument order's attack-anything byte (RTS-01-122).
            out.push(u8::from(*all));
        }
        Command::Gather { figure, object } => {
            put_u16(out, 16);
            put_u16(out, *figure);
            put_u16(out, *object);
        }
        Command::GatherArea {
            figure,
            cell,
            resource,
        } => {
            put_u16(out, 17);
            put_u16(out, *figure);
            put_cell(out, cell);
            out.push(match resource {
                Resource::Tree => 1,
                Resource::Stone => 2,
                Resource::Iron => 3,
            });
        }
        Command::Employ { figure, building } => {
            put_u16(out, 18);
            put_u16(out, *figure);
            put_u16(out, *building);
        }
        Command::Build { workers, building } => {
            put_u16(out, 19);
            put_group(out, workers);
            put_u16(out, *building);
        }
        Command::ClaimMonument { player, object } => {
            put_u16(out, 20);
            put_u16(out, *player);
            put_u16(out, *object);
        }
        Command::ReleaseMonument { player, object } => {
            put_u16(out, 21);
            put_u16(out, *player);
            put_u16(out, *object);
        }
        Command::QueueProduction {
            player,
            monument,
            item,
        } => {
            put_u16(out, 22);
            put_u16(out, *player);
            put_u16(out, *monument);
            match item {
                ProductionItem::Worker => out.push(1),
                ProductionItem::Unit(unit) => {
                    out.push(2);
                    put_u16(out, *unit);
                }
                ProductionItem::Hero(slot) => {
                    out.push(3);
                    out.push(*slot);
                }
                // No command queues an avatar; a peer refuses the kind byte.
                ProductionItem::Avatar(_) => out.push(0),
            }
        }
        Command::SetRallyPoint {
            player,
            monument,
            cell,
        } => {
            put_u16(out, 23);
            put_u16(out, *player);
            put_u16(out, *monument);
            put_cell(out, cell);
        }
        Command::SetRallyFollow {
            player,
            monument,
            figure,
        } => {
            put_u16(out, 24);
            put_u16(out, *player);
            put_u16(out, *monument);
            put_u16(out, *figure);
        }
        Command::CancelProduction { player, monument } => {
            put_u16(out, 25);
            put_u16(out, *player);
            put_u16(out, *monument);
        }
        Command::SummonHero {
            player,
            monument,
            slot,
        } => {
            put_u16(out, 26);
            put_u16(out, *player);
            put_u16(out, *monument);
            out.push(*slot);
        }
        Command::ArmyLevel {
            player,
            side,
            level,
        } => {
            put_u16(out, 27);
            put_u16(out, *player);
            put_u32(out, u32::try_from(*side).unwrap_or(u32::MAX));
            out.push(*level);
        }
        Command::Upgrade {
            player,
            building,
            upgrade,
        } => {
            put_u16(out, 28);
            put_u16(out, *player);
            put_u16(out, *building);
            put_u16(out, *upgrade);
        }
        Command::Teleport { player, to } => {
            put_u16(out, 29);
            put_u16(out, *player);
            put_cell(out, to);
        }
        Command::RequestRespawn { player } => {
            put_u16(out, 30);
            put_u16(out, *player);
        }
        Command::SpawnBindstone { at } => {
            put_u16(out, 31);
            put_cell(out, at);
        }
        Command::Kill { figure, amount } => {
            put_u16(out, 32);
            put_u16(out, *figure);
            put_u16(out, *amount);
        }
        Command::RetargetWalk { figure, to } => {
            put_u16(out, 33);
            put_u16(out, *figure);
            put_cell(out, to);
        }
        Command::EquipWaitingHero {
            owner,
            place,
            slot,
            item,
        } => {
            put_u16(out, 34);
            put_u16(out, *owner);
            out.push(*place);
            out.push(*slot);
            put_u16(out, *item);
        }
        Command::UnequipWaitingHero { owner, place, slot } => {
            put_u16(out, 35);
            put_u16(out, *owner);
            out.push(*place);
            out.push(*slot);
        }
        Command::EquipCharacter {
            subject,
            slot,
            item,
        } => {
            put_u16(out, 36);
            put_u16(out, *subject);
            out.push(*slot);
            put_u16(out, *item);
        }
        Command::UnequipCharacter { subject, slot } => {
            put_u16(out, 37);
            put_u16(out, *subject);
            out.push(*slot);
        }
        Command::EquipAvatar {
            owner,
            hero,
            index,
            slot,
        } => {
            put_u16(out, 38);
            put_u16(out, *owner);
            put_u16(out, *hero);
            put_u16(out, *index);
            out.push(*slot);
        }
        Command::UnequipAvatar { owner, hero, slot } => {
            put_u16(out, 39);
            put_u16(out, *owner);
            put_u16(out, *hero);
            out.push(*slot);
        }
        Command::SpendStat { owner, stat } => {
            put_u16(out, 40);
            put_u16(out, *owner);
            out.push(*stat);
        }
        Command::SpendAbility { owner, slot } => {
            put_u16(out, 41);
            put_u16(out, *owner);
            put_u16(out, *slot);
        }
        Command::LowerStat { owner, stat } => {
            put_u16(out, 42);
            put_u16(out, *owner);
            out.push(*stat);
        }
        Command::LowerAbility { owner, slot } => {
            put_u16(out, 43);
            put_u16(out, *owner);
            put_u16(out, *slot);
        }
        Command::LearnAbility {
            owner,
            school,
            spec,
        } => {
            put_u16(out, 44);
            put_u16(out, *owner);
            out.push(*school);
            out.push(*spec);
        }
        Command::PlaceRune { owner, item, slot } => {
            put_u16(out, 45);
            put_u16(out, *owner);
            put_u16(out, *item);
            match slot {
                Some(sf_game::heroes::BoardSlot::Hero(i)) => {
                    out.push(1);
                    out.push(*i);
                }
                Some(sf_game::heroes::BoardSlot::Worker(i)) => {
                    out.push(2);
                    out.push(*i);
                }
                None => out.push(0),
            }
        }
        Command::TakeRune { owner, slot } => {
            put_u16(out, 46);
            put_u16(out, *owner);
            match slot {
                sf_game::heroes::BoardSlot::Hero(i) => {
                    out.push(1);
                    out.push(*i);
                }
                sf_game::heroes::BoardSlot::Worker(i) => {
                    out.push(2);
                    out.push(*i);
                }
            }
        }
        Command::LearnPlan { owner, item } => {
            put_u16(out, 47);
            put_u16(out, *owner);
            put_u16(out, *item);
        }
        Command::LearnSpell { owner, index } => {
            put_u16(out, 48);
            put_u16(out, *owner);
            put_u16(out, *index);
        }
        Command::MemoriseSpell {
            owner,
            hero,
            item,
            slot,
        } => {
            put_u16(out, 49);
            put_u16(out, *owner);
            put_u16(out, *hero);
            put_u16(out, *item);
            match slot {
                Some(s) => {
                    out.push(1);
                    out.push(*s);
                }
                None => out.push(0),
            }
        }
        Command::MoveMemory {
            owner,
            hero,
            from,
            to,
        } => {
            put_u16(out, 50);
            put_u16(out, *owner);
            put_u16(out, *hero);
            out.push(*from);
            out.push(*to);
        }
        Command::ForgetSpell { owner, hero, slot } => {
            put_u16(out, 51);
            put_u16(out, *owner);
            put_u16(out, *hero);
            out.push(*slot);
        }
        Command::SortInventory { owner, places } => {
            put_u16(out, 52);
            put_u16(out, *owner);
            let len = u8::try_from(places.len())
                .ok()
                .filter(|_| places.len() <= MAX_GROUP)
                .unwrap_or(u8::try_from(MAX_GROUP).unwrap_or(u8::MAX));
            out.push(len);
            for (page, slot) in places.iter().take(usize::from(len)) {
                out.push(*page);
                put_u16(out, *slot);
            }
        }
        Command::MoveInventoryItem { owner, index, slot } => {
            put_u16(out, 53);
            put_u16(out, *owner);
            put_u16(out, *index);
            put_u16(out, *slot);
        }
        Command::DestroyItem { owner, index } => {
            put_u16(out, 54);
            put_u16(out, *owner);
            put_u16(out, *index);
        }
        Command::TakeFromChest { hero, chest, pick } => {
            put_u16(out, 55);
            put_u16(out, *hero);
            put_u16(out, *chest);
            match pick {
                Some(p) => {
                    out.push(1);
                    out.push(*p);
                }
                None => out.push(0),
            }
        }
        Command::TakeLootItem {
            hero,
            corpse,
            index,
        } => {
            put_u16(out, 56);
            put_u16(out, *hero);
            put_u16(out, *corpse);
            put_u16(out, *index);
        }
        Command::TakeLoot { hero, corpse } => {
            put_u16(out, 57);
            put_u16(out, *hero);
            put_u16(out, *corpse);
        }
        Command::TradeBuy {
            hero,
            merchant,
            item,
            count,
        } => {
            put_u16(out, 58);
            put_u16(out, *hero);
            put_u16(out, *merchant);
            put_u16(out, *item);
            out.push(*count);
        }
        Command::TradeSell {
            hero,
            merchant,
            entry,
            count,
        } => {
            put_u16(out, 59);
            put_u16(out, *hero);
            put_u16(out, *merchant);
            put_u16(out, *entry);
            out.push(*count);
        }
        Command::RevealLootScrolls {
            owner,
            corpse,
            chest,
        } => {
            put_u16(out, 60);
            put_u16(out, *owner);
            match corpse {
                Some(c) => {
                    out.push(1);
                    put_u16(out, *c);
                }
                None => out.push(0),
            }
            match chest {
                Some(c) => {
                    out.push(1);
                    put_u16(out, *c);
                }
                None => out.push(0),
            }
        }
        Command::SetLootWindowMode { on } => {
            put_u16(out, 61);
            out.push(u8::from(*on));
        }
        Command::SetTalking { figure, on } => {
            put_u16(out, 62);
            put_u16(out, *figure);
            out.push(u8::from(*on));
        }
        Command::ClearDialogLatch { figure } => {
            put_u16(out, 63);
            put_u16(out, *figure);
        }
        Command::DestroyBuilding { player, building } => {
            put_u16(out, 64);
            put_u16(out, *player);
            put_u16(out, *building);
        }
        Command::PlaceBuilding {
            player,
            kind,
            cell,
            angle,
            ready,
            later,
            keep_selection,
        } => {
            put_u16(out, 65);
            put_u16(out, *player);
            out.push(*kind);
            put_cell(out, cell);
            put_u16(out, *angle);
            put_group(out, ready);
            put_group(out, later);
            out.push(u8::from(*keep_selection));
        }
        Command::SetOrderStagger { on } => {
            put_u16(out, 66);
            out.push(u8::from(*on));
        }
        Command::SetAutoAttack { avatar, hero } => {
            put_u16(out, 67);
            out.push(*avatar);
            out.push(*hero);
        }
        Command::SetAvatarChase { on } => {
            put_u16(out, 68);
            out.push(u8::from(*on));
        }
        Command::UnqueueWalk { figure, cell } => {
            put_u16(out, 69);
            put_u16(out, *figure);
            put_cell(out, cell);
        }
        Command::AutoSetPoints { owner, build } => {
            put_u16(out, 70);
            put_u16(out, *owner);
            out.push(*build);
        }
        Command::UnbindMonumentPlace { player, place } => {
            put_u16(out, 71);
            put_u16(out, *player);
            out.push(*place);
        }
        Command::DissolveFormation { group } => {
            put_u16(out, 72);
            put_group(out, group);
        }
        Command::GroupAttackMove { group, to } => {
            put_u16(out, 73);
            put_group(out, group);
            put_cell(out, to);
        }
        Command::SetFormationFight { on } => {
            put_u16(out, 74);
            out.push(u8::from(*on));
        }
        Command::BindStone { player, cell } => {
            put_u16(out, 75);
            put_u16(out, *player);
            put_cell(out, cell);
        }
    }
}

/// Decode one `Command` from `cur`. An unknown tag or an over-bound group is `BadField`.
pub(crate) fn decode_command(cur: &mut Cursor<'_>, kind: u8) -> Result<Command, DecodeError> {
    let tag = cur.u16()?;
    let command = match tag {
        1 => Command::Issue {
            figure: cur.u16()?,
            order: decode_order(cur, kind)?,
            mode: match cur.u8()? {
                1 => OrderMode::Now,
                2 => OrderMode::Queue,
                _ => return Err(bad(kind, "order mode")),
            },
        },
        2 => Command::Walk {
            figure: cur.u16()?,
            to: cell_of(cur)?,
            run: flag(cur.u8()?, kind)?,
        },
        3 => Command::GroupWalk {
            group: group_of(cur, kind)?,
            to: cell_of(cur)?,
            run: flag(cur.u8()?, kind)?,
        },
        4 => Command::QueueGroupWalk {
            group: group_of(cur, kind)?,
            to: cell_of(cur)?,
            run: flag(cur.u8()?, kind)?,
        },
        5 => Command::Stop { figure: cur.u16()? },
        6 => Command::Follow {
            figure: cur.u16()?,
            master: maybe_u16(cur, kind)?,
        },
        7 => Command::Hold {
            figure: cur.u16()?,
            hold: flag(cur.u8()?, kind)?,
        },
        8 => Command::FollowerRole {
            figure: cur.u16()?,
            role: match cur.u8()? {
                1 => FollowerRole::Auto,
                2 => FollowerRole::Aggressive,
                3 => FollowerRole::Defensive,
                _ => return Err(bad(kind, "follower role")),
            },
        },
        9 => Command::Formation {
            group: group_of(cur, kind)?,
            kind: cur.u8()?,
        },
        10 => Command::Cast {
            caster: cur.u16()?,
            spell: cur.u16()?,
            target: cast_target(cur, kind)?,
            queued: flag(cur.u8()?, kind)?,
        },
        11 => Command::UsePortal {
            figure: cur.u16()?,
            portal: usize::try_from(cur.u32()?).unwrap_or(usize::MAX),
        },
        12 => Command::Loot {
            figure: cur.u16()?,
            corpse: cur.u16()?,
        },
        13 => Command::LootNow {
            figure: cur.u16()?,
            corpse: cur.u16()?,
        },
        14 => Command::TalkObject {
            figure: cur.u16()?,
            object: cur.u16()?,
        },
        15 => Command::AttackMonument {
            figure: cur.u16()?,
            object: cur.u16()?,
            all: flag(cur.u8()?, kind)?,
        },
        16 => Command::Gather {
            figure: cur.u16()?,
            object: cur.u16()?,
        },
        17 => Command::GatherArea {
            figure: cur.u16()?,
            cell: cell_of(cur)?,
            resource: match cur.u8()? {
                1 => Resource::Tree,
                2 => Resource::Stone,
                3 => Resource::Iron,
                _ => return Err(bad(kind, "resource")),
            },
        },
        18 => Command::Employ {
            figure: cur.u16()?,
            building: cur.u16()?,
        },
        19 => Command::Build {
            workers: group_of(cur, kind)?,
            building: cur.u16()?,
        },
        20 => Command::ClaimMonument {
            player: cur.u16()?,
            object: cur.u16()?,
        },
        21 => Command::ReleaseMonument {
            player: cur.u16()?,
            object: cur.u16()?,
        },
        22 => Command::QueueProduction {
            player: cur.u16()?,
            monument: cur.u16()?,
            item: match cur.u8()? {
                1 => ProductionItem::Worker,
                2 => ProductionItem::Unit(cur.u16()?),
                3 => ProductionItem::Hero(cur.u8()?),
                _ => return Err(bad(kind, "production item")),
            },
        },
        23 => Command::SetRallyPoint {
            player: cur.u16()?,
            monument: cur.u16()?,
            cell: cell_of(cur)?,
        },
        24 => Command::SetRallyFollow {
            player: cur.u16()?,
            monument: cur.u16()?,
            figure: cur.u16()?,
        },
        25 => Command::CancelProduction {
            player: cur.u16()?,
            monument: cur.u16()?,
        },
        26 => Command::SummonHero {
            player: cur.u16()?,
            monument: cur.u16()?,
            slot: cur.u8()?,
        },
        27 => Command::ArmyLevel {
            player: cur.u16()?,
            side: usize::try_from(cur.u32()?).unwrap_or(usize::MAX),
            level: cur.u8()?,
        },
        28 => Command::Upgrade {
            player: cur.u16()?,
            building: cur.u16()?,
            upgrade: cur.u16()?,
        },
        29 => Command::Teleport {
            player: cur.u16()?,
            to: cell_of(cur)?,
        },
        30 => Command::RequestRespawn { player: cur.u16()? },
        31 => Command::SpawnBindstone { at: cell_of(cur)? },
        32 => Command::Kill {
            figure: cur.u16()?,
            amount: cur.u16()?,
        },
        33 => Command::RetargetWalk {
            figure: cur.u16()?,
            to: cell_of(cur)?,
        },
        34 => Command::EquipWaitingHero {
            owner: cur.u16()?,
            place: cur.u8()?,
            slot: cur.u8()?,
            item: cur.u16()?,
        },
        35 => Command::UnequipWaitingHero {
            owner: cur.u16()?,
            place: cur.u8()?,
            slot: cur.u8()?,
        },
        36 => Command::EquipCharacter {
            subject: cur.u16()?,
            slot: cur.u8()?,
            item: cur.u16()?,
        },
        37 => Command::UnequipCharacter {
            subject: cur.u16()?,
            slot: cur.u8()?,
        },
        38 => Command::EquipAvatar {
            owner: cur.u16()?,
            hero: cur.u16()?,
            index: cur.u16()?,
            slot: cur.u8()?,
        },
        39 => Command::UnequipAvatar {
            owner: cur.u16()?,
            hero: cur.u16()?,
            slot: cur.u8()?,
        },
        40 => Command::SpendStat {
            owner: cur.u16()?,
            stat: cur.u8()?,
        },
        41 => Command::SpendAbility {
            owner: cur.u16()?,
            slot: cur.u16()?,
        },
        42 => Command::LowerStat {
            owner: cur.u16()?,
            stat: cur.u8()?,
        },
        43 => Command::LowerAbility {
            owner: cur.u16()?,
            slot: cur.u16()?,
        },
        44 => Command::LearnAbility {
            owner: cur.u16()?,
            school: cur.u8()?,
            spec: cur.u8()?,
        },
        45 => Command::PlaceRune {
            owner: cur.u16()?,
            item: cur.u16()?,
            slot: board_slot_opt(cur, kind)?,
        },
        46 => Command::TakeRune {
            owner: cur.u16()?,
            slot: board_slot(cur, kind)?,
        },
        47 => Command::LearnPlan {
            owner: cur.u16()?,
            item: cur.u16()?,
        },
        48 => Command::LearnSpell {
            owner: cur.u16()?,
            index: cur.u16()?,
        },
        49 => Command::MemoriseSpell {
            owner: cur.u16()?,
            hero: cur.u16()?,
            item: cur.u16()?,
            slot: match cur.u8()? {
                0 => None,
                1 => Some(cur.u8()?),
                _ => return Err(bad(kind, "memory slot tag")),
            },
        },
        50 => Command::MoveMemory {
            owner: cur.u16()?,
            hero: cur.u16()?,
            from: cur.u8()?,
            to: cur.u8()?,
        },
        51 => Command::ForgetSpell {
            owner: cur.u16()?,
            hero: cur.u16()?,
            slot: cur.u8()?,
        },
        52 => Command::SortInventory {
            owner: cur.u16()?,
            places: {
                let len = cur.u8()? as usize;
                if len > MAX_GROUP {
                    return Err(bad(kind, "sort length"));
                }
                let mut places = Vec::with_capacity(len);
                for _ in 0..len {
                    let page = cur.u8()?;
                    let slot = cur.u16()?;
                    places.push((page, slot));
                }
                places
            },
        },
        53 => Command::MoveInventoryItem {
            owner: cur.u16()?,
            index: cur.u16()?,
            slot: cur.u16()?,
        },
        54 => Command::DestroyItem {
            owner: cur.u16()?,
            index: cur.u16()?,
        },
        55 => Command::TakeFromChest {
            hero: cur.u16()?,
            chest: cur.u16()?,
            pick: match cur.u8()? {
                0 => None,
                1 => Some(cur.u8()?),
                _ => return Err(bad(kind, "chest pick tag")),
            },
        },
        56 => Command::TakeLootItem {
            hero: cur.u16()?,
            corpse: cur.u16()?,
            index: cur.u16()?,
        },
        57 => Command::TakeLoot {
            hero: cur.u16()?,
            corpse: cur.u16()?,
        },
        58 => Command::TradeBuy {
            hero: cur.u16()?,
            merchant: cur.u16()?,
            item: cur.u16()?,
            count: cur.u8()?,
        },
        59 => Command::TradeSell {
            hero: cur.u16()?,
            merchant: cur.u16()?,
            entry: cur.u16()?,
            count: cur.u8()?,
        },
        60 => Command::RevealLootScrolls {
            owner: cur.u16()?,
            corpse: maybe_u16(cur, kind)?,
            chest: maybe_u16(cur, kind)?,
        },
        61 => Command::SetLootWindowMode {
            on: flag(cur.u8()?, kind)?,
        },
        62 => Command::SetTalking {
            figure: cur.u16()?,
            on: flag(cur.u8()?, kind)?,
        },
        63 => Command::ClearDialogLatch { figure: cur.u16()? },
        64 => Command::DestroyBuilding {
            player: cur.u16()?,
            building: cur.u16()?,
        },
        65 => Command::PlaceBuilding {
            player: cur.u16()?,
            kind: cur.u8()?,
            cell: cell_of(cur)?,
            angle: cur.u16()?,
            ready: group_of(cur, kind)?,
            later: group_of(cur, kind)?,
            keep_selection: flag(cur.u8()?, kind)?,
        },
        66 => Command::SetOrderStagger {
            on: flag(cur.u8()?, kind)?,
        },
        67 => Command::SetAutoAttack {
            avatar: cur.u8()?,
            hero: cur.u8()?,
        },
        68 => Command::SetAvatarChase {
            on: flag(cur.u8()?, kind)?,
        },
        69 => Command::UnqueueWalk {
            figure: cur.u16()?,
            cell: cell_of(cur)?,
        },
        70 => Command::AutoSetPoints {
            owner: cur.u16()?,
            build: cur.u8()?,
        },
        71 => Command::UnbindMonumentPlace {
            player: cur.u16()?,
            place: cur.u8()?,
        },
        72 => Command::DissolveFormation {
            group: group_of(cur, kind)?,
        },
        73 => Command::GroupAttackMove {
            group: group_of(cur, kind)?,
            to: cell_of(cur)?,
        },
        74 => Command::SetFormationFight {
            on: flag(cur.u8()?, kind)?,
        },
        75 => Command::BindStone {
            player: cur.u16()?,
            cell: cell_of(cur)?,
        },
        _ => return Err(bad(kind, "command tag")),
    };
    Ok(command)
}

fn encode_order(order: &Order, out: &mut Vec<u8>) {
    match order {
        Order::Walk { to, run } => {
            out.push(1);
            put_cell(out, to);
            out.push(u8::from(*run));
        }
        Order::Attack {
            target,
            all,
            forced,
        } => {
            out.push(2);
            put_u16(out, *target);
            out.push(u8::from(*all));
            out.push(u8::from(*forced));
        }
        Order::AttackBuilding { building, all } => {
            out.push(3);
            put_u16(out, *building);
            out.push(u8::from(*all));
        }
        Order::AttackMonument { object, all } => {
            out.push(4);
            put_u16(out, *object);
            // Version 8: the order's attack-anything byte, the same flag the figure arm carries.
            out.push(u8::from(*all));
        }
        Order::Talk { npc } => {
            out.push(5);
            put_u16(out, *npc);
        }
        Order::TalkObject { object } => {
            out.push(6);
            put_u16(out, *object);
        }
        Order::Cast { spell, target } => {
            out.push(7);
            put_u16(out, *spell);
            encode_cast_target(target, out);
        }
        Order::Stop => out.push(8),
        Order::AttackMove { to } => {
            out.push(9);
            put_cell(out, to);
        }
        Order::Patrol { to } => {
            out.push(10);
            put_cell(out, to);
        }
    }
}

fn decode_order(cur: &mut Cursor<'_>, kind: u8) -> Result<Order, DecodeError> {
    let tag = cur.u8()?;
    Ok(match tag {
        1 => Order::Walk {
            to: cell_of(cur)?,
            run: flag(cur.u8()?, kind)?,
        },
        2 => Order::Attack {
            target: cur.u16()?,
            all: flag(cur.u8()?, kind)?,
            forced: flag(cur.u8()?, kind)?,
        },
        3 => Order::AttackBuilding {
            building: cur.u16()?,
            all: flag(cur.u8()?, kind)?,
        },
        4 => Order::AttackMonument {
            object: cur.u16()?,
            all: flag(cur.u8()?, kind)?,
        },
        5 => Order::Talk { npc: cur.u16()? },
        6 => Order::TalkObject { object: cur.u16()? },
        7 => Order::Cast {
            spell: cur.u16()?,
            target: cast_target(cur, kind)?,
        },
        8 => Order::Stop,
        9 => Order::AttackMove { to: cell_of(cur)? },
        10 => Order::Patrol { to: cell_of(cur)? },
        _ => return Err(bad(kind, "order tag")),
    })
}

fn encode_cast_target(target: &CastTarget, out: &mut Vec<u8>) {
    match target {
        CastTarget::Figure(figure) => {
            out.push(1);
            put_u16(out, *figure);
        }
        CastTarget::Ground(cell) => {
            out.push(2);
            put_cell(out, cell);
        }
    }
}

fn cast_target(cur: &mut Cursor<'_>, kind: u8) -> Result<CastTarget, DecodeError> {
    Ok(match cur.u8()? {
        1 => CastTarget::Figure(cur.u16()?),
        2 => CastTarget::Ground(cell_of(cur)?),
        _ => return Err(bad(kind, "cast target")),
    })
}

fn put_cell(out: &mut Vec<u8>, cell: &sf_game::Cell) {
    put_u16(out, cell.x);
    put_u16(out, cell.y);
}

fn cell_of(cur: &mut Cursor<'_>) -> Result<sf_game::Cell, DecodeError> {
    let x = cur.u16()?;
    let y = cur.u16()?;
    Ok(sf_game::Cell::new(x, y))
}

fn put_group(out: &mut Vec<u8>, group: &[u16]) {
    let len = u8::try_from(group.len())
        .ok()
        .filter(|_| group.len() <= MAX_GROUP)
        .unwrap_or(u8::try_from(MAX_GROUP).unwrap_or(u8::MAX));
    out.push(len);
    for figure in group.iter().take(usize::from(len)) {
        put_u16(out, *figure);
    }
}

fn group_of(cur: &mut Cursor<'_>, kind: u8) -> Result<Vec<u16>, DecodeError> {
    let len = cur.u8()? as usize;
    if len > MAX_GROUP {
        return Err(bad(kind, "group length"));
    }
    let mut group = Vec::with_capacity(len);
    for _ in 0..len {
        group.push(cur.u16()?);
    }
    Ok(group)
}

fn put_maybe_u16(out: &mut Vec<u8>, value: Option<u16>) {
    match value {
        Some(v) => {
            out.push(1);
            put_u16(out, v);
        }
        None => out.push(0),
    }
}

fn maybe_u16(cur: &mut Cursor<'_>, kind: u8) -> Result<Option<u16>, DecodeError> {
    Ok(match cur.u8()? {
        0 => None,
        1 => Some(cur.u16()?),
        _ => return Err(bad(kind, "option tag")),
    })
}

fn board_slot(cur: &mut Cursor<'_>, kind: u8) -> Result<sf_game::heroes::BoardSlot, DecodeError> {
    Ok(match cur.u8()? {
        1 => sf_game::heroes::BoardSlot::Hero(cur.u8()?),
        2 => sf_game::heroes::BoardSlot::Worker(cur.u8()?),
        _ => return Err(bad(kind, "board slot tag")),
    })
}

fn board_slot_opt(
    cur: &mut Cursor<'_>,
    kind: u8,
) -> Result<Option<sf_game::heroes::BoardSlot>, DecodeError> {
    Ok(match cur.u8()? {
        0 => None,
        1 => Some(sf_game::heroes::BoardSlot::Hero(cur.u8()?)),
        2 => Some(sf_game::heroes::BoardSlot::Worker(cur.u8()?)),
        _ => return Err(bad(kind, "board slot tag")),
    })
}

fn flag(v: u8, kind: u8) -> Result<bool, DecodeError> {
    match v {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(bad(kind, "flag")),
    }
}

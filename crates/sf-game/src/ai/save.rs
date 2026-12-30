// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI in a save: chunk `0x31` v3 of the platform dump (SAVE-01-T7, AI-01-19).
//!
//! The engine's writer (0x006CE2D0) and loader (0x006CD870) keep, per clan, the goal number and
//! the goal's record (slot 2 / slot 3 of the goal), and per group its node state, its type, its
//! member count, the leader and the activity's record. They do **not** keep who is in a group:
//! after a load the engine puts each figure back by its clan byte and the group leader in its
//! record (0x006CD720 -> 0x00767F90 -> slot 6), and it keeps no clan 0 at all. A few things are
//! lost on the way: the idle counter and the stroll offset (those activities save nothing), the
//! goal's group size (`+0x30`, back to the ctor's 5) and each group's size (the record holds the
//! member count, which the loader takes as the size).
//!
//! [`AiImage`] is the chunk, field for field, so a payload decodes and encodes to the same bytes.
//! [`World::ai_image`] and [`World::load_ai`] map it to and from the world. So that a save this
//! crate writes reloads into the very same run, [`World::ai_save_payload`] appends what the
//! engine drops as a trailer the engine's loader never reaches (it reads its clan count and closes
//! the chunk): magic `OFAI`, then the members, sizes, counters and clan 0. A payload without the
//! trailer (a retail save) loads the engine's way.

use std::collections::{BTreeMap, BTreeSet};

use super::activities::{Activity, Lookout, Scout, ATTACK_RECORD};
use super::computers::{ComputerSeat, ComputerSeats, DEFAULT_LEVEL};
use super::goals::{GoalDetail, SCOUT_RADIUS};
use super::{valid, Area, Clan, ClanAttackRequest, GoalKind, Group, HomePoint, MAX_AI_CLAN};
use crate::figure::Cell;
use crate::savegame::SaveCodecError;
use crate::world::World;

/// The chunk id and the version written (the loader also takes 1 and 2, which this reader does
/// not).
pub const AI_CHUNK_ID: u16 = 0x31;
pub const AI_CHUNK_VERSION: u16 = 3;
/// The cells of a scout's visit grid in the record (16 x 16, x outer).
const SCOUT_CELLS: usize = 256;
/// The trailer's magic and version.
const TRAILER_MAGIC: &[u8; 4] = b"OFAI";
const TRAILER_VERSION: u16 = 1;
/// The AI players' economy section of the trailer (AI-01-26, AI-01-27): after the sight lists,
/// so a build that does not know it stops at the sight lists and an older trailer lacks it.
const ECONOMY_MAGIC: &[u8; 4] = b"OFEC";
/// Version 3 (ai-r38) is the computer seats: owner, race, seat and level. Versions 1 and 2 were
/// the retired interim economy (AI-01-26/-27: version 2 added the free-game flag and each
/// player's mode); they still load, each player becoming a computer seat of the default level.
/// Version 4 adds the free game's difficulty byte (RACE-01-18) after the session flag; a version 3
/// trailer loads at difficulty 0.
/// Version 5 (mp-v1) adds the players' team bytes after the seats (MP-02-01): owner, clan
/// pairs. Older trailers load every owner at its own number.
const ECONOMY_VERSION: u16 = 5;
/// Figure flag 0x20000 (record +20): such a figure is not put back into its clan after a load
/// (0x006CD720).
const NOT_REJOINED: u32 = 0x0002_0000;

/// The whole chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiImage {
    /// The scheduler's call counter (`CGdMain+0x0C` AI `+0x1C`, AI-01-02).
    pub counter: u8,
    /// Every clan entry but clan 0, in ascending id.
    pub clans: Vec<ClanImage>,
}

/// One clan entry: the id, the race byte of the clan map node, and the strategy's goal (`None`
/// when the entry has no strategy).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClanImage {
    pub id: u8,
    pub race: u8,
    pub goal: Option<GoalImage>,
}

/// A goal: its number and, for every goal but None (9), its record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalImage {
    pub kind: u32,
    pub body: Option<GoalBody>,
}

/// The record every goal shares (0x0076DB00): the pool id, the join counter, the first-trigger
/// flag, the goal's own words, then the groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalBody {
    pub pool: u8,
    pub joins: u8,
    pub initialized: u32,
    pub own: GoalOwn,
    pub groups: Vec<GroupImage>,
}

/// The words a goal kind saves between the shared head and the groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoalOwn {
    /// Default, Idle and Nomadic.
    Plain,
    /// Agressive (0x00772E90): `u8 +0xB8, u32 +0xBC`, the four done flags, the four quadrants,
    /// the scouts' start time and the last wave's time.
    Agressive(AgressiveImage),
    /// Defensive (0x00775980): `u8 +0xF4, u32 +0xF8, +0xFC, +0x100, u16 +0x106, +0x108`.
    Defensive(DefensiveImage),
    /// Script (0x007700E0): the pending flag and the queued `ClanAttack` requests.
    Script {
        pending: u32,
        queue: Vec<QueuedAttack>,
    },
}

/// The Defensive goal's own words (0x00775980).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DefensiveImage {
    pub byte: u8,
    pub last_staffing: u32,
    pub ready_since: u32,
    pub last_attack: u32,
    pub alarm_x: u16,
    pub alarm_y: u16,
}

/// The lookout's record (0x0077D7C3), 38 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookoutImage {
    pub returning: u32,
    pub post: (u16, u16),
    pub number: u8,
    pub reserved: u32,
    pub alarmed_wait: u32,
    pub waiting_since: u32,
    pub waiting: u32,
    pub walk: u32,
    pub enemy_at: (u16, u16),
    pub fight: u32,
    pub spread: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgressiveImage {
    pub byte: u8,
    pub word: u32,
    pub done: [u32; 4],
    /// `x0, y0, x1, y1` per quadrant.
    pub quadrants: [[u16; 4]; 4],
    pub scouts_since: u32,
    pub last_wave: u32,
}

/// A queued `ClanAttack` (12-byte vector entry, saved `u32 +8, u16 +0, u16 +2, u16 +4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedAttack {
    pub walk_mode: u32,
    pub number: u16,
    pub x: u16,
    pub y: u16,
}

/// A group: the node's state, the group's type and member count, then the group's record
/// (0x00779EC0: the leader's last result, the leader, the alarm word, the leader's cell and walk
/// speed, the activity number and the activity's record).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupImage {
    pub id: u8,
    pub status: u32,
    pub kind: u32,
    pub members: u8,
    pub result: u32,
    pub leader: u16,
    pub alarmed: u32,
    pub leader_cell: (u16, u16),
    pub leader_speed: u16,
    pub activity: ActivityImage,
}

/// An activity's number and record. None (0), Idle (1), StrollAlong (2) and Goto (6) save
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivityImage {
    Plain(u32),
    Attack([u8; ATTACK_RECORD]),
    Scout(Box<ScoutImage>),
    Lookout(LookoutImage),
}

/// The scout's record (0x0077C2B0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoutImage {
    pub quadrant: u32,
    /// `x0, y0, x1, y1`.
    pub area: [u16; 4],
    /// Going home (`+0x50`).
    pub returning: u32,
    /// Visit counts, `x * 16 + y`.
    pub counts: [u8; SCOUT_CELLS],
    pub radius: u8,
    pub alarmed_wait: u32,
    pub stage: u32,
    pub stage_since: u32,
    pub seed: u32,
}

// ---- the byte layer ----

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

fn short(what: &str) -> SaveCodecError {
    SaveCodecError(format!("AI chunk: {what} runs past the end"))
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], SaveCodecError> {
        let end = self.at.checked_add(n).ok_or_else(|| short(what))?;
        let s = self.bytes.get(self.at..end).ok_or_else(|| short(what))?;
        self.at = end;
        Ok(s)
    }
    fn array<const N: usize>(&mut self, what: &str) -> Result<[u8; N], SaveCodecError> {
        let s = self.take(N, what)?;
        let mut out = [0u8; N];
        out.copy_from_slice(s);
        Ok(out)
    }
    fn u8(&mut self, what: &str) -> Result<u8, SaveCodecError> {
        Ok(u8::from_le_bytes(self.array(what)?))
    }
    fn u16(&mut self, what: &str) -> Result<u16, SaveCodecError> {
        Ok(u16::from_le_bytes(self.array(what)?))
    }
    fn u32(&mut self, what: &str) -> Result<u32, SaveCodecError> {
        Ok(u32::from_le_bytes(self.array(what)?))
    }
    fn i32(&mut self, what: &str) -> Result<i32, SaveCodecError> {
        Ok(i32::from_le_bytes(self.array(what)?))
    }
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
}

fn bad(message: String) -> SaveCodecError {
    SaveCodecError(format!("AI chunk: {message}"))
}

impl AiImage {
    /// Decode a `0x31` v3 payload; the bytes after the last clan are returned beside it.
    pub fn decode(payload: &[u8]) -> Result<(AiImage, &[u8]), SaveCodecError> {
        let mut r = Reader {
            bytes: payload,
            at: 0,
        };
        // The loader skips a chunk with no bytes (SAVE-01-T3).
        if payload.is_empty() {
            return Ok((AiImage::default(), &[]));
        }
        let counter = r.u8("the counter")?;
        let n = r.u8("the clan count")?;
        let mut clans: Vec<ClanImage> = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            let c = read_clan(&mut r)?;
            if clans.iter().any(|o| o.id == c.id) {
                return Err(bad(format!("clan {} twice", c.id)));
            }
            clans.push(c);
        }
        Ok((AiImage { counter, clans }, r.rest()))
    }

    /// The payload, in the writer's order.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(self.counter).u8(self.clans.len().min(255) as u8);
        for c in self.clans.iter().take(255) {
            write_clan(&mut w, c);
        }
        w.0
    }
}

fn read_clan(r: &mut Reader<'_>) -> Result<ClanImage, SaveCodecError> {
    let id = r.u8("a clan id")?;
    let race = r.u8("a clan race")?;
    let has = r.u32("a strategy flag")?;
    let goal = match has {
        0 => None,
        1 => Some(read_goal(r, id)?),
        other => return Err(bad(format!("clan {id}: strategy flag {other}"))),
    };
    Ok(ClanImage { id, race, goal })
}

fn write_clan(w: &mut Writer, c: &ClanImage) {
    w.u8(c.id).u8(c.race);
    match &c.goal {
        None => {
            w.u32(0);
        }
        Some(g) => {
            w.u32(1);
            write_goal(w, g);
        }
    }
}

fn read_goal(r: &mut Reader<'_>, clan: u8) -> Result<GoalImage, SaveCodecError> {
    let kind = r.u32("a goal number")?;
    let body = match kind {
        9 => None,
        // The multiplayer goals (7 the aggressive, 8 the defensive one) inherit the campaign
        // goal's record: the MP class overrides its destructor, its script init and its
        // player-of-clan find only (0x00775AD0, AI-01-29), so the save/load slots and with them
        // the record's layout are the campaign goal's (0x0076DB00).
        0 | 1 | 3 | 4 | 5 | 6 | 7 | 8 => Some(read_body(r, kind)?),
        other => return Err(bad(format!("clan {clan}: goal {other} is not read"))),
    };
    Ok(GoalImage { kind, body })
}

fn write_goal(w: &mut Writer, g: &GoalImage) {
    w.u32(g.kind);
    if let Some(b) = &g.body {
        write_body(w, b);
    }
}

fn read_body(r: &mut Reader<'_>, kind: u32) -> Result<GoalBody, SaveCodecError> {
    let pool = r.u8("the pool id")?;
    let joins = r.u8("the join counter")?;
    let initialized = r.u32("the first-trigger flag")?;
    let own = match kind {
        4 | 7 => {
            let byte = r.u8("the Agressive words")?;
            let word = r.u32("the Agressive words")?;
            let mut done = [0u32; 4];
            for d in &mut done {
                *d = r.u32("the done flags")?;
            }
            let mut quadrants = [[0u16; 4]; 4];
            for q in &mut quadrants {
                for v in q.iter_mut() {
                    *v = r.u16("the quadrants")?;
                }
            }
            let scouts_since = r.u32("the scouts' time")?;
            let last_wave = r.u32("the last wave's time")?;
            GoalOwn::Agressive(AgressiveImage {
                byte,
                word,
                done,
                quadrants,
                scouts_since,
                last_wave,
            })
        }
        5 | 8 => GoalOwn::Defensive(DefensiveImage {
            byte: r.u8("the Defensive words")?,
            last_staffing: r.u32("the Defensive words")?,
            ready_since: r.u32("the Defensive words")?,
            last_attack: r.u32("the Defensive words")?,
            alarm_x: r.u16("the Defensive words")?,
            alarm_y: r.u16("the Defensive words")?,
        }),
        6 => {
            let pending = r.u32("the pending flag")?;
            let n = r.u32("the queue length")? as usize;
            if n > r.rest().len() / 10 {
                return Err(bad(format!("a queue of {n} requests")));
            }
            let mut queue = Vec::with_capacity(n);
            for _ in 0..n {
                queue.push(QueuedAttack {
                    walk_mode: r.u32("a queued request")?,
                    number: r.u16("a queued request")?,
                    x: r.u16("a queued request")?,
                    y: r.u16("a queued request")?,
                });
            }
            GoalOwn::Script { pending, queue }
        }
        _ => GoalOwn::Plain,
    };
    let n = r.u8("the group count")?;
    let mut groups: Vec<GroupImage> = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        let g = read_group(r)?;
        if groups.iter().any(|o| o.id == g.id) {
            return Err(bad(format!("group {} twice", g.id)));
        }
        groups.push(g);
    }
    Ok(GoalBody {
        pool,
        joins,
        initialized,
        own,
        groups,
    })
}

fn write_body(w: &mut Writer, b: &GoalBody) {
    w.u8(b.pool).u8(b.joins).u32(b.initialized);
    match &b.own {
        GoalOwn::Plain => {}
        GoalOwn::Agressive(a) => {
            w.u8(a.byte).u32(a.word);
            for d in a.done {
                w.u32(d);
            }
            for q in a.quadrants {
                for v in q {
                    w.u16(v);
                }
            }
            w.u32(a.scouts_since).u32(a.last_wave);
        }
        GoalOwn::Defensive(d) => {
            w.u8(d.byte)
                .u32(d.last_staffing)
                .u32(d.ready_since)
                .u32(d.last_attack)
                .u16(d.alarm_x)
                .u16(d.alarm_y);
        }
        GoalOwn::Script { pending, queue } => {
            w.u32(*pending).u32(queue.len() as u32);
            for q in queue {
                w.u32(q.walk_mode).u16(q.number).u16(q.x).u16(q.y);
            }
        }
    }
    w.u8(b.groups.len().min(255) as u8);
    for g in b.groups.iter().take(255) {
        write_group(w, g);
    }
}

fn read_group(r: &mut Reader<'_>) -> Result<GroupImage, SaveCodecError> {
    let id = r.u8("a group id")?;
    let status = r.u32("a group state")?;
    let kind = r.u32("a group type")?;
    let members = r.u8("a member count")?;
    let result = r.u32("a group result")?;
    let leader = r.u16("a group leader")?;
    let alarmed = r.u32("a group alarm")?;
    let leader_cell = (r.u16("a leader cell")?, r.u16("a leader cell")?);
    let leader_speed = r.u16("a leader speed")?;
    let number = r.u32("an activity number")?;
    let activity = match number {
        0 | 1 | 2 | 6 => ActivityImage::Plain(number),
        3 => ActivityImage::Attack(r.array("an Attack record")?),
        4 => {
            let quadrant = r.u32("a scout record")?;
            let mut area = [0u16; 4];
            for v in &mut area {
                *v = r.u16("a scout record")?;
            }
            let returning = r.u32("a scout record")?;
            let counts = r.array::<SCOUT_CELLS>("a scout record")?;
            ActivityImage::Scout(Box::new(ScoutImage {
                quadrant,
                area,
                returning,
                counts,
                radius: r.u8("a scout record")?,
                alarmed_wait: r.u32("a scout record")?,
                stage: r.u32("a scout record")?,
                stage_since: r.u32("a scout record")?,
                seed: r.u32("a scout record")?,
            }))
        }
        7 => ActivityImage::Lookout(LookoutImage {
            returning: r.u32("a Lookout record")?,
            post: (r.u16("a Lookout record")?, r.u16("a Lookout record")?),
            number: r.u8("a Lookout record")?,
            reserved: r.u32("a Lookout record")?,
            alarmed_wait: r.u32("a Lookout record")?,
            waiting_since: r.u32("a Lookout record")?,
            waiting: r.u32("a Lookout record")?,
            walk: r.u32("a Lookout record")?,
            enemy_at: (r.u16("a Lookout record")?, r.u16("a Lookout record")?),
            fight: r.u32("a Lookout record")?,
            spread: r.u8("a Lookout record")?,
        }),
        other => return Err(bad(format!("group {id}: activity {other}"))),
    };
    Ok(GroupImage {
        id,
        status,
        kind,
        members,
        result,
        leader,
        alarmed,
        leader_cell,
        leader_speed,
        activity,
    })
}

fn write_group(w: &mut Writer, g: &GroupImage) {
    w.u8(g.id)
        .u32(g.status)
        .u32(g.kind)
        .u8(g.members)
        .u32(g.result)
        .u16(g.leader)
        .u32(g.alarmed)
        .u16(g.leader_cell.0)
        .u16(g.leader_cell.1)
        .u16(g.leader_speed);
    match &g.activity {
        ActivityImage::Plain(n) => {
            w.u32(*n);
        }
        ActivityImage::Attack(raw) => {
            w.u32(3).bytes(raw);
        }
        ActivityImage::Scout(s) => {
            w.u32(4).u32(s.quadrant);
            for v in s.area {
                w.u16(v);
            }
            w.u32(s.returning)
                .bytes(&s.counts)
                .u8(s.radius)
                .u32(s.alarmed_wait)
                .u32(s.stage)
                .u32(s.stage_since)
                .u32(s.seed);
        }
        ActivityImage::Lookout(l) => {
            w.u32(7)
                .u32(l.returning)
                .u16(l.post.0)
                .u16(l.post.1)
                .u8(l.number)
                .u32(l.reserved)
                .u32(l.alarmed_wait)
                .u32(l.waiting_since)
                .u32(l.waiting)
                .u32(l.walk)
                .u16(l.enemy_at.0)
                .u16(l.enemy_at.1)
                .u32(l.fight)
                .u8(l.spread);
        }
    }
}

// ---- the world and the image ----

fn area_words(a: Area) -> [u16; 4] {
    [a.min.x, a.min.y, a.max.x, a.max.y]
}

fn area_of(w: [u16; 4]) -> Area {
    Area {
        min: Cell::new(w[0], w[1]),
        max: Cell::new(w[2], w[3]),
    }
}

fn word_at(raw: &[u8], at: usize) -> u32 {
    raw.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn put_word(raw: &mut [u8], at: usize, v: u32) {
    if let Some(b) = raw.get_mut(at..at + 4) {
        b.copy_from_slice(&v.to_le_bytes());
    }
}

fn half_at(raw: &[u8], at: usize) -> u16 {
    raw.get(at..at + 2)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u16::from_le_bytes)
}

fn put_half(raw: &mut [u8], at: usize, v: u16) {
    if let Some(b) = raw.get_mut(at..at + 2) {
        b.copy_from_slice(&v.to_le_bytes());
    }
}

/// The Attack record's fields: the enemy byte at 0, the pre-set point dwords at 4 and 8 (the
/// last argument of 0x0077B150, AI-01-52), the area at 16.
const ATTACK_TARGET_X: usize = 4;
const ATTACK_TARGET_Y: usize = 8;
const ATTACK_AREA: usize = 16;

fn activity_image(a: &Activity) -> ActivityImage {
    match a {
        Activity::None => ActivityImage::Plain(0),
        Activity::Idle { .. } => ActivityImage::Plain(1),
        Activity::Stroll { .. } => ActivityImage::Plain(2),
        Activity::Goto { .. } => ActivityImage::Plain(6),
        Activity::Attack {
            enemy,
            area,
            preset,
            record,
        } => {
            let mut raw = *record;
            if let Some(b) = raw.first_mut() {
                *b = *enemy;
            }
            put_word(&mut raw, ATTACK_TARGET_X, u32::from(preset.x));
            put_word(&mut raw, ATTACK_TARGET_Y, u32::from(preset.y));
            for (i, v) in area_words(*area).into_iter().enumerate() {
                put_half(&mut raw, ATTACK_AREA + 2 * i, v);
            }
            ActivityImage::Attack(raw)
        }
        Activity::Scout(s) => {
            let mut counts = [0u8; SCOUT_CELLS];
            for (cx, column) in s.counts.iter().enumerate() {
                for (cy, c) in column.iter().enumerate() {
                    if let Some(slot) = counts.get_mut(cx * 16 + cy) {
                        *slot = *c;
                    }
                }
            }
            ActivityImage::Scout(Box::new(ScoutImage {
                quadrant: u32::from(s.quadrant),
                area: area_words(s.area),
                returning: u32::from(s.returning),
                counts,
                radius: SCOUT_RADIUS,
                alarmed_wait: s.alarmed_wait,
                stage: u32::from(s.stage),
                stage_since: s.stage_since as u32,
                seed: s.seed,
            }))
        }
        Activity::Lookout(l) => ActivityImage::Lookout(LookoutImage {
            returning: u32::from(l.returning),
            post: (l.post.x, l.post.y),
            number: l.number,
            reserved: l.reserved,
            alarmed_wait: l.alarmed_wait,
            waiting_since: l.waiting_since as u32,
            waiting: u32::from(l.waiting),
            walk: u32::from(l.walk),
            enemy_at: (l.enemy_at.x, l.enemy_at.y),
            fight: l.fight as u32,
            spread: l.spread,
        }),
    }
}

/// The activity a record makes; `world_rng` is the clan's `Random` (a scout reads it from its
/// strategy).
fn activity_of(a: &ActivityImage, world_rng: bool) -> Activity {
    match a {
        ActivityImage::Plain(1) => Activity::idle(),
        ActivityImage::Plain(2) => Activity::stroll(),
        ActivityImage::Plain(6) => Activity::goto(Cell::default()),
        ActivityImage::Plain(_) => Activity::None,
        ActivityImage::Attack(raw) => {
            let mut area = [0u16; 4];
            for (i, v) in area.iter_mut().enumerate() {
                *v = half_at(raw, ATTACK_AREA + 2 * i);
            }
            Activity::Attack {
                enemy: raw.first().copied().unwrap_or(0),
                area: area_of(area),
                preset: Cell::new(
                    word_at(raw, ATTACK_TARGET_X) as u16,
                    word_at(raw, ATTACK_TARGET_Y) as u16,
                ),
                record: *raw,
            }
        }
        ActivityImage::Scout(s) => {
            let mut counts = [[0u8; 16]; 16];
            for (cx, column) in counts.iter_mut().enumerate() {
                for (cy, c) in column.iter_mut().enumerate() {
                    *c = s.counts.get(cx * 16 + cy).copied().unwrap_or(0);
                }
            }
            Activity::Scout(Box::new(Scout {
                quadrant: s.quadrant.min(255) as u8,
                area: area_of(s.area),
                counts,
                alarmed_wait: s.alarmed_wait,
                stage: s.stage.min(255) as u8,
                stage_since: u64::from(s.stage_since),
                returning: s.returning != 0,
                seed: s.seed,
                world_rng,
            }))
        }
        ActivityImage::Lookout(l) => Activity::Lookout(Box::new(Lookout {
            post: Cell::new(l.post.0, l.post.1),
            number: l.number,
            reserved: l.reserved,
            alarmed_wait: l.alarmed_wait,
            waiting_since: u64::from(l.waiting_since),
            waiting: l.waiting != 0,
            walk: l.walk != 0,
            enemy_at: Cell::new(l.enemy_at.0, l.enemy_at.1),
            fight: l.fight as i32,
            spread: l.spread,
            returning: l.returning != 0,
        })),
    }
}

fn goal_image(goal: &super::Goal) -> GoalImage {
    let kind = goal.kind.number();
    if goal.kind == GoalKind::None {
        return GoalImage { kind, body: None };
    }
    let own = match (&goal.detail, goal.kind) {
        (GoalDetail::Defensive(d), _) => GoalOwn::Defensive(DefensiveImage {
            byte: d.saved_byte,
            last_staffing: d.last_staffing as u32,
            ready_since: d.ready_since as u32,
            last_attack: d.last_attack as u32,
            alarm_x: d.alarm_at.x,
            alarm_y: d.alarm_at.y,
        }),
        (GoalDetail::Agressive(a), _) => {
            let mut quadrants = [[0u16; 4]; 4];
            for (q, area) in quadrants.iter_mut().zip(a.quadrants) {
                *q = area_words(area);
            }
            GoalOwn::Agressive(AgressiveImage {
                byte: a.saved_byte,
                word: a.saved_word,
                done: a.done.map(u32::from),
                quadrants,
                scouts_since: a.scouts_since as u32,
                last_wave: a.last_wave as u32,
            })
        }
        (GoalDetail::Script(s), _) => GoalOwn::Script {
            pending: u32::from(s.pending),
            queue: s
                .queue
                .iter()
                .map(|q| QueuedAttack {
                    walk_mode: u32::from(q.run),
                    number: q.number,
                    x: q.target.x,
                    y: q.target.y,
                })
                .collect(),
        },
        // A multiplayer goal made without a detail (a goal built before AI-01-36 never has one
        // now) writes the campaign record's empty words.
        (GoalDetail::Plain, GoalKind::AgressiveMp) => GoalOwn::Agressive(AgressiveImage::default()),
        (GoalDetail::Plain, GoalKind::DefensiveMp) => GoalOwn::Defensive(DefensiveImage::default()),
        _ => GoalOwn::Plain,
    };
    let groups = goal
        .groups
        .iter()
        .map(|(&id, g)| GroupImage {
            id,
            status: u32::from(g.status),
            kind: u32::from(g.kind),
            members: g.members.len().min(255) as u8,
            result: u32::from(g.result),
            leader: g.leader,
            alarmed: u32::from(g.alarmed),
            leader_cell: (g.leader_cell.x, g.leader_cell.y),
            leader_speed: g.leader_speed,
            activity: activity_image(&g.activity),
        })
        .collect();
    GoalImage {
        kind,
        body: Some(GoalBody {
            pool: goal.pool,
            joins: goal.joins,
            initialized: u32::from(goal.initialized),
            own,
            groups,
        }),
    }
}

fn clan_image(id: u8, clan: &Clan) -> ClanImage {
    ClanImage {
        id,
        race: clan.race,
        goal: Some(goal_image(&clan.goal)),
    }
}

/// The scheduler's counter after the AI call of `tick`: the pass of ticks 11, 21, ... resets it
/// and every call counts it up (0x006CE640), so it is `1` after a pass tick and `10` before one.
fn scheduler_counter(tick: u64) -> u8 {
    if tick == 0 {
        0
    } else {
        ((tick + 9) % 10 + 1) as u8
    }
}

impl World {
    /// The AI's state as the engine saves it.
    pub fn ai_image(&self) -> AiImage {
        let mut ids: BTreeSet<u8> = self.ai.clans.keys().copied().collect();
        ids.extend(self.ai.vacant.keys().copied());
        let clans = ids
            .into_iter()
            .filter(|&id| id != 0)
            .filter_map(|id| match self.ai.clans.get(&id) {
                Some(c) => Some(clan_image(id, c)),
                None => self.ai.vacant.get(&id).map(|&race| ClanImage {
                    id,
                    race,
                    goal: None,
                }),
            })
            .collect();
        AiImage {
            counter: scheduler_counter(self.tick),
            clans,
        }
    }

    /// The payload of chunk `0x31` this crate writes: the engine's image and the trailer with
    /// what the image does not hold.
    pub fn ai_save_payload(&self) -> Vec<u8> {
        let mut out = self.ai_image().encode();
        out.extend(self.ai_trailer());
        out
    }

    /// Read chunk `0x31` into the world, whose figures are loaded: the clans and goals from the
    /// image, then either the trailer (a save of this crate) or the engine's own rebuild of the
    /// members (0x006CD720). The goals read the `Ai.lua` tables the world has; a later
    /// [`World::set_ai_script`] reads them again.
    pub fn load_ai(&mut self, payload: &[u8]) -> Result<(), SaveCodecError> {
        let (image, rest) = AiImage::decode(payload)?;
        let ai = std::mem::take(&mut self.ai);
        self.ai.enabled = ai.enabled;
        self.ai.script = ai.script;
        // The save decides who the AI runs: a trailer without the economy section (retail or an
        // older save) starts none, even when the world had an AI player before the load.
        self.ai.computers = ComputerSeats::default();
        self.difficulty = 0;
        let restored = self.apply_image(&image).and_then(|()| {
            if rest.starts_with(TRAILER_MAGIC) {
                self.apply_trailer(rest)?;
                Ok(())
            } else {
                self.ai.rebuild_pending = true;
                self.ai.first_trigger = true;
                Ok(())
            }
        });
        if let Err(e) = restored {
            // A chunk that cannot be read is no state at all: the AI starts empty.
            let script = std::mem::take(&mut self.ai.script);
            self.ai = super::StrategyAi {
                enabled: self.ai.enabled,
                script,
                ..super::StrategyAi::default()
            };
            return Err(e);
        }
        Ok(())
    }

    fn apply_image(&mut self, image: &AiImage) -> Result<(), SaveCodecError> {
        for c in &image.clans {
            match &c.goal {
                None => {
                    self.ai.vacant.insert(c.id, c.race);
                }
                Some(g) => {
                    let clan = self.clan_from_image(c.id, c.race, g)?;
                    self.ai.clans.insert(c.id, clan);
                }
            }
        }
        Ok(())
    }

    fn clan_from_image(
        &mut self,
        id: u8,
        race: u8,
        image: &GoalImage,
    ) -> Result<Clan, SaveCodecError> {
        let kind = GoalKind::from_number(image.kind)
            .ok_or_else(|| bad(format!("clan {id}: goal {}", image.kind)))?;
        // The multiplayer goals keep the campaign goal's record (their class overrides the
        // destructor, the script init and the player-of-clan find only, 0x00775AD0 / AI-01-36);
        // the clan is made as the goal the save names - 7 and 8 stay 7 and 8 - and the record is
        // read over it, so a loaded camp is the live one.
        let mut clan = Clan {
            race,
            members: BTreeSet::new(),
            home: HomePoint::default(),
            enemy: 0,
            goal: super::goals::empty_goal(GoalKind::Default),
        };
        // The engine makes the goal anew (reading Ai.lua) and then reads its record over it.
        clan.goal = self.make_goal(id, &mut clan, kind);
        let Some(body) = &image.body else {
            return Ok(clan);
        };
        let goal = &mut clan.goal;
        goal.groups.clear();
        goal.pool = body.pool;
        goal.joins = body.joins;
        goal.initialized = body.initialized != 0;
        match (&body.own, &mut goal.detail) {
            (GoalOwn::Agressive(a), GoalDetail::Agressive(d)) => {
                d.saved_byte = a.byte;
                d.saved_word = a.word;
                d.done = a.done.map(|v| v != 0);
                for (q, w) in d.quadrants.iter_mut().zip(a.quadrants) {
                    *q = area_of(w);
                }
                d.scouts_since = u64::from(a.scouts_since);
                d.last_wave = u64::from(a.last_wave);
            }
            (GoalOwn::Defensive(i), GoalDetail::Defensive(d)) => {
                d.saved_byte = i.byte;
                d.last_staffing = u64::from(i.last_staffing);
                d.ready_since = u64::from(i.ready_since);
                d.last_attack = u64::from(i.last_attack);
                d.alarm_at = Cell::new(i.alarm_x, i.alarm_y);
            }
            (GoalOwn::Script { pending, queue }, GoalDetail::Script(s)) => {
                s.pending = *pending != 0;
                s.queue = queue
                    .iter()
                    .map(|q| ClanAttackRequest {
                        number: q.number,
                        target: Cell::new(q.x, q.y),
                        run: q.walk_mode != 0,
                    })
                    .collect();
            }
            _ => {}
        }
        let world_rng = match &goal.detail {
            GoalDetail::Agressive(a) => a.random != 0,
            _ => false,
        };
        for g in &body.groups {
            // The loader takes the saved member count as the group's size (0x00779050 from
            // the byte 0x00779BB0 wrote).
            let group = Group {
                kind: g.kind.min(255) as u8,
                size: g.members,
                members: BTreeSet::new(),
                leader: g.leader,
                leader_cell: Cell::new(g.leader_cell.0, g.leader_cell.1),
                leader_speed: g.leader_speed,
                status: g.status.min(255) as u8,
                result: g.result.min(255) as u8,
                alarmed: g.alarmed != 0,
                activity: activity_of(&g.activity, world_rng),
                // The record carries no +0x68 here; the members' own formation field is the truth.
                formation: 0,
            };
            goal.groups.insert(g.id, group);
        }
        Ok(clan)
    }

    /// The engine's rebuild after a load (0x006CD720): every figure in a clan 1..=27 by its clan
    /// byte, in ascending slot, joins its clan; it enters the first group (in id order) whose
    /// leader is the group leader in its record (0x0076C0B0), or no group when none is. A clan
    /// entry without a strategy gets one through SetClan. Clan 0 is not rebuilt, and no figure
    /// that is in the world now joins a clan later.
    pub(crate) fn rejoin_after_load(&mut self) {
        let figures: Vec<(u16, u8, u16, u8)> = self
            .figures()
            .filter(|(_, f)| valid(f) && f.flags & NOT_REJOINED == 0)
            .filter(|(_, f)| (1..=MAX_AI_CLAN).contains(&f.clan))
            .map(|(i, f)| (i, f.clan, f.group_leader, f.race))
            .collect();
        for (index, clan, leader, race) in figures {
            if self.ai.vacant.contains_key(&clan) {
                self.ai_join(index, clan, race);
                continue;
            }
            let Some(mut c) = self.ai.clans.remove(&clan) else {
                continue;
            };
            c.members.insert(index);
            self.ai.member_of.insert(index, clan);
            let group = c
                .goal
                .groups
                .iter()
                .find(|(_, g)| g.leader == leader)
                .map(|(&id, _)| id);
            if let Some(id) = group {
                self.group_insert(&mut c.goal, id, index);
            }
            self.ai.clans.insert(clan, c);
        }
        self.ai.settled = self
            .figures()
            .filter(|(_, f)| !f.is_free())
            .map(|(i, _)| i)
            .collect();
    }

    // ---- the trailer ----

    fn ai_trailer(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.bytes(TRAILER_MAGIC).u16(TRAILER_VERSION);
        w.u8(u8::from(self.ai.first_trigger))
            .u8(u8::from(self.ai.rebuild_pending));
        match self.ai.attack_wave {
            Some((a, b, c)) => w.u8(1).u8(a).u8(b).u8(c),
            None => w.u8(0),
        };
        w.u16(self.ai.settled.len().min(usize::from(u16::MAX)) as u16);
        for &i in self.ai.settled.iter().take(usize::from(u16::MAX)) {
            w.u16(i);
        }
        // Clan 0, which the engine does not save, in the image's layout.
        match self.ai.clans.get(&0) {
            Some(c) => {
                w.u8(1);
                write_clan(&mut w, &clan_image(0, c));
            }
            None => {
                w.u8(0);
            }
        }
        w.u8(self.ai.clans.len().min(255) as u8);
        for (&id, c) in self.ai.clans.iter().take(255) {
            w.u8(id);
            write_members(&mut w, &c.members);
            w.u8(c.goal.group_size);
            let ready = matches!(&c.goal.detail, GoalDetail::Agressive(a) if a.ready);
            w.u8(u8::from(ready));
            w.u8(c.goal.groups.len().min(255) as u8);
            for (&gid, g) in c.goal.groups.iter().take(255) {
                w.u8(gid).u8(g.size);
                write_members(&mut w, &g.members);
                match &g.activity {
                    Activity::Idle { counter } => {
                        w.u8(1).u8(*counter);
                    }
                    Activity::Stroll { last, offset } => {
                        w.u8(2).u16(last.x).u16(last.y).i32(offset.0).i32(offset.1);
                    }
                    Activity::Goto { target } => {
                        w.u8(6).u16(target.x).u16(target.y);
                    }
                    _ => {
                        w.u8(0);
                    }
                }
            }
        }
        // The sight pass's per-figure lists (AI-01-20). The engine keeps its own pair in chunk
        // 0x39; sf-game's trailer carries the model's lists so a reload continues the same run.
        let figures: BTreeSet<u16> = self
            .ai
            .sight
            .friends
            .keys()
            .chain(self.ai.sight.seen.keys())
            .copied()
            .collect();
        w.u16(figures.len().min(usize::from(u16::MAX)) as u16);
        for &i in figures.iter().take(usize::from(u16::MAX)) {
            w.u16(i);
            for list in [self.ai.sight.friends_of(i), self.ai.sight.seen_by(i)] {
                w.u16(list.len().min(usize::from(u16::MAX)) as u16);
                for &v in list.iter().take(usize::from(u16::MAX)) {
                    w.u16(v);
                }
            }
        }
        // The free game's computer seats (AI-02). Nothing of it is in the engine's image.
        w.bytes(ECONOMY_MAGIC).u16(ECONOMY_VERSION);
        w.u8(u8::from(self.ai.computers.free_game));
        w.u8(self.difficulty);
        w.u16(self.ai.computers.seats.len().min(usize::from(u16::MAX)) as u16);
        for (&owner, s) in self.ai.computers.seats.iter().take(usize::from(u16::MAX)) {
            w.u16(owner)
                .u8(s.race)
                .u16(s.home.x)
                .u16(s.home.y)
                .u8(s.level);
        }
        // The teams (MP-02-01, version 5): the players' clan bytes.
        w.u16(self.player_clans.len().min(usize::from(u16::MAX)) as u16);
        for (&owner, &clan) in self.player_clans.iter().take(usize::from(u16::MAX)) {
            w.u16(owner).u8(clan);
        }
        w.0
    }

    fn apply_trailer(&mut self, bytes: &[u8]) -> Result<(), SaveCodecError> {
        let mut r = Reader { bytes, at: 0 };
        r.take(TRAILER_MAGIC.len(), "the trailer")?;
        let version = r.u16("the trailer version")?;
        if version != TRAILER_VERSION {
            return Err(bad(format!("trailer version {version}")));
        }
        self.ai.first_trigger = r.u8("the trailer")? != 0;
        self.ai.rebuild_pending = r.u8("the trailer")? != 0;
        self.ai.attack_wave = match r.u8("the trailer")? {
            0 => None,
            _ => Some((
                r.u8("the trailer")?,
                r.u8("the trailer")?,
                r.u8("the trailer")?,
            )),
        };
        let n = r.u16("the settled figures")?;
        self.ai.settled = (0..n)
            .map(|_| r.u16("the settled figures"))
            .collect::<Result<_, _>>()?;
        if r.u8("the trailer")? != 0 {
            let c = read_clan(&mut r)?;
            if let Some(g) = &c.goal {
                let clan = self.clan_from_image(0, c.race, g)?;
                self.ai.clans.insert(0, clan);
            }
        }
        let n = r.u8("the clan list")?;
        for _ in 0..n {
            let id = r.u8("a clan id")?;
            let members = read_members(&mut r)?;
            let group_size = r.u8("a group size")?;
            let ready = r.u8("a ready flag")? != 0;
            let groups = r.u8("a group count")?;
            let mut extra: BTreeMap<u8, (u8, BTreeSet<u16>, Option<Activity>)> = BTreeMap::new();
            for _ in 0..groups {
                let gid = r.u8("a group id")?;
                let size = r.u8("a group size")?;
                let m = read_members(&mut r)?;
                let activity = match r.u8("an activity tag")? {
                    1 => Some(Activity::Idle {
                        counter: r.u8("an idle counter")?,
                    }),
                    2 => Some(Activity::Stroll {
                        last: Cell::new(r.u16("a stroll")?, r.u16("a stroll")?),
                        offset: (r.i32("a stroll")?, r.i32("a stroll")?),
                    }),
                    6 => Some(Activity::Goto {
                        target: Cell::new(r.u16("a goto")?, r.u16("a goto")?),
                    }),
                    _ => None,
                };
                extra.insert(gid, (size, m, activity));
            }
            let c =
                self.ai.clans.get_mut(&id).ok_or_else(|| {
                    bad(format!("the trailer names clan {id}, the image does not"))
                })?;
            for &m in &members {
                self.ai.member_of.insert(m, id);
            }
            c.members = members;
            c.goal.group_size = group_size;
            if let GoalDetail::Agressive(a) = &mut c.goal.detail {
                a.ready = ready;
            }
            for (gid, (size, m, activity)) in extra {
                let g = c.goal.groups.get_mut(&gid).ok_or_else(|| {
                    bad(format!(
                        "the trailer names group {gid} of clan {id}, the image does not"
                    ))
                })?;
                g.size = size;
                g.members = m;
                if let Some(a) = activity {
                    if a.id() == g.activity.id() {
                        g.activity = a;
                    }
                }
            }
        }
        // The sight lists follow the clans in this crate's trailer; an older or retail payload
        // ends here and starts with empty lists.
        if r.rest().len() >= 2 {
            let n = r.u16("the sight lists")? as usize;
            if n > usize::from(u16::MAX) || n.saturating_mul(6) > r.rest().len() {
                return Err(bad(format!("{n} sight-list figures")));
            }
            let mut lists = super::SightLists::default();
            for _ in 0..n {
                let index = r.u16("a sight-list figure")?;
                let friends = read_sight_list(&mut r)?;
                let seen = read_sight_list(&mut r)?;
                lists.set_friends(index, friends);
                lists.set_seen(index, seen);
            }
            self.ai.sight = lists;
        }
        // The AI economy section (AI-01-26/-27) follows the sight lists; a trailer written before
        // the section, or by a build that does not know it, simply ends here.
        if r.rest().starts_with(ECONOMY_MAGIC) {
            r.take(ECONOMY_MAGIC.len(), "the economy section")?;
            let version = r.u16("the economy version")?;
            if !(1..=ECONOMY_VERSION).contains(&version) {
                return Err(bad(format!("economy section version {version}")));
            }
            let free_game = if version >= 2 {
                r.u8("the economy session")? != 0
            } else {
                true
            };
            let difficulty = if version >= 4 {
                r.u8("the economy difficulty")?
            } else {
                0
            };
            let n = usize::from(r.u16("the economy players")?);
            let size: usize = match version {
                1 => 10,
                2 => 11,
                _ => 8,
            };
            if n.saturating_mul(size) > r.rest().len() {
                return Err(bad(format!("{n} economy players")));
            }
            let mut computers = ComputerSeats {
                free_game,
                seats: BTreeMap::new(),
            };
            for _ in 0..n {
                let owner = r.u16("an economy owner")?;
                if version == 2 {
                    // The retired economy's mode byte (0 conventional, 1 player).
                    r.u8("an economy mode")?;
                }
                let race = r.u8("an economy race")?;
                let home = Cell::new(r.u16("an economy home")?, r.u16("an economy home")?);
                let level = if version >= 3 {
                    r.u8("a computer level")?.min(3)
                } else {
                    // The retired economy's monument, army target and claim walk.
                    r.u16("an economy monument")?;
                    r.u8("an economy army target")?;
                    r.u8("an economy claim walk")?;
                    DEFAULT_LEVEL
                };
                computers
                    .seats
                    .insert(owner, ComputerSeat { race, home, level });
            }
            self.ai.computers = computers;
            self.difficulty = difficulty;
            if version >= 5 {
                // The teams (MP-02-01): the players' clan bytes.
                let n = usize::from(r.u16("the clan count")?);
                if n.saturating_mul(3) > r.rest().len() {
                    return Err(bad(format!("{n} player clans")));
                }
                for _ in 0..n {
                    let owner = r.u16("a clan owner")?;
                    let clan = r.u8("a clan byte")?;
                    self.player_clans.insert(owner, clan);
                }
            }
            if self.platform != 0 {
                // A campaign map is never a free game, whatever the save carried (AI-01-27), and
                // its difficulty is the campaign's 0 (RACE-01-18). The teams reset with the
                // seats: a campaign has no lobby table.
                self.ai.computers = ComputerSeats::default();
                self.difficulty = 0;
                self.player_clans.clear();
            }
        }
        Ok(())
    }
}

fn read_sight_list(r: &mut Reader<'_>) -> Result<Vec<u16>, SaveCodecError> {
    let n = usize::from(r.u16("a sight list length")?);
    if n * 2 > r.rest().len() {
        return Err(bad(format!("a sight list of {n} entries")));
    }
    (0..n).map(|_| r.u16("a sight list entry")).collect()
}

fn write_members(w: &mut Writer, members: &BTreeSet<u16>) {
    w.u16(members.len().min(usize::from(u16::MAX)) as u16);
    for &m in members.iter().take(usize::from(u16::MAX)) {
        w.u16(m);
    }
}

fn read_members(r: &mut Reader<'_>) -> Result<BTreeSet<u16>, SaveCodecError> {
    let n = r.u16("a member list")?;
    (0..n).map(|_| r.u16("a member list")).collect()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_follows_the_pass_ticks() {
        assert_eq!(scheduler_counter(0), 0);
        assert_eq!(scheduler_counter(1), 1);
        assert_eq!(scheduler_counter(10), 10);
        assert_eq!(scheduler_counter(11), 1);
        assert_eq!(scheduler_counter(8911), 1);
        assert_eq!(scheduler_counter(8918), 8);
    }

    #[test]
    fn a_defensive_goal_and_its_lookout_round_trip() {
        let image = AiImage {
            counter: 1,
            clans: vec![ClanImage {
                id: 6,
                race: 100,
                goal: Some(GoalImage {
                    kind: 5,
                    body: Some(GoalBody {
                        pool: 0,
                        joins: 2,
                        initialized: 1,
                        own: GoalOwn::Defensive(DefensiveImage {
                            byte: 5,
                            last_staffing: 21,
                            ready_since: 31,
                            last_attack: 41,
                            alarm_x: 190,
                            alarm_y: 297,
                        }),
                        groups: vec![GroupImage {
                            id: 1,
                            status: 5,
                            kind: 9,
                            members: 2,
                            result: 5,
                            leader: 7,
                            alarmed: 0,
                            leader_cell: (188, 296),
                            leader_speed: 100,
                            activity: ActivityImage::Lookout(LookoutImage {
                                returning: 0,
                                post: (190, 297),
                                number: 0,
                                reserved: 0,
                                alarmed_wait: 300,
                                waiting_since: 99,
                                waiting: 1,
                                walk: 0,
                                enemy_at: (191, 298),
                                fight: 0,
                                spread: 5,
                            }),
                        }],
                    }),
                }),
            }],
        };
        let bytes = image.encode();
        let (back, rest) = AiImage::decode(&bytes).unwrap();
        assert_eq!(back, image);
        assert!(rest.is_empty());
        for cut in 1..bytes.len() {
            assert!(AiImage::decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn a_short_payload_is_refused_without_a_panic() {
        let image = AiImage {
            counter: 3,
            clans: vec![ClanImage {
                id: 5,
                race: 7,
                goal: Some(GoalImage {
                    kind: 4,
                    body: Some(GoalBody {
                        pool: 0,
                        joins: 9,
                        initialized: 1,
                        own: GoalOwn::Agressive(AgressiveImage {
                            byte: 5,
                            word: 4,
                            done: [0, 1, 0, 0],
                            quadrants: [[1, 2, 3, 4]; 4],
                            scouts_since: 77,
                            last_wave: 0,
                        }),
                        groups: vec![GroupImage {
                            id: 1,
                            status: 0,
                            kind: 5,
                            members: 1,
                            result: 5,
                            leader: 12,
                            alarmed: 0,
                            leader_cell: (10, 11),
                            leader_speed: 100,
                            activity: ActivityImage::Scout(Box::new(ScoutImage {
                                quadrant: 1,
                                area: [1, 2, 3, 4],
                                returning: 0,
                                counts: [0xFF; SCOUT_CELLS],
                                radius: 5,
                                alarmed_wait: 600,
                                stage: 0,
                                stage_since: 0,
                                seed: 4242,
                            })),
                        }],
                    }),
                }),
            }],
        };
        let bytes = image.encode();
        let (back, rest) = AiImage::decode(&bytes).unwrap();
        assert_eq!(back, image);
        assert!(rest.is_empty());
        for cut in 1..bytes.len() {
            assert!(AiImage::decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        assert_eq!(AiImage::decode(&[]).unwrap().0, AiImage::default());
    }

    #[test]
    fn the_computer_seats_round_trip_and_an_old_economy_section_still_loads() {
        let new_world = || {
            crate::world::World::new(
                crate::map::MapGrid::flat(32),
                crate::job::JobTable::from_millis(&[]),
            )
        };
        let mut world = new_world();
        world.set_free_game(true);
        world.set_difficulty(2);
        assert!(world.add_computer_seat(2, 1, Cell::new(190, 297), 3));
        assert!(world.add_computer_seat(9, 4, Cell::new(12, 13), 0));
        assert!(
            !world.add_computer_seat(3, 1, Cell::new(1, 1), 4),
            "no fifth level"
        );
        let payload = world.ai_save_payload();
        let mut loaded = new_world();
        loaded.load_ai(&payload).unwrap();
        assert_eq!(loaded.ai.computers, world.ai.computers);
        assert!(loaded.is_free_game());
        assert_eq!(
            loaded.difficulty, 2,
            "the free game's difficulty survives a save"
        );
        assert_eq!(loaded.computer_seats().get(&2).map(|s| s.level), Some(3));
        // A save of the retired economy (section version 2: owner, mode, race, seat, monument,
        // army target, claim walk) loads its players as seats of the default level.
        let at = payload
            .windows(ECONOMY_MAGIC.len())
            .rposition(|w| w == ECONOMY_MAGIC)
            .unwrap();
        let mut old = payload[..at].to_vec();
        old.extend_from_slice(ECONOMY_MAGIC);
        old.extend_from_slice(&2u16.to_le_bytes());
        old.push(1);
        old.extend_from_slice(&1u16.to_le_bytes());
        old.extend_from_slice(&5u16.to_le_bytes());
        old.push(1); // the player mode
        old.push(6);
        old.extend_from_slice(&40u16.to_le_bytes());
        old.extend_from_slice(&41u16.to_le_bytes());
        old.extend_from_slice(&1718u16.to_le_bytes());
        old.push(2);
        old.push(0);
        let mut migrated = new_world();
        migrated.load_ai(&old).unwrap();
        assert!(migrated.is_free_game());
        assert_eq!(
            migrated.difficulty, 0,
            "a section without the byte is the campaign's 0"
        );
        assert_eq!(
            migrated.computer_seats().get(&5),
            Some(&ComputerSeat {
                race: 6,
                home: Cell::new(40, 41),
                level: DEFAULT_LEVEL,
            })
        );
        // A payload written before the section (the sight lists end it) leaves no seat and is
        // the campaign's session.
        let short = AiImage::default().encode();
        loaded.load_ai(&short).unwrap();
        assert!(loaded.computer_seats().is_empty());
        assert!(!loaded.is_free_game());
    }

    /// Item 6 (rules174): the battle check reads the stored sight lists (SIM171-OPEN). A save's
    /// payload must carry them so a loaded world's fight continues equal to the live one; without
    /// the trailer's list section the loaded world's lists would stay empty until each figure's
    /// next look (up to `sim.sight_stride` = 16 ticks) and a fight's candidates would differ.
    #[test]
    fn sight_lists_survive_a_load_and_a_running_fight_continues_equal() {
        use crate::battle::{BattleRules, RaceBattle};
        use crate::figure::KIND_UNIT;
        use crate::job::{job_flags, JobId, JobTable};
        use crate::map::MapGrid;
        use crate::world::GridPlanner;
        use crate::Figure;

        let row = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 20,
            hear_range: 3,
            aggro_range: 50,
            blunt: 100,
            slash: 100,
            ..RaceBattle::default()
        };
        let rules = BattleRules::from_rows(
            &[(1, row(1)), (2, row(2))],
            &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
        );
        let build = || {
            let jobs = JobTable::from_millis(&[
                (JobId::WARRIOR_NOTHING, 500),
                (JobId::HIT_TARGET, 1300),
                (JobId::GOTO, 100),
                (JobId::HUNT_TARGET, 100),
            ]);
            let mut w = World::new(MapGrid::flat(64), jobs);
            w.set_battle_rules(rules.clone());
            let mk = |owner, race, x, y| {
                let mut f = Figure {
                    owner,
                    race,
                    cell: Cell::new(x, y),
                    ..Figure::default()
                };
                f.stats.life.base = 100;
                f.stats.strength.base = 50;
                f.stats.dexterity.base = 50;
                f.stats.agility.base = 10;
                f.level = 5;
                f.melee = crate::figure::Weapon {
                    min_damage: 5,
                    max_damage: 9,
                    min_range: 1,
                    max_range: 1,
                    speed: 100,
                    ..Default::default()
                };
                f.job.id = JobId::WARRIOR_NOTHING;
                f.job.flags = job_flags::CHECK_BATTLE;
                f.job.task = KIND_UNIT;
                f
            };
            // Hero 9 (player) against beast 5 with its friend 6 beside it.
            w.insert(9, mk(1, 1, 20, 20));
            w.insert(5, mk(0, 2, 21, 20));
            w.insert(6, mk(0, 2, 22, 20));
            w
        };
        let mut planner = GridPlanner;
        let mut live = build();
        let mut loaded = build();
        let mut running = false;
        for _ in 0..200 {
            live.step(&mut planner);
            loaded.step(&mut planner);
            let fighting = matches!(
                live.figure(5).unwrap().job.id,
                JobId::HIT_TARGET | JobId::HUNT_TARGET
            ) && live.figure(9).unwrap().stats.life.current() < 100;
            if fighting
                && !live.ai.sight.seen_by(5).is_empty()
                && !live.ai.sight.friends_of(5).is_empty()
            {
                running = true;
                break;
            }
        }
        assert!(
            running,
            "a fight is running and the beast's sight lists are filled: beast job {:?}, hero job {:?}, hero life {}, seen {:?}, friends {:?}, tick {}; beast target {:?} countdown {} anim {} action {}; hero target {:?} countdown {} anim {} action {}",
            live.figure(5).unwrap().job.id,
            live.figure(9).unwrap().job.id,
            live.figure(9).unwrap().stats.life.current(),
            live.ai.sight.seen_by(5),
            live.ai.sight.friends_of(5),
            live.tick,
            live.figure(5).unwrap().job.target,
            live.figure(5).unwrap().countdown,
            live.figure(5).unwrap().anim_length,
            live.figure(5).unwrap().job.action_type,
            live.figure(9).unwrap().job.target,
            live.figure(9).unwrap().countdown,
            live.figure(9).unwrap().anim_length,
            live.figure(9).unwrap().job.action_type,
        );
        let payload = live.ai_save_payload();
        // A loaded world as if the lists had started empty, then the load from the payload.
        loaded.ai.sight = crate::ai::SightLists::default();
        loaded.load_ai(&payload).unwrap();
        assert_eq!(
            loaded.ai.sight, live.ai.sight,
            "the trailer restores the sight lists"
        );
        assert!(!loaded.ai.sight.seen_by(5).is_empty());
        assert!(!loaded.ai.sight.friends_of(5).is_empty());
        assert_eq!(
            loaded.sync_hash(),
            live.sync_hash(),
            "the loaded world equals the live one with the fight running"
        );
        let mut low_life = 0;
        for t in 0..60 {
            live.step(&mut planner);
            loaded.step(&mut planner);
            if live.figure(9).unwrap().stats.life.current() < 100 {
                low_life += 1;
            }
            assert_eq!(
                loaded.sync_hash(),
                live.sync_hash(),
                "tick {t}: the fight continues equal"
            );
            assert_eq!(loaded.ai.sight, live.ai.sight);
        }
        assert!(low_life > 0, "the fight goes on after the load");
    }
}

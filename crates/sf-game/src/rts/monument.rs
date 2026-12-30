// SPDX-License-Identifier: GPL-3.0-or-later
//! Monuments and bindstones: claiming and production (RTS-01-04, -05).
//!
//! A special object (`0x301` bindstone, `0x303..=0x309` monuments) has a slot record (SAVE-01-T5
//! chunk `0x33`): its owner, how many productions it queues (the map byte), a timer, the
//! production in progress and the queue. Claiming is command `0xFC9` (0x006B9D30, checks
//! 0x006B8D60); queueing a worker is `0xFB2` (0x006BA2A0), an army unit `0xFA5` (0x006BB290),
//! both checked by 0x006B9380; production runs every tick in the object tool box (0x006BEC60).

use std::collections::VecDeque;

use crate::buildings::engine_distance;
use crate::direction::Direction;
use crate::effects::{kind as effect_kind, EffectAt};
use crate::figure::{figure_flags, Cell, Figure};
use crate::job::{job_flags, JobId, JobRecord};
use crate::rts::catalog::HUMAN_WORKER_CREATURE;
use crate::rts::goods::side_of_race;
use crate::rts::objects::{monument_race, SpecialObject};
use crate::rts::workers::dress_worker;
use crate::rts::{task, RtsEvent};
use crate::stats::AttributeId;
use crate::world::World;

/// The avatar must stand within this distance (estimate) of the monument (0x006B8D60: `< 11`).
pub const CLAIM_RANGE: u16 = 10;
/// The claim validator looks for enemies within this distance (estimate) of the monument
/// (0x006B8D60: the area query 0x007195D0 with 12).
pub const ENEMY_AREA: u16 = 12;
/// An enemy found there blocks the claim when its route to the monument's nearest slot cell is
/// shorter than this many steps (0x006B8D60: 0x006CF558 `< 13`).
pub const ENEMY_RANGE: u32 = 13;
/// How far from the monument new figures walk out (0x006B9D30 and 0x006BEC60 pass 6 to the
/// step-out helper 0x00699E20, facing away).
pub const EXIT_DISTANCE: u16 = 6;
/// The rings of the standing-place search for a released figure (0x006BEC60 passes `0xF0000`:
/// rings 0..=15 to 0x0074EAE0).
pub const RELEASE_RINGS: u16 = 15;
/// The length of a produced worker's or army unit's appearing effect (0x006BEC60 passes `0x14` to
/// 0x006DC880): 20 ticks, the `MaterializeInMonument` fade (EFFECT-02-08).
pub const WORKER_APPEAR_TICKS: u32 = 20;
/// The longest an avatar waits in its bindstone (0x006BEC60: 0x4B0, single player): two minutes.
pub const REBIRTH_TICKS_MAX: u16 = 1200;
/// The rings of the search for a released avatar's place (0x006FF377: 0..=0x14).
pub const AVATAR_RINGS: u16 = 20;
/// A production is refused while the monument already queues this many (0x006B9380: the queue
/// length must be below 7). T-001 queued 7 workers in one go.
pub const MAX_QUEUE: usize = 7;
/// The rune power scale: a player slot starts at `(10000, 10000)` (0x006A1820, player slot
/// `+0x17D`/`+0x181`), and the production percent is `current * 100 / 10000` (0x006A27F0).
pub const POWER_MAX: u32 = 10_000;
/// The rune power unit: the engine adds and takes it in hundreds (0x006A2AD0, 0x006A1C60).
pub const POWER_UNIT: u32 = 100;
/// What starting a worker takes from the rune power: 4 units (0x006BEC60 calls 0x006A1C60 with
/// 4 for a kind-2 figure). [T-001 saves: 6000 at step 8911, 6300 at 11484.]
pub const WORKER_POWER: u32 = 4 * POWER_UNIT;
/// What a cancelled worker production in progress gives back (0x006BA090: 0x006A2AD0 with 4).
pub const WORKER_REFUND: u32 = 4 * POWER_UNIT;
/// What claiming a monument costs a player who already holds one: 10 units off both the
/// current and the maximum power (0x006B9D30: 0x006A1C60 and 0x006A1C90 with 10).
pub const EXTRA_MONUMENT_POWER: u32 = 10 * POWER_UNIT;
/// The lowest production percent (0x006A27F0 returns at least 5).
pub const MIN_POWER_PERCENT: u32 = 5;
/// What the rune power regains on a regeneration step: 1 unit for every active player
/// (0x007283F0 calls 0x006A2AD0 with 1, capped at the maximum).
pub const POWER_REGEN: u32 = POWER_UNIT;
/// The regeneration steps: the trigger pass 0x007283F0 regains when the game's step counter
/// (CGdMain+0x14 `+0xC`, the world's tick) is a multiple of 60. [trace T-001: with the trace's
/// `clock` counter all 30 worker productions come out on the traced tick,
/// `tests/rts_t001_production.rs`.]
pub const POWER_REGEN_PERIOD: u64 = 60;
/// The slot timer's period (0x006BE750 reloads it with 60).
pub const SLOT_TIMER: u16 = 60;
/// The power a map-placed slot starts with: the slot record's constructor 0x00754B40 writes 1
/// into both words, the fresh pair that takes a claim's power whole (0x00755740). [retail saves:
/// every monument nobody ever held stands at 1 / 1]
pub const SLOT_POWER_START: u16 = 1;
/// The power the bind restore 0x006BAFB0 writes into a bindstone slot whose effect field
/// (+0x10, 0x00754E80) is empty: 0x00755740 with 0x3E8 (1000). A stone whose slot carries an
/// effect (a fresh claim's 0x15 record, or the 0x1A record 0x006BAFB0 itself leaves) is not
/// rewritten, so a freshly claimed stone keeps its claim power (`0x006B9D30`: half the small
/// headquarters life times the level factor, see [`World::claim_power`]). [retail saves: 184
/// of 184 owned bindstones hold 1000 / 1000]
pub const BINDSTONE_POWER: u16 = 1000;
/// The share of its power a slot may not have lost to go on producing (0x00754C70: 0x14).
pub const SLOT_REST_PERCENT: u32 = 20;
/// What a slot's power regains on a slot-timer step: 2 % of its maximum, at least 1
/// (0x006BE750: the current-power getter, `* 2 / 100` with a floor of 1, the clamped adder).
pub const SLOT_POWER_REGEN_PERCENT: u16 = 2;
/// A worker's armour per level (0x007006FE gives a kind-2 figure of a playable race
/// `level * 5`) [trace T-001: 5 on the level-1 worker].
pub const WORKER_ARMOR_PER_LEVEL: u16 = 5;
/// The production time of a world without tables: the human worker creature's 3000 ms.
pub(crate) const DEFAULT_SPAWN_TICKS: u16 = 30;

/// The workers a race may have at once, by its best complete headquarters (0x00727880: large
/// 50, medium 40, small 30, none 20). The engine counts every figure of the race the player
/// owns that is not of the army kinds 9..=12 (0x00727F20).
pub const WORKER_CAP: [u16; 4] = [20, 30, 40, 50];

/// The headquarters of each engine race `(small, medium, large)` (0x006C6960, 0x006C6900,
/// 0x006C68A0). Index = race - 1.
pub const HEADQUARTERS: [(u8, u8, u8); 6] = [
    (2, 1, 3),
    (41, 42, 43),
    (20, 21, 22),
    (73, 74, 76),
    (58, 59, 60),
    (85, 86, 87),
];

/// The army a side may have at once by its army level (0x0066EB10: level 0..=9 -> 10, 15, 20,
/// 25, 30, 40, 50, 60, 70, 80; the level is the player byte `+0x14F + side`, raised with food at
/// 0x007276D0, and starts at 0). The engine counts the player's figures of kinds 9..=12 of the
/// side (avatar and heroes included; a few large units count 3, 0x006B34D0).
pub const ARMY_CAP: [u16; 10] = [10, 15, 20, 25, 30, 40, 50, 60, 70, 80];

/// The food an army level costs (the same table 0x0066EB10, its word: level 0..=9 -> 0, 100,
/// 200, 300, 400, 1000, 1500, 2000, 2500, 3000), paid when the level is bought (0x007276D0).
pub const ARMY_LEVEL_FOOD: [u16; 10] = [0, 100, 200, 300, 400, 1000, 1500, 2000, 2500, 3000];

/// What a monument produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductionItem {
    /// A worker of the monument's race.
    Worker,
    /// An army unit (unit id).
    Unit(u16),
    /// A rune hero (the player's hero slot 0..=4; HERO-01, command `0xFB1`). Its queue entry
    /// looks like a worker's (unit 0); the figure's kind 9 tells them apart.
    Hero(u8),
    /// The player's avatar on its way back into the world, with the ticks it still has to wait
    /// (the queue entry's last word; kind 10, CAMPAIGN-01-16c). Only a death queues it.
    Avatar(u16),
}

/// One queued production: the figure is created when it is queued and waits inside (flag
/// `RESERVED_ONLY`, cell (0, 0)) [trace T-001: figures 17, 20, 26... appear at the click with
/// flags 2, job 1, cell (0, 0)].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Production {
    pub figure: u16,
    pub item: ProductionItem,
    /// The creature the figure is made from (its spawn time and race).
    pub creo: u16,
    /// The byte the queue entry carries from the command (the fourth argument of 0x0071C440,
    /// also handed to 0x006B6FB0): the rune-board place of the production, the figure's
    /// [`crate::figure::Figure::board_place`] (RTS-01-44).
    pub tag: u8,
}

/// A monument or bindstone slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monument {
    pub object: u16,
    pub kind: u16,
    pub cell: Cell,
    pub angle: u16,
    pub owner: u16,
    pub capacity: u8,
    pub timer: u16,
    /// Where produced figures walk to; `None` when that cell is not in the monument's sector.
    pub exit: Option<Cell>,
    /// Ticks left of the production at the queue's front; 0 = none started.
    pub progress: u16,
    /// The length of the production in progress, in ticks.
    pub duration: u16,
    /// The slot's current power (record `+0xC`), the value the monument window shows against
    /// [`Monument::power_max`] (0x00A4F7D0 reads both through 0x00755040 / 0x00755030).
    pub power: u16,
    /// The slot's maximum power (record `+0xE`): the claim's headquarters life times the
    /// avatar's level factor (0x006B9D30 through 0x00755740).
    pub power_max: u16,
    pub queue: VecDeque<Production>,
}

/// Why a claim was refused (0x006B8D60's result byte: 1 too far, 2 enemies). Its byte 3, a
/// team mate holding a monument of the race in multiplayer, is left out on purpose: allies may
/// hold the same race (owner 2026-12-22, FACTION-02-R1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimError {
    NoSuchMonument,
    NoAvatar,
    /// The slot already has an owner (0x006B8D60's first test answers 0 with no error byte):
    /// a held monument is never claimed - it is emptied by blows first (RTS-01-04, -48).
    Held,
    /// 1: the avatar is farther than `rts.claim_range`.
    TooFar,
    /// 2: an enemy is near the monument.
    EnemiesNear,
}

/// Why a rally point was refused (the rally tool `CUiSetRallyPointTool`'s test 0x006B99A0, the
/// command body 0x006BB250). The engine stores the rally point in the slot's **exit cell**
/// (`+0x14`/`+0x16`, 0x007557A0), the same field the claim's default exit uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RallyError {
    NoSuchMonument,
    /// A bindstone (kind `0x301`) takes no rally point (0x006B99A0 refuses `0x301`).
    Bindstone,
    NotOwner,
    /// The destination does not lie in the monument's own walk sector (0x006BC930 compares the
    /// cell table's sector word of the monument's cell with the destination's).
    OtherSector,
    /// The flag's figure is not a living figure of the player's (RallyFollow, ours).
    NoSuchFigure,
}

/// Why a production was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    NoSuchMonument,
    NotOwner,
    QueueFull,
    /// The race has as many workers as its headquarters allow ([`WORKER_CAP`]).
    TooManyWorkers,
    /// The side has as many army figures as its army level allows ([`ARMY_CAP`]).
    ArmyFull,
    UnknownUnit,
    MissingBuilding,
    /// No worker of the race works in a building that makes one of the unit's goods
    /// (0x00702310).
    NoProducer,
    CannotAfford,
    NoFreeSlot,
}

/// A worker's production time in ticks: the creature's spawn ticks scaled by the rune power,
/// `ticks * 100 / percent` with `percent = current * 100 / 10000`, at least 5 (0x006BEC60,
/// 0x006A27F0; only kind-2 figures and the hero monument are scaled).
pub fn worker_production_ticks(spawn_ticks: u16, power: u32) -> u16 {
    (u32::from(spawn_ticks) * 100 / power_percent(power)).min(u32::from(u16::MAX)) as u16
}

/// The rune power in percent, at least [`MIN_POWER_PERCENT`] (0x006A27F0).
pub fn power_percent(power: u32) -> u32 {
    (power * 100 / POWER_MAX).clamp(MIN_POWER_PERCENT, 255)
}

/// Which production workers make a good for a unit of `race` (0x00702310): wood, stone,
/// moonsilver and iron the category-0 workers (orcs' wood category 2), aria and lenya
/// category 1. `None`: the good cannot be produced with.
pub fn producer_category(race: u8, good: u8) -> Option<u8> {
    use crate::rts::goods::good as g;
    match good {
        g::WOOD if race == 5 => Some(2),
        g::WOOD | g::STONE | g::MOONSILVER | g::IRON => Some(0),
        g::ARIA | g::LENYA => Some(1),
        _ => None,
    }
}

/// The extra production ticks of an army unit (0x00702310): for each good of its cost,
/// `(base / n) * 10 / 1000` ticks per 10 of the amount, with `n` the production workers of
/// the good's category and `base` 1000 (1500 for aria and lenya). `None` when a good has no
/// producer.
pub fn unit_extra_ticks(race: u8, cost: &[(u8, u16)], workers: impl Fn(u8) -> u8) -> Option<u16> {
    let mut extra: u32 = 0;
    for &(good, amount) in cost.iter().take(4) {
        let category = producer_category(race, good)?;
        let n = u32::from(workers(category));
        if n == 0 {
            return None;
        }
        let base = if category == 1 { 1500 } else { 1000 };
        extra += (base / n) * 10 / 1000 * (u32::from(amount) / 10);
    }
    Some(extra.min(u32::from(u16::MAX)) as u16)
}

/// The worker cap of a race from the headquarters a player holds complete (0x00727880).
pub fn worker_cap(race: u8, complete: impl Fn(u8) -> bool) -> u16 {
    let Some(&(small, medium, large)) = HEADQUARTERS.get(usize::from(race).wrapping_sub(1)) else {
        return WORKER_CAP[0];
    };
    worker_cap_with((small, medium, large), complete)
}

/// The worker cap from a given `(small, medium, large)` headquarters triple — a race table's
/// row ([`crate::rts::catalog::RtsCatalog::headquarters`]) or the shipped default.
pub fn worker_cap_with(hq: (u8, u8, u8), complete: impl Fn(u8) -> bool) -> u16 {
    let (small, medium, large) = hq;
    if complete(large) {
        WORKER_CAP[3]
    } else if complete(medium) {
        WORKER_CAP[2]
    } else if complete(small) {
        WORKER_CAP[1]
    } else {
        WORKER_CAP[0]
    }
}

/// Unit ids the population counts skip (0x006B3590, 0x006B3560).
fn uncounted_unit(unit: u16) -> bool {
    matches!(unit, 0x417 | 0x437 | 0x44A..=0x44D | 0x8AC..=0x8B1 | 0x8E9..=0x8EE)
}

/// Units that count three in the army (0x006B34D0).
fn triple_unit(unit: u16) -> bool {
    matches!(unit, 0x8BC | 0x8BE | 0x8BF | 0x8C4 | 0x8C5 | 0x8C9)
}

/// The figure kinds the army count takes (0x005C1510: kinds 9..=12).
fn army_kind(kind: u8) -> bool {
    (9..=12).contains(&kind)
}

impl Monument {
    /// The slot a map placement starts with (0x006BC980: owner 0, timer 60).
    pub fn placed(s: &SpecialObject) -> Monument {
        Monument::placed_with(s, 60)
    }

    /// [`Monument::placed`] with the slot timer the rules name (`rts.slot_timer`).
    pub fn placed_with(s: &SpecialObject, slot_timer: u16) -> Monument {
        Monument {
            object: s.id,
            kind: s.kind,
            cell: s.cell,
            angle: s.angle,
            owner: 0,
            capacity: s.capacity,
            timer: slot_timer,
            exit: None,
            progress: 0,
            duration: 0,
            power: SLOT_POWER_START,
            power_max: SLOT_POWER_START,
            queue: VecDeque::new(),
        }
    }

    pub fn is_bindstone(&self) -> bool {
        self.kind == 0x301
    }

    /// The race of a monument (`None` for the bindstone and the hero monument).
    pub fn race(&self) -> Option<u8> {
        monument_race(self.kind)
    }
}

/// Whether an object kind is a special slot the release and the place binding take: the
/// bindstone `0x301` and the monuments `0x303..=0x309` (0x006BB190, 0x006B9F80).
pub fn is_special_kind(kind: u16) -> bool {
    kind == 0x301 || (0x303..=0x309).contains(&kind)
}

/// The monument window's type of a special kind (0x00968EF0): human 0, dwarf 1, elf 2, orc 3,
/// troll 4, dark elf 5, the hero monument 6, the bindstone 7. It is also the rune board's page
/// of the race (RTS-01-44).
pub fn window_type(kind: u16) -> Option<u8> {
    match kind {
        0x303 => Some(0),
        0x304 => Some(1),
        0x305 => Some(2),
        0x307 => Some(3),
        0x308 => Some(4),
        0x306 => Some(5),
        0x309 => Some(6),
        0x301 => Some(7),
        _ => None,
    }
}

/// The rune-board place a race monument stands for: its type times 16 plus 1, the byte the
/// monument window sends with the claim's bind (`0xFBE`) and with every worker or unit order
/// (0x00A4EDD0). `None` for the hero monument and the bindstone.
pub fn race_place(kind: u16) -> Option<u8> {
    window_type(kind).filter(|t| *t < 6).map(|t| t * 16 + 1)
}

/// A figure that can still hold a slot: a used record that has not died.
fn is_alive(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD)
}

/// The jobs whose x-data group holds the slot index `0x2E` (0x00BCA1D0 group 0x21, SAVE-01-71):
/// the walk to a monument under attack (8) and the blow on it (40). Only the claim under job 8
/// writes the occupant word (0x006DEB30) and the job teardown clears it (0x00755490); a worker
/// job that happens to name the same object (a woodcutter's search 23 or walk home 27, a
/// stonecutter's 32/36) holds no slot (measured on the retail saves).
fn is_slot_job(job: JobId) -> bool {
    matches!(job.0, 8 | 40)
}

/// The jobs whose dispatcher appends the figure to the object's figure queue (0x00754BE0): the
/// three worker walk-home dispatchers (27 wood, 36 stone, 45 ore) and the slot claim (8, kept
/// through the blow 40).
fn is_queue_job(job: JobId) -> bool {
    matches!(job.0, 8 | 27 | 36 | 40 | 45)
}

/// Whether `job` is one of the claim jobs targeting the object `object` (target kind 3).
fn claim_target(job: &JobRecord, object: u16) -> bool {
    is_slot_job(job.id) && job.target.kind == 3 && job.target.index == object
}

/// Whether the figure's current job holds a slot of the object `object` (target kind 3). The
/// claim runs once, at job 8's dispatch; the word stays while the figure walks and blows (40).
fn on_object(f: &Figure, object: u16) -> bool {
    claim_target(&f.job, object)
}

/// Whether the figure holds slot `cell` of the special `object`: a claim job on it walks to the
/// cell, or the figure stands on the cell with such a job. A pending job 8 in `next_job` (the
/// order issued, not yet dispatched) reserves its cell in the sim's slot pick; the save writer
/// uses [`on_object`] (current job) only, so a record whose next job is 8 does not gain a word the
/// engine has not claimed yet.
fn holds_slot(f: &Figure, object: u16, cell: Cell) -> bool {
    is_alive(f)
        && [&f.job, &f.next_job].iter().any(|job| {
            claim_target(job, object) && (job.walk_to == (cell.x, cell.y) || f.cell == cell)
        })
}

/// The rune-board place of hero slot `slot` (0..=4): the hero monument's type 6 times 16, plus
/// 1, plus the slot - the byte the hero monument's button binds (0x00A4EDD0).
pub fn hero_place(slot: u8) -> u8 {
    0x61u8.saturating_add(slot)
}

/// Whether a slot of `power` out of `max` works (0x00754C70): it lacks less than
/// [`SLOT_REST_PERCENT`] of its power.
pub fn power_suffices(power: u16, max: u16) -> bool {
    let lacks = u32::from(max.saturating_sub(power)) * 100;
    lacks.checked_div(u32::from(max)).unwrap_or(0) < SLOT_REST_PERCENT
}

impl Monument {
    /// Whether the slot works on its queue (0x00754C70, asked by 0x006BEC60 before it starts or
    /// advances a production): [`power_suffices`].
    pub fn works(&self) -> bool {
        power_suffices(self.power, self.power_max)
    }
}

/// The slot power setter (0x00755740): a slot whose current power is above the new one, or
/// whose pair is still the fresh `1 / 1` of a map load, takes the new value into **both** words;
/// an intact slot moves only its maximum, so the current heals towards it at the slot timer.
fn write_slot_power(m: &mut Monument, power: u16) {
    if m.power > power || (m.power == 1 && m.power_max == 1) {
        m.power = power;
        m.power_max = power;
    } else {
        m.power_max = power;
    }
}

/// The direction an object's angle in degrees faces (0x006C14A0): eight 45-degree sectors
/// centred on 0, 45, ..., and sector `k` faces direction `6 - k` (angle 0 faces +y, 270 faces
/// +x). An angle of 360 or more has no sector (the engine's 0xFF, whose low bits are 7).
pub fn facing(angle: u16) -> Direction {
    if angle >= 360 {
        return Direction::new(0xFF);
    }
    let sector = ((u32::from(angle) + 22) / 45 % 8) as u8;
    Direction::new(6u8.wrapping_sub(sector))
}

impl World {
    /// The player's avatar: its figure of kind 10 (else the unit-less race-0 figure).
    pub fn avatar_of(&self, player: u16) -> Option<u16> {
        crate::experience::avatar_of(self, player)
    }

    /// Whether the avatar is female, as the figure itself says: the creation flag
    /// [`crate::figure::figure_flags::FEMALE`] (bit 0 of the creature row's `Flags` for a unit,
    /// 0x006F6082; the creation screen's choice for the avatar). A save keeps the flag in the
    /// avatar figure record, so a load's face, speech bank and cutscene clock agree with the
    /// creation (FIG-STAT-07, SAVE-01-17).
    pub fn avatar_female(&self) -> bool {
        self.avatar_of(1)
            .and_then(|handle| self.figure(handle))
            .is_some_and(|f| f.has_flag(crate::figure::figure_flags::FEMALE))
    }

    /// The claim validator's enemy test (0x006B8D60): a figure blocks the claim when it is
    /// alive (owner set, flags `0x0A` clear), hostile to the claimer (0x006FE7B9, by clan then
    /// race), within [`ENEMY_AREA`] of the monument (the area query 0x007195D0 with 12), and the monument's
    /// slot cell nearest to it in its own walk sector (0x006BBC60: the slots in the figure's
    /// sector that are non-zero and **free** - the slot's occupant word is 0 or this figure -
    /// the nearest by estimate, the first on a tie) is in that sector (the table +0x1118c) and
    /// fewer than [`ENEMY_RANGE`] steps away along a route (0x006CF558, the bidirectional search
    /// 0x006D06D1 with figures ignored). An enemy across a cliff, a wall or a closed gate, or a
    /// long way round, does not block, and a slot another figure holds is not the one the enemy
    /// is measured from (RTS-01-110).
    /// The first such figure in slot order is returned.
    pub fn monument_guard(&self, me: &Figure, object: u16) -> Option<u16> {
        let rules = self.battle.as_ref()?;
        let m = self.rts.monuments.get(&object)?;
        let slots = self.monument_slots(m);
        self.figures().find_map(|(i, f)| {
            if f.is_free()
                || f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                || engine_distance(f.cell, m.cell) > ENEMY_AREA
                || !rules.hostile(me, f, |m| self.master_race(m), |o| self.clan_of(o))
            {
                return None;
            }
            let sector = self.grid.sector(f.cell);
            let slot = slots
                .iter()
                .copied()
                .filter(|&c| self.grid.sector(c) == sector)
                .filter(|&c| !self.slot_held_by_other(c, object, i))
                .min_by_key(|&c| engine_distance(c, f.cell))?;
            crate::path::Search::new(&self.grid, |_| None)
                .steps(slot, f.cell)
                .is_some_and(|n| n < ENEMY_RANGE)
                .then_some(i)
        })
    }

    /// Whether a figure other than `except` holds slot `cell` of `object`. The engine keeps an
    /// occupant word in each 7-byte slot cell record {x, y, side, occupant} and 0x00755700 writes
    /// it when a figure takes a slot of a special it attacks (the dispatch 0x006DEB30 through
    /// 0x006BBF70); 0x006BBC60 and 0x006BBF70 skip a slot whose word is another figure's. Ours
    /// derives the word from the figures' own job records: a living figure whose target is this
    /// special (kind 3) holds the slot it walks to or stands on.
    pub(crate) fn slot_held_by_other(&self, cell: Cell, object: u16, except: u16) -> bool {
        self.figures()
            .any(|(i, f)| i != except && holds_slot(f, object, cell))
    }

    /// The occupant word a save writes into slot `cell` of the special `object`
    /// (SAVE-01-61). The engine holds the word from the claim (0x006DEB30) until the
    /// claiming job's teardown zeroes it (0x00755490), so a `saved` word whose figure still has a
    /// job on this special stays; otherwise the word is the first figure holding the cell by
    /// [`World::slot_held_by_other`]'s rule, and 0 for a free cell.
    pub fn slot_occupant(&self, object: u16, cell: Cell, saved: u16) -> u16 {
        let still_there = self
            .figure(saved)
            .is_some_and(|f| saved != 0 && is_alive(f) && on_object(f, object));
        if still_there {
            return saved;
        }
        self.figures()
            .find(|(_, f)| holds_slot(f, object, cell))
            .map_or(0, |(i, _)| i)
    }

    /// The figures the special's record queues (the record's `m` u16 words, SAVE-01-61): the
    /// engine appends a figure when a dispatcher sends it to the special (0x006EFE10, 0x006F0C40,
    /// 0x006F1EF0 and the slot claim 0x006DEB30 all call 0x00754BE0, i.e. the walk-home jobs
    /// [`is_queue_job`] names) and the job teardown removes it (0x00754D20). Ours derives the set
    /// from the current job records, in figure order; the order the engine queued them in is not
    /// kept (nothing in the engine reads the list but its writer and the teardown).
    pub fn slot_queue(&self, object: u16) -> Vec<u16> {
        self.figures()
            .filter(|(_, f)| {
                is_alive(f)
                    && is_queue_job(f.job.id)
                    && f.job.target.kind == 3
                    && f.job.target.index == object
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The cells a figure approaches the monument on: its slot cells (the footprint's thinned
    /// ring, [`crate::footprint::Mask::slot_offsets`]) on the map. Ours, without footprint
    /// tables or for a type without an outline: the anchor's eight neighbours.
    pub(crate) fn monument_slots(&self, m: &Monument) -> Vec<Cell> {
        let offsets = self
            .footprints
            .as_deref()
            .and_then(|c| c.objects.get(&m.kind))
            .map(|shape| shape.mask(m.angle).slot_offsets())
            .filter(|o| !o.is_empty())
            .unwrap_or_else(|| {
                (0..8u8)
                    .filter_map(|d| {
                        let s = m.cell.step(Direction::new(d))?;
                        Some((
                            i32::from(s.x) - i32::from(m.cell.x),
                            i32::from(s.y) - i32::from(m.cell.y),
                        ))
                    })
                    .collect()
            });
        let size = i32::from(self.grid.size());
        offsets
            .into_iter()
            .filter_map(|(dx, dy)| {
                let (x, y) = (i32::from(m.cell.x) + dx, i32::from(m.cell.y) + dy);
                let inside = (0..size).contains(&x) && (0..size).contains(&y);
                inside.then(|| Cell::new(x as u16, y as u16))
            })
            .collect()
    }

    /// Whether the player's avatar stands within the claim's range of `object` (`0x006B8D60`'s
    /// first test, [`World::claim_monument`]'s `claim_range`): the right click's instant claim is
    /// tried only then, so a click on a stone out of reach is a plain walk order.
    pub fn claim_in_range(&self, player: u16, object: u16) -> bool {
        let Some(monument) = self.rts.monuments.get(&object) else {
            return false;
        };
        let Some(avatar) = self.avatar_of(player) else {
            return false;
        };
        let Some(me) = self.figure(avatar) else {
            return false;
        };
        engine_distance(me.cell, monument.cell) <= self.rules.claim_range
    }

    /// The monuments `player` holds, in the slot table's object-id order: the race monuments
    /// only (`0x303..=0x308`), so a bindstone (`0x301`) and the hero monument (`0x309`), which
    /// answer no race ([`Monument::race`]), are not in the list. This is the enumeration a
    /// mod's mass recall reads (`SFSF.Monuments.Owned`); the engine keeps no such list and
    /// walks its slots (the users of 0x006B9D30 read the slots, SAVE-01-T28).
    pub fn owned_monuments(&self, player: u16) -> Vec<(u16, Cell)> {
        self.rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == player && self.monument_slot_race(m).is_some())
            .map(|(id, m)| (*id, m.cell))
            .collect()
    }

    /// `0xFC9`: the player claims a free monument or bindstone (0x006B8D60, 0x006B9D30). The
    /// validator's first test is the slot's owner: a held slot is refused ([`ClaimError::Held`],
    /// no error byte), and for a free one it tests the player's avatar (within
    /// `rts.claim_range`) and the enemies near it ([`World::monument_guard`]). A held stone is
    /// emptied by blows and reset to nobody's first (RTS-01-48). Produced figures walk to the
    /// exit cell 6 cells out on the side the monument faces away from, and `IsMonumentInUse`
    /// holds for it. The claim fires the open-ended record `kGdEffectMonumentClaimed` (RTS-01-109)
    /// and adds the object to the player's monument list (0x006A1700). **It does not touch the
    /// player's bind point list or active point** (0x006B9D30 calls neither DB vt+0x138 nor
    /// vt+0x19C): a bindstone becomes the respawn point through the Bind button, command `0x1F95`
    /// ([`World::bind_stone`], CAMPAIGN-01-13/15).
    pub fn claim_monument(&mut self, player: u16, object: u16) -> Result<(), ClaimError> {
        let m = self
            .rts
            .monuments
            .get(&object)
            .ok_or(ClaimError::NoSuchMonument)?;
        // The validator's first test (0x006B8D60, the owner read 0x00755060): a slot with an
        // owner is refused at once, with no error byte. Its power is emptied by blows and the
        // reset 0x006BB6E0 leaves it nobody's (RTS-01-48); only then is it claimable. (The Bind
        // button is not this command: 0x1F95 -> 0x00627BF0 has its own handler and no validator.)
        if m.owner != 0 {
            return Err(ClaimError::Held);
        }
        let cell = m.cell;
        let kind = m.kind;
        let avatar = self.avatar_of(player).ok_or(ClaimError::NoAvatar)?;
        let me = self.figure(avatar).ok_or(ClaimError::NoAvatar)?.clone();
        if engine_distance(me.cell, cell) > self.rules.claim_range {
            return Err(ClaimError::TooFar);
        }
        if self.monument_guard(&me, object).is_some() {
            return Err(ClaimError::EnemiesNear);
        }
        // A player who already holds a monument pays for another with rune power (0x00726CE0
        // counts the player's slots that are not bindstones).
        let held = self
            .rts
            .monuments
            .values()
            .any(|m| m.owner == player && !m.is_bindstone());
        if held {
            let e = self
                .rts
                .power
                .entry(player)
                .or_insert((POWER_MAX, POWER_MAX));
            e.0 = e.0.saturating_sub(EXTRA_MONUMENT_POWER);
            e.1 = e.1.saturating_sub(EXTRA_MONUMENT_POWER);
        }
        self.add_claimed_monument(player, object, cell);
        // The slot's power (0x006B9D30's argument to 0x00755740): the race's medium headquarters
        // life (0x006C6900 picks the type, 0x006684A0 its life), times the avatar's level factor
        // 0x0066F0B0 over 100; a bindstone's is half the small headquarters' life, race -1 read
        // as 1 (claim_power).
        let power = self.claim_power(kind, me.level);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            write_slot_power(m, power);
        }
        // A free slot has no waiting figures to hand over (the owner test refused a held one),
        // so the claim passes `queue_too` false; a grant hands them over.
        self.hand_over_monument(player, object, false);
        // The claim's record (0x006B9D30 -> 0x006DC880 with 0x15): source and target the special
        // itself, no length, and the slot keeps the returned id (+0x10, 0x00755720) until a
        // reset stops it (0x006BB6E0 -> 0x006BDBC0 -> 0x006DCAA0). The drawing side keys the row
        // by the special's kind (`HumanMonumentClaimed` .. `HeroMonumentClaimed`, EFFECT-02-07).
        // A slot keeps one record; a claim over a held slot stops the record it still carries
        // (ours: the slot's id is overwritten, its old record is not looked up again).
        self.stop_claim_effect(cell);
        self.add_visual_effect(
            effect_kind::MONUMENT_CLAIMED,
            0,
            EffectAt::Cell(cell),
            EffectAt::Cell(cell),
            0,
        );
        Ok(())
    }

    /// Add `object` to `player`'s monument list (0x006A1700, called by the claim 0x006B9D30 and
    /// by the bind hand-over 0x006BAFB0): no duplicate for the same player and cell; the list is
    /// kept in the order of the slot table (object id, then player), not in the order the player
    /// got them (SAVE-01-T28), so a loaded world holds the same list. (The engine's own vector at
    /// player record `+0x151` appends; a hand-over takes nothing out, a reset removes the object
    /// through 0x006A1E50.)
    pub fn add_claimed_monument(&mut self, player: u16, object: u16, cell: Cell) {
        if self
            .claimed_monuments
            .iter()
            .any(|m| m.player == player && m.cell == cell)
        {
            return;
        }
        let at = {
            let slot_of = |at_cell: Cell| {
                self.rts
                    .monuments
                    .iter()
                    .find(|(_, m)| m.cell == at_cell)
                    .map(|(id, _)| *id)
            };
            self.claimed_monuments
                .iter()
                .position(|m| slot_of(m.cell).is_some_and(|id| (id, m.player) > (object, player)))
                .unwrap_or(self.claimed_monuments.len())
        };
        self.claimed_monuments
            .insert(at, crate::world::ClaimedMonument { cell, player });
    }

    /// Stop the running slot effect of the special in `cell`: the claim record 0x15
    /// (`MONUMENT_CLAIMED`, 0x006B9D30) or the bind record 0x1A (`PLAYER_BIND`, 0x006BAFB0)
    /// kept in the slot's +0x10 and stopped through 0x006DCAA0 (RTS-01-109).
    fn stop_claim_effect(&mut self, cell: Cell) {
        let tick = self.tick;
        let keys: Vec<u32> = self
            .visual_effects
            .iter()
            .filter(|(_, r)| {
                matches!(
                    r.kind,
                    effect_kind::MONUMENT_CLAIMED | effect_kind::PLAYER_BIND
                ) && r.target == EffectAt::Cell(cell)
                    && r.stopped.is_none()
            })
            .map(|(key, _)| key)
            .collect();
        for key in keys {
            self.visual_effects.stop(key, tick);
        }
    }

    /// Whether the special slot in `cell` carries a running slot effect (+0x10 non-zero,
    /// 0x00754E80): the claim record 0x15 or the bind record 0x1A. This is the one test
    /// 0x006BAFB0 makes before spawning its own record, setting the owner and writing 1000.
    fn slot_effect_running(&self, cell: Cell) -> bool {
        self.visual_effects.iter().any(|(_, r)| {
            matches!(
                r.kind,
                effect_kind::MONUMENT_CLAIMED | effect_kind::PLAYER_BIND
            ) && r.target == EffectAt::Cell(cell)
                && r.stopped.is_none()
        })
    }

    /// The slot power a claim of `kind` by a level-`level` avatar writes (0x006B9D30): the
    /// race's medium headquarters life, or for a bindstone (`0x301`) the small headquarters'
    /// life halved, scaled by the level table's `HealthFactor` over 100. 0x0071D810 maps a
    /// bindstone to `-1`, read as race 1 (human: small HQ 2); the halving happens before the
    /// multiply (`life >> 1 * factor / 100`). Without the tables (fixtures) the same number
    /// stands in ([`BINDSTONE_POWER`]).
    fn claim_power(&self, kind: u16, level: u8) -> u16 {
        let Some(catalog) = self.rts.catalog.as_ref() else {
            return BINDSTONE_POWER;
        };
        let bindstone = kind == 0x301;
        let race = catalog.race_of_monument(kind).unwrap_or(1);
        let Some((small, medium, _)) = catalog
            .headquarters(race)
            .or_else(|| HEADQUARTERS.get(usize::from(race).wrapping_sub(1)).copied())
        else {
            return BINDSTONE_POWER;
        };
        let building = if bindstone { small } else { medium };
        let life = u32::from(
            catalog
                .buildings
                .get(&building)
                .map_or(BINDSTONE_POWER, |b| b.life),
        );
        let factor = u32::from(catalog.health_factor.get(&level).copied().unwrap_or(100));
        let scaled = if bindstone { life >> 1 } else { life } * factor;
        (scaled / 100).min(u32::from(u16::MAX)) as u16
    }

    /// Give `player` a monument or bindstone outright, without the claim's validator (the
    /// fixtures and tools; the engine's counterpart is a script-side owner change if any —
    /// ours). The same handover as [`World::claim_monument`]: the exit cell, the queue's
    /// waiting figures, and the bindstone's bind point on the new owner's list.
    pub fn grant_monument(&mut self, player: u16, object: u16) -> Result<(), ClaimError> {
        let Some(kind) = self.rts.monuments.get(&object).map(|m| m.kind) else {
            return Err(ClaimError::NoSuchMonument);
        };
        let level = self
            .avatar_of(player)
            .and_then(|a| self.figure(a))
            .map_or(1, |f| f.level);
        let power = self.claim_power(kind, level);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            // A slot nobody held yet is as powerful as a claimed one; any other keeps its pair.
            if m.power == SLOT_POWER_START && m.power_max == SLOT_POWER_START {
                write_slot_power(m, power);
            }
        }
        self.hand_over_monument(player, object, true);
        Ok(())
    }

    /// The owner change shared by the claim and the grant (ours; the engine's scripts set no
    /// owner directly): the slot's owner and exit cell, the queue's waiting figures (when
    /// `queue_too` and the owner changes; the claim leaves an unowned slot's queue alone) and the
    /// `Claimed` event. It does **not** touch the player's bind points: 0x006B9D30 calls neither
    /// DB vt+0x138 nor vt+0x19C, so claiming a bindstone does not make it a bind point; the bind
    /// hand-over (0x006BAFB0) adds a stone to the player's monument list and never the reverse.
    fn hand_over_monument(&mut self, player: u16, object: u16, queue_too: bool) {
        let Some(m) = self.rts.monuments.get(&object) else {
            return;
        };
        let (cell, angle, taken_from) = (m.cell, m.angle, m.owner);
        let exit = self.exit_of(cell, angle);
        let mut waiting = Vec::new();
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.owner = player;
            m.exit = exit;
            self.rts.rally_follow.remove(&object);
            if queue_too && taken_from != player {
                // An avatar stays its player's.
                waiting = m
                    .queue
                    .iter()
                    .filter(|p| !matches!(p.item, ProductionItem::Avatar(_)))
                    .map(|p| p.figure)
                    .collect();
            }
        }
        // The economy handover: the waiting figures of a taken monument serve the taker now.
        for w in waiting {
            if let Some(f) = self.figure_mut(w) {
                f.owner = player;
            }
        }
        self.rts.events.push(RtsEvent::Claimed { player, object });
    }

    /// The `0xFF0` restore pass (`0x006BAFB0`, sent by 0x00627BF0 when command 0x1F95 binds a
    /// stone): for every bind point of `player` on this map that names a `0x301` bindstone,
    /// add the stone to the player's claimed list (0x006A1700, no owner or hostile test) and,
    /// **only when the slot's effect field (+0x10, 0x00754E80) is empty**, spawn the held
    /// `kGdEffectPlayerBind` record (0x1A, length 0, 0x006DC880), hand the stone to `player`
    /// (0x00755790) and set its slot power through 0x00755740 to [`BINDSTONE_POWER`] (1000);
    /// else the owner and power pair stay as they are (a freshly claimed stone keeps its
    /// 0x006B9D30 claim power, and a stone another clan holds stays theirs). The 20-tick
    /// figure-to-stone bind burst (`RtsEvent::BindstoneBound`) is raised for every listed
    /// stone. The body has no owner test (0x00755060), power test or hostile guard before the
    /// handover. Returns the bindstones touched.
    pub fn restore_bindstones(&mut self, player: u16) -> Vec<u16> {
        self.restore_bindstones_with(player, false)
    }

    /// Sim command `0xFF0` (0x00756260 -> 0x006BAFB0), the bind hand-over: the Bind button sends it
    /// with flag 0 (0x00627BF0), every placement of the avatar on a map with flag 1 (0x00630340,
    /// `silent`). `silent` suppresses the 20-tick `kGdEffectPlayerBind` burst event; the claimed
    /// list entry, the effect gate and the owner/power writes are the same.
    pub(crate) fn run_bind_handover(&mut self, player: u16, silent: bool) {
        self.restore_bindstones_with(player, silent);
    }

    fn restore_bindstones_with(&mut self, player: u16, silent: bool) -> Vec<u16> {
        let cells: Vec<Cell> = self
            .bind_points_of(player)
            .iter()
            .filter(|p| self.is_this_map(p.platform))
            .map(|p| p.cell())
            .collect();
        let mut touched = Vec::new();
        for cell in cells {
            let Some(object) = self
                .rts
                .monuments
                .iter()
                .find(|(_, m)| m.cell == cell && m.is_bindstone())
                .map(|(id, _)| *id)
            else {
                continue;
            };
            // 0x006A1700 runs unconditionally for every listed stone.
            self.add_claimed_monument(player, object, cell);
            // The one gate: the slot's +0x10 effect id (0x00754E80). A slot with a running
            // effect keeps its owner and power pair; without one the 0x1A record, owner and
            // power 1000 are written.
            if !self.slot_effect_running(cell) {
                self.add_visual_effect(
                    effect_kind::PLAYER_BIND,
                    0,
                    EffectAt::Cell(cell),
                    EffectAt::Cell(cell),
                    0,
                );
                if let Some(m) = self.rts.monuments.get_mut(&object) {
                    m.owner = player;
                    write_slot_power(m, BINDSTONE_POWER);
                }
            }
            if !silent {
                self.rts
                    .events
                    .push(RtsEvent::BindstoneBound { player, object });
            }
            touched.push(object);
        }
        touched
    }

    /// The cell 6 steps out on the side a monument faces away from, when it lies in the
    /// monument's sector (0x006B9D30).
    fn exit_of(&self, cell: Cell, angle: u16) -> Option<Cell> {
        Self::front_of(cell, angle).filter(|e| self.grid.sector(*e) == self.grid.sector(cell))
    }

    /// The cell 6 steps out of a monument's front, whatever its sector (0x00699E20): where a
    /// finished worker walks (0x006BEC60).
    fn front_of(cell: Cell, angle: u16) -> Option<Cell> {
        let away = Direction::new(facing(angle).index().wrapping_sub(4) & 7);
        let mut exit = Some(cell);
        for _ in 0..EXIT_DISTANCE {
            exit = exit.and_then(|c| c.step(away));
        }
        exit
    }

    /// Give a monuments loaded as claimed its exit cell again.
    pub fn reset_monument_exit(&mut self, object: u16) {
        let Some((cell, angle)) = self.rts.monuments.get(&object).map(|m| (m.cell, m.angle)) else {
            return;
        };
        let exit = self.exit_of(cell, angle);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.exit = exit;
        }
    }

    /// The cell the claim's angle lays down for a slot — the engine's default exit (0x006B9D30).
    /// A rally point is exactly the exit cell differing from this (RTS-01-42).
    pub fn monument_default_exit(&self, object: u16) -> Option<Cell> {
        self.rts
            .monuments
            .get(&object)
            .and_then(|m| self.exit_of(m.cell, m.angle))
    }

    /// Command `0xFD4` (0x006BB250 with the tool's test 0x006B99A0): the player sets a monument's
    /// **rally point** — the cell its produced figures walk to. The engine stores it in the slot's
    /// exit cell (`+0x14`/`+0x16`, 0x007557A0), the very field the claim's default exit writes, so
    /// a new rally point replaces the old one and a claim replaces a rally point.
    ///
    /// The test accepts only the player's own monument of kind `0x303..=0x309` — the `0x301`
    /// bindstone is refused — and requires the destination to lie in the monument's own walk
    /// sector (0x006BC930 compares the cell table's sector word of the monument's cell with the
    /// destination's). A destination inside the sector but walled off is still accepted; the
    /// produced figure's walk then fails the ordinary way.
    pub fn set_rally_point(
        &mut self,
        player: u16,
        object: u16,
        cell: Cell,
    ) -> Result<(), RallyError> {
        let Some(m) = self.rts.monuments.get(&object) else {
            return Err(RallyError::NoSuchMonument);
        };
        if m.is_bindstone() {
            return Err(RallyError::Bindstone);
        }
        if m.owner != player {
            return Err(RallyError::NotOwner);
        }
        if self.grid.sector(cell) != self.grid.sector(m.cell) {
            return Err(RallyError::OtherSector);
        }
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.exit = Some(cell);
        }
        // A rally point on the ground replaces a rally flag on a figure.
        self.rts.rally_follow.remove(&object);
        Ok(())
    }

    /// The rally flag on a figure (ours, the RallyFollow idea, RTS-01-45): the monument's exit cell
    /// follows `figure` while it lives, so the figures the monument produces walk to wherever
    /// that figure stands and stop beside it. The same tests as the rally point: the player's own
    /// non-bindstone monument; the target must be a living figure of the player's (the flag is
    /// put on an own unit) standing in the monument's walk sector.
    pub fn set_rally_follow(
        &mut self,
        player: u16,
        object: u16,
        figure: u16,
    ) -> Result<(), RallyError> {
        let Some(target) = self
            .figure(figure)
            .filter(|f| crate::spells::alive(f) && f.owner == player)
        else {
            return Err(RallyError::NoSuchFigure);
        };
        let at = target.cell;
        self.set_rally_point(player, object, at)?;
        self.rts.rally_follow.insert(object, figure);
        Ok(())
    }

    /// The monument's rally flag follows its figure: the exit cell becomes the figure's cell
    /// while the figure lives and stands in the monument's sector; when it dies the flag stays
    /// at the last position and the follow ends.
    fn follow_rally_flag(&mut self, object: u16) {
        let Some(&figure) = self.rts.rally_follow.get(&object) else {
            return;
        };
        let at = self
            .figure(figure)
            .filter(|f| crate::spells::alive(f))
            .map(|f| f.cell);
        let Some(at) = at else {
            self.rts.rally_follow.remove(&object);
            return;
        };
        let Some(m) = self.rts.monuments.get(&object) else {
            self.rts.rally_follow.remove(&object);
            return;
        };
        if self.grid.sector(at) == self.grid.sector(m.cell) {
            if let Some(m) = self.rts.monuments.get_mut(&object) {
                m.exit = Some(at);
            }
        }
    }

    /// A produced army unit of a monument whose rally flag stands on a figure takes the follower
    /// behaviour toward it (ours, RTS-01-45, owner 2026-11-25: the flag on a character activates
    /// the follower AI for every unit the building produces). It is the ordinary follow state of
    /// 0x006B6D10 (`set_follow`: master + FOLLOW flag), so the idle job keeps the unit beside the
    /// character; a workers' release is left alone (a worker looks for work, not for a master).
    fn follow_rally_figure(&mut self, object: u16, produced: Production) {
        if !matches!(produced.item, ProductionItem::Unit(_)) {
            return;
        }
        let Some(&master) = self.rts.rally_follow.get(&object) else {
            return;
        };
        if self.figure(master).is_some_and(crate::spells::alive) {
            self.set_follow(produced.figure, Some(master));
        }
    }

    /// Whether `cell` would take a rally point for `object`: the rally tool's own test
    /// (0x006B99A0) without the write — the player's own non-bindstone monument whose cell and the
    /// destination share a walk sector. The cursor (0x00A37920) and the click (0x00A36C70) ask it
    /// before [`World::set_rally_point`].
    pub fn rally_allowed(&self, player: u16, object: u16, cell: Cell) -> bool {
        self.rts.monuments.get(&object).is_some_and(|m| {
            !m.is_bindstone()
                && m.owner == player
                && self.grid.sector(cell) == self.grid.sector(m.cell)
        })
    }

    /// The creature a race's workers (and creature-less army units) are made from: the player's
    /// worker rune for the race on the rune board (HERO-01-03; the client sends its figure
    /// template, 0x00624B90 / 0x00624FE0), else the race's lowest-level worker rune of the item
    /// table (a world without a board). The board is asked for the race's **rune** race, which a
    /// race row names when it has one (RACE-NEW 33; a copied faction's own numbering, 7 and up)
    /// and which is otherwise the engine's ([`World::worker_item`]).
    pub(crate) fn rune_creature(&self, player: u16, race: u8) -> u16 {
        let on_board = self.worker_item(player, race).and_then(|item| {
            self.heroes
                .catalog
                .as_ref()
                .and_then(|c| c.item(item))
                .map(|i| i.creo)
                .filter(|c| *c != 0)
        });
        on_board.unwrap_or_else(|| {
            self.rts
                .catalog
                .as_ref()
                .map_or(HUMAN_WORKER_CREATURE, |c| c.worker_creature(race))
        })
    }

    /// The race of a creature (2005), else `fallback`.
    pub(crate) fn race_of_creature(&self, creo: u16, fallback: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.race_for_creature(creo, fallback))
            .filter(|r| *r != 0)
            .unwrap_or(fallback)
    }

    /// The engine race of a monument kind: the race table's rows first (RACE-NEW), then the
    /// shipped mapping (`objects::monument_race`), else the human race as the engine reads a
    /// bindstone's claim.
    pub(crate) fn race_of_kind(&self, kind: u16) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.race_of_monument(kind))
            .or_else(|| monument_race(kind))
            .unwrap_or(1)
    }

    /// How many workers of `race` the player has (0x00727F20's count: every live figure of the
    /// race the player owns, waiting inside included, but the army kinds 9..=12 and a tower's
    /// garrison shooter).
    ///
    /// The shooter is left out because its creation path (`0x006D9290` -> `0x0070002E`) is the
    /// only one that does not call `0x00727F20`, the counter's own step: a completed tower does
    /// not spend a worker slot, unlike a summoned figure. `0x00727F20` itself excludes only the
    /// army kinds and the special unit ids, so the flag is the difference.
    pub fn worker_count(&self, player: u16, race: u8) -> u16 {
        let n = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && f.owner == player
                    && f.race == race
                    && !self.is_army_figure(f)
                    && f.flags & figure_flags::TOWER == 0
                    && !uncounted_unit(self.engine_unit(f.unit_id))
            })
            .count();
        u16::try_from(n).unwrap_or(u16::MAX)
    }

    /// Whether `race` is a player race: one of the engine's six (1..=6) or a race the race table
    /// names (a mod race, RACE-NEW). The engine's own tests read `1..=6`; those races are
    /// unchanged, the limit above them is ours and comes from the table's rows.
    pub fn is_player_race(&self, race: u8) -> bool {
        (1..=6).contains(&race)
            || self
                .rts
                .catalog
                .as_ref()
                .is_some_and(|c| race != 0 && c.race_def(race).is_some())
    }

    /// Whether the population counter takes `f` as an army figure: the engine reads the figure
    /// kind byte, 9..=12 (0x005C1510); every unit-table figure carries kind 11 from its creation
    /// and a loaded one keeps what its record holds (FIG-STAT-T5, a merchant 17, COMBAT-01-32).
    /// src: 0x005C1510, 0x00727F20, save `udo~002_eloni.sav` (30 soldiers, kind 11).
    pub fn is_army_figure(&self, f: &Figure) -> bool {
        army_kind(f.job.task)
    }

    /// Whether `index` is a living warrior in the engine's sense: a figure on the board, not
    /// free or dead, whose kind byte is one of the army kinds 9..=12 (0x005C1510, the test
    /// `is_army_figure` makes). This is the read an SFSF plugin's mass recall makes of every
    /// figure near its monuments.
    pub fn is_warrior(&self, index: u16) -> bool {
        self.figure(index).is_some_and(|f| {
            !f.is_free()
                && !f.has_flag(figure_flags::DEAD)
                && !f.has_flag(figure_flags::RESERVED_ONLY)
                && self.is_army_figure(f)
        })
    }

    /// How many army figures the player has on a goods side (0x00727F20: kinds 9..=12 of the
    /// races of that side; a large unit counts three).
    pub fn army_count(&self, player: u16, side: usize) -> u16 {
        let n: usize = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && f.owner == player
                    && self.is_player_race(f.race)
                    && side_of_race(f.race) == side
                    && self.is_army_figure(f)
                    && !uncounted_unit(self.engine_unit(f.unit_id))
            })
            .map(|(_, f)| {
                if triple_unit(self.engine_unit(f.unit_id)) {
                    3
                } else {
                    1
                }
            })
            .sum();
        u16::try_from(n).unwrap_or(u16::MAX)
    }

    /// The worker cap of a race for the player ([`worker_cap`] over its complete buildings).
    pub fn worker_cap_of(&self, player: u16, race: u8) -> u16 {
        // The race's headquarters: its own row when the database carries one (RACE-NEW), else
        // the engine's hard-coded table.
        let complete = |kind: u8| {
            self.rts
                .records
                .values()
                .any(|r| r.owner == player && r.kind == kind && r.is_complete())
        };
        match self.rts.catalog.as_ref().and_then(|c| c.headquarters(race)) {
            Some(hq) => worker_cap_with(hq, complete),
            None => worker_cap(race, complete),
        }
    }

    /// The army cap of a side: [`ARMY_CAP`] at the player's army level.
    pub fn army_cap_of(&self, player: u16, side: usize) -> u16 {
        let level = self
            .rts
            .army_level
            .get(&(player, side as u8))
            .copied()
            .unwrap_or(0);
        ARMY_CAP
            .get(usize::from(level))
            .copied()
            .unwrap_or(ARMY_CAP[0])
    }

    /// The highest army level a race's headquarters allows (0x00A46AC0): a **small**
    /// headquarters 4, a **medium** 6, a **large** 9; without one the upgrade is not offered.
    /// The engine tests the player's best headquarters of the unit's race (`0x006C6960`,
    /// `0x006C6900`, `0x006C68A0`) and compares the current level with 3, 5 or 8. A race's
    /// headquarters are its race-table row when the database carries one (RACE-NEW), else the
    /// engine's shipped table — a race neither knows stays at 0.
    pub fn army_level_limit(&self, player: u16, race: u8) -> u8 {
        let Some((small, medium, large)) = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.headquarters(race))
            .or_else(|| HEADQUARTERS.get(usize::from(race).wrapping_sub(1)).copied())
        else {
            return 0;
        };
        let complete = |kind: u8| {
            self.rts
                .records
                .values()
                .any(|r| r.owner == player && r.kind == kind && r.is_complete())
        };
        if complete(large) {
            9
        } else if complete(medium) {
            6
        } else if complete(small) {
            4
        } else {
            0
        }
    }

    /// A player's army level on a goods side (player byte `+0x14F + side`).
    pub fn army_level_of(&self, player: u16, side: usize) -> u8 {
        self.rts
            .army_level
            .get(&(player, side as u8))
            .copied()
            .unwrap_or(0)
    }

    /// Buy army level `level` for a goods side with food (0x007276D0): the player must be
    /// active, hold the level's food ([`ARMY_LEVEL_FOOD`], good 5 of that side) and be below the
    /// level; the level is set and the food spent. Returns whether it was bought.
    pub fn buy_army_level(&mut self, player: u16, side: usize, level: u8) -> bool {
        let Some(&cost) = ARMY_LEVEL_FOOD.get(usize::from(level)) else {
            return false;
        };
        if self.army_level_of(player, side) >= level {
            return false;
        }
        let food = crate::rts::goods::good::FOOD;
        let price = [(food, cost)];
        if !self.rts.stocks.get(player).affords(side, &price) {
            return false;
        }
        self.rts.stocks.get_mut(player).spend(side, &price);
        self.rts.army_level.insert((player, side as u8), level);
        true
    }

    /// The production workers of `race` in `category` (player slot `+0x139 + race * 3 + k`,
    /// raised when a worker starts at a production building, 0x006EDA00).
    pub fn producers(&self, player: u16, race: u8, category: u8) -> u8 {
        self.rts
            .production_workers
            .get(&(player, race, category))
            .copied()
            .unwrap_or(0)
    }

    /// Whether the player could start an army unit now (0x00702310 without the stock test): its
    /// required buildings (2001) stand complete and every good of its cost has a producer.
    /// Returns the extra production ticks.
    fn unit_requirements(
        &self,
        player: u16,
        race: u8,
        def: &crate::rts::catalog::ArmyUnitDef,
    ) -> Result<u16, QueueError> {
        // Developer tool: the requirements are waived for the players who asked (docs/DEVMENU.md).
        let ignore = self.rts.dev_ignore_requirements.contains(&player);
        let have_all = def.requires.iter().all(|&b| {
            self.rts
                .records
                .values()
                .any(|r| r.owner == player && u16::from(r.kind) == b && r.is_complete())
        });
        if !have_all && !ignore {
            return Err(QueueError::MissingBuilding);
        }
        let engine_race = self.engine_race(race);
        match unit_extra_ticks(engine_race, &def.cost, |k| self.producers(player, race, k)) {
            Some(extra) => Ok(extra),
            None if ignore => Ok(0),
            None => Err(QueueError::NoProducer),
        }
    }

    /// `0xFB2` (worker, 0x006BA2A0) and `0xFA5` (army unit, 0x006BB290): queue a production at
    /// the player's monument. Refused unless the player owns the slot and it queues fewer than
    /// [`MAX_QUEUE`] (0x006B9380); a worker also needs room under the race's [`worker_cap`], an
    /// army unit room under the side's [`ARMY_CAP`], its required buildings, a producer for each
    /// good (0x00702310) and its cost, which is paid now (0x00702237, 0x00702B3F). The figure is
    /// created at once, waiting inside.
    pub fn queue_production(
        &mut self,
        player: u16,
        object: u16,
        item: ProductionItem,
    ) -> Result<u16, QueueError> {
        if let ProductionItem::Hero(slot) = item {
            use crate::heroes::SummonError as S;
            return self.summon_hero(player, object, slot).map_err(|e| match e {
                S::NoSuchMonument => QueueError::NoSuchMonument,
                S::NotOwner => QueueError::NotOwner,
                S::QueueFull => QueueError::QueueFull,
                S::NoFreeSlot => QueueError::NoFreeSlot,
                S::NoRune | S::AlreadySummoned => QueueError::UnknownUnit,
            });
        }
        let m = self
            .rts
            .monuments
            .get(&object)
            .ok_or(QueueError::NoSuchMonument)?;
        if m.owner != player {
            return Err(QueueError::NotOwner);
        }
        if m.queue.len() >= MAX_QUEUE {
            return Err(QueueError::QueueFull);
        }
        let monument_race = self.race_of_kind(m.kind);
        let creo = self.rune_creature(player, monument_race);
        let (figure, creo) = match item {
            ProductionItem::Worker => {
                let race = self.race_of_creature(creo, monument_race);
                if self.worker_count(player, race) >= self.worker_cap_of(player, race) {
                    return Err(QueueError::TooManyWorkers);
                }
                (self.worker_figure(creo, player, race), creo)
            }
            ProductionItem::Unit(unit) => {
                let def = self
                    .rts
                    .catalog
                    .as_ref()
                    .and_then(|c| c.army.get(&unit).cloned())
                    .ok_or(QueueError::UnknownUnit)?;
                let creo = if def.creo_id != 0 { def.creo_id } else { creo };
                let race = self.race_of_creature(creo, monument_race);
                let side = side_of_race(race);
                if self.army_count(player, side) >= self.army_cap_of(player, side) {
                    return Err(QueueError::ArmyFull);
                }
                self.unit_requirements(player, race, &def)?;
                let cost: Vec<(u8, u16)> = def.cost.iter().copied().take(4).collect();
                if !self.rts.stocks.get(player).affords(side, &cost) {
                    return Err(QueueError::CannotAfford);
                }
                // The advancements swap the unit after the checks (0x006BB290 -> 0x006FA4A3):
                // the figure is the upgraded unit's and the payment is its row's (0x00702B3F).
                let trained = self.upgraded_unit(player, race, unit);
                let pay: Vec<(u8, u16)> = if trained == unit {
                    cost
                } else {
                    self.rts
                        .catalog
                        .as_ref()
                        .and_then(|c| c.army.get(&trained))
                        .map(|d| d.cost.iter().copied().take(4).collect())
                        .unwrap_or_default()
                };
                let figure = self.army_figure(player, race, trained, creo);
                self.free_slot().ok_or(QueueError::NoFreeSlot)?;
                self.rts.stocks.get_mut(player).spend(side, &pay);
                (figure, creo)
            }
            ProductionItem::Hero(_) | ProductionItem::Avatar(_) => {
                return Err(QueueError::UnknownUnit)
            }
        };
        // The order carries the race monument's board place; the figure keeps it (0x006B6FB0)
        // and so does the queue entry (0x0071C440's fourth argument) - RTS-01-44.
        let place = self
            .rts
            .monuments
            .get(&object)
            .and_then(|m| race_place(self.engine_monument(m.kind)))
            .unwrap_or(0);
        let mut figure = figure;
        figure.board_place = place;
        let slot = self.free_slot().ok_or(QueueError::NoFreeSlot)?;
        self.insert(slot, figure);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.queue.push_back(Production {
                figure: slot,
                item,
                creo,
                tag: place,
            });
        }
        // The player's resource bank flag (player byte `+0x131`, 0x006BA2A0): a worker of a
        // light race sets bit 0, one of a dark race bit 1; the HUD shows that side's goods.
        if matches!(item, ProductionItem::Worker) {
            let race = self.race_of_creature(creo, monument_race);
            let bit = if side_of_race(race) == 0 { 1 } else { 2 };
            *self.rts.banks.entry(player).or_default() |= bit;
        }
        Ok(slot)
    }

    /// Give back what a dropped or cancelled production paid: an army unit's cost (0x00702823).
    fn refund(&mut self, player: u16, p: Production) {
        if let ProductionItem::Unit(unit) = p.item {
            let cost = self
                .rts
                .catalog
                .as_ref()
                .and_then(|c| c.army.get(&unit).map(|d| d.cost.clone()))
                .unwrap_or_default();
            let race = self.race_of_creature(p.creo, 1);
            let stock = self.rts.stocks.get_mut(player);
            for (g, n) in cost.into_iter().take(4) {
                stock.add(side_of_race(race), g, u32::from(n));
            }
        }
    }

    /// A new worker waiting inside: the rune's creature, job 1 Nothing, kind 2 [trace T-001],
    /// armour 5 per level (0x007006FE) and the race's worker body in the chest slot
    /// (0x006F83D0).
    fn worker_figure(&self, creo: u16, player: u16, race: u8) -> Figure {
        let mut f = self.creature_figure(creo, player, race);
        f.job.task = task::WORKER;
        f.stats.get_mut(AttributeId::Armor).base = u16::from(f.level) * WORKER_ARMOR_PER_LEVEL;
        if let Some(units) = &self.units {
            units.derive_life_mana(&mut f, false);
        }
        let engine = self.engine_race(race);
        let body = self.worker_body(race);
        dress_worker(&mut f, body, false);
        // A kind-2 figure is made with the race's hand tool (0x006F6082 calls 0x006FD767).
        crate::rts::workers::give_tools(
            self.units.as_deref(),
            &mut f,
            engine,
            crate::rts::workers::HAND_TOOL,
            0,
        );
        f
    }

    /// A worker of `player` already out in the world, idle, on the free standing cell nearest
    /// `near`: the figure a monument's production makes, with no monument, queue, cost or cap. A
    /// fixture for a two-peer test (NET-01-34); every peer that calls it on the same
    /// world gets the same worker. `None` when there is no free cell or figure slot.
    pub fn place_free_worker(&mut self, player: u16, race: u8, near: Cell) -> Option<u16> {
        let creo = self.rune_creature(player, race);
        let race = self.race_of_creature(creo, race);
        let cell = self.free_standing_near(near, 1, self.rules.bind_search_radius)?;
        let mut figure = self.worker_figure(creo, player, race);
        // The production's figure waits inside (reserved, no cell); out here it keeps the
        // civilian's idle job 1 it waits with.
        figure.flags &= !figure_flags::RESERVED_ONLY;
        figure.cell = cell;
        let slot = self.free_slot()?;
        self.insert(slot, figure);
        let bit = if side_of_race(race) == 0 { 1 } else { 2 };
        *self.rts.banks.entry(player).or_default() |= bit;
        Some(slot)
    }

    /// A new army unit: the unit table's figure (equipment, armour) with the level and
    /// attributes of the creature the production carries (the race's worker rune creature for
    /// the units whose 2024 `CreoID` is 0: the client sends the rune's figure template with the
    /// unit id, 0x00624FE0).
    fn army_figure(&self, player: u16, race: u8, unit: u16, creo: u16) -> Figure {
        let body = self.creature_figure(creo, player, race);
        let built = self
            .units
            .as_ref()
            .and_then(|u| u.build_figure(unit, Cell::default(), player, 0));
        let mut f = match (built, &self.units) {
            (Some(mut f), Some(units)) => {
                for id in AttributeId::ALL {
                    if id != AttributeId::Armor {
                        f.stats.get_mut(id).base = body.stats.get(id).base;
                    }
                }
                f.level = body.level;
                f.race = race;
                units.derive_life_mana(&mut f, false);
                units.arm(&mut f, true);
                f
            }
            (None, Some(units)) => {
                let mut f = body;
                if !units.dress_army_unit(&mut f, unit) {
                    f.unit_id = unit;
                }
                f
            }
            _ => {
                let mut f = body;
                f.unit_id = unit;
                f
            }
        };
        // FIG-JOB-47: the armour base of the unit row at the finished figure's level (the
        // body's creature level), by the engine race the monument's figure carries.
        if let Some(units) = &self.units {
            let race = self.engine_race(race);
            if let Some(base) = units.placed_armor_base(unit, f.level, race) {
                f.stats.armor.base = base;
            }
        }
        f.job.task = 11;
        self.wait_inside(&mut f);
        f
    }

    /// The figure a monument of `engine_race` makes for the army unit `unit` (the same body
    /// [`World::queue_production`] creates, owner 0), for a tooltip's numbers: nothing is put into
    /// the world. `None` for a unit the army table lacks.
    pub fn army_unit_preview(&self, unit: u16, engine_race: u8) -> Option<Figure> {
        let catalog = self.rts.catalog.as_ref()?;
        let def = catalog.army.get(&unit)?;
        let creo = if def.creo_id != 0 {
            def.creo_id
        } else {
            *catalog.worker_runes.get(&engine_race)?
        };
        let race = self.race_of_creature(creo, engine_race);
        Some(self.army_figure(0, race, unit, creo))
    }

    /// A figure from a creature row's attribute bases (chunk 2005), waiting inside.
    pub(crate) fn creature_figure(&self, creo: u16, player: u16, race: u8) -> Figure {
        let (level, _) = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.creatures.get(&creo).copied())
            .unwrap_or((1, race));
        let mut f = Figure {
            race,
            level: level.max(1),
            owner: player,
            // The body's creature row (chunk 2005), the creation's +0x208 (0x006B68D0): a
            // monument production's body keeps the rune creature it was made from.
            creature: creo,
            ..Figure::default()
        };
        let bases = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.creature_bases.get(&creo).copied());
        match bases {
            Some(b) => {
                for id in AttributeId::ALL {
                    if let Some(&v) = b.get(id as usize) {
                        f.stats.get_mut(id).base = v;
                    }
                }
            }
            None => {
                // The T-001 worker's blocks, for a world without the tables.
                for id in AttributeId::ALL {
                    f.stats.get_mut(id).base = 25;
                }
                f.stats.get_mut(AttributeId::ResistFire).base = 20;
                f.stats.get_mut(AttributeId::ResistIce).base = 20;
                f.stats.get_mut(AttributeId::ResistBlack).base = 30;
                f.stats.get_mut(AttributeId::ResistMind).base = 30;
                for id in [
                    AttributeId::WalkSpeed,
                    AttributeId::FightSpeed,
                    AttributeId::CastSpeed,
                ] {
                    f.stats.get_mut(id).base = 100;
                }
            }
        }
        if let Some(units) = &self.units {
            units.derive_life_mana(&mut f, false);
        }
        self.wait_inside(&mut f);
        f
    }

    /// Free the slot of a figure that never came out of the monument.
    pub(crate) fn discard(&mut self, slot: u16) {
        if let Some(f) = self.figure_mut(slot) {
            *f = Figure {
                owner: crate::buildings::NO_OWNER,
                ..Figure::default()
            };
        }
        self.rts.workers.remove(&slot);
    }

    /// Take a waiting figure out of a monument's queue without releasing it.
    pub(crate) fn leave_monument(&mut self, figure: u16, object: u16) {
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            let first = m.queue.front().is_some_and(|p| p.figure == figure);
            m.queue.retain(|p| p.figure != figure);
            if first {
                m.progress = 0;
                m.duration = 0;
            }
        }
    }

    /// Wait inside the monument (a figure queued at a monument, HERO-01 too).
    pub(crate) fn wait_inside_monument(&self, f: &mut Figure) {
        self.wait_inside(f);
    }

    /// Wait inside the monument: job 1 Nothing with its table dwell [trace T-001: 5].
    fn wait_inside(&self, f: &mut Figure) {
        let dwell = self.jobs.dwell(JobId::NOTHING).max(1);
        f.cell = Cell::default();
        f.destination = Cell::default();
        f.flags |= figure_flags::RESERVED_ONLY;
        f.job.id = JobId::NOTHING;
        f.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        f.job.pathing_mode = 1;
        f.countdown = dwell;
        f.anim_length = dwell;
    }

    /// The monument pass (0x006BE750 and 0x006BEC60), each tick, after the rune power's
    /// regeneration step (0x007283F0): the slot timers count down and every claimed slot works
    /// on the front of its queue. A production starts when nothing is in progress. A worker
    /// takes [`WORKER_POWER`] and lasts [`worker_production_ticks`]; an army unit lasts its
    /// creature's spawn ticks plus [`unit_extra_ticks`], and one whose buildings or producers
    /// are gone is dropped, its cost given back and its figure removed. The tick it starts
    /// counts; when it runs out the figure stands on the monument and runs to the exit cell
    /// (job 38, `RUN | 0x10`, figure flag `REDO`) [trace T-001: queued 6514 -> out 6543, the next
    /// 30 ticks later].
    pub fn monument_pass(&mut self) {
        let slot_timer = self.rules.slot_timer;
        if self.tick.is_multiple_of(self.rules.power_regen_period) {
            for (cur, max) in self.rts.power.values_mut() {
                *cur = (*cur + POWER_REGEN).min(*max);
            }
        }
        for m in self.rts.monuments.values_mut() {
            m.timer = m.timer.saturating_sub(1);
            if m.timer == 0 {
                m.timer = slot_timer;
                // The slot's lifetime step (0x006BE750): 2 % of the maximum, at least 1, capped
                // at the maximum: a struck slot heals back, and one a stronger avatar claims
                // again grows to its new maximum.
                let add = (u32::from(m.power_max) * u32::from(SLOT_POWER_REGEN_PERCENT) / 100)
                    .max(1)
                    .min(u32::from(u16::MAX)) as u16;
                m.power = m.power.saturating_add(add).min(m.power_max);
            }
        }
        // The deposits' regrowth and the tree list run between the timers and the production
        // (0x006BE720: 0x006BE750, 0x006BE810, 0x006BE8C0, 0x006BEA50, 0x006BEC60).
        self.resource_pass();
        let ids: Vec<u16> = self.rts.monuments.keys().copied().collect();
        for id in ids {
            let Some(m) = self.rts.monuments.get(&id) else {
                continue;
            };
            // A stone nobody holds still brings its avatar back (0x006BEC60 asks for no owner).
            let avatar = matches!(
                m.queue.front().map(|p| p.item),
                Some(ProductionItem::Avatar(_))
            );
            if m.owner == 0 && !avatar {
                continue;
            }
            self.follow_rally_flag(id);
            // A monument short of a fifth or more of its power does no work at all: nothing starts
            // and what runs stands still until it has healed (0x006BEC60 asks 0x00754C70).
            if self
                .rts
                .monuments
                .get(&id)
                .is_some_and(|m| !power_suffices(m.power, m.power_max))
            {
                continue;
            }
            if self.rts.monuments.get(&id).is_some_and(|m| m.progress == 0) {
                self.start_production(id);
            }
            let Some(m) = self.rts.monuments.get_mut(&id) else {
                continue;
            };
            if m.progress == 0 {
                continue;
            }
            m.progress -= 1;
            if m.progress == 0 {
                if let Some(p) = m.queue.pop_front() {
                    let (cell, exit, angle, owner, kind) =
                        (m.cell, m.exit, m.angle, m.owner, m.kind);
                    if matches!(p.item, ProductionItem::Avatar(_)) {
                        self.avatar_released(p.figure, cell, exit);
                        self.stat_unit_created(owner);
                        continue;
                    }
                    // A worker walks to the monument's front; only army units and heroes go to
                    // the rally cell (0x006BEC60).
                    let exit = match p.item {
                        ProductionItem::Worker => Self::front_of(cell, angle),
                        ProductionItem::Hero(_)
                        | ProductionItem::Unit(_)
                        | ProductionItem::Avatar(_) => exit,
                    };
                    let fallback = self.race_of_kind(kind);
                    self.end_unit_work(owner, p, fallback);
                    self.release(p.figure, cell, exit);
                    self.follow_rally_figure(id, p);
                    if let ProductionItem::Hero(slot) = p.item {
                        self.hero_appeared(owner, slot, p.figure, cell);
                    } else {
                        // The produced figure materialises on the monument (0x006BEC60): a worker
                        // and an army unit take `kGdEffectWorkerAppears` (8) on themselves for
                        // 0x14 = 20 ticks - the register's line-0 row, `MaterializeInMonument`,
                        // which fades the figure in inside its swirl and plays
                        // `spell_summon_worker`. A hero takes its own kind 10 above (HERO-01-05);
                        // a main character kind 28, which no production of ours makes
                        // (EFFECT-02-08).
                        let at = EffectAt::Figure(p.figure);
                        self.add_visual_effect(
                            effect_kind::WORKER_APPEARS,
                            0,
                            at,
                            at,
                            WORKER_APPEAR_TICKS,
                        );
                    }
                    self.rts.events.push(RtsEvent::Produced {
                        player: owner,
                        figure: p.figure,
                    });
                    self.stat_unit_created(owner);
                }
            }
        }
    }

    fn start_production(&mut self, id: u16) {
        loop {
            let Some(m) = self.rts.monuments.get(&id) else {
                return;
            };
            let owner = m.owner;
            let Some(front) = m.queue.front().copied() else {
                return;
            };
            let base = self
                .rts
                .catalog
                .as_ref()
                .map_or(DEFAULT_SPAWN_TICKS, |c| c.spawn_ticks(front.creo));
            let ticks = match front.item {
                ProductionItem::Worker => {
                    let (power, _) = self.rts.power_of(owner);
                    let e = self
                        .rts
                        .power
                        .entry(owner)
                        .or_insert((POWER_MAX, POWER_MAX));
                    e.0 = e.0.saturating_sub(WORKER_POWER);
                    Some(worker_production_ticks(base, power))
                }
                // A hero's summoning is scaled like a worker's and takes 10 units of rune power
                // (0x006BEC60, kind 9; HERO-01-05).
                ProductionItem::Hero(_) => {
                    let (power, _) = self.rts.power_of(owner);
                    let ticks = worker_production_ticks(base, power).max(1);
                    let at = m.cell;
                    self.hero_summoning_started(owner, at, ticks);
                    Some(ticks)
                }
                ProductionItem::Avatar(ticks) => Some(ticks.min(REBIRTH_TICKS_MAX)),
                ProductionItem::Unit(unit) => {
                    let def = self
                        .rts
                        .catalog
                        .as_ref()
                        .and_then(|c| c.army.get(&unit).cloned())
                        .unwrap_or_default();
                    let race = self.race_of_creature(front.creo, self.race_of_kind(m.kind));
                    let ticks = self
                        .unit_requirements(owner, race, &def)
                        .ok()
                        .map(|extra| base.saturating_add(extra));
                    // The production buildings its goods need have work now (0x007028E5).
                    if ticks.is_some() {
                        self.set_work_flags(owner, race, &def.cost, true);
                    }
                    ticks
                }
            };
            if let Some(ticks) = ticks {
                // Developer tool: a fast-build player's production ends on the next tick.
                let ticks = if self.rts.dev_fast_build.contains(&owner) {
                    1
                } else {
                    ticks
                };
                if let Some(m) = self.rts.monuments.get_mut(&id) {
                    m.progress = ticks.max(1);
                    m.duration = ticks.max(1);
                }
                return;
            }
            if let Some(m) = self.rts.monuments.get_mut(&id) {
                m.queue.pop_front();
            }
            self.refund(owner, front);
            self.discard(front.figure);
        }
    }

    /// An army unit's production ends (released, 0x006BEC60, or cancelled, 0x006BA090): the
    /// production buildings its goods needed have no work any more (0x00702A12).
    fn end_unit_work(&mut self, owner: u16, p: Production, fallback: u8) {
        let ProductionItem::Unit(unit) = p.item else {
            return;
        };
        let cost = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.army.get(&unit).map(|d| d.cost.clone()))
            .unwrap_or_default();
        let race = self.race_of_creature(p.creo, fallback);
        self.set_work_flags(owner, race, &cost, false);
    }

    pub(crate) fn release(&mut self, slot: u16, at: Cell, exit: Option<Cell>) {
        let Some(f) = self.figure_mut(slot) else {
            return;
        };
        f.cell = at;
        // No base point: a produced figure that has not fought has none (the fight start marks
        // it, 0x006FA35B; COMBAT-01-40 item 6). Writing `at` here made the new stand-down send
        // a produced worker to job 6 and lose its work order.
        f.destination = Cell::default();
        f.flags &= !figure_flags::RESERVED_ONLY;
        f.flags |= figure_flags::REDO;
        // The walk goes to the first standing place around the exit that no figure holds
        // (0x006BEC60 -> 0x0074EAE0 with rings 0..=15 and the strict flag) [trace T-001: the
        // workers of one queue walk to (188, 287), (188, 288), (187, 287), (189, 287) as the
        // cells before them are taken].
        let to = exit
            .map(|e| {
                self.standing_place(slot, e, RELEASE_RINGS, true)
                    .unwrap_or(e)
            })
            .unwrap_or(at);
        let Some(f) = self.figure_mut(slot) else {
            return;
        };
        f.job = JobRecord {
            id: JobId::GOTO,
            task: f.job.task,
            flags: job_flags::RUN_MODE | 0x10,
            pathing_mode: 1,
            walking_mode: 1,
            walk_to: (to.x, to.y),
            ..JobRecord::default()
        };
        f.countdown = 0;
    }

    /// The nearest standing place to `centre` within `rings` for figure `index` (0x0074EAE0):
    /// the cells in the engine's offset table order (0x006C1BA0, [`crate::spells::spiral`]) that
    /// are in the map, walkable, without a work mark (0x100) and in the figure's sector; `strict`
    /// also refuses every cell a figure stands on (cell flag 0x10, the figure's own cell
    /// included), else only the cells of figures in a standing job (0x006E3800).
    pub fn standing_place(
        &self,
        index: u16,
        centre: Cell,
        rings: u16,
        strict: bool,
    ) -> Option<Cell> {
        self.standing_place_from(index, centre, 0, rings, strict)
    }

    /// [`World::standing_place`] skipping the centre when `first_ring` is 1 (0x0074EAE0 with the
    /// rings `1..=rings`: the table from index 1).
    pub fn standing_place_from(
        &self,
        index: u16,
        centre: Cell,
        first_ring: u16,
        rings: u16,
        strict: bool,
    ) -> Option<Cell> {
        let own = self.figure(index)?.cell;
        let sector = self.grid.sector(own);
        let occupants = self.occupants(index);
        let size = i32::from(self.grid.size());
        let last = 4 * usize::from(rings) * (usize::from(rings) + 1);
        let skip = usize::from(first_ring.min(1));
        for &(dx, dy) in crate::spells::spiral().iter().take(last + 1).skip(skip) {
            let (x, y) = (
                i32::from(centre.x) + i32::from(dx),
                i32::from(centre.y) + i32::from(dy),
            );
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(c) = self.grid.cell(cell) else {
                continue;
            };
            if c.path_bits == 0 || c.flags & 0x0100 != 0 || c.sector != sector {
                continue;
            }
            let held = if strict {
                cell == own || occupants.contains_key(&cell)
            } else {
                occupants.get(&cell) == Some(&crate::path::Occupant::Stationary)
            };
            if !held {
                return Some(cell);
            }
        }
        None
    }

    /// Where the hero walks to claim a monument: the first standing place no figure holds
    /// around the monument's front (its exit cell, 6 steps out, RTS-01-04), which is within the
    /// claim range (engine distance 8 at Greyfell). Ours (draft): the client's walk order for the
    /// claim was not read; T-001's hero claimed from (193, 285), in front of the monument, and
    /// the monument's centre is where its workers appear.
    pub fn claim_spot(&self, hero: u16, object: u16) -> Option<Cell> {
        let m = self.rts.monuments.get(&object)?;
        let front = self.exit_of(m.cell, m.angle).unwrap_or(m.cell);
        self.standing_place(hero, front, 3, true)
            .or_else(|| Some(self.stand_near(hero, m.cell)))
    }

    /// A walkable cell by `cell` for figure `index` to walk to (the hero going to claim).
    pub fn stand_near(&self, index: u16, cell: Cell) -> Cell {
        let c = self.nudge(index, cell, 8);
        if c == Cell::new(0, 0) {
            cell
        } else {
            c
        }
    }

    /// Cancel the last queued production of a monument (0x006BA090): the figure waiting inside
    /// goes and an army unit's cost comes back; when it was the one in progress, its time stops
    /// and a worker gives back [`WORKER_REFUND`] rune power.
    pub fn cancel_production(&mut self, player: u16, object: u16) -> bool {
        let Some(m) = self.rts.monuments.get_mut(&object) else {
            return false;
        };
        if m.owner != player {
            return false;
        }
        // A rebirth is no order the player could take back.
        if matches!(
            m.queue.back().map(|p| p.item),
            Some(ProductionItem::Avatar(_))
        ) {
            return false;
        }
        let Some(p) = m.queue.pop_back() else {
            return false;
        };
        let (kind, in_progress) = (m.kind, m.queue.is_empty() && m.progress > 0);
        if m.queue.is_empty() {
            m.progress = 0;
        }
        let fallback = self.race_of_kind(kind);
        if in_progress && p.item == ProductionItem::Worker {
            let e = self
                .rts
                .power
                .entry(player)
                .or_insert((POWER_MAX, POWER_MAX));
            e.0 = (e.0 + WORKER_REFUND).min(e.1);
        }
        if in_progress {
            self.end_unit_work(player, p, fallback);
        }
        if let ProductionItem::Hero(slot) = p.item {
            self.hero_cancelled(player, slot, in_progress);
        }
        self.refund(player, p);
        self.discard(p.figure);
        true
    }

    /// `0xFCA`: the player gives up a monument or bindstone it holds (the Abandon button's
    /// confirmed click, UI-01-118; 0x00756530 -> 0x006BB190 -> 0x006BB6E0). Only the holder may
    /// (0x006BB190 compares the slot's owner with the sender). The slot reset clears the owner
    /// (0x00755790 with 0) and the slot's figure list (+0x24, the waiting productions, each
    /// removed through 0x006F0EF0), and a monument that is not a bindstone gives the player back
    /// [`EXTRA_MONUMENT_POWER`] of maximum rune power (0x006A2B10 with 10, capped at
    /// [`POWER_MAX`]). Ours: the waiting productions go as a cancel does
    /// ([`World::cancel_production`], with its refunds - 0x006F0EF0's removal mode 3 is not read
    /// further); the exit cell is dropped.
    ///
    /// **The last holder of a place (RTS-01-44).** Before the slot is cleared, every board place
    /// the monument holds that no other special of the player holds (0x006BDE30 counts the
    /// player's specials holding it; 1 = only this one) is unbound from the player's specials
    /// (0x006BBA20 -> 0x00754D90) and every living, not waiting figure of the player made for
    /// that place dies (0x006BBA20 with its kill flag set: owner, flags `& (RESERVED_ONLY |
    /// DEAD) == 0`, record `+0x1FC` = the place, then 0x006F4A57 with `0x7FFF` damage). A race
    /// monument's units and workers die so with the race's last monument; buildings are no
    /// figures and stay. The monument's list is then emptied (0x00754CA0). The reset stops the
    /// slot's claim record and raises its two events (RTS-01-111).
    pub fn release_monument(&mut self, player: u16, object: u16) -> bool {
        let Some(m) = self.rts.monuments.get(&object) else {
            return false;
        };
        if player == 0 || m.owner != player {
            return false;
        }
        self.reset_monument(object)
    }

    /// The slot reset behind both the release above and a destroyed stone (0x006BB6E0, RTS-01-48).
    /// It works for whoever holds the slot (the hit handler passes no player): the slot's claim
    /// record is stopped and its id cleared (0x006BDBC0 -> 0x00754E80 / 0x006DCAA0 /
    /// 0x00755720 with 0) and event 0x26 goes out with the owner word read before the clear;
    /// then the places this special is the **last** holder of are unbound and their living
    /// figures die (0x006BBA20), each place raising event 0x11; the bound list is emptied, the
    /// queued productions go as a cancel does, the owner, exit, progress and duration are
    /// cleared, and a non-bindstone gives its former holder back [`EXTRA_MONUMENT_POWER`] of
    /// maximum rune power (0x006A2B10 with 10, capped). The power pair is untouched: only the
    /// map-load walk (0x006BB570 with its arg set) writes the fresh 1/1, a destroyed slot keeps
    /// its current 0 and its maximum.
    fn reset_monument(&mut self, object: u16) -> bool {
        let Some(m) = self.rts.monuments.get(&object) else {
            return false;
        };
        let (player, cell, bindstone) = (m.owner, m.cell, m.is_bindstone());
        let places = self
            .rts
            .bound_places
            .get(&object)
            .cloned()
            .unwrap_or_default();
        self.stop_claim_effect(cell);
        // The former holder's monument list loses it (0x006A1E50); another player's entry for the
        // same bindstone, which a bind wrote, stays.
        self.claimed_monuments
            .retain(|m| m.player != player || m.cell != cell);
        if player != 0 {
            self.rts.events.push(RtsEvent::SlotReset { player, object });
        }
        for place in places {
            if self.places_holding(player, place) == 1 {
                self.unbind_place(player, place);
                self.kill_place_figures(player, place);
                if player != 0 {
                    self.rts
                        .events
                        .push(RtsEvent::PlaceUnbound { player, place });
                }
            }
        }
        self.rts.bound_places.remove(&object);
        // The reset's first step (0x006BDBC0) cancels the slot's whole queue and clears the work
        // flag of every production building its army units had told to work (RTS-01-20, RC). The
        // queue is read **before** it is cancelled: `cancel_production` pops it as it clears the
        // running entry's own work, so the entries still queued would be gone by then.
        let queued = self
            .rts
            .monuments
            .get(&object)
            .map(|m| (m.kind, m.queue.iter().copied().collect::<Vec<_>>()))
            .unwrap_or_default();
        while self.cancel_production(player, object) {}
        for p in &queued.1 {
            if matches!(p.item, ProductionItem::Avatar(_)) {
                self.leave_monument(p.figure, object);
                self.avatar_thrown_out(p.figure);
            }
        }
        self.clear_slot_work_flags(player, queued.0, &queued.1);
        if let Some(m) = self.rts.monuments.get_mut(&object) {
            m.owner = 0;
            m.exit = None;
            self.rts.rally_follow.remove(&object);
            m.progress = 0;
            m.duration = 0;
        }
        if !bindstone && player != 0 {
            let e = self
                .rts
                .power
                .entry(player)
                .or_insert((POWER_MAX, POWER_MAX));
            e.1 = (e.1 + EXTRA_MONUMENT_POWER).min(POWER_MAX);
        }
        true
    }

    /// A blow on a monument or bindstone (0x006B7D70 -> 0x00754CB0, RTS-01-48): the amount comes
    /// off the slot's **current power** (saturating at 0) and a slot the blow empties is reset as
    /// a release is (0x006BB6E0): owner cleared, board places unbound with their figures killed,
    /// productions cancelled. Only a blow on a slot whose power is above 0 is dealt
    /// (0x00755180 tests `+0xC != 0`), so a stone already at 0 takes nothing.
    pub fn damage_monument(&mut self, object: u16, amount: u16) {
        let Some(m) = self.rts.monuments.get_mut(&object) else {
            return;
        };
        if m.power == 0 {
            return;
        }
        m.power = m.power.saturating_sub(amount);
        if m.owner != 0 {
            self.rts.events.push(RtsEvent::MonumentHit {
                player: m.owner,
                object,
                kind: m.kind,
                power: m.power,
                max: m.power_max,
            });
        }
        if m.power == 0 {
            let (holder, kind) = (m.owner, m.kind);
            self.reset_monument(object);
            if holder != 0 {
                self.rts.events.push(RtsEvent::MonumentLost {
                    player: holder,
                    object,
                    kind,
                });
            }
        }
    }

    /// Whether `object` is a monument of the figure's own player. It is not the order path's
    /// guard: the attack validator [`World::monument_attack_order_valid`] decides with the clan
    /// bytes (`0x0069B5E0`'s kind-3 arm), and the engine's order path has no owner test
    /// (`RTS-01-48`).
    pub fn own_monument(&self, index: u16, object: u16) -> bool {
        let Some(owner) = self.figure(index).map(|f| f.owner).filter(|&o| o != 0) else {
            return false;
        };
        self.rts
            .monuments
            .get(&object)
            .is_some_and(|m| m.owner == owner)
    }

    /// Where a figure ordered to attack `object` walks: the monument's nearest **free** slot in
    /// the figure's own walk sector (0x006BBF70's pick, the sibling of the validator's
    /// 0x006BBC60: a non-zero slot whose occupant word is 0 or this figure, nearest by the
    /// engine's estimate, the first on a tie). The dispatcher 0x006DEB30 takes that slot for the
    /// figure (0x00755700 writes the occupant, x-data `0x2E` keeps its index) and walks it there,
    /// so a squad ordered onto one stone spreads over its slots instead of stacking on one.
    /// With every slot taken the answer is `None`: the engine's dispatcher gives the figure its
    /// generic idle instead of a standing place beside the stone (RTS-01-110), so the attack does
    /// not start.
    pub fn monument_attack_spot(&self, index: u16, object: u16) -> Option<Cell> {
        let m = self.rts.monuments.get(&object)?;
        let own = self.figure(index)?.cell;
        let sector = self.grid.sector(own);
        self.monument_slots(m)
            .into_iter()
            .filter(|&c| self.grid.sector(c) == sector)
            .filter(|&c| !self.slot_held_by_other(c, object, index))
            .min_by_key(|&c| engine_distance(c, own))
    }

    /// `0xFBE`: the player binds a rune-board place to a special it holds (0x00755ED0 ->
    /// 0x006B9F80, RTS-01-44). Only a special (`0x301`, `0x303..=0x309`) held by the player, only
    /// a place it does not hold yet, and only while it holds fewer places than its capacity byte.
    /// The monument window sends it with the claim of a race monument (the race's place) and
    /// with a hero's summoning (the hero's place); ours runs it from those two commands.
    pub fn bind_monument_place(&mut self, player: u16, object: u16, place: u8) -> bool {
        let Some(m) = self.rts.monuments.get(&object) else {
            return false;
        };
        if player == 0 || m.owner != player || !is_special_kind(self.engine_monument(m.kind)) {
            return false;
        }
        let capacity = usize::from(m.capacity);
        let held = self.rts.bound_places.entry(object).or_default();
        if held.contains(&place) || held.len() >= capacity {
            return false;
        }
        held.push(place);
        true
    }

    /// `0xFBF`: the player gives a rune-board place up without the request passing through a
    /// special's capacity (0x006BB200 -> 0x006B9570, 0x006BBA20 with no kill flag, RTS-01-44).
    ///
    /// The test is the engine's: the player must hold a special of kind `0x301` or
    /// `0x303..=0x309` whose byte list (`bound_places`) holds `place` (0x006B9570 walks the
    /// player's specials and tests 0x00755520); a place nobody holds changes nothing. Then
    /// 0x006BBA20 runs, without the kill flag: every special of the player drops `place` from its
    /// list (0x00754D90), **its own production queue is cleaned** and its claim record's stop
    /// runs (0x006BDBC0 - the reset's first step, RTS-01-111), and event `0x11` goes out with the
    /// player and the place. No figure dies and no rune power is given back, so this is not a
    /// release (0xFCA) and not a claim of a new place.
    ///
    /// `true` when a special held the place (the engine's two routines ran).
    pub fn unbind_monument_place(&mut self, player: u16, place: u8) -> bool {
        if player == 0 {
            return false;
        }
        // The holders, in the engine's special order, each one's own queue cleaned while visited.
        let holders: Vec<u16> = self
            .rts
            .monuments
            .iter()
            .filter(|(object, m)| {
                m.owner == player
                    && is_special_kind(self.engine_monument(m.kind))
                    && self
                        .rts
                        .bound_places
                        .get(object)
                        .is_some_and(|held| held.contains(&place))
            })
            .map(|(object, _)| *object)
            .collect();
        if holders.is_empty() {
            return false;
        }
        // 0x006BDBC0 for each holder: the queue goes, the claim record stops. The production
        // refunds are the release's (`cancel_production`), which this pass does not run: the
        // engine's 0x006F0EF0 mode 3 removes the queued productions outright.
        for object in holders {
            self.clean_slot_queue(player, object);
        }
        // 0x00754D90 for the place on every special of the player.
        self.unbind_place(player, place);
        self.rts
            .events
            .push(RtsEvent::PlaceUnbound { player, place });
        true
    }

    /// 0x006BDBC0's first step on one special: every queued production is cancelled the way the
    /// engine's queue walk does (0x006F0EF0 with its drop mode then 0x006FF4DA / 0x006FDC0F,
    /// RTS-01-111): the goods go back (0x00702823), a running worker's power is refunded, and the
    /// waiting figure is **dropped from its slot** - it is not left behind reserved. The claim
    /// record then stops (0x00754E80 / 0x006DCAA0 / 0x00755810 in 0x006BDBC0's tail), which stops
    /// the claim effect at the slot's cell. A special without a queue or another owner's slot is
    /// left as it is.
    ///
    /// This is [`World::cancel_production`] applied to the whole queue, which is what the engine's
    /// cancel-per-entry amounts to when no entry is in progress: each entry's refunds and its
    /// figure's removal, then the record's stop.
    fn clean_slot_queue(&mut self, player: u16, object: u16) {
        let Some(m) = self.rts.monuments.get(&object) else {
            return;
        };
        if m.owner != player {
            return;
        }
        // `cancel_production` pops from the back and stops the running entry's work itself, so the
        // queue is drained in the engine's order (last queued first, as its own `remove` deletes
        // from the back) and every waiting figure is dropped with its goods and power.
        while self.cancel_production(player, object) {}
        let cell = self
            .rts
            .monuments
            .get(&object)
            .map_or(Cell::default(), |m| m.cell);
        self.stop_claim_effect(cell);
    }

    /// 0x006BDBC0's work-flag pass, on the productions a reset removes: every army unit still
    /// queued in the slot had set the work flag of its production buildings (0x007028E5,
    /// RTS-01-20), and the clean-up clears it (0x00702A12) for each one it removes. The unit in
    /// progress went through [`World::cancel_production`] already, which ends its work itself; the
    /// reset passes the queue as it stood before the cancels.
    fn clear_slot_work_flags(&mut self, player: u16, kind: u16, queued: &[Production]) {
        let fallback = self.race_of_kind(kind);
        for p in queued {
            self.end_unit_work(player, *p, fallback);
        }
    }

    /// How many specials the player holds that hold `place` (0x006BDE30 over the player's
    /// special list 0x006A27A0).
    pub fn places_holding(&self, player: u16, place: u8) -> usize {
        self.rts
            .monuments
            .iter()
            .filter(|(object, m)| {
                m.owner == player
                    && self
                        .rts
                        .bound_places
                        .get(object)
                        .is_some_and(|held| held.contains(&place))
            })
            .count()
    }

    /// The player's specials let `place` go (0x006BBA20's first pass, 0x00754D90).
    fn unbind_place(&mut self, player: u16, place: u8) {
        let mine: Vec<u16> = self
            .rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == player)
            .map(|(object, _)| *object)
            .collect();
        for object in mine {
            if let Some(held) = self.rts.bound_places.get_mut(&object) {
                held.retain(|p| *p != place);
            }
        }
    }

    /// The player's living figures made for `place` die (0x006BBA20's kill pass: figure
    /// order, owner, not dead and not waiting inside, record `+0x1FC`; 0x006F4A57 with
    /// `0x7FFF`).
    fn kill_place_figures(&mut self, player: u16, place: u8) {
        if place == 0 {
            return;
        }
        let doomed: Vec<u16> = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && f.owner == player
                    && f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
                    && f.board_place == place
            })
            .map(|(index, _)| index)
            .collect();
        for index in doomed {
            self.deal_damage(0, index, PLACE_KILL_DAMAGE);
        }
    }
}

/// The damage the release's kill pass deals (0x006BBA20 -> 0x006F4A57 with `0x7FFF`).
const PLACE_KILL_DAMAGE: u16 = 0x7FFF;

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
    fn the_greyfell_monument_faces_south_east() {
        // Angle 334 faces direction 7 (+x, +y); the exit is 6 cells the other way: (188, 287).
        assert_eq!(facing(334).index(), 7);
        let away = Direction::new(facing(334).index().wrapping_sub(4) & 7);
        let mut c = Cell::new(194, 293);
        for _ in 0..6 {
            c = c.step(away).unwrap_or(c);
        }
        assert_eq!(c, Cell::new(188, 287));
        assert_eq!(facing(0).index(), 6);
        assert_eq!(facing(90).index(), 4);
        assert_eq!(facing(270).index(), 0);
        assert_eq!(facing(345).index(), 6);
    }

    /// Free a monument of the take fixture (owner 0): the claim refuses a held slot since
    /// FACTION-02-R4 (0x006B8D60's owner test), so the tests of the claim's other rules start
    /// from a free stone.
    fn free(w: &mut World, object: u16) {
        if let Some(m) = w.rts.monuments.get_mut(&object) {
            m.owner = 0;
        }
    }

    #[test]
    fn a_claim_writes_the_headquarters_power_and_the_slot_heals_it_back() {
        // The tables the claim's power reads: the human medium headquarters (kind 1) 1500 life,
        // and level 5 at a 150 % health factor.
        let mut w = take_world();
        free(&mut w, 7);
        let mut cat = crate::rts::RtsCatalog::default();
        cat.buildings.insert(
            1,
            crate::rts::BuildingDef {
                id: 1,
                race: 1,
                life: 1500,
                ..crate::rts::BuildingDef::default()
            },
        );
        cat.buildings.insert(
            2,
            crate::rts::BuildingDef {
                id: 2,
                race: 1,
                life: 1000,
                ..crate::rts::BuildingDef::default()
            },
        );
        cat.health_factor.insert(5, 150);
        w.rts.catalog = Some(std::sync::Arc::new(cat));
        let avatar = w.avatar_of(1).unwrap();
        w.figure_mut(avatar).unwrap().level = 5;
        assert_eq!(w.claim_monument(1, 7), Ok(()));
        // 1500 * 150 / 100 = 2250. The map's slot is the constructor's fresh 1 / 1 (0x00754B40),
        // so both words take it (0x00755740) and the monument works at once (0x00754C70).
        let m = w.rts.monuments.get(&7).unwrap();
        assert_eq!((m.power, m.power_max), (2250, 2250));
        assert!(power_suffices(m.power, m.power_max));
        // One slot-timer step (60 ticks) heals 2 % of the maximum: 45.
        w.rts.monuments.get_mut(&7).unwrap().power = 1000;
        for _ in 0..60 {
            w.monument_pass();
        }
        let m = w.rts.monuments.get(&7).unwrap();
        assert_eq!(m.power, 1045);
        // Freed and claimed again by a stronger avatar, only the maximum moves: the slot stands
        // still until it has healed to more than 80 %.
        {
            let m = w.rts.monuments.get_mut(&7).unwrap();
            write_slot_power(m, 3000);
            assert_eq!((m.power, m.power_max), (1045, 3000));
            assert!(!power_suffices(m.power, m.power_max));
            assert!(!power_suffices(2400, 3000));
            assert!(power_suffices(2401, 3000));
        }
        // A bindstone's claim power is half the small headquarters life (kind 2: 1000 -> 500)
        // times the same level factor (150 / 100) = 750 (0x006B9D30's bindstone arm, race -1
        // read as 1). The claim's 0x15 record fills the slot's effect field, so the 0xFF0 bind
        // restore 0x006BAFB0 does not rewrite owner or power: the Bind button leaves 750.
        w.figure_mut(avatar).unwrap().cell = Cell::new(18, 18);
        free(&mut w, 8);
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        let m = w.rts.monuments.get(&8).unwrap();
        assert_eq!((m.power, m.power_max), (750, 750));
        w.bind_command(1, Cell::new(20, 20));
        let m = w.rts.monuments.get(&8).unwrap();
        assert_eq!((m.owner, m.power, m.power_max), (1, 750, 750));
    }

    /// RTS-01-136: a release's queue clean-up clears the work flag of the buildings the queued
    /// army units had told to work (0x006BDBC0 -> 0x00702A12), so a slot released while a unit
    /// was still queued leaves no building working for it.
    #[test]
    fn a_release_clears_the_work_flag_its_queued_unit_set() {
        let mut w = take_world();
        // The flag pass reads the slot's own race (0x006BDBC0 -> 0x00702A12 -> 0x006687E0's
        // argument): the human monument 0x303 gives race 1, and a human smith (0x22,
        // Work::Produce(0)) takes the wood category a human unit's cost sets.
        let race = w.race_of_kind(0x303);
        assert_ne!(race, 5, "the orc branch is not what this checks");
        let mut cat = crate::rts::RtsCatalog::default();
        cat.buildings.insert(
            0x22,
            crate::rts::BuildingDef {
                id: 0x22,
                race,
                life: 100,
                ..crate::rts::BuildingDef::default()
            },
        );
        cat.army.insert(
            0x0222,
            crate::rts::catalog::ArmyUnitDef {
                unit_id: 0x0222,
                creo_id: 0,
                cost: vec![(crate::rts::good::WOOD, 1)],
                requires: Vec::new(),
                ..crate::rts::catalog::ArmyUnitDef::default()
            },
        );
        w.rts.catalog = Some(std::sync::Arc::new(cat));
        w.rts.records.insert(
            40,
            crate::rts::construction::BuildingRecord {
                owner: 2,
                race,
                kind: 0x22,
                health: 100,
                ..crate::rts::construction::BuildingRecord::default()
            },
        );
        w.set_work_flags(2, race, &[(crate::rts::good::WOOD, 1)], true);
        assert!(w.building_data(40).has_work, "the smith works");
        // The unit is only queued, never started: its work flag is the queue's, not a running
        // production's.
        let figure = w.free_slot().unwrap();
        w.rts
            .monuments
            .get_mut(&7)
            .unwrap()
            .queue
            .push_back(Production {
                figure,
                item: ProductionItem::Unit(0x0222),
                creo: 0,
                tag: 0,
            });
        assert!(w.release_monument(2, 7));
        assert!(
            !w.building_data(40).has_work,
            "the clean-up cleared the flag its queued unit set"
        );
    }

    /// RTS-01-137/-111: the unbind's clean-up drains the slot's queue the engine's way - every
    /// waiting figure is dropped from its slot (0x006F0EF0 / 0x006FF4DA), not left reserved, and
    /// its goods come back.
    #[test]
    fn the_unbinds_queue_cleanup_drops_the_waiting_figures() {
        let mut w = take_world();
        let human = race_place(0x303).unwrap();
        if let Some(m) = w.rts.monuments.get_mut(&7) {
            m.capacity = 1;
        }
        assert!(w.bind_monument_place(2, 7, human));
        // Two waiting productions, as the queue command leaves them: a reserved figure apiece.
        let mut waiting = Vec::new();
        for _ in 0..2 {
            let slot = w.free_slot().unwrap();
            if let Some(f) = w.figure_mut(slot) {
                f.owner = 2;
                f.flags |= figure_flags::RESERVED_ONLY;
                f.cell = Cell::default();
            }
            waiting.push(slot);
            w.rts
                .monuments
                .get_mut(&7)
                .unwrap()
                .queue
                .push_back(Production {
                    figure: slot,
                    item: ProductionItem::Worker,
                    creo: 137,
                    tag: 0,
                });
        }
        let queued: Vec<u16> = w
            .rts
            .monuments
            .get(&7)
            .map(|m| m.queue.iter().map(|p| p.figure).collect())
            .unwrap_or_default();
        assert_eq!(queued, waiting);
        assert!(w.unbind_monument_place(2, human));
        assert!(
            w.rts.monuments.get(&7).is_some_and(|m| m.queue.is_empty()),
            "the queue is drained"
        );
        for slot in &waiting {
            assert!(
                w.figure(*slot).is_none_or(|f| f.is_free()),
                "a waiting figure is dropped from its slot, not left behind reserved"
            );
        }
        assert!(
            !w.figures().any(|(i, f)| waiting.contains(&i)
                && !f.is_free()
                && f.has_flag(figure_flags::RESERVED_ONLY)),
            "no reserved figure of the slot is left in the world"
        );
    }

    /// a figure take the follower behaviour toward it; a worker, a monument without a flag and a
    /// flag whose figure died leave the figure free.
    #[test]
    fn a_produced_unit_follows_the_figure_the_rally_flag_stands_on() {
        let mut w = take_world();
        assert!(w.grant_monument(1, 7).is_ok());
        w.figure_mut(1).unwrap().owner = 1;
        let unit = w.spawn_figure(0, Cell::new(12, 12), 1).unwrap();
        let made = |item, figure| Production {
            figure,
            item,
            creo: 0,
            tag: 0,
        };
        // No flag on a figure: nothing follows.
        w.follow_rally_figure(7, made(ProductionItem::Unit(1), unit));
        assert!(!w.figure(unit).unwrap().has_flag(figure_flags::FOLLOW));
        assert_eq!(w.set_rally_follow(1, 7, 1), Ok(()));
        // A worker is not a follower.
        w.follow_rally_figure(7, made(ProductionItem::Worker, unit));
        assert!(!w.figure(unit).unwrap().has_flag(figure_flags::FOLLOW));
        // An army unit follows the flag's figure.
        w.follow_rally_figure(7, made(ProductionItem::Unit(1), unit));
        let f = w.figure(unit).unwrap();
        assert_eq!(f.master, 1);
        assert!(f.has_flag(figure_flags::FOLLOW));
        // The follow of the character ends with its death: the next unit stays free.
        w.set_follow(unit, None);
        w.figure_mut(1).unwrap().flags |= figure_flags::DEAD;
        w.follow_rally_figure(7, made(ProductionItem::Unit(1), unit));
        assert!(!w.figure(unit).unwrap().has_flag(figure_flags::FOLLOW));
    }

    #[test]
    fn a_produced_worker_sets_the_players_resource_bank_flag() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut monument = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 7,
            kind: 0x308, // troll
            cell: Cell::new(4, 4),
            angle: 0,
            capacity: 0,
        });
        monument.owner = 1;
        w.rts.monuments.insert(7, monument);
        assert!(w.queue_production(1, 7, ProductionItem::Worker).is_ok());
        assert_eq!(
            w.rts.banks.get(&1),
            Some(&2),
            "a troll worker sets the dark bank"
        );
        // A human worker on the other side of the same player sets bit 0 too.
        let mut human = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 8,
            kind: 0x303,
            cell: Cell::new(8, 4),
            angle: 0,
            capacity: 0,
        });
        human.owner = 1;
        w.rts.monuments.insert(8, human);
        assert!(w.queue_production(1, 8, ProductionItem::Worker).is_ok());
        assert_eq!(w.rts.banks.get(&1), Some(&3));
    }

    /// RTS-01-05/-42: a finished worker always walks to the monument's front
    /// (0x006BEC60 -> 0x00699E20), not to the exit/rally cell (only army units and heroes use
    /// the exit cell; RTS-01-45 moves the exit, not the worker).
    #[test]
    fn a_finished_worker_walks_to_the_monument_front_not_the_rally_cell() {
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        let at = Cell::new(10, 10);
        let mut monument = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 7,
            kind: 0x303,
            cell: at,
            angle: 0,
            capacity: 0,
        });
        monument.owner = 1;
        let rally = Cell::new(25, 25);
        monument.exit = Some(rally);
        w.rts.monuments.insert(7, monument);
        w.rts.power.insert(1, (POWER_MAX, POWER_MAX));
        assert!(w.queue_production(1, 7, ProductionItem::Worker).is_ok());
        let slot = w
            .rts
            .monuments
            .get(&7)
            .and_then(|m| m.queue.front())
            .map(|p| p.figure)
            .unwrap();
        let front = World::front_of(at, 0).expect("the front cell");
        assert_ne!(front, rally);
        let mut released = false;
        for _ in 0..2000 {
            w.tick += 1;
            w.monument_pass();
            let queued = w
                .rts
                .monuments
                .get(&7)
                .is_some_and(|m| m.queue.iter().any(|p| p.figure == slot));
            if !queued {
                released = true;
                break;
            }
        }
        assert!(released, "the worker comes out of the monument");
        let f = w.figure(slot).expect("the released worker");
        assert_eq!(f.job.id, JobId::GOTO);
        assert_eq!(
            f.job.walk_to,
            (front.x, front.y),
            "a finished worker walks to the monument's front, not the rally/exit cell"
        );
    }

    /// EFFECT-02-08: a produced worker materialises at the monument - the production pass fires
    /// `kGdEffectWorkerAppears` (8) on the figure for 0x14 = 20 ticks (0x006BEC60); an army unit
    /// takes the same kind, a hero its own kind 10.
    #[test]
    fn a_produced_worker_materialises_in_the_monument() {
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut monument = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 7,
            kind: 0x303, // human
            cell: Cell::new(10, 10),
            angle: 0,
            capacity: 0,
        });
        monument.owner = 1;
        w.rts.monuments.insert(7, monument);
        w.rts.power.insert(1, (POWER_MAX, POWER_MAX));
        assert!(w.queue_production(1, 7, ProductionItem::Worker).is_ok());
        let slot = w
            .rts
            .monuments
            .get(&7)
            .and_then(|m| m.queue.front())
            .map(|p| p.figure)
            .unwrap();
        let mut released = false;
        for _ in 0..2000 {
            w.tick += 1;
            w.monument_pass();
            let queued = w
                .rts
                .monuments
                .get(&7)
                .is_some_and(|m| m.queue.iter().any(|p| p.figure == slot));
            if !queued {
                released = true;
                break;
            }
        }
        assert!(released, "the worker comes out of the monument");
        let (_, record) = w
            .visual_effects
            .iter()
            .find(|(_, r)| r.kind == effect_kind::WORKER_APPEARS)
            .expect("the worker's appearing record");
        assert_eq!(record.source, EffectAt::Figure(slot));
        assert_eq!(record.target, EffectAt::Figure(slot));
        assert_eq!(record.length, WORKER_APPEAR_TICKS);
        assert_eq!(record.start, w.tick, "it starts the tick of the release");
        assert_eq!(record.stopped, None);
    }

    #[test]
    fn the_army_level_needs_a_headquarters_of_the_unit_race() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        fn add(w: &mut World, kind: u8, owner: u16, slot: u16) {
            w.rts.records.insert(
                slot,
                crate::rts::construction::BuildingRecord {
                    owner,
                    kind,
                    race: 1,
                    flags: crate::rts::construction::building_flags::COMPLETE,
                    ..Default::default()
                },
            );
        }
        assert_eq!(w.army_level_limit(1, 1), 0, "no headquarters, no upgrade");
        // A dwarf headquarters does not unlock a human's army level.
        add(&mut w, 41, 1, 100);
        assert_eq!(w.army_level_limit(1, 1), 0);
        add(&mut w, 2, 1, 101); // small human headquarters
        assert_eq!(w.army_level_limit(1, 1), 4);
        add(&mut w, 1, 1, 102); // medium
        assert_eq!(w.army_level_limit(1, 1), 6);
        add(&mut w, 3, 1, 103); // large
        assert_eq!(w.army_level_limit(1, 1), 9);
        assert_eq!(w.army_level_limit(2, 1), 0, "another player's headquarters");
        // The cap at each allowed level (0x0066EB10): 30, 50, 80.
        for (level, cap) in [(4, 30), (6, 50), (9, 80)] {
            w.rts.army_level.insert((1, 0), level);
            assert_eq!(w.army_cap_of(1, 0), cap);
        }
    }

    #[test]
    fn the_army_count_takes_races_one_to_six_and_a_large_unit_three() {
        // HERO-01 open item 6. The side-goods add at 0x00727F20 takes a unit's race only when it
        // is 1..=6, so a rune hero (race 0) is left out of the count; 0x006B34D0 is the large-unit
        // test (the same six unit ids as `triple_unit`), which counts three.
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        fn add(w: &mut World, slot: u16, race: u8, unit: u16) {
            let job = crate::job::JobRecord {
                task: 9,
                ..Default::default()
            };
            w.insert(
                slot,
                crate::figure::Figure {
                    cell: crate::figure::Cell::new(1, 1),
                    destination: crate::figure::Cell::new(1, 1),
                    owner: 1,
                    race,
                    unit_id: unit,
                    job,
                    ..Default::default()
                },
            );
        }
        // Races 0 and 7+ sit on side 1 (`side_of_race`), so the race filter is checked there.
        add(&mut w, 1, 1, 0x100);
        assert_eq!(w.army_count(1, 0), 1, "a human army unit counts one");
        add(&mut w, 2, 0, 0x100);
        assert_eq!(w.army_count(1, 1), 0, "a rune hero (race 0) is not counted");
        add(&mut w, 3, 2, 0x8BC);
        assert_eq!(w.army_count(1, 0), 4, "a large unit counts three");
        add(&mut w, 4, 7, 0x100);
        assert_eq!(w.army_count(1, 1), 0, "races past 6 are not counted");
    }

    /// RTS-01-108: the add 0x00727F20's two id tests answer 0 (0x006B3590 titans, 0x006B3560
    /// swarm) and its triple test 0x006B34D0 answers 3, over the engine's full sets; every one is a
    /// kind-11 warrior (0x005C1510) and none lands in the worker word.
    #[test]
    fn the_population_id_tests_cover_every_titan_swarm_and_siege_unit() {
        const TITAN: [u16; 12] = [
            0x417, 0x437, 0x44A, 0x44B, 0x44C, 0x44D, 0x8E9, 0x8EA, 0x8EB, 0x8EC, 0x8ED, 0x8EE,
        ];
        const SWARM: [u16; 6] = [0x8AC, 0x8AD, 0x8AE, 0x8AF, 0x8B0, 0x8B1];
        const SIEGE: [u16; 6] = [2236, 2238, 2239, 2244, 2245, 2249];
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        fn add(w: &mut World, slot: u16, unit: u16) {
            let job = crate::job::JobRecord {
                task: 11,
                ..Default::default()
            };
            w.insert(
                slot,
                crate::figure::Figure {
                    cell: crate::figure::Cell::new(1, 1),
                    destination: crate::figure::Cell::new(1, 1),
                    owner: 1,
                    race: 1,
                    unit_id: unit,
                    job,
                    ..Default::default()
                },
            );
        }
        let mut slot = 1u16;
        for unit in TITAN {
            add(&mut w, slot, unit);
            assert!(w.is_warrior(slot), "unit {unit:04X} is a kind-11 warrior");
            slot += 1;
        }
        for unit in SWARM {
            add(&mut w, slot, unit);
            assert!(w.is_warrior(slot), "unit {unit:04X} is a kind-11 warrior");
            slot += 1;
        }
        assert_eq!(w.army_count(1, 0), 0, "the titan and swarm sets add 0");
        assert_eq!(w.worker_count(1, 1), 0, "and land in no worker word");
        for unit in SIEGE {
            add(&mut w, slot, unit);
            assert!(w.is_warrior(slot), "unit {unit} is a kind-11 warrior");
            slot += 1;
        }
        assert_eq!(
            w.army_count(1, 0),
            18,
            "each of the six siege units adds 3 (0x006B34D0)"
        );
        assert_eq!(w.worker_count(1, 1), 0, "the siege set is no worker either");
    }

    /// races12 (owner 11-25): the original keeps the worker count per player **and race**
    /// (0x006A21F0, checked against the race's own headquarters cap, 0x00727880) and the army
    /// count per player and **side** (0x006A2900 with the side of 0x006ACB70: the light races
    /// share one pool, the dark races the other). No two worker races share a pool.
    #[test]
    fn worker_pools_are_per_race_and_army_pools_per_side() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        fn add(w: &mut World, slot: u16, race: u8, task: u8) {
            let job = crate::job::JobRecord {
                task,
                ..Default::default()
            };
            w.insert(
                slot,
                crate::figure::Figure {
                    cell: crate::figure::Cell::new(1, 1),
                    destination: crate::figure::Cell::new(1, 1),
                    owner: 1,
                    race,
                    unit_id: 0x100,
                    job,
                    ..Default::default()
                },
            );
        }
        // A dwarf worker (2) and two elf workers (3): separate counts.
        add(&mut w, 1, 2, 2);
        add(&mut w, 2, 3, 2);
        add(&mut w, 3, 3, 2);
        assert_eq!(w.worker_count(1, 2), 1);
        assert_eq!(w.worker_count(1, 3), 2);
        assert_eq!(w.worker_count(1, 6), 0, "the dark elves have their own");
        assert_eq!(w.worker_cap_of(1, 2), 20);
        assert_eq!(w.worker_cap_of(1, 3), 20);
        // Army: dwarf and elf units share the light side's pool; troll units are the dark side's.
        add(&mut w, 4, 2, 9);
        add(&mut w, 5, 3, 9);
        add(&mut w, 6, 4, 9);
        assert_eq!(w.army_count(1, 0), 2, "light: dwarf + elf");
        assert_eq!(w.army_count(1, 1), 1, "dark: troll");
    }

    #[test]
    fn the_army_level_is_bought_with_food() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let food = crate::rts::goods::good::FOOD;
        assert_eq!(w.army_cap_of(1, 0), 10);
        assert!(!w.buy_army_level(1, 0, 1), "no food");
        w.rts.stocks.get_mut(1).add(0, food, 250);
        assert!(w.buy_army_level(1, 0, 1));
        assert_eq!(w.rts.stocks.get(1).amount(0, food), 150);
        assert_eq!(w.army_cap_of(1, 0), 15);
        assert!(!w.buy_army_level(1, 0, 1), "already held");
        assert!(!w.buy_army_level(1, 0, 2), "200 food needed");
        assert_eq!(w.army_level_of(1, 1), 0, "the other side keeps its level");
    }

    #[test]
    fn production_rules() {
        assert_eq!(worker_production_ticks(30, 10_000), 30);
        assert_eq!(worker_production_ticks(30, 9_600), 31);
        assert_eq!(worker_production_ticks(30, 0), 600);
        assert_eq!(unit_extra_ticks(1, &[(7, 50)], |_| 1), Some(50));
        assert_eq!(unit_extra_ticks(1, &[(7, 50)], |_| 3), Some(15));
        assert_eq!(unit_extra_ticks(1, &[(18, 100)], |_| 1), Some(150));
        assert_eq!(unit_extra_ticks(1, &[(7, 50)], |_| 0), None);
        assert_eq!(unit_extra_ticks(1, &[(5, 10)], |_| 1), None);
        assert_eq!(producer_category(5, 1), Some(2));
        assert_eq!(worker_cap(1, |_| false), 20);
        assert_eq!(worker_cap(1, |k| k == 2), 30);
        assert_eq!(worker_cap(3, |k| k == 22), 50);
    }

    /// A world with one monument and one bindstone and an avatar of player 1 beside them.
    fn take_world() -> World {
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        for (id, kind, cell) in [
            (7u16, 0x303u16, Cell::new(10, 10)),
            (8, 0x301, Cell::new(20, 20)),
        ] {
            let mut m = Monument::placed(&crate::rts::objects::SpecialObject {
                id,
                kind,
                cell,
                angle: 0,
                capacity: 0,
            });
            m.owner = 2;
            w.rts.monuments.insert(id, m);
        }
        w.spawn_figure(0, Cell::new(12, 10), 1).unwrap();
        w
    }

    /// UI-01-118: `0xFCA` releases only the holder's slot (0x006BB190), clears the owner and the
    /// waiting productions (0x006BB6E0), and gives back the extra monument's maximum power
    /// (0x006A2B10 with 10, capped).
    #[test]
    fn a_release_frees_the_holders_monument_and_its_queue() {
        let mut w = take_world();
        assert!(!w.release_monument(1, 7), "not the holder");
        assert!(w.queue_production(2, 7, ProductionItem::Worker).is_ok());
        w.rts.power.insert(2, (5000, 8000));
        assert!(w.release_monument(2, 7));
        let m = w.rts.monuments.get(&7).unwrap();
        assert_eq!(m.owner, 0);
        assert!(m.queue.is_empty());
        assert_eq!(w.rts.power.get(&2).unwrap().1, 8000 + EXTRA_MONUMENT_POWER);
        // Released twice: nobody holds it any more.
        assert!(!w.release_monument(2, 7));
        // A bindstone gives no power back; the maximum never passes 10000.
        w.rts.power.insert(2, (9500, 9500));
        assert!(w.release_monument(2, 8));
        assert_eq!(w.rts.monuments.get(&8).unwrap().owner, 0);
        assert_eq!(w.rts.power.get(&2).unwrap().1, 9500);
    }

    /// X4's other half: blows that empty a held stone reset it and raise `MonumentLost` for its
    /// holder; the holder's own release raises nothing.
    #[test]
    fn a_monument_emptied_by_blows_raises_a_lost_event_and_a_release_does_not() {
        let mut w = take_world();
        w.rts.monuments.get_mut(&7).unwrap().power = 5;
        w.damage_monument(7, 3);
        assert_eq!(w.rts.monuments.get(&7).unwrap().owner, 2, "still held");
        // A blow that leaves power raises the per-blow event (RTS-01-66), never a loss.
        assert!(w
            .rts
            .events
            .iter()
            .all(|e| matches!(e, RtsEvent::MonumentHit { .. })));
        w.damage_monument(7, 3);
        assert_eq!(w.rts.monuments.get(&7).unwrap().owner, 0, "reset");
        let kind = w.rts.monuments.get(&7).unwrap().kind;
        assert!(
            w.rts.events.iter().any(|e| matches!(
                e,
                RtsEvent::MonumentLost { player: 2, object: 7, kind: k } if *k == kind
            )),
            "{:?}",
            w.rts.events
        );
        w.rts.events.clear();
        w.rts.monuments.get_mut(&8).unwrap().power = 9;
        assert!(w.release_monument(2, 8));
        assert!(
            w.rts
                .events
                .iter()
                .all(|e| !matches!(e, RtsEvent::MonumentLost { .. })),
            "a release is no loss: {:?}",
            w.rts.events
        );
        // It still raises its own slot reset (0x006BB6E0's event 0x26, RTS-01-111).
        assert!(w.rts.events.iter().any(|e| matches!(
            e,
            RtsEvent::SlotReset {
                player: 2,
                object: 8
            }
        )));
    }

    /// RTS-01-109: the claim fires effect 0x15 (`kGdEffectMonumentClaimed`, 0x006DC880) from the
    /// special to itself with no length, and the reset stops the record the slot kept
    /// (0x006BB6E0 -> 0x006BDBC0 -> 0x006DCAA0).
    #[test]
    fn a_claim_spawns_the_open_ended_claim_record_and_the_reset_stops_it() {
        let mut w = take_world();
        free(&mut w, 7);
        free(&mut w, 8);
        assert_eq!(w.claim_monument(1, 7), Ok(()));
        let cell = w.rts.monuments.get(&7).unwrap().cell;
        let record = |w: &World| {
            w.visual_effects
                .iter()
                .find(|(_, r)| r.kind == effect_kind::MONUMENT_CLAIMED)
                .map(|(key, r)| (key, *r))
        };
        let (key, r) = record(&w).expect("the claim's record");
        assert_eq!(r.source, EffectAt::Cell(cell));
        assert_eq!(r.target, EffectAt::Cell(cell));
        assert_eq!(r.length, 0, "open-ended: it lives while the slot is held");
        assert_eq!(r.start, w.tick);
        assert_eq!(r.stopped, None);
        assert_eq!(
            w.rts.events.last(),
            Some(&RtsEvent::Claimed {
                player: 1,
                object: 7
            })
        );
        assert!(w.release_monument(1, 7));
        assert_eq!(
            w.visual_effects
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, r)| r.stopped),
            Some(Some(w.tick)),
            "the reset stops the record the slot carried"
        );
        // A bindstone fires its record too; the register has no row for 0x301, so it draws
        // nothing (EFFECT-02-07).
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(18, 20);
        }
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        assert_eq!(
            w.visual_effects
                .iter()
                .filter(|(_, r)| r.kind == effect_kind::MONUMENT_CLAIMED && r.stopped.is_none())
                .count(),
            1,
            "the bindstone's own open-ended record"
        );
    }

    /// RTS-01-110: the engine's nearest free slot (0x006BBF70) with the slot reservation
    /// (0x00755700 from the dispatch 0x006DEB30): figures ordered onto one stone take different
    /// slots instead of piling onto the same one.
    #[test]
    fn two_attackers_take_two_free_slots_of_one_monument() {
        let mut w = take_world();
        let a = w.spawn_figure(0, Cell::new(9, 12), 1).unwrap();
        let b = w.spawn_figure(0, Cell::new(8, 10), 1).unwrap();
        let c = w.spawn_figure(0, Cell::new(8, 8), 1).unwrap();
        // The attack validator's shared preamble needs a weapon band (0x006B3050, RTS-01-123);
        // unit 0's block carries none, so the fixture gives each attacker one.
        for slot in [a, b, c] {
            if let Some(f) = w.figure_mut(slot) {
                f.melee.min_range = 1;
                f.melee.max_range = 1;
            }
        }
        let first = w.monument_attack_spot(a, 7).unwrap();
        assert!(w.order_attack_monument(a, 7));
        let second = w.monument_attack_spot(b, 7).unwrap();
        assert_ne!(first, second, "the second figure takes another free slot");
        assert!(w.order_attack_monument(b, 7));
        let third = w.monument_attack_spot(c, 7).unwrap();
        assert!(
            third != first && third != second,
            "and the third a third one: {first:?} {second:?} {third:?}"
        );
        // The slots are the stone's own ring, one step out.
        for spot in [first, second, third] {
            assert_eq!(engine_distance(spot, Cell::new(10, 10)), 1, "{spot:?}");
        }
    }

    /// RTS-01-110: the validator's enemy test skips every slot another figure holds (the
    /// occupant word 0x00755700): with the claimant's own figures on all of them the enemy has
    /// no slot to be measured from (the engine's (0,0) answer) and does not block the claim.
    /// SAVE-01-61 / RTS-01-110: only the claim jobs (8 walk, 40 blow) hold a slot and sit in the
    /// object's figure queue; a worker walk-home or search job that names the same object does
    /// not (whisper / wildland_pass retail saves: key 0, word 0, not queued).
    #[test]
    fn a_worker_home_job_holds_no_slot() {
        let mut w = take_world();
        let cell = {
            let m = w.rts.monuments.get(&7).unwrap();
            w.monument_slots(m).first().copied().unwrap()
        };
        let i = w.spawn_figure(0, Cell::new(12, 10), 1).unwrap();
        let f = w.figure_mut(i).unwrap();
        f.job.id = crate::job::JobId(23);
        f.job.target = crate::job::JobTarget {
            kind: 3,
            index: 7,
            x: cell.x,
            y: cell.y,
        };
        f.job.walk_to = (cell.x, cell.y);
        assert_eq!(w.slot_occupant(7, cell, 0), 0);
        assert!(w.slot_queue(7).is_empty(), "a search job is not queued");
        let f = w.figure_mut(i).unwrap();
        f.job.id = crate::job::JobId(27);
        assert_eq!(w.slot_occupant(7, cell, 0), 0, "a walk home holds no slot");
        assert_eq!(w.slot_queue(7), vec![i], "but its dispatcher queues it");
        let f = w.figure_mut(i).unwrap();
        f.job.id = JobId::WALK_TO_ATTACK_MONUMENT;
        assert_eq!(w.slot_occupant(7, cell, 0), i);
        assert_eq!(w.slot_queue(7), vec![i]);
    }

    #[test]
    fn an_enemy_does_not_block_a_claim_through_a_slot_the_claimers_figures_hold() {
        let mut w = guarded_world(Some(20));
        assert_eq!(w.claim_monument(1, 7), Err(ClaimError::EnemiesNear));
        let slots = {
            let m = w.rts.monuments.get(&7).unwrap();
            w.monument_slots(m)
        };
        assert!(slots.len() >= 8, "{slots:?}");
        for (n, &slot) in slots.iter().enumerate() {
            let i = w
                .spawn_figure(0, Cell::new(2 + n as u16, 2), 1)
                .expect("a figure of the claimant");
            if let Some(f) = w.figure_mut(i) {
                f.job.id = JobId::WALK_TO_ATTACK_MONUMENT;
                f.job.target = crate::job::JobTarget {
                    kind: 3,
                    index: 7,
                    x: slot.x,
                    y: slot.y,
                };
                f.job.walk_to = (slot.x, slot.y);
            }
        }
        assert_eq!(w.claim_monument(1, 7), Ok(()));
        assert_eq!(w.rts.monuments.get(&7).unwrap().owner, 1);
    }

    /// RTS-01-111: the slot reset raises the engine's two events - 0x26 with the former owner
    /// (0x006BB6E0 -> 0x006C3BC0) and 0x11 with the player and the place for each place this
    /// special was the last holder of (0x006BBA20 -> 0x006C3BC0).
    #[test]
    fn a_release_raises_the_slot_reset_and_the_place_unbind_events() {
        let mut w = take_world();
        let human = race_place(0x303).unwrap();
        if let Some(m) = w.rts.monuments.get_mut(&7) {
            m.capacity = 1;
        }
        assert!(w.bind_monument_place(2, 7, human));
        w.rts.events.clear();
        assert!(w.release_monument(2, 7));
        assert_eq!(
            w.rts.events,
            vec![
                RtsEvent::SlotReset {
                    player: 2,
                    object: 7
                },
                RtsEvent::PlaceUnbound {
                    player: 2,
                    place: human
                },
            ]
        );
        // A place another special still holds raises no unbind.
        w.rts.events.clear();
        if let Some(m) = w.rts.monuments.get_mut(&7) {
            m.owner = 2;
        }
        assert!(w.bind_monument_place(2, 7, 0x11));
        let mut other = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 9,
            kind: 0x303,
            cell: Cell::new(26, 10),
            angle: 0,
            capacity: 1,
        });
        other.owner = 2;
        w.rts.monuments.insert(9, other);
        assert!(w.bind_monument_place(2, 9, 0x11));
        assert!(w.release_monument(2, 7));
        assert_eq!(
            w.rts.events,
            vec![RtsEvent::SlotReset {
                player: 2,
                object: 7
            }],
            "place 0x11 lives on at monument 9"
        );
    }

    /// RTS-01-44's `0xFBF` (0x006BB200 -> 0x006B9570, 0x006BBA20 with no kill flag): the player
    /// takes a place off its board. The test is that one of the player's specials holds the place
    /// in its list; then every special of the player drops the place, **no figure dies** (that is
    /// the release's kill flag), event `0x11` goes out once, and no rune power is given back. A
    /// place nobody holds changes nothing.
    #[test]
    fn the_capacity_free_unbind_drops_the_place_without_a_kill() {
        let mut w = take_world();
        let human = race_place(0x303).unwrap();
        if let Some(m) = w.rts.monuments.get_mut(&7) {
            m.capacity = 2;
        }
        assert!(w.bind_monument_place(2, 7, human));
        assert!(w.bind_monument_place(2, 7, 0x11), "two places on one slot");
        // A figure of the place is untouched by this unbind (only the release kills).
        let worker = w.spawn_figure(0, Cell::new(4, 20), 2).unwrap();
        if let Some(f) = w.figure_mut(worker) {
            f.stats.life.base = 100;
            f.board_place = human;
        }
        w.rts.events.clear();
        assert!(w.unbind_monument_place(2, human));
        assert!(
            !w.rts
                .bound_places
                .get(&7)
                .is_some_and(|held| held.contains(&human)),
            "the place is off the special's list"
        );
        assert!(
            w.rts
                .bound_places
                .get(&7)
                .is_some_and(|held| held.contains(&0x11)),
            "the other place stays"
        );
        assert!(
            w.figure(worker)
                .is_some_and(|f| !f.has_flag(figure_flags::DEAD)),
            "an unbind kills nobody"
        );
        assert_eq!(
            w.rts.events,
            vec![RtsEvent::PlaceUnbound {
                player: 2,
                place: human
            }],
            "event 0x11, and no slot reset (the slot is not released)"
        );
        // A place nobody of the player holds changes nothing and raises no event.
        w.rts.events.clear();
        assert!(!w.unbind_monument_place(2, 0x22));
        assert!(!w.unbind_monument_place(3, 0x11), "another player's place");
        assert!(w.rts.events.is_empty());
    }

    /// RTS-01-44 (owner's 11-17 row, the confirm text 0x11A8): giving up a monument kills the
    /// player's figures of a board place only when no other monument of the player still holds
    /// the place (0x006BB6E0 -> 0x006BDE30 == 1 -> 0x006BBA20): the race's units die with its
    /// last monument; a figure of another place, another player's or one no monument made lives.
    #[test]
    fn the_last_monument_of_a_place_takes_its_figures_along() {
        let mut w = take_world();
        for (id, cell) in [(7u16, Cell::new(10, 10)), (9, Cell::new(24, 10))] {
            let mut m = Monument::placed(&crate::rts::objects::SpecialObject {
                id,
                kind: 0x303,
                cell,
                angle: 0,
                capacity: 1,
            });
            m.owner = 2;
            w.rts.monuments.insert(id, m);
        }
        let human = race_place(0x303).unwrap();
        assert_eq!(human, 1);
        assert_eq!(race_place(0x306), Some(0x51), "dark elf: type 5");
        assert_eq!(hero_place(2), 0x63);
        assert!(!w.bind_monument_place(1, 7, human), "not the holder");
        assert!(w.bind_monument_place(2, 7, human));
        assert!(!w.bind_monument_place(2, 7, 0x11), "the capacity byte is 1");
        assert!(w.bind_monument_place(2, 9, human));
        let spawn = |w: &mut World, x: u16, owner: u16, place: u8| {
            let i = w.spawn_figure(0, Cell::new(x, 20), owner).unwrap();
            let f = w.figure_mut(i).unwrap();
            f.stats.life.base = 100;
            f.board_place = place;
            i
        };
        let worker = spawn(&mut w, 2, 2, human);
        let soldier = spawn(&mut w, 4, 2, human);
        let scripted = spawn(&mut w, 6, 2, 0);
        let dwarf = spawn(&mut w, 8, 2, 0x11);
        let foreign = spawn(&mut w, 10, 3, human);
        let alive = |w: &World, i: u16| !w.figure(i).unwrap().has_flag(figure_flags::DEAD);
        // Monument 9 still holds the human place: nobody dies.
        assert!(w.release_monument(2, 7));
        assert!(alive(&w, worker) && alive(&w, soldier));
        assert_eq!(w.places_holding(2, human), 1);
        // The last one goes: the human units with it, nothing else.
        assert!(w.release_monument(2, 9));
        assert!(!alive(&w, worker) && !alive(&w, soldier));
        assert!(alive(&w, scripted) && alive(&w, dwarf) && alive(&w, foreign));
        assert_eq!(w.places_holding(2, human), 0);
        assert!(!w.rts.bound_places.contains_key(&9));
    }

    /// RTS-01-44: the order hands the race monument's place to the figure and the queue entry
    /// (0x006B6FB0, 0x0071C440), and the claim command binds it (0xFBE after 0xFC9,
    /// 0x00A4EDD0) - a released race monument the player produced at takes its worker along.
    #[test]
    fn a_claimed_race_monuments_worker_dies_with_it() {
        let mut w = take_world();
        if let Some(m) = w.rts.monuments.get_mut(&7) {
            m.owner = 0;
            m.capacity = 1;
        }
        // Grant (the script path) binds nothing; the claim command binds the race's place.
        assert!(w.grant_monument(2, 7).is_ok());
        assert!(w.rts.bound_places.get(&7).is_none_or(Vec::is_empty));
        assert!(w.release_monument(2, 7));
        let claimed = crate::commands::Command::ClaimMonument {
            player: 1,
            object: 7,
        }
        .apply(&mut w);
        assert!(matches!(
            claimed,
            crate::commands::CommandResult::Claimed(Ok(()))
        ));
        assert_eq!(w.rts.bound_places.get(&7), Some(&vec![1]));
        let figure = w.queue_production(1, 7, ProductionItem::Worker).unwrap();
        assert_eq!(w.figure(figure).unwrap().board_place, 1);
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().queue.front().unwrap().tag,
            1
        );
        // The waiting worker goes with the release as a cancel; one out in the world dies.
        let out = w.spawn_figure(0, Cell::new(14, 14), 1).unwrap();
        if let Some(f) = w.figure_mut(out) {
            f.stats.life.base = 100;
            f.board_place = 1;
        }
        assert!(w.release_monument(1, 7));
        assert!(w.figure(out).unwrap().has_flag(figure_flags::DEAD));
    }

    #[test]
    fn a_granted_monument_brings_its_production() {
        let mut w = take_world();
        // The holder queued a worker: the waiting figure is theirs.
        assert!(w.queue_production(2, 7, ProductionItem::Worker).is_ok());
        let waiting = w
            .rts
            .monuments
            .get(&7)
            .unwrap()
            .queue
            .front()
            .unwrap()
            .figure;
        assert_eq!(w.figure(waiting).unwrap().owner, 2);
        // The claim over the enemy-held slot is refused (0x006B8D60's owner test); the
        // fixture grant is what hands a monument over, with its production.
        assert_eq!(w.claim_monument(1, 7), Err(ClaimError::Held));
        assert!(w.grant_monument(1, 7).is_ok());
        assert_eq!(w.rts.monuments.get(&7).unwrap().owner, 1);
        assert_eq!(
            w.figure(waiting).unwrap().owner,
            1,
            "the production came with the monument"
        );
        assert_eq!(w.rts.monuments.get(&7).unwrap().queue.len(), 1);
        // The other slot is untouched.
        assert_eq!(w.rts.monuments.get(&8).unwrap().owner, 2);
    }

    /// RTS-01-41: the rally point (command 0xFD4) lands in the slot's exit cell (0x007557A0),
    /// and the tool's test (0x006B99A0) takes only the player's own monument, refuses the
    /// `0x301` bindstone, and keeps the destination in the monument's own walk sector
    /// (0x006BC930).
    #[test]
    fn a_rally_point_lands_in_the_exit_cell_and_obeys_the_tools_tests() {
        let mut w = take_world();
        // The monument 7 belongs to player 2: player 1 sets nothing on it.
        assert_eq!(
            w.set_rally_point(1, 7, Cell::new(12, 10)),
            Err(RallyError::NotOwner)
        );
        assert!(w.grant_monument(1, 7).is_ok());
        // The claim's default exit stands until a rally point replaces it.
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            w.exit_of(Cell::new(10, 10), 0)
        );
        assert_eq!(w.set_rally_point(1, 7, Cell::new(14, 10)), Ok(()));
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(14, 10))
        );
        // A rally point is the exit cell differing from the claim's angle-derived default: the
        // renderer draws the flag for that (RTS-01-43).
        assert_eq!(w.monument_default_exit(7), w.exit_of(Cell::new(10, 10), 0));
        assert_ne!(w.monument_default_exit(7), Some(Cell::new(14, 10)));
        // The bindstone (kind 0x301) takes no rally point.
        assert!(w.grant_monument(1, 8).is_ok());
        assert_eq!(
            w.set_rally_point(1, 8, Cell::new(22, 20)),
            Err(RallyError::Bindstone)
        );
        // A destination outside the monument's walk sector is refused.
        assert!(w.grid.set_dynamic(Cell::new(30, 30), 0, 9, 0));
        assert_eq!(
            w.set_rally_point(1, 7, Cell::new(30, 30)),
            Err(RallyError::OtherSector)
        );
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(14, 10)),
            "the refused set left the exit alone"
        );
        assert_eq!(
            w.set_rally_point(1, 99, Cell::new(14, 10)),
            Err(RallyError::NoSuchMonument)
        );
        // A claim replaces a rally point with the angle's default exit (0x006B9D30 calls the same
        // setter 0x007557A0).
        assert!(w.grant_monument(2, 7).is_ok());
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            w.exit_of(Cell::new(10, 10), 0)
        );
    }

    /// RTS-01-45 (ours, the RallyFollow idea): a rally flag on an own figure makes the monument's
    /// exit cell follow it; the flag stays at the last position when the figure dies; a ground
    /// rally point or a claim ends the follow.
    #[test]
    fn a_rally_flag_on_a_figure_follows_it_and_stays_where_it_died() {
        let mut w = take_world();
        assert!(w.grant_monument(1, 7).is_ok());
        w.figure_mut(1).unwrap().owner = 1;
        // Another's figure and a missing one carry no flag.
        assert_eq!(
            w.set_rally_follow(2, 7, 1),
            Err(RallyError::NoSuchFigure),
            "player 2 does not own figure 1"
        );
        assert_eq!(w.set_rally_follow(1, 7, 77), Err(RallyError::NoSuchFigure));
        assert_eq!(w.set_rally_follow(1, 7, 1), Ok(()));
        assert_eq!(w.rts.rally_follow.get(&7), Some(&1));
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(12, 10))
        );
        // The figure walks on: the next pass moves the flag.
        w.figure_mut(1).unwrap().cell = Cell::new(16, 14);
        w.monument_pass();
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(16, 14))
        );
        // It dies: the flag stays at its last cell and the follow ends.
        w.figure_mut(1).unwrap().flags |= figure_flags::DEAD;
        w.monument_pass();
        assert!(w.rts.rally_follow.is_empty());
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(16, 14))
        );
        // A ground rally point replaces a follow.
        w.figure_mut(1).unwrap().flags &= !figure_flags::DEAD;
        assert_eq!(w.set_rally_follow(1, 7, 1), Ok(()));
        assert_eq!(w.set_rally_point(1, 7, Cell::new(14, 10)), Ok(()));
        assert!(w.rts.rally_follow.is_empty());
        w.figure_mut(1).unwrap().cell = Cell::new(18, 10);
        w.monument_pass();
        assert_eq!(
            w.rts.monuments.get(&7).unwrap().exit,
            Some(Cell::new(14, 10))
        );
    }

    /// The Bind (0x00627BF0 -> 0x006BAFB0): a claim adds no bind point; a bind appends it once,
    /// keeps the list's order and sets the active point apart from it; a free stone is taken with
    /// the power 1000, another clan's keeps its owner, its power and its owner's list entries.
    /// (Retired here: the test that a claim, a grant and a re-claim move the entry to the end.)
    #[test]
    fn a_bind_sets_the_active_point_and_takes_only_a_free_bindstone() {
        use crate::campaign::BindPoint;
        let mut w = take_world();
        w.platform = 7;
        free(&mut w, 8);
        w.figure_mut(1).unwrap().cell = Cell::new(18, 20);
        let (stone, other) = (
            BindPoint::at(7, Cell::new(20, 20)),
            BindPoint::at(7, Cell::new(5, 5)),
        );
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        assert!(w.bind_points_of(1).is_empty());
        // Release resets the stone: its claim record stops, the owner is 0 and the Bind's restore
        // (slot effect empty) will hand it over at power 1000 after the player binds to it.
        assert!(w.release_monument(1, 8));
        w.claimed_monuments.clear();
        w.rts.take_events();
        w.bind_stone(1, stone.cell());
        assert_eq!(w.rts.monuments[&8].owner, 1);
        assert_eq!(w.rts.monuments[&8].power, BINDSTONE_POWER);
        assert_eq!(
            w.rts.take_events(),
            [RtsEvent::BindstoneBound {
                player: 1,
                object: 8
            }]
        );
        w.activate_bind_point_for(1, other);
        assert_eq!(w.active_bind_point_for(1), Some(other));
        w.bind_stone(1, stone.cell());
        assert_eq!(w.bind_points_of(1), [stone, other]);
        assert_eq!(w.active_bind_point_for(1), Some(stone));
        // Player 2 binds to player 1's stone: only the list, the active point and the monument
        // list of player 2 change.
        w.rts.monuments.get_mut(&8).unwrap().power = 400;
        w.bind_stone(2, stone.cell());
        assert_eq!(w.rts.monuments[&8].owner, 1);
        assert_eq!(w.rts.monuments[&8].power, 400);
        assert_eq!(w.active_bind_point_for(2), Some(stone));
        assert_eq!(w.bind_points_of(1), [stone, other]);
        let holders: Vec<u16> = w.claimed_monuments.iter().map(|m| m.player).collect();
        assert_eq!(holders, [1, 2]);
        // The holder's reset takes the holder's entry out and leaves the other player's.
        assert!(w.release_monument(1, 8));
        let holders: Vec<u16> = w.claimed_monuments.iter().map(|m| m.player).collect();
        assert_eq!(holders, [2]);
        // A map without a number carries the engine's fallback, and a start is silent.
        w.platform = 0;
        w.rts.take_events();
        w.bind_at_start(2, stone.cell());
        assert_eq!(
            w.active_bind_point_for(2),
            Some(BindPoint::at(6666, stone.cell()))
        );
        assert_eq!(w.respawn_target_for(2), Some(stone.cell()));
        assert_eq!(w.rts.monuments[&8].owner, 2);
        assert!(w.rts.take_events().is_empty());
    }

    /// Point 4 (spells219): a freshly claimed bindstone has 0x006B9D30's power (half the small
    /// headquarters' life times the level factor) and its slot carries the claim's 0x15 record;
    /// 0x006BAFB0 tests only the slot's effect field (+0x10, 0x00754E80), with no owner, power
    /// or hostile guard: a stone whose effect is present keeps its owner and power pair, a
    /// stone whose effect is empty (reset) is re-owned at 1000 and gets the 0x1A bind record,
    /// even with a hostile figure beside it.
    #[test]
    fn the_bind_restore_gates_on_the_slot_effect_and_has_no_owner_or_hostile_guard() {
        use crate::campaign::BindPoint;
        let mut w = take_world();
        free(&mut w, 8);
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(18, 20);
        }
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        let mut second = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 9,
            kind: 0x301,
            cell: Cell::new(22, 20),
            angle: 0,
            capacity: 0,
        });
        second.owner = 0;
        w.rts.monuments.insert(9, second);
        assert_eq!(w.claim_monument(1, 9), Ok(()));
        // Both stones carry the claim's 0x15 record. A claim writes no bind point (CAMPAIGN-01-13);
        // the two points are on the player's list as a Bind would put them there.
        w.activate_bind_point_for(1, BindPoint::at(0, Cell::new(20, 20)));
        w.activate_bind_point_for(1, BindPoint::at(0, Cell::new(22, 20)));
        // Stone 8 changes hands by a script grant (the effect record stays), stone 9 is reset
        // (the reset stops the record, owner 0).
        if let Some(m) = w.rts.monuments.get_mut(&8) {
            m.owner = 2;
            m.power = 5;
            m.power_max = 7;
        }
        assert!(w.reset_monument(9));
        if let Some(m) = w.rts.monuments.get_mut(&9) {
            m.power = 1;
            m.power_max = 1;
        }
        // A hostile figure beside the reset stone: 0x006BAFB0 asks no hostile guard.
        let enemy = w.spawn_figure(0, Cell::new(23, 20), 1).unwrap();
        w.figure_mut(enemy).unwrap().owner = 2;
        w.claimed_monuments.clear();
        w.rts.events.clear();
        let touched = w.restore_bindstones(1);
        assert_eq!(touched, vec![8, 9], "each listed bindstone is touched");
        let m8 = w.rts.monuments.get(&8).unwrap();
        assert_eq!(
            (m8.owner, m8.power, m8.power_max),
            (2, 5, 7),
            "the effect field is non-empty: owner and power stay"
        );
        let m9 = w.rts.monuments.get(&9).unwrap();
        assert_eq!(
            (m9.owner, m9.power, m9.power_max),
            (1, BINDSTONE_POWER, BINDSTONE_POWER),
            "the effect field is empty: the stone is re-owned at 1000"
        );
        assert_eq!(
            w.bind_points_of(1),
            [
                BindPoint::at(0, Cell::new(20, 20)),
                BindPoint::at(0, Cell::new(22, 20))
            ]
        );
        assert!(w
            .claimed_monuments
            .iter()
            .any(|c| c.player == 1 && c.cell == Cell::new(20, 20)));
        assert!(w
            .claimed_monuments
            .iter()
            .any(|c| c.player == 1 && c.cell == Cell::new(22, 20)));
        assert!(w.rts.events.iter().any(|e| matches!(
            e,
            RtsEvent::BindstoneBound {
                player: 1,
                object: 9
            }
        )));
        assert!(w.rts.events.iter().any(|e| matches!(
            e,
            RtsEvent::BindstoneBound {
                player: 1,
                object: 8
            }
        )));
        let running = |w: &World, kind: u16, cell: Cell| {
            w.visual_effects.iter().any(|(_, r)| {
                r.kind == kind && r.target == EffectAt::Cell(cell) && r.stopped.is_none()
            })
        };
        let cell8 = w.rts.monuments.get(&8).unwrap().cell;
        let cell9 = w.rts.monuments.get(&9).unwrap().cell;
        assert!(running(&w, effect_kind::MONUMENT_CLAIMED, cell8));
        assert!(!running(&w, effect_kind::PLAYER_BIND, cell8));
        assert!(!running(&w, effect_kind::MONUMENT_CLAIMED, cell9));
        assert!(running(&w, effect_kind::PLAYER_BIND, cell9));
        // A second restore sees the 0x1A record filling the slot and leaves the pair alone.
        w.rts.monuments.get_mut(&9).unwrap().power = 400;
        w.restore_bindstones(1);
        assert_eq!(w.rts.monuments.get(&9).unwrap().power, 400);
    }

    /// Point 4 (spells219): losing and reclaiming a bindstone keeps acquisition order in the
    /// player's bind-point list; the reclaimed stone's earlier point becomes active again
    /// (the add refuses the duplicate, 0x00650710 activates it).
    #[test]
    fn a_reclaimed_bindstone_reactivates_its_point_and_the_bind_restores_the_stones() {
        use crate::campaign::BindPoint;
        let mut w = take_world();
        free(&mut w, 8);
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(18, 20);
        }
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        assert!(
            w.bind_points_of(1).is_empty(),
            "a claim adds no bind point (CAMPAIGN-01-13)"
        );
        w.bind_stone(1, Cell::new(20, 20));
        let p8 = BindPoint::at(w.map_number(), Cell::new(20, 20));
        assert_eq!(w.active_bind_point(), Some(p8));
        // A second bindstone of player 1 becomes active.
        let mut second = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 9,
            kind: 0x301,
            cell: Cell::new(22, 20),
            angle: 0,
            capacity: 0,
        });
        second.owner = 0;
        w.rts.monuments.insert(9, second);
        assert_eq!(w.claim_monument(1, 9), Ok(()));
        assert_eq!(w.bind_points_of(1), [p8], "a claim adds no bind point");
        w.bind_stone(1, Cell::new(22, 20));
        let p9 = BindPoint::at(w.map_number(), Cell::new(22, 20));
        assert_eq!(w.active_bind_point(), Some(p9));
        assert_eq!(w.bind_points_of(1), [p8, p9]);
        // Stone 8 goes to player 2, then player 1 takes it back and binds it again: the duplicate
        // point is refused, but the active point returns to the reclaimed stone.
        assert!(w.grant_monument(2, 8).is_ok());
        free(&mut w, 8);
        assert_eq!(w.claim_monument(1, 8), Ok(()));
        assert_eq!(w.bind_points_of(1), [p8, p9], "acquisition order stays");
        assert_eq!(
            w.active_bind_point(),
            Some(p9),
            "a claim does not move the active point"
        );
        assert!(w.bind_command(1, Cell::new(20, 20)));
        assert_eq!(w.bind_points_of(1), [p8, p9], "acquisition order stays");
        assert_eq!(
            w.active_bind_point(),
            Some(p8),
            "the re-bind reactivates the earlier point"
        );
        // The bind restore pass re-owns and powers a listed stone whose slot effect is empty
        // (the reset stopped it): here stone 9, cleared and drained to 1/1.
        assert!(w.reset_monument(9));
        if let Some(m) = w.rts.monuments.get_mut(&9) {
            m.power = 1;
            m.power_max = 1;
        }
        w.claimed_monuments.clear();
        w.rts.events.clear();
        let touched = w.restore_bindstones(1);
        assert_eq!(touched, vec![8, 9], "each listed bindstone is restored");
        assert_eq!(w.rts.monuments.get(&9).unwrap().owner, 1);
        let m9 = w.rts.monuments.get(&9).unwrap();
        assert_eq!((m9.power, m9.power_max), (BINDSTONE_POWER, BINDSTONE_POWER));
        assert!(w
            .claimed_monuments
            .iter()
            .any(|c| c.player == 1 && c.cell == Cell::new(22, 20)));
        assert!(w.rts.events.iter().any(|e| matches!(
            e,
            RtsEvent::BindstoneBound {
                player: 1,
                object: 9
            }
        )));
    }

    /// Player 1's avatar beside a monument of no clan at (20, 20) on a 48-cell map, an enemy
    /// of player 2 at (28, 20) and a wall down x = 25 with an opening at `gap` (`None`: closed).
    fn guarded_world(gap: Option<u16>) -> World {
        use crate::map::cell_flags;
        let mut grid = crate::map::MapGrid::flat(48);
        let open = gap.unwrap_or(u16::MAX);
        for y in (0..48).filter(|&y| y != open) {
            grid.set_dynamic(Cell::new(25, y), cell_flags::BLOCKED, 0, 0);
        }
        grid.recompute_path_bits();
        grid.label_sectors();
        let mut w = World::new(grid, crate::job::JobTable::from_millis(&[]));
        w.set_battle_rules(crate::battle::BattleRules::default());
        let m = Monument::placed(&crate::rts::objects::SpecialObject {
            id: 7,
            kind: 0x303,
            cell: Cell::new(20, 20),
            angle: 0,
            capacity: 0,
        });
        w.rts.monuments.insert(7, m);
        w.spawn_figure(0, Cell::new(18, 20), 1).unwrap();
        w.spawn_figure(0, Cell::new(28, 20), 2).unwrap();
        w
    }

    #[test]
    fn an_enemy_blocks_a_claim_only_when_it_can_walk_to_the_monument_in_under_13_steps() {
        // An open way: the enemy is 8 from the monument and 7 steps from its slot (21, 20).
        let mut open = guarded_world(Some(20));
        assert_eq!(open.claim_monument(1, 7), Err(ClaimError::EnemiesNear));
        assert_eq!(open.rts.monuments.get(&7).unwrap().owner, 0);
        // The wall closed: the enemy is in another walk sector (no slot of the monument there).
        let mut walled = guarded_world(None);
        assert_ne!(
            walled.grid.sector(Cell::new(28, 20)),
            walled.grid.sector(Cell::new(21, 20))
        );
        assert_eq!(walled.claim_monument(1, 7), Ok(()));
        // Same sector, but the way round through (25, 4) is 19 steps from the nearest slot.
        let mut round = guarded_world(Some(4));
        let slot = Cell::new(21, 20);
        assert_eq!(
            round.grid.sector(Cell::new(28, 20)),
            round.grid.sector(slot)
        );
        let steps = crate::path::Search::new(&round.grid, |_| None).steps(slot, Cell::new(28, 20));
        assert!(steps.is_some_and(|n| n >= ENEMY_RANGE), "{steps:?}");
        assert_eq!(round.claim_monument(1, 7), Ok(()));
        // Out of the area: an enemy 13 away is not searched even on an open way.
        let mut far = guarded_world(Some(20));
        if let Some(f) = far.figure_mut(2) {
            f.cell = Cell::new(33, 20);
        }
        assert_eq!(far.claim_monument(1, 7), Ok(()));
    }

    #[test]
    fn the_claim_still_wants_the_avatar_within_range() {
        let mut w = take_world();
        free(&mut w, 7);
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(30, 30);
        }
        assert_eq!(w.claim_monument(1, 7), Err(ClaimError::TooFar));
        assert_eq!(w.rts.monuments.get(&7).unwrap().owner, 0, "unchanged");
    }

    /// RTS-01-115: an RTS seat's hero comes back at the bindstone it bound to: the death pass
    /// places the avatar at the player's active point (0x00628630 -> 0x0064FC40 -> the placement
    /// 0x00630340). (Until 2026-12-26 the claim wrote the point here; 0x006B9D30 writes none.)
    #[test]
    fn a_seat_respawns_beside_the_bindstone_it_bound_to() {
        let mut w = take_world();
        free(&mut w, 8);
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(18, 20);
        }
        w.bind_stone(1, Cell::new(20, 20));
        // The avatar dies: the death opens the player's respawn entry, the screen's close request
        // makes it due, and the next pass puts it into the stone (CAMPAIGN-01-16c), which lets it
        // out on a free cell beside it.
        w.deal_damage(0, 1, 0x7FFF);
        assert!(w.figure(1).is_some_and(|f| f.has_flag(figure_flags::DEAD)));
        w.respawn_pass();
        assert!(w.request_respawn(1));
        w.respawn_pass();
        assert_eq!(w.avatar_waits_in(1), Some((8, Cell::new(20, 20))));
        for _ in 0..600 {
            w.monument_pass();
        }
        let f = w.figure(1).unwrap();
        assert!(!f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY));
        assert!(
            crate::path::heuristic(f.cell, Cell::new(20, 20)) <= 2,
            "beside the stone, not at the map's start: {:?}",
            f.cell
        );
    }

    /// A world whose avatar (figure 1, player 1) holds the bindstone 8 at (20, 20) and fell there
    /// at tick 0; `power` is the rune power it has left.
    fn fallen_at_the_stone(power: u32) -> World {
        let mut w = take_world();
        free(&mut w, 8);
        if let Some(f) = w.figure_mut(1) {
            f.cell = Cell::new(18, 20);
        }
        w.bind_stone(1, Cell::new(20, 20));
        w.rts.power.insert(1, (power, POWER_MAX));
        w.deal_damage(0, 1, 0x7FFF);
        w.respawn_pass();
        assert!(w.request_respawn(1));
        w
    }

    /// The monument passes until the stone lets the avatar out.
    fn passes_until_out(w: &mut World) -> u32 {
        for n in 1..=5_000 {
            w.monument_pass();
            if w.avatar_waits_in(1).is_none() {
                return n;
            }
        }
        panic!("the avatar never came out");
    }

    /// 0x006BA730: 60000 over the rune power percent, less the ticks since the death; 50 units
    /// of rune power are taken after the percent is read. The avatar cannot be ordered meanwhile.
    #[test]
    fn a_rebirth_waits_in_the_bindstone_from_the_death_on() {
        let mut w = fallen_at_the_stone(POWER_MAX);
        w.tick = 250;
        w.respawn_pass();
        assert!(w.take_respawned().is_empty(), "nothing stands yet");
        assert_eq!(w.rts.power_of(1).0, POWER_MAX - 50 * POWER_UNIT);
        let f = w.figure(1).unwrap();
        assert!(f.has_flag(figure_flags::RESERVED_ONLY));
        assert!(!f.has_flag(figure_flags::DEAD));
        assert_eq!(f.cell, Cell::default());
        assert!(!crate::commands::orderable(&w, 1));
        assert!(!w.request_respawn(1), "the entry is gone");
        assert_eq!(passes_until_out(&mut w), 600 - 250);
        assert_eq!(w.take_respawned().len(), 1);
        assert_eq!(w.figure(1).unwrap().job.id, JobId::GOTO, "it walks out");
        assert!(w
            .visual_effects
            .iter()
            .any(|(_, e)| e.kind == crate::campaign::TELEPORT_EFFECT));
    }

    /// 0x006BA730 searches its place before it touches the figure, the queue or the rune power: a
    /// stone whose surroundings are full takes nobody in, and the entry waits for a free cell.
    #[test]
    fn a_full_bindstone_takes_the_avatar_once_a_cell_is_free() {
        let mut w = fallen_at_the_stone(POWER_MAX);
        let open = w.grid.clone();
        let size = w.grid.size();
        for y in 0..size {
            for x in 0..size {
                w.grid
                    .or_flags(Cell::new(x, y), crate::map::cell_flags::BLOCKED);
            }
        }
        for tick in 1..=30 {
            w.tick = tick;
            w.respawn_pass();
        }
        assert_eq!(w.avatar_waits_in(1), None);
        assert!(w.figure(1).unwrap().has_flag(figure_flags::DEAD));
        assert_eq!(w.rts.power_of(1).0, POWER_MAX, "no rune power is taken");
        assert_eq!(w.pending_respawns().len(), 1);
        w.grid = open;
        w.tick = 100;
        w.respawn_pass();
        assert_eq!(w.avatar_waits_in(1), Some((8, Cell::new(20, 20))));
        assert!(w.pending_respawns().is_empty());
        // The wait still counts from the death.
        assert_eq!(passes_until_out(&mut w), 600 - 100);
    }

    /// 0x006BEC60 cuts a single-player rebirth to 0x4B0 ticks, however low the rune power is.
    #[test]
    fn a_rebirth_takes_two_minutes_at_most() {
        let mut w = fallen_at_the_stone(20 * POWER_UNIT);
        w.respawn_pass();
        assert_eq!(passes_until_out(&mut w), 1200);
        // A late notice: the time is over and the stone works for one tick.
        let mut w = fallen_at_the_stone(POWER_MAX);
        w.tick = 5_000;
        w.respawn_pass();
        assert_eq!(passes_until_out(&mut w), 1);
    }

    /// 0x006BDBC0 -> event 0x2D -> 0x00759640: a reset stone drops the avatar's entry and the
    /// notice goes out again at once, so the wait starts over in the same stone; the placement's
    /// silent hand-over then re-owns the reset slot at power 1000 (RTS-01-04).
    #[test]
    fn a_lost_bindstone_starts_the_rebirth_again() {
        let mut w = fallen_at_the_stone(POWER_MAX);
        w.respawn_pass();
        for _ in 0..100 {
            w.monument_pass();
        }
        assert!(!w.cancel_production(1, 8), "no order to take back");
        assert!(w.release_monument(1, 8));
        assert_eq!(w.avatar_waits_in(1), None);
        w.rts.power.insert(1, (POWER_MAX, POWER_MAX));
        w.respawn_pass();
        assert_eq!(w.avatar_waits_in(1), Some((8, Cell::new(20, 20))));
        // The placement's silent hand-over (0xFF0 flag 1) runs the restore against the reset slot:
        // its effect field is empty, so the stone is re-owned at power 1000 (RTS-01-04).
        assert_eq!(w.rts.monuments.get(&8).unwrap().owner, 1);
        assert_eq!(
            w.rts.monuments.get(&8).unwrap().power,
            BINDSTONE_POWER,
            "the reset stone is re-owned at the bind restore's power"
        );
        if let Some(m) = w.rts.monuments.get_mut(&8) {
            m.power = m.power_max;
        }
        assert_eq!(passes_until_out(&mut w), 600);
    }

    /// 0x00754C70: a slot that lost a fifth of its power neither starts nor advances its queue.
    #[test]
    fn a_damaged_monument_rests_until_it_has_healed() {
        let mut w = take_world();
        assert!(w.queue_production(2, 7, ProductionItem::Worker).is_ok());
        let set = |w: &mut World, power: u16| {
            let m = w.rts.monuments.get_mut(&7).unwrap();
            (m.power, m.power_max, m.timer) = (power, 1000, 60);
        };
        set(&mut w, 800);
        w.monument_pass();
        assert_eq!(w.rts.monuments[&7].progress, 0, "20 % lost: it rests");
        set(&mut w, 801);
        w.monument_pass();
        let left = w.rts.monuments[&7].progress;
        assert!(left > 0, "19 % lost: it works");
        set(&mut w, 500);
        w.monument_pass();
        assert_eq!(w.rts.monuments[&7].progress, left, "and waits again");
    }
}
